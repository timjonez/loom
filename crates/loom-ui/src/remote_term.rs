//! Bridges a remote `loomd` session's Protocol v2 raw byte stream into a
//! full-fidelity local `loom-term` [`TerminalBackend`].

use loom_client::MultiServerPool;
use loom_core::control::SessionInputParams;
use loom_term::{RepaintCallback, TermFeeder, TermIo, TerminalBackend};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Full reset escape sequence (`RIS`), sent before replaying an init/reset chunk.
const FULL_RESET: &[u8] = b"\x1bc";

static NEXT_REMOTE_TERM_ID: AtomicU64 = AtomicU64::new(1 << 40);

struct RemoteTermIo {
    pool: Arc<MultiServerPool>,
    runtime: tokio::runtime::Handle,
    server_key: String,
    session_id: String,
    remote_sized: Arc<AtomicBool>,
}

impl TermIo for RemoteTermIo {
    fn write(&self, data: Vec<u8>) {
        let pool = self.pool.clone();
        let server_key = self.server_key.clone();
        let session_id = self.session_id.clone();
        let text = String::from_utf8_lossy(&data).into_owned();
        self.runtime.spawn(async move {
            let _: anyhow::Result<Value> = pool
                .call(
                    &server_key,
                    "session.input",
                    &SessionInputParams {
                        session_id,
                        data: text,
                    },
                )
                .await;
        });
    }

    fn resize(&self, cols: u16, rows: u16, _cell_width: u16, _cell_height: u16) {
        if cols == 0 || rows == 0 {
            return;
        }
        self.remote_sized.store(false, Ordering::Relaxed);
        let pool = self.pool.clone();
        let server_key = self.server_key.clone();
        let session_id = self.session_id.clone();
        self.runtime.spawn(async move {
            let _: anyhow::Result<Value> = pool
                .call(
                    &server_key,
                    "terminal.resize",
                    &json!({
                        "session_id": session_id,
                        "cols": cols,
                        "rows": rows,
                    }),
                )
                .await;
        });
    }
}

/// Local `loom-term` emulator fed by a remote `loomd` raw byte stream.
pub struct RemoteTerminal {
    pub backend: Mutex<TerminalBackend>,
    feeder: Mutex<TermFeeder>,
    attached: AtomicBool,
    remote_sized: Arc<AtomicBool>,
}

impl RemoteTerminal {
    pub fn new(
        pool: Arc<MultiServerPool>,
        runtime: tokio::runtime::Handle,
        server_key: String,
        session_id: String,
        on_repaint: RepaintCallback,
    ) -> Self {
        let id = NEXT_REMOTE_TERM_ID.fetch_add(1, Ordering::Relaxed);
        let remote_sized = Arc::new(AtomicBool::new(false));
        let io = Arc::new(RemoteTermIo {
            pool,
            runtime,
            server_key,
            session_id,
            remote_sized: remote_sized.clone(),
        });
        // Remote loomd's upstream Rex/PTY already answers terminal queries.
        let (backend, feeder) = TerminalBackend::new(id, on_repaint, io, false);
        Self {
            backend: Mutex::new(backend),
            feeder: Mutex::new(feeder),
            attached: AtomicBool::new(true),
            remote_sized,
        }
    }

    pub fn apply_init(&self, cols: usize, rows: usize, remote_sized: bool, bytes: &[u8]) {
        self.attached.store(true, Ordering::Relaxed);
        self.remote_sized.store(remote_sized, Ordering::Relaxed);
        let mut feeder = self.feeder.lock().expect("remote feeder lock");
        if cols > 0 && rows > 0 {
            feeder.resize(cols as u16, rows as u16);
        }
        feeder.feed(FULL_RESET);
        if !bytes.is_empty() {
            feeder.feed(bytes);
        }
    }

    pub fn apply_bytes(&self, reset: bool, bytes: &[u8]) {
        let mut feeder = self.feeder.lock().expect("remote feeder lock");
        if reset {
            feeder.feed(FULL_RESET);
        }
        if !bytes.is_empty() {
            feeder.feed(bytes);
        }
    }

    pub fn mark_closed(&self) {
        self.attached.store(false, Ordering::Relaxed);
    }

    pub fn is_attached(&self) -> bool {
        self.attached.load(Ordering::Relaxed)
    }

    pub fn is_remote_sized(&self) -> bool {
        self.remote_sized.load(Ordering::Relaxed)
    }

    /// Clears the phone-sized indicator and invalidates the cached layout size
    /// so the next rendered frame re-sends the desktop dimensions to `loomd`.
    pub fn reclaim_size(&self) {
        self.remote_sized.store(false, Ordering::Relaxed);
        self.backend
            .lock()
            .expect("remote terminal backend")
            .invalidate_size();
    }
}
