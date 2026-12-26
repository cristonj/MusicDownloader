#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Downloads music from links, playlists, and searches.
mod accounts;
mod activity;
mod app;
mod art;
mod audio;
mod browser;
mod catalog;
mod download;
mod extractor;
mod feed;
mod icon;
mod install;
mod instance;
mod model;
mod player;
mod quality;
mod recent;
mod services;
mod tools;
mod ui;
mod update;
mod util;

use eframe::egui;

fn main() -> eframe::Result {
    std::sync::LazyLock::force(&update::PROGRAM);
    match std::env::args().nth(1).as_deref() {
        Some("--uninstall") => {
            install::uninstall();
            return Ok(());
        }
        Some("--self-test") => std::process::exit(self_test()),
        _ => {}
    }
    let inputs: Vec<String> = std::env::args().skip(1).collect();
    let Some(instance) = instance::start(&inputs) else { return Ok(()) };
    // Nothing else uses these folders yet.
    tools::clean_up();
    update::clean_up();
    let viewport = egui::ViewportBuilder::default()
        .with_title("MusicDownloader")
        .with_inner_size([1000.0, 700.0])
        .with_min_inner_size([620.0, 420.0])
        .with_icon(egui::IconData { rgba: icon::pixels(64), width: 64, height: 64 });
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "MusicDownloader",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(&cc.egui_ctx, instance, inputs)))),
    )
}

/// Sets up the bundled tools and runs each, for release builds to prove
/// themselves on a clean machine.
fn self_test() -> i32 {
    let cancel = util::Cancel::default();
    let check = || -> util::Result<()> {
        tools::ensure(&cancel, |label, done| eprintln!("{label} {:.0}%", done * 100.0))?;
        for (tool, argument) in
            [(tools::ytdlp(), "--version"), (tools::node(), "--version"), (tools::ffmpeg(), "-version")]
        {
            let mut command = util::command(&tool);
            command.arg(argument);
            if !util::run(command, &cancel, None, |_| false)?.status.success() {
                return Err(util::Error::other(format!("{} did not run.", tool.display())));
            }
        }
        Ok(())
    };
    match check() {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}
