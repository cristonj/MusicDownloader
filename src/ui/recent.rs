//! What was saved, by day, with each playlist or album as one row.
use eframe::egui::{
    self, Button, CentralPanel, FontId, Layout, Rect, RichText, ScrollArea, Sense, Stroke, Ui, UiBuilder, WidgetInfo,
    pos2, vec2,
};

use super::{ART, At, BODY, ROW, Role, SMALL, bar, bold, cover, draw_cross, icon, line, row_width, title_lines};
use crate::{
    app::{App, reveal},
    model::duration_label,
    recent::{Row, day_label},
};

enum Act {
    Toggle(usize),
    Play(usize),
    Show(usize),
    Again(usize),
    Forget(usize),
    Check(usize),
}
pub fn show(app: &mut App, ui: &mut Ui) {
    CentralPanel::default().frame(bar(ui)).show(ui, |ui| {
        if app.recent.saved.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() / 2.0 - 40.0).max(0.0));
                ui.label(RichText::new("Nothing saved yet").family(bold()).size(17.0));
                ui.weak("Everything you download is listed here, newest first.");
            });
            return;
        }
        ui.horizontal(|ui| {
            let find = egui::TextEdit::singleline(&mut app.recent.find).hint_text("Find by song, artist, or playlist");
            ui.add_sized([320.0, 30.0], find.margin(egui::Margin::symmetric(8, 6)));
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if !app.recent.clearing {
                    app.recent.clearing =
                        ui.button("Clear list").on_hover_text("Forget this list. The files stay.").clicked();
                    return;
                }
                if ui.button("Keep it").clicked() {
                    app.recent.clearing = false;
                }
                if ui.button("Forget all").clicked() {
                    let result = app.recent.forget(None);
                    app.report(result);
                }
                ui.weak("The files stay.");
            });
        });
        ui.separator();
        let rows = app.recent.take_rows();
        if rows.is_empty() {
            ui.weak("Nothing matches.");
        }
        let mut act = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        let width = row_width(ui);
        ScrollArea::vertical().auto_shrink(false).show_rows(ui, ROW, rows.len(), |ui, range| {
            for row in &rows[range] {
                let (_, area) = ui.allocate_space(vec2(width, ROW));
                match *row {
                    Row::Day(day) => {
                        let text = Rect::from_min_max(area.min + vec2(4.0, 14.0), area.max);
                        line(ui, text, At::Left, &day_label(day), FontId::new(BODY, bold()), ui.visuals().text_color());
                    }
                    Row::Group { newest, count, open } => group(app, ui, area, newest, count, open, &mut act),
                    Row::Track { index, inside } => track(app, ui, area, index, inside, &mut act),
                }
            }
        });
        app.recent.put_rows(rows);
        match act {
            Some(Act::Toggle(index)) => app.recent.toggle(index),
            Some(Act::Play(index)) => {
                let track = app.recent.saved[index].playing();
                app.toggle_preview(&track);
            }
            Some(Act::Show(index)) => reveal(app.recent.saved[index].path()),
            Some(Act::Again(index)) => {
                if let Some(track) = app.recent.saved[index].again() {
                    app.download_again(track);
                }
            }
            Some(Act::Check(index)) => {
                if let Some(link) = app.recent.saved[index].track().collection_url.clone() {
                    app.check_playlist(link);
                }
            }
            Some(Act::Forget(index)) => {
                let result = app.recent.forget(Some(index));
                app.report(result);
            }
            None => {}
        }
    });
}
/// The trailing button, in the same place on every row.
fn action(ui: &mut Ui, area: Rect, label: &str) -> bool {
    action_before(ui, area, 0.0, label)
}
fn action_before(ui: &mut Ui, area: Rect, back: f32, label: &str) -> bool {
    let area = area.translate(vec2(-back, 0.0));
    let face = Rect::from_min_size(pos2(area.right() - 158.0, area.center().y - 13.0), vec2(112.0, 26.0));
    let button = Button::new(RichText::new(label).size(SMALL));
    ui.scope_builder(UiBuilder::new().max_rect(face), |ui| {
        ui.spacing_mut().interact_size.y = 26.0;
        ui.add_sized(face.size(), button).clicked()
    })
    .inner
}
fn group(app: &mut App, ui: &mut Ui, area: Rect, newest: usize, count: usize, open: bool, act: &mut Option<Act>) {
    let saved = &mut app.recent.saved[newest];
    let name = saved.track().collection.clone().unwrap_or_default();
    let ui = &mut ui.new_child(UiBuilder::new().id_salt(("group", saved.track().id)).max_rect(area));
    let response = ui.interact(area, ui.scope_id().with("row"), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, open, &name));
    if ui.rect_contains_pointer(area) || response.has_focus() {
        ui.painter().rect_filled(area, 4.0, ui.visuals().widgets.inactive.weak_bg_fill.gamma_multiply(0.5));
    }
    // Points down when its tracks are showing.
    let middle = pos2(area.left() + 16.0, area.center().y);
    let points = if open {
        [vec2(-4.0, -2.0), vec2(0.0, 2.0), vec2(4.0, -2.0)]
    } else {
        [vec2(-2.0, -4.0), vec2(2.0, 0.0), vec2(-2.0, 4.0)]
    };
    let points = points.map(|offset| middle + offset).to_vec();
    ui.painter().add(egui::Shape::line(points, Stroke::new(1.4, ui.visuals().text_color())));
    let art = Rect::from_min_size(pos2(area.left() + 32.0, area.center().y - ART / 2.0), vec2(ART, ART));
    match saved.track().artwork.as_deref().and_then(|url| app.art.get(url)) {
        Some(texture) => egui::Image::new((texture, art.size())).corner_radius(3.0).paint_at(ui, art),
        None => _ = ui.painter().rect_filled(art, 3.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
    }
    if saved.found() && action(ui, area, "Show in folder") {
        *act = Some(Act::Show(newest));
    }
    if saved.track().collection_url.is_some() && action_before(ui, area, 120.0, "Check for new") {
        *act = Some(Act::Check(newest));
    }
    let names = Rect::from_min_max(pos2(art.right() + 12.0, area.top()), pos2(area.right() - 290.0, area.bottom()));
    let below = format!("{count} track{}", if count == 1 { "" } else { "s" });
    title_lines(ui, names, &name, &below, ui.visuals().weak_text_color());
    if response.clicked() {
        *act = Some(Act::Toggle(newest));
    }
}
fn track(app: &mut App, ui: &mut Ui, area: Rect, index: usize, inside: bool, act: &mut Option<Act>) {
    let found = app.recent.saved[index].found();
    let again = !found && app.recent.saved[index].again().is_some();
    let track = app.recent.saved[index].track().clone();
    let ui = &mut ui.new_child(UiBuilder::new().id_salt(track.id).max_rect(area));
    let left = area.left() + if inside { 72.0 } else { 32.0 };
    let art = Rect::from_min_size(pos2(left, area.center().y - ART / 2.0), vec2(ART, ART));
    let hovered = ui.rect_contains_pointer(area);
    if cover(app, ui, art, &track, found, hovered).clicked() && found {
        *act = Some(Act::Play(index));
    }
    let remove = Rect::from_center_size(pos2(area.right() - 21.0, area.center().y), vec2(26.0, 26.0));
    if icon(ui, remove, ui.scope_id().with("forget"), "Remove from this list", draw_cross).clicked() {
        *act = Some(Act::Forget(index));
    }
    if found && action(ui, area, "Show file") {
        *act = Some(Act::Show(index));
    } else if again && action(ui, area, "Download again") {
        *act = Some(Act::Again(index));
    }
    let weak = ui.visuals().weak_text_color();
    let length = Rect::from_min_size(pos2(area.right() - 222.0, area.top()), vec2(52.0, area.height()));
    line(ui, length, At::Right, &duration_label(track.duration), FontId::proportional(SMALL), weak);
    let names = Rect::from_min_max(pos2(art.right() + 12.0, area.top()), pos2(length.left() - 8.0, area.bottom()));
    if found {
        title_lines(ui, names, &track.title, &track.artist, weak);
    } else {
        title_lines(ui, names, &track.title, "Moved or deleted", ui.visuals().warn_fg_color);
    }
}
