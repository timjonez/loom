use crate::adapter::{
    AdapterCommand, HarnessAdapter, HarnessEvent, LaunchConfig, PermissionRequest, RunningSession,
    async_trait_or_box::BoxFuture,
};
use anyhow::{Context, Result};
use loom_core::hosts::rex_args;
use loom_core::models::{HarnessKind, Host, MessageRole, SessionStatus};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use vte::{Params, Perform};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Osc7501Event {
    pub status: SessionStatus,
    pub app: Option<String>,
    pub kind: Option<String>,
    pub msg: Option<String>,
}

/// Parses an OSC 7501 payload (`7501;state=working:app=claude:...`).
pub fn parse_osc7501_payload(payload: &str) -> Option<Osc7501Event> {
    let body = payload.strip_prefix("7501;")?;
    let mut state: Option<SessionStatus> = None;
    let mut app = None;
    let mut kind = None;
    let mut msg = None;

    for pair in body.split(':') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        match k {
            "state" => {
                state = match v {
                    "working" => Some(SessionStatus::Working),
                    "blocked" => Some(SessionStatus::NeedsYou),
                    "done" | "idle" => Some(SessionStatus::Finished),
                    "error" | "failed" => Some(SessionStatus::Failed),
                    _ => None,
                };
            }
            "app" => app = Some(v.to_string()),
            "kind" => kind = Some(v.to_string()),
            "msg" => msg = Some(v.to_string()),
            _ => {}
        }
    }

    state.map(|status| Osc7501Event {
        status,
        app,
        kind,
        msg,
    })
}

/// Streaming VTE parser that extracts OSC 7501 events across arbitrary PTY byte chunks.
pub struct Osc7501StreamParser {
    parser: vte::Parser,
    events: Vec<Osc7501Event>,
}

impl Default for Osc7501StreamParser {
    fn default() -> Self {
        Self {
            parser: vte::Parser::new(),
            events: Vec::new(),
        }
    }
}

impl Osc7501StreamParser {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Osc7501Event> {
        let mut sink = OscSink {
            out: &mut self.events,
        };
        self.parser.advance(&mut sink, bytes);
        std::mem::take(&mut self.events)
    }
}

struct OscSink<'a> {
    out: &'a mut Vec<Osc7501Event>,
}

impl<'a> Perform for OscSink<'a> {
    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        if params.len() < 2 || params[0] != b"7501" {
            return;
        }
        let joined = params
            .iter()
            .map(|p| String::from_utf8_lossy(p))
            .collect::<Vec<_>>()
            .join(";");
        if let Some(ev) = parse_osc7501_payload(&joined) {
            self.out.push(ev);
        }
    }

    fn print(&mut self, _c: char) {}
    fn execute(&mut self, _byte: u8) {}
    fn hook(&mut self, _params: &Params, _intermediates: &[u8], _ignore: bool, _action: char) {}
    fn put(&mut self, _byte: u8) {}
    fn unhook(&mut self) {}
    fn csi_dispatch(&mut self, _params: &Params, _intermediates: &[u8], _ignore: bool, _action: char) {}
    fn esc_dispatch(&mut self, _intermediates: &[u8], _ignore: bool, _byte: u8) {}
}

#[derive(Debug, Deserialize)]
pub struct RexNewOutput {
    #[serde(default)]
    pub block_ids: Vec<String>,
    pub block_id: Option<String>,
}

pub struct RexBackend;

