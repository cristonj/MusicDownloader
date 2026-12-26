//! Cover art, fetched as rows come into view and kept only at row size.
use std::{
    collections::HashMap,
    fs,
    io::Cursor,
    path::Path,
    sync::{Arc, Condvar, Mutex},
    thread,
    time::Duration,
};

use image::{DynamicImage, ImageFormat, imageops::FilterType};

use eframe::egui::{self, ColorImage, Context, TextureHandle, TextureOptions};

use crate::util::{http_get, lock};

/// Physical pixels: twice the drawn size, for high-density screens.
const SIZE: u32 = 80;
const KEPT: usize = 400;
enum Art {
    Loading,
    Missing,
    Ready(TextureHandle),
}
struct Entry {
    art: Art,
    seen: u64,
}
#[derive(Default)]
struct Queue {
    wanted: Mutex<Vec<String>>,
    wake: Condvar,
    done: Mutex<Vec<(String, Option<TextureHandle>)>>,
}
pub struct ArtCache {
    entries: HashMap<String, Entry>,
    queue: Arc<Queue>,
    frame: u64,
}
impl ArtCache {
    pub fn new(ctx: &Context) -> Self {
        let queue = Arc::new(Queue::default());
        for _ in 0..4 {
            let (queue, ctx) = (queue.clone(), ctx.clone());
            thread::spawn(move || {
                loop {
                    let url = {
                        let mut wanted = lock(&queue.wanted);
                        loop {
                            // Newest first: those rows are the ones on screen.
                            if let Some(url) = wanted.pop() {
                                break url;
                            }
                            wanted = queue.wake.wait(wanted).unwrap_or_else(|poisoned| poisoned.into_inner());
                        }
                    };
                    let art = load(&url).map(|image| ctx.load_texture(&url, image, TextureOptions::LINEAR));
                    lock(&queue.done).push((url, art));
                    ctx.request_repaint();
                }
            });
        }
        Self { entries: HashMap::new(), queue, frame: 0 }
    }
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        for (url, art) in lock(&self.queue.done).drain(..) {
            if let Some(entry) = self.entries.get_mut(&url) {
                entry.art = art.map_or(Art::Missing, Art::Ready);
            }
        }
        if self.entries.len() > KEPT * 2 {
            let mut seen: Vec<u64> = self.entries.values().map(|entry| entry.seen).collect();
            seen.sort_unstable_by(|a, b| b.cmp(a));
            let oldest = seen[KEPT];
            self.entries.retain(|_, entry| entry.seen > oldest);
        }
    }
    pub fn get(&mut self, url: &str) -> Option<egui::TextureId> {
        if let Some(entry) = self.entries.get_mut(url) {
            entry.seen = self.frame;
            return if let Art::Ready(texture) = &entry.art { Some(texture.id()) } else { None };
        }
        self.entries.insert(url.into(), Entry { art: Art::Loading, seen: self.frame });
        let mut wanted = lock(&self.queue.wanted);
        wanted.push(url.into());
        // Rows flung past are asked for again if they come back.
        if wanted.len() > 60 {
            for dropped in wanted.drain(..20) {
                self.entries.remove(&dropped);
            }
        }
        self.queue.wake.notify_one();
        None
    }
}
fn fetch(url: &str) -> Option<DynamicImage> {
    let response = http_get(url, &[], Some(Duration::from_secs(15))).ok()?;
    let bytes = response.into_body().into_with_config().limit(4 * 1024 * 1024).read_to_vec().ok()?;
    image::load_from_memory(&bytes).ok()
}
/// The same picture at the size worth keeping, on services that name sizes in
/// the address. The list itself only needs small ones.
fn large(url: &str) -> String {
    url.replace("/300x300bb.jpg", "/1200x1200bb.jpg")
        .replace("/mqdefault.jpg", "/maxresdefault.jpg")
        .replace("-large.jpg", "-t500x500.jpg")
        .replace("/ab67616d00001e02", "/ab67616d0000b273")
}
/// Saves a square cover to put inside a music file.
pub fn save_cover(url: &str, path: &Path) -> Option<()> {
    // An album's songs share one, and are saved soon after each other.
    static RECENT: Mutex<Vec<(String, Arc<Vec<u8>>)>> = Mutex::new(Vec::new());
    let known = lock(&RECENT).iter().find(|(known, _)| known == url).map(|(_, bytes)| bytes.clone());
    let bytes = match known {
        Some(bytes) => bytes,
        None => {
            let image = fetch(&large(url)).or_else(|| fetch(url))?;
            let side = image.width().min(image.height());
            let square = image.crop_imm((image.width() - side) / 2, (image.height() - side) / 2, side, side);
            let mut bytes = Cursor::new(Vec::new());
            square.to_rgb8().write_to(&mut bytes, ImageFormat::Jpeg).ok()?;
            let bytes = Arc::new(bytes.into_inner());
            let mut recent = lock(&RECENT);
            recent.truncate(7);
            recent.insert(0, (url.into(), bytes.clone()));
            bytes
        }
    };
    fs::write(path, &*bytes).ok()
}
fn load(url: &str) -> Option<ColorImage> {
    let image = fetch(url)?.resize_to_fill(SIZE, SIZE, FilterType::Triangle);
    Some(ColorImage::from_rgba_unmultiplied([SIZE as usize; 2], image.to_rgba8().as_raw()))
}
