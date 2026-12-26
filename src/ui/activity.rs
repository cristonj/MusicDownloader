//! The log: each step as it happens, for whoever turns it on.
use eframe::egui::{Button, FontId, Layout, Panel, Rect, RichText, ScrollArea, Sense, Ui, pos2, vec2};

use super::{At, SMALL, bar, bold, cross, line, row_width};
use crate::{activity, app::App};

const STEP: f32 = 20.0;

pub fn show(app: &mut App, ui: &mut Ui) {
    let most = (ui.available_height() - 220.0).max(110.0);
    Panel::bottom("activity").frame(bar(ui)).resizable(true).default_size(180.0).size_range(110.0..=most).show(
        ui,
        |ui| {
            let count = activity::count();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Log").family(bold()));
                ui.with_layout(Layout::right_to_left(eframe::egui::Align::Center), |ui| {
                    if cross(ui, "Hide the log").clicked() {
                        app.prefs.show_log = false;
                    }
                    if ui.add_enabled(count > 0, Button::new("Clear")).clicked() {
                        activity::clear();
                    }
                    if ui.add_enabled(count > 0, Button::new("Copy")).clicked() {
                        ui.ctx().copy_text(activity::as_text());
                    }
                });
            });
            ui.spacing_mut().item_spacing.y = 0.0;
            let width = row_width(ui);
            ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show_rows(ui, STEP, count, |ui, range| {
                for (index, step) in range.clone().zip(activity::some(range)) {
                    let (id, area) = ui.allocate_space(vec2(width, STEP));
                    let (weak, ink) = (ui.visuals().weak_text_color(), ui.visuals().text_color());
                    let color = if step.problem { ui.visuals().error_fg_color } else { ink };
                    let font = || FontId::proportional(SMALL);
                    let from =
                        |left: f32, right: f32| Rect::from_min_max(pos2(left, area.top()), pos2(right, area.bottom()));
                    let names = area.left() + 62.0;
                    let words = names + (area.width() * 0.3).min(220.0);
                    line(ui, from(area.left(), names), At::Left, &step.at.format("%H:%M:%S").to_string(), font(), weak);
                    let cut = line(ui, from(names, words - 12.0), At::Left, &step.about, font(), weak);
                    if line(ui, from(words, area.right()), At::Left, &step.text, font(), color) || cut {
                        ui.interact(area, id.with(index), Sense::hover())
                            .on_hover_text(format!("{}\n{}", step.about, step.text).trim());
                    }
                }
            });
            if count == 0 {
                let area = ui.max_rect();
                line(
                    ui,
                    Rect::from_min_size(area.min + vec2(0.0, 34.0), vec2(area.width(), STEP)),
                    At::Left,
                    "Each step shows here as links open and songs download.",
                    FontId::proportional(SMALL),
                    ui.visuals().weak_text_color(),
                );
            }
        },
    );
}
