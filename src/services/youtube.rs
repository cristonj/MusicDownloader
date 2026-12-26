//! YouTube's and YouTube Music's own searches, asked directly. One request
//! names every result's channel and length, which is all matching needs.
use serde_json::{Value, json};

use super::clock;
use crate::{
    extractor::{Extracted, extract},
    util::{Cancel, http_post, read_json},
};

/// Released recordings, as YouTube Music lists them.
pub fn songs(query: &str) -> Vec<Extracted> {
    let answer = ask("music.youtube.com", "WEB_REMIX", "1.20261201.01.00", query, "EgWKAQIIAWoMEA4QChADEAQQCRAF");
    collect(&answer, "musicResponsiveListItemRenderer", read_song)
}
/// Any video. yt-dlp searches instead if YouTube changes its answer's shape.
pub fn videos(query: &str, limit: usize, cancel: &Cancel) -> crate::util::Result<Vec<Extracted>> {
    let answer = ask("www.youtube.com", "WEB", "2.20261201.01.00", query, "EgIQAQ==");
    let mut found = collect(&answer, "videoRenderer", read_video);
    if found.is_empty() {
        found = extract(&format!("ytsearch{limit}:{query}"), true, cancel)?.entries().cloned().collect();
    }
    found.truncate(limit);
    Ok(found)
}
fn ask(host: &str, client: &str, version: &str, query: &str, filter: &str) -> Value {
    let client = json!({ "clientName": client, "clientVersion": version, "hl": "en" });
    let body = json!({ "context": { "client": client }, "query": query, "params": filter });
    http_post(&format!("https://{host}/youtubei/v1/search?prettyPrint=false"), &body)
        .ok()
        .and_then(read_json)
        .unwrap_or_default()
}
/// Every object under `key`, wherever the page's layout puts it.
fn collect(value: &Value, key: &str, read: fn(&Value) -> Option<Extracted>) -> Vec<Extracted> {
    fn walk<'a>(value: &'a Value, key: &str, found: &mut Vec<&'a Value>) {
        match value {
            Value::Object(fields) => fields
                .iter()
                .for_each(|(name, value)| if name == key { found.push(value) } else { walk(value, key, found) }),
            Value::Array(items) => items.iter().for_each(|item| walk(item, key, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    walk(value, key, &mut found);
    found.into_iter().filter_map(read).collect()
}
fn text(value: &Value) -> Option<String> {
    let runs = value["runs"].as_array()?;
    Some(runs.iter().filter_map(|run| run["text"].as_str()).collect())
}
fn largest(thumbnails: &Value) -> Option<String> {
    Some(thumbnails.as_array()?.last()?["url"].as_str()?.into())
}
fn read_song(item: &Value) -> Option<Extracted> {
    let column = |index: usize| &item["flexColumns"][index]["musicResponsiveListItemFlexColumnRenderer"]["text"];
    let play = &column(0)["runs"][0]["navigationEndpoint"]["watchEndpoint"];
    // "Artist & Artist • Album • 3:22"
    let about = text(column(1))?;
    let parts: Vec<&str> = about.split(" • ").collect();
    let artist = parts.first()?;
    let kind = &play["watchEndpointMusicSupportedConfigs"]["watchEndpointMusicConfig"]["musicVideoType"];
    // The label's own audio, which YouTube publishes on an "- Topic" channel.
    let released = kind == "MUSIC_VIDEO_TYPE_ATV";
    Some(Extracted {
        id: Some(play["videoId"].as_str()?.into()),
        title: text(column(0)),
        channel: Some(if released { format!("{artist} - Topic") } else { artist.to_string() }),
        duration: parts.last().and_then(|part| clock(part)),
        thumbnail: largest(&item["thumbnail"]["musicThumbnailRenderer"]["thumbnail"]["thumbnails"]),
        ..Extracted::default()
    })
}
fn read_video(item: &Value) -> Option<Extracted> {
    let length = item["lengthText"]["simpleText"].as_str().and_then(clock);
    Some(Extracted {
        id: Some(item["videoId"].as_str()?.into()),
        title: text(&item["title"]),
        channel: text(&item["ownerText"]),
        // Only a broadcast has no length.
        is_live: Some(length.is_none()),
        duration: length,
        thumbnail: largest(&item["thumbnail"]["thumbnails"]),
        ..Extracted::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_songs() {
        let play = json!({ "watchEndpoint": { "videoId": "J7p4bzqLvCw", "watchEndpointMusicSupportedConfigs":
            { "watchEndpointMusicConfig": { "musicVideoType": "MUSIC_VIDEO_TYPE_ATV" } } } });
        let column = |runs: Value| json!({ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": runs } } });
        let page = json!({ "deep": [{ "musicResponsiveListItemRenderer": { "flexColumns": [
            column(json!([{ "text": "Blinding Lights", "navigationEndpoint": play }])),
            column(json!([{ "text": "The Weeknd" }, { "text": " • " }, { "text": "After Hours" }, { "text": " • " }, { "text": "3:22" }])),
        ] } }] });
        let found = collect(&page, "musicResponsiveListItemRenderer", read_song);
        assert_eq!(found[0].channel.as_deref(), Some("The Weeknd - Topic"));
        assert_eq!((found[0].title.as_deref(), found[0].duration), (Some("Blinding Lights"), Some(202.0)));
    }
    #[test]
    fn a_video_without_a_length_is_live() {
        let video = |length: Value| {
            read_video(
                &json!({ "videoId": "4NRXx6U8ABQ", "title": { "runs": [{ "text": "x" }] }, "lengthText": length }),
            )
            .unwrap()
        };
        assert_eq!(video(json!({ "simpleText": "1:02:03" })).duration, Some(3723.0));
        assert!(video(Value::Null).live());
    }
}
