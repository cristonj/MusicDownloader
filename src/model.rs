//! Tracks, preferences, and the names and links the app accepts.
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use url::Url;

use crate::{
    quality::{Measurement, SourceQuality},
    util::{Error, Result},
};

macro_rules! regex {
    ($name:ident, $pattern:expr) => {
        static $name: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new($pattern).unwrap());
    };
}
pub(crate) use regex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Provider {
    YouTube,
    SoundCloud,
    Bandcamp,
    Spotify,
    #[serde(rename = "Apple Music")]
    AppleMusic,
    #[serde(rename = "Amazon Music")]
    AmazonMusic,
    #[serde(rename = "Internet Archive")]
    Archive,
    Jamendo,
    #[serde(rename = "Direct link")]
    Direct,
    #[serde(rename = "Local file")]
    Local,
}
impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Self::YouTube => "YouTube",
            Self::SoundCloud => "SoundCloud",
            Self::Bandcamp => "Bandcamp",
            Self::Spotify => "Spotify",
            Self::AppleMusic => "Apple Music",
            Self::AmazonMusic => "Amazon Music",
            Self::Archive => "Internet Archive",
            Self::Jamendo => "Jamendo",
            Self::Direct => "Direct link",
            Self::Local => "Local file",
        }
    }
    /// What downloading from here asks of the listener, in plain words.
    pub fn terms(self) -> &'static str {
        match self {
            Self::YouTube => {
                "YouTube's terms don't allow downloading without permission from YouTube and, where needed, the rights holder."
            }
            Self::SoundCloud => "SoundCloud's terms allow downloading only when the uploader has turned it on.",
            Self::Archive => {
                "The Internet Archive offers this for download. The recording's own license still applies."
            }
            Self::Jamendo => "Jamendo offers this for personal use. The recording's own license still applies.",
            Self::Local => "",
            _ => "Download this only if the artist offers it or you have permission.",
        }
    }
}
impl std::fmt::Display for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    System,
    Light,
    Dark,
}
impl Theme {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "Same as the system",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Naming {
    Artist,
    Number,
    Title,
}
impl Naming {
    pub const ALL: [Self; 3] = [Self::Artist, Self::Number, Self::Title];
    pub fn label(self) -> &'static str {
        match self {
            Self::Artist => "Artist - Title",
            Self::Number => "01 Artist - Title",
            Self::Title => "Title",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Original,
    Mp3,
    M4a,
    Flac,
    Wav,
    Ogg,
    Opus,
    Aiff,
}
impl Format {
    pub const ALL: [Self; 8] =
        [Self::Flac, Self::Original, Self::Mp3, Self::M4a, Self::Opus, Self::Ogg, Self::Wav, Self::Aiff];
    pub fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::Mp3 => "MP3",
            Self::M4a => "AAC",
            Self::Flac => "FLAC",
            Self::Wav => "WAV",
            Self::Ogg => "OGG",
            Self::Opus => "Opus",
            Self::Aiff => "AIFF",
        }
    }
    pub fn note(self) -> &'static str {
        match self {
            Self::Original => "Untouched source audio, fastest",
            Self::Mp3 => "Plays everywhere",
            Self::M4a => "Small, good on Apple devices",
            Self::Flac => "No further loss, larger files",
            Self::Wav => "Uncompressed",
            Self::Ogg => "Vorbis, variable bitrate",
            Self::Opus => "Best quality for its size",
            Self::Aiff => "Uncompressed, for studio apps",
        }
    }
    pub fn extension(self) -> &'static str {
        match self {
            Self::Original => "",
            Self::Mp3 => "mp3",
            Self::M4a => "m4a",
            Self::Flac => "flac",
            Self::Wav => "wav",
            Self::Ogg => "ogg",
            Self::Opus => "opus",
            Self::Aiff => "aiff",
        }
    }
    pub fn lossless(self) -> bool {
        matches!(self, Self::Flac | Self::Wav | Self::Aiff)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub format: Format,
    pub bitrate: u32,
    /// None keeps the source's own rate.
    pub sample_rate: Option<u32>,
    pub bit_depth: u8,
    /// Lossy streams routinely decode above full scale (measured up to +3.2 dB
    /// on commercial tracks), which an integer export or a player would clip.
    pub protect_peaks: bool,
    pub folder: Option<PathBuf>,
    /// Puts each playlist or album in a folder of its own.
    pub collection_folders: bool,
    /// Saves an .m3u8 with each playlist or album, in its own order.
    pub playlist_files: bool,
    pub naming: Naming,
    pub theme: Theme,
    pub lyrics: bool,
    /// Measures other uploads before each download and takes the best.
    pub best_source: bool,
    pub auto_update: bool,
    /// Shows each step as it happens, under the list.
    pub show_log: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            format: Format::Flac,
            bitrate: 320,
            sample_rate: None,
            bit_depth: 24,
            protect_peaks: true,
            folder: None,
            collection_folders: true,
            playlist_files: false,
            naming: Naming::Artist,
            theme: Theme::System,
            lyrics: false,
            best_source: false,
            auto_update: true,
            show_log: false,
        }
    }
}
pub const BITRATES: [u32; 4] = [128, 192, 256, 320];
impl Preferences {
    /// A damaged or hand-edited file falls back to safe choices.
    pub fn load(path: &Path) -> Self {
        let mut prefs: Self =
            std::fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let defaults = Self::default();
        if !BITRATES.contains(&prefs.bitrate) {
            prefs.bitrate = defaults.bitrate;
        }
        if !matches!(prefs.bit_depth, 16 | 24) {
            prefs.bit_depth = defaults.bit_depth;
        }
        if !matches!(prefs.sample_rate, None | Some(44100 | 48000 | 96000)) {
            prefs.sample_rate = None;
        }
        prefs
    }
    pub fn save(&self, path: &Path) -> crate::util::Result<()> {
        crate::util::write_whole(path, &serde_json::to_vec_pretty(self).unwrap_or_default())
    }
    pub fn output_folder(&self) -> PathBuf {
        self.folder.clone().unwrap_or_else(|| {
            dirs::audio_dir()
                .or_else(dirs::download_dir)
                .or_else(dirs::home_dir)
                .unwrap_or_default()
                .join("MusicDownloader")
        })
    }
    pub fn quality_label(&self) -> String {
        match self.format {
            Format::Original => "source quality".into(),
            Format::Ogg => vorbis_label(self.bitrate).into(),
            format if format.lossless() => format!("{}-bit", self.bit_depth),
            _ => format!("{} kbps", self.bitrate),
        }
    }
    /// Whether both save the same files in the same places.
    pub fn same_export(&self, other: &Self) -> bool {
        let Self { theme, auto_update, playlist_files, show_log, .. } = *other;
        Self { theme, auto_update, playlist_files, show_log, ..self.clone() } == *other
    }
}
pub fn vorbis_label(bitrate: u32) -> &'static str {
    match bitrate {
        128 => "Standard VBR",
        192 => "High VBR",
        256 => "Higher VBR",
        _ => "Maximum VBR",
    }
}

