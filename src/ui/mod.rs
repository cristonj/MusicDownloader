//! The window: what to add on top, the music in the middle, how and where to
//! save it at the bottom.
mod activity;
mod browse;
mod dialogs;
mod recent;
mod tracks;

use std::sync::Arc;

use eframe::egui::{
    self, Align2, Button, Color32, ComboBox, Context, FontData, FontDefinitions, FontFamily, FontId, Id, Key, Label,
    Margin, Panel, ProgressBar, Rect, Response, RichText, Role, Sense, Stroke, TextStyle, Theme, ThemePreference, Ui,
    Vec2, WidgetInfo, pos2,
    style::WidgetVisuals,
    text::{LayoutJob, TextWrapping},
    vec2,
};

use crate::{
    app::{App, Preview, View, links_in, reveal},
    model::{self, AUDIO_EXTENSIONS, BITRATES, Format, Status, Track, duration_label, vorbis_label},
};

const SMALL: f32 = 12.0;
const BODY: f32 = 14.0;
const ROW: f32 = 48.0;
const ART: f32 = 36.0;

fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}
/// The system's own interface font, so the window looks at home.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let faces: [&str; 2] = if cfg!(windows) {
        ["C:/Windows/Fonts/segoeui.ttf", "C:/Windows/Fonts/seguisb.ttf"]
    } else if cfg!(target_os = "macos") {
        ["/System/Library/Fonts/Supplemental/Arial.ttf", "/System/Library/Fonts/Supplemental/Arial Bold.ttf"]
    } else {
        ["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"]
    };
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    for (family, file) in [FontFamily::Proportional, bold()].into_iter().zip(faces) {
        let mut names = fallback.clone();
        if let Ok(bytes) = std::fs::read(file) {
            fonts.font_data.insert(file.into(), Arc::new(FontData::from_owned(bytes)));
            names.insert(0, file.into());
        }
        fonts.families.insert(family, names);
    }
    fonts
}
pub fn set_theme(ctx: &Context, theme: model::Theme) {
    ctx.set_theme(match theme {
        model::Theme::System => ThemePreference::System,
        model::Theme::Light => ThemePreference::Light,
        model::Theme::Dark => ThemePreference::Dark,
    });
}
pub fn style(ctx: &Context, theme: model::Theme) {
    set_theme(ctx, theme);
    ctx.set_fonts(fonts());
    ctx.all_styles_mut(|style| {
        for (kind, size) in
            [(TextStyle::Body, BODY), (TextStyle::Button, BODY), (TextStyle::Small, SMALL), (TextStyle::Heading, 18.0)]
        {
            style.text_styles.insert(kind, FontId::proportional(size));
        }
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(10.0, 5.0);
        style.spacing.interact_size = vec2(32.0, 30.0);
        style.spacing.icon_width = 18.0;
        style.spacing.icon_width_inner = 10.0;
        style.spacing.combo_width = 60.0;
        style.spacing.window_margin = Margin::same(20);
        style.spacing.scroll = egui::style::ScrollStyle::solid();
        style.interaction.selectable_labels = false;
        style.animation_time = 0.08;
        style.url_in_tooltip = true;
    });
    for (theme, panel, field, line, accent, weak) in [
        (Theme::Dark, 0x1b, 0x12, 0x38, Color32::from_rgb(46, 108, 200), 0xa2),
        (Theme::Light, 0xf4, 0xff, 0xd0, Color32::from_rgb(28, 98, 196), 0x5e),
    ] {
        ctx.style_mut_of(theme, |style| {
            let dark = theme == Theme::Dark;
            let visuals = &mut style.visuals;
            visuals.panel_fill = Color32::from_gray(panel);
            visuals.window_fill = Color32::from_gray(if dark { 0x24 } else { 0xff });
            visuals.extreme_bg_color = Color32::from_gray(field);
            visuals.weak_text_color = Some(Color32::from_gray(weak));
            visuals.hyperlink_color = if dark { Color32::from_rgb(120, 172, 246) } else { accent };
            visuals.warn_fg_color = if dark { Color32::from_rgb(230, 178, 74) } else { Color32::from_rgb(146, 88, 0) };
            visuals.error_fg_color =
                if dark { Color32::from_rgb(244, 128, 120) } else { Color32::from_rgb(186, 32, 32) };
            visuals.selection.bg_fill = accent;
            visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
            visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_gray(line));
            let ink = Color32::from_gray(if dark { 0xea } else { 0x1c });
            for (state, face) in [
                (&mut visuals.widgets.noninteractive, None),
                (&mut visuals.widgets.inactive, Some(if dark { 0x30 } else { 0xe4 })),
                (&mut visuals.widgets.hovered, Some(if dark { 0x3c } else { 0xd9 })),
                (&mut visuals.widgets.active, Some(if dark { 0x48 } else { 0xcc })),
                (&mut visuals.widgets.open, Some(if dark { 0x3c } else { 0xd9 })),
            ] {
                state.fg_stroke = Stroke::new(1.0, ink);
                state.expansion = 0.0;
                if let Some(face) = face {
                    state.weak_bg_fill = Color32::from_gray(face);
                    state.bg_fill = Color32::from_gray(face);
                    state.bg_stroke = Stroke::NONE;
                }
            }
            // Boxes and slider rails need an edge to be found by.
            visuals.widgets.inactive.bg_fill = Color32::from_gray(if dark { 0x44 } else { 0xc4 });
        });
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    if app.setup.is_some() {
        return dialogs::setup(app, ui);
    }
    shortcuts(app, ui);
    Panel::top("add").frame(bar(ui)).show(ui, |ui| add_bar(app, ui));
    Panel::bottom("save").frame(bar(ui)).show(ui, |ui| save_bar(app, ui));
    notices(app, ui);
    if app.prefs.show_log {
        activity::show(app, ui);
    }
    match app.view {
        View::Tracks => tracks::show(app, ui),
        View::Recent => recent::show(app, ui),
        View::Browse => browse::show(app, ui),
    }
    dialogs::show(app, ui.ctx());
    if ui.input(|input| !input.raw.hovered_files.is_empty()) {
        let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("drop")));
        let area = ui.ctx().content_rect();
        painter.rect_filled(area, 0.0, Color32::from_black_alpha(170));
        painter.text(area.center(), Align2::CENTER_CENTER, "Drop to add", FontId::proportional(22.0), Color32::WHITE);
    }
}
fn bar(ui: &Ui) -> egui::Frame {
    egui::Frame::new().fill(ui.visuals().panel_fill).inner_margin(Margin::symmetric(12, 10))
}

