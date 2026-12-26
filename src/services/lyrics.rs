//! Lyrics from LRCLIB, a free community library that needs no account.
use std::time::Duration;

use serde::Deserialize;

use crate::{
    model::Track,
    util::{encode, http_get, read_json},
};

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Lyrics {
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}
impl Lyrics {
    /// Timed lines when there are any, which players scroll along with.
    pub fn best(self) -> Option<String> {
        self.synced_lyrics.or(self.plain_lyrics).filter(|text| !text.trim().is_empty())
    }
}
pub fn find(track: &Track) -> Option<String> {
    let names = track.search.as_ref();
    let title = names.map_or(&track.title, |names| &names.title);
    // The library files a song under its first credited artist.
    let artist = names.map_or(&track.artist, |names| &names.artist).split(", ").next()?;
    let length = track.duration.map(|x| format!("&duration={}", x.round())).unwrap_or_default();
    let url = format!("https://lrclib.net/api/get?track_name={}&artist_name={}{length}", encode(title), encode(artist));
    let answer =
        http_get(&url, &[], Some(Duration::from_secs(12))).ok().filter(|answer| answer.status().is_success())?;
    read_json::<Lyrics>(answer)?.best()
}
