//! A Rex client: runs harness TUIs in Rex sessions so they outlive Loom, and
//! attaches Loom's terminal to them. The protocol is documented by the
//! server itself at `/llms.txt`.

pub mod control;
pub mod data;
pub mod link;
mod ws;

use crate::command::ShellSpec;
use crate::osc::status_for_state;
use crate::program::command_name;
use anyhow::{Context, Result};
use control::Control;
use data::Frame;
use loom_core::models::SessionStatus;
use loom_term::TermIo;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use tokio::sync::mpsc;

const TERMINAL_FLAVOR: &str = "com.superlogical.terminal.shell";
const FORMAT_MAX_BYTES: u64 = 983_040;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RexTarget {
    pub session_id: String,
    pub block_id: String,
}

/// What an attached Rex terminal reports.
#[derive(Debug)]
pub enum RexEvent {
    /// Reset the emulator and draw this screen and scrollback, laid out
    /// for `size` (columns, rows) when known.
    Repaint {
        content: String,
        size: Option<(u16, u16)>,
    },
    Output(Vec<u8>),
    Status(SessionStatus),
    /// The root program status record's `app`, `None` once it has none.
    App(Option<String>),
    /// The terminal's foreground process name, `None` when it has none.
    Foreground(Option<String>),
    Exited(i32),
    /// The Rex session or terminal block itself ended.
    Closed(String),
    /// The transport connection to the Rex server was lost (e.g. SSH tunnel dropped).
    Disconnected(String),
}

/// Creates a Rex session whose one terminal runs `spec` (or the user's default
/// shell when `spec.argv` is empty). The terminal stays open after exit so its
/// last screen can still be read.
pub async fn create_session(
    sock: &Path,
    label: &str,
    spec: &ShellSpec,
    size: (u16, u16),
) -> Result<RexTarget> {
    let (ctl, _events) = Control::connect(sock).await?;
    let env: Map<String, Value> = spec
        .env
        .iter()
        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
        .collect();
    let mut options = json!({
        "cwd": spec.cwd,
        "env": env,
        "exit": {"on_completion": false},
        "size": {"columns": size.0, "rows": size.1},
    });
    if !spec.argv.is_empty() {
        options["command"] = json!(spec.argv);
    }
    let created = ctl
        .call(
            "session.create",
            json!({
                "label": label,
                "initial_windows": [{
                    "layout": {"block": {
                        "flavor": TERMINAL_FLAVOR,
                        "options": options,
                    }},
                }],
            }),
        )
        .await?;
    Ok(RexTarget {
        session_id: created["session_id"]
            .as_str()
            .context("session.create returned no session_id")?
            .to_string(),
        block_id: created["initial_windows"][0]["block_ids"][0]
            .as_str()
            .context("session.create returned no block")?
            .to_string(),
    })
}

pub async fn session_exists(sock: &Path, session_id: &str) -> Result<bool> {
    let (ctl, _events) = Control::connect(sock).await?;
    let list = ctl.call("session.list", json!({})).await?;
    Ok(list["sessions"]
        .as_array()
        .is_some_and(|s| s.iter().any(|s| s["session_id"] == session_id)))
}

/// Ends a Rex session and the program in it. A session that is already
/// gone counts as success.
pub async fn destroy_session(sock: &Path, session_id: &str) -> Result<()> {
    let (ctl, _events) = Control::connect(sock).await?;
    let attach = ctl
        .call("session.attach", json!({"session_id": session_id}))
        .await;
    if let Err(e) = attach {
        if e.to_string().contains("session_not_found") {
            return Ok(());
        }
        return Err(e);
    }
    ctl.call("session.destroy", json!({"session_id": session_id}))
        .await
        .map(|_| ())
}

/// A live attachment. Dropping it (and the [`TermIo`] it handed out) closes
/// the connections; the Rex session keeps running.
pub struct Attachment {
    pub io: Arc<dyn TermIo>,
}

