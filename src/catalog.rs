//! Turns links into tracks, and finds the upload most likely to be the same
//! recording when a service publishes only names or refuses its own audio.
use std::{collections::HashSet, sync::Arc};

use url::Url;

use crate::{
    activity,
    audio::sample_stream,
    extractor::{Extracted, extract},
    model::{
        ArtistLink, MAX_TRACKS, Match, Names, Pending, Provider, Status, Track, artwork_url, duration_label,
        extension_for, is_audio_name, is_video_id, parse_link, provider_for, regex,
    },
    quality::{SourceQuality, score},
    services::{Listing, amazon, apple, archive, license, soundcloud, spotify, youtube},
    util::{Cancel, Error, Kind, Result, clip, parallel},
};

// Upload titles carry promotion a song name does not: format tags, credit
// chains, and the artist repeated ahead of a dash. The list shows the song,
// and keeps the upload's own title for the listener to check.
regex!(
    TAGS,
    r"(?i)\s*[(\[]\s*(?:official\s*)?(?:music\s*)?(?:video|audio|visuali[sz]er|lyrics?(?:\s*video)?|mv|hd|4k|full\s*(?:video|song)|video\s*song)\s*[)\]]"
);
regex!(
    TRAILING_TAG,
    r"(?i)\s*[-–—|·]?\s*\b(?:official\s+)?(?:music\s+)?(?:video|audio|visuali[sz]er|lyrics?(?:\s+video)?|mv|full\s+(?:video|song)|video\s+song)\b\s*$"
);
regex!(
    TAG_ONLY,
    r"(?i)^(?:(?:official\s+)?(?:music\s+)?(?:video|audio|visuali[sz]er|lyrics?(?:\s+video)?|mv|full\s+(?:video|song)|video\s+song)|hd|4k)$"
);
regex!(SPACES, r"\s+");
regex!(PIPES, r"\s*\|\s*");
regex!(DASH, r"^(.+?)\s+[-–—]\s+(.+)$");
regex!(WORDS, r"[\p{L}\p{N}]+");
// Spotify appends a remaster note other listings word differently or leave out.
regex!(REMASTER, r"(?i)\s+-\s+(?:\d{4}\s+)?(?:digital(?:ly)?\s+)?remaster(?:ed)?(?:\s+(?:version|\d{4}))?\s*$");
regex!(CREDITS, r"(?i)\s*(?:,|&|\bfeat\b\.?|\bft\b\.?|\bx\b)\s*");
regex!(KARAOKE_CHANNEL, r"(?i)karaoke|tribute|party tyme|sing king");
regex!(KARAOKE, r"(?i)karaoke|tribute");
regex!(LYRICS, r"(?i)\b(?:lyrics?|visuali[sz]er)\b");
regex!(SOUNDCLOUD_TRACK, r"^https://(?:www\.|m\.)?soundcloud\.com/[^/?#]+/[^/?#]+");

fn tidy(value: &str) -> String {
    let value = TAGS.replace_all(value, " ");
    let value = SPACES.replace_all(&value, " ");
    let value = TRAILING_TAG.replace(&value, "");
    value.trim_end_matches(|c: char| c.is_whitespace() || "|,·-".contains(c)).trim().into()
}
fn words(value: &str) -> HashSet<String> {
    WORDS.find_iter(&value.to_lowercase()).map(|word| word.as_str().to_string()).collect()
}
fn same_name(a: &str, b: &str) -> bool {
    let left = words(a);
    !left.is_empty() && left == words(b)
}
/// The song and artist inside an upload's title.
pub fn song_name(title: &str, artist: &str) -> (String, String) {
    let mut name = tidy(title);
    let segments: Vec<&str> = PIPES.split(&name).filter(|x| !x.is_empty()).collect();
    // Pipes separate a name from its credits: three segments is a chain, and
    // two is one too, once the first is long enough to be the name itself.
    let length = segments.first().map_or(0, |x| x.chars().count());
    if (segments.len() >= 3 && length >= 3) || (segments.len() == 2 && length >= 10) {
        name = tidy(segments[0]);
    }
    if let Some(found) = DASH.captures(&name) {
        let (before, song) = (tidy(&found[1]), tidy(&found[2]));
        let long = |value: &str| value.chars().count() >= 2;
        // "Song - Artist", when the uploader's own name follows the dash.
        if long(&before) && same_name(&song, artist) && !same_name(&before, artist) {
            return (before, song);
        }
        // "Artist - Song", unless what follows the dash was only a format tag.
        if long(&song) && !TAG_ONLY.is_match(&song) {
            return (song, if before.is_empty() { artist.into() } else { before });
        }
        if long(&before) {
            return (before, artist.into());
        }
    }
    (if name.is_empty() { title.into() } else { name }, artist.into())
}
fn as_song(track: &mut Track) {
    let (title, artist) = song_name(&track.title, &track.artist);
    if title != track.title || artist != track.artist {
        track.full_title = Some(std::mem::replace(&mut track.title, title));
        track.artist = artist;
    }
}

