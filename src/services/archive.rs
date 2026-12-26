//! The Internet Archive: live shows, netlabels, and old records that it offers
//! for download itself, through its own public catalogue.
use std::{collections::BTreeMap, time::Duration};

use serde_json::Value;
use url::Url;

use super::{Listing, license};
use crate::{
    model::{Provider, Track, extension_for, regex},
    util::{Error, Result, clip, encode, http_get, read_json},
};

regex!(DETAILS, r"^/(?:details|download)/([A-Za-z0-9._-]+)");

fn get(url: &str) -> Result<Value> {
    read_json(http_get(url, &[], Some(Duration::from_secs(20)))?)
        .ok_or_else(|| Error::retry("The Internet Archive could not be read right now."))
}
/// Values are a string or a list of them.
fn text(value: &Value) -> Option<&str> {
    value.as_str().or_else(|| value[0].as_str())
}
fn cover(id: &str) -> Option<String> {
    Some(format!("https://archive.org/services/img/{id}"))
}
fn address(id: &str, name: &str) -> Option<String> {
    let path: Vec<String> = name.split('/').map(encode).collect();
    Some(format!("https://archive.org/download/{id}/{}", path.join("/")))
}
/// Albums and shows, most downloaded first. Each is opened when it is added.
pub fn search(query: &str, limit: usize) -> Result<Vec<Track>> {
    // Lent recordings can only be streamed.
    let mut wanted =
        String::from("mediatype:audio AND (collection:netlabels OR collection:etree) AND -access-restricted-item:true");
    for word in query.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()) {
        wanted += &format!(" AND \"{word}\"");
    }
    let fields = "&fl[]=identifier&fl[]=title&fl[]=creator&fl[]=licenseurl&sort[]=downloads+desc&output=json";
    let answer = get(&format!("https://archive.org/advancedsearch.php?q={}&rows={limit}{fields}", encode(&wanted)))?;
    let items = answer["response"]["docs"].as_array().map(Vec::as_slice).unwrap_or_default();
    Ok(items
        .iter()
        .filter_map(|item| {
            let id = item["identifier"].as_str()?;
            let mut track = Track::new(
                clip(text(&item["title"])?, 300),
                clip(text(&item["creator"]).unwrap_or(""), 200),
                Provider::Archive,
            );
            track.source_url = Some(format!("https://archive.org/details/{id}"));
            track.artwork = cover(id);
            track.license = text(&item["licenseurl"]).and_then(license);
            Some(track)
        })
        .collect())
}
/// Whether a link is a whole item rather than one of its files.
pub fn is_item(url: &str) -> bool {
    url.starts_with("https://archive.org/details/")
}
pub fn listing(url: &Url) -> Result<Listing> {
    let id = DETAILS.captures(url.path()).ok_or_else(|| Error::other("Use the link of an Internet Archive item."))?;
    read_item(&id[1], &get(&format!("https://archive.org/metadata/{}", &id[1]))?)
}
fn quality(format: &str) -> Option<u8> {
    Some(match extension_for(format).as_str() {
        "flac" => 5,
        "wav" | "aif" | "aiff" => 4,
        "m4a" => 3,
        "mp3" => 2,
        "ogg" | "opus" => 1,
        _ => return None,
    })
}
fn read_item(id: &str, item: &Value) -> Result<Listing> {
    let about = &item["metadata"];
    if text(&about["access-restricted-item"]) == Some("true") {
        return Err(Error::other("The Internet Archive lends this recording but doesn't offer it for download."));
    }
    // One recording is offered in several formats; keep its best.
    let mut best: BTreeMap<String, (u8, &Value)> = BTreeMap::new();
    for file in item["files"].as_array().into_iter().flatten().filter(|file| text(&file["private"]) != Some("true")) {
        let Some((name, rank)) = file["name"].as_str().and_then(|name| Some((name, quality(name)?))) else { continue };
        let source = file["original"].as_str().filter(|original| quality(original).is_some()).unwrap_or(name);
        let stem = source.rsplit_once('.').map_or(source, |(stem, _)| stem).to_string();
        if best.get(&stem).is_none_or(|(known, _)| rank > *known) {
            best.insert(stem, (rank, file));
        }
    }
    if best.is_empty() {
        return Err(Error::other("This Internet Archive item has no audio to download."));
    }
    // The item's own picture is a thumbnail; a scan of the cover is often there too.
    let art = item["files"].as_array().into_iter().flatten().find_map(|file| {
        let size: u64 = file["size"].as_str()?.parse().ok()?;
        let scan = file["format"] == "JPEG" && file["source"] == "original" && (30_000..3_000_000).contains(&size);
        scan.then(|| address(id, file["name"].as_str()?))?
    });
    let title = text(&about["title"]).unwrap_or(id);
    let creator = text(&about["creator"]).unwrap_or("");
    let tracks = best
        .into_iter()
        .filter_map(|(stem, (_, file))| {
            let name = file["name"].as_str()?;
            let song = file["title"].as_str().unwrap_or_else(|| stem.rsplit('/').next().unwrap_or(&stem));
            let mut track = Track::new(
                clip(song, 300),
                clip(text(&file["artist"]).or(text(&file["creator"])).unwrap_or(creator), 200),
                Provider::Archive,
            );
            track.source_url = address(id, name);
            track.extension = extension_for(name);
            track.duration = file["length"].as_str().and_then(super::clock);
            track.artwork = art.clone().or_else(|| cover(id));
            track.license = text(&about["licenseurl"]).and_then(license);
            Some(track)
        })
        .collect();
    Ok(Listing::new(title, tracks))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn keeps_the_best_copy_of_each_recording() {
        let item = json!({
            "metadata": { "title": "Show", "creator": ["Band"], "licenseurl": "http://creativecommons.org/licenses/by-nc/3.0/" },
            "files": [
                { "name": "01 One.mp3", "original": "01 One.flac", "length": "61.5" },
                { "name": "01 One.flac", "title": "One", "length": "61.5" },
                { "name": "02 Two.mp3", "title": "Two", "length": "04:29" },
                { "name": "secret.mp3", "private": "true" },
                { "name": "cover.jpg" }
            ]
        });
        let tracks = read_item("show", &item).unwrap().tracks;
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].source_url.as_deref(), Some("https://archive.org/download/show/01%20One.flac"));
        assert_eq!((tracks[0].duration, tracks[1].duration), (Some(61.5), Some(269.0)));
        assert_eq!((tracks[1].artist.as_str(), tracks[1].license.as_deref()), ("Band", Some("CC BY-NC 3.0")));
        assert!(read_item("lent", &json!({ "metadata": { "access-restricted-item": "true" }, "files": [] })).is_err());
    }
}
