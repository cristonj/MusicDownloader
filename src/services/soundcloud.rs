//! SoundCloud's discover pages, and what an artist offers beyond the stream.
use std::{collections::HashMap, sync::Mutex, time::Duration};

use serde::Deserialize;
use serde_json::Value;
use url::Url;

use super::Listing;
use crate::{
    catalog::track_from,
    extractor::{Extracted, extract},
    model::{ArtistLink, Provider, Track, regex},
    util::{Cancel, Error, Result, clip, encode, http_get, lock, parallel, read_json, read_text},
};

pub const TRENDING: &str = "https://soundcloud.com/discover/sets/trending-by-genre:all-genres";
const BROWSER: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36";
regex!(DISCOVER, r"(?i)^/discover/sets/[a-z0-9:_-]+/?$");
regex!(HYDRATION, r"(?s)window\.__sc_hydration\s*=\s*(\[.*?\]);\s*</script>");
regex!(COVER_SIZE, r"-large\.(\w+)$");
pub fn is_discover(url: &Url) -> bool {
    DISCOVER.is_match(url.path())
}
fn page(url: &str, seconds: u64) -> Result<String> {
    let headers = [("User-Agent", BROWSER), ("Accept", "text/html,*/*")];
    read_text(http_get(url, &headers, Some(Duration::from_secs(seconds)))?)
}
fn hydration(html: &str, kind: &str) -> Option<Value> {
    let data: Vec<Value> = serde_json::from_str(&HYDRATION.captures(html)?[1]).ok()?;
    data.into_iter().find(|item| item["hydratable"] == kind).map(|mut item| item["data"].take())
}
#[derive(Default)]
pub struct Offer {
    pub original: bool,
    pub link: Option<ArtistLink>,
}
/// Purely informational, so any failure simply offers nothing.
pub fn artist_offer(url: &str) -> Offer {
    page(url, 6).map(|html| read_offer(&html)).unwrap_or_default()
}
fn read_offer(html: &str) -> Offer {
    let Some(sound) = hydration(html, "sound") else { return Offer::default() };
    let link = sound["purchase_url"].as_str().and_then(|link| Url::parse(link).ok());
    let label = sound["purchase_title"].as_str().map(str::trim).filter(|label| !label.is_empty());
    Offer {
        original: sound["downloadable"] == true && sound["has_downloads_left"] != false,
        link: link
            .filter(|link| matches!(link.scheme(), "http" | "https"))
            .map(|link| ArtistLink { url: link.into(), label: clip(label.unwrap_or("Artist's link"), 60) }),
    }
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct User {
    username: Option<String>,
    avatar_url: Option<String>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Media {
    transcodings: Vec<Value>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Sound {
    id: u64,
    title: Option<String>,
    full_duration: Option<f64>,
    permalink_url: Option<String>,
    artwork_url: Option<String>,
    user: Option<User>,
    media: Media,
}
fn entry(sound: Sound) -> Option<Extracted> {
    let link = sound.permalink_url.filter(|link| link.starts_with("https://soundcloud.com/"))?;
    let user = sound.user.unwrap_or_default();
    let image = sound.artwork_url.or(user.avatar_url);
    let streams = &sound.media.transcodings;
    let encrypted = |stream: &Value| stream["format"]["protocol"].as_str().is_some_and(|x| x.contains("encrypted"));
    Some(Extracted {
        title: Some(sound.title?),
        uploader: user.username,
        duration: sound.full_duration.map(|x| x / 1000.0),
        webpage_url: Some(link),
        thumbnail: image.map(|image| COVER_SIZE.replace(&image, "-t300x300.$1").into_owned()),
        // The same way yt-dlp reports an upload it can only find protected.
        formats: (!streams.is_empty() && streams.iter().all(encrypted)).then(Vec::new),
        ..Extracted::default()
    })
}
/// SoundCloud's own pages carry the key its public listings are read with.
static CLIENT: Mutex<Option<String>> = Mutex::new(None);
fn ask<T: serde::de::DeserializeOwned>(path: &str) -> Result<T> {
    let failed = || Error::retry("SoundCloud's listing could not be read.");
    let known = lock(&CLIENT).clone();
    let client = match known {
        Some(client) => client,
        None => {
            let page = hydration(&page("https://soundcloud.com/discover", 12)?, "apiClient").ok_or_else(failed)?;
            let client = page["id"].as_str().ok_or_else(failed)?.to_string();
            *lock(&CLIENT) = Some(client.clone());
            client
        }
    };
    let url = format!("https://api-v2.soundcloud.com/{path}&client_id={}", encode(&client));
    read_json(http_get(&url, &[("User-Agent", BROWSER)], Some(Duration::from_secs(12)))?).ok_or_else(|| {
        // The key may have changed; the next request reads it again.
        *lock(&CLIENT) = None;
        failed()
    })
}
/// Uploads by ID, 50 to a request.
pub fn uploads(ids: &[u64]) -> Result<HashMap<u64, Extracted>> {
    let batches: Vec<&[u64]> = ids.chunks(50).collect();
    let mut known = HashMap::new();
    for page in parallel(&batches, 4, |_, batch| {
        let list = batch.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
        ask::<Vec<Sound>>(&format!("tracks?ids={list}"))
    }) {
        known.extend(page?.into_iter().filter_map(|sound| Some((sound.id, entry(sound)?))));
    }
    Ok(known)
}
/// yt-dlp searches instead if SoundCloud changes its listing.
pub fn search(query: &str, limit: usize, cancel: &Cancel) -> Result<Vec<Extracted>> {
    #[derive(Deserialize)]
    struct Page {
        collection: Vec<Sound>,
    }
    match ask::<Page>(&format!("search/tracks?q={}&limit={limit}", encode(query))) {
        Ok(page) => Ok(page.collection.into_iter().filter_map(entry).collect()),
        Err(_) => Ok(extract(&format!("scsearch{limit}:{query}"), true, cancel)?.entries().cloned().collect()),
    }
}
fn read_discover(html: &str) -> Option<(String, Vec<u64>)> {
    let list = hydration(html, "systemPlaylist")?;
    let ids = list["tracks"].as_array()?.iter().filter_map(|track| track["id"].as_u64()).collect();
    Some((list["title"].as_str().unwrap_or("SoundCloud").into(), ids))
}
pub fn discover(url: &str, limit: usize) -> Result<Listing> {
    let (title, mut ids) =
        read_discover(&page(url, 12)?).ok_or_else(|| Error::retry("SoundCloud's trending page could not be read."))?;
    ids.truncate(limit);
    // The lookup answers in its own order; the chart's order is the point.
    let mut known = uploads(&ids)?;
    let track = |id: &u64| {
        let upload = known.remove(id)?;
        Some(track_from(&upload, upload.webpage_url.as_deref()?, Provider::SoundCloud, ""))
    };
    let tracks: Vec<Track> = ids.iter().filter_map(track).collect();
    if tracks.is_empty() {
        return Err(Error::retry("SoundCloud's trending list came back empty."));
    }
    Ok(Listing::new(format!("Trending: {title}"), tracks))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn page_with(data: Value) -> String {
        format!("<script>window.__sc_hydration = {data};</script>")
    }
    #[test]
    fn reads_a_discover_page() {
        let html = page_with(serde_json::json!([
            { "hydratable": "apiClient", "data": { "id": "abc" } },
            { "hydratable": "systemPlaylist", "data": { "title": "All Genres", "tracks": [{ "id": 2 }, { "id": 1 }, {}] } }
        ]));
        assert_eq!(read_discover(&html).unwrap(), ("All Genres".into(), vec![2, 1]));
        assert!(read_discover("<html></html>").is_none());
    }
    #[test]
    fn reads_what_an_artist_offers() {
        let offer = |data: Value| read_offer(&page_with(serde_json::json!([{ "hydratable": "sound", "data": data }])));
        let free = offer(
            serde_json::json!({ "downloadable": true, "purchase_url": "https://hypeddit.com/x", "purchase_title": " Free DL " }),
        );
        assert!(free.original);
        assert_eq!(free.link.unwrap().label, "Free DL");
        let none = offer(
            serde_json::json!({ "downloadable": true, "has_downloads_left": false, "purchase_url": "javascript:alert(1)" }),
        );
        assert!(!none.original && none.link.is_none());
    }
    #[test]
    fn protected_uploads_are_known_before_they_are_opened() {
        let upload = |protocol: &str| {
            let sound = serde_json::json!({ "id": 1, "title": "Song", "full_duration": 60000,
                "permalink_url": "https://soundcloud.com/a/song", "user": { "username": "A" },
                "artwork_url": "https://i1.sndcdn.com/artworks-x-large.jpg",
                "media": { "transcodings": [{ "format": { "protocol": protocol } }] } });
            entry(serde_json::from_value(sound).unwrap()).unwrap()
        };
        assert!(upload("ctr-encrypted-hls").no_formats());
        let open = upload("hls");
        assert!(!open.no_formats());
        assert_eq!((open.duration, open.uploader.as_deref()), (Some(60.0), Some("A")));
        assert!(open.thumbnail.unwrap().contains("-t300x300.jpg"));
    }
}