// Different performances, and altered re-uploads that keep the same length.
const VERSIONS: [&str; 20] = [
    "live",
    "remix",
    "cover",
    "karaoke",
    "instrumental",
    "slowed",
    "sped",
    "acoustic",
    "432hz",
    "8d",
    "nightcore",
    "reverb",
    "boosted",
    "mashup",
    "vocal",
    "metal",
    "tribute",
    "drumless",
    "demo",
    "extended",
];
/// Whether an upload names a different version than the one wanted.
fn other_version(title: &str, upload: &Extracted) -> bool {
    let (target, found) = (words(title), words(upload.title.as_deref().unwrap_or("")));
    VERSIONS.iter().any(|version| found.contains(*version) != target.contains(*version))
}
pub fn match_score(title: &str, artist: &str, duration: Option<f64>, upload: &Extracted) -> f64 {
    let upload_title = upload.title.as_deref().unwrap_or("");
    let (target, found, names) = (words(title), words(upload_title), words(artist));
    let mut found_names = words(upload.channel());
    found_names.extend(found.iter().cloned());
    let share = |wanted: &HashSet<String>, among: &HashSet<String>| {
        wanted.intersection(among).count() as f64 / wanted.len().max(1) as f64
    };
    let title_score = share(&target, &found);
    let duration_score = match (duration, upload.duration) {
        (Some(want), Some(got)) => (1.0 - (want - got).abs() / f64::max(10.0, want * 0.12)).max(0.0),
        _ => 0.5,
    };
    let mut score = 0.5 * title_score + 0.25 * share(&names, &found_names) + 0.25 * duration_score;
    for version in VERSIONS {
        if found.contains(version) != target.contains(version) {
            score -= 0.3;
        }
    }
    if KARAOKE_CHANNEL.is_match(upload.channel()) && !KARAOKE.is_match(&format!("{title} {artist}")) {
        score -= 0.4;
    }
    if title_score < 0.65 {
        score -= 0.4;
    }
    score.clamp(0.0, 1.0)
}
fn length_matches(names: &Names, upload: &Extracted) -> bool {
    matches!((names.duration, upload.duration), (Some(want), Some(got)) if (want - got).abs() <= f64::max(3.0, want * 0.03))
}

