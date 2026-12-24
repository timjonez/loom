mod app;
mod clipboard;
mod daemon;
mod keys;
mod omarchy;
mod remote_term;
mod theme;
mod trackers;
mod views;
mod widgets;

use app::LoomApp;
use eframe::egui;
use std::sync::Arc;

const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/logo/loom-icon-256.png");

fn load_app_icon() -> Option<Arc<egui::IconData>> {
    let img = image::load_from_memory(APP_ICON_PNG).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(Arc::new(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    }))
}

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt::init();
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 820.0])
        .with_title("Loom")
        .with_app_id("Loom");
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Loom",
        options,
        Box::new(|cc| Ok(Box::new(LoomApp::new(cc.egui_ctx.clone())))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_app_icon_decodes_cleanly() {
        let icon = load_app_icon().expect("embedded loom-icon-256.png should decode");
        assert_eq!(icon.width, 256);
        assert_eq!(icon.height, 256);
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    }
}
