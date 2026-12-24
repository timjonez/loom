use crate::app::UiEvent;
use base64::Engine as _;
use eframe::egui;
use loom_client::MultiServerPool;
use loom_core::control::{FileUploadParams, FileUploadResult, SessionInputParams};
use loom_harness::manager::SessionManager;
use loom_harness::upload::MAX_UPLOAD_BYTES;
use loom_term::{TerminalMode, format_paste_bytes};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::mpsc;

const IMAGE_MIME_EXTS: &[(&str, &str)] = &[
    ("image/png", "png"),
    ("image/jpeg", "jpg"),
    ("image/webp", "webp"),
    ("image/gif", "gif"),
    ("image/bmp", "bmp"),
    ("image/tiff", "tiff"),
];

/// Reads an image from the system clipboard, returning `(encoded_bytes, file_extension)`.
///
/// Tries `wl-paste` on Wayland and `xclip` on X11 first so native compositor
/// clipboards work without extra `arboard` features, then falls back to `arboard`
/// (encoding RGBA pixels to PNG).
pub fn read_clipboard_image() -> Option<(Vec<u8>, &'static str)> {
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("WAYLAND_DISPLAY").is_some()
            && let Some(img) = read_via_wl_paste()
        {
            return Some(img);
        }
        if std::env::var_os("DISPLAY").is_some()
            && let Some(img) = read_via_xclip()
        {
            return Some(img);
        }
    }

    read_via_arboard()
}

#[cfg(target_os = "linux")]
fn read_via_wl_paste() -> Option<(Vec<u8>, &'static str)> {
    let types_out = std::process::Command::new("wl-paste")
        .arg("--list-types")
        .output()
        .ok()?;
    if !types_out.status.success() {
        return None;
    }
    let types = String::from_utf8_lossy(&types_out.stdout);
    if let Some((mime, ext)) = IMAGE_MIME_EXTS.iter().copied().find(|(m, _)| {
        types.lines().any(|line| line.trim() == *m)
    }) {
        let data_out = std::process::Command::new("wl-paste")
            .args(["--type", mime])
            .output()
            .ok()?;
        if data_out.status.success() && !data_out.stdout.is_empty() {
            return Some((data_out.stdout, ext));
        }
    }

    if types.lines().any(|line| line.trim() == "text/html") {
        let html_out = std::process::Command::new("wl-paste")
            .args(["--type", "text/html"])
            .output()
            .ok()?;
        if html_out.status.success() {
            let html = String::from_utf8_lossy(&html_out.stdout);
            if let Some(img) = loom_term::extract_html_data_image(&html) {
                return Some(img);
            }
        }
    }

    None
}

#[cfg(target_os = "linux")]
fn read_via_xclip() -> Option<(Vec<u8>, &'static str)> {
    let out = std::process::Command::new("xclip")
        .args(["-selection", "clipboard", "-t", "image/png", "-o"])
        .output()
        .ok()?;
    if out.status.success() && !out.stdout.is_empty() {
        return Some((out.stdout, "png"));
    }

    let html_out = std::process::Command::new("xclip")
        .args(["-selection", "clipboard", "-t", "text/html", "-o"])
        .output()
        .ok()?;
    if html_out.status.success() {
        let html = String::from_utf8_lossy(&html_out.stdout);
        if let Some(img) = loom_term::extract_html_data_image(&html) {
            return Some(img);
        }
    }

    None
}

fn read_via_arboard() -> Option<(Vec<u8>, &'static str)> {
    use image::ImageEncoder;
    let mut clipboard = arboard::Clipboard::new().ok()?;
    let img = clipboard.get_image().ok()?;
    let width = u32::try_from(img.width).ok()?;
    let height = u32::try_from(img.height).ok()?;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            &img.bytes,
            width,
            height,
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some((png, "png"))
}

/// Bytes per `file.upload` message. Base64 grows this by a third, which stays
/// well under the server's 1 MiB message limit.
const UPLOAD_CHUNK: usize = 512 * 1024;

/// Uploads larger than this show a banner while they run.
const SLOW_UPLOAD: u64 = 2 * 1024 * 1024;

/// Turns a failed server call into text for the user.
pub fn remote_error(e: &anyhow::Error) -> String {
    let e = format!("{e:#}");
    if e.contains("unknown method") {
        "update Loom on that machine first".into()
    } else {
        e
    }
}

