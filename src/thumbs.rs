//! Bounded, lazy cover-thumbnail loading for large libraries.
//!
//! The grid only asks for the rows that are on screen. Each frame also has a
//! small decoding budget so a fast scroll cannot block the interface, and the
//! cache evicts least-recently-used covers instead of keeping a library's whole
//! artwork in memory.

use crate::{
    images,
    library::{Game, Library},
};
use eframe::egui::{self, Context, TextureHandle};
use std::collections::{HashMap, VecDeque};

const MAX_TEXTURES: usize = 192;
const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
const THUMB_SIZE: u32 = 192;

pub enum ThumbState {
    Ready(TextureHandle),
    Loading,
    Missing,
}

pub struct ThumbCache {
    textures: HashMap<String, Option<TextureHandle>>,
    order: VecDeque<String>,
    budget: u32,
}

impl ThumbCache {
    pub fn new() -> Self {
        Self {
            textures: HashMap::new(),
            order: VecDeque::new(),
            budget: 0,
        }
    }

    pub fn begin_frame(&mut self, budget: u32) {
        self.budget = budget;
    }

    pub fn clear(&mut self) {
        self.textures.clear();
        self.order.clear();
    }

    pub fn get(&mut self, ctx: &Context, library: &Library, game: &Game) -> ThumbState {
        if let Some(cached) = self.textures.get(&game.key) {
            let state = match cached {
                Some(texture) => ThumbState::Ready(texture.clone()),
                None => ThumbState::Missing,
            };
            self.touch(&game.key);
            return state;
        }
        let Some(cover) = &game.cover else {
            self.insert(&game.key, None);
            return ThumbState::Missing;
        };
        if self.budget == 0 {
            return ThumbState::Loading;
        }
        self.budget -= 1;
        let texture = cover
            .strip_prefix(&library.root)
            .ok()
            .and_then(|relative| library.read_file_limited(relative, MAX_IMAGE_BYTES).ok())
            .and_then(|bytes| images::decode(&bytes).ok())
            .map(|image| {
                let image = image.thumbnail(THUMB_SIZE, THUMB_SIZE).to_rgba8();
                let size = [image.width() as usize, image.height() as usize];
                ctx.load_texture(
                    format!("thumb:{}", game.key),
                    egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
                    egui::TextureOptions::LINEAR,
                )
            });
        let state = match &texture {
            Some(texture) => ThumbState::Ready(texture.clone()),
            None => ThumbState::Missing,
        };
        self.insert(&game.key, texture);
        state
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Layout, Metadata};
    use std::path::{Path, PathBuf};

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
    fn loads_only_visible_covers_within_the_frame_budget() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let cover = root.join("cover.png");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))
            .save(&cover)
            .unwrap();
        let library = Library {
            root: root.to_path_buf(),
            systems: Vec::new(),
            version: None,
            has_lpsx: true,
            has_eris: false,
        };
        let ctx = egui::Context::default();
        let first = game(root, "a", cover.clone());
        let second = game(root, "b", cover);
        let mut cache = ThumbCache::new();
        cache.begin_frame(1);
        assert!(matches!(
            cache.get(&ctx, &library, &first),
            ThumbState::Ready(_)
        ));
        assert!(matches!(
            cache.get(&ctx, &library, &second),
            ThumbState::Loading
        ));
        cache.begin_frame(1);
        assert!(matches!(
            cache.get(&ctx, &library, &second),
            ThumbState::Ready(_)
        ));
        cache.begin_frame(0);
        assert!(matches!(
            cache.get(&ctx, &library, &first),
            ThumbState::Ready(_)
        ));
    }
}
