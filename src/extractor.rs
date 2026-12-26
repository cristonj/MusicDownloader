//! Runs yt-dlp to read links and download audio, and explains its failures.
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

use serde::{Deserialize, de::IgnoredAny};

use crate::{
    accounts, activity,
    model::{MAX_TRACKS, extension_for, regex},
    quality::SourceQuality,
    tools,
    util::{Cancel, Error, Kind, Result, Slots, command, lock, run},
};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Thumbnail {
    pub url: Option<String>,
    pub width: Option<f64>,
}
/// What yt-dlp reports about a link. Any field may be missing or null.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Extracted {
    pub id: Option<String>,
    pub title: Option<String>,
    pub track: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub uploader: Option<String>,
    pub uploader_id: Option<String>,
    pub channel: Option<String>,
    pub duration: Option<f64>,
    pub url: Option<String>,
    pub webpage_url: Option<String>,
    pub ext: Option<String>,
    pub protocol: Option<String>,
    pub acodec: Option<String>,
    pub vcodec: Option<String>,
    pub abr: Option<f64>,
    pub tbr: Option<f64>,
    pub asr: Option<f64>,
    pub audio_channels: Option<f64>,
    pub format_id: Option<String>,
    pub is_live: Option<bool>,
    pub license: Option<String>,
    pub http_headers: Option<HashMap<String, String>>,
    pub thumbnail: Option<String>,
    pub thumbnails: Option<Vec<Thumbnail>>,
    pub entries: Option<Vec<Option<Extracted>>>,
    pub formats: Option<Vec<IgnoredAny>>,
    /// Unix seconds before which YouTube answers this stream with a refusal.
    pub available_at: Option<f64>,
    pub filepath: Option<PathBuf>,
}
impl Extracted {
    pub fn live(&self) -> bool {
        self.is_live == Some(true)
    }
    pub fn channel(&self) -> &str {
        self.channel.as_deref().or(self.uploader.as_deref()).unwrap_or("")
    }
    pub fn entries(&self) -> impl Iterator<Item = &Extracted> {
        self.entries.iter().flatten().flatten()
    }
    /// SoundCloud lists protected uploads with no formats rather than failing.
    pub fn no_formats(&self) -> bool {
        self.formats.as_ref().is_some_and(Vec::is_empty)
    }
    pub fn quality(&self) -> SourceQuality {
        SourceQuality {
            codec: self.acodec.clone().filter(|codec| codec != "none"),
            bitrate_kbps: self.abr.or(self.tbr).filter(|value| *value > 0.0),
            sample_rate: self.asr.map(|value| value as u32),
            channels: self.audio_channels.map(|value| value as u32),
        }
    }
    #[cfg(test)]
    pub fn protected() -> Self {
        Self { formats: Some(Vec::new()), ..Self::default() }
    }
}

