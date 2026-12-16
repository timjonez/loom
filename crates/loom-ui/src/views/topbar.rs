use crate::app::{LoomApp, Tab};
use crate::theme::Palette;
use crate::widgets::{primary_button, secondary_button};
use eframe::egui::{self, CornerRadius, Pos2, RichText, Stroke};
use loom_core::models::SessionStatus;

pub fn render_topbar(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let active = app.active_sessions();
    let needs_you_count = active
        .iter()
        .filter(|s| s.status == SessionStatus::NeedsYou)
        .count();
    let inbox_count = active
        .iter()
        .filter(|s| {
            matches!(
                s.status,
                SessionStatus::NeedsYou | SessionStatus::Ready | SessionStatus::Failed
            )
        })
        .count();
    let unit_count = app.active_units().len();

    ui.horizontal_centered(|ui| {
        let (icon_rect, _) =
            ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
        paint_loom_mark(ui.painter(), icon_rect, p);
        ui.add_space(4.0);
        ui.label(RichText::new("Loom").size(16.0).strong().color(p.text));
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);

        egui::Frame::NONE
            .fill(p.bg)
            .stroke(Stroke::new(1.0_f32, p.border_subtle))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin::symmetric(4, 3))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                nav_btn(ui, app, Tab::Board, "Board", Some(unit_count), false, p);
                nav_btn(
                    ui,
                    app,
                    Tab::Inbox,
                    "Inbox",
                    Some(inbox_count),
                    needs_you_count > 0,
                    p,
                );
                nav_btn(ui, app, Tab::Graph, "Graph", None, false, p);
                nav_btn(ui, app, Tab::Tracker, "Tracker", None, false, p);
            });

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if primary_button(ui, "+ Unit", p)
                .on_hover_text("New unit of work (Ctrl+N)")
                .clicked()
            {
                app.open_new_unit(None);
            }
            if secondary_button(ui, "Hosts", p).clicked() {
                app.show_hosts_modal = !app.show_hosts_modal;
                if app.show_hosts_modal {
                    app.check_rex_hosts();
                }
            }
        });
    });
}

fn nav_btn(
    ui: &mut egui::Ui,
    app: &mut LoomApp,
    tab: Tab,
    label: &str,
    badge: Option<usize>,
    urgent: bool,
    p: &Palette,
) {
    let active = app.tab == tab;
    let fill = if active { p.elevated } else { egui::Color32::TRANSPARENT };
    let stroke = if active {
        Stroke::new(1.0_f32, p.border)
    } else {
        Stroke::NONE
    };
    let text_col = if active { p.text } else { p.text_muted };

    let mut job = egui::text::LayoutJob::default();
    job.append(
        label,
        0.0,
        egui::TextFormat {
            font_id: egui::FontId::proportional(12.5),
            color: text_col,
            ..Default::default()
        },
    );
    if let Some(n) = badge.filter(|&n| n > 0) {
        let badge_col = if urgent {
            p.needs_you
        } else if active {
            p.text_secondary
        } else {
            p.text_muted
        };
        job.append(
            &format!("  {n}"),
            0.0,
            egui::TextFormat {
                font_id: egui::FontId::proportional(11.5),
                color: badge_col,
                ..Default::default()
            },
        );
    }

    let btn = egui::Button::new(job)
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(6));
    if ui.add(btn).clicked() {
        app.tab = tab;
        if tab == Tab::Board {
            app.open_unit_id = None;
        }
    }
}

fn paint_loom_mark(painter: &egui::Painter, rect: egui::Rect, p: &Palette) {
    let c = rect.center();
    let top = Pos2::new(c.x, rect.top() + 3.5);
    let left = Pos2::new(rect.left() + 3.5, rect.bottom() - 3.5);
    let right = Pos2::new(rect.right() - 3.5, rect.bottom() - 3.5);
    painter.line_segment([top, left], Stroke::new(1.5_f32, p.text_muted));
    painter.line_segment([top, right], Stroke::new(1.5_f32, p.text_muted));
    painter.circle_filled(top, 3.0, p.accent);
    painter.circle_filled(left, 2.5, p.ready);
    painter.circle_filled(right, 2.5, p.working);
}
