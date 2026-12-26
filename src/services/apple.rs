//! Apple Music through the public iTunes catalogue and playlist pages.
use std::{collections::HashMap, time::Duration};

use serde::Deserialize;
use serde_json::Value;
use url::Url;

use super::Listing;
use crate::{
    model::{MAX_TRACKS, Provider, Track, artwork_url, regex},
    util::{Body, Cancel, Error, Result, clip, encode, http_get, read_json, read_text},
};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Item {
    wrapper_type: Option<String>,
    kind: Option<String>,
    track_name: Option<String>,
    collection_name: Option<String>,
    artist_name: Option<String>,
    track_time_millis: Option<f64>,
    track_id: Option<u64>,
    artwork_url100: Option<String>,
}
impl Item {
    fn is_song(&self) -> bool {
        self.wrapper_type.as_deref() == Some("track") && self.kind.as_deref() == Some("song")
    }
    fn track(&self) -> Track {
        let mut track = Track::named(
            &clip(self.track_name.as_deref().unwrap_or("Untitled"), 300),
            &clip(self.artist_name.as_deref().unwrap_or(""), 200),
            self.track_time_millis.map(|x| x / 1000.0),
            Provider::AppleMusic,
        );
        // The catalogue serves any size from the same path.
        let art = self.artwork_url100.as_ref().map(|art| art.replace("/100x100bb.jpg", "/300x300bb.jpg"));
        track.artwork = artwork_url(art.as_deref());
        track
    }
}
#[derive(Deserialize)]
struct Answer {
    results: Vec<Item>,
}

