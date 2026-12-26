//! The download list, and everything known about one track in it.
use std::collections::HashSet;

use eframe::egui::{
    self, Button, CentralPanel, FontId, Grid, Key, Label, Layout, Panel, Rect, RichText, Role, ScrollArea, Sense, Ui,
    UiBuilder, WidgetInfo, pos2, vec2,
};

use super::{
    ART, At, BODY, ROW, SMALL, bold, busy, cover, cross, draw_cross, icon, line, playing, row_width, tick, tick_some,
    title_lines, transport,
};
use crate::{
    app::{App, Range, Sources, reveal},
    catalog::SourceChoice,
    model::{Status, Track, duration_label},
    quality::{Measurement, khz, score, verdict},
};

enum Act {
    Open(u64),
    Remove(u64),
    Retry(u64),
    Play(u64),
}
pub fn show(app: &mut App, ui: &mut Ui) {
    if let Some(id) = app.open {
        match app.tracks.iter().find(|track| track.id == id).cloned() {
            // Side by side only where both are readable.
            Some(track) if ui.available_width() < 760.0 => {
                CentralPanel::default().frame(super::bar(ui)).show(ui, |ui| details(app, ui, &track));
                return;
            }
            Some(track) => {
                Panel::right("details")
                    .resizable(true)
                    .default_size(344.0)
                    .size_range(320.0..=460.0)
                    .show(ui, |ui| details(app, ui, &track));
            }
            None => app.open = None,
        }
    }
    CentralPanel::default().frame(super::bar(ui)).show(ui, |ui| {
        if app.tracks.is_empty() && app.opening == 0 {
            return empty(ui);
        }
        header(app, ui);
        ui.separator();
        list(app, ui);
    });
}
fn empty(ui: &mut Ui) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() / 2.0 - 60.0).max(0.0));
        ui.label(RichText::new("Nothing to download yet").family(bold()).size(17.0));
        ui.weak("Paste a link to a song, album, or playlist. You can also search above, or drop audio files here.");
        ui.add_space(4.0);
        ui.weak("YouTube · SoundCloud · Bandcamp · Spotify · Apple Music · Amazon Music · direct audio links");
    });
}
fn header(app: &mut App, ui: &mut Ui) {
    ui.horizontal(|ui| {
        // What is saved already takes no part in choosing what to download.
        let left = || app.tracks.iter().filter(|track| track.status != Status::Done);
        let (total, chosen) = (left().count(), left().filter(|track| track.selected).count());
        let done = app.tracks.len() - total;
        let seconds: f64 = left().filter(|track| track.selected).filter_map(|track| track.duration).sum();
        let mut all = total > 0 && chosen == total;
        ui.add_space(8.0);
        let some = chosen > 0 && chosen < total;
        if ui.add_enabled_ui(total > 0, |ui| tick_some(ui, &mut all, some, "")).inner.clicked() {
            app.tracks.iter_mut().for_each(|track| track.selected = all);
        }
        let tracks = format!("{total} track{}", if total == 1 { "" } else { "s" });
        let count = if chosen == total { tracks } else { format!("{chosen} of {tracks} selected") };
        let length = if seconds > 0.0 { format!(", {}", duration_label(Some(seconds))) } else { String::new() };
        ui.label(match (total, done) {
            (0, 0) => String::new(),
            (0, _) => "All saved".into(),
            _ => format!("{count}{length}"),
        });
        if done > 0 && total > 0 {
            ui.weak(format!("{done} saved"));
        }

        let finding = app.tracks.iter().filter(|track| track.status == Status::Matching).count();
        if app.opening > 0 || finding > 0 {
            busy(ui);
            ui.label(if finding > 0 { format!("Finding audio for {finding}") } else { "Opening link".into() });
            if ui.button("Stop").clicked() {
                app.stop_adding();
            }
        }
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(app.tracks.iter().any(|track| !track.status.working()), Button::new("Clear"))
                .on_hover_text("Empty the list. Saved files stay.")
                .clicked()
            {
                app.clear();
            }
            if done > 0 && total > 0 && ui.button("Clear saved").clicked() {
                app.tracks.retain(|track| track.status != Status::Done);
            }
            let failed: Vec<u64> =
                app.tracks.iter().filter(|track| track.status == Status::Error).map(|track| track.id).collect();
            if !failed.is_empty() && ui.button(format!("Retry {} failed", failed.len())).clicked() {
                retry(app, &failed);
            }
        });
    });
}
fn retry(app: &mut App, ids: &[u64]) {
    let ids: HashSet<u64> = ids.iter().copied().collect();
    let failed = app.tracks.iter().filter(|track| ids.contains(&track.id));
    let (found, unfound): (Vec<&Track>, Vec<&Track>) = failed.partition(|track| track.playable());
    let ids = |tracks: Vec<&Track>| tracks.into_iter().map(|track| track.id).collect::<Vec<_>>();
    let (found, unfound) = (ids(found), ids(unfound));
    if !unfound.is_empty() {
        app.retry_matches(&unfound);
    }
    if !found.is_empty() {
        app.export(&found);
    }
}
fn list(app: &mut App, ui: &mut Ui) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let mut act = None;
    let mut tracks = std::mem::take(&mut app.tracks);
    let width = row_width(ui);
    ScrollArea::vertical().auto_shrink(false).show_rows(ui, ROW, tracks.len(), |ui, range| {
        for index in range {
            row(app, ui, width, &mut tracks[index], &mut act);
        }
    });
    app.tracks = tracks;
    match act {
        Some(Act::Open(id)) => app.open = (app.open != Some(id)).then_some(id),
        Some(Act::Remove(id)) => app.remove(id),
        Some(Act::Retry(id)) => retry(app, &[id]),
        Some(Act::Play(id)) => {
            if let Some(track) = app.track(id).cloned() {
                app.toggle_preview(&track);
            }
        }
        None => {}
    }
}
fn row(app: &mut App, ui: &mut Ui, width: f32, track: &mut Track, act: &mut Option<Act>) {
    let (_, area) = ui.allocate_space(vec2(width, ROW));
    // A child, so what a row holds can't move the rows after it.
    let ui = &mut ui.new_child(UiBuilder::new().id_salt(track.id).max_rect(area));
    let id = ui.scope_id().with("row");
    let response = ui.interact(area, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{} by {}", track.title, track.artist)));
    let hovered = ui.rect_contains_pointer(area);
    let open = app.open == Some(track.id);
    if open || hovered || response.has_focus() {
        let face = if open { ui.visuals().widgets.hovered } else { ui.visuals().widgets.inactive };
        let strength = if open { 0.8 } else { 0.5 };
        ui.painter().rect_filled(area, 4.0, face.weak_bg_fill.gamma_multiply(strength));
    }
    if response.has_focus() {
        ui.input(|input| {
            if input.key_pressed(Key::Delete) {
                *act = Some(Act::Remove(track.id));
            }
        });
    }
    let column = |left: f32, width: f32| Rect::from_min_size(pos2(left, area.top()), vec2(width, area.height()));
    let square =
        |left: f32, size: f32| Rect::from_center_size(pos2(left + size / 2.0, area.center().y), vec2(size, size));

    if track.status != Status::Done {
        let place = UiBuilder::new()
            .id_salt(("check", track.id))
            .max_rect(column(area.left() + 8.0, 28.0))
            .layout(Layout::left_to_right(egui::Align::Center));
        let check = ui.scope_builder(place, |ui| tick(ui, &mut track.selected, "")).inner;
        let label = format!("Include {}", track.title);
        check.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, track.selected, &label));
    }
    let playable = track.playable() && track.status != Status::Matching;
    let art = square(area.left() + 42.0, ART);
    if cover(app, ui, art, track, playable, hovered).clicked() && playable {
        *act = Some(Act::Play(track.id));
    }

    // From the right edge inwards, so the title takes what is left.
    let mut right = area.right() - 34.0;
    if icon(
        ui,
        square(right, 26.0),
        id.with("remove"),
        if track.status.working() { "Stop and remove" } else { "Remove" },
        draw_cross,
    )
    .clicked()
    {
        *act = Some(Act::Remove(track.id));
    }
    right -= 112.0;
    state(ui, column(right, 100.0), track, act);
    right -= 64.0;
    let weak = ui.visuals().weak_text_color();
    line(ui, column(right, 52.0), At::Right, &duration_label(track.duration), FontId::proportional(SMALL), weak);

    let left = art.right() + 12.0;
    let (below, color) = match (&track.error, &track.warning) {
        (Some(error), _) => (error.clone(), ui.visuals().error_fg_color),
        (None, Some(warning)) => (warning.clone(), ui.visuals().warn_fg_color),
        _ if uncertain(track) => {
            let title = track.matched.as_ref().map_or("", |found| &found.title);
            (format!("Check this match: {title}"), ui.visuals().warn_fg_color)
        }
        _ => (track.artist.clone(), weak),
    };
    let elided = title_lines(ui, column(left, right - 12.0 - left), &track.title, &below, color);
    let response = if elided && response.hovered() {
        response.on_hover_text(format!("{}\n{below}", track.title))
    } else {
        response
    };
    if response.clicked() {
        *act = Some(Act::Open(track.id));
    }
}
fn uncertain(track: &Track) -> bool {
    track.matched.as_ref().is_some_and(|found| !found.certain) && track.status != Status::Done
}
fn state(ui: &mut Ui, area: Rect, track: &Track, act: &mut Option<Act>) {
    let weak = ui.visuals().weak_text_color();
    let say = |ui: &Ui, text: &str| {
        line(ui, area, At::Left, text, FontId::proportional(SMALL), weak);
    };
    let button = |ui: &mut Ui, text: &str| {
        let face = Rect::from_center_size(area.center(), vec2(area.width(), 26.0));
        let layout = Layout::left_to_right(egui::Align::Center);
        ui.scope_builder(UiBuilder::new().id_salt((text, track.id)).max_rect(face).layout(layout), |ui| {
            ui.spacing_mut().interact_size.y = 26.0;
            ui.add(Button::new(RichText::new(text).size(SMALL)))
        })
        .inner
    };
    match track.status {
        Status::Ready if track.saved_before => say(ui, "Already saved"),
        Status::Ready => {
            say(ui, if track.pending == crate::model::Pending::Nothing { track.audio_from().name() } else { "" })
        }
        Status::Matching => say(ui, "Finding audio"),
        Status::Waiting => say(ui, "Waiting"),
        Status::Comparing => say(ui, "Comparing"),
        Status::Fetching | Status::Converting => {
            let verb = if track.status == Status::Fetching { "Downloading" } else { "Converting" };
            let verb = format!("{verb} {:.0}%", track.progress * 100.0);
            let label = Rect::from_min_size(area.min + vec2(0.0, 9.0), vec2(area.width(), 16.0));
            line(ui, label, At::Left, &verb, FontId::proportional(SMALL), weak);
            let rail = Rect::from_min_size(area.min + vec2(0.0, 31.0), vec2(area.width(), 4.0));
            ui.painter().rect_filled(rail, 2.0, ui.visuals().widgets.noninteractive.bg_stroke.color);
            let done = Rect::from_min_size(rail.min, vec2(rail.width() * track.progress.clamp(0.0, 1.0), 4.0));
            ui.painter().rect_filled(done, 2.0, ui.visuals().selection.bg_fill);
        }
        Status::Done => {
            if button(ui, "Show file").clicked()
                && let Some(path) = &track.output
            {
                reveal(path);
            }
        }
        Status::Error => {
            if button(ui, "Try again").clicked() {
                *act = Some(Act::Retry(track.id));
            }
        }
    }
}