const FORMAT: &str = "bestaudio[format_id!*=preview]/best[format_id!*=preview]";
/// Each one is a whole Python process.
static RUNNING: Slots = Slots::new(6);
#[derive(Clone, Copy, PartialEq)]
enum Client {
    Default,
    /// The connected account can be offered only a protected stream of a track
    /// that is served in the clear without it.
    SignedOut,
    Youtube(&'static str),
}
const OTHER_CLIENTS: [Client; 2] = [Client::Youtube("web_embedded"), Client::Youtube("web_safari")];

fn is_youtube(url: &str) -> bool {
    url.starts_with("ytsearch") || url.contains("youtube.com/") || url.contains("youtu.be/")
}
fn is_video(url: &str) -> bool {
    url.contains("youtube.com/watch") || url.contains("youtu.be/")
}
fn base(url: &str, client: Client, work: &Path, cancel: &Cancel) -> Result<Command> {
    tools::ensure(cancel, |_, _| {})?;
    let mut ytdlp = command(&tools::ytdlp());
    let session = if client == Client::SignedOut { Vec::new() } else { accounts::arguments(url, work, cancel)? };
    ytdlp
        .args(["--ignore-config", "--no-warnings", "--no-quiet", "--socket-timeout", "15", "--retries", "3"])
        .args(["--extractor-retries", "1", "--use-extractors", "youtube.*,soundcloud.*,bandcamp.*,jamendo.*"])
        .args(["--no-js-runtimes", "--js-runtimes"])
        .arg(format!("node:{}", tools::node().display()))
        .args(["-f", FORMAT]);
    if session.is_empty() {
        // Reuses SoundCloud client IDs and YouTube player code across runs.
        ytdlp.arg("--cache-dir").arg(tools::folder("cache"));
    } else {
        // Nothing read while signed in is kept.
        ytdlp.arg("--no-cache-dir").args(&session);
    }
    match client {
        Client::Youtube(name) => {
            ytdlp.args(["--extractor-args", &format!("youtube:player_client={name}")]);
        }
        // Links are normalized to www.youtube.com, which would otherwise hide
        // the formats a Music subscription adds.
        Client::Default if is_youtube(url) && !session.is_empty() => {
            ytdlp.args(["--extractor-args", "youtube:player_client=default,web_music"]);
        }
        _ => {}
    }
    Ok(ytdlp)
}
fn read(url: &str, flat: bool, client: Client, cancel: &Cancel) -> Result<Extracted> {
    let _slot = RUNNING.take(cancel)?;
    let work = tools::work_folder()?;
    let mut ytdlp = base(url, client, work.path(), cancel)?;
    ytdlp.args(["--no-progress", "--dump-single-json", "--skip-download"]);
    if flat {
        let end = MAX_TRACKS + 1;
        ytdlp.args(["--flat-playlist", "--ignore-no-formats-error", "--playlist-end", &end.to_string()]);
    } else {
        ytdlp.arg("--no-playlist");
    }
    let limit = Duration::from_secs(if flat { 120 } else { 60 });
    let output = run_ytdlp(ytdlp.args(["--", url]), cancel, Some(limit), |_| false)?;
    if !output.status.success() {
        return Err(explain(&output.stderr, is_youtube(url)));
    }
    serde_json::from_slice(&output.stdout).map_err(|_| Error::retry("The source returned an invalid track list."))
}
fn run_ytdlp(
    ytdlp: &mut Command,
    cancel: &Cancel,
    timeout: Option<Duration>,
    line: impl Fn(&str) -> bool + Sync,
) -> Result<crate::util::Output> {
    let about = activity::about();
    let output = run(std::mem::replace(ytdlp, Command::new("")), cancel, timeout, |text| {
        // Its own account of what it is doing, apart from the data asked for.
        if text.starts_with('[') {
            // Where its temporary files go is of no interest.
            if !text.starts_with("[download]") {
                activity::during(about.clone(), || activity::say(text));
            }
            return true;
        }
        line(text)
    })?;
    if !output.status.success()
        && let Some(verdict) = output.stderr.lines().rfind(|text| text.starts_with("ERROR:"))
    {
        activity::problem(verdict);
    }
    Ok(output)
}
/// Tries the source as configured, then the ways around a refusal that serve
/// the same recording openly. Reports the first failure; later ones say less.
fn with_fallbacks<T>(url: &str, cancel: &Cancel, attempt: impl Fn(Client) -> Result<T>) -> Result<T> {
    let error = match attempt(Client::Default) {
        Ok(value) => return Ok(value),
        Err(error) => error,
    };
    let mut others = Vec::new();
    if error.kind == Kind::Drm && accounts::connected(url) {
        others.push(Client::SignedOut);
    }
    if is_video(url) && matches!(error.kind, Kind::Retry | Kind::Drm) {
        others.extend(OTHER_CLIENTS);
    }
    for client in others {
        cancel.check()?;
        activity::say("Trying another way in");
        if let Ok(value) = attempt(client) {
            return Ok(value);
        }
    }
    cancel.check()?;
    Err(error)
}

struct Saved {
    value: Arc<Extracted>,
    at: Instant,
}
// Matching reads the same uploads repeatedly. The short life keeps signed
// stream links from going stale.
static CACHE: LazyLock<Mutex<HashMap<String, Saved>>> = LazyLock::new(Default::default);
const CACHE_LIFE: Duration = Duration::from_secs(180);
pub fn extract(url: &str, flat: bool, cancel: &Cancel) -> Result<Arc<Extracted>> {
    let key = format!("{}:{flat}:{url}", accounts::revision());
    if let Some(saved) = lock(&CACHE).get(&key).filter(|saved| saved.at.elapsed() < CACHE_LIFE) {
        return Ok(saved.value.clone());
    }
    let value = Arc::new(with_fallbacks(url, cancel, |client| read(url, flat, client, cancel))?);
    let mut cache = lock(&CACHE);
    cache.retain(|_, saved| saved.at.elapsed() < CACHE_LIFE);
    cache.insert(key, Saved { value: value.clone(), at: Instant::now() });
    Ok(value)
}

#[derive(Clone, Debug)]
pub struct Download {
    pub path: PathBuf,
    pub extension: String,
    /// The audio is inside a video or a segmented container; copy it into this.
    pub remux_to: Option<&'static str>,
    pub quality: Option<SourceQuality>,
}
fn audio_extension(codec: &str) -> &'static str {
    if codec.contains("mp3") {
        "mp3"
    } else if codec.contains("opus") {
        "opus"
    } else if codec.contains("vorbis") {
        "ogg"
    } else {
        "m4a"
    }
}
/// Reads and downloads a link's best audio in one step, into `folder`.
pub fn download(url: &str, folder: &Path, cancel: &Cancel, progress: impl Fn(f32) + Sync) -> Result<Download> {
    with_fallbacks(url, cancel, |client| download_with(url, folder, client, cancel, &progress))
}
fn download_with(
    url: &str,
    folder: &Path,
    client: Client,
    cancel: &Cancel,
    progress: &(impl Fn(f32) + Sync),
) -> Result<Download> {
    let work = tools::work_folder()?;
    let mut ytdlp = base(url, client, work.path(), cancel)?;
    ytdlp
        .args(["--no-playlist", "--match-filters", "!is_live", "--fixup", "never", "--no-mtime"])
        .args(["--force-overwrites", "-N", "4", "--newline", "--progress", "--progress-template"])
        .arg(concat!(
            "download:@@%(progress.downloaded_bytes)s/%(progress.total_bytes)s/",
            "%(progress.total_bytes_estimate)s"
        ))
        .args(["--print", "after_move:%()j", "--ffmpeg-location"])
        .arg(tools::ffmpeg())
        .arg("-o")
        .arg(folder.join("source.%(ext)s"))
        .args(["--", url]);
    let output = run_ytdlp(&mut ytdlp, cancel, None, |line| {
        let Some(numbers) = line.strip_prefix("@@") else { return false };
        let mut parts = numbers.split('/').map(|part| part.parse::<f32>().ok());
        let done = parts.next().flatten().unwrap_or(0.0);
        let total = parts.find_map(|part| part.filter(|total| *total > 0.0));
        progress(total.map_or(0.0, |total| (done / total).clamp(0.0, 1.0)));
        true
    })?;
    if !output.status.success() {
        return Err(explain(&output.stderr, is_youtube(url)));
    }
    let info = output
        .stdout
        .split(|byte| *byte == b'\n')
        .find_map(|line| serde_json::from_slice::<Extracted>(line).ok())
        .ok_or_else(|| Error::other("Live streams cannot be downloaded."))?;
    let path = info
        .filepath
        .clone()
        .filter(|path| fs::metadata(path).is_ok_and(|file| file.len() > 0))
        .ok_or_else(|| Error::retry("The source returned an empty file."))?;
    let codec = info.acodec.as_deref().unwrap_or("");
    let plain = matches!(info.protocol.as_deref(), None | Some("http" | "https"));
    // Few players open audio alone in a WebM file.
    let webm = info.ext.as_deref() == Some("webm");
    let video = info.vcodec.as_deref().is_some_and(|codec| codec != "none");
    Ok(Download {
        extension: extension_for(info.ext.as_deref().unwrap_or("m4a")),
        remux_to: (!plain || video || webm).then(|| audio_extension(codec)),
        quality: Some(info.quality()),
        path,
    })
}

