use crate::app::UiEvent;
use eframe::egui;
use loom_core::hosts::ssh_exec_args;
use loom_core::models::{Host, HostKind};
use loom_harness::manager::SessionManager;
use loom_term::{TerminalMode, format_paste_bytes};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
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

/// Saves `bytes` to a temporary file on `host` (local or via multiplexed SSH)
/// and pastes the resulting path into `session_id`.
pub async fn deliver_bytes_to_session(
    manager: Arc<SessionManager>,
    session_id: String,
    host: Host,
    mode: TerminalMode,
    bytes: Vec<u8>,
    ext: &str,
    tx: mpsc::Sender<UiEvent>,
    ctx: egui::Context,
) {
    let filename = format!("loom-paste-{}.{ext}", uuid::Uuid::new_v4());
    let result = match host.kind {
        HostKind::Local => {
            let path = std::env::temp_dir().join(&filename);
            tokio::fs::write(&path, &bytes)
                .await
                .map(|_| path.to_string_lossy().into_owned())
                .map_err(anyhow::Error::from)
        }
        HostKind::Ssh => {
            let remote_path = format!("/tmp/{filename}");
            upload_via_ssh(&host, &remote_path, &bytes)
                .await
                .map(|_| remote_path)
        }
    };

    match result {
        Ok(path) => {
            let payload = format_paste_bytes(&path, mode);
            if let Err(e) = manager.write_input(&session_id, payload) {
                let _ = tx
                    .send(UiEvent::Banner(format!("Paste failed: {e:#}")))
                    .await;
                ctx.request_repaint();
            }
        }
        Err(e) => {
            let _ = tx
                .send(UiEvent::Banner(format!(
                    "Failed to paste image to {}: {e:#}",
                    host.name
                )))
                .await;
            ctx.request_repaint();
        }
    }
}

/// Pastes a local file (e.g. from drag-and-drop) into `session_id`, uploading it
/// first if `host` is remote.
pub async fn deliver_file_to_session(
    manager: Arc<SessionManager>,
    session_id: String,
    host: Host,
    mode: TerminalMode,
    path: PathBuf,
    tx: mpsc::Sender<UiEvent>,
    ctx: egui::Context,
) {
    match host.kind {
        HostKind::Local => {
            let payload = format_paste_bytes(&path.to_string_lossy(), mode);
            if let Err(e) = manager.write_input(&session_id, payload) {
                let _ = tx
                    .send(UiEvent::Banner(format!("Drop failed: {e:#}")))
                    .await;
                ctx.request_repaint();
            }
        }
        HostKind::Ssh => match tokio::fs::read(&path).await {
            Ok(bytes) => {
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric()))
                    .unwrap_or("bin");
                deliver_bytes_to_session(manager, session_id, host, mode, bytes, ext, tx, ctx)
                    .await;
            }
            Err(e) => {
                let _ = tx
                    .send(UiEvent::Banner(format!(
                        "Failed to read dropped file {}: {e}",
                        path.display()
                    )))
                    .await;
                ctx.request_repaint();
            }
        },
    }
}

async fn upload_via_ssh(host: &Host, remote_path: &str, bytes: &[u8]) -> anyhow::Result<()> {
    let remote_cmd = format!("cat > '{remote_path}'");
    let args = ssh_exec_args(host, &remote_cmd)
        .ok_or_else(|| anyhow::anyhow!("missing SSH target for {}", host.name))?;
    let mut child = tokio::process::Command::new("ssh")
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(bytes).await?;
        stdin.shutdown().await?;
    }
    let output = child.wait_with_output().await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("ssh upload failed: {}", stderr.trim());
    }
    Ok(())
}