impl RexBackend {
    pub async fn check_available(host: &Host) -> bool {
        let args = rex_args(host, &["ls", "--json"]);
        Command::new("rex")
            .args(&args)
            .output()
            .await
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    pub async fn install_remote_server(host: &Host) -> Result<()> {
        let Some(uri) = &host.ssh_uri else {
            return Ok(());
        };
        let out = Command::new("rex")
            .args(["server", "install", uri])
            .output()
            .await
            .context("run rex server install")?;
        if !out.status.success() {
            anyhow::bail!(
                "rex server install failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(())
    }

    pub fn build_harness_cmdline(cfg: &LaunchConfig) -> Vec<String> {
        let bin = match cfg.harness {
            HarnessKind::Claude => "claude",
            HarnessKind::OpenCode => "opencode",
            HarnessKind::Agy => "agy",
        };
        let mut cmd = vec![bin.to_string()];
        if let Some(resume) = &cfg.resume_session_id {
            match cfg.harness {
                HarnessKind::Claude => cmd.extend(["--resume".into(), resume.clone()]),
                HarnessKind::OpenCode => cmd.extend(["--session".into(), resume.clone()]),
                HarnessKind::Agy => cmd.extend(["--conversation".into(), resume.clone()]),
            }
        }
        if !cfg.model.is_empty() {
            cmd.extend(["--model".into(), cfg.model.clone()]);
        }
        if let Some(prompt) = &cfg.initial_prompt {
            if !prompt.is_empty() {
                cmd.push(prompt.clone());
            }
        }
        cmd
    }
}

impl HarnessAdapter for RexBackend {
    fn spawn(
        &self,
        cfg: LaunchConfig,
        event_tx: mpsc::Sender<(String, HarnessEvent)>,
    ) -> BoxFuture<'static, Result<RunningSession>> {
        Box::pin(async move {
            let sid = cfg.session_id.clone();
            let (cmd_tx, mut cmd_rx) = mpsc::channel::<AdapterCommand>(32);

            let block_id = if let Some(existing) = cfg.rex_block_id.clone() {
                existing
            } else {
                let mut sub: Vec<String> = vec![
                    "new".into(),
                    "--json".into(),
                    "--cwd".into(),
                    cfg.cwd.clone(),
                    "--".into(),
                ];
                sub.extend(RexBackend::build_harness_cmdline(&cfg));
                let sub_refs: Vec<&str> = sub.iter().map(String::as_str).collect();
                let args = rex_args(&cfg.host, &sub_refs);
                let out = Command::new("rex")
                    .args(&args)
                    .output()
                    .await
                    .context("spawn rex block")?;
                if !out.status.success() {
                    anyhow::bail!(
                        "rex new failed: {}",
                        String::from_utf8_lossy(&out.stderr)
                    );
                }
                let parsed: RexNewOutput = serde_json::from_slice(&out.stdout)
                    .context("parse rex new --json output")?;
                let bid = parsed
                    .block_id
                    .or_else(|| parsed.block_ids.into_iter().next())
                    .context("rex new returned no block_id")?;
                let _ = event_tx
                    .send((sid.clone(), HarnessEvent::RexBlockAssigned(bid.clone())))
                    .await;
                bid
            };

            let _ = event_tx
                .send((sid.clone(), HarnessEvent::StatusChanged(SessionStatus::Working)))
                .await;

            let attach_args = rex_args(&cfg.host, &["attach", "-b", &block_id]);
            let mut child = Command::new("rex")
                .args(&attach_args)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .context("attach to rex block")?;

            let mut stdin = child.stdin.take();
            let stdout = child.stdout.take();

            tokio::spawn(async move {
                let mut osc = Osc7501StreamParser::default();
                if let Some(out) = stdout {
                    let mut reader = BufReader::new(out);
                    let mut line = Vec::new();
                    while let Ok(n) = reader.read_until(b'\n', &mut line).await {
                        if n == 0 {
                            break;
                        }
                        for ev in osc.feed(&line) {
                            let _ = event_tx
                                .send((sid.clone(), HarnessEvent::StatusChanged(ev.status)))
                                .await;
                            if ev.status == SessionStatus::NeedsYou {
                                let _ = event_tx
                                    .send((
                                        sid.clone(),
                                        HarnessEvent::PermissionRequested(PermissionRequest {
                                            request_id: uuid::Uuid::new_v4().to_string(),
                                            tool_name: ev.kind.unwrap_or_else(|| "prompt".into()),
                                            summary: ev.msg.unwrap_or_else(|| {
                                                "Session waiting on your input".into()
                                            }),
                                            raw_json: "{}".into(),
                                        }),
                                    ))
                                    .await;
                            }
                        }
                        let _ = event_tx
                            .send((sid.clone(), HarnessEvent::PtyBytes(std::mem::take(&mut line))))
                            .await;
                    }
                }
                let code = child
                    .wait()
                    .await
                    .map(|s| s.code().unwrap_or(1))
                    .unwrap_or(1);
                let _ = event_tx
                    .send((sid, HarnessEvent::Finished { exit_code: code }))
                    .await;
            });

            tokio::spawn(async move {
                while let Some(cmd) = cmd_rx.recv().await {
                    match cmd {
                        AdapterCommand::SendUserMessage(msg) => {
                            if let Some(ref mut sin) = stdin {
                                let _ = sin.write_all(msg.as_bytes()).await;
                                let _ = sin.write_all(b"\n").await;
                                let _ = sin.flush().await;
                            }
                        }
                        AdapterCommand::SendPtyBytes(bytes) => {
                            if let Some(ref mut sin) = stdin {
                                let _ = sin.write_all(&bytes).await;
                                let _ = sin.flush().await;
                            }
                        }
                        AdapterCommand::RespondPermission { allow, .. } => {
                            if let Some(ref mut sin) = stdin {
                                let reply = if allow { b"y\n" } else { b"n\n" };
                                let _ = sin.write_all(reply).await;
                                let _ = sin.flush().await;
                            }
                        }
                        AdapterCommand::Stop => {
                            let _ = event_tx_noop_drop(&mut stdin);
                            break;
                        }
                    }
                }
            });

            let _ = MessageRole::System;
            Ok(RunningSession { cmd_tx })
        })
    }
}

fn event_tx_noop_drop<T>(opt: &mut Option<T>) {
    *opt = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_osc7501_across_chunks() {
        let mut parser = Osc7501StreamParser::default();
        assert!(parser.feed(b"hello \x1b]7501;state=work").is_empty());
        let evs = parser.feed(b"ing:app=claude\x07world");
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].status, SessionStatus::Working);
        assert_eq!(evs[0].app.as_deref(), Some("claude"));

        let blocked = parser.feed(b"\x1b]7501;state=blocked:kind=permission:msg=Allow_edit\x1b\\");
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].status, SessionStatus::NeedsYou);
        assert_eq!(blocked[0].kind.as_deref(), Some("permission"));
    }
}