regex!(
    COOKIES,
    r"(?i)could not (?:copy|find|decrypt).*cookie|failed to decrypt|cookie database|keyring|keychain|DPAPI|cookies? (?:database|file)|browser.*not found"
);
regex!(PRIVATE, r"(?i)private video|video is private");
regex!(
    REMOVED,
    r"(?i)video (?:has been |was )?removed|has been deleted|no longer available|account.*terminated|video does not exist|HTTP Error 404"
);
regex!(DRM, r"(?i)DRM protected");
regex!(REGION, r"(?i)not available in your country|not available from your location|geo.?restrict|blocked.*country");
regex!(
    BLOCKED,
    r"(?i)confirm.{0,30}not a bot|bot.?check|automated (?:queries|requests)|too many requests|HTTP Error 429|IP address is blocked"
);
regex!(
    LOGIN,
    r"(?i)sign in to confirm your age|age.?restrict|login required|members.only|join this channel|premium.only|requires? authentication"
);
regex!(
    RUNTIME,
    r"(?i)failed to (?:load|extract).*python|error while loading shared libraries|GLIBC_|PyInstaller|read-only file system|no space left|permission denied|no such option|usage: yt-dlp"
);
regex!(TLS, r"(?i)certificate verify failed|CERTIFICATE_VERIFY_FAILED|unable to get local issuer");
regex!(
    FORMATS,
    r"(?i)requested format.*not available|no video formats|no formats found|only images are available|signature (?:extraction|solving)|challenge (?:extraction|solving)|n challenge|failed to extract.*(?:signature|player)"
);
regex!(
    REQUEST,
    r"(?i)HTTP Error (?:403|5\d\d)|timed? out|connection (?:reset|refused)|unable to download|page needs to be reloaded|video unavailable|sign in|getaddrinfo|name resolution"
);
/// Diagnostics can hold signed links, so a failure is classified, never shown.
fn explain(stderr: &str, youtube: bool) -> Error {
    let source = if youtube { "YouTube" } else { "The source" };
    let (kind, message) = if COOKIES.is_match(stderr) {
        (Kind::Account, "Could not read that browser's session. Close the browser and try again, or use the sign-in window in Accounts.".into())
    } else if PRIVATE.is_match(stderr) {
        (Kind::Other, "This track is private.".into())
    } else if REMOVED.is_match(stderr) {
        (Kind::Other, "This track has been removed from the source.".into())
    } else if DRM.is_match(stderr) {
        (Kind::Drm, "This upload is DRM-protected, so its audio can't be saved.".into())
    } else if REGION.is_match(stderr) {
        (Kind::Other, "This track is unavailable in your region.".into())
    } else if BLOCKED.is_match(stderr) {
        (
            Kind::Retry,
            format!("{source} is limiting requests from your connection. Wait a few minutes, then try again."),
        )
    } else if LOGIN.is_match(stderr) {
        (Kind::Account, "This track needs a signed-in account. Connect one under Accounts.".into())
    } else if RUNTIME.is_match(stderr) {
        (Kind::Other, "The download engine could not run. Restart the app, or check your free disk space.".into())
    } else if TLS.is_match(stderr) {
        (Kind::Other, "A secure connection to the source could not be made. Check your clock and network.".into())
    } else if FORMATS.is_match(stderr) {
        (Kind::Retry, "The source returned no usable audio.".into())
    } else if REQUEST.is_match(stderr) {
        (Kind::Retry, format!("{source} could not open this recording. Try again."))
    } else {
        (Kind::Retry, "The source could not provide a downloadable recording. Try again.".into())
    };
    Error { kind, message }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failures_are_explained_without_leaking_links() {
        let cases = [
            ("ERROR: [youtube] x: This video is DRM protected", Kind::Drm, "DRM"),
            ("ERROR: Sign in to confirm you’re not a bot", Kind::Retry, "limiting"),
            ("ERROR: Private video. Sign in if you've been granted access", Kind::Other, "private"),
            ("ERROR: Sign in to confirm your age", Kind::Account, "account"),
            ("ERROR: Could not copy Chrome cookie database", Kind::Account, "session"),
            (
                "ERROR: unable to download https://x.googlevideo.com/?sig=SECRET: HTTP Error 403",
                Kind::Retry,
                "could not open",
            ),
        ];
        for (log, kind, words) in cases {
            let error = explain(log, true);
            assert_eq!(error.kind, kind, "{log}");
            assert!(error.message.contains(words) && !error.message.contains("SECRET"), "{}", error.message);
        }
    }
    #[test]
    fn tolerates_nulls_and_floats() {
        let info: Extracted = serde_json::from_str(
            r#"{"title":null,"duration":207,"abr":128.5,"asr":48000,"acodec":"none","entries":[null,{"id":"a"}],"formats":[]}"#,
        )
        .unwrap();
        assert_eq!(info.entries().count(), 1);
        assert!(info.no_formats() && info.quality().codec.is_none());
        assert_eq!(info.quality().sample_rate, Some(48000));
    }
}