pub fn artwork_for(entry: &Extracted) -> Option<String> {
    if let Some(id) = entry.id.as_deref().filter(|id| is_video_id(id)) {
        return Some(format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"));
    }
    let mut sized: Vec<(f64, String)> = entry
        .thumbnails
        .iter()
        .flatten()
        .filter_map(|thumb| Some((thumb.width.unwrap_or(0.0), artwork_url(thumb.url.as_deref())?)))
        .collect();
    sized.sort_by(|a, b| a.0.total_cmp(&b.0));
    // About 300px reads well without pulling a needless full-size image.
    let fitting = sized.iter().find(|(width, _)| (200.0..=800.0).contains(width)).or(sized.last());
    fitting.map(|(_, url)| url.clone()).or_else(|| artwork_url(entry.thumbnail.as_deref()))
}
const PROTECTED: &str = "SoundCloud doesn't allow this track to be downloaded (DRM).";
/// A track for an entry yt-dlp listed at `url`.
pub fn track_from(entry: &Extracted, url: &str, provider: Provider, album_artist: &str) -> Track {
    let title = entry.track.as_deref().or(entry.title.as_deref()).unwrap_or("Untitled");
    let artist =
        entry.artist.as_deref().or(entry.uploader.as_deref()).or(entry.channel.as_deref()).unwrap_or(album_artist);
    let mut track = Track::new(clip(title, 300), clip(artist, 200), provider);
    track.duration = entry.duration;
    track.artwork = artwork_for(entry);
    track.license = entry.license.as_deref().and_then(license);
    track.extension = entry.ext.clone().unwrap_or_else(|| "m4a".into());
    if entry.live() {
        return track.failed("Live streams cannot be downloaded.");
    }
    if entry.title.is_some() {
        // SoundCloud uploads often title tracks "Artist - Title".
        let (title, artist) = song_name(&track.title, &track.artist);
        track.search = Some(Names { title, artist, duration: track.duration, origin: provider });
    }
    let known = Url::parse(url).is_ok_and(|url| provider_for(&url) == provider);
    if provider == Provider::SoundCloud && entry.no_formats() {
        track.pending = Pending::Match;
        track.error = Some(PROTECTED.into());
    } else if known {
        track.source_url = Some(url.into());
    } else {
        return track.failed("This entry has no downloadable audio.");
    }
    track
}

pub fn resolve(input: &str, cancel: &Cancel) -> Result<Listing> {
    let url = parse_link(input)?;
    let provider = provider_for(&url);
    let mut listing = match provider {
        Provider::Spotify => spotify::listing(&url)?,
        Provider::AppleMusic => apple::listing(&url, cancel)?,
        Provider::AmazonMusic => amazon::listing(&url, cancel)?,
        Provider::Archive => archive::listing(&url)?,
        Provider::Direct => direct(&url)?,
        Provider::SoundCloud if soundcloud::is_discover(&url) => soundcloud::discover(url.as_str(), MAX_TRACKS)?,
        _ => extracted(&url, provider, cancel)?,
    };
    if listing.tracks.len() > MAX_TRACKS {
        return Err(Error::other(format!("Import up to {MAX_TRACKS} tracks at a time.")));
    }
    for track in &mut listing.tracks {
        if track.pending != Pending::Nothing {
            track.status = Status::Matching;
        }
    }
    // A playlist of one song can still grow.
    let playlist = ["/playlist", "/sets/"].iter().any(|kind| url.path().contains(kind));
    if playlist || listing.tracks.len() > 1 {
        // An artist's whole catalogue already comes as albums.
        for (track, number) in listing.tracks.iter_mut().zip(1..).filter(|(track, _)| track.collection.is_none()) {
            track.collection = Some(clip(&listing.title, 200));
            track.collection_url = Some(url.as_str().into());
            track.number = Some(number);
        }
    }
    Ok(listing)
}
fn direct(url: &Url) -> Result<Listing> {
    let name = url.path_segments().and_then(|mut path| path.next_back()).unwrap_or("");
    let name = percent_encoding::percent_decode_str(name).decode_utf8_lossy().into_owned();
    if !is_audio_name(&name) {
        return Err(Error::other("Use a link from a supported service, or one that ends in an audio file name."));
    }
    let title = name.rsplit_once('.').map_or(name.as_str(), |(stem, _)| stem);
    let mut track = Track::new(clip(title, 300), "", Provider::Direct);
    track.extension = extension_for(&name);
    track.source_url = Some(url.as_str().into());
    Ok(Listing::new(title, vec![track]))
}
fn extracted(url: &Url, provider: Provider, cancel: &Cancel) -> Result<Listing> {
    // A Jamendo album lists only links until its tracks are read.
    let info = extract(url.as_str(), provider != Provider::Jamendo, cancel)?;
    let title = info.title.clone().unwrap_or_else(|| provider.name().into());
    if info.entries.is_none() {
        let source = info.webpage_url.as_deref().unwrap_or(url.as_str());
        let mut track = track_from(&info, source, provider, "");
        if provider == Provider::SoundCloud {
            let offer = soundcloud::artist_offer(source);
            track.original_download = offer.original;
            track.artist_link = offer.link;
        }
        if provider == Provider::YouTube {
            as_song(&mut track);
        }
        return Ok(Listing::new(title, vec![track]));
    }
    if provider == Provider::Bandcamp && info.entries().all(|entry| entry.title.is_none()) {
        return discography(title, &info, cancel);
    }
    // Bandcamp album listings omit the artist and the cover, which its first
    // track has. Compilations title tracks "Artist - Title".
    let bandcamp = provider == Provider::Bandcamp;
    let first = info.entries().next().and_then(|entry| entry.url.as_deref()).filter(|_| bandcamp);
    let first = first.and_then(|link| extract(link, false, cancel).ok());
    let album_artist = first.as_ref().and_then(|track| track.album_artist.as_deref().or(track.artist.as_deref()));
    let album_artist = album_artist.or(info.uploader_id.as_deref().filter(|_| bandcamp)).unwrap_or("");
    let cover = first.as_deref().and_then(artwork_for);
    // Long SoundCloud sets list only IDs after the first few tracks.
    let id = |entry: &Extracted| entry.title.is_none().then(|| entry.id.as_deref()?.parse().ok()).flatten();
    let unnamed: Vec<u64> = info.entries().filter(|_| provider == Provider::SoundCloud).filter_map(id).collect();
    let mut named = soundcloud::uploads(&unnamed).unwrap_or_default();
    let tracks: Vec<Track> = info
        .entries()
        .map(|entry| {
            let named = id(entry).and_then(|id| named.remove(&id));
            let entry = named.as_ref().unwrap_or(entry);
            let mut source = entry.webpage_url.as_deref().or(entry.url.as_deref()).unwrap_or(url.as_str()).to_string();
            if is_video_id(&source) {
                source = format!("https://www.youtube.com/watch?v={source}");
            }
            let mut track = track_from(entry, &source, provider, album_artist);
            if bandcamp
                && entry.artist.is_none()
                && let Some((artist, title)) = entry.title.as_deref().and_then(|title| title.split_once(" - "))
            {
                (track.artist, track.title) = (artist.into(), title.into());
            }
            track.artwork = track.artwork.or_else(|| cover.clone());
            if provider == Provider::YouTube {
                as_song(&mut track);
            }
            track
        })
        .collect();
    if tracks.is_empty() {
        return Err(Error::other("This link has no downloadable tracks."));
    }
    Ok(Listing::new(title, tracks))
}
/// An artist's page lists only links to albums and single tracks.
fn discography(title: String, info: &Extracted, cancel: &Cancel) -> Result<Listing> {
    let links: Vec<&str> = info.entries().filter_map(|entry| entry.url.as_deref()).collect();
    let read = parallel(&links, 4, |_, link| resolve(link, cancel));
    cancel.check()?;
    let missed = read.iter().filter(|listing| listing.is_err()).count();
    let tracks: Vec<Track> = read.into_iter().flatten().flat_map(|listing| listing.tracks).collect();
    if tracks.is_empty() {
        return Err(Error::other("This artist's page has no downloadable tracks."));
    }
    let mut listing = Listing::new(title, tracks);
    listing.notice = (missed > 0).then(|| format!("{missed} of {} releases couldn't be read.", links.len()));
    Ok(listing)
}

/// Finishes a track whose listing gave only an ID or only names.
pub fn complete(mut track: Track, cancel: &Cancel) -> Track {
    // Those still queued when a list is stopped make no request at all.
    if track.pending == Pending::Match && !cancel.is_cancelled() {
        let refused = track.error.take();
        let found = activity::during(track.title.as_str(), || {
            activity::say("Looking for an upload");
            let found = activity::check(match &track.search {
                Some(names) => find_match(names, &[], cancel),
                None => Err(Error::other("No audio match was found.")),
            });
            if let Ok(found) = &found {
                activity::say(format!("Found {}, from {}", found.matched.title, found.matched.channel));
            }
            found
        });
        track.pending = Pending::Nothing;
        match found {
            Ok(found) => apply_match(&mut track, found),
            Err(error) => {
                track.fail([refused, Some(error.message)].into_iter().flatten().collect::<Vec<_>>().join(" "));
                return track;
            }
        }
    }
    if track.status == Status::Matching {
        track.status = Status::Ready;
    }
    track
}
pub struct Found {
    pub url: String,
    pub matched: Match,
    pub artwork: Option<String>,
}
fn apply_match(track: &mut Track, found: Found) {
    track.source_url = Some(found.url);
    track.matched = Some(found.matched);
    track.artwork = track.artwork.take().or(found.artwork);
}

const CLOSE_ENOUGH: f64 = 0.58;
struct Ranked<'a> {
    upload: &'a Extracted,
    score: f64,
    url: String,
    /// Whose channel it is, when that vouches for the recording.
    official: &'static str,
}
fn upload_url(upload: &Extracted, provider: Provider) -> Option<String> {
    if provider == Provider::YouTube {
        let id = upload.id.as_deref().filter(|id| is_video_id(id))?;
        return Some(format!("https://www.youtube.com/watch?v={id}"));
    }
    let link = upload.webpage_url.as_deref().or(upload.url.as_deref())?;
    SOUNDCLOUD_TRACK.find(link).map(|found| found.as_str().into())
}
/// A name as one word, the way a channel address runs it together.
fn joined(name: &str) -> String {
    let name: String = name.to_lowercase().chars().filter(|x| x.is_alphanumeric()).collect();
    name.strip_prefix("the").filter(|rest| !rest.is_empty()).map(String::from).unwrap_or(name)
}
/// Topic and VEVO channels exist for every release, including covers of this
/// song, and fans name theirs after the artist too. So a channel counts only
/// when it is a credited artist's name and nothing more.
fn official_channel(names: &Names, upload: &Extracted) -> &'static str {
    let channel = upload.channel().to_lowercase();
    let (name, kind) = if let Some(name) = channel.strip_suffix(" - topic") {
        (name, "the artist's official audio channel")
    } else if let Some(name) = channel.strip_suffix("vevo") {
        (name, "the artist's VEVO channel")
    } else {
        let plain = channel.trim_end_matches(" channel").trim_end_matches(" music");
        (plain.trim_end_matches(" official").trim_start_matches("official "), "the artist's channel")
    };
    let name = joined(name);
    let theirs = CREDITS.split(&names.artist).chain([names.artist.as_str()]).any(|artist| joined(artist) == name);
    if theirs && !name.is_empty() { kind } else { "" }
}
fn rank<'a>(
    names: &Names,
    uploads: impl IntoIterator<Item = &'a Extracted>,
    provider: Provider,
    exclude: &[String],
) -> Vec<Ranked<'a>> {
    let mut ranked: Vec<Ranked> = uploads
        .into_iter()
        .filter(|upload| !upload.live() && !upload.no_formats())
        .filter_map(|upload| {
            let url = upload_url(upload, provider).filter(|url| !exclude.contains(url))?;
            let official = official_channel(names, upload);
            let mut score = match_score(&names.title, &names.artist, names.duration, upload);
            if !official.is_empty() {
                score += 0.1;
            }
            if length_matches(names, upload) {
                score += 0.1;
            } else if names.duration.is_some() && upload.duration.is_some() {
                score -= 0.25;
            }
            // Fan lyric videos and visualizers may re-edit or overlay the audio.
            if LYRICS.is_match(upload.title.as_deref().unwrap_or("")) && !LYRICS.is_match(&names.title) {
                score -= 0.1;
            }
            Some(Ranked { upload, score, url, official })
        })
        .collect();
    // Equally likely recordings are separated by the audio they offer.
    let bitrate = |x: &Ranked| x.upload.abr.unwrap_or(0.0);
    ranked.sort_by(|a, b| b.score.total_cmp(&a.score).then(bitrate(b).total_cmp(&bitrate(a))));
    ranked
}
fn describe(names: &Names, best: &Ranked, provider: Provider) -> Match {
    let channel = best.upload.channel();
    let official = !best.official.is_empty();
    // A fan upload can be the right song but can't be verified as the exact
    // release, so it is never reported as a certain match.
    let confidence = best.score.min(if official { 1.0 } else { 0.75 });
    let same_length = length_matches(names, best.upload);
    let mut reasons = Vec::new();
    if provider == Provider::SoundCloud {
        reasons.push("On SoundCloud".into());
    }
    reasons.push(if official {
        format!("From {}", best.official)
    } else {
        format!("Unofficial upload by {}", if channel.is_empty() { "an unknown channel" } else { channel })
    });
    reasons.push(match (names.duration, best.upload.duration) {
        _ if same_length => format!("same length ({})", duration_label(best.upload.duration)),
        (Some(_), Some(_)) => format!(
            "{} long, but {} on {}",
            duration_label(best.upload.duration),
            duration_label(names.duration),
            names.origin
        ),
        _ => "length not compared".into(),
    });
    Match {
        title: clip(best.upload.title.as_deref().unwrap_or(""), 300),
        channel: clip(channel, 200),
        confidence,
        reason: reasons.join(" · "),
        certain: official && confidence >= 0.8 && same_length && !other_version(&names.title, best.upload),
    }
}
fn found(names: &Names, best: &Ranked, provider: Provider) -> Found {
    Found { url: best.url.clone(), matched: describe(names, best, provider), artwork: artwork_for(best.upload) }
}
fn closest(names: &Names, uploads: &[Extracted], provider: Provider, exclude: &[String]) -> Option<Found> {
    let ranked = rank(names, uploads, provider, exclude);
    ranked.first().filter(|best| best.score >= CLOSE_ENOUGH).map(|best| found(names, best, provider))
}
fn search_names(names: &Names) -> Names {
    let title = REMASTER.replace(&names.title, "").into_owned();
    Names { title: if title.is_empty() { names.title.clone() } else { title }, ..names.clone() }
}
/// Picks the upload most likely to be this recording. An unofficial upload
/// never ends the search early, and SoundCloud is searched only when YouTube
/// has nothing close.
pub fn find_match(names: &Names, exclude: &[String], cancel: &Cancel) -> Result<Found> {
    let names = search_names(names);
    let (mut best, mut failure): (Option<Found>, Option<Error>) = (None, None);
    let mut consider = |result: Result<Option<Found>>| -> Option<Found> {
        match result {
            Ok(Some(found)) if found.matched.certain => return Some(found),
            Ok(Some(found)) => {
                if best.as_ref().is_none_or(|best| found.matched.confidence > best.matched.confidence) {
                    best = Some(found);
                }
            }
            Ok(None) => {}
            Err(error) => failure = Some(error),
        }
        None
    };
    let (title, artist) = (&names.title, &names.artist);
    cancel.check()?;
    // YouTube Music's song listings carry the released recording, where a
    // general search favours the video's own edit.
    let songs = youtube::songs(&format!("{artist} {title}"));
    if let Some(found) = consider(Ok(closest(&names, &songs, Provider::YouTube, exclude))) {
        return Ok(found);
    }
    // Re-uploaders often post under their own name rather than the artist's.
    for query in [format!("{artist} {title} official audio"), format!("{artist} {title}"), title.clone()] {
        cancel.check()?;
        let videos = youtube::videos(query.trim(), 20, cancel);
        if let Some(found) = consider(videos.map(|videos| closest(&names, &videos, Provider::YouTube, exclude))) {
            return Ok(found);
        }
    }
    drop(consider);
    if let Some(best) = best {
        return Ok(best);
    }
    cancel.check()?;
    match soundcloud::search(&format!("{artist} {title}"), 10, cancel) {
        Ok(uploads) => {
            if let Some(found) = closest(&names, &uploads, Provider::SoundCloud, exclude) {
                return Ok(found);
            }
        }
        Err(error) => failure = Some(error),
    }
    cancel.check()?;
    Err(match failure {
        Some(error) if error.kind == Kind::Account => error,
        Some(error) => Error::retry(format!("Matching didn't finish. {}", error.message)),
        None => Error::other("No close match was found on YouTube or SoundCloud."),
    })
}

