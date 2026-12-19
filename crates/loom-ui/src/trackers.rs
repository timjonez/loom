use crate::theme::Palette;
use eframe::egui::Color32;
use loom_tracker::TrackerRegistry;
use loom_tracker_huly::HulyPlugin;
use loom_tracker_linear::LinearPlugin;
use std::sync::OnceLock;

/// Every tracker plugin built into Loom. Register new plugins here.
pub fn registry() -> &'static TrackerRegistry {
    static REGISTRY: OnceLock<TrackerRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| TrackerRegistry::new().with(LinearPlugin).with(HulyPlugin))
}

/// Badge `(text, background)` colors for a provider, alternating by
/// registration order so neighboring plugins stay distinguishable.
pub fn provider_colors(provider: &str, p: &Palette) -> (Color32, Color32) {
    match registry().position(provider) {
        Some(i) if i % 2 == 0 => (p.working, p.working_soft),
        _ => (p.accent, p.accent_soft),
    }
}