/// The names a recording is searched by, and the service they came from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Names {
    pub title: String,
    pub artist: String,
    pub duration: Option<f64>,
    pub origin: Provider,
}
/// The upload chosen for a recording, and why.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Match {
    pub title: String,
    pub channel: String,
    pub confidence: f64,
    pub reason: String,
    pub certain: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ArtistLink {
    pub url: String,
    pub label: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Ready,
    Matching,
    Waiting,
    Comparing,
    Fetching,
    Converting,
    Done,
    Error,
}
impl Status {
    pub fn working(self) -> bool {
        matches!(self, Self::Waiting | Self::Comparing | Self::Fetching | Self::Converting)
    }
}
/// What a listing still needs before it can be downloaded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pending {
    #[default]
    Nothing,
    /// The source gave only names, or refuses its audio; find an upload.
    Match,
}

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
/// Kept between sessions, except for what only matters while it is worked on.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Track {
    #[serde(skip, default = "next_id")]
    pub id: u64,
    pub title: String,
    /// The upload's own title, when a shorter song name is shown instead.
    pub full_title: Option<String>,
    pub artist: String,
    pub provider: Provider,
    pub duration: Option<f64>,
    pub artwork: Option<String>,
    pub file: Option<PathBuf>,
    pub source_url: Option<String>,
    pub matched: Option<Match>,
    /// Names to find other uploads with, if this one fails or is unwanted.
    pub search: Option<Names>,
    pub pending: Pending,
    /// The artist enabled SoundCloud's original-file download (signed-in only).
    pub original_download: bool,
    /// The artist's own download or store link.
    pub artist_link: Option<ArtistLink>,
    /// The playlist or album this came from; becomes a folder.
    pub collection: Option<String>,
    /// That playlist's link, to look for additions later.
    pub collection_url: Option<String>,
    /// Its place there, from 1.
    pub number: Option<u32>,
    pub license: Option<String>,
    pub extension: String,
    pub selected: bool,
    #[serde(skip)]
    pub status: Status,
    #[serde(skip)]
    pub progress: f32,
    pub error: Option<String>,
    pub quality: Option<SourceQuality>,
    #[serde(skip)]
    pub measurement: Option<Measurement>,
    #[serde(skip)]
    pub warning: Option<String>,
    /// The original source refused, so another upload was used.
    pub replaced: bool,
    #[serde(skip)]
    pub output: Option<PathBuf>,
    /// An earlier session or run saved this song.
    #[serde(skip)]
    pub saved_before: bool,
}
impl Track {
    pub fn new(title: impl Into<String>, artist: impl Into<String>, provider: Provider) -> Self {
        Self {
            id: next_id(),
            title: title.into(),
            full_title: None,
            artist: artist.into(),
            provider,
            duration: None,
            artwork: None,
            file: None,
            source_url: None,
            matched: None,
            search: None,
            pending: Pending::Nothing,
            original_download: false,
            artist_link: None,
            collection: None,
            collection_url: None,
            number: None,
            license: None,
            extension: "m4a".into(),
            selected: true,
            status: Status::Ready,
            progress: 0.0,
            error: None,
            quality: None,
            measurement: None,
            warning: None,
            replaced: false,
            output: None,
            saved_before: false,
        }
    }
    /// A track that still needs an upload found for its names.
    pub fn named(title: &str, artist: &str, duration: Option<f64>, origin: Provider) -> Self {
        let mut track = Self::new(title, artist, origin);
        track.duration = duration;
        track.search = Some(Names { title: title.into(), artist: artist.into(), duration, origin });
        track.pending = Pending::Match;
        track
    }
    pub fn failed(mut self, error: impl Into<String>) -> Self {
        self.fail(error);
        self
    }
    pub fn fail(&mut self, error: impl Into<String>) {
        self.error = Some(error.into());
        self.status = Status::Error;
        self.progress = 0.0;
    }
    /// Where its audio comes from, which for a matched track is not where the
    /// link was.
    pub fn audio_from(&self) -> Provider {
        match &self.source_url {
            Some(url) if self.matched.is_some() => {
                if url.starts_with("https://soundcloud.com/") {
                    Provider::SoundCloud
                } else {
                    Provider::YouTube
                }
            }
            _ => self.provider,
        }
    }
    pub fn playable(&self) -> bool {
        self.file.is_some() || self.source_url.is_some()
    }
    /// Forgets the finished file, after a change to what it should contain.
    pub fn reset(&mut self) {
        self.selected |= self.status == Status::Done;
        self.output = None;
        self.measurement = None;
        self.warning = None;
        self.progress = 0.0;
        if self.status != Status::Matching && self.playable() {
            self.status = Status::Ready;
            self.error = None;
        }
    }
    pub fn from_file(path: &Path) -> Result<Self> {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if !path.is_file() || !AUDIO_FILE.is_match(&name) {
            return Err(Error::other(format!("{name} is not a supported audio file.")));
        }
        let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let mut track = Self::new(stem, "", Provider::Local);
        track.extension = extension_for(&name);
        // It is listed again next time, which can start in another folder.
        track.file = Some(std::path::absolute(path)?);
        Ok(track)
    }
}
/// Metadata requests are bounded independently of the size of the audio.
pub const MAX_TRACKS: usize = 5000;
pub const AUDIO_EXTENSIONS: [&str; 11] =
    ["mp3", "wav", "flac", "m4a", "aac", "ogg", "opus", "aif", "aiff", "webm", "mp4"];
