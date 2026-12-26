//! Charts and search results, one column per service.
use std::collections::HashSet;

use eframe::egui::{
    self, Button, CentralPanel, FontId, Layout, Rect, RichText, ScrollArea, Sense, Ui, UiBuilder, pos2, vec2,
};

use super::{ART, At, BODY, ROW, SMALL, bar, bold, busy, cover, line, tab, title_lines};
use crate::{
    app::{App, Column},
    feed::PROVIDERS,
    model::{Provider, Track, duration_label},
};

pub fn show(app: &mut App, ui: &mut Ui) {
    CentralPanel::default().frame(bar(ui)).show(ui, |ui| {
        let wide = ui.available_width() >= 1080.0;
        ui.horizontal(|ui| {
            if app.query.is_empty() {
                ui.label(RichText::new("Popular now").family(bold()));
            } else {
                ui.label(RichText::new(format!("Results for “{}”", crate::util::clip(&app.query, 50))).family(bold()));
                if ui.button("Show charts").clicked() {
                    app.search(String::new());
                }
            }
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Refresh").clicked() {
                    let one = app.browse_one;
                    for provider in PROVIDERS.into_iter().filter(|&provider| wide || one == provider) {
                        app.load_column(provider, true);
                    }
                }
                if !wide {
                    for provider in PROVIDERS.into_iter().rev() {
                        if tab(ui, app.browse_one == provider, column_name(provider)) {
                            app.browse_one = provider;
                        }
                    }
                }
            });
        });
        ui.separator();
        let listed = app.tracks.iter().map(|track| track.id).chain(app.opened.iter().copied()).collect();
        if wide {
            ui.spacing_mut().item_spacing.x = 16.0;
            ui.columns(PROVIDERS.len(), |columns| {
                for (ui, provider) in columns.iter_mut().zip(PROVIDERS) {
                    column(app, ui, provider, &listed);
                }
            });
        } else {
            column(app, ui, app.browse_one, &listed);
        }
    });
}
/// Jamendo's songs share a column with the Internet Archive's albums.
fn column_name(provider: Provider) -> &'static str {
    if provider == Provider::Archive { "Free music" } else { provider.name() }
}
fn column(app: &mut App, ui: &mut Ui, provider: Provider, listed: &HashSet<u64>) {
    let name = column_name(provider);
    if !app.columns.contains_key(&provider) {
        app.load_column(provider, false);
    }
    // Out of the map while shown, so its rows can be read as the app changes.
    let Some(content) = app.columns.remove(&provider) else { return };
    let mut again = false;
    match &content {
        Column::Loading => {
            ui.horizontal(|ui| {
                ui.label(RichText::new(name).family(bold()));
                busy(ui);
            });
        }
        Column::Failed(error) => {
            ui.label(RichText::new(name).family(bold()));
            ui.colored_label(ui.visuals().error_fg_color, error);
            again = ui.button("Try again").clicked();
        }
        Column::Ready(feed) => {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    // The Archive lists whole albums, each opened by itself.
                    if provider != Provider::Archive
                        && ui
                            .add_enabled(
                                feed.tracks.iter().any(|track| !listed.contains(&track.id)),
                                Button::new("Add all"),
                            )
                            .clicked()
                    {
                        app.add(feed.tracks.iter().filter(|track| !listed.contains(&track.id)).cloned().collect());
                    }
                    let (_, heading) = ui.allocate_space(vec2(ui.available_width(), 38.0));
                    let (top, below) = heading.split_top_bottom_at_fraction(0.55);
                    line(ui, top, At::Left, name, FontId::new(BODY, bold()), ui.visuals().text_color());
                    let weak = ui.visuals().weak_text_color();
                    line(ui, below, At::Left, &feed.title, FontId::proportional(SMALL), weak);
                });
            });
            if feed.tracks.is_empty() {
                ui.weak("Nothing found.");
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            ScrollArea::vertical().id_salt(provider).auto_shrink(false).show_rows(
                ui,
                ROW,
                feed.tracks.len(),
                |ui, range| {
                    for track in &feed.tracks[range] {
                        row(app, ui, track, listed.contains(&track.id));
                    }
                },
            );
        }
    }
    if again {
        app.load_column(provider, true);
    } else {
        app.columns.entry(provider).or_insert(content);
    }
}
fn row(app: &mut App, ui: &mut Ui, track: &Track, added: bool) {
    let (_, area) = ui.allocate_space(vec2(ui.available_width(), ROW));
    let ui = &mut ui.new_child(UiBuilder::new().id_salt(track.id).max_rect(area));
    let hovered = ui.rect_contains_pointer(area);
    let art = Rect::from_min_size(pos2(area.left(), area.center().y - ART / 2.0), vec2(ART, ART));
    if cover(app, ui, art, track, true, hovered).clicked() {
        app.toggle_preview(track);
    }
    let button = Rect::from_min_size(pos2(area.right() - 64.0, area.center().y - 14.0), vec2(58.0, 28.0));
    let face = ui.scope_builder(UiBuilder::new().id_salt(("add", track.id)).max_rect(button), |ui| {
        let label = RichText::new(if added { "Added" } else { "Add" }).size(SMALL);
        ui.add_enabled_ui(!added, |ui| ui.add_sized(button.size(), Button::new(label))).inner
    });
    if face.inner.clicked() {
        app.add_found(track.clone());
    }
    let weak = ui.visuals().weak_text_color();
    let mut length = Rect::from_min_size(pos2(button.left() - 48.0, area.top()), vec2(40.0, area.height()));
    if track.duration.is_some() {
        line(ui, length, At::Right, &duration_label(track.duration), FontId::proportional(SMALL), weak);
    } else {
        length.min.x = button.left();
    }
    let names = Rect::from_min_max(pos2(art.right() + 10.0, area.top()), pos2(length.left() - 8.0, area.bottom()));
    let about = match &track.license {
        Some(license) if track.artist.is_empty() => license.clone(),
        Some(license) => format!("{license} · {}", track.artist),
        None => track.artist.clone(),
    };
    if title_lines(ui, names, &track.title, &about, weak) {
        ui.interact(names, ui.scope_id().with(("names", track.id)), Sense::hover())
            .on_hover_text(format!("{}\n{about}", track.title));
    }
}
