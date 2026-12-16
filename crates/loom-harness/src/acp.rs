use crate::adapter::{
    AdapterCommand, HarnessAdapter, HarnessEvent, LaunchConfig, PermissionRequest, RunningSession,
    async_trait_or_box::BoxFuture,
};
use anyhow::{Context, Result};
use loom_core::hosts::ssh_exec_args;
use loom_core::models::{HarnessKind, HostKind, MessageRole, SessionStatus};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

pub struct AcpAdapter;

/// Parses a single JSON-RPC 2.0 line from an ACP (`agy acp` / `opencode acp`) server.
pub fn parse_acp_line(line: &str) -> Vec<HarnessEvent> {
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    let mut events = Vec::new();

    // JSON-RPC response (e.g. session/new returning sessionId, or session/prompt completing).
    if let Some(result) = val.get("result") {
        if let Some(sid) = result.get("sessionId").and_then(|v| v.as_str()) {
            events.push(HarnessEvent::SessionIdAssigned(sid.to_string()));
        }
        if result.get("stopReason").is_some() {
            events.push(HarnessEvent::StatusChanged(SessionStatus::Finished));
        }
    }

    // JSON-RPC notification / server request.
    if let Some(method) = val.get("method").and_then(|v| v.as_str()) {
        let params = val.get("params").cloned().unwrap_or(Value::Null);
        match method {
            "session/update" => {
                let text = params
                    .pointer("/update/content/text")
                    .or_else(|| params.pointer("/content/text"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if !text.is_empty() {
                    events.push(HarnessEvent::Message {
                        role: MessageRole::Assistant,
                        text,
                        raw_json: line.to_string(),
                    });
                }
            }
            "session/request_permission" => {
                let req_id = val
                    .get("id")
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                let tool = params
                    .pointer("/toolCall/title")
                    .or_else(|| params.get("tool"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("tool")
                    .to_string();
                let summary = params
                    .pointer("/toolCall/rawInput")
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "Permission requested".into());
                events.push(HarnessEvent::StatusChanged(SessionStatus::NeedsYou));
                events.push(HarnessEvent::PermissionRequested(PermissionRequest {
                    request_id: req_id,
                    tool_name: tool,
                    summary,
                    raw_json: line.to_string(),
                }));
            }
            _ => {}
        }
    }

    events
}

impl HarnessAdapter for AcpAdapter {
    fn spawn(
        &self,
        cfg: LaunchConfig,
        event_tx: mpsc::Sender<(String, HarnessEvent)>,
    ) -> BoxFuture<'static, Result<RunningSession>> {
        Box::pin(async move {
            let bin = match cfg.harness {
                HarnessKind::Agy => "agy",
                HarnessKind::OpenCode => "opencode",
                HarnessKind::Claude => anyhow::bail!("AcpAdapter only supports agy and opencode"),
            };

            let mut cmd = if cfg.host.kind == HostKind::Ssh {
                let remote = format!(
                    "cd {} && {} acp",
                    shell_escape(&cfg.cwd),
                    bin
                );
                let args = ssh_exec_args(&cfg.host, &remote)
                    .context("missing ssh target for ACP session")?;
                let mut c = Command::new("ssh");
                c.args(args);
                c
            } else {
                let mut c = Command::new(bin);
                c.arg("acp").current_dir(&cfg.cwd);
                c
            };

            let mut child = cmd
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .with_context(|| format!("spawn {bin} acp"))?;

            let mut stdin = child.stdin.take().context("acp stdin")?;
            let stdout = child.stdout.take().context("acp stdout")?;
            let sid = cfg.session_id.clone();

            // Initialize ACP session.
            let init_req = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": 1, "clientInfo": { "name": "loom", "version": "0.1.0" } }
            });
            let new_req = json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "session/new",
                "params": { "cwd": cfg.cwd, "mcpServers": [] }
            });
            stdin
                .write_all(format!("{init_req}\n{new_req}\n").as_bytes())
                .await?;
            if let Some(prompt) = &cfg.initial_prompt {
                if !prompt.is_empty() {
                    let p_req = json!({
                        "jsonrpc": "2.0",
                        "id": 3,
                        "method": "session/prompt",
                        "params": { "prompt": [{ "type": "text", "text": prompt }] }
                    });
                    stdin.write_all(format!("{p_req}\n").as_bytes()).await?;
                    let _ = event_tx
                        .send((sid.clone(), HarnessEvent::StatusChanged(SessionStatus::Working)))
                        .await;
                }
            }
            stdin.flush().await?;

            let (cmd_tx, mut cmd_rx) = mpsc::channel::<AdapterCommand>(32);

            let sid_reader = sid.clone();
            let tx_reader = event_tx.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    for ev in parse_acp_line(&line) {
                        let _ = tx_reader.send((sid_reader.clone(), ev)).await;
                    }
                }
                let code = child
                    .wait()
                    .await
                    .map(|s| s.code().unwrap_or(1))
                    .unwrap_or(1);
                let _ = tx_reader
                    .send((sid_reader, HarnessEvent::Finished { exit_code: code }))
                    .await;
            });

            let mut next_id = 4u64;
            tokio::spawn(async move {
                while let Some(cmd) = cmd_rx.recv().await {
                    match cmd {
                        AdapterCommand::SendUserMessage(msg) => {
                            let req = json!({
                                "jsonrpc": "2.0",
                                "id": next_id,
                                "method": "session/prompt",
                                "params": { "prompt": [{ "type": "text", "text": msg }] }
                            });
                            next_id += 1;
                            let _ = stdin.write_all(format!("{req}\n").as_bytes()).await;
                            let _ = stdin.flush().await;
                            let _ = event_tx
                                .send((sid.clone(), HarnessEvent::StatusChanged(SessionStatus::Working)))
                                .await;
                        }
                        AdapterCommand::RespondPermission {
                            request_id, allow, ..
                        } => {
                            let id_val: Value = serde_json::from_str(&request_id)
                                .unwrap_or_else(|_| Value::String(request_id));
                            let resp = json!({
                                "jsonrpc": "2.0",
                                "id": id_val,
                                "result": { "outcome": { "outcome": if allow { "selected" } else { "cancelled" }, "optionId": if allow { "allow" } else { "deny" } } }
                            });
                            let _ = stdin.write_all(format!("{resp}\n").as_bytes()).await;
                            let _ = stdin.flush().await;
                            let _ = event_tx
                                .send((sid.clone(), HarnessEvent::StatusChanged(SessionStatus::Working)))
                                .await;
                        }
                        AdapterCommand::SendPtyBytes(_) => {}
                        AdapterCommand::Stop => break,
                    }
                }
            });

            Ok(RunningSession { cmd_tx })
        })
    }
}

fn shell_escape(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_acp_permission_and_completion() {
        let perm = r#"{"jsonrpc":"2.0","id":9,"method":"session/request_permission","params":{"toolCall":{"title":"bash","rawInput":{"cmd":"cargo test"}}}}"#;
        let evs = parse_acp_line(perm);
        assert!(matches!(evs[0], HarnessEvent::StatusChanged(SessionStatus::NeedsYou)));
        assert!(matches!(evs[1], HarnessEvent::PermissionRequested(_)));

        let done = r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}"#;
        let evs = parse_acp_line(done);
        assert!(matches!(evs[0], HarnessEvent::StatusChanged(SessionStatus::Finished)));
    }
}
