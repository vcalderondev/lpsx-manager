//! Asynchronous, bounded cover-thumbnail loading for large libraries.
//!
//! The grid only asks for the rows that are on screen. File reads and image
//! decoding happen on worker threads, so scrolling, resizing and switching
//! platforms never wait for a cover to decode. A small cache evicts
//! least-recently-used covers instead of keeping a library's whole artwork in
//! memory.

use crate::{images, library::Game};
use eframe::egui::{self, Context, TextureHandle};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

const MAX_TEXTURES: usize = 192;
const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
const THUMB_SIZE: u32 = 192;
const MAX_PENDING: usize = 256;
const WORKERS: usize = 2;

pub enum ThumbState {
    Ready(TextureHandle),
    Loading,
    Missing,
}

struct Request {
    key: String,
    path: PathBuf,
    aspect: f32,
    fit: Option<[u32; 2]>,
}

pub struct ThumbCache {
    textures: HashMap<String, Option<TextureHandle>>,
    order: VecDeque<String>,
    pending: HashSet<String>,
    sender: mpsc::Sender<Request>,
    receiver: mpsc::Receiver<(String, Option<egui::ColorImage>)>,
}

impl ThumbCache {
    pub fn new(ctx: &Context) -> Self {
        let (sender, request_receiver) = mpsc::channel::<Request>();
        let (result_sender, receiver) = mpsc::channel::<(String, Option<egui::ColorImage>)>();
        let request_receiver = Arc::new(Mutex::new(request_receiver));
        for _ in 0..WORKERS {
            let request_receiver = request_receiver.clone();
            let result_sender = result_sender.clone();
            let ctx = ctx.clone();
            thread::spawn(move || {
                loop {
                    let request = {
                        let Ok(receiver) = request_receiver.lock() else {
                            break;
                        };
                        let Ok(request) = receiver.recv() else {
                            break;
                        };
                        request
                    };
                    let image = load_thumbnail(&request.path, request.aspect, request.fit);
                    if result_sender.send((request.key, image)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Self {
            textures: HashMap::new(),
            order: VecDeque::new(),
            pending: HashSet::new(),
            sender,
            receiver,
        }
    }

    pub fn poll(&mut self, ctx: &Context) {
        while let Ok((key, image)) = self.receiver.try_recv() {
            if !self.pending.remove(&key) {
                continue;
            }
            let texture = image.map(|image| {
                ctx.load_texture(format!("thumb:{key}"), image, egui::TextureOptions::LINEAR)
            });
            self.insert(&key, texture);
        }
    }

    pub fn clear(&mut self) {
        self.textures.clear();
        self.order.clear();
        self.pending.clear();
    }

    pub fn get(&mut self, game: &Game, aspect: f32) -> ThumbState {
        let Some(cover) = &game.cover else {
            self.insert(&game.key, None);
            return ThumbState::Missing;
        };
        self.request(game.key.clone(), cover.clone(), aspect, None)
    }

    /// Load a preview that fits inside `max_size`, preserving the artwork's own
    /// proportions. Used by the editor's Artwork tab for backgrounds, media art
    /// and logos.
    pub fn preview(&mut self, key: &str, path: &Path, max_size: [u32; 2]) -> ThumbState {
        self.request(key.to_owned(), path.to_path_buf(), 1.0, Some(max_size))
    }

    fn request(
        &mut self,
        key: String,
        path: PathBuf,
        aspect: f32,
        fit: Option<[u32; 2]>,
    ) -> ThumbState {
        if let Some(cached) = self.textures.get(&key) {
            let state = match cached {
                Some(texture) => ThumbState::Ready(texture.clone()),
                None => ThumbState::Missing,
            };
            self.touch(&key);
            return state;
        }
        if self.pending.contains(&key) || self.pending.len() >= MAX_PENDING {
            return ThumbState::Loading;
        }
        if self
            .sender
            .send(Request {
                key: key.clone(),
                path,
                aspect,
                fit,
            })
            .is_err()
        {
            self.insert(&key, None);
            return ThumbState::Missing;
        }
        self.pending.insert(key);
        ThumbState::Loading
    }

    fn insert(&mut self, key: &str, texture: Option<TextureHandle>) {
        self.textures.insert(key.to_owned(), texture);
        self.touch(key);
        while self.textures.len() > MAX_TEXTURES {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            self.textures.remove(&old);
        }
    }

    fn touch(&mut self, key: &str) {
        if let Some(position) = self.order.iter().position(|entry| entry == key) {
            self.order.remove(position);
        }
        self.order.push_back(key.to_owned());
    }
}

fn load_thumbnail(path: &PathBuf, aspect: f32, fit: Option<[u32; 2]>) -> Option<egui::ColorImage> {
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return None;
    }
    let image = images::decode(&bytes).ok()?;
    let image = match fit {
        Some([width, height]) => image
            .resize(
                width.max(1),
                height.max(1),
                image::imageops::FilterType::Triangle,
            )
            .to_rgba8(),
        None => {
            let height = (THUMB_SIZE as f32 / aspect.clamp(0.55, 1.5)).round() as u32;
            image
                .resize_to_fill(
                    THUMB_SIZE,
                    height.max(1),
                    image::imageops::FilterType::Triangle,
                )
                .to_rgba8()
        }
    };
    let size = [image.width() as usize, image.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(
        size,
        image.as_raw(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Layout, Metadata};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    fn game(root: &Path, key: &str, cover: PathBuf) -> Game {
        Game {
            key: key.into(),
            system: "psx".into(),
            metadata: Metadata {
                title: key.into(),
                ..Metadata::default()
            },
            cover: Some(cover),
            cover_target: None,
            background: None,
            media_art: None,
            logo: None,
            dir: "games/psx".into(),
            ini: root.join("Game.ini"),
            has_ini: true,
            description: root.join("description.txt"),
            content: Vec::new(),
            discs: Vec::new(),
            folder: None,
            stem: Some(key.into()),
            exec: None,
            serial: String::new(),
            missing_content: false,
            native: false,
            layout: Layout::PlayStation,
        }
    }

    #[test]
    fn loads_covers_asynchronously_and_returns_them_after_polling() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let cover = root.join("cover.png");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))
            .save(&cover)
            .unwrap();
        let ctx = egui::Context::default();
        let first = game(root, "a", cover.clone());
        let second = game(root, "b", cover);
        let mut cache = ThumbCache::new(&ctx);
        assert!(matches!(cache.get(&first, 1.0), ThumbState::Loading));
        assert!(matches!(cache.get(&second, 1.0), ThumbState::Loading));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            cache.poll(&ctx);
            if matches!(cache.get(&first, 1.0), ThumbState::Ready(_))
                && matches!(cache.get(&second, 1.0), ThumbState::Ready(_))
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "thumbnail workers did not finish"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn fits_art_previews_without_cropping() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("background.png");
        image::RgbaImage::from_pixel(8, 2, image::Rgba([100, 150, 200, 255]))
            .save(&path)
            .unwrap();
        let ctx = egui::Context::default();
        let mut cache = ThumbCache::new(&ctx);
        assert!(matches!(
            cache.preview("art:background", &path, [4, 4]),
            ThumbState::Loading
        ));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            cache.poll(&ctx);
            if let ThumbState::Ready(texture) = cache.preview("art:background", &path, [4, 4]) {
                let size = texture.size_vec2();
                assert!((size.x - 4.0).abs() < 0.01);
                assert!((size.y - 1.0).abs() < 0.01);
                break;
            }
            assert!(Instant::now() < deadline, "preview worker did not finish");
            thread::sleep(Duration::from_millis(10));
        }
    }
}
