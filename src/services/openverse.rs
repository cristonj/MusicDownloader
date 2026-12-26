//! Openverse's index of openly licensed audio, for the music on Jamendo.
use std::time::Duration;

use serde_json::Value;

use super::license;
use crate::{
    model::{Provider, Track, parse_link, provider_for},
    util::{clip, encode, http_get, read_json},
};

/// Nothing once the day's few anonymous searches are used up.
pub fn search(query: &str) -> Vec<Track> {
    let url = format!("https://api.openverse.org/v1/audio/?q={}&source=jamendo&page_size=20", encode(query));
    let answer =
        http_get(&url, &[], Some(Duration::from_secs(10))).ok().and_then(read_json::<Value>).unwrap_or_default();
    answer["results"].as_array().into_iter().flatten().filter_map(read).collect()
}
fn read(song: &Value) -> Option<Track> {
    let name =
        |key: &str| song[key].as_str().map(|x| x.replace("&quot;", "\"").replace("&#039;", "'").replace("&amp;", "&"));
    let mut track =
        Track::new(clip(&name("title")?, 300), clip(&name("creator").unwrap_or_default(), 200), Provider::Jamendo);
    let link = parse_link(song["foreign_landing_url"].as_str()?).ok()?;
    track.source_url = (provider_for(&link) == Provider::Jamendo).then(|| Some(link.into()))?;
    track.duration = song["duration"].as_f64().map(|x| x / 1000.0);
    track.license = song["license_url"].as_str().and_then(license);
    Some(track)
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_a_licensed_song() {
        let track = super::read(&serde_json::json!({
            "title": "Rock &amp; Roll", "creator": "Band", "duration": 61000,
            "foreign_landing_url": "https://www.jamendo.com/track/1",
            "license_url": "https://creativecommons.org/licenses/by-sa/3.0/"
        }))
        .unwrap();
        assert_eq!((track.title.as_str(), track.duration), ("Rock & Roll", Some(61.0)));
        assert_eq!(track.license.as_deref(), Some("CC BY-SA 3.0"));
    }
}