/// One upload a track could use, with the audio it really offers.
#[derive(Clone)]
pub struct SourceChoice {
    pub provider: Provider,
    pub url: String,
    pub matched: Match,
    pub quality: SourceQuality,
    pub extension: String,
    pub original_download: bool,
    pub artist_link: Option<ArtistLink>,
    pub stream: Arc<Extracted>,
}
pub fn source_choices(names: &Names, cancel: &Cancel) -> Result<Vec<SourceChoice>> {
    let names = search_names(names);
    let search = format!("{} {}", names.artist, names.title);
    let (songs, videos, cloud) = std::thread::scope(|scope| {
        let songs = scope.spawn(|| youtube::songs(&search));
        let videos = scope.spawn(|| youtube::videos(&search, 20, cancel));
        let cloud = soundcloud::search(&search, 10, cancel);
        let lost = || Error::retry("Sources could not be compared right now.");
        (songs.join().unwrap_or_default(), videos.join().unwrap_or_else(|_| Err(lost())), cloud)
    });
    cancel.check()?;
    if let (true, Err(error), Err(_)) = (songs.is_empty(), &videos, &cloud) {
        return Err(error.clone());
    }
    let (videos, cloud) = (videos.unwrap_or_default(), cloud.unwrap_or_default());
    let mut picks: Vec<(String, Provider)> = Vec::new();
    let mut pick = |ranked: Vec<Ranked>, provider: Provider, count: usize| {
        let mut taken = 0;
        for item in ranked {
            if item.score >= 0.4 && taken < count && !picks.iter().any(|(url, _)| *url == item.url) {
                picks.push((item.url, provider));
                taken += 1;
            }
        }
    };
    pick(rank(&names, songs.iter().chain(&videos), Provider::YouTube, &[]), Provider::YouTube, 4);
    pick(rank(&names, &cloud, Provider::SoundCloud, &[]), Provider::SoundCloud, 2);
    // An upload that can't be read can't be used, so it isn't offered.
    let choices = parallel(&picks, 6, |_, (url, provider)| {
        let stream = extract(url, false, cancel).ok().filter(|info| !info.no_formats())?;
        let matched = describe(&names, rank(&names, [stream.as_ref()], *provider, &[]).first()?, *provider);
        let offer = if *provider == Provider::SoundCloud { soundcloud::artist_offer(url) } else { Default::default() };
        Some(SourceChoice {
            provider: *provider,
            url: url.clone(),
            matched,
            quality: stream.quality(),
            extension: stream.ext.clone().unwrap_or_else(|| "m4a".into()),
            original_download: offer.original,
            artist_link: offer.link,
            stream,
        })
    });
    cancel.check()?;
    Ok(choices.into_iter().flatten().collect())
}

