//! What the app is doing, step by step, for whoever wants to watch. Kept only
//! in memory, with links shortened to their site, so it can be shared safely.
use std::{
    cell::RefCell,
    collections::VecDeque,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use chrono::{DateTime, Local};
use eframe::egui::Context;

use crate::util::{Result, lock};

#[derive(Clone)]
pub struct Step {
    pub at: DateTime<Local>,
    /// The song or link it is for.
    pub about: Arc<str>,
    pub text: String,
    pub problem: bool,
}
const MOST: usize = 2000;
static STEPS: Mutex<VecDeque<Step>> = Mutex::new(VecDeque::new());
static WINDOW: OnceLock<Context> = OnceLock::new();
thread_local! {
    static ABOUT: RefCell<Arc<str>> = RefCell::new("".into());
}

/// The window to redraw when something is added.
pub fn show_in(ctx: &Context) {
    let _ = WINDOW.set(ctx.clone());
}
pub fn about() -> Arc<str> {
    ABOUT.with_borrow(Arc::clone)
}
/// Whatever `work` says is about `name`.
pub fn during<T>(name: impl Into<Arc<str>>, work: impl FnOnce() -> T) -> T {
    let before = ABOUT.replace(name.into());
    let done = work();
    ABOUT.set(before);
    done
}
pub fn say(text: impl AsRef<str>) {
    add(text.as_ref(), false);
}
pub fn problem(text: impl AsRef<str>) {
    add(text.as_ref(), true);
}
/// Says how it went, if it went wrong, and passes it on.
pub fn check<T>(result: Result<T>) -> Result<T> {
    result.inspect_err(|error| {
        if error.kind == crate::util::Kind::Cancelled { say("Stopped") } else { problem(&error.message) }
    })
}
fn add(text: &str, problem: bool) {
    let step = Step { at: Local::now(), about: about(), text: without_links(text), problem };
    let mut steps = lock(&STEPS);
    if steps.len() == MOST {
        steps.pop_front();
    }
    steps.push_back(step);
    drop(steps);
    if let Some(ctx) = WINDOW.get() {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}
pub fn count() -> usize {
    lock(&STEPS).len()
}
pub fn some(range: std::ops::Range<usize>) -> Vec<Step> {
    lock(&STEPS).iter().skip(range.start).take(range.len()).cloned().collect()
}
pub fn clear() {
    lock(&STEPS).clear();
}
pub fn as_text() -> String {
    let line = |step: &Step| {
        let about = if step.about.is_empty() { String::new() } else { format!("{}: ", step.about) };
        format!("{} {about}{}\n", step.at.format("%H:%M:%S"), step.text)
    };
    lock(&STEPS).iter().map(line).collect()
}
/// Links can carry keys that open private music.
fn without_links(text: &str) -> String {
    let word = |word: &str| match word.split_once("://") {
        Some((_, rest)) => rest.split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("").into(),
        None => word.to_string(),
    };
    text.split_whitespace().map(word).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn links_are_shortened_to_their_site() {
        assert_eq!(
            without_links("[youtube] Extracting URL: https://me:pw@music.youtube.com/watch?v=abc&key=secret"),
            "[youtube] Extracting URL: music.youtube.com"
        );
        assert_eq!(without_links("Saved Song (Live).mp3"), "Saved Song (Live).mp3");
    }
    #[test]
    fn steps_keep_their_song_across_threads() {
        during("A song", || {
            crate::util::parallel(&[1, 2], 2, |_, number| say(format!("step {number}")));
        });
        assert_eq!(about().as_ref(), "");
        let mine = lock(&STEPS).iter().filter(|step| step.about.as_ref() == "A song").count();
        assert_eq!(mine, 2);
    }
}
