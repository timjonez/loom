mod app;
mod clipboard;
mod omarchy;
mod theme;
mod views;
mod widgets;

use app::LoomApp;
use eframe::egui;

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt::init();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 820.0])
            .with_title("Loom"),
        ..Default::default()
    };
    eframe::run_native(
        "Loom",
        options,
        Box::new(|cc| Ok(Box::new(LoomApp::new(cc.egui_ctx.clone())))),
    )
}
