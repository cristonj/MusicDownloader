//! First-run setup, settings, and accounts.
use eframe::egui::{
    self, Button, CentralPanel, ComboBox, Context, Label, Layout, Modal, ProgressBar, RichText, ScrollArea, Ui,
};

use super::{SMALL, bold, busy, choose_folder, cross, export_options, primary, tick};
use crate::{
    accounts::{APP_WINDOW, BROWSERS, Service},
    app::{App, Dialog},
    browser, install,
    model::{Naming, Theme},
    tools, update,
};

pub fn setup(app: &mut App, ui: &mut Ui) {
    CentralPanel::default().show(ui, |ui| {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let width = ui.available_width().min(480.0);
            let side = (ui.available_width() - width) / 2.0;
            ui.add_space((ui.available_height() / 2.0 - 270.0).max(16.0));
            ui.horizontal(|ui| {
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    setup_page(app, ui);
                });
            });
        });
    });
}
/// Said once before the first download, and kept in Settings.
const RESPONSIBILITY: &str = "You are responsible for what you download. Services such as YouTube, SoundCloud, and Spotify limit or forbid downloading and automated access in their terms, and copying music without permission can be against the law. The app comes with no warranty, and its authors accept no liability for how it is used.";

fn setup_page(app: &mut App, ui: &mut Ui) {
    let busy = app.setup.as_ref().is_some_and(|setup| setup.progress.is_some());
    ui.label(RichText::new("Set up MusicDownloader").family(bold()).size(22.0));
    ui.add_space(8.0);
    ui.add_enabled_ui(!busy, |ui| {
        ui.horizontal(|ui| export_options(app, ui));
        ui.weak("You can change these at any time.");
        ui.add_space(8.0);
        if let Some(setup) = app.setup.as_mut().filter(|_| install::installable()) {
            tick(ui, &mut setup.install, "Install for this account, with a Start menu entry");
            ui.add_enabled_ui(setup.install, |ui| tick(ui, &mut setup.desktop, "Add a desktop shortcut"));
        }
        tick(ui, &mut app.prefs.auto_update, "Update automatically");
        ui.separator();
        ui.add(Label::new(RichText::new(RESPONSIBILITY).weak()).wrap());
        if let Some(setup) = &mut app.setup {
            tick(ui, &mut setup.agreed, "I'll only download music I own or have permission to download");
        }
    });
    ui.add_space(8.0);
    ui.add(
        Label::new(
            RichText::new("Setup downloads yt-dlp, FFmpeg, and Node.js, about 95 MB. They stay in this app's folder.")
                .weak(),
        )
        .wrap(),
    );
    ui.add_space(8.0);
    let Some(setup) = &app.setup else { return };
    if let Some(error) = &setup.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
    match &setup.progress {
        Some((label, done)) => {
            ui.add(ProgressBar::new(*done).desired_height(8.0));
            ui.label(label);
        }
        None => {
            let label = if setup.error.is_some() { "Try again" } else { "Set up" };
            let press = |ui: &mut Ui| ui.add_sized([120.0, 32.0], primary(ui, label));
            if ui.add_enabled_ui(setup.agreed, press).inner.clicked() {
                app.run_setup();
            }
        }
    }
}

