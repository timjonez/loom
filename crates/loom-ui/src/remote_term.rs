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
    feeder: Arc<Mutex<TermFeeder>>,
    seen_inband_resize: Arc<AtomicBool>,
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
        let feeder = self.feeder.clone();
        let seen_inband_resize = self.seen_inband_resize.clone();
        self.runtime.spawn(async move {
            let res: anyhow::Result<Value> = pool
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
            // Backwards-compatibility fallback for older loomd servers that
            // don't emit in-band cols/rows on terminal.bytes.
            if res.is_ok() && !seen_inband_resize.load(Ordering::Relaxed) {
                feeder.lock().expect("remote feeder lock").resize(cols, rows);
            }
        });
    }
}

/// Local `loom-term` emulator fed by a remote `loomd` raw byte stream.
pub struct RemoteTerminal {
    pub backend: Mutex<TerminalBackend>,
    feeder: Arc<Mutex<TermFeeder>>,
    attached: AtomicBool,
    remote_sized: Arc<AtomicBool>,
    seen_inband_resize: Arc<AtomicBool>,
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
        let seen_inband_resize = Arc::new(AtomicBool::new(false));
        struct DeferredIo {
            inner: Mutex<Option<Arc<RemoteTermIo>>>,
        }
        impl TermIo for DeferredIo {
            fn write(&self, data: Vec<u8>) {
                if let Some(io) = self.inner.lock().expect("remote io").as_ref() {
                    io.write(data);
                }
            }
            fn resize(&self, cols: u16, rows: u16, cw: u16, ch: u16) {
                if let Some(io) = self.inner.lock().expect("remote io").as_ref() {
                    io.resize(cols, rows, cw, ch);
                }
            }
        }
        let deferred_io = Arc::new(DeferredIo {
            inner: Mutex::new(None),
        });
        // Remote loomd's upstream Rex/PTY already answers terminal queries.
        let (mut backend, feeder) =
            TerminalBackend::new(id, on_repaint, deferred_io.clone(), false);
        backend.set_deferred_resize(true);
        let feeder = Arc::new(Mutex::new(feeder));
        *deferred_io.inner.lock().expect("remote io") = Some(Arc::new(RemoteTermIo {
            pool,
            runtime,
            server_key,
            session_id,
            remote_sized: remote_sized.clone(),
            feeder: feeder.clone(),
            seen_inband_resize: seen_inband_resize.clone(),
        }));
        Self {
            backend: Mutex::new(backend),
            feeder,
            attached: AtomicBool::new(true),
            remote_sized,
            seen_inband_resize,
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

    pub fn apply_bytes(
        &self,
        reset: bool,
        resize: Option<(usize, usize)>,
        bytes: &[u8],
    ) {
        let mut feeder = self.feeder.lock().expect("remote feeder lock");
        if let Some((cols, rows)) = resize {
            self.seen_inband_resize.store(true, Ordering::Relaxed);
            if cols > 0 && rows > 0 {
                feeder.resize(cols as u16, rows as u16);
            }
        }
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
