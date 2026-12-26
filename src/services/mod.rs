//! Reads track names from each service's own public pages and catalogues.
pub mod amazon;
pub mod apple;
pub mod archive;
pub mod lyrics;
pub mod openverse;
pub mod soundcloud;
pub mod spotify;
pub mod youtube;

use crate::model::{Track, regex};

pub struct Listing {
    pub title: String,
    pub tracks: Vec<Track>,
    pub notice: Option<String>,
}
regex!(LICENSE, r"creativecommons\.org/(licenses|publicdomain)/([a-z-]+)(?:/([\d.]+))?");
/// "CC BY-NC 3.0" for a Creative Commons address, or for its short name alone.
pub fn license(url: &str) -> Option<String> {
    if matches!(url, "by" | "by-sa" | "by-nd" | "by-nc" | "by-nc-sa" | "by-nc-nd") {
        return Some(format!("CC {}", url.to_uppercase()));
    }
    let found = LICENSE.captures(url)?;
    if &found[1] == "publicdomain" {
        return Some("Public domain".into());
    }
    let version = found.get(3).map_or("", |version| version.as_str());
    Some(format!("CC {} {version}", found[2].to_uppercase()).trim().into())
}
/// "1:02:03" or "62.5" in seconds.
pub fn clock(value: &str) -> Option<f64> {
    value.split(':').try_fold(0.0, |total, part| Some(total * 60.0 + part.trim().parse::<f64>().ok()?))
}
impl Listing {
    pub fn new(title: impl Into<String>, tracks: Vec<Track>) -> Self {
        Self { title: title.into(), tracks, notice: None }
    }
}