regex!(AUDIO_FILE, r"(?i)\.(mp3|wav|flac|m4a|aac|ogg|opus|aiff?|webm|mp4)$");
regex!(VIDEO_ID, r"^[a-zA-Z0-9_-]{11}$");
regex!(SHORTS, r"^/(?:shorts|podcast|live|embed)/([a-zA-Z0-9_-]{11})/?$");
pub fn is_video_id(value: &str) -> bool {
    VIDEO_ID.is_match(value)
}
pub fn is_audio_name(name: &str) -> bool {
    AUDIO_FILE.is_match(name)
}
pub fn extension_for(name: &str) -> String {
    let ext = name.rsplit('.').next().unwrap_or("").to_lowercase();
    if (1..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) { ext } else { "audio".into() }
}

const AMAZON_STORES: [&str; 15] =
    ["com", "co.uk", "de", "fr", "it", "es", "nl", "se", "pl", "ca", "com.au", "com.br", "com.mx", "co.jp", "in"];
fn within(host: &str, domain: &str) -> bool {
    host.strip_suffix(domain).is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}
pub fn provider_for(url: &Url) -> Provider {
    let host = url.host_str().unwrap_or("");
    match host {
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" | "youtu.be" => Provider::YouTube,
        "open.spotify.com" | "spotify.link" => Provider::Spotify,
        "music.apple.com" | "geo.music.apple.com" => Provider::AppleMusic,
        "archive.org" | "www.archive.org" => Provider::Archive,
        "jamendo.com" | "www.jamendo.com" => Provider::Jamendo,
        _ if within(host, "soundcloud.com") => Provider::SoundCloud,
        _ if within(host, "bandcamp.com") => Provider::Bandcamp,
        _ if host.strip_prefix("music.amazon.").is_some_and(|x| AMAZON_STORES.contains(&x)) => Provider::AmazonMusic,
        _ => Provider::Direct,
    }
}
/// Reads a pasted link. Share links and Shorts become the recording they name.
pub fn parse_link(input: &str) -> Result<Url> {
    let input = input.trim();
    // People copy "open.spotify.com/…" from an address bar without its scheme.
    let parsed = Url::parse(input).or_else(|_| Url::parse(&format!("https://{input}")));
    let mut url = parsed.map_err(|_| Error::other("Paste a complete music link."))?;
    if !matches!(url.scheme(), "http" | "https") || !url.host_str().is_some_and(|h| h.contains('.')) {
        return Err(Error::other("Paste a complete music link."));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Error::other("Use a link without a username or password in it."));
    }
    if provider_for(&url) == Provider::Direct {
        return Ok(url);
    }
    let _ = url.set_scheme("https");
    let _ = url.set_port(None);
    if provider_for(&url) == Provider::YouTube {
        let mut video = SHORTS.captures(url.path()).map(|found| found[1].to_string());
        if url.host_str() == Some("youtu.be") {
            video = Some(url.path().trim_matches('/').to_string()).filter(|id| is_video_id(id));
        }
        let kept: Vec<(String, String)> = url
            .query_pairs()
            .filter(|(key, _)| key != "si" && !(key == "v" && video.is_some()))
            .map(|(key, value)| (key.into(), value.into()))
            .collect();
        if video.is_some() {
            url.set_path("/watch");
        }
        if url.host_str() != Some("youtu.be") || video.is_some() {
            let _ = url.set_host(Some("www.youtube.com"));
        }
        url.set_query(None);
        if video.is_some() || !kept.is_empty() {
            let mut query = url.query_pairs_mut();
            if let Some(id) = &video {
                query.append_pair("v", id);
            }
            query.extend_pairs(kept);
        }
    }
    Ok(url)
}
const ARTWORK_HOSTS: [&str; 7] =
    ["ytimg.com", "sndcdn.com", "mzstatic.com", "scdn.co", "spotifycdn.com", "bcbits.com", "jamendo.com"];