fn shortcuts(app: &mut App, ui: &Ui) {
    let dropped: Vec<_> =
        ui.input(|input| input.raw.dropped_files.iter().map(|file| file.path().to_path_buf()).collect());
    if !dropped.is_empty() {
        app.add_files(dropped);
    }
    if ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, Key::J)) {
        app.prefs.show_log = !app.prefs.show_log;
    }
    if ui.ctx().text_edit_focused() || app.dialog.is_some() {
        return;
    }
    // A copied link can be pasted without finding the field first.
    let pasted = ui.input(|input| {
        input.events.iter().find_map(|event| match event {
            egui::Event::Paste(text) => Some(text.clone()),
            _ => None,
        })
    });
    if let Some(text) = pasted {
        app.input = text;
        app.submit();
    }
}
const FIELD: &str = "add-field";
fn add_bar(app: &mut App, ui: &mut Ui) {
    if ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, Key::L)) {
        ui.memory_mut(|memory| memory.request_focus(Id::unique(FIELD)));
    }
    ui.horizontal(|ui| {
        for (view, label) in [(View::Tracks, "Downloads"), (View::Recent, "Recent"), (View::Browse, "Browse")] {
            if tab(ui, app.view == view, label) {
                app.view = view;
                app.recent.refresh();
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Settings").clicked() {
                app.dialog = Some(crate::app::Dialog::Settings);
            }
            if ui.button("Accounts").clicked() {
                app.dialog = Some(crate::app::Dialog::Accounts);
            }
            if ui.button("Files…").on_hover_text("Add audio files from this computer to convert").clicked()
                && let Some(files) = rfd::FileDialog::new().add_filter("Audio", &AUDIO_EXTENSIONS).pick_files()
            {
                app.add_files(files);
            }
            let empty = app.input.trim().is_empty();
            let label = if empty {
                "Paste"
            } else if links_in(&app.input) != (Vec::new(), false) {
                "Add"
            } else {
                "Search"
            };
            let go = ui.add_sized([70.0, 30.0], Button::new(label));
            let width = ui.available_width();
            let edit = egui::TextEdit::singleline(&mut app.input).id(Id::unique(FIELD));
            let field = text_field(ui, edit.hint_text("Paste links, or type to search"), width);
            field.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Links or search"));
            let entered = field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            if go.clicked() && empty {
                match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get_text()) {
                    Ok(text) if !text.trim().is_empty() => app.input = text,
                    _ => app.notify("There is no text on the clipboard.", true),
                }
            }
            if go.clicked() || entered {
                app.submit();
            }
        });
    });
}