pub fn show(app: &mut App, ctx: &Context) {
    let Some(dialog) = app.dialog else { return };
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(20);
    let modal = Modal::new(egui::Id::unique("dialog")).frame(frame).show(ctx, |ui| {
        ui.set_width(460.0_f32.min(ctx.content_rect().width() - 60.0));
        let mut close = false;
        ui.horizontal(|ui| {
            let title = if dialog == Dialog::Accounts { "Accounts" } else { "Settings" };
            ui.label(RichText::new(title).family(bold()).size(18.0));
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| close = cross(ui, "Close").clicked());
        });
        ui.add_space(4.0);
        let height = ctx.content_rect().height() - 140.0;
        ScrollArea::vertical().max_height(height).min_scrolled_height(height).show(ui, |ui| match dialog {
            Dialog::Accounts => accounts(app, ui),
            Dialog::Settings => settings(app, ui),
        });
        close
    });
    if modal.inner || modal.should_close() {
        app.dialog = None;
        app.stop_connecting();
    }
}
fn settings(app: &mut App, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label("Save to");
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Change…").clicked() {
                choose_folder(app);
            }
            let folder = app.prefs.output_folder().display().to_string();
            ui.add(Label::new(RichText::new(&folder).weak()).truncate()).on_hover_text(folder);
        });
    });
    tick(ui, &mut app.prefs.collection_folders, "Put each album or playlist in its own folder");
    tick(ui, &mut app.prefs.playlist_files, "Save a playlist file (.m3u8) with each album or playlist");
    ui.horizontal(|ui| {
        ui.label("File names");
        ComboBox::from_id_salt("naming")
            .icon(super::chevron)
            .selected_text(app.prefs.naming.label())
            .width(160.0)
            .show_ui(ui, |ui| {
                for naming in Naming::ALL {
                    ui.selectable_value(&mut app.prefs.naming, naming, naming.label());
                }
            });
    });
    ui.separator();
    explained(
        ui,
        &mut app.prefs.best_source,
        "Compare uploads and use the best-sounding one",
        "Measures other uploads of the same recording first. Adds several seconds per song.",
    );
    explained(
        ui,
        &mut app.prefs.protect_peaks,
        "Prevent clipping",
        "Turns a track down slightly when its peaks would distort.",
    );
    explained(
        ui,
        &mut app.prefs.lyrics,
        "Save lyrics with each song",
        "Looks them up by title and artist in LRCLIB, a free library.",
    );
    ui.horizontal(|ui| {
        ui.label("Sample rate");
        let rate = |rate: Option<u32>| match rate {
            None => "Same as the source".into(),
            Some(rate) => format!("{} kHz", f64::from(rate) / 1000.0),
        };
        ComboBox::from_id_salt("rate")
            .icon(super::chevron)
            .selected_text(rate(app.prefs.sample_rate))
            .width(160.0)
            .show_ui(ui, |ui| {
                for choice in [None, Some(44100), Some(48000), Some(96000)] {
                    ui.selectable_value(&mut app.prefs.sample_rate, choice, rate(choice));
                }
            });
    });
    ui.separator();
    ui.horizontal(|ui| {
        ui.label("Theme");
        let theme = app.prefs.theme;
        ComboBox::from_id_salt("theme").icon(super::chevron).selected_text(theme.label()).width(160.0).show_ui(
            ui,
            |ui| {
                for theme in Theme::ALL {
                    ui.selectable_value(&mut app.prefs.theme, theme, theme.label());
                }
            },
        );
        if theme != app.prefs.theme {
            super::set_theme(ui.ctx(), app.prefs.theme);
        }
    });
    tick(ui, &mut app.prefs.show_log, "Show a log of each step (Ctrl+J)");
    tick(ui, &mut app.prefs.auto_update, "Update automatically");
    ui.horizontal(|ui| {
        let engine = tools::ytdlp_version().map(|version| format!(", yt-dlp {version}")).unwrap_or_default();
        ui.label(RichText::new(format!("Version {}{engine}", update::VERSION)).weak());
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            if app.checking_updates {
                busy(ui);
            } else if ui.button("Check for updates").clicked() {
                app.check_updates(true);
            }
        });
    });
    ui.collapsing("Terms and responsibility", |ui| ui.add(Label::new(RichText::new(RESPONSIBILITY).weak()).wrap()));
}
/// A setting whose cost or effect its name can't carry.
fn explained(ui: &mut Ui, value: &mut bool, label: &str, note: &str) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        tick(ui, value, label);
        ui.spacing_mut().interact_size.y = 18.0;
        ui.horizontal(|ui| {
            ui.add_space(ui.spacing().icon_width + ui.spacing().icon_spacing);
            ui.add(Label::new(RichText::new(note).size(SMALL).weak()).wrap());
        });
    });
}
fn accounts(app: &mut App, ui: &mut Ui) {
    ui.add(Label::new("Everything works without an account. Signing in can give you better source audio.").wrap());
    let own_window = browser::available();
    for service in Service::ALL {
        ui.separator();
        let source = app.accounts.get(&service).cloned();
        let signing = app.signing_in.filter(|(signing, _)| *signing == service).map(|(_, browser)| browser);
        ui.horizontal(|ui| {
            ui.label(RichText::new(service.name()).family(bold()));
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if signing.is_some() {
                    if ui.button("Cancel").clicked() {
                        app.stop_connecting();
                    }
                    busy(ui);
                } else if app.signing_out == Some(service) {
                    busy(ui);
                } else if source.is_some() {
                    if ui.add_enabled(app.signing_out.is_none(), Button::new("Sign out")).clicked() {
                        app.disconnect(service);
                    }
                } else {
                    let idle = app.signing_in.is_none() && app.signing_out.is_none();
                    ui.add_enabled_ui(idle, |ui| {
                        ui.menu_button("From a browser", |ui| {
                            ui.label(RichText::new("Use the session you already have in").size(SMALL).weak());
                            for (id, name) in BROWSERS {
                                if (id != "safari" || cfg!(target_os = "macos")) && ui.button(name).clicked() {
                                    app.connect(service, Some(id));
                                }
                            }
                        });
                    });
                    if own_window && ui.add_enabled(idle, Button::new("Sign in")).clicked() {
                        app.connect(service, None);
                    }
                }
            });
        });
        let name_of =
            |browser: &str| BROWSERS.iter().find(|(id, _)| *id == browser).map_or("the browser", |found| found.1);
        let state = if let Some(Some(browser)) = signing {
            format!("Reading your session from {}.", name_of(browser))
        } else if signing.is_some() {
            // A Mac's browser keeps running after its last window closes.
            let finish = if cfg!(target_os = "macos") { "quit that browser with ⌘Q" } else { "close that window" };
            format!("Sign in in the window that opens, then {finish}.")
        } else if app.signing_out == Some(service) {
            "Signing out.".into()
        } else {
            match source.as_deref() {
                None => service.plan().into(),
                Some(APP_WINDOW) => "Signed in.".into(),
                Some(browser) => format!("Using your session from {}.", name_of(browser)),
            }
        };
        ui.add(Label::new(RichText::new(state).weak()).wrap());
        if let Some((_, error)) = app.account_error.as_ref().filter(|(failed, _)| *failed == service) {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }
    ui.separator();
    let note =
        "The app never sees your password. Your session stays on this computer and is only sent to its own service.";
    ui.add(Label::new(RichText::new(note).size(SMALL).weak()).wrap());
}
