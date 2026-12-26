//! Amazon Music's pages publish no track list, so its links are identified by
//! ASIN in MusicBrainz, which catalogues them publicly.
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use serde_json::Value;
use url::Url;

use super::Listing;
use crate::{
    model::{Provider, Track, regex},
    util::{Cancel, Error, Result, clip, http_get, lock, read_json},
};

// MusicBrainz asks every client to identify itself and to stay under one
// request a second; it answers 503 when busy.
const AGENT: &str =
    concat!("MusicDownloader/", env!("CARGO_PKG_VERSION"), " (https://github.com/cristonj/MusicDownloader)");
static NEXT: Mutex<Option<Instant>> = Mutex::new(None);
fn reserve() -> Duration {
    let mut next = lock(&NEXT);
    let now = Instant::now();
    let slot = next.map_or(now, |next| next.max(now));
    *next = Some(slot + Duration::from_secs(1));
    slot - now
}
fn musicbrainz(path: &str, cancel: &Cancel) -> Result<Value> {
    let url = format!("https://musicbrainz.org/ws/2/{path}&fmt=json");
    for attempt in 1..=3 {
        cancel.sleep(reserve())?;
        let response =
            http_get(&url, &[("User-Agent", AGENT), ("Accept", "application/json")], Some(Duration::from_secs(10)))?;
        match response.status().as_u16() {
            404 => return Ok(Value::Null),
            429 | 503 => cancel.sleep(Duration::from_millis(1200 * attempt))?,
            200..=299 => return Ok(read_json(response).unwrap_or_default()),
            _ => break,
        }
    }
    Err(Error::retry("The public music database is busy. Try this Amazon Music link again shortly."))
}
regex!(PATH, r"^/(albums|tracks|playlists|user-playlists)/([A-Z0-9]{10})/?$");
regex!(ASIN, r"^[A-Z0-9]{10}$");

fn credit(value: &Value) -> String {
    let part = |credit: &Value, key: &str| credit[key].as_str().unwrap_or("").to_string();
    let names: String = value["artist-credit"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|credit| part(credit, "name") + &part(credit, "joinphrase"))
        .collect();
    clip(names.trim(), 200)
}
fn recording(value: &Value, album_artist: &str) -> Track {
    let artist = Some(credit(value)).filter(|artist| !artist.is_empty()).unwrap_or_else(|| album_artist.into());
    let title = clip(value["title"].as_str().unwrap_or("Untitled"), 300);
    Track::named(&title, &artist, value["length"].as_f64().map(|x| x / 1000.0), Provider::AmazonMusic)
}
fn relation(asin: &str, kind: &str, cancel: &Cancel) -> Result<Option<Value>> {
    let page = if kind == "release" { "albums" } else { "tracks" };
    // The same ASIN is also catalogued as a product link, in this exact form.
    for link in [format!("https://music.amazon.com/{page}/{asin}"), format!("https://www.amazon.com/gp/product/{asin}")]
    {
        let found = musicbrainz(&format!("url/?resource={link}&inc={kind}-rels"), cancel)?;
        let related = found["relations"].as_array().into_iter().flatten().find(|x| x["target-type"] == kind);
        if let Some(related) = related.filter(|related| related[kind].is_object()) {
            return Ok(Some(related[kind].clone()));
        }
    }
    Ok(None)
}
fn unlisted(kind: &str) -> Error {
    Error::other(format!(
        "This Amazon Music {kind} is not in the public music database, so its names can't be read. Paste its Apple Music or Spotify link instead."
    ))
}
pub fn listing(url: &Url, cancel: &Cancel) -> Result<Listing> {
    let path = PATH
        .captures(url.path())
        .ok_or_else(|| Error::other("Use an Amazon Music song or album link, such as music.amazon.com/albums/B0…."))?;
    let (kind, asin) = (&path[1], &path[2]);
    if kind.ends_with("playlists") {
        return Err(Error::other(
            "Amazon Music keeps playlists behind a sign-in, so they can't be imported. Paste its albums or songs, or an Apple Music or Spotify playlist.",
        ));
    }
    // A link to one song of an album imports that song or nothing: its album
    // would add tracks nobody asked for.
    let within = url.query_pairs().find(|(key, value)| key == "trackAsin" && ASIN.is_match(value));
    let song = within.map(|(_, value)| value.into_owned()).or_else(|| (kind == "tracks").then(|| asin.into()));
    if let Some(song) = song {
        let track = recording(&relation(&song, "recording", cancel)?.ok_or_else(|| unlisted("song"))?, "");
        return Ok(Listing::new(track.title.clone(), vec![track]));
    }
    let release = relation(asin, "release", cancel)?.ok_or_else(|| unlisted("album"))?;
    let id = release["id"].as_str().ok_or_else(|| unlisted("album"))?;
    album(&musicbrainz(&format!("release/{id}?inc=recordings+artist-credits"), cancel)?)
}
fn album(release: &Value) -> Result<Listing> {
    let artist = credit(release);
    let discs = release["media"].as_array().into_iter().flatten();
    let tracks: Vec<Track> =
        discs.flat_map(|disc| disc["tracks"].as_array().into_iter().flatten()).map(|x| recording(x, &artist)).collect();
    if tracks.is_empty() {
        return Err(unlisted("album"));
    }
    Ok(Listing::new(release["title"].as_str().unwrap_or("Amazon Music"), tracks))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tracks_fall_back_to_the_album_artist() {
        let album = album(&serde_json::json!({
            "title": "Softly Spoken", "artist-credit": [{ "name": "Glimlip" }],
            "media": [{ "tracks": [
                { "title": "Softly Spoken", "length": 138313,
                  "artist-credit": [{ "name": "Glimlip", "joinphrase": " & " }, { "name": "azayaka" }] },
                { "title": "Untitled credit", "length": 90000 }] }]
        }))
        .unwrap();
        assert_eq!(album.tracks[0].artist, "Glimlip & azayaka");
        assert_eq!(album.tracks[0].duration, Some(138.313));
        assert_eq!(album.tracks[1].artist, "Glimlip");
    }
    #[test]
    fn overlapping_requests_are_spaced() {
        let waits: Vec<Duration> = (0..3).map(|_| reserve()).collect();
        assert!(waits[2] >= Duration::from_millis(1900), "{waits:?}");
    }
    #[test]
    fn playlists_say_why_they_fail() {
        let url = Url::parse("https://music.amazon.com/playlists/B0CH3YL376").unwrap();
        assert!(listing(&url, &Cancel::default()).err().unwrap().message.contains("sign-in"));
    }
}
