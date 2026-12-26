//! Spotify's public embed page lists a song, album, or playlist without a key.
use std::time::Duration;

use serde_json::Value;
use url::Url;

use super::Listing;
use crate::{
    model::{Provider, Track, artwork_url, regex},
    util::{Error, Result, clip, http_get, read_text},
};

regex!(PATH, r"^/(?:intl-[^/]+/)?(track|album|playlist)/([a-zA-Z0-9]{22})/?$");
regex!(DATA, r#"(?s)<script id="__NEXT_DATA__"[^>]*>(.*?)</script>"#);
const TIMEOUT: Option<Duration> = Some(Duration::from_secs(15));
fn wrong_link() -> Error {
    Error::other("Use a Spotify song, album, or public playlist link.")
}
pub fn listing(url: &Url) -> Result<Listing> {
    let mut path = url.path().to_string();
    if url.host_str() == Some("spotify.link") {
        use ureq::ResponseExt;
        let response = http_get(url.as_str(), &[], TIMEOUT)?;
        path = response.get_uri().path().into();
    }
    let found = PATH.captures(&path).ok_or_else(wrong_link)?;
    let page = http_get(&format!("https://open.spotify.com/embed/{}/{}", &found[1], &found[2]), &[], TIMEOUT)?;
    if !page.status().is_success() {
        return Err(Error::other("Spotify could not open this link. Check that it is public."));
    }
    read_embed(&read_text(page)?)
}
fn read_embed(html: &str) -> Result<Listing> {
    let entity = DATA
        .captures(html)
        .and_then(|found| serde_json::from_str::<Value>(&found[1]).ok())
        .map(|mut data| data["props"]["pageProps"]["state"]["data"]["entity"].take())
        .filter(Value::is_object)
        .ok_or_else(|| Error::other("Spotify could not open this link. Check that it is public."))?;
    let kind = entity["type"].as_str().unwrap_or("");
    // Albums and songs share one cover; a playlist's own cover says nothing
    // about its songs.
    let cover = (kind != "playlist")
        .then(|| {
            let images = entity["visualIdentity"]["image"].as_array()?;
            let best = images.iter().min_by_key(|x| (x["maxHeight"].as_i64().unwrap_or(0) - 300).abs())?;
            artwork_url(best["url"].as_str())
        })
        .flatten();
    let entries = entity["trackList"].as_array().map_or_else(|| vec![&entity], |list| list.iter().collect());
    let tracks: Vec<Track> = entries
        .iter()
        .map(|entry| {
            let artists: Vec<&str> =
                entry["artists"].as_array().into_iter().flatten().filter_map(|x| x["name"].as_str()).collect();
            // Artists in a subtitle are separated by a no-break space.
            let artist = if artists.is_empty() {
                entry["subtitle"].as_str().unwrap_or("").replace('\u{a0}', " ")
            } else {
                artists.join(", ")
            };
            let title = entry["title"].as_str().or(entry["name"].as_str()).unwrap_or("Untitled");
            let duration = entry["duration"].as_f64().filter(|x| *x > 0.0).map(|x| x / 1000.0);
            let mut track = Track::named(&clip(title, 300), &clip(&artist, 200), duration, Provider::Spotify);
            track.artwork = cover.clone();
            track
        })
        .collect();
    let partial = kind == "playlist" && tracks.len() >= 100;
    let title = entity["name"].as_str().or(entity["title"].as_str()).unwrap_or("Spotify").to_string();
    Ok(Listing {
        title,
        notice: partial.then(|| {
            "Spotify only shows the first 100 tracks of a playlist publicly. Split a longer one into smaller playlists to get the rest.".into()
        }),
        tracks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_an_album_embed() {
        let html = r#"<script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"state":{"data":{"entity":
          {"type":"album","name":"Global Warming","visualIdentity":{"image":[
            {"url":"https://image-cdn-fa.spotifycdn.com/image/a","maxHeight":300},{"url":"https://image-cdn-fa.spotifycdn.com/image/b","maxHeight":64}]},
          "trackList":[{"title":"One","subtitle":"Pitbull, Sensato","duration":85400}]}}}}}}</script>"#;
        let album = read_embed(html).unwrap();
        assert_eq!(album.title, "Global Warming");
        let track = &album.tracks[0];
        assert_eq!(
            (track.title.as_str(), track.artist.as_str(), track.duration),
            ("One", "Pitbull, Sensato", Some(85.4))
        );
        assert!(track.artwork.as_deref().unwrap().ends_with("/a"));
        assert!(read_embed("<html></html>").is_err());
    }
    #[test]
    fn accepts_localized_links() {
        assert!(PATH.is_match("/intl-de/track/11dFghVXANMlKmJXsNCbNl"));
        assert!(!PATH.is_match("/artist/11dFghVXANMlKmJXsNCbNl"));
    }
}
