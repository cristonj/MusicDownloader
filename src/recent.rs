//! Everything saved so far, kept between sessions. Each finished download adds
//! one line to a file, so a crash can lose at most the one being written.
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use chrono::{DateTime, Local, NaiveDate};
use serde::{Deserialize, Serialize};

use crate::model::{Track, safe_filename};

const KEPT: usize = 5000;

#[derive(Serialize, Deserialize)]
struct Line {
    saved: DateTime<Local>,
    path: PathBuf,
    track: Track,
}
pub struct Saved {
    pub day: NaiveDate,
    line: Line,
    /// Plays the finished file.
    pub track: Track,
    /// Asked once per visit, since a folder can be on a slow drive.
    found: Option<bool>,
}
impl Saved {
    fn new(line: Line) -> Self {
        let mut track = Track { file: Some(line.path.clone()), ..line.track.clone() };
        track.search = None;
        Self { day: line.saved.date_naive(), line, track, found: None }
    }
    pub fn found(&mut self) -> bool {
        *self.found.get_or_insert_with(|| self.line.path.is_file())
    }
    pub fn path(&self) -> &Path {
        &self.line.path
    }
    /// The same upload, ready to download once more.
    pub fn again(&self) -> Option<Track> {
        let again = Track { id: Track::new("", "", self.track.provider).id, selected: true, ..self.line.track.clone() };
        again.playable().then_some(again)
    }
}
/// What makes two listings the same song, however they were found.
pub fn key(track: &Track) -> String {
    format!("{}\n{}", track.title, track.artist).to_lowercase()
}
/// The list as shown: days, the playlists in them, and single tracks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Row {
    Day(NaiveDate),
    /// A playlist or album, by its newest track, and how many were saved.
    Group {
        newest: usize,
        count: usize,
        open: bool,
    },
    Track {
        index: usize,
        inside: bool,
    },
}
pub struct Recent {
    file: PathBuf,
    /// Oldest first, as in the file.
    pub saved: Vec<Saved>,
    pub find: String,
    rows: Vec<Row>,
    shown_for: Option<String>,
    opened: Vec<(NaiveDate, String)>,
}
impl Recent {
    pub fn load(file: PathBuf) -> Self {
        let text = fs::read_to_string(&file).unwrap_or_default();
        let lines = text.lines().filter_map(|line| serde_json::from_str(line).ok());
        let mut saved: Vec<Saved> = lines.map(Saved::new).collect();
        let mut recent = Self {
            file,
            saved: Vec::new(),
            find: String::new(),
            rows: Vec::new(),
            shown_for: None,
            opened: Vec::new(),
        };
        if saved.len() > KEPT {
            recent.saved = saved.split_off(saved.len() - KEPT);
            recent.write();
        } else {
            recent.saved = saved;
        }
        recent
    }
    pub fn add(&mut self, track: &Track, path: &Path) {
        let line = Line { saved: Local::now(), path: path.into(), track: track.clone() };
        if let (Ok(json), Ok(mut file)) =
            (serde_json::to_string(&line), OpenOptions::new().create(true).append(true).open(&self.file))
        {
            let _ = writeln!(file, "{json}");
        }
        self.saved.push(Saved::new(line));
        self.shown_for = None;
    }
    /// Whether this song is still where an earlier download put it.
    pub fn has(&mut self, track: &Track) -> bool {
        let key = key(track);
        self.saved.iter_mut().rev().filter(|saved| self::key(&saved.track) == key).any(Saved::found)
    }
    /// Writes a playlist of everything saved from one playlist or album, in its
    /// own order, beside the files.
    pub fn write_playlist(&mut self, collection: &str, folder: &Path) {
        let mut songs: Vec<(Option<u32>, String)> = Vec::new();
        for saved in self.saved.iter_mut().rev() {
            let theirs =
                saved.line.track.collection.as_deref() == Some(collection) && saved.line.path.parent() == Some(folder);
            let Some(name) = saved.line.path.file_name().filter(|_| theirs) else { continue };
            let name = name.to_string_lossy().into_owned();
            let number = saved.line.track.number;
            // The newest copy of each place in the list.
            if !songs.iter().any(|song| song.1 == name || (number.is_some() && song.0 == number)) && saved.found() {
                songs.push((number, name));
            }
        }
        songs.sort();
        let list: String = songs.into_iter().map(|(_, name)| name + "\n").collect();
        let _ = fs::write(folder.join(format!("{}.m3u8", safe_filename(collection))), format!("#EXTM3U\n{list}"));
    }
    fn write(&self) {
        let lines: Vec<String> =
            self.saved.iter().filter_map(|saved| serde_json::to_string(&saved.line).ok()).collect();
        let _ = fs::write(&self.file, lines.join("\n") + "\n");
    }
    /// Forgets one entry, or all of them. The files stay.
    pub fn forget(&mut self, index: Option<usize>) {
        match index {
            Some(index) => drop(self.saved.remove(index)),
            None => self.saved.clear(),
        }
        self.write();
        self.shown_for = None;
    }
    /// Looks at the disk again, for files moved while another view was open.
    pub fn refresh(&mut self) {
        self.saved.iter_mut().for_each(|saved| saved.found = None);
    }
    pub fn toggle(&mut self, newest: usize) {
        let saved = &self.saved[newest];
        let key = (saved.day, saved.line.track.collection.clone().unwrap_or_default());
        match self.opened.iter().position(|opened| *opened == key) {
            Some(at) => drop(self.opened.remove(at)),
            None => self.opened.push(key),
        }
        self.shown_for = None;
    }
    /// Worked out again only when the list or the search changes.
    pub fn rows(&mut self) -> &[Row] {
        if self.shown_for.as_ref() != Some(&self.find) {
            self.rows = self.arrange();
            self.shown_for = Some(self.find.clone());
        }
        &self.rows
    }
    fn arrange(&self) -> Vec<Row> {
        let find = self.find.to_lowercase();
        let wanted: Vec<&str> = find.split_whitespace().collect();
        let matches = |line: &Line| {
            let text = format!(
                "{} {} {}",
                line.track.title,
                line.track.artist,
                line.track.collection.as_deref().unwrap_or("")
            )
            .to_lowercase();
            wanted.iter().all(|word| text.contains(word))
        };
        let newest_first =
            (0..self.saved.len()).rev().filter(|index| wanted.is_empty() || matches(&self.saved[*index].line));
        let mut rows = Vec::new();
        if !wanted.is_empty() {
            let mut day = None;
            for index in newest_first {
                if day.replace(self.saved[index].day) != Some(self.saved[index].day) {
                    rows.push(Row::Day(self.saved[index].day));
                }
                rows.push(Row::Track { index, inside: false });
            }
            return rows;
        }
        let mut groups: HashMap<(NaiveDate, &str), Vec<usize>> = HashMap::new();
        let order: Vec<usize> = newest_first.collect();
        for &index in &order {
            let saved = &self.saved[index];
            if let Some(collection) = &saved.line.track.collection {
                groups.entry((saved.day, collection)).or_default().push(index);
            }
        }
        let mut day = None;
        for index in order {
            let saved = &self.saved[index];
            if day.replace(saved.day) != Some(saved.day) {
                rows.push(Row::Day(saved.day));
            }
            let Some(collection) = &saved.line.track.collection else {
                rows.push(Row::Track { index, inside: false });
                continue;
            };
            // Shown whole where its newest track is; later ones are in it.
            let Some(mut tracks) = groups.remove(&(saved.day, collection.as_str())) else { continue };
            tracks.sort_by_key(|&index| self.saved[index].line.track.number.unwrap_or(u32::MAX));
            let open = self.opened.iter().any(|(day, name)| *day == saved.day && name == collection);
            rows.push(Row::Group { newest: index, count: tracks.len(), open });
            if open {
                rows.extend(tracks.into_iter().map(|index| Row::Track { index, inside: true }));
            }
        }
        rows
    }
}
pub fn day_label(day: NaiveDate) -> String {
    let today = Local::now().date_naive();
    match (today - day).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        2..7 => day.format("%A").to_string(),
        _ if day.format("%Y").to_string() == today.format("%Y").to_string() => day.format("%A, %B %-d").to_string(),
        _ => day.format("%B %-d, %Y").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Provider;
    fn track(title: &str, collection: Option<&str>) -> Track {
        let mut track = Track::new(title, "Artist", Provider::YouTube);
        track.collection = collection.map(String::from);
        track.source_url = Some("https://www.youtube.com/watch?v=dQw4w9WgXcQ".into());
        track
    }
    #[test]
    fn survives_a_restart_and_a_damaged_line() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("recent.jsonl");
        let song = folder.path().join("song.mp3");
        fs::write(&song, "audio").unwrap();
        Recent::load(file.clone()).add(&track("One", None), &song);
        fs::OpenOptions::new().append(true).open(&file).unwrap().write_all(b"{\"cut off\n").unwrap();
        Recent::load(file.clone()).add(&track("Two", None), Path::new("gone.mp3"));
        let mut recent = Recent::load(file.clone());
        assert_eq!(recent.saved.iter().map(|x| x.track.title.as_str()).collect::<Vec<_>>(), ["One", "Two"]);
        assert!(recent.saved[0].found() && !recent.saved[1].found());
        assert!(recent.saved[1].again().unwrap().playable());
        recent.forget(Some(0));
        assert_eq!(Recent::load(file).saved.len(), 1);
    }
    #[test]
    fn a_playlist_file_keeps_the_playlists_order() {
        let folder = tempfile::tempdir().unwrap();
        let mut recent = Recent::load(folder.path().join("recent.jsonl"));
        for (title, number) in [("B", 2), ("A", 1), ("Gone", 3)] {
            let path = folder.path().join(format!("{title}.mp3"));
            if title != "Gone" {
                fs::write(&path, "audio").unwrap();
            }
            recent.add(&Track { number: Some(number), ..track(title, Some("Mix")) }, &path);
        }
        recent.write_playlist("Mix", folder.path());
        assert_eq!(fs::read_to_string(folder.path().join("Mix.m3u8")).unwrap(), "#EXTM3U\nA.mp3\nB.mp3\n");
        assert!(recent.has(&track("a", None)) && !recent.has(&track("Gone", None)));
    }
    #[test]
    fn playlists_are_one_row_until_opened_or_searched() {
        let folder = tempfile::tempdir().unwrap();
        let mut recent = Recent::load(folder.path().join("recent.jsonl"));
        for (title, collection) in [("A", Some("Mix")), ("Single", None), ("B", Some("Mix"))] {
            recent.add(&track(title, collection), Path::new("x.mp3"));
        }
        let day = recent.saved[0].day;
        let group = |open| Row::Group { newest: 2, count: 2, open };
        let single = Row::Track { index: 1, inside: false };
        assert_eq!(recent.rows(), [Row::Day(day), group(false), single]);
        recent.toggle(2);
        let inside = |index| Row::Track { index, inside: true };
        assert_eq!(recent.rows(), [Row::Day(day), group(true), inside(2), inside(0), single]);
        recent.find = "mix a".into();
        assert_eq!(recent.rows().last(), Some(&Row::Track { index: 0, inside: false }));
    }
}