regex!(PATH, r"^/(?:([a-z]{2})/)?(album|song|playlist)/(?:[^/]+/)?([A-Za-z0-9.-]+)/?$");
regex!(LINKED, r#"(?s)<script[^>]+type="?application/ld\+json"?[^>]*>(.*?)</script>"#);
regex!(SONG_ID, r"/song/[^/]+/(\d+)");
regex!(LENGTH, r"^PT(?:(\d+)H)?(?:(\d+)M)?(?:(\d+)S)?$");
fn wrong_link() -> Error {
    Error::other("Use an Apple Music song, album, or playlist link.")
}
fn get(url: &str) -> Result<Body> {
    let response = http_get(url, &[], Some(Duration::from_secs(15)))?;
    if response.status().is_success() {
        Ok(response)
    } else {
        Err(Error::other("Apple Music could not open this link. Check that it is public."))
    }
}
fn lookup(ids: &[String], country: &str, songs: bool, cancel: &Cancel) -> Result<Vec<Item>> {
    let mut results = Vec::new();
    for batch in ids.chunks(100) {
        cancel.check()?;
        let entity = if songs { "&entity=song" } else { "" };
        let url = format!("https://itunes.apple.com/lookup?id={}&country={country}&limit=200{entity}", batch.join(","));
        let answer: Answer = read_json(get(&url)?)
            .ok_or_else(|| Error::other("Apple Music did not return this track list. Try another link."))?;
        results.extend(answer.results);
    }
    Ok(results)
}
pub fn search(query: &str, limit: usize) -> Result<Vec<Track>> {
    let url = format!("https://itunes.apple.com/search?term={}&entity=song&limit={limit}&country=us", encode(query));
    let answer: Answer = read_json(get(&url)?).ok_or_else(|| Error::retry("Apple Music could not run that search."))?;
    Ok(answer.results.iter().filter(|item| item.is_song()).map(Item::track).collect())
}
/// Apple's published chart feed names songs; the catalogue has their lengths.
pub fn chart(limit: usize, cancel: &Cancel) -> Result<Listing> {
    let feed: Value = read_json(get(&format!(
        "https://rss.marketingtools.apple.com/api/v2/us/music/most-played/{limit}/songs.json"
    ))?)
    .ok_or_else(|| Error::retry("Apple Music's chart could not be read."))?;
    let songs = feed["feed"]["results"].as_array().map(Vec::as_slice).unwrap_or_default();
    let ids: Vec<String> = songs.iter().filter_map(|song| Some(song["id"].as_str()?.into())).collect();
    let mut known: HashMap<u64, Item> =
        lookup(&ids, "us", false, cancel)?.into_iter().filter_map(|item| Some((item.track_id?, item))).collect();
    let tracks = ids.iter().filter_map(|id| Some(known.remove(&id.parse().ok()?)?.track())).collect();
    Ok(Listing::new("Most played", tracks))
}
pub fn listing(url: &Url, cancel: &Cancel) -> Result<Listing> {
    let path = PATH.captures(url.path()).ok_or_else(wrong_link)?;
    let country = path.get(1).map_or("us", |found| found.as_str());
    let (kind, id) = (&path[2], &path[3]);
    let song = url.query_pairs().find(|(key, _)| key == "i").map(|(_, value)| value.into_owned());
    let numeric = |id: &str| (1..=15).contains(&id.len()) && id.bytes().all(|x| x.is_ascii_digit());
    if kind == "playlist" {
        if !id.starts_with("pl.") {
            return Err(Error::other("Use a full Apple Music playlist link."));
        }
        return playlist(&read_text(get(url.as_str())?)?, country, cancel);
    }
    let wanted = song.clone().unwrap_or_else(|| id.into());
    if !numeric(&wanted) {
        return Err(wrong_link());
    }
    if kind == "song" || song.is_some() {
        let found = lookup(&[wanted], country, false, cancel)?
            .into_iter()
            .find(Item::is_song)
            .ok_or_else(|| Error::other("Apple Music has no public details for this song. Try its album link."))?;
        return Ok(Listing::new(found.track_name.clone().unwrap_or_default(), vec![found.track()]));
    }
    album(&lookup(&[wanted], country, true, cancel)?)
}
fn album(items: &[Item]) -> Result<Listing> {
    let tracks: Vec<Track> = items.iter().filter(|item| item.is_song()).map(Item::track).collect();
    if tracks.is_empty() {
        return Err(Error::other("Apple Music has no public track list for this album."));
    }
    let name = items
        .iter()
        .find(|item| item.wrapper_type.as_deref() == Some("collection"))
        .and_then(|item| item.collection_name.clone());
    Ok(Listing::new(name.unwrap_or_else(|| "Apple Music".into()), tracks))
}
/// Playlists aren't in the catalogue, but their public page lists each song
/// without its artist. The catalogue supplies that from the song's ID.
fn playlist(html: &str, country: &str, cancel: &Cancel) -> Result<Listing> {
    let list = LINKED
        .captures_iter(html)
        .filter_map(|found| serde_json::from_str::<Value>(&found[1]).ok())
        .find(|data| data["@type"] == "MusicPlaylist" && data["track"].as_array().is_some_and(|x| !x.is_empty()))
        .ok_or_else(|| Error::other("This Apple Music playlist is not public, so its track list cannot be read."))?;
    let entries: Vec<&Value> = list["track"].as_array().into_iter().flatten().take(MAX_TRACKS).collect();
    let id = |entry: &Value| Some(SONG_ID.captures(entry["url"].as_str()?)?[1].to_string());
    let mut ids: Vec<String> = entries.iter().filter_map(|entry| id(entry)).collect();
    ids.sort_unstable();
    ids.dedup();
    let catalogue: HashMap<String, Item> = lookup(&ids, country, false, cancel)?
        .into_iter()
        .filter(Item::is_song)
        .filter_map(|item| Some((item.track_id?.to_string(), item)))
        .collect();
    let tracks = entries
        .iter()
        .map(|entry| {
            if let Some(item) = id(entry).and_then(|id| catalogue.get(&id)) {
                return item.track();
            }
            let seconds = entry["duration"].as_str().and_then(|text| LENGTH.captures(text)).map(|found| {
                let part = |index: usize| found.get(index).map_or(0.0, |x| x.as_str().parse().unwrap_or(0.0));
                part(1) * 3600.0 + part(2) * 60.0 + part(3)
            });
            // The page names the playlist's curator, not the song's artist.
            Track::named(&clip(entry["name"].as_str().unwrap_or("Untitled"), 300), "", seconds, Provider::AppleMusic)
        })
        .collect();
    Ok(Listing::new(list["name"].as_str().unwrap_or("Apple Music"), tracks))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn albums_leave_out_videos() {
        let answer: Answer = serde_json::from_str(
            r#"{"results":[{"wrapperType":"collection","collectionName":"In Between Dreams"},
            {"wrapperType":"track","kind":"song","trackName":"Better Together","artistName":"Jack Johnson","trackTimeMillis":207679,
             "artworkUrl100":"https://is1-ssl.mzstatic.com/image/x/100x100bb.jpg"},
            {"wrapperType":"track","kind":"music-video","trackName":"Better Together (Video)"}]}"#,
        )
        .unwrap();
        let album = album(&answer.results).unwrap();
        assert_eq!((album.title.as_str(), album.tracks.len()), ("In Between Dreams", 1));
        assert_eq!(album.tracks[0].duration, Some(207.679));
        assert!(album.tracks[0].artwork.as_deref().unwrap().ends_with("300x300bb.jpg"));
    }
    #[test]
    fn links_need_a_known_shape() {
        assert!(PATH.is_match("/us/album/in-between-dreams/1440857781"));
        assert!(PATH.is_match("/playlist/top-100/pl.d25f5d1181894928af76c85c967f8f31"));
        assert!(!PATH.is_match("/us/artist/x/1"));
    }
}