// ---- One track

fn details(app: &mut App, ui: &mut Ui, track: &Track) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Details").family(bold()));
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            if cross(ui, "Close details").clicked() {
                app.open = None;
            }
        });
    });
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.style_mut().interaction.selectable_labels = true;
        ui.add(Label::new(RichText::new(&track.title).family(bold()).size(17.0)).wrap());
        ui.label(&track.artist);
        if let Some(collection) = &track.collection {
            ui.weak(collection);
        }
        let working = track.status.working();
        ui.horizontal_wrapped(|ui| {
            if track.status != Status::Done
                && ui.add_enabled(track.playable() && !working, Button::new("Download this")).clicked()
            {
                app.export(&[track.id]);
            }
            if let Some(path) = &track.output
                && ui.button("Show file").clicked()
            {
                reveal(path);
            }
        });
        if let Some(error) = &track.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if let Some(warning) = &track.warning {
            ui.colored_label(ui.visuals().warn_fg_color, warning);
        }
        if track.playable() {
            player(app, ui, track);
            section(ui, "Source");
            source(ui, track);
            section(ui, "Sound");
            sound(app, ui, track);
        }
        if track.search.is_some() {
            section(ui, "Other uploads");
            others(app, ui, track);
        }
    });
}
fn section(ui: &mut Ui, title: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(title).family(bold()).size(BODY));
}
fn player(app: &mut App, ui: &mut Ui, track: &Track) {
    ui.horizontal(|ui| {
        if playing(app) == Some(track.id) {
            transport(app, ui);
        } else if ui.button("Play").clicked() {
            app.toggle_preview(track);
        }
    });
}
fn source(ui: &mut Ui, track: &Track) {
    if let Some(full) = &track.full_title {
        ui.weak(full);
    }
    if track.replaced {
        ui.label("This upload was used instead of the first match, because that one refused or sounded worse.");
    }
    if let Some(found) = &track.matched {
        ui.add(Label::new(format!("{} by {}", found.title, found.channel)).wrap());
        let color = if found.certain { ui.visuals().weak_text_color() } else { ui.visuals().warn_fg_color };
        ui.colored_label(color, &found.reason);
    }
    if let Some(path) = &track.file {
        ui.weak(path.display().to_string());
    }
    if track.original_download {
        ui.label("The artist offers their original file. It is used when you're signed in to SoundCloud.");
    }
    if let Some(license) = &track.license {
        ui.label(format!("License: {license}"));
    }
    let terms = track.audio_from().terms();
    if track.original_download {
        ui.weak("The uploader allows downloading this track.");
    } else if !terms.is_empty() {
        ui.add(Label::new(RichText::new(terms).weak()).wrap());
    }
    ui.horizontal_wrapped(|ui| {
        if let Some(url) = &track.source_url {
            ui.hyperlink_to("Open in browser", url);
        }
        if let Some(link) = &track.artist_link {
            ui.hyperlink_to(&link.label, &link.url);
        }
    });
}
fn sound(app: &mut App, ui: &mut Ui, track: &Track) {
    if let Some(quality) = track.quality.as_ref().map(|quality| quality.label()).filter(|label| !label.is_empty()) {
        ui.label(quality);
    }
    match &track.measurement {
        Some(value) => measurement(ui, value),
        None if app.measuring == Some(track.id) => {
            ui.horizontal(|ui| {
                busy(ui);
                ui.label("Measuring the whole track");
            });
        }
        None => {
            let ask = ui.add_enabled(app.measuring.is_none() && !track.status.working(), Button::new("Measure"));
            if ask.on_hover_text("Loudness, peaks, and whether the source lost its high end").clicked() {
                app.measure(track.id);
            }
        }
    }
}
fn measurement(ui: &mut Ui, value: &Measurement) {
    let decibels =
        |value: f64, unit: &str| if value.is_finite() { format!("{value:.1} {unit}") } else { "silent".into() };
    Grid::new("measurement").num_columns(2).spacing(vec2(16.0, 4.0)).min_row_height(20.0).show(ui, |ui| {
        ui.spacing_mut().interact_size.y = 20.0;
        let rows = [
            ("File", Some(value.file.label())),
            ("Loudness", value.integrated_lufs.map(|x| decibels(x, "LUFS"))),
            ("Range", value.loudness_range.map(|x| decibels(x, "LU"))),
            ("True peak", value.true_peak.map(|x| decibels(x, "dBTP"))),
            ("Sample peak", value.sample_peak.map(|x| decibels(x, "dBFS"))),
            ("Turned down", (value.attenuation_db < 0.0).then(|| decibels(-value.attenuation_db, "dB"))),
        ];
        for (name, value) in rows {
            if let Some(value) = value {
                ui.weak(name);
                ui.label(value);
                ui.end_row();
            }
        }
    });
    if let Some(verdict) = verdict(value) {
        ui.add(Label::new(RichText::new(verdict).weak()).wrap());
    }
}
fn others(app: &mut App, ui: &mut Ui, track: &Track) {
    let mut chosen = None;
    let mut compare = false;
    match app.sources.get(&track.id) {
        None => {
            compare =
                ui.button("Compare").on_hover_text("Find other uploads of this recording and measure each").clicked();
        }
        Some(Sources::Loading) => {
            ui.horizontal(|ui| {
                busy(ui);
                ui.label("Looking for other uploads");
            });
        }
        Some(Sources::Failed(error)) => {
            ui.colored_label(ui.visuals().error_fg_color, error);
            compare = ui.button("Try again").clicked();
        }
        Some(Sources::Ready(choices)) if choices.is_empty() => {
            ui.weak("None found.");
        }
        Some(Sources::Ready(choices)) => {
            // Named only once every one has been heard.
            let measured = choices.iter().all(|(_, range)| !matches!(range, Range::Measuring));
            let grade = |range: &Range, choice: &SourceChoice| match range {
                Range::Known(spectrum) => score(&choice.quality, *spectrum),
                _ => 0.0,
            };
            let best = choices
                .iter()
                .filter(|(choice, range)| measured && choice.matched.certain && matches!(range, Range::Known(_)))
                .max_by(|a, b| grade(&a.1, &a.0).total_cmp(&grade(&b.1, &b.0)))
                .map(|(choice, _)| choice.url.clone());
            for (choice, range) in choices {
                let used = track.source_url.as_ref() == Some(&choice.url);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        let able = !used && !track.status.working();
                        if ui.add_enabled(able, Button::new(if used { "In use" } else { "Use" })).clicked() {
                            chosen = Some(choice.clone());
                        }
                        ui.with_layout(Layout::top_down(egui::Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.add(Label::new(&choice.matched.title).truncate()).on_hover_text(&choice.matched.reason);
                            let from = format!("{} · {}", choice.provider, choice.matched.channel);
                            ui.add(Label::new(RichText::new(from).size(SMALL).weak()).truncate());
                            let range = match range {
                                Range::Measuring => "measuring".into(),
                                Range::Failed => "couldn't be measured".into(),
                                Range::Known(spectrum) => {
                                    spectrum.cutoff_hz.map_or("full range".into(), |hz| format!("up to {}", khz(hz)))
                                }
                            };
                            let label = choice.quality.brief();
                            let label = if label.is_empty() { range } else { format!("{label} · {range}") };
                            ui.add(Label::new(RichText::new(label).size(SMALL).weak()).wrap());
                            if best.as_ref() == Some(&choice.url) {
                                ui.label(RichText::new("Best sound").size(SMALL).family(bold()));
                            }
                        });
                    });
                });
            }
        }
    }
    if let Some(names) = &track.search {
        // The one place most artists sell and give away lossless files.
        let words = crate::util::encode(&format!("{} {}", names.artist, names.title));
        ui.hyperlink_to(
            "Look for a lossless copy on Bandcamp",
            format!("https://bandcamp.com/search?item_type=t&q={words}"),
        );
    }
    if compare {
        app.compare_sources(track.id);
    }
    if let Some(choice) = chosen {
        app.use_source(track.id, &choice);
    }
}