/// Cover art is loaded only from the services' own image hosts.
pub fn artwork_url(value: Option<&str>) -> Option<String> {
    let url = Url::parse(value?).ok()?;
    let host = url.host_str()?;
    (url.scheme() == "https" && ARTWORK_HOSTS.iter().any(|domain| within(host, domain))).then(|| url.into())
}

regex!(FORBIDDEN, r#"[<>:"/\\|?*\x00-\x1f\x7f]"#);
regex!(SPACES, r"\s+");
regex!(RESERVED, r"(?i)^(con|prn|aux|nul|com[0-9]|lpt[0-9])(?:\.|$)");
/// A name every supported system can store.
pub fn safe_filename(name: &str) -> String {
    let name: String = name.nfkc().collect();
    let name = FORBIDDEN.replace_all(&name, "_");
    let name = SPACES.replace_all(&name, " ");
    let trim = |c: char| c == '.' || c.is_whitespace();
    let name: String = name.trim_matches(trim).chars().take(140).collect();
    // Unix limits a name to 255 bytes, which wide scripts reach much sooner.
    let mut end = name.len().min(230);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    let name = name[..end].trim_end_matches(trim);
    if name.is_empty() {
        "Untitled".into()
    } else if RESERVED.is_match(name) {
        format!("_{name}")
    } else {
        name.into()
    }
}
pub fn output_name(track: &Track, naming: Naming, extension: &str) -> String {
    let mut name = if track.artist.is_empty() || naming == Naming::Title {
        track.title.clone()
    } else {
        format!("{} - {}", track.artist, track.title)
    };
    if let Some(number) = track.number.filter(|_| naming == Naming::Number) {
        name = format!("{number:02} {name}");
    }
    format!("{}.{}", safe_filename(&name), extension_for(extension))
}
pub fn duration_label(seconds: Option<f64>) -> String {
    match seconds {
        Some(value) if value.is_finite() && value > 0.0 => {
            let total = value.floor() as u64;
            if total >= 3600 {
                format!("{}:{:02}:{:02}", total / 3600, total / 60 % 60, total % 60)
            } else {
                format!("{}:{:02}", total / 60, total % 60)
            }
        }
        _ => "—".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn link(value: &str) -> String {
        parse_link(value).unwrap().into()
    }
    #[test]
    fn links_name_the_recording() {
        let watch = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
        assert_eq!(link("https://youtu.be/dQw4w9WgXcQ?si=abc"), watch);
        assert_eq!(link("https://www.youtube.com/shorts/dQw4w9WgXcQ"), watch);
        assert_eq!(link(" music.youtube.com/watch?v=dQw4w9WgXcQ&si=x "), watch);
        assert_eq!(
            link("https://music.youtube.com/playlist?list=PL1&si=x"),
            "https://www.youtube.com/playlist?list=PL1"
        );
        for bad in ["", "hello", "ftp://a.com/x.mp3", "https://u:p@youtube.com/watch?v=1"] {
            assert!(parse_link(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn hosts_are_matched_exactly() {
        let provider = |value: &str| provider_for(&Url::parse(value).unwrap());
        assert_eq!(provider("https://artist.bandcamp.com/track/x"), Provider::Bandcamp);
        assert_eq!(provider("https://on.soundcloud.com/x"), Provider::SoundCloud);
        assert_eq!(provider("https://music.amazon.co.uk/albums/B0"), Provider::AmazonMusic);
        for fake in ["https://notsoundcloud.com", "https://youtube.com.evil.io", "https://music.amazon.evil"] {
            assert_eq!(provider(fake), Provider::Direct, "{fake}");
        }
        assert!(artwork_url(Some("https://i.ytimg.com/vi/x.jpg")).is_some());
        assert!(artwork_url(Some("https://fakeytimg.com/vi/x.jpg")).is_none());
        assert!(artwork_url(Some("http://i.ytimg.com/vi/x.jpg")).is_none());
    }
    #[test]
    fn filenames_are_portable() {
        assert_eq!(safe_filename("AC/DC: \"Live\"?"), "AC_DC_ _Live__");
        assert_eq!(safe_filename("..  "), "Untitled");
        assert_eq!(safe_filename("CON"), "_CON");
        assert!(safe_filename(&"曲".repeat(200)).len() <= 230);
        // A dot in a title is part of the title, not an extension.
        let mut track = Track::new("Mr. Brightside", "The Killers", Provider::Local);
        assert_eq!(output_name(&track, Naming::Number, "flac"), "The Killers - Mr. Brightside.flac");
        track.number = Some(2);
        assert_eq!(output_name(&track, Naming::Number, "flac"), "02 The Killers - Mr. Brightside.flac");
        assert_eq!(output_name(&track, Naming::Title, "flac"), "Mr. Brightside.flac");
    }
    #[test]
    fn damaged_preferences_are_repaired() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), r#"{"format":"mp3","bitrate":7,"bit_depth":9,"sample_rate":1}"#).unwrap();
        let prefs = Preferences::load(file.path());
        assert_eq!((prefs.format, prefs.bitrate, prefs.bit_depth, prefs.sample_rate), (Format::Mp3, 320, 24, None));
        std::fs::write(file.path(), "nonsense").unwrap();
        assert_eq!(Preferences::load(file.path()), Preferences::default());
    }
    #[test]
    fn durations_read_naturally() {
        assert_eq!(duration_label(Some(61.9)), "1:01");
        assert_eq!(duration_label(Some(3723.0)), "1:02:03");
        assert_eq!(duration_label(None), "—");
    }
}