/// The best-sounding upload that is certainly this recording, when it beats the
/// one already chosen.
pub fn better_source(track: &Track, cancel: &Cancel) -> Option<SourceChoice> {
    let used = track.source_url.as_deref()?;
    let mut choices = source_choices(track.search.as_ref()?, cancel).ok()?;
    choices.retain(|choice| choice.matched.certain && choice.url != used);
    if choices.is_empty() {
        return None;
    }
    let hear = |stream: &Extracted| Some(score(&stream.quality(), sample_stream(stream, cancel).ok()?));
    // Without knowing how the chosen one sounds, nothing can beat it.
    let current = hear(extract(used, false, cancel).ok()?.as_ref())?;
    let scores = parallel(&choices, 3, |_, choice| hear(&choice.stream));
    let best = choices.into_iter().zip(scores).filter_map(|(choice, score)| Some((choice, score?)));
    let (choice, score) = best.max_by(|a, b| a.1.total_cmp(&b.1))?;
    // A hair's difference isn't worth leaving the closest match for.
    (score > current + 3.0).then_some(choice)
}

/// Search results that can be downloaded as they are.
pub fn search_results(uploads: &[Extracted], provider: Provider) -> Vec<Track> {
    uploads
        .iter()
        .filter(|entry| !entry.live() && entry.title.is_some())
        .filter_map(|entry| {
            let mut track = track_from(entry, &upload_url(entry, provider)?, provider, "");
            as_song(&mut track);
            Some(track)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn upload(title: &str, channel: &str, duration: f64) -> Extracted {
        Extracted {
            id: Some("abcdefghijk".into()),
            title: Some(title.into()),
            channel: Some(channel.into()),
            duration: Some(duration),
            ..Extracted::default()
        }
    }
    fn names(title: &str, artist: &str, duration: f64) -> Names {
        Names { title: title.into(), artist: artist.into(), duration: Some(duration), origin: Provider::Spotify }
    }
    #[test]
    fn only_the_artists_own_channel_is_official() {
        let official = |artist: &str, channel: &str| {
            let names =
                Names { title: "Song".into(), artist: artist.into(), duration: None, origin: Provider::Spotify };
            let upload = Extracted { channel: Some(channel.into()), ..Extracted::default() };
            !official_channel(&names, &upload).is_empty()
        };
        for (artist, channel) in [
            ("Taylor Swift", "TaylorSwiftVEVO"),
            ("The Beatles", "Beatles - Topic"),
            ("Tyler, The Creator", "Tyler, The Creator"),
            ("Drake feat. Sia", "Sia Official"),
            ("Simon & Garfunkel", "Simon & Garfunkel - Topic"),
        ] {
            assert!(official(artist, channel), "{channel}");
        }
        for (artist, channel) in [
            ("Drake", "Drake Lyrics"),
            ("Queen", "Queen Tribute Band"),
            ("Sia", "Fantasia - Topic"),
            ("", "Party Tyme - Topic"),
            ("", " - Topic"),
        ] {
            assert!(!official(artist, channel), "{channel}");
        }
    }
    #[test]
    fn upload_titles_read_as_song_names() {
        for (title, uploader, song, artist) in [
            ("Shakira, Burna Boy - Dai Dai (Official Video)", "Shakira", "Dai Dai", "Shakira, Burna Boy"),
            (
                "KALYANI (with Shreya Ghoshal) OFFICIAL MUSIC VIDEO | ARJN | KDS | FIFTY4",
                "MONEY VERSE RECORDS",
                "KALYANI (with Shreya Ghoshal)",
                "MONEY VERSE RECORDS",
            ),
            ("Ala Bolelo – Lyric Video | Jailer 2 | Superstar Rajinikanth", "Sun TV", "Ala Bolelo", "Sun TV"),
            ("A2O LITE 'NEON' Official Video", "A2O WORLD", "A2O LITE 'NEON'", "A2O WORLD"),
            (
                "Olivia Rodrigo - expectations (feat. Chappell Roan) (Official Music Video)",
                "Olivia Rodrigo",
                "expectations (feat. Chappell Roan)",
                "Olivia Rodrigo",
            ),
            (
                "The Emptiness Machine (Official Music Video) - Linkin Park",
                "Linkin Park",
                "The Emptiness Machine",
                "Linkin Park",
            ),
            ("lofi hip hop radio", "ChilledCow", "lofi hip hop radio", "ChilledCow"),
            ("Artist | Song", "Someone", "Artist | Song", "Someone"),
            (
                "Casa Tupka Anthemo | @YoYoHoneySingh | Full Video",
                "Yo Yo Honey Singh",
                "Casa Tupka Anthemo",
                "Yo Yo Honey Singh",
            ),
        ] {
            assert_eq!(song_name(title, uploader), (song.to_string(), artist.to_string()), "{title}");
        }
    }
    #[test]
    fn scores_prefer_the_recording_over_covers_and_karaoke() {
        let score = |title: &str, channel: &str| {
            match_score("Blinding Lights", "The Weeknd", Some(201.0), &upload(title, channel, 201.0))
        };
        let real = score("The Weeknd - Blinding Lights", "The Weeknd");
        assert!(real > 0.9);
        assert!(score("Other - Blinding Lights (Live Cover)", "Other") < CLOSE_ENOUGH);
        assert!(score("Blinding Lights (vocal)", "Party Tyme - Topic") < CLOSE_ENOUGH);
        assert!(score("Blinding Lights", "Party Tyme - Topic") < real);
        assert!(score("Blinding Lights (Metal Version)", "Someone") < real - 0.25);
    }
    #[test]
    fn only_the_artists_own_channel_makes_a_match_certain() {
        let song = names("My Song", "An Artist", 200.0);
        let certain = |channel: &str, length: f64| {
            let upload = upload("My Song", channel, length);
            describe(&song, &rank(&song, [&upload], Provider::YouTube, &[])[0], Provider::YouTube).certain
        };
        assert!(certain("An Artist - Topic", 201.0));
        assert!(!certain("An Artist - Topic", 230.0));
        assert!(!certain("Cover Band - Topic", 200.0));
        assert!(!certain("Some Fan", 200.0));
    }
    #[test]
    fn failed_live_and_protected_uploads_are_passed_over() {
        let song = names("My Song", "An Artist", 200.0);
        let good = upload("My Song", "An Artist", 200.0);
        assert!(
            rank(&song, [&good], Provider::YouTube, &["https://www.youtube.com/watch?v=abcdefghijk".into()]).is_empty()
        );
        let live = Extracted { is_live: Some(true), ..good.clone() };
        assert!(rank(&song, [&live, &Extracted::protected()], Provider::YouTube, &[]).is_empty());
    }
    #[test]
    fn remaster_notes_are_searched_without() {
        assert_eq!(search_names(&names("Heroes - 2017 Remaster", "David Bowie", 1.0)).title, "Heroes");
        assert_eq!(search_names(&names("Remaster", "X", 1.0)).title, "Remaster");
    }
    #[test]
    fn protected_soundcloud_tracks_wait_for_a_match() {
        let entry =
            Extracted { title: Some("DJ - Tune".into()), uploader: Some("dj".into()), ..Extracted::protected() };
        let track = track_from(&entry, "https://soundcloud.com/dj/tune", Provider::SoundCloud, "");
        assert_eq!(track.pending, Pending::Match);
        assert!(!track.playable());
        assert_eq!(track.search.unwrap().title, "Tune");
    }
    #[test]
    fn direct_links_need_an_audio_name() {
        let cancel = Cancel::default();
        let found = resolve("https://example.com/a/My%20Song.mp3?x=1", &cancel).unwrap();
        assert_eq!((found.tracks[0].title.as_str(), found.tracks[0].extension.as_str()), ("My Song", "mp3"));
        assert!(resolve("https://example.com/page", &cancel).is_err());
    }
}
