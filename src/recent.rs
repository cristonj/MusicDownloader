//! Everything saved so far, kept between sessions. Each finished download adds
//! one line to a file, so a crash can lose at most the one being written.
use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use chrono::{DateTime, Local, NaiveDate};
use serde::{Deserialize, Serialize};

use crate::{
    model::{Track, extension_for, safe_filename},
    util::{Result, write_whole},
};

#[derive(Serialize, Deserialize)]
struct Line {
    saved: DateTime<Local>,
    path: PathBuf,
    track: Track,
}
pub struct Saved {
    pub day: NaiveDate,
    line: Line,
    /// Asked once per visit, since a folder can be on a slow drive.
    found: Option<bool>,
}
impl Saved {
    fn new(line: Line) -> Self {
        Self { day: line.saved.date_naive(), line, found: None }
    }
    pub fn found(&mut self) -> bool {
        *self.found.get_or_insert_with(|| self.line.path.is_file())
    }
    pub fn track(&self) -> &Track {
        &self.line.track
    }
    /// Plays the finished file.
    pub fn playing(&self) -> Track {
        let extension = extension_for(&self.line.path.to_string_lossy());
        Track { file: Some(self.line.path.clone()), extension, search: None, ..self.line.track.clone() }
    }
    pub fn path(&self) -> &Path {
        &self.line.path
    }
    /// The same upload, ready to download once more.
    pub fn again(&self) -> Option<Track> {
        let again =
            Track { id: Track::new("", "", self.line.track.provider).id, selected: true, ..self.line.track.clone() };
        again.playable().then_some(again)
    }
}
/// What makes two listings the same song, however they were found.
pub fn key(track: &Track) -> String {
    format!("{}\n{}", track.title, track.artist).to_lowercase()
}
/// Two playlists can share a name, but not a link.
pub fn list_of(track: &Track) -> Option<&str> {
    track.collection.as_ref()?;
    track.collection_url.as_deref().or(track.collection.as_deref())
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
    /// The last line was never finished, so the next can't follow straight on.
    cut_off: bool,
    /// Oldest first, as in the file.
    pub saved: Vec<Saved>,
    /// Where each song is in it.
    places: HashMap<String, Vec<usize>>,
    pub find: String,
    /// Whether clearing it all was asked for once already.
    pub clearing: bool,
    rows: Vec<Row>,
    shown_for: Option<String>,
    opened: Vec<(NaiveDate, String)>,
}
impl Recent {
    pub fn load(file: PathBuf) -> Self {
        let text = String::from_utf8_lossy(&fs::read(&file).unwrap_or_default()).into_owned();
        let lines = text.lines().filter_map(|line| serde_json::from_str(line).ok());
        let saved: Vec<Saved> = lines.map(Saved::new).collect();
        let mut recent = Self {
            file,
            cut_off: !text.is_empty() && !text.ends_with('\n'),
            saved,
            places: HashMap::new(),
            find: String::new(),
            clearing: false,
            rows: Vec::new(),
            shown_for: None,
            opened: Vec::new(),
        };
        recent.index();
        recent
    }
    fn index(&mut self) {
        self.places.clear();
        for (index, saved) in self.saved.iter().enumerate() {
            self.places.entry(key(saved.track())).or_default().push(index);
        }
    }
    pub fn add(&mut self, track: &Track, path: &Path) -> Result<()> {
        let line = Line { saved: Local::now(), path: path.into(), track: track.clone() };
        let json = serde_json::to_string(&line).unwrap_or_default();
        self.places.entry(key(track)).or_default().push(self.saved.len());
        self.saved.push(Saved::new(line));
        self.shown_for = None;
        let mut file = OpenOptions::new().create(true).append(true).open(&self.file)?;
        let start = if self.cut_off { "\n" } else { "" };
        // Until this one is known to be whole.
        self.cut_off = true;
        file.write_all(format!("{start}{json}\n").as_bytes())?;
        self.cut_off = false;
        Ok(())
    }
    /// Whether this song is still where an earlier download put it.
    pub fn has(&mut self, track: &Track) -> bool {
        // Another recording of a song rarely lasts as long.
        let same_length = |saved: &Saved| match (saved.line.track.duration, track.duration) {
            (Some(a), Some(b)) => (a - b).abs() <= 5.0,
            _ => true,
        };
        let places = self.places.get(&key(track)).map_or(&[][..], Vec::as_slice);
        places.iter().rev().any(|&index| {
            let saved = &mut self.saved[index];
            same_length(saved) && saved.found()
        })
    }
    /// Writes a playlist of everything saved from one playlist or album, in its
    /// own order, beside the files.
    pub fn write_playlist(&mut self, list: &str, folder: &Path) -> Result<()> {
        let mut songs: Vec<(Option<u32>, String)> = Vec::new();
        let (mut names, mut numbers) = (HashSet::new(), HashSet::new());
        let mut title = None;
        for saved in self.saved.iter_mut().rev() {
            if list_of(saved.track()) != Some(list) || saved.path().parent() != Some(folder) || !saved.found() {
                continue;
            }
            let Some(name) = saved.path().file_name().map(|name| name.to_string_lossy().into_owned()) else { continue };
            let track = saved.track();
            title = title.or_else(|| track.collection.clone());
            // The newest copy of each place in the list.
            if names.insert(name.clone()) && track.number.is_none_or(|number| numbers.insert(number)) {
                songs.push((track.number, name));
            }
        }
        let Some(title) = title else { return Ok(()) };
        songs.sort();
        // Says whose file it is, so no other playlist is ever replaced.
        let mark = format!("#EXTM3U\n#MusicDownloader {list}\n");
        let title = safe_filename(&title);
        let file = (1..)
            .map(|copy| if copy == 1 { format!("{title}.m3u8") } else { format!("{title} ({copy}).m3u8") })
            .map(|name| folder.join(name))
            .find(|file| !file.exists() || fs::read_to_string(file).is_ok_and(|text| text.starts_with(&mark)));
        let songs: String = songs
            .into_iter()
            .map(|(_, name)| if name.starts_with('#') { format!("./{name}\n") } else { name + "\n" })
            .collect();
        write_whole(&file.unwrap_or_default(), (mark + &songs).as_bytes())
    }
    /// Forgets one entry, or all of them. The files stay.
    pub fn forget(&mut self, index: Option<usize>) -> Result<()> {
        match index {
            Some(index) => {
                let (day, track) = (self.saved[index].day, self.saved[index].track().clone());
                let mut at = 0;
                self.saved.retain(|saved| {
                    at += 1;
                    // With the older copies its row in a playlist stood for.
                    let copy = list_of(&track).is_some()
                        && (saved.day, list_of(saved.track())) == (day, list_of(&track))
                        && key(saved.track()) == key(&track);
                    at - 1 != index && !copy
                });
            }
            None => self.saved.clear(),
        }
        self.clearing = false;
        self.index();
        self.shown_for = None;
        self.cut_off = false;
        let lines = self.saved.iter().filter_map(|saved| serde_json::to_string(&saved.line).ok());
        write_whole(&self.file, lines.map(|line| line + "\n").collect::<String>().as_bytes())
    }
    /// Looks at the disk again, for files moved while another view was open.
    pub fn refresh(&mut self) {
        self.saved.iter_mut().for_each(|saved| saved.found = None);
        self.clearing = false;
    }
    pub fn toggle(&mut self, newest: usize) {
        let saved = &self.saved[newest];
        let key = (saved.day, list_of(saved.track()).unwrap_or_default().to_string());
        match self.opened.iter().position(|opened| *opened == key) {
            Some(at) => drop(self.opened.remove(at)),
            None => self.opened.push(key),
        }
        self.shown_for = None;
    }
    /// Worked out again only when the list or the search changes. Lent out while
    /// they are drawn, and given back with `put_rows`.
    pub fn take_rows(&mut self) -> Vec<Row> {
        if self.shown_for.as_ref() != Some(&self.find) {
            self.rows = self.arrange();
            self.shown_for = Some(self.find.clone());
        }
        std::mem::take(&mut self.rows)
    }
    pub fn put_rows(&mut self, rows: Vec<Row>) {
        self.rows = rows;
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
            if let Some(list) = list_of(saved.track()) {
                groups.entry((saved.day, list)).or_default().push(index);
            }
        }
        let mut day = None;
        for index in order {
            let saved = &self.saved[index];
            if day.replace(saved.day) != Some(saved.day) {
                rows.push(Row::Day(saved.day));
            }
            let Some(list) = list_of(saved.track()) else {
                rows.push(Row::Track { index, inside: false });
                continue;
            };
            // Shown whole where its newest track is; later ones are in it.
            let Some(mut tracks) = groups.remove(&(saved.day, list)) else { continue };
            // Newest first here, so a song saved twice shows as its latest copy.
            let mut seen = HashSet::new();
            tracks.retain(|&index| seen.insert(key(self.saved[index].track())));
            tracks.sort_by_key(|&index| self.saved[index].line.track.number.unwrap_or(u32::MAX));
            let open = self.opened.iter().any(|(day, name)| *day == saved.day && name == list);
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
        Recent::load(file.clone()).add(&track("One", None), &song).unwrap();
        fs::OpenOptions::new().append(true).open(&file).unwrap().write_all(b"{\"cut off").unwrap();
        Recent::load(file.clone()).add(&track("Two", None), Path::new("gone.mp3")).unwrap();
        let mut recent = Recent::load(file.clone());
        assert_eq!(recent.saved.iter().map(|x| x.track().title.as_str()).collect::<Vec<_>>(), ["One", "Two"]);
        assert!(recent.saved[0].found() && !recent.saved[1].found());
        assert!(recent.saved[1].again().unwrap().playable());
        recent.forget(Some(0)).unwrap();
        assert_eq!(Recent::load(file).saved.len(), 1);
    }
    #[test]
    fn a_playlist_file_keeps_the_playlists_order() {
        let folder = tempfile::tempdir().unwrap();
        let mut recent = Recent::load(folder.path().join("recent.jsonl"));
        for (title, number) in [("B", 2), ("A", 1), ("Gone", 3), ("#1", 4)] {
            let path = folder.path().join(format!("{title}.mp3"));
            if title != "Gone" {
                fs::write(&path, "audio").unwrap();
            }
            recent.add(&Track { number: Some(number), ..track(title, Some("Mix")) }, &path).unwrap();
        }
        // Someone's own playlist of that name stays as it is.
        fs::write(folder.path().join("Mix.m3u8"), "mine").unwrap();
        for _ in 0..2 {
            recent.write_playlist("Mix", folder.path()).unwrap();
        }
        let read = |name: &str| fs::read_to_string(folder.path().join(name)).unwrap();
        assert_eq!(read("Mix.m3u8"), "mine");
        assert_eq!(read("Mix (2).m3u8"), "#EXTM3U\n#MusicDownloader Mix\nA.mp3\nB.mp3\n./#1.mp3\n");
        assert!(!folder.path().join("Mix (3).m3u8").exists());
        assert!(recent.has(&track("a", None)) && !recent.has(&track("Gone", None)));
    }
    #[test]
    fn playlists_are_one_row_until_opened_or_searched() {
        let folder = tempfile::tempdir().unwrap();
        let mut recent = Recent::load(folder.path().join("recent.jsonl"));
        for (title, collection) in [("A", Some("Mix")), ("Single", None), ("B", Some("Mix")), ("A", Some("Mix"))] {
            recent.add(&track(title, collection), Path::new("x.mp3")).unwrap();
        }
        let day = recent.saved[0].day;
        let group = |open| Row::Group { newest: 3, count: 2, open };
        let single = Row::Track { index: 1, inside: false };
        assert_eq!(recent.take_rows(), [Row::Day(day), group(false), single]);
        recent.toggle(3);
        let inside = |index| Row::Track { index, inside: true };
        assert_eq!(recent.take_rows(), [Row::Day(day), group(true), inside(3), inside(2), single]);
        recent.find = "mix a".into();
        assert_eq!(recent.take_rows().last(), Some(&Row::Track { index: 0, inside: false }));
        // Removing it takes the copy it hid, too.
        recent.forget(Some(3)).unwrap();
        assert_eq!(recent.saved.iter().map(|saved| saved.track().title.as_str()).collect::<Vec<_>>(), ["Single", "B"]);
    }
}