/// A text field, outlined in the accent colour while it is typed in. egui draws
/// that outline and selected text in one colour, which would hide the text.
fn text_field(ui: &mut Ui, edit: egui::TextEdit<'_>, width: f32) -> Response {
    ui.scope(|ui| {
        ui.visuals_mut().selection.stroke.width = 0.0;
        let field = ui.add_sized([width, 30.0], edit.margin(Margin::symmetric(8, 6)));
        if field.has_focus() {
            let (corners, accent) = (ui.visuals().widgets.active.corner_radius, ui.visuals().selection.bg_fill);
            ui.painter().rect_stroke(field.rect, corners, Stroke::new(1.0, accent), egui::StrokeKind::Inside);
        }
        field
    })
    .inner
}

/// One line for whatever needs saying: progress, results, or problems.
fn notices(app: &mut App, ui: &mut Ui) {
    let frame = egui::Frame::new().fill(ui.visuals().faint_bg_color).inner_margin(Margin::symmetric(12, 6));
    if let Some((label, done)) = &app.tools_progress {
        Panel::bottom("tools").frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| {
                busy(ui);
                ui.label(format!("Downloading {label} ({:.0}%). Your downloads will wait for it.", done * 100.0));
            });
        });
    }
    if let Some(version) = app.new_version.clone() {
        Panel::bottom("update").frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("Version {version} is installed and starts next time."));
                if ui.add_enabled(!app.exporting(), Button::new("Restart now")).clicked() {
                    app.restart();
                }
            });
        });
    }
    // Its details already have these controls.
    let shown = app.view == View::Tracks && app.open.is_some() && app.open == playing(app);
    if app.preview.is_some() && !shown {
        Panel::bottom("playing").frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| {
                let (_, area) = ui.allocate_space(vec2((ui.available_width() * 0.4).min(320.0), 30.0));
                line(ui, area, At::Left, &app.preview_name, FontId::proportional(BODY), ui.visuals().text_color());
                transport(app, ui);
            });
        });
    }
    if let Some(count) = app.cleared.as_ref().map(|(tracks, _)| tracks.len()) {
        Panel::bottom("cleared").frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("Cleared {count} track{}.", if count == 1 { "" } else { "s" }));
                if ui.button("Undo").clicked() {
                    app.undo_clear();
                }
            });
        });
    }
    let Some(notice) = &app.notice else { return };
    let (mut close, mut open) = (false, None);
    Panel::bottom("notice").frame(frame).show(ui, |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            close = cross(ui, "Dismiss").clicked();
            if let Some(path) = &notice.folder
                && ui.button("Show in folder").clicked()
            {
                open = Some(path.clone());
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let color = if notice.error { ui.visuals().error_fg_color } else { ui.visuals().text_color() };
                ui.add(Label::new(RichText::new(&notice.text).color(color)).wrap());
            });
        });
    });
    if let Some(path) = open {
        reveal(&path);
    }
    if close {
        app.notice = None;
    }
}

