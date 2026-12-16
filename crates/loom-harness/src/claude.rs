use crate::adapter::{
    AdapterCommand, HarnessAdapter, HarnessEvent, LaunchConfig, PermissionRequest, RunningSession,
    async_trait_or_box::BoxFuture,
};
use anyhow::{Context, Result};
use loom_core::hosts::ssh_exec_args;
use loom_core::models::{HostKind, MessageRole, SessionStatus};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

pub struct ClaudeStreamAdapter;

/// Parses a single NDJSON line from `claude --print --output-format stream-json`.
pub fn parse_claude_ndjson(line: &str) -> Vec<HarnessEvent> {
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    let mut events = Vec::new();

    if let Some(sid) = val.get("session_id").and_then(|v| v.as_str()) {
        events.push(HarnessEvent::SessionIdAssigned(sid.to_string()));
    }

    let kind = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match kind {
        "assistant" => {
            if let Some(arr) = val.pointer("/message/content").and_then(|v| v.as_array()) {
                for item in arr {
                    let itype = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    if itype == "text" {
                        if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                            events.push(HarnessEvent::Message {
                                role: MessageRole::Assistant,
                                text: t.to_string(),
                                raw_json: line.to_string(),
                            });
                        }
                    } else if itype == "tool_use" {
                        let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("tool");
                        events.push(HarnessEvent::Message {
                            role: MessageRole::Tool,
                            text: format!("Tool call: {name}"),
                            raw_json: item.to_string(),
                        });
                    }
                }
            }
        }
        "control_request" => {
            let req_id = val
                .get("request_id")
                .and_then(|v| v.as_str())
                .unwrap_or("req")
                .to_string();
            let tool = val
                .pointer("/request/tool_name")
                .and_then(|v| v.as_str())
                .unwrap_or("permission")
                .to_string();
            let summary = val
                .pointer("/request/input")
                .map(|v| v.to_string())
                .unwrap_or_else(|| "Claude needs approval".into());
            events.push(HarnessEvent::StatusChanged(SessionStatus::NeedsYou));
            events.push(HarnessEvent::PermissionRequested(PermissionRequest {
                request_id: req_id,
                tool_name: tool,
                summary,
                raw_json: line.to_string(),
            }));
        }
        "result" => {
            let is_err = val.get("is_error").and_then(|v| v.as_bool()).unwrap_or(false);
            events.push(HarnessEvent::StatusChanged(if is_err {
                SessionStatus::Failed
            } else {
                SessionStatus::Finished
            }));
        }
        _ => {}
    }

    events
}

impl HarnessAdapter for ClaudeStreamAdapter {
    fn spawn(
        &self,
        cfg: LaunchConfig,
        event_tx: mpsc::Sender<(String, HarnessEvent)>,
    ) -> BoxFuture<'static, Result<RunningSession>> {
        Box::pin(async move {
            let mut claude_args = vec![
                "--print".to_string(),
                "--output-format".into(),
                "stream-json".into(),
                "--input-format".into(),
                "stream-json".into(),
                "--verbose".into(),
            ];
            if !cfg.model.is_empty() {
                claude_args.extend(["--model".into(), cfg.model.clone()]);
            }
            if let Some(resume) = &cfg.resume_session_id {
                claude_args.extend(["--resume".into(), resume.clone()]);
            }

            let mut cmd = if cfg.host.kind == HostKind::Ssh {
                let joined = claude_args.join(" ");
                let remote = format!("cd '{}' && claude {joined}", cfg.cwd.replace('\'', "'\\''"));
                let args = ssh_exec_args(&cfg.host, &remote)
                    .context("missing ssh target for Claude session")?;
                let mut c = Command::new("ssh");
                c.args(args);
                c
            } else {
                let mut c = Command::new("claude");
                c.args(&claude_args).current_dir(&cfg.cwd);
                c
            };

            let mut child = cmd
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .context("spawn claude stream-json")?;

            let mut stdin = child.stdin.take().context("claude stdin")?;
            let stdout = child.stdout.take().context("claude stdout")?;
            let sid = cfg.session_id.clone();

            if let Some(prompt) = &cfg.initial_prompt {
                if !prompt.is_empty() {
                    let msg = json!({
                        "type": "user",
                        "message": { "role": "user", "content": prompt }
                    });
                    stdin.write_all(format!("{msg}\n").as_bytes()).await?;
                    stdin.flush().await?;
                    let _ = event_tx
                        .send((sid.clone(), HarnessEvent::StatusChanged(SessionStatus::Working)))
                        .await;
                }
            }

            let (cmd_tx, mut cmd_rx) = mpsc::channel::<AdapterCommand>(32);

            let sid_reader = sid.clone();
            let tx_reader = event_tx.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    for ev in parse_claude_ndjson(&line) {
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

            tokio::spawn(async move {
                while let Some(cmd) = cmd_rx.recv().await {
                    match cmd {
                        AdapterCommand::SendUserMessage(msg) => {
                            let payload = json!({
                                "type": "user",
                                "message": { "role": "user", "content": msg }
                            });
                            let _ = stdin.write_all(format!("{payload}\n").as_bytes()).await;
                            let _ = stdin.flush().await;
                            let _ = event_tx
                                .send((sid.clone(), HarnessEvent::StatusChanged(SessionStatus::Working)))
                                .await;
                        }
                        AdapterCommand::RespondPermission {
                            request_id, allow, ..
                        } => {
                            let payload = json!({
                                "type": "control_response",
                                "response": {
                                    "subtype": "success",
                                    "request_id": request_id,
                                    "response": { "behavior": if allow { "allow" } else { "deny" } }
                                }
                            });
                            let _ = stdin.write_all(format!("{payload}\n").as_bytes()).await;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_control_and_result() {
        let ctrl = r#"{"type":"control_request","request_id":"r1","request":{"tool_name":"Bash","input":{"command":"ls"}}}"#;
        let evs = parse_claude_ndjson(ctrl);
        assert!(matches!(evs[0], HarnessEvent::StatusChanged(SessionStatus::NeedsYou)));
        assert!(matches!(evs[1], HarnessEvent::PermissionRequested(_)));

        let res = r#"{"type":"result","is_error":false,"session_id":"abc-123"}"#;
        let evs = parse_claude_ndjson(res);
        assert!(matches!(evs[0], HarnessEvent::SessionIdAssigned(_)));
        assert!(matches!(evs[1], HarnessEvent::StatusChanged(SessionStatus::Finished)));
    }
}
