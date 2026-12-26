//! Gets a track's audio, converts it, and saves it where the listener asked.
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

use crate::{
    activity, audio,
    catalog::{better_source, find_match},
    extractor::{self, Download},
    model::{Format, Match, Preferences, Provider, Track, output_name, safe_filename},
    quality::{Measurement, SourceQuality, length_warning},
    services::lyrics,
    tools,
    util::{Cancel, Error, Kind, Result, Slots, http_get, save_body},
};

pub struct Fetched {
    pub file: Download,
    /// Another upload was used because the chosen one refused.
    pub replacement: Option<(String, Match)>,
}
/// A source can refuse only once its stream is opened: protection, removal,
/// region or bot blocks, dead links. Retry it once, then use the next-best
/// uploads of the same recording.
pub fn fetch(track: &Track, folder: &Path, cancel: &Cancel, progress: impl Fn(f32) + Sync) -> Result<Fetched> {
    if let Some(file) = &track.file {
        if !file.is_file() {
            return Err(Error::other("This file was moved or deleted."));
        }
        let file = Download { path: file.clone(), extension: track.extension.clone(), remux_to: None, quality: None };
        return Ok(Fetched { file, replacement: None });
    }
    let attempt = |url: &str| -> Result<Download> {
        let once = || {
            if matches!(track.provider, Provider::Direct | Provider::Archive) {
                direct(url, &track.extension, folder, cancel, &progress)
            } else {
                extractor::download(url, folder, cancel, &progress)
            }
        };
        once().or_else(|error| {
            if error.kind != Kind::Retry {
                return Err(error);
            }
            activity::say("Trying once more");
            cancel.sleep(Duration::from_millis(1500))?;
            // The first failure says more than its retry's.
            once().map_err(|retry| if retry.kind == Kind::Cancelled { retry } else { error })
        })
    };
    let source = track.source_url.as_deref();
    let mut failure = match source.map(attempt) {
        Some(Ok(file)) => return Ok(Fetched { file, replacement: None }),
        Some(Err(error)) => error,
        None => Error::other(track.error.as_deref().unwrap_or("This track has no downloadable audio.")),
    };
    let mut tried: Vec<String> = source.map(String::from).into_iter().collect();
    while let Some(names) = track.search.as_ref().filter(|_| tried.len() <= 5) {
        cancel.check()?;
        if matches!(failure.kind, Kind::Cancelled | Kind::Account) {
            break;
        }
        activity::say("Looking for another upload of this song");
        let Ok(found) = find_match(names, &tried, cancel) else {
            cancel.check()?;
            failure.message += " No other upload of this track was found.";
            break;
        };
        activity::say(format!("Using another upload: {}, from {}", found.matched.title, found.matched.channel));
        tried.push(found.url.clone());
        match attempt(&found.url) {
            Ok(file) => return Ok(Fetched { file, replacement: Some((found.url, found.matched)) }),
            Err(error) => failure = error,
        }
    }
    Err(failure)
}
fn direct(url: &str, extension: &str, folder: &Path, cancel: &Cancel, progress: &impl Fn(f32)) -> Result<Download> {
    let response = http_get(url, &[("Accept-Encoding", "identity")], None)?;
    let status = response.status();
    if !status.is_success() {
        let message = format!("The link answered {}. It may have expired or need a sign-in.", status.as_u16());
        return Err(if status.is_server_error() { Error::retry(message) } else { Error::other(message) });
    }
    let kind =
        response.headers().get("content-type").and_then(|value| value.to_str().ok()).unwrap_or("").to_lowercase();
    if kind.starts_with("text/") || kind.contains("json") || kind.contains("xml") {
        return Err(Error::other("This link opened a page instead of audio."));
    }
    let path = folder.join(format!("source.{extension}"));
    let received = save_body(response, url, &path, cancel, |received, total| {
        if let Some(total) = total.filter(|total| *total > 0) {
            progress(received as f32 / total as f32);
        }
    })?;
    if received == 0 {
        return Err(Error::retry("The link returned an empty file."));
    }
    Ok(Download { path, extension: extension.into(), remux_to: None, quality: None })
}