fn save_bar(app: &mut App, ui: &mut Ui) {
    ui.horizontal(|ui| {
        export_options(app, ui);
        // The narrowest window has room only for what saving needs.
        if ui.available_width() > 260.0 && tab(ui, app.prefs.show_log, "Log") {
            app.prefs.show_log = !app.prefs.show_log;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if app.exporting() {
                if ui.add_sized([120.0, 30.0], Button::new("Stop")).clicked() {
                    app.stop_exporting();
                }
                let (done, failed, all, progress) = app.run_counts();
                let label = if failed > 0 {
                    format!("{done} of {all} saved, {failed} failed")
                } else {
                    format!("{done} of {all} saved")
                };
                ui.label(label);
                ui.add(ProgressBar::new(progress).desired_width(ui.available_width().min(160.0)).desired_height(6.0));
                return;
            }
            let ready: Vec<u64> = app
                .tracks
                .iter()
                .filter(|track| track.selected && track.playable() && track.status != Status::Done)
                .map(|track| track.id)
                .collect();
            let label = if ready.is_empty() { "Download".into() } else { format!("Download {}", ready.len()) };
            let press = |ui: &mut Ui| ui.add_sized([120.0, 30.0], primary(ui, &label));
            if ui.add_enabled_ui(!ready.is_empty(), press).inner.clicked() {
                app.export(&ready);
            }
        });
    });
}
fn export_options(app: &mut App, ui: &mut Ui) {
    let prefs = &mut app.prefs;
    ui.label("Save as");
    ComboBox::from_id_salt("format")
        .icon(chevron)
        .selected_text(prefs.format.label())
        .width(84.0)
        .height(400.0)
        .show_ui(ui, |ui| {
            ui.set_min_width(300.0);
            for format in Format::ALL {
                let chosen = prefs.format == format;
                let note = RichText::new(format.note()).size(SMALL);
                let note = if chosen { note.color(Color32::WHITE) } else { note.weak() };
                let choice = Button::selectable(chosen, format.label()).right_text(note);
                if ui.add(choice).clicked() {
                    prefs.format = format;
                }
            }
        });
    if prefs.format != Format::Original {
        ComboBox::from_id_salt("quality").icon(chevron).selected_text(prefs.quality_label()).width(104.0).show_ui(
            ui,
            |ui| {
                if prefs.format.lossless() {
                    for depth in [16, 24] {
                        ui.selectable_value(&mut prefs.bit_depth, depth, format!("{depth}-bit"));
                    }
                    return;
                }
                for bitrate in BITRATES {
                    let label = if prefs.format == Format::Ogg {
                        vorbis_label(bitrate).to_string()
                    } else {
                        format!("{bitrate} kbps")
                    };
                    ui.selectable_value(&mut prefs.bitrate, bitrate, label);
                }
            },
        );
    }
    ui.label("in");
    let folder = prefs.output_folder();
    let name =
        folder.file_name().map_or_else(|| folder.display().to_string(), |name| name.to_string_lossy().into_owned());
    ComboBox::from_id_salt("folder").icon(chevron).selected_text(name).width(150.0).truncate().show_ui(ui, |ui| {
        ui.set_width(280.0);
        let path = folder.display().to_string();
        ui.add(Label::new(RichText::new(&path).size(SMALL).weak()).truncate()).on_hover_text(path);
        if ui.add(Button::selectable(false, "Open folder")).clicked() {
            let _ = std::fs::create_dir_all(&folder);
            reveal(&folder);
        }
        if ui.add(Button::selectable(false, "Choose another folder…")).clicked() {
            choose_folder(app);
        }
    });
}
fn choose_folder(app: &mut App) {
    let folder = app.prefs.output_folder();
    let start = folder.ancestors().find(|folder| folder.is_dir()).unwrap_or(&folder);
    if let Some(folder) = rfd::FileDialog::new().set_directory(start).pick_folder() {
        app.prefs.folder = Some(folder);
    }
}

// ---- Shared pieces

/// Shows which view is open without competing with the main button.
fn tab(ui: &mut Ui, open: bool, label: &str) -> bool {
    let fill = if open { ui.visuals().widgets.active.bg_fill } else { Color32::TRANSPARENT };
    let response = ui.add(Button::new(label).fill(fill));
    response.widget_info(|| WidgetInfo::selected(Role::Tab, true, open, label));
    response.clicked()
}

