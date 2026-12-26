//! Each service's own public chart, and one search across all of them.
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

use crate::{
    catalog::{resolve, search_results},
    model::{Provider, Track},
    services::{Listing, apple, archive, openverse, soundcloud, youtube},
    util::{Cancel, Error, Result, lock},
};

/// Spotify's rules bar automated reading, and Amazon Music and Bandcamp publish
/// no search, so they have no column. Their links can still be pasted.
pub const PROVIDERS: [Provider; 4] = [Provider::Archive, Provider::YouTube, Provider::SoundCloud, Provider::AppleMusic];
#[derive(Clone)]
pub struct Feed {
    pub title: String,
    pub tracks: Vec<Track>,
}
type Cached = HashMap<(Provider, usize, String), (Instant, Feed)>;
static CACHE: LazyLock<Mutex<Cached>> = LazyLock::new(Default::default);
const CACHE_LIFE: Duration = Duration::from_secs(600);

pub fn load(provider: Provider, query: &str, limit: usize, fresh: bool, cancel: &Cancel) -> Result<Feed> {
    let key = (provider, limit, query.to_string());
    if !fresh && let Some((_, feed)) = lock(&CACHE).get(&key).filter(|(at, _)| at.elapsed() < CACHE_LIFE) {
        return Ok(feed.clone());
    }
    let mut feed =
        if query.is_empty() { chart(provider, limit, cancel) } else { search(provider, query, limit, cancel) }?;
    feed.tracks.truncate(limit);
    for track in &mut feed.tracks {
        // One song from a chart isn't part of a playlist.
        (track.collection, track.collection_url, track.number) = (None, None, None);
    }
    if feed.tracks.is_empty() {
        return Err(Error::other(format!("{provider} found nothing for that search.")));
    }
    cancel.check()?;
    let mut cache = lock(&CACHE);
    cache.retain(|_, (at, _)| at.elapsed() < CACHE_LIFE);
    cache.insert(key, (Instant::now(), feed.clone()));
    Ok(feed)
}
fn chart(provider: Provider, limit: usize, cancel: &Cancel) -> Result<Feed> {
    const YOUTUBE: &str = "https://www.youtube.com/playlist?list=PL4fGSI1pDJn6puJdseH2Rt9sMvt9E2M4i";
    let listing = match provider {
        Provider::Archive => Listing::new("Live shows and netlabels", archive::search("", limit)?),
        Provider::AppleMusic => apple::chart(limit, cancel)?,
        Provider::SoundCloud => soundcloud::discover(soundcloud::TRENDING, limit)?,
        _ => resolve(YOUTUBE, cancel)?,
    };
    Ok(Feed { title: listing.title, tracks: listing.tracks })
}
fn search(provider: Provider, query: &str, limit: usize, cancel: &Cancel) -> Result<Feed> {
    let (title, tracks) = match provider {
        Provider::Archive => {
            // Openverse allows few searches a day, so its songs are a bonus.
            let mut tracks = openverse::search(query);
            tracks.extend(archive::search(query, limit)?);
            ("", tracks)
        }
        Provider::AppleMusic => ("", apple::search(query, limit)?),
        Provider::SoundCloud => ("", search_results(&soundcloud::search(query, limit, cancel)?, provider)),
        _ => ("", search_results(&youtube::videos(query, limit, cancel)?, provider)),
    };
    Ok(Feed { title: title.into(), tracks })
}