pub struct Exported {
    pub path: PathBuf,
    pub quality: Option<SourceQuality>,
    pub measurement: Option<Measurement>,
    pub warning: Option<String>,
    pub replacement: Option<(String, Match)>,
}
pub enum Stage {
    Comparing,
    Fetching,
    Converting,
}
pub fn export(
    track: &Track,
    prefs: &Preferences,
    cancel: &Cancel,
    report: impl Fn(Stage, f32) + Sync,
) -> Result<Exported> {
    static TRANSFERS: Slots = Slots::new(6);
    let mut better = None;
    if prefs.best_source {
        static COMPARISONS: Slots = Slots::new(2);
        let _slot = COMPARISONS.take(cancel)?;
        report(Stage::Comparing, 0.0);
        activity::say("Comparing uploads");
        better = better_source(track, cancel);
        cancel.check()?;
        activity::say(match &better {
            Some(choice) => format!("{} has a better-sounding upload", choice.provider.name()),
            None => "The chosen upload is the best one".into(),
        });
    }
    let chosen = better.map(|choice| Track {
        source_url: Some(choice.url),
        matched: Some(choice.matched),
        extension: choice.extension,
        ..track.clone()
    });
    let track = chosen.as_ref().unwrap_or(track);
    let work = tools::work_folder()?;
    let fetched = {
        let _slot = TRANSFERS.take(cancel)?;
        report(Stage::Fetching, 0.0);
        activity::say("Downloading");
        fetch(track, work.path(), cancel, |value| report(Stage::Fetching, value * 0.5))?
    };
    report(Stage::Converting, 0.5);
    let Fetched { file, replacement } = fetched;
    let size = fs::metadata(&file.path).map_or(0.0, |file| file.len() as f64 / 1e6);
    let quality = file.quality.as_ref().map(|quality| format!(", {}", quality.label())).unwrap_or_default();
    activity::say(format!("Got {size:.1} MB{quality}"));
    activity::say(match prefs.format {
        Format::Original => "Keeping the original audio".into(),
        format => format!("Converting to {}", format.label()),
    });
    let picked = chosen.as_ref().and_then(|track| track.source_url.clone().zip(track.matched.clone()));
    let replacement = replacement.or(picked);
    let lyrics = prefs.lyrics.then(|| lyrics::find(track)).flatten();
    let done =
        audio::convert(&file.path, file.remux_to, track, lyrics.as_deref(), prefs, work.path(), cancel, |value| {
            report(Stage::Converting, 0.5 + value * 0.5);
        })?;
    cancel.check()?;
    let extension = match prefs.format {
        Format::Original => file.remux_to.unwrap_or(&file.extension).to_string(),
        format => format.extension().into(),
    };
    let mut folder = prefs.output_folder();
    if let Some(collection) = track.collection.as_ref().filter(|_| prefs.collection_folders) {
        folder.push(safe_filename(collection));
    }
    let path = save(&done.path, &folder, &output_name(track, prefs.naming, &extension), track.file.is_some())?;
    activity::say(format!("Saved {}", path.file_name().unwrap_or_default().to_string_lossy()));
    if let Some(lyrics) = &lyrics {
        // Players look for them beside the song, under its name.
        // One that is already there isn't this app's to replace.
        if let Ok(mut file) = OpenOptions::new().write(true).create_new(true).open(path.with_extension("lrc")) {
            let _ = file.write_all(lyrics.as_bytes());
        }
    }
    Ok(Exported {
        path,
        quality: file.quality,
        warning: length_warning(track.duration, done.measurement.as_ref().and_then(|value| value.duration)),
        measurement: done.measurement,
        replacement,
    })
}
/// Moves a finished file into place under a name nothing else is using.
fn save(from: &Path, folder: &Path, name: &str, keep: bool) -> Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, "audio"));
    for copy in 1..1000 {
        let numbered = if copy == 1 { name.to_string() } else { format!("{stem} ({copy}).{extension}") };
        let path = folder.join(numbered);
        // Creating it claims the name against exports finishing alongside.
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => {
                // The work folder can be on another drive, where only a copy works.
                let moved =
                    if !keep && fs::rename(from, &path).is_ok() { Ok(()) } else { fs::copy(from, &path).map(drop) };
                if let Err(error) = moved {
                    let _ = fs::remove_file(&path);
                    return Err(error.into());
                }
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(Error::other("Too many files share this name. Choose another folder."))
}
/// Audio ready to play, decoded into `folder`.
pub fn preview(track: &Track, folder: &Path, cancel: &Cancel) -> Result<PathBuf> {
    let output = folder.join("preview.wav");
    match track.output.as_ref().filter(|path| path.is_file()) {
        Some(finished) => audio::decode_preview(finished, &output, cancel)?,
        None => audio::decode_preview(&fetch(track, folder, cancel, |_| {})?.file.path, &output, cancel)?,
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saving_never_overwrites() {
        let folder = tempfile::tempdir().unwrap();
        let out = folder.path().join("Album");
        let names: Vec<String> = (0..3)
            .map(|index| {
                let from = folder.path().join("from");
                fs::write(&from, format!("{index}")).unwrap();
                let saved = save(&from, &out, "A - Mr. B.mp3", false).unwrap();
                assert_eq!(fs::read_to_string(&saved).unwrap(), format!("{index}"));
                saved.file_name().unwrap().to_string_lossy().into_owned()
            })
            .collect();
        assert_eq!(names, ["A - Mr. B.mp3", "A - Mr. B (2).mp3", "A - Mr. B (3).mp3"]);
    }
    #[test]
    fn a_local_original_is_copied_not_moved() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("song.mp3");
        fs::write(&source, "audio").unwrap();
        let prefs =
            Preferences { format: Format::Original, folder: Some(folder.path().join("out")), ..Preferences::default() };
        let done = export(&Track::from_file(&source).unwrap(), &prefs, &Cancel::default(), |_, _| {}).unwrap();
        assert!(source.exists() && done.path.ends_with("out/song.mp3"));
    }
}