/// A checkbox whose ticked state can be told at a glance.
fn tick(ui: &mut Ui, value: &mut bool, label: &str) -> Response {
    tick_some(ui, value, false, label)
}
/// One for a whole list, which can also be partly ticked.
fn tick_some(ui: &mut Ui, value: &mut bool, some: bool, label: &str) -> Response {
    ui.scope(|ui| {
        let ink = ui.visuals().text_color();
        if *value || some {
            let accent = ui.visuals().selection.bg_fill;
            let widgets = &mut ui.visuals_mut().widgets;
            for state in [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active] {
                state.bg_fill = accent;
                state.fg_stroke = Stroke::new(1.6, Color32::WHITE);
            }
        } else {
            // An empty box is a field to fill in, not a greyed-out one.
            let (field, edge) = (ui.visuals().extreme_bg_color, ui.visuals().weak_text_color());
            let widgets = &mut ui.visuals_mut().widgets;
            for state in [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active] {
                state.bg_fill = field;
                state.bg_stroke = Stroke::new(1.0, edge);
            }
        }
        ui.add(egui::Checkbox::new(value, RichText::new(label).color(ink)).indeterminate(some))
    })
    .inner
}
/// Shows that something is under way. It steps rather than spins, because
/// redrawing at full speed for minutes would cost more than the work itself.
fn busy(ui: &mut Ui) {
    let (_, area) = ui.allocate_space(Vec2::splat(16.0));
    draw_busy(ui, area.center(), 6.0, ui.visuals().text_color());
}
fn draw_busy(ui: &Ui, middle: egui::Pos2, radius: f32, ink: Color32) {
    const DOTS: u8 = 8;
    let step = (ui.input(|input| input.time) * 10.0) as u64;
    for dot in 0..DOTS {
        let turn = f32::from(dot) / f32::from(DOTS) * std::f32::consts::TAU;
        let age = (step + u64::from(DOTS - dot)) % u64::from(DOTS);
        let strength = 1.0 - age as f32 / f32::from(DOTS);
        ui.painter().circle_filled(middle + radius * Vec2::angled(turn), 1.4, ink.gamma_multiply(strength));
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
}
fn chevron(ui: &Ui, area: Rect, visuals: &WidgetVisuals, _open: bool) {
    let middle = area.center();
    let points = vec![middle + vec2(-4.0, -2.0), middle + vec2(0.0, 2.0), middle + vec2(4.0, -2.0)];
    ui.painter().add(egui::Shape::line(points, Stroke::new(1.4, visuals.fg_stroke.color)));
}

/// The one action a screen exists for.
fn primary<'a>(ui: &Ui, label: &str) -> Button<'a> {
    let text = RichText::new(label).family(bold()).color(Color32::WHITE);
    Button::new(text).fill(ui.visuals().selection.bg_fill)
}
#[derive(Clone, Copy, PartialEq)]
enum At {
    Left,
    Right,
}
/// One line of text, cut to fit. True when some of it is hidden.
fn line(ui: &Ui, area: Rect, at: At, text: &str, font: FontId, color: Color32) -> bool {
    let mut job = LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = TextWrapping::truncate_at_width(area.width());
    let galley = ui.painter().layout_job(job);
    let left = if at == At::Left { area.left() } else { area.right() - galley.size().x };
    let top = area.center().y - galley.size().y / 2.0;
    let elided = galley.elided;
    ui.painter().galley(pos2(left, top), galley, color);
    elided
}
/// Leaves room for the scroll bar before there is one, so nothing jumps
/// sideways when a list grows past the window.
fn row_width(ui: &Ui) -> f32 {
    ui.available_width() - ui.spacing().scroll.allocated_width()
}
/// Two lines beside each other's middle: a title over whatever explains it.
fn title_lines(ui: &Ui, area: Rect, title: &str, below: &str, below_color: Color32) -> bool {
    let middle = area.center().y;
    let row = |top: f32, height: f32| Rect::from_min_size(pos2(area.left(), top), vec2(area.width(), height));
    let ink = ui.visuals().text_color();
    if below.is_empty() {
        return line(ui, area, At::Left, title, FontId::proportional(BODY), ink);
    }
    let first = line(ui, row(middle - 19.0, 20.0), At::Left, title, FontId::proportional(BODY), ink);
    line(ui, row(middle + 1.0, 17.0), At::Left, below, FontId::proportional(SMALL), below_color) || first
}
/// A small button with a drawn face, which every font can show alike.
fn icon(ui: &mut Ui, area: Rect, id: Id, label: &str, draw: impl FnOnce(&egui::Painter, Rect, Color32)) -> Response {
    let response = ui.interact(area, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    if ui.is_rect_visible(area) {
        let visuals = ui.style().interact(&response);
        if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(area, 4.0, visuals.weak_bg_fill);
        }
        draw(ui.painter(), area, visuals.fg_stroke.color);
    }
    response.on_hover_text(label)
}
fn draw_cross(painter: &egui::Painter, area: Rect, color: Color32) {
    let mark = Rect::from_center_size(area.center(), Vec2::splat(9.0));
    let stroke = Stroke::new(1.4, color);
    painter.line_segment([mark.left_top(), mark.right_bottom()], stroke);
    painter.line_segment([mark.right_top(), mark.left_bottom()], stroke);
}
fn cross(ui: &mut Ui, label: &str) -> Response {
    let (id, area) = ui.allocate_space(Vec2::splat(26.0));
    icon(ui, area, id, label, draw_cross)
}
/// The track being previewed, whether or not it has started.
fn playing(app: &App) -> Option<u64> {
    match app.preview.as_ref()? {
        Preview::Loading(id) => Some(*id),
        Preview::Playing(playing) => Some(playing.id),
    }
}
/// Stops the preview, and moves about in it once it plays.
fn transport(app: &mut App, ui: &mut Ui) {
    let stop = ui.button("Stop").clicked();
    match &app.preview {
        Some(Preview::Playing(playing)) => {
            let (mut at, length) = (playing.position().as_secs_f64(), playing.length.as_secs_f64());
            let times = format!("{} / {}", duration_label(Some(at)), duration_label(Some(length)));
            ui.spacing_mut().slider_width = (ui.available_width() - 96.0).clamp(60.0, 400.0);
            ui.spacing_mut().interact_size.y = 16.0;
            let slider = egui::Slider::new(&mut at, 0.0..=length.max(0.1)).show_value(false).trailing_fill(true);
            if ui.add(slider).changed() {
                playing.seek(std::time::Duration::from_secs_f64(at));
            }
            ui.label(RichText::new(times).size(SMALL));
        }
        _ => busy(ui),
    }
    if stop {
        app.stop_preview();
    }
}
/// A cover that plays the track when pressed.
fn cover(app: &mut App, ui: &mut Ui, area: Rect, track: &Track, able: bool, hovered: bool) -> Response {
    let (loading, playing) = match &app.preview {
        Some(Preview::Loading(id)) => (*id == track.id, false),
        Some(Preview::Playing(playing)) => (false, playing.id == track.id),
        None => (false, false),
    };
    let label = if loading || playing { "Stop" } else { "Play" };
    let response =
        ui.interact(area, ui.scope_id().with(("cover", track.id)), if able { Sense::click() } else { Sense::hover() });
    response.widget_info(|| WidgetInfo::labeled(Role::Button, able, format!("{label} {}", track.title)));
    let art = track.artwork.as_deref().and_then(|url| app.art.get(url));
    let painter = ui.painter();
    match art {
        Some(texture) => {
            egui::Image::new((texture, area.size())).corner_radius(3.0).paint_at(ui, area);
        }
        None => {
            painter.rect_filled(area, 3.0, ui.visuals().widgets.noninteractive.bg_stroke.color);
        }
    }
    if !able {
        return response;
    }
    let active = loading || playing || hovered || response.has_focus();
    if active && art.is_some() {
        painter.rect_filled(area, 3.0, Color32::from_black_alpha(130));
    }
    let ink = if art.is_some() { Color32::WHITE } else { ui.visuals().text_color() };
    let middle = area.center();
    if loading {
        draw_busy(ui, middle, 7.0, ink);
    } else if playing {
        painter.rect_filled(Rect::from_center_size(middle, Vec2::splat(11.0)), 1.0, ink);
    } else if active || art.is_none() {
        let points = vec![middle + vec2(-4.5, -6.5), middle + vec2(7.0, 0.0), middle + vec2(-4.5, 6.5)];
        painter.add(egui::Shape::convex_polygon(points, ink, Stroke::NONE));
    }
    response.on_hover_text(label)
}

#[cfg(test)]
mod tests {
    use egui_winit::clipboard::Clipboard;
    /// Ctrl+V goes through the window library's own clipboard. Built without
    /// its "clipboard" feature, that is an empty one no other program can fill.
    #[test]
    fn the_window_reads_what_other_programs_copy() {
        // A build server may have no clipboard, or an empty one to fill.
        // Anyone else's is only read.
        let Ok(mut other) = arboard::Clipboard::new() else { return };
        if std::env::var_os("CI").is_some() && other.set_text("https://example.com/copied").is_err() {
            return;
        }
        let Ok(copied) = other.get_text() else { return };
        // SAFETY: no display handle is passed, so none has to stay valid.
        let pasted = unsafe { Clipboard::new(None) }.get();
        assert!(pasted == Some(copied), "the window cannot read what was copied");
    }
}
