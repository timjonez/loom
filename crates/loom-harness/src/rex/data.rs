//! A Rex terminal data stream: `/api/data` with subprotocol
//! `rex.data.terminal.v1`. After the handshake the stream holds a Ghostty
//! snapshot of the terminal, then the program's raw output with Rex's own
//! `ESC _ rex1;<nonce>;<json> ESC \` messages mixed in. The first of those
//! is a `resize` sent right after the snapshot, which is how the snapshot's
//! end is found. Loom can't draw Ghostty snapshots, so it skips it and
//! repaints from the terminal's `format` method instead.

use super::ws;
use anyhow::{Result, anyhow, bail};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use std::path::Path;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

pub const SUBPROTOCOL: &str = "rex.data.terminal.v1";
const OP_HELLO: u8 = 0x01;
const OP_WELCOME: u8 = 0x81;
const WELCOME_LEN: usize = 32;

#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    /// The snapshot is over: repaint at this size (columns, rows), then
    /// apply the output that follows.
    SnapshotEnd(Option<(u16, u16)>),
    Output(Vec<u8>),
    Closed(String),
}

/// Opens the stream with a ticket from `data.connect` and forwards its frames.
/// Dropping the receiver closes the stream.
pub async fn open(sock: &Path, ticket: &str) -> Result<mpsc::UnboundedReceiver<Frame>> {
    let mut conn = ws::connect(sock, "/api/data", SUBPROTOCOL).await?;
    conn.send(Message::Binary(hello(ticket)?.into())).await?;
    let deadline = tokio::time::Instant::now() + ws::CONNECT_TIMEOUT;
    let nonce = loop {
        match tokio::time::timeout_at(deadline, conn.next())
            .await
            .map_err(|_| anyhow!("timed out waiting for data stream handshake"))?
            .ok_or_else(|| anyhow!("data stream closed during handshake"))??
        {
            Message::Binary(b) => break welcome_nonce(&b)?,
            Message::Close(c) => bail!("data stream closed during handshake: {c:?}"),
            _ => continue,
        }
    };

    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut splitter = SnapshotSplitter::new(nonce);
        let reason = loop {
            let next = tokio::select! {
                n = conn.next() => n,
                _ = tx.closed() => {
                    let _ = conn.close(None).await;
                    return;
                }
            };
            match next {
                Some(Ok(Message::Binary(b))) => {
                    for frame in splitter.push(&b) {
                        if tx.send(frame).is_err() {
                            return;
                        }
                    }
                }
                Some(Ok(Message::Close(c))) => {
                    break c.map(|c| c.reason.to_string()).unwrap_or_default();
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => break e.to_string(),
                None => break String::new(),
            }
        };
        let _ = tx.send(Frame::Closed(reason));
    });
    Ok(rx)
}

pub fn hello(ticket: &str) -> Result<Vec<u8>> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(ticket.trim_end_matches('='))
        .map_err(|e| anyhow!("bad data ticket: {e}"))?;
    let mut hello = Vec::with_capacity(1 + bytes.len());
    hello.push(OP_HELLO);
    hello.extend_from_slice(&bytes);
    Ok(hello)
}

fn welcome_nonce(b: &[u8]) -> Result<u64> {
    if b.first() != Some(&OP_WELCOME) || b.len() < WELCOME_LEN {
        bail!("data stream rejected (reason {:?})", b.get(1));
    }
    Ok(u64::from_le_bytes(b[24..32].try_into().expect("8 bytes")))
}

/// Drops everything up to and including the first Rex message carrying the
/// stream's nonce, then passes output through.
struct SnapshotSplitter {
    marker: Vec<u8>,
    pending: Option<Vec<u8>>,
}

impl SnapshotSplitter {
    fn new(nonce: u64) -> Self {
        Self {
            marker: format!("\x1b_rex1;{nonce};").into_bytes(),
            pending: Some(Vec::new()),
        }
    }

    fn push(&mut self, bytes: &[u8]) -> Vec<Frame> {
        let Some(buf) = self.pending.as_mut() else {
            return vec![Frame::Output(bytes.to_vec())];
        };
        buf.extend_from_slice(bytes);
        let Some(start) = find(buf, &self.marker) else {
            return Vec::new();
        };
        let Some(end) = find(&buf[start..], b"\x1b\\").map(|i| start + i + 2) else {
            return Vec::new();
        };
        let json = &buf[start + self.marker.len()..end - 2];
        let size = serde_json::from_slice::<serde_json::Value>(json)
            .ok()
            .filter(|v| v["type"] == "resize")
            .and_then(|v| Some((v["cols"].as_u64()? as u16, v["rows"].as_u64()? as u16)));
        let rest = buf.split_off(end);
        self.pending = None;
        let mut frames = vec![Frame::SnapshotEnd(size)];
        if !rest.is_empty() {
            frames.push(Frame::Output(rest));
        }
        frames
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_is_opcode_then_ticket_bytes() {
        let h = hello("AAECAwQFBgcICQoLDA0ODw").unwrap();
        assert_eq!(h[0], 0x01);
        assert_eq!(&h[1..], (0u8..16).collect::<Vec<_>>());
    }

    #[test]
    fn welcome_carries_nonce_at_the_end() {
        let mut w = vec![0x81];
        w.extend([7u8; 16]);
        w.extend([0, 0, 0]);
        w.extend(60_000u32.to_le_bytes());
        w.extend(42u64.to_le_bytes());
        assert_eq!(welcome_nonce(&w).unwrap(), 42);
        assert!(welcome_nonce(&[0x82, 0x01]).is_err());
    }

    #[test]
    fn skips_snapshot_split_across_messages() {
        let mut s = SnapshotSplitter::new(9);
        assert!(s.push(b"GHOSTSNP\x00\x01binary\x1b_rex1;9;{\"type\":").is_empty());
        assert_eq!(
            s.push(b"\"resize\",\"cols\":120,\"rows\":40}\x1b\\hello"),
            vec![Frame::SnapshotEnd(Some((120, 40))), Frame::Output(b"hello".to_vec())]
        );
        assert_eq!(s.push(b"more"), vec![Frame::Output(b"more".to_vec())]);
    }

    #[test]
    fn ignores_rex_messages_with_another_nonce() {
        let mut s = SnapshotSplitter::new(9);
        assert!(s.push(b"GHOSTSNP\x1b_rex1;8;{}\x1b\\").is_empty());
        assert_eq!(s.push(b"\x1b_rex1;9;{}\x1b\\"), vec![Frame::SnapshotEnd(None)]);
    }
}