/// The machine a session's terminal runs on.
#[derive(Clone)]
pub enum PasteTarget {
    Local(Arc<SessionManager>),
    Server {
        pool: Arc<MultiServerPool>,
        key: String,
        name: String,
    },
}

impl PasteTarget {
    /// Sends raw input to the session's terminal.
    pub async fn write(&self, session_id: &str, data: Vec<u8>) -> anyhow::Result<()> {
        match self {
            Self::Local(manager) => manager.write_input(session_id, data),
            Self::Server { pool, key, .. } => {
                let params = SessionInputParams {
                    session_id: session_id.to_string(),
                    data: String::from_utf8_lossy(&data).into_owned(),
                };
                pool.call::<_, serde_json::Value>(key, "session.input", &params).await?;
                Ok(())
            }
        }
    }
}

/// Copies `src` to a server and returns its path there.
async fn upload(
    pool: &MultiServerPool,
    key: &str,
    name: &str,
    mut src: impl AsyncRead + Unpin,
) -> anyhow::Result<String> {
    let mut upload_id = None;
    let mut offset = 0;
    loop {
        let mut chunk = Vec::with_capacity(UPLOAD_CHUNK);
        (&mut src).take(UPLOAD_CHUNK as u64).read_to_end(&mut chunk).await?;
        let last = chunk.len() < UPLOAD_CHUNK;
        let res: FileUploadResult = pool
            .call(
                key,
                "file.upload",
                &FileUploadParams {
                    upload_id,
                    name: name.to_string(),
                    offset,
                    data_b64: base64::engine::general_purpose::STANDARD.encode(&chunk),
                },
            )
            .await?;
        if last {
            return Ok(res.path);
        }
        upload_id = Some(res.upload_id);
        offset = res.size;
    }
}

/// Saves `bytes` to a temporary file on the session's machine and pastes the
/// resulting path into the session.
pub async fn deliver_bytes_to_session(
    target: PasteTarget,
    session_id: String,
    mode: TerminalMode,
    bytes: Vec<u8>,
    ext: &str,
    tx: mpsc::Sender<UiEvent>,
    ctx: egui::Context,
) {
    let filename = format!("loom-paste-{}.{ext}", uuid::Uuid::new_v4());
    let result = async {
        let path = match &target {
            PasteTarget::Local(_) => {
                let path = std::env::temp_dir().join(&filename);
                tokio::fs::write(&path, &bytes).await?;
                path.to_string_lossy().into_owned()
            }
            PasteTarget::Server { pool, key, .. } => {
                upload(pool, key, &filename, bytes.as_slice()).await?
            }
        };
        target.write(&session_id, format_paste_bytes(&path, mode)).await
    }
    .await;
    if let Err(e) = result {
        let _ = tx
            .send(UiEvent::Banner(format!("Paste failed: {}", remote_error(&e))))
            .await;
        ctx.request_repaint();
    }
}

/// Pastes the path of a local file (e.g. from drag-and-drop) into a session,
/// copying the file over first if the session runs on another machine.
pub async fn deliver_file_to_session(
    target: PasteTarget,
    session_id: String,
    mode: TerminalMode,
    path: PathBuf,
    tx: mpsc::Sender<UiEvent>,
    ctx: egui::Context,
) {
    let mut done = None;
    let result = async {
        let path = match &target {
            PasteTarget::Local(_) => path.to_string_lossy().into_owned(),
            PasteTarget::Server { pool, key, name } => {
                let file = tokio::fs::File::open(&path).await?;
                let meta = file.metadata().await?;
                if !meta.is_file() {
                    anyhow::bail!("only files can be sent to {name}, not folders");
                }
                if meta.len() > MAX_UPLOAD_BYTES {
                    anyhow::bail!("files over {} MB can't be sent", MAX_UPLOAD_BYTES / 1024 / 1024);
                }
                let filename = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if meta.len() > SLOW_UPLOAD {
                    let _ = tx
                        .send(UiEvent::Banner(format!("Sending {filename} to {name}…")))
                        .await;
                    ctx.request_repaint();
                    done = Some(format!("Sent {filename} to {name}."));
                }
                upload(pool, key, &filename, file).await?
            }
        };
        target.write(&session_id, format_paste_bytes(&path, mode)).await
    }
    .await;
    let banner = match result {
        Ok(()) => done,
        Err(e) => Some(format!("Drop failed: {}", remote_error(&e))),
    };
    if let Some(msg) = banner {
        let _ = tx.send(UiEvent::Banner(msg)).await;
        ctx.request_repaint();
    }
}