/// Attaches to a Rex terminal: takes ownership of its size, streams its
/// output and reports its status on `events`.
pub async fn attach(
    sock: PathBuf,
    target: RexTarget,
    events: mpsc::UnboundedSender<RexEvent>,
) -> Result<Attachment> {
    let (ctl, mut ctl_events) = Control::connect(&sock).await?;
    let sid = target.session_id.clone();
    let bid = target.block_id.clone();
    ctl.call("session.attach", json!({"session_id": sid}))
        .await
        .context("attach to Rex session")?;
    ctl.call(
        "session.own_block",
        json!({"session_id": sid, "block_ids": [bid], "mode": "take"}),
    )
    .await?;

    if let Ok(status) = ctl.block_method(&sid, &bid, "program_status", json!({})).await {
        if let Some(s) = root_status(&status["records"]) {
            let _ = events.send(RexEvent::Status(s));
        }
        let _ = events.send(RexEvent::App(root_app(&status["records"])));
    }
    if let Ok(process) = ctl.block_method(&sid, &bid, "process", json!({})).await {
        let _ = events.send(RexEvent::Foreground(foreground_name(&process["foreground"])));
    }

    let ticket = ctl
        .call(
            "data.connect",
            json!({"session_id": sid, "block_id": bid, "data_ref_id": "terminal", "subprotocol": data::SUBPROTOCOL}),
        )
        .await?;
    let ticket = ticket["ticket"].as_str().context("data.connect returned no ticket")?;
    let mut frames = data::open(&sock, ticket).await?;

    let weak = Arc::downgrade(&ctl);
    let (sid2, bid2) = (sid.clone(), bid.clone());
    tokio::spawn(async move {
        loop {
            tokio::select! {
                frame = frames.recv() => match frame {
                    Some(Frame::SnapshotEnd(size)) => {
                        let Some(content) = repaint(&weak, &sid2, &bid2).await else { break };
                        // Output that arrived while `format` ran is already
                        // in the repaint; drawing it again would duplicate it.
                        while let Ok(f) = frames.try_recv() {
                            if let Frame::Closed(r) = f {
                                let reason = if r.is_empty() {
                                    "connection to Rex lost".into()
                                } else {
                                    r
                                };
                                let _ = events.send(RexEvent::Disconnected(reason));
                                return;
                            }
                        }
                        let _ = events.send(RexEvent::Repaint { content, size });
                    }
                    Some(Frame::Output(b)) => { let _ = events.send(RexEvent::Output(b)); }
                    Some(Frame::Closed(r)) => {
                        let reason = if r.is_empty() {
                            "connection to Rex lost".into()
                        } else {
                            r
                        };
                        let _ = events.send(RexEvent::Disconnected(reason));
                        return;
                    }
                    None => break,
                },
                ev = ctl_events.recv() => match ev {
                    Some(ev) => {
                        for e in block_events(&ev, &bid2) {
                            let closed = matches!(e, RexEvent::Closed(_));
                            let _ = events.send(e);
                            if closed {
                                return;
                            }
                        }
                    }
                    None => break,
                },
                _ = events.closed() => return,
            }
        }
        let _ = events.send(RexEvent::Disconnected("connection to Rex lost".into()));
    });

    let (write_tx, mut write_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let writer_ctl = ctl.clone();
    let (sid3, bid3) = (sid.clone(), bid.clone());
    tokio::spawn(async move {
        // One `write` at a time keeps keystrokes in order; keys typed during
        // a write go out together in the next.
        while let Some(mut bytes) = write_rx.recv().await {
            while let Ok(more) = write_rx.try_recv() {
                bytes.extend(more);
            }
            let text = String::from_utf8_lossy(&bytes).into_owned();
            if writer_ctl
                .block_method(&sid3, &bid3, "write", json!({"data": text}))
                .await
                .is_err()
            {
                break;
            }
        }
    });

    Ok(Attachment {
        io: Arc::new(RexIo {
            ctl,
            session_id: sid,
            block_id: bid,
            write_tx,
        }),
    })
}

struct RexIo {
    ctl: Arc<Control>,
    session_id: String,
    block_id: String,
    write_tx: mpsc::UnboundedSender<Vec<u8>>,
}

impl TermIo for RexIo {
    fn write(&self, data: Vec<u8>) {
        let _ = self.write_tx.send(data);
    }

    fn resize(&self, cols: u16, rows: u16, cell_width: u16, cell_height: u16) {
        let mut args = json!({"columns": cols.max(1), "rows": rows.max(1)});
        if cell_width > 0 && cell_height > 0 {
            args["cell_width_px"] = json!(cell_width);
            args["cell_height_px"] = json!(cell_height);
        }
        self.ctl.send_nowait(
            "block.method",
            json!({"session_id": self.session_id, "block_id": self.block_id, "method": "resize", "args": args}),
        );
    }
}

/// The terminal's screen, scrollback and modes as escape sequences.
async fn repaint(ctl: &Weak<Control>, sid: &str, bid: &str) -> Option<String> {
    let ctl = ctl.upgrade()?;
    let args = json!({
        "format": "vt",
        "max_bytes": FORMAT_MAX_BYTES,
        "extra_charsets": true,
        "extra_cursor": true,
        "extra_hyperlink": true,
        "extra_keyboard": true,
        "extra_kitty_keyboard": true,
        "extra_modes": true,
        "extra_protection": true,
        "extra_pwd": true,
        "extra_scrolling_region": true,
        "extra_style": true,
        "extra_tabstops": true,
    });
    let r = ctl.block_method(sid, bid, "format", args).await.ok()?;
    let mut content = r["content"].as_str().unwrap_or_default().to_owned();
    if let Some(id) = r["id"].as_u64() {
        loop {
            let part = ctl
                .block_method(
                    sid,
                    bid,
                    "blob_read",
                    json!({"id": id, "offset": content.len(), "max_bytes": FORMAT_MAX_BYTES}),
                )
                .await
                .ok()?;
            let data = part["data"].as_str().unwrap_or_default();
            content.push_str(data);
            if part["eof"].as_bool().unwrap_or(true) || data.is_empty() {
                break;
            }
        }
    }
    Some(content)
}

fn root_record(records: &Value) -> Option<&Value> {
    records
        .as_array()?
        .iter()
        .find(|r| r["id"].as_str().unwrap_or("").is_empty())
}

fn root_status(records: &Value) -> Option<SessionStatus> {
    root_record(records).and_then(|r| status_for_state(r["state"].as_str()?))
}

fn root_app(records: &Value) -> Option<String> {
    record_app(root_record(records)?)
}

fn record_app(record: &Value) -> Option<String> {
    record["app"].as_str().filter(|a| !a.is_empty()).map(str::to_string)
}

/// The name of a `foreground` process description, without its arguments.
fn foreground_name(fg: &Value) -> Option<String> {
    fg["name"]
        .as_str()
        .or_else(|| fg["executable"].as_str())
        .and_then(command_name)
}

/// The events on the control connection that concern block `bid`.
fn block_events(ev: &Value, bid: &str) -> Vec<RexEvent> {
    let mut out = Vec::new();
    match ev["type"].as_str() {
        Some("session_destroyed") => out.push(RexEvent::Closed("session ended".into())),
        Some("session_event") => {
            let inner = &ev["payload"]["event"];
            let payload = &inner["payload"];
            match inner["type"].as_str() {
                Some("block_closed") if payload["block_id"] == bid => {
                    out.push(RexEvent::Closed("terminal closed".into()));
                }
                Some("block_event") if payload["block_id"] == bid => {
                    let fields = &payload["payload"];
                    match payload["name"].as_str() {
                        Some("program_status_changed")
                            if fields["id"].as_str().unwrap_or("").is_empty() =>
                        {
                            if let Some(s) = fields["record"]["state"].as_str().and_then(status_for_state) {
                                out.push(RexEvent::Status(s));
                            }
                            out.push(RexEvent::App(record_app(&fields["record"])));
                        }
                        Some("program_status_removed") => {
                            let root_removed = fields["ids"].as_array().is_none_or(|ids| {
                                ids.iter().any(|id| id.as_str().unwrap_or("").is_empty())
                            });
                            if root_removed {
                                out.push(RexEvent::App(None));
                            }
                        }
                        Some("process_changed") => {
                            out.push(RexEvent::Foreground(foreground_name(&fields["foreground"])));
                        }
                        Some("child_exited") => {
                            out.push(RexEvent::Exited(fields["exit_code"].as_i64().unwrap_or(1) as i32));
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block_event(bid: &str, name: &str, payload: Value) -> Value {
        json!({"type": "session_event", "payload": {"session_id": "session:1", "event": {
            "type": "block_event",
            "payload": {"block_id": bid, "creator_name": "com.superlogical.terminal", "name": name, "payload": payload},
        }}})
    }

    #[test]
    fn maps_block_events() {
        let ev = block_event("b1", "program_status_changed", json!({"id": "", "record": {"state": "blocked", "kind": "permission"}}));
        assert!(matches!(block_events(&ev, "b1")[..], [RexEvent::Status(SessionStatus::NeedsYou), RexEvent::App(None)]));
        assert!(block_events(&ev, "b2").is_empty());

        let child = block_event("b1", "program_status_changed", json!({"id": "sub", "record": {"state": "working"}}));
        assert!(block_events(&child, "b1").is_empty());

        let exit = block_event("b1", "child_exited", json!({"exit_code": 3, "error": "exit status 3"}));
        assert!(matches!(block_events(&exit, "b1")[..], [RexEvent::Exited(3)]));
    }

    #[test]
    fn reads_root_status_record() {
        let records = json!([{"id": "x", "state": "working"}, {"state": "idle", "app": "opencode"}]);
        assert_eq!(root_status(&records), Some(SessionStatus::Idle));
        assert_eq!(root_status(&json!([])), None);
    }

    #[test]
    fn maps_program_and_foreground_events() {
        let ev = block_event("b1", "program_status_changed", json!({"id": "", "record": {"state": "idle", "app": "opencode"}}));
        assert!(matches!(&block_events(&ev, "b1")[..], [RexEvent::Status(SessionStatus::Idle), RexEvent::App(Some(a))] if a == "opencode"));

        let removed = block_event("b1", "program_status_removed", json!({"ids": [""], "reason": "prompt"}));
        assert!(matches!(block_events(&removed, "b1")[..], [RexEvent::App(None)]));
        let child_removed = block_event("b1", "program_status_removed", json!({"ids": ["sub"]}));
        assert!(block_events(&child_removed, "b1").is_empty());

        let fg = block_event("b1", "process_changed", json!({"generation": 4, "foreground": {"name": "cargo", "pid": 12, "cwd": "/repo"}}));
        assert!(matches!(&block_events(&fg, "b1")[..], [RexEvent::Foreground(Some(n))] if n == "cargo"));
        let none = block_event("b1", "process_changed", json!({"generation": 5, "foreground": null}));
        assert!(matches!(block_events(&none, "b1")[..], [RexEvent::Foreground(None)]));
    }

    #[test]
    fn reads_root_app_record() {
        let records = json!([{"id": "x", "state": "working", "app": "cargo"}, {"state": "idle", "app": "claude-code"}]);
        assert_eq!(root_app(&records).as_deref(), Some("claude-code"));
        assert_eq!(root_app(&json!([{"state": "idle"}])), None);
    }
}
