//! What the app is doing. Work happens on other threads, which send back
//! changes for the interface thread to apply; it alone owns this state.
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, Sender, channel},
    thread,
    time::{Duration, Instant},
};

use eframe::egui::{self, Context};

use crate::{
    accounts::{self, Service},
    art::ArtCache,
    audio, catalog,
    catalog::SourceChoice,
    download::{self, Exported, Stage},
    feed::{self, Feed},
    install,
    model::{MAX_TRACKS, Pending, Preferences, Provider, Status, Track, parse_link},
    player::Playing,
    quality::{Spectrum, length_warning},
    recent::{self, Recent},
    services::archive,
    tools, ui, update,
    util::{Cancel, Error, Kind, Result, parallel},
};

type Change = Box<dyn FnOnce(&mut App) + Send>;
#[derive(Clone)]
pub struct Mail {
    changes: Sender<Change>,
    ctx: Context,
}
impl Mail {
    fn send(&self, change: impl FnOnce(&mut App) + Send + 'static) {
        let _ = self.changes.send(Box::new(change));
        self.ctx.request_repaint();
    }
    /// For progress, where a tenth of a second late is no loss.
    fn send_lazily(&self, change: impl FnOnce(&mut App) + Send + 'static) {
        let _ = self.changes.send(Box::new(change));
        self.ctx.request_repaint_after(Duration::from_millis(100));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Tracks,
    Recent,
    Browse,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Dialog {
    Accounts,
    Settings,
}
pub struct Notice {
    pub text: String,
    pub error: bool,
    pub folder: Option<PathBuf>,
    until: Instant,
}
/// First-run setup: what to install, then how far along it is.
pub struct Setup {
    pub install: bool,
    pub desktop: bool,
    pub agreed: bool,
    pub progress: Option<(String, f32)>,
    pub error: Option<String>,
}
pub enum Column {
    Loading,
    Ready(Feed),
    Failed(String),
}
#[derive(Clone, Copy)]
pub enum Range {
    Measuring,
    Failed,
    Known(Spectrum),
}
pub enum Sources {
    Loading,
    Ready(Vec<(SourceChoice, Range)>),
    Failed(String),
}
pub enum Preview {
    Loading(u64),
    Playing(Box<Playing>),
}

pub struct App {
    pub ctx: Context,
    pub mail: Mail,
    changes: Receiver<Change>,
    pub prefs: Preferences,
    saved_prefs: Preferences,
    pub setup: Option<Setup>,
    pub tools_progress: Option<(String, f32)>,
    pub tracks: Vec<Track>,
    pub view: View,
    pub recent: Recent,
    pub dialog: Option<Dialog>,
    pub notice: Option<Notice>,
    pub input: String,
    /// The track whose details are open.
    pub open: Option<u64>,
    pub art: ArtCache,

    /// Links being opened right now.
    pub opening: usize,
    imports: Cancel,
    /// Stops one download each.
    exports: HashMap<u64, Cancel>,
    /// The tracks in the current or latest export.
    pub run: Vec<u64>,

    pub query: String,
    pub columns: HashMap<Provider, Column>,
    pub browse_one: Provider,
    browsing: Cancel,
    pub sources: HashMap<u64, Sources>,
    comparing: Cancel,
    pub measuring: Option<u64>,
    pub preview: Option<Preview>,
    previewing: Cancel,

    pub accounts: accounts::Accounts,
    pub signing_in: Option<Service>,
    pub account_error: Option<(Service, String)>,
    signing: Cancel,
    pub new_version: Option<String>,
    pub checking_updates: bool,
}

fn prefs_file() -> PathBuf {
    tools::folder("").join("settings.json")
}
impl App {
    /// `inputs` are links and files to start with, as when files are dropped
    /// on the program or opened with it.
    pub fn new(ctx: &Context, inputs: Vec<String>) -> Self {
        ui::style(ctx);
        let (changes_in, changes) = channel();
        let prefs = Preferences::load(&prefs_file());
        let first_run = !prefs_file().exists();
        let mut app = Self {
            mail: Mail { changes: changes_in, ctx: ctx.clone() },
            ctx: ctx.clone(),
            changes,
            saved_prefs: prefs.clone(),
            prefs,
            setup: first_run.then(|| Setup {
                install: install::installable(),
                desktop: false,
                agreed: false,
                progress: None,
                error: None,
            }),
            tools_progress: None,
            tracks: Vec::new(),
            view: View::Tracks,
            recent: Recent::load(tools::home().join("recent.jsonl")),
            dialog: None,
            notice: None,
            input: String::new(),
            open: None,
            art: ArtCache::new(ctx),
            opening: 0,
            imports: Cancel::default(),
            exports: HashMap::new(),
            run: Vec::new(),
            query: String::new(),
            columns: HashMap::new(),
            browse_one: Provider::YouTube,
            browsing: Cancel::default(),
            sources: HashMap::new(),
            comparing: Cancel::default(),
            measuring: None,
            preview: None,
            previewing: Cancel::default(),
            accounts: accounts::current(),
            signing_in: None,
            account_error: None,
            signing: Cancel::default(),
            new_version: None,
            checking_updates: false,
        };
        if !first_run {
            app.start_up();
        }
        app.restore_queue();
        let (files, links): (Vec<_>, Vec<_>) = inputs.into_iter().partition(|input| Path::new(input).exists());
        app.add_files(&files.into_iter().map(PathBuf::from).collect::<Vec<_>>());
        app.input = links.join(" ");
        app.submit();
        app
    }
    fn start_up(&mut self) {
        thread::spawn(|| {
            tools::clean_up();
            update::clean_up();
            install::refresh();
        });
        self.prepare_tools();
        if self.prefs.auto_update {
            self.check_updates(false);
        }
    }

    // ---- Setup, tools, and updates

    pub fn run_setup(&mut self) {
        let Some(setup) = &mut self.setup else { return };
        setup.progress = Some(("Installing".into(), 0.0));
        setup.error = None;
        let (install, desktop) = (setup.install, setup.desktop);
        let mail = self.mail.clone();
        thread::spawn(move || {
            let report = mail.clone();
            let work = || -> Result<Option<PathBuf>> {
                tools::ensure(&Cancel::default(), |label, done| {
                    let label = format!("Downloading {label}");
                    report.send_lazily(move |app| {
                        if let Some(setup) = &mut app.setup {
                            setup.progress = Some((label, done));
                        }
                    });
                })?;
                install.then(|| install::install(desktop)).transpose()
            };
            let result = work();
            mail.send(move |app| match result {
                Ok(installed) => app.finish_setup(installed),
                Err(error) => {
                    if let Some(setup) = &mut app.setup {
                        setup.progress = None;
                        setup.error = Some(error.message);
                    }
                }
            });
        });
    }
    fn finish_setup(&mut self, installed: Option<PathBuf>) {
        self.setup = None;
        self.prefs.save(&prefs_file());
        self.saved_prefs = self.prefs.clone();
        // Carry on in the installed copy, which is the one that stays.
        if let Some(program) = installed
            && update::start(&program).is_ok()
        {
            return self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.start_up();
    }
    pub fn prepare_tools(&mut self) {
        if tools::ready() {
            return;
        }
        self.tools_progress = Some((String::new(), 0.0));
        let mail = self.mail.clone();
        thread::spawn(move || {
            let report = mail.clone();
            let result = tools::ensure(&Cancel::default(), |label, done| {
                let label = label.to_string();
                report.send_lazily(move |app| app.tools_progress = Some((label, done)));
            });
            mail.send(move |app| {
                app.tools_progress = None;
                if let Err(error) = result {
                    app.notify(error.message, true);
                }
            });
        });
    }
    pub fn check_updates(&mut self, asked: bool) {
        self.checking_updates = true;
        let mail = self.mail.clone();
        thread::spawn(move || {
            let cancel = Cancel::default();
            // The tools a first start is still fetching are already current.
            let result = tools::ensure(&cancel, |_, _| {})
                .and_then(|()| tools::update_ytdlp(&cancel, asked))
                .and_then(|engine| Ok((engine, update::update_app(&cancel)?)));
            mail.send(move |app| {
                app.checking_updates = false;
                match result {
                    Ok((_, Some(version))) => app.new_version = Some(version),
                    Ok((Some(engine), None)) if asked => {
                        app.notify(format!("Download engine updated to {engine}."), false)
                    }
                    Ok(_) if asked => app.notify("Everything is up to date.", false),
                    Err(error) if asked => app.notify(error.message, true),
                    _ => {}
                }
            });
        });
    }
    pub fn restart(&mut self) {
        match update::start(&update::PROGRAM) {
            Ok(()) => self.ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(error) => self.notify(error.message, true),
        }
    }

    // ---- Shared state

    pub fn notify(&mut self, text: impl Into<String>, error: bool) {
        // A problem stays until it is dismissed or something new is started.
        let until = Instant::now() + Duration::from_secs(8);
        self.notice = Some(Notice { text: text.into(), error, folder: None, until });
        self.ctx.request_repaint_after(until - Instant::now());
    }
    pub fn track(&mut self, id: u64) -> Option<&mut Track> {
        self.tracks.iter_mut().find(|track| track.id == id)
    }
    pub fn has(&self, id: u64) -> bool {
        self.tracks.iter().any(|track| track.id == id)
    }
    pub fn exporting(&self) -> bool {
        self.tracks.iter().any(|track| track.status.working())
    }
    /// How many of the current run are finished, failed, and in it at all.
    pub fn run_counts(&self) -> (usize, usize, usize, f32) {
        let (mut done, mut failed, mut all, mut progress) = (0, 0, 0, 0.0);
        for track in self.tracks.iter().filter(|track| self.run.binary_search(&track.id).is_ok()) {
            all += 1;
            match track.status {
                Status::Done => done += 1,
                Status::Error => failed += 1,
                status if status.working() => progress += track.progress,
                _ => all -= 1,
            }
        }
        (done, failed, all, (done as f32 + failed as f32 + progress) / all.max(1) as f32)
    }

    // ---- Adding music

    /// One field takes links, several links at once, or words to search for.
    pub fn submit(&mut self) {
        let input = std::mem::take(&mut self.input);
        let input = input.trim();
        if input.is_empty() {
            return;
        }
        let links: Vec<String> =
            input.split_whitespace().filter(|part| parse_link(part).is_ok()).map(String::from).collect();
        if links.is_empty() || links.len() < input.split_whitespace().count() {
            self.search(input.into());
        } else {
            for link in links {
                self.open_link(link);
            }
        }
    }
    /// Adds a row from Browse. Internet Archive rows are whole albums.
    pub fn add_found(&mut self, track: Track) {
        match track.source_url.clone().filter(|url| archive::is_item(url)) {
            Some(link) => self.open_link(link),
            None => self.add(vec![track]),
        }
    }
    /// Looks at a playlist again and lists only what isn't saved yet.
    pub fn check_playlist(&mut self, link: String) {
        self.open(link, true);
    }
    fn open_link(&mut self, link: String) {
        self.open(link, false);
    }
    fn open(&mut self, link: String, only_new: bool) {
        if self.imports.is_cancelled() {
            self.imports = Cancel::default();
        }
        self.opening += 1;
        self.view = View::Tracks;
        self.notice = None;
        let (mail, cancel) = (self.mail.clone(), self.imports.clone());
        thread::spawn(move || {
            let result = catalog::resolve(&link, &cancel);
            mail.send(move |app| {
                app.opening -= 1;
                match result {
                    Ok(listing) => {
                        if let Some(notice) = listing.notice {
                            app.notify(notice, false);
                        }
                        let mut tracks = listing.tracks;
                        if only_new {
                            tracks.retain(|track| !app.recent.has(track));
                            if tracks.is_empty() {
                                app.notify(format!("Nothing new in {}.", listing.title), false);
                            }
                        }
                        app.add(tracks);
                    }
                    Err(error) if error.kind == Kind::Cancelled => {}
                    Err(error) => {
                        // Links that failed go back where they can be tried again.
                        let failed =
                            app.notice.as_ref().filter(|notice| notice.error).map(|notice| notice.text.clone());
                        app.input = format!("{} {link}", app.input).trim().into();
                        app.failed(error);
                        if let (Some(earlier), Some(notice)) = (failed, &mut app.notice)
                            && !earlier.contains(&notice.text)
                        {
                            notice.text = format!("{earlier}\n{}", notice.text);
                        }
                    }
                }
            });
        });
    }
    fn failed(&mut self, error: Error) {
        if error.kind == Kind::Account {
            self.dialog = Some(Dialog::Accounts);
        }
        self.notify(error.message, true);
    }
    pub fn add_files(&mut self, paths: &[PathBuf]) {
        let mut tracks = Vec::new();
        for path in paths {
            // A dropped folder means the audio inside it.
            let found: Vec<PathBuf> = if path.is_dir() {
                let mut files: Vec<PathBuf> =
                    std::fs::read_dir(path).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
                files.retain(|file| Track::from_file(file).is_ok());
                files.sort();
                files
            } else {
                vec![path.clone()]
            };
            for file in found {
                match Track::from_file(&file) {
                    Ok(track) => tracks.push(track),
                    Err(error) => self.notify(error.message, true),
                }
            }
        }
        self.add(tracks);
        self.view = View::Tracks;
    }
    /// Lists tracks at once, then finds the audio for those that need it.
    pub fn add(&mut self, tracks: Vec<Track>) {
        if self.tracks.len() + tracks.len() > MAX_TRACKS {
            return self.notify(format!("The list holds up to {MAX_TRACKS} tracks. Clear it to add these."), true);
        }
        if self.imports.is_cancelled() {
            self.imports = Cancel::default();
        }
        let listed: HashSet<_> = self.tracks.iter().map(place).collect();
        let (all, mut tracks) = (tracks.len(), tracks);
        tracks.retain(|track| !listed.contains(&place(track)));
        if tracks.is_empty() && all > 0 {
            return self.notify("That is already in the list.", false);
        }
        for track in &mut tracks {
            track.saved_before = track.file.is_none() && self.recent.has(track);
            track.selected &= !track.saved_before;
        }
        let pending: Vec<Track> = tracks.iter().filter(|track| track.pending != Pending::Nothing).cloned().collect();
        self.tracks.extend(tracks);
        self.save_queue();
        if pending.is_empty() {
            return;
        }
        let (mail, cancel) = (self.mail.clone(), self.imports.clone());
        thread::spawn(move || {
            parallel(&pending, 6, |_, track| {
                let id = track.id;
                let done = catalog::complete(track.clone(), &cancel);
                let cancelled = cancel.is_cancelled();
                mail.send(move |app| {
                    if let Some(track) = app.track(id) {
                        if !cancelled {
                            *track = Track { selected: track.selected, saved_before: track.saved_before, ..done };
                        } else if track.status == Status::Matching {
                            track.fail("Stopped before its audio was found.");
                        }
                    }
                });
            });
        });
    }
    /// Tries again to find audio for tracks that have none.
    pub fn retry_match(&mut self, id: u64) {
        let Some(track) = self.track(id) else { return };
        track.status = Status::Matching;
        track.error = None;
        track.pending = Pending::Match;
        let track = track.clone();
        self.tracks.retain(|other| other.id != id);
        self.add(vec![track]);
    }
    pub fn stop_adding(&mut self) {
        self.imports.cancel();
    }
    pub fn remove(&mut self, id: u64) {
        if let Some(export) = self.exports.get(&id) {
            export.cancel();
        }
        self.tracks.retain(|track| track.id != id);
        self.sources.remove(&id);
        if self.open == Some(id) {
            self.open = None;
        }
    }
    pub fn clear(&mut self) {
        self.imports.cancel();
        self.tracks.retain(|track| track.status.working());
        self.open = None;
        self.sources.clear();
    }

    // ---- Browsing

    pub fn search(&mut self, query: String) {
        self.view = View::Browse;
        self.query = query;
        self.columns.clear();
        self.browsing.cancel();
        self.browsing = Cancel::default();
    }
    /// Columns load when they are first shown.
    pub fn load_column(&mut self, provider: Provider, fresh: bool) {
        self.columns.insert(provider, Column::Loading);
        let (mail, query, cancel) = (self.mail.clone(), self.query.clone(), self.browsing.clone());
        thread::spawn(move || {
            let result = feed::load(provider, &query, 50, fresh, &cancel);
            mail.send(move |app| {
                if !cancel.is_cancelled() {
                    app.columns.insert(
                        provider,
                        match result {
                            Ok(feed) => Column::Ready(feed),
                            Err(error) => Column::Failed(error.message),
                        },
                    );
                }
            });
        });
    }

    // ---- Exporting

    pub fn export(&mut self, ids: &[u64]) {
        if !self.exporting() {
            self.run.clear();
        }
        let mut queue = Vec::new();
        for track in &mut self.tracks {
            if !ids.contains(&track.id) || track.status.working() || !track.playable() {
                continue;
            }
            // Already saved exactly as asked.
            if track.status == Status::Done && track.output.as_ref().is_some_and(|path| path.is_file()) {
                continue;
            }
            track.status = Status::Waiting;
            track.progress = 0.0;
            track.error = None;
            self.run.push(track.id);
            let cancel = Cancel::default();
            self.exports.insert(track.id, cancel.clone());
            queue.push((track.clone(), cancel));
        }
        self.run.sort_unstable();
        self.run.dedup();
        if queue.is_empty() {
            return self.notify("These tracks are already saved.", false);
        }
        self.notice = None;
        let (mail, prefs) = (self.mail.clone(), self.prefs.clone());
        thread::spawn(move || {
            // More than the transfer and conversion limits, so neither starves.
            parallel(&queue, 10, |_, (track, cancel)| {
                let id = track.id;
                let result = download::export(track, &prefs, cancel, |stage, value| {
                    mail.send_lazily(move |app| {
                        if let Some(track) = app.track(id).filter(|track| track.status.working()) {
                            track.progress = value;
                            track.status = match stage {
                                Stage::Comparing => Status::Comparing,
                                Stage::Fetching => Status::Fetching,
                                Stage::Converting => Status::Converting,
                            };
                        }
                    });
                });
                let prefs = prefs.clone();
                mail.send(move |app| app.exported(id, result, &prefs));
            });
        });
    }
    fn exported(&mut self, id: u64, result: Result<Exported>, prefs: &Preferences) {
        let current = prefs.same_export(&self.prefs);
        self.exports.remove(&id);
        let Some(track) = self.track(id) else { return };
        match result {
            Ok(done) => {
                track.status = Status::Done;
                track.progress = 1.0;
                track.extension = done.extension;
                track.quality = done.quality.or(track.quality.take());
                track.measurement = done.measurement;
                track.warning = done.warning;
                if let Some((url, matched)) = done.replacement {
                    track.source_url = Some(url);
                    track.matched = Some(matched);
                    track.replaced = true;
                }
                let saved = track.clone();
                track.output = Some(done.path.clone());
                // The settings changed while this one was being made.
                if !current {
                    track.reset();
                }
                self.recent.add(&saved, &done.path);
            }
            Err(error) if error.kind == Kind::Cancelled => track.reset(),
            Err(error) => {
                let account = error.kind == Kind::Account;
                track.fail(error.message);
                if account {
                    self.dialog = Some(Dialog::Accounts);
                }
            }
        }
        if !self.exporting() {
            let (done, failed, ..) = self.run_counts();
            if done + failed == 0 {
                return;
            }
            let saved = format!("Saved {done} track{}.", if done == 1 { "" } else { "s" });
            self.save_queue();
            self.notify(
                if failed == 0 { saved } else { format!("{saved} {failed} failed; each says why.") },
                failed > 0,
            );
            if self.prefs.playlist_files {
                let mut lists: Vec<(String, PathBuf)> = Vec::new();
                for track in self.tracks.iter().filter(|track| self.run.binary_search(&track.id).is_ok()) {
                    if let (Some(name), Some(folder)) =
                        (&track.collection, track.output.as_ref().and_then(|path| path.parent()))
                    {
                        lists.push((name.clone(), folder.into()));
                    }
                }
                lists.sort();
                lists.dedup();
                lists.iter().for_each(|(name, folder)| self.recent.write_playlist(name, folder));
            }
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
            let folder = self.tracks.iter().find(|track| track.id == id).and_then(|track| track.output.clone());
            if let Some(notice) = &mut self.notice {
                notice.folder = folder.filter(|_| done > 0);
            }
        }
    }
    pub fn stop_exporting(&mut self) {
        self.exports.values().for_each(Cancel::cancel);
    }

    // ---- One track

    pub fn compare_sources(&mut self, id: u64) {
        let Some(names) = self.track(id).and_then(|track| track.search.clone()) else { return };
        self.comparing.cancel();
        self.comparing = Cancel::default();
        self.sources.retain(|_, sources| matches!(sources, Sources::Ready(_)));
        self.sources.insert(id, Sources::Loading);
        let (mail, cancel) = (self.mail.clone(), self.comparing.clone());
        thread::spawn(move || {
            let choices = catalog::source_choices(&names, &cancel);
            if cancel.is_cancelled() {
                return;
            }
            let streams: Vec<_> = choices.iter().flatten().map(|choice| choice.stream.clone()).collect();
            mail.send(move |app| {
                app.sources.insert(
                    id,
                    match choices {
                        Ok(choices) => {
                            Sources::Ready(choices.into_iter().map(|choice| (choice, Range::Measuring)).collect())
                        }
                        Err(error) => Sources::Failed(error.message),
                    },
                );
            });
            parallel(&streams, 3, |index, stream| {
                let range = audio::sample_stream(stream, &cancel).map_or(Range::Failed, Range::Known);
                mail.send(move |app| {
                    if let Some(Sources::Ready(choices)) = app.sources.get_mut(&id)
                        && let Some(choice) = choices.get_mut(index)
                    {
                        choice.1 = range;
                    }
                });
            });
        });
    }
    pub fn use_source(&mut self, id: u64, choice: &SourceChoice) {
        let Some(track) = self.track(id).filter(|track| !track.status.working()) else { return };
        track.source_url = Some(choice.url.clone());
        track.matched = Some(choice.matched.clone());
        track.quality = Some(choice.quality.clone());
        track.extension = choice.extension.clone();
        track.original_download = choice.original_download;
        track.artist_link = choice.artist_link.clone();
        track.replaced = false;
        track.selected = true;
        track.reset();
        self.stop_preview();
    }
    pub fn measure(&mut self, id: u64) {
        let Some(track) = self.track(id).cloned() else { return };
        self.measuring = Some(id);
        let mail = self.mail.clone();
        thread::spawn(move || {
            let cancel = Cancel::default();
            let work = || -> Result<_> {
                if let Some(path) = track.output.as_ref().filter(|path| path.is_file()) {
                    return Ok((audio::measure(path, &cancel)?, None));
                }
                let folder = tools::work_folder()?;
                let file = download::fetch(&track, folder.path(), &cancel, |_| {})?.file;
                Ok((audio::measure(&file.path, &cancel)?, file.quality))
            };
            let result = work();
            mail.send(move |app| {
                app.measuring = None;
                match result {
                    Ok((value, quality)) => {
                        if let Some(track) = app.track(id) {
                            track.warning = length_warning(track.duration, value.duration);
                            track.quality = quality.or(track.quality.take());
                            track.measurement = Some(value);
                        }
                    }
                    Err(error) => app.failed(error),
                }
            });
        });
    }
    pub fn toggle_preview(&mut self, track: &Track) {
        let id = track.id;
        let current = match &self.preview {
            Some(Preview::Loading(id)) => Some(*id),
            Some(Preview::Playing(playing)) => Some(playing.id),
            None => None,
        };
        self.stop_preview();
        if current == Some(id) {
            return;
        }
        self.previewing = Cancel::default();
        self.preview = Some(Preview::Loading(id));
        let (mail, cancel, track) = (self.mail.clone(), self.previewing.clone(), track.clone());
        thread::spawn(move || {
            let work = || -> Result<_> {
                // A row from Browse may not have its audio yet.
                let mut track = catalog::complete(track, &cancel);
                if let Some(link) = track.source_url.as_deref().filter(|url| archive::is_item(url)) {
                    track = catalog::resolve(link, &cancel)?.tracks.swap_remove(0);
                }
                let folder = tools::work_folder()?;
                Ok((download::preview(&track, folder.path(), &cancel)?, folder))
            };
            let result = work();
            mail.send(move |app| {
                if cancel.is_cancelled() {
                    return;
                }
                app.preview = None;
                match result.and_then(|(path, folder)| Playing::start(id, &path, folder)) {
                    Ok(playing) => app.preview = Some(Preview::Playing(Box::new(playing))),
                    Err(error) => app.failed(error),
                }
            });
        });
    }
    pub fn stop_preview(&mut self) {
        self.previewing.cancel();
        self.preview = None;
    }

    // ---- Accounts

    pub fn connect(&mut self, service: Service, browser: Option<&'static str>) {
        self.signing = Cancel::default();
        self.signing_in = Some(service);
        self.account_error = None;
        let (mail, cancel) = (self.mail.clone(), self.signing.clone());
        thread::spawn(move || {
            let result = match browser {
                Some(browser) => accounts::use_browser(service, browser, &cancel),
                None => accounts::sign_in(service, &cancel),
            };
            mail.send(move |app| {
                app.signing_in = None;
                app.accounts = accounts::current();
                if let Err(error) = result
                    && error.kind != Kind::Cancelled
                {
                    app.account_error = Some((service, error.message));
                }
            });
        });
    }
    pub fn stop_connecting(&mut self) {
        self.signing.cancel();
    }
    pub fn disconnect(&mut self, service: Service) {
        if let Err(error) = accounts::sign_out(service) {
            self.account_error = Some((service, error.message));
        }
        self.accounts = accounts::current();
    }

    /// Unfinished tracks come back next time. Finished ones are in Recent.
    fn save_queue(&self) {
        let left: Vec<&Track> = self.tracks.iter().filter(|track| track.status != Status::Done).collect();
        if let Ok(json) = serde_json::to_vec(&left) {
            let _ = std::fs::write(tools::home().join("queue.json"), json);
        }
    }
    fn restore_queue(&mut self) {
        let left: Vec<Track> = std::fs::read(tools::home().join("queue.json"))
            .ok()
            .and_then(|json| serde_json::from_slice(&json).ok())
            .unwrap_or_default();
        self.add(left);
        for track in &mut self.tracks {
            if track.pending != Pending::Nothing {
                track.status = Status::Matching;
            } else if track.error.is_some() {
                track.status = Status::Error;
            }
        }
    }
    fn stop_everything(&mut self) {
        self.stop_exporting();
        for cancel in [&self.imports, &self.browsing, &self.comparing, &self.previewing, &self.signing] {
            cancel.cancel();
        }
    }
}
/// A song can be listed twice, but only for different albums or folders.
fn place(track: &Track) -> (String, Option<String>, Option<PathBuf>) {
    (recent::key(track), track.collection.clone(), track.file.clone())
}
impl eframe::App for App {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        while let Ok(change) = self.changes.try_recv() {
            change(self);
        }
        self.art.begin_frame();
        if self.notice.as_ref().is_some_and(|notice| !notice.error && Instant::now() >= notice.until) {
            self.notice = None;
        }
        if let Some(Preview::Playing(playing)) = &self.preview {
            if playing.finished() {
                self.preview = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
        if self.prefs != self.saved_prefs && self.setup.is_none() {
            if !self.prefs.same_export(&self.saved_prefs) {
                for track in self.tracks.iter_mut().filter(|track| track.status == Status::Done) {
                    track.reset();
                }
            }
            self.prefs.save(&prefs_file());
            self.saved_prefs = self.prefs.clone();
        }
    }
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui::show(self, ui);
    }
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_queue();
        // Downloads run as other programs, which would outlive this one.
        self.stop_everything();
        let deadline = Instant::now() + Duration::from_secs(3);
        while crate::util::running() > 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        let _ = std::fs::remove_dir_all(tools::home().join("work"));
    }
}

/// Shows a finished file in the system's file manager.
pub fn reveal(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let target =
            if path.is_file() { format!("/select,\"{}\"", path.display()) } else { format!("\"{}\"", path.display()) };
        let _ = std::process::Command::new("explorer").raw_arg(target).spawn();
    }
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open")
        .arg(if path.is_file() { path.parent().unwrap_or(path) } else { path })
        .spawn();
}
