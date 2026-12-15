use crate::{
    autofill, backup, disc_audio, health,
    images::ArtKind,
    library::{Game, Layout, Library, Metadata, System},
    migrate, music, ops, seq, services, theme, xa_audio,
};
use eframe::egui::{self, Color32, Context, RichText};
use image::{DynamicImage, ImageReader, Limits};
use std::{
    collections::HashMap,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
};

const MAX_ART_BYTES: usize = 32 * 1024 * 1024;

fn nav_item(ui: &mut egui::Ui, selected: bool, label: &str) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            theme::SURFACE_3
        } else if response.hovered() {
            theme::SURFACE_2
        } else {
            Color32::TRANSPARENT
        };
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(10), fill);
        if selected {
            ui.painter().rect_stroke(
                rect,
                egui::CornerRadius::same(10),
                egui::Stroke::new(1.0_f32, theme::LINE_STRONG),
                egui::StrokeKind::Inside,
            );
        }
        ui.painter().text(
            rect.left_center() + egui::vec2(14.0, 0.0),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::new(15.0, theme::medium()),
            if selected { theme::TEXT } else { theme::TEXT_2 },
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn page_intro(ui: &mut egui::Ui, eyebrow: &str, title: &str, description: &str) {
    ui.label(
        RichText::new(eyebrow)
            .family(theme::medium())
            .size(12.0)
            .color(theme::TEXT_3),
    );
    ui.heading(title);
    ui.label(RichText::new(description).color(theme::TEXT_2));
    ui.add_space(8.0);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Library,
    Check,
    Bulk,
    Backup,
    Migrate,
    Music,
    Updates,
}

enum Loaded {
    Library {
        library: Library,
        selected: Option<String>,
        notice: String,
    },
    Search(services::SearchResults),
    Releases(Option<services::Release>),
    VerifiedManifest(Option<services::ReleaseManifest>),
    Issues {
        library: Library,
        issues: Vec<health::Issue>,
    },
    Bulk {
        library: Library,
        outcomes: Vec<autofill::Outcome>,
    },
    Backup(String),
    MigrationPlan(migrate::Plan),
    Music(Vec<music::Row>),
}

pub struct Manager {
    view: View,
    library: Option<Arc<Library>>,
    platform: Option<String>,
    selected: Option<String>,
    draft: Metadata,
    cover: Option<egui::TextureHandle>,
    filter: String,
    search_query: String,
    matches: Option<services::SearchResults>,
    match_index: Option<usize>,
    match_fields: [bool; 7],
    release: Option<services::Release>,
    release_checked: bool,
    verified_manifest: Option<services::ReleaseManifest>,
    pending: Option<mpsc::Receiver<Result<Loaded, String>>>,
    status: String,
    error: bool,
    confirm_close: bool,
    confirm_remove: Option<Game>,
    issues: Option<Vec<health::Issue>>,
    bulk: Option<Vec<autofill::Outcome>>,
    backup_result: Option<String>,
    backup_include_games: bool,
    migration_plan: Option<migrate::Plan>,
    music_rows: Option<Vec<music::Row>>,
    thumbs: HashMap<String, Option<egui::TextureHandle>>,
}

impl Manager {
    pub fn new(ctx: &Context) -> Self {
        theme::apply(ctx);

        Self {
            view: View::Library,
            library: None,
            platform: None,
            selected: None,
            draft: Metadata::default(),
            cover: None,
            filter: String::new(),
            search_query: String::new(),
            matches: None,
            match_index: None,
            match_fields: [false; 7],
            release: None,
            release_checked: false,
            verified_manifest: None,
            pending: None,
            status: String::new(),
            error: false,
            confirm_close: false,
            confirm_remove: None,
            issues: None,
            bulk: None,
            backup_result: None,
            backup_include_games: false,
            migration_plan: None,
            music_rows: None,
            thumbs: HashMap::new(),
        }
    }

    /// Open a stick passed on the command line, useful during development.
    pub fn open_path(&mut self, ctx: &Context, path: PathBuf) {
        self.load_library(ctx, path, None);
    }

    fn selected_game(&self) -> Option<&Game> {
        let library = self.library.as_ref()?;
        let selected = self.selected.as_deref()?;
        library
            .systems
            .iter()
            .flat_map(|system| &system.games)
            .find(|game| game.key == selected)
    }

    fn dirty(&self) -> bool {
        self.selected_game()
            .is_some_and(|game| game.metadata != self.draft)
    }

    fn leave_game(&mut self) -> bool {
        if self.dirty() {
            self.set_error("Save or discard your changes before leaving this game.".into());
            return false;
        }
        true
    }

    fn set_error(&mut self, text: String) {
        self.status = text;
        self.error = true;
    }

    fn start(
        &mut self,
        ctx: &Context,
        status: &str,
        action: impl FnOnce() -> Result<Loaded, String> + Send + 'static,
    ) {
        if self.pending.is_some() {
            return;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let ctx = ctx.clone();
        self.status = status.into();
        self.error = false;
        self.pending = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(action());
            ctx.request_repaint();
        });
    }

    fn finish(&mut self, ctx: &Context) {
        let Some(rx) = &self.pending else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("The background operation stopped.".into())
            }
        };
        self.pending = None;
        match result {
            Ok(Loaded::Library {
                library,
                selected,
                notice,
            }) => {
                let keep_platform = self
                    .library
                    .as_ref()
                    .is_some_and(|old| old.root == library.root);
                if !keep_platform {
                    self.platform = None;
                    self.filter.clear();
                }
                self.library = Some(Arc::new(library));
                self.select(ctx, selected);
                self.status = notice;
                self.issues = None;
                self.bulk = None;
                self.migration_plan = None;
                self.music_rows = None;
                self.thumbs.clear();
            }
            Ok(Loaded::Search(matches)) => {
                self.match_index = if matches.results.is_empty() {
                    None
                } else {
                    Some(0)
                };
                self.status = if matches.results.is_empty() {
                    "No matches found.".into()
                } else {
                    String::new()
                };
                self.match_fields = matches
                    .results
                    .first()
                    .map(initial_fields)
                    .unwrap_or([false; 7]);
                self.matches = Some(matches);
            }
            Ok(Loaded::Releases(release)) => {
                self.release_checked = true;
                self.release = release;
                self.verified_manifest = None;
                self.status.clear();
            }
            Ok(Loaded::VerifiedManifest(manifest)) => {
                self.status = manifest
                    .as_ref()
                    .map(|m| format!("Verified {} files in the release manifest.", m.files.len()))
                    .unwrap_or_else(|| "This release has no manifest.".into());
                self.verified_manifest = manifest;
            }
            Ok(Loaded::Issues { library, issues }) => {
                self.status = health::summary(&issues);
                self.error = false;
                self.library = Some(Arc::new(library));
                self.issues = Some(issues);
            }
            Ok(Loaded::Bulk { library, outcomes }) => {
                let changed = outcomes
                    .iter()
                    .filter(|outcome| !outcome.filled.is_empty())
                    .count();
                self.status = format!(
                    "Autocomplete processed {} games; {changed} changed.",
                    outcomes.len()
                );
                self.error = false;
                self.library = Some(Arc::new(library));
                self.bulk = Some(outcomes);
            }
            Ok(Loaded::Backup(message)) => {
                self.status = message.clone();
                self.error = false;
                self.backup_result = Some(message);
            }
            Ok(Loaded::MigrationPlan(plan)) => {
                self.status = plan.summarize();
                self.error = false;
                self.migration_plan = Some(plan);
            }
            Ok(Loaded::Music(rows)) => {
                let available = rows
                    .iter()
                    .filter(|row| row.status == music::Status::Available)
                    .count();
                let on_stick = rows
                    .iter()
                    .filter(|row| row.status == music::Status::OnStick)
                    .count();
                self.status = format!("Music: {on_stick} on the stick, {available} available.",);
                self.error = false;
                self.music_rows = Some(rows);
            }
            Err(error) => self.set_error(error),
        }
    }

    fn load_library(&mut self, ctx: &Context, path: PathBuf, selected: Option<String>) {
        self.start(ctx, "Reading the USB library…", move || {
            Ok(Loaded::Library {
                library: Library::open(path)?,
                selected,
                notice: String::new(),
            })
        });
    }

    fn open_folder(&mut self, ctx: &Context) {
        if !self.leave_game() {
            return;
        }
        if let Some(folder) = rfd::FileDialog::new()
            .set_title("Choose the LPSX USB folder")
            .pick_folder()
        {
            self.load_library(ctx, folder, None);
        }
    }

    fn add_game(&mut self, ctx: &Context, system: System) {
        let paths = if system.layout == Layout::Apps {
            rfd::FileDialog::new()
                .set_title("Choose the app folder")
                .pick_folder()
                .map(|path| vec![path])
        } else {
            rfd::FileDialog::new()
                .set_title("Choose the game files")
                .pick_files()
        };
        let Some(paths) = paths.filter(|paths| !paths.is_empty()) else {
            return;
        };
        let metadata = Metadata {
            title: default_title(&system, &paths),
            ..Metadata::default()
        };
        let Some(library) = self.library.clone() else {
            return;
        };
        let root = library.root.clone();
        self.start(ctx, "Adding to the USB stick…", move || {
            match system.layout {
                Layout::Apps => {
                    ops::add_app_folder(&library, &system, &paths[0], &metadata)?;
                }
                Layout::PlayStation => {
                    ops::add_psc_game(&library, &system, &paths, &metadata)?;
                }
                Layout::Files => {
                    ops::add_files_game(&library, &system, &paths)?;
                }
            }
            Ok(Loaded::Library {
                library: Library::open(root)?,
                selected: None,
                notice: "Added. Select the new entry to edit its information.".into(),
            })
        });
    }

    fn select(&mut self, ctx: &Context, key: Option<String>) {
        self.selected = key;
        let game = self.selected_game().cloned();
        self.draft = game
            .as_ref()
            .map(|game| game.metadata.clone())
            .unwrap_or_default();
        self.search_query = self.draft.title.clone();
        self.matches = None;
        self.match_index = None;
        self.cover = game.and_then(|game| {
            let library = self.library.as_ref()?;
            let path = game.cover?.strip_prefix(&library.root).ok()?.to_path_buf();
            let bytes = library
                .read_file_limited(&path, MAX_ART_BYTES as u64)
                .ok()?;
            let art = decode_art(&bytes).ok()?.thumbnail(512, 512).to_rgba8();
            let size = [art.width() as usize, art.height() as usize];
            Some(ctx.load_texture(
                game.key,
                egui::ColorImage::from_rgba_unmultiplied(size, art.as_raw()),
                egui::TextureOptions::LINEAR,
            ))
        });
    }

    fn save_metadata(&mut self, ctx: &Context, game: Game) {
        let Some(library) = self.library.clone() else {
            return;
        };
        let metadata = self.draft.clone();
        self.start(ctx, "Saving information…", move || {
            library.save_metadata(&game, &metadata)?;
            Ok(Loaded::Library {
                library: Library::open(&library.root)?,
                selected: Some(game.key),
                notice: "Information saved and verified.".into(),
            })
        });
    }

    fn set_art(
        &mut self,
        ctx: &Context,
        game: Game,
        system: System,
        kind: ArtKind,
        source: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
    ) {
        let Some(library) = self.library.clone() else {
            return;
        };
        let root = library.root.clone();
        self.start(
            ctx,
            &format!("Writing {}…", kind.label().to_lowercase()),
            move || {
                let data = source()?;
                ops::set_art(&library, &system, &game, kind, &data)?;
                Ok(Loaded::Library {
                    library: Library::open(root)?,
                    selected: Some(game.key),
                    notice: format!("{} saved and verified.", kind.label()),
                })
            },
        );
    }

    fn remove_art(&mut self, ctx: &Context, game: Game, kind: ArtKind) {
        let Some(library) = self.library.clone() else {
            return;
        };
        let root = library.root.clone();
        self.start(
            ctx,
            &format!("Removing {}…", kind.label().to_lowercase()),
            move || {
                ops::remove_art(&library, &game, kind)?;
                Ok(Loaded::Library {
                    library: Library::open(root)?,
                    selected: Some(game.key),
                    notice: format!("{} removed.", kind.label()),
                })
            },
        );
    }

    fn delete_game(&mut self, ctx: &Context, game: Game, system: System) {
        let Some(library) = self.library.clone() else {
            return;
        };
        let root = library.root.clone();
        self.start(ctx, "Removing game…", move || {
            ops::delete_game(&library, &system, &game)?;
            Ok(Loaded::Library {
                library: Library::open(root)?,
                selected: None,
                notice: "Game removed from the USB stick.".into(),
            })
        });
    }

    fn navigation(&mut self, ctx: &Context) {
        egui::SidePanel::left("navigation")
            .exact_width(248.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .inner_margin(egui::Margin::symmetric(16, 18)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("LPSX")
                            .family(theme::bold())
                            .size(22.0)
                            .color(theme::TEXT),
                    );
                    ui.label(RichText::new("Manager").size(12.0).color(theme::TEXT_3));
                });
                ui.add_space(18.0);
                let mut open = false;
                let mut reload = false;
                let mut close = false;
                egui::Frame::new()
                    .fill(theme::SURFACE_2)
                    .stroke(egui::Stroke::new(1.0, theme::LINE))
                    .corner_radius(egui::CornerRadius::same(14))
                    .inner_margin(egui::Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if let Some(library) = self.library.clone() {
                            let name = library
                                .root
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                                .unwrap_or_else(|| library.root.to_string_lossy().into_owned());
                            ui.label(
                                RichText::new(name)
                                    .family(theme::medium())
                                    .color(theme::TEXT),
                            );
                            if let Some(version) = &library.version {
                                ui.small(format!("LPSX {version}"));
                            } else if library.has_eris {
                                ui.small("Project Eris detected");
                            } else if !library.has_lpsx {
                                ui.small("LPSX is not installed");
                            }
                            let games: usize = library
                                .systems
                                .iter()
                                .map(|system| system.games.len())
                                .sum();
                            ui.small(format!("{games} games"));
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(
                                        self.pending.is_none(),
                                        egui::Button::new("Reload"),
                                    )
                                    .clicked()
                                    && self.leave_game()
                                {
                                    reload = true;
                                }
                                if ui
                                    .add_enabled(self.pending.is_none(), egui::Button::new("Close"))
                                    .clicked()
                                    && self.leave_game()
                                {
                                    close = true;
                                }
                            });
                        } else {
                            ui.small("No stick open");
                        }
                        ui.add_space(6.0);
                        if ui
                            .add_enabled(
                                self.pending.is_none(),
                                egui::Button::new("Open USB folder"),
                            )
                            .clicked()
                        {
                            open = true;
                        }
                    });
                if open {
                    self.open_folder(ctx);
                } else if reload && let Some(library) = self.library.clone() {
                    self.load_library(ctx, library.root.clone(), self.selected.clone());
                } else if close {
                    self.library = None;
                    self.select(ctx, None);
                    self.status.clear();
                }
                ui.add_space(18.0);
                for (view, label) in [
                    (View::Library, "Library"),
                    (View::Check, "Library check"),
                    (View::Bulk, "Bulk autocomplete"),
                    (View::Backup, "Backup"),
                    (View::Migrate, "Migrate"),
                    (View::Music, "Music"),
                    (View::Updates, "Updates"),
                ] {
                    let selected = self.view == view;
                    let response = nav_item(ui, selected, label);
                    if response.clicked() {
                        self.view = view;
                    }
                }
                ui.add_space(12.0);
                if self.pending.is_some() {
                    ui.spinner();
                }
                if !self.status.is_empty() {
                    ui.label(RichText::new(&self.status).size(13.0).color(if self.error {
                        theme::DANGER
                    } else {
                        theme::TEXT_2
                    }));
                }
            });
    }

    fn ensure_thumbnails(&mut self, ctx: &Context, games: &[Game]) {
        let Some(library) = self.library.clone() else {
            return;
        };
        for game in games {
            if self.thumbs.contains_key(&game.key) {
                continue;
            }
            let texture = game.cover.as_ref().and_then(|cover| {
                let relative = cover.strip_prefix(&library.root).ok()?;
                let bytes = library
                    .read_file_limited(relative, MAX_ART_BYTES as u64)
                    .ok()?;
                let image = decode_art(&bytes).ok()?.thumbnail(192, 192).to_rgba8();
                let size = [image.width() as usize, image.height() as usize];
                Some(ctx.load_texture(
                    format!("thumb:{}", game.key),
                    egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
                    egui::TextureOptions::LINEAR,
                ))
            });
            self.thumbs.insert(game.key.clone(), texture);
        }
    }

    fn library_view(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        let Some(library) = self.library.clone() else {
            ui.add_space(24.0);
            let mut open = false;
            egui::Frame::new()
                .fill(theme::SURFACE)
                .stroke(egui::Stroke::new(1.0_f32, theme::LINE))
                .corner_radius(egui::CornerRadius::same(22))
                .inner_margin(egui::Margin::same(28))
                .show(ui, |ui| {
                    ui.set_max_width(620.0);
                    ui.label(
                        RichText::new("LIBRARY MANAGER")
                            .family(theme::medium())
                            .size(12.0)
                            .color(theme::TEXT_3),
                    );
                    ui.heading("Open your LPSX stick.");
                    ui.label(
                        "Plug the PlayStation Classic’s USB stick into this computer and choose its root folder — the one with lpsx/ and games/. Everything is read and written on your machine.",
                    );
                    ui.add_space(8.0);
                    if ui
                        .add_enabled(
                            self.pending.is_none(),
                            egui::Button::new(
                                RichText::new("Open library").color(Color32::BLACK),
                            )
                            .fill(Color32::WHITE)
                            .stroke(egui::Stroke::new(1.0_f32, Color32::WHITE)),
                        )
                        .clicked()
                    {
                        open = true;
                    }
                });
            if open {
                self.open_folder(ctx);
            }
            return;
        };
        ui.label(
            RichText::new("LIBRARY")
                .family(theme::medium())
                .size(12.0)
                .color(theme::TEXT_3),
        );
        ui.heading("Library");
        if library.systems.is_empty() {
            ui.label("No supported library was found in this folder.");
            return;
        }

        let active = self
            .platform
            .as_deref()
            .and_then(|id| library.systems.iter().find(|system| system.id == id))
            .or_else(|| {
                library
                    .systems
                    .iter()
                    .find(|system| !system.games.is_empty())
            })
            .unwrap_or(&library.systems[0]);
        let mut next_platform = None;
        egui::ScrollArea::horizontal()
            .id_salt("platforms")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for platform in &library.systems {
                        let selected = platform.id == active.id;
                        let label = format!("{}  {}", platform.name, platform.games.len());
                        let response = ui.add(
                            egui::Button::new(RichText::new(label).family(theme::medium()).color(
                                if selected {
                                    Color32::BLACK
                                } else {
                                    theme::TEXT_2
                                },
                            ))
                            .fill(if selected {
                                Color32::WHITE
                            } else {
                                theme::SURFACE_2
                            })
                            .stroke(egui::Stroke::new(
                                1.0,
                                if selected {
                                    Color32::WHITE
                                } else {
                                    theme::LINE
                                },
                            ))
                            .corner_radius(egui::CornerRadius::same(18)),
                        );
                        if response.clicked() {
                            next_platform = Some(platform.id.clone());
                        }
                    }
                });
            });
        if let Some(id) = next_platform.filter(|id| id != &active.id)
            && self.pending.is_none()
            && self.leave_game()
        {
            self.platform = Some(id);
            self.select(ctx, None);
            self.filter.clear();
            return;
        }

        ui.add_space(4.0);
        let mut add_system = None;
        ui.horizontal(|ui| {
            let label = if active.layout == Layout::Apps {
                "Add app"
            } else {
                "Add game"
            };
            let search_width = (ui.available_width() - 150.0).max(160.0);
            ui.add_sized(
                [search_width, 40.0],
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text("Search by title, serial or publisher"),
            );
            if ui
                .add_enabled(
                    self.pending.is_none() && self.selected.is_none(),
                    egui::Button::new(label),
                )
                .clicked()
            {
                add_system = Some(active.clone());
            }
        });
        if let Some(system) = add_system {
            self.add_game(ctx, system);
            return;
        }

        let query = self.filter.trim().to_lowercase();
        let games = active
            .games
            .iter()
            .filter(|game| {
                [&game.metadata.title, &game.serial, &game.metadata.publisher]
                    .into_iter()
                    .any(|value| value.to_lowercase().contains(&query))
            })
            .collect::<Vec<_>>();
        self.ensure_thumbnails(ctx, &active.games);
        ui.add_space(10.0);
        if games.is_empty() {
            ui.label("No games match this view.");
            return;
        }
        let selected_key = self.selected.clone();
        let pending = self.pending.is_some();
        let mut chosen = None;
        egui::ScrollArea::vertical()
            .id_salt("games")
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(14.0, 18.0);
                    for game in &games {
                        let selected = selected_key.as_ref() == Some(&game.key);
                        let texture = self.thumbs.get(&game.key).cloned().flatten();
                        ui.allocate_ui_with_layout(
                            egui::vec2(150.0, 214.0),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                let response = if let Some(texture) = &texture {
                                    let image = egui::Image::new(texture)
                                        .fit_to_exact_size(egui::vec2(128.0, 128.0));
                                    ui.add_enabled(
                                        !pending,
                                        egui::Button::image(image)
                                            .fill(theme::SURFACE_2)
                                            .stroke(egui::Stroke::new(
                                                1.0,
                                                if selected {
                                                    Color32::WHITE
                                                } else {
                                                    theme::LINE
                                                },
                                            ))
                                            .corner_radius(egui::CornerRadius::same(14)),
                                    )
                                } else {
                                    ui.add_enabled(
                                        !pending,
                                        egui::Button::new(
                                            RichText::new("No cover")
                                                .size(13.0)
                                                .color(theme::TEXT_3),
                                        )
                                        .min_size(egui::vec2(128.0, 128.0))
                                        .fill(theme::SURFACE_2)
                                        .stroke(egui::Stroke::new(
                                            1.0,
                                            if selected {
                                                Color32::WHITE
                                            } else {
                                                theme::LINE
                                            },
                                        ))
                                        .corner_radius(egui::CornerRadius::same(14)),
                                    )
                                };
                                if response.on_hover_text(&game.metadata.title).clicked()
                                    && !selected
                                {
                                    chosen = Some(game.key.clone());
                                }
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&game.metadata.title)
                                            .size(14.0)
                                            .color(theme::TEXT),
                                    )
                                    .truncate(),
                                );
                                if game.native {
                                    ui.small(RichText::new("Native port").color(theme::ACCENT));
                                } else if game.missing_content {
                                    ui.small(RichText::new("Missing files").color(theme::DANGER));
                                } else {
                                    let meta = [
                                        game.metadata.year.as_str(),
                                        game.metadata.publisher.as_str(),
                                    ]
                                    .into_iter()
                                    .filter(|value| !value.is_empty())
                                    .collect::<Vec<_>>()
                                    .join(" · ");
                                    if !meta.is_empty() {
                                        ui.small(RichText::new(meta).color(theme::TEXT_3));
                                    }
                                }
                            },
                        );
                    }
                });
            });
        if let Some(key) = chosen
            && self.leave_game()
        {
            self.select(ctx, Some(key));
        }
    }

    fn editor(&mut self, ctx: &Context, game: Game) {
        let system = self
            .library
            .as_ref()
            .and_then(|library| {
                library
                    .systems
                    .iter()
                    .find(|system| system.games.iter().any(|item| item.key == game.key))
            })
            .cloned();
        egui::SidePanel::right("editor")
            .default_width(390.0)
            .width_range(300.0..=470.0)
            .frame(
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .inner_margin(egui::Margin::symmetric(18, 18)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(&game.key)
                    .show(ui, |ui| {
                        ui.add_enabled_ui(self.pending.is_none(), |ui| {
                            ui.label(
                                RichText::new("GAME")
                                    .family(theme::medium())
                                    .size(12.0)
                                    .color(theme::TEXT_3),
                            );
                            ui.heading(&game.metadata.title);
                            ui.collapsing("USB files", |ui| {
                                ui.label(format!("Folder · {}", game.dir.display()));
                                for file in &game.content {
                                    ui.label(file.display().to_string());
                                }
                            });
                            if let Some(cover) = &self.cover {
                                ui.add(
                                    egui::Image::new(cover)
                                        .max_size(egui::vec2(184.0, 144.0))
                                        .corner_radius(egui::CornerRadius::same(14)),
                                );
                            }
                            if let Some(system) = &system {
                                ui.horizontal_wrapped(|ui| {
                                    for kind in [
                                        ArtKind::Cover,
                                        ArtKind::Background,
                                        ArtKind::MediaArt,
                                        ArtKind::Logo,
                                    ] {
                                        if ops::art_path(&game, system, kind).is_none() {
                                            continue;
                                        }
                                        if ui.button(format!("Set {}…", kind.label())).clicked()
                                            && self.leave_game()
                                            && let Some(path) = rfd::FileDialog::new()
                                                .add_filter(
                                                    "Images",
                                                    &["png", "jpg", "jpeg", "webp"],
                                                )
                                                .pick_file()
                                        {
                                            self.set_art(
                                                ctx,
                                                game.clone(),
                                                system.clone(),
                                                kind,
                                                move || read_image(&path),
                                            );
                                        }
                                        if ops::has_art(&game, kind)
                                            && ui
                                                .button(format!(
                                                    "Remove {}",
                                                    kind.label().to_lowercase()
                                                ))
                                                .clicked()
                                            && self.leave_game()
                                        {
                                            self.remove_art(ctx, game.clone(), kind);
                                        }
                                    }
                                });
                            }
                            if ui.button("Remove game from USB").clicked() && self.leave_game() {
                                self.confirm_remove = Some(game.clone());
                            }
                            ui.separator();
                            text_field(ui, "Title", &mut self.draft.title);
                            text_field(ui, "Publisher", &mut self.draft.publisher);
                            text_field(ui, "Developer", &mut self.draft.developer);
                            ui.horizontal(|ui| {
                                text_field(ui, "Year", &mut self.draft.year);
                                text_field(ui, "Players", &mut self.draft.players);
                            });
                            text_field(ui, "Genre", &mut self.draft.genre);
                            ui.label("Description");
                            ui.add(
                                egui::TextEdit::multiline(&mut self.draft.description)
                                    .desired_rows(4)
                                    .desired_width(f32::INFINITY),
                            );
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(self.dirty(), egui::Button::new("Save to USB"))
                                    .clicked()
                                {
                                    self.save_metadata(ctx, game.clone());
                                }
                                if ui
                                    .add_enabled(self.dirty(), egui::Button::new("Discard edits"))
                                    .clicked()
                                {
                                    self.draft = game.metadata.clone();
                                }
                            });
                            ui.separator();
                            self.search(ui, ctx, &game);
                        });
                    });
            });
    }

    fn search(&mut self, ui: &mut egui::Ui, ctx: &Context, game: &Game) {
        ui.heading("Find information");
        ui.add(egui::TextEdit::singleline(&mut self.search_query).hint_text("Game title"));
        if ui.button("Search").clicked() {
            let Some(system) = self.library.as_ref().and_then(|library| {
                library
                    .systems
                    .iter()
                    .find(|system| system.games.iter().any(|item| item.key == game.key))
            }) else {
                return;
            };
            let (system, query, serial) = (
                system.id.clone(),
                self.search_query.trim().to_owned(),
                game.serial.clone(),
            );
            self.matches = None;
            self.start(ctx, "Searching…", move || {
                services::search(&system, &query, &serial)
                    .map(Loaded::Search)
                    .map_err(|error| error.to_string())
            });
        }
        let mut art = None;
        if let Some(matches) = &self.matches {
            for warning in &matches.warnings {
                ui.small(warning);
            }
            for (index, item) in matches.results.iter().enumerate() {
                if ui
                    .selectable_label(self.match_index == Some(index), &item.title)
                    .clicked()
                {
                    self.match_index = Some(index);
                    self.match_fields = initial_fields(item);
                }
            }
            if let Some(result) = self
                .match_index
                .and_then(|index| matches.results.get(index))
            {
                let system = self.library.as_ref().and_then(|library| {
                    library
                        .systems
                        .iter()
                        .find(|system| system.games.iter().any(|item| item.key == game.key))
                });
                if let Some(system) = system {
                    if ops::art_path(game, system, ArtKind::Cover).is_some()
                        && let Some(url) = result.cover_url(&system.id)
                        && ui.button("Use cover from this result").clicked()
                    {
                        art = Some((ArtKind::Cover, url));
                    }
                    if ops::art_path(game, system, ArtKind::Logo).is_some()
                        && let Some(url) = result.logo_url(&system.id)
                        && ui.button("Use logo from this result").clicked()
                    {
                        art = Some((ArtKind::Logo, url));
                    }
                    if ops::art_path(game, system, ArtKind::Background).is_some() {
                        for (label, url) in result.background_urls(&system.id) {
                            if ui.button(format!("Use {label} as background")).clicked() {
                                art = Some((ArtKind::Background, url));
                            }
                        }
                    }
                }
                let values = metadata_values(result);
                let has_fields = values.iter().any(Option::is_some);
                if has_fields {
                    let all_selected = values
                        .iter()
                        .zip(self.match_fields)
                        .all(|(value, selected)| value.is_none() || selected);
                    if ui
                        .button(if all_selected {
                            "Clear selection"
                        } else {
                            "Select all"
                        })
                        .clicked()
                    {
                        self.match_fields = values.map(|value| value.is_some() && !all_selected);
                    }
                    for ((label, value), selected) in SEARCH_FIELDS
                        .into_iter()
                        .zip(values)
                        .zip(&mut self.match_fields)
                    {
                        if let Some(value) = value {
                            ui.checkbox(selected, label).on_hover_text(value);
                        }
                    }
                    if ui
                        .add_enabled(
                            self.match_fields.iter().any(|&selected| selected),
                            egui::Button::new("Copy selected fields into editor"),
                        )
                        .clicked()
                    {
                        let draft = &mut self.draft;
                        let fields = [
                            &mut draft.title,
                            &mut draft.publisher,
                            &mut draft.developer,
                            &mut draft.year,
                            &mut draft.players,
                            &mut draft.genre,
                            &mut draft.description,
                        ];
                        for ((field, value), selected) in
                            fields.into_iter().zip(values).zip(self.match_fields)
                        {
                            if selected && let Some(value) = value {
                                *field = value.to_owned();
                            }
                        }
                    }
                }
            }
        }
        if let Some((kind, url)) = art
            && self.leave_game()
        {
            let Some(system) = self
                .library
                .as_ref()
                .and_then(|library| {
                    library
                        .systems
                        .iter()
                        .find(|system| system.games.iter().any(|item| item.key == game.key))
                })
                .cloned()
            else {
                return;
            };
            self.set_art(ctx, game.clone(), system, kind, move || {
                services::fetch_art(&url).map_err(|error| error.to_string())
            });
        }
    }

    fn updates(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        page_intro(
            ui,
            "UPDATES",
            "Updates",
            "Install or update LPSX on the selected stick from the latest published release.",
        );
        if let Some(library) = &self.library
            && let Some(version) = &library.version
        {
            ui.label(format!("Installed · {version}"));
        }
        if ui
            .add_enabled(
                self.pending.is_none(),
                egui::Button::new("Check latest LPSX release"),
            )
            .clicked()
        {
            self.start(ctx, "Checking releases…", || {
                services::latest_release()
                    .map(Loaded::Releases)
                    .map_err(|error| error.to_string())
            });
        }
        if let Some(release) = self.release.clone() {
            if let Ok(url) = url::Url::parse(&release.html_url)
                && url.scheme() == "https"
                && url.host_str() == Some("github.com")
            {
                ui.hyperlink_to(format!("Open {} on GitHub", release.tag), url.as_str());
            }
            if !release.name.is_empty() {
                ui.label(&release.name);
            }
            ui.small(format!("Version {}", release.version));
            if let Some(asset) = &release.asset {
                ui.small(format!("{} · {} MiB", asset.name, asset.size / 1024 / 1024));
            }
            if let Some(digest) = &release.sha256 {
                ui.label(format!("Archive SHA-256 · {digest}"));
            }
            if ui
                .add_enabled(
                    self.pending.is_none() && release.manifest.is_some(),
                    egui::Button::new("Verify release manifest"),
                )
                .clicked()
            {
                let release = release.clone();
                self.start(ctx, "Verifying the release manifest…", move || {
                    services::fetch_manifest(&release)
                        .map(Loaded::VerifiedManifest)
                        .map_err(|error| error.to_string())
                });
            }
            if let Some(library) = self.library.clone()
                && ui
                    .add_enabled(
                        self.pending.is_none() && release.manifest.is_some(),
                        egui::Button::new("Install or update on this USB stick"),
                    )
                    .clicked()
            {
                let root = library.root.clone();
                let selected = self.selected.clone();
                self.start(ctx, "Installing or updating LPSX…", move || {
                    let notice = crate::update::apply_update(&library, &release, |_, _| {})?;
                    Ok(Loaded::Library {
                        library: Library::open(root)?,
                        selected,
                        notice,
                    })
                });
            }
        } else if self.release_checked {
            ui.label("No LPSX release is available.");
        }
    }

    fn run_check(&mut self, ctx: &Context) {
        let Some(library) = self.library.clone() else {
            return;
        };
        self.issues = None;
        self.start(ctx, "Checking the library…", move || {
            let issues = health::check_library(&library)?;
            Ok(Loaded::Issues {
                library: (*library).clone(),
                issues,
            })
        });
    }

    fn apply_fix(&mut self, ctx: &Context, fix: health::Fix) {
        let Some(library) = self.library.clone() else {
            return;
        };
        let root = library.root.clone();
        self.start(ctx, "Repairing the library…", move || {
            health::apply_fix(&library, &fix)?;
            let library = Library::open(root)?;
            let issues = health::check_library(&library)?;
            Ok(Loaded::Issues { library, issues })
        });
    }

    fn check_view(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        page_intro(
            ui,
            "LIBRARY CHECK",
            "Library check",
            "Find misplaced games, incomplete metadata and disc files that would stop LPSX from listing or starting them.",
        );
        if self.library.is_none() {
            ui.label("Open a USB library first.");
            return;
        }
        if ui
            .add_enabled(
                self.pending.is_none(),
                egui::Button::new("Check the library"),
            )
            .clicked()
        {
            self.run_check(ctx);
        }
        let Some(issues) = self.issues.clone() else {
            return;
        };
        if issues.is_empty() {
            ui.label("No problems found.");
            return;
        }
        ui.label(health::summary(&issues));
        ui.separator();
        let mut repair = None;
        egui::ScrollArea::vertical()
            .id_salt("issues")
            .show(ui, |ui| {
                for issue in &issues {
                    let color = match issue.severity {
                        health::Severity::Error => Color32::from_rgb(255, 107, 107),
                        health::Severity::Warning => Color32::from_rgb(255, 196, 0),
                        health::Severity::Info => Color32::LIGHT_GRAY,
                    };
                    ui.label(RichText::new(&issue.title).strong().color(color));
                    ui.label(&issue.detail);
                    if let Some(path) = &issue.where_path {
                        ui.small(path);
                    }
                    if let Some(fix) = &issue.fix
                        && ui
                            .add_enabled(self.pending.is_none(), egui::Button::new(&fix.label))
                            .clicked()
                    {
                        repair = Some(fix.clone());
                    }
                    ui.separator();
                }
            });
        if let Some(fix) = repair {
            self.apply_fix(ctx, fix);
        }
    }

    fn run_autocomplete(&mut self, ctx: &Context) {
        let Some(library) = self.library.clone() else {
            return;
        };
        let root = library.root.clone();
        self.bulk = None;
        self.start(ctx, "Autocompleting missing information…", move || {
            let outcomes = autofill::autocomplete(&library);
            Ok(Loaded::Bulk {
                library: Library::open(root)?,
                outcomes,
            })
        });
    }

    fn bulk_view(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        page_intro(
            ui,
            "BULK AUTOCOMPLETE",
            "Bulk autocomplete",
            "Only certain matches fill empty information and missing covers. Existing data is kept, and matches that need review are left for you.",
        );
        if self.library.is_none() {
            ui.label("Open a USB library first.");
            return;
        }
        if ui
            .add_enabled(
                self.pending.is_none(),
                egui::Button::new("Autocomplete games"),
            )
            .clicked()
        {
            self.run_autocomplete(ctx);
        }
        let Some(outcomes) = self.bulk.clone() else {
            return;
        };
        ui.separator();
        egui::ScrollArea::vertical().id_salt("bulk").show(ui, |ui| {
            for outcome in &outcomes {
                ui.label(RichText::new(&outcome.title).strong());
                if !outcome.filled.is_empty() {
                    ui.label(format!("Filled: {}", outcome.filled.join(", ")));
                }
                ui.label(&outcome.note);
                if outcome.needs_review {
                    ui.small("Needs review");
                }
                ui.separator();
            }
        });
    }

    fn run_backup(&mut self, ctx: &Context, destination: PathBuf, include_games: bool) {
        let Some(library) = self.library.clone() else {
            return;
        };
        self.start(ctx, "Backing up the stick…", move || {
            let result = backup::backup_stick(&library, &destination, include_games)?;
            Ok(Loaded::Backup(format!(
                "Backup written to {}: {} files, {} MiB, {} game images skipped.",
                result.folder.display(),
                result.copied,
                result.bytes / 1024 / 1024,
                result.skipped
            )))
        });
    }

    fn backup_view(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        page_intro(
            ui,
            "BACKUP",
            "Backup",
            "Copy the USB stick to a folder on this computer. The stick is only read; every backup file is verified after it is written.",
        );
        if self.library.is_none() {
            ui.label("Open a USB library first.");
            return;
        }
        ui.checkbox(&mut self.backup_include_games, "Include game images");
        if ui
            .add_enabled(
                self.pending.is_none(),
                egui::Button::new("Choose backup folder and copy"),
            )
            .clicked()
            && let Some(destination) = rfd::FileDialog::new()
                .set_title("Choose the backup folder")
                .pick_folder()
        {
            self.run_backup(ctx, destination, self.backup_include_games);
        }
        if let Some(result) = &self.backup_result {
            ui.separator();
            ui.label(result);
        }
    }

    fn run_migration_plan(&mut self, ctx: &Context) {
        let Some(library) = self.library.clone() else {
            return;
        };
        self.migration_plan = None;
        self.start(ctx, "Looking for other frontends…", move || {
            Ok(Loaded::MigrationPlan(migrate::build_plan(&library)))
        });
    }

    fn apply_migration(&mut self, ctx: &Context, destination: PathBuf, plan: migrate::Plan) {
        let Some(library) = self.library.clone() else {
            return;
        };
        let root = library.root.clone();
        self.start(ctx, "Backing up and migrating…", move || {
            let backup_result = backup::backup_stick(&library, &destination, false)?;
            let applied = migrate::apply_plan(&library, &plan)?;
            Ok(Loaded::Library {
                library: Library::open(root)?,
                selected: None,
                notice: format!(
                    "Migrated after backup at {}. {} files written, {} already there.",
                    backup_result.folder.display(),
                    applied.written,
                    applied.existed
                ),
            })
        });
    }

    fn migrate_view(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        page_intro(
            ui,
            "MIGRATE",
            "Migrate from another frontend",
            "Project Eris, BleemSync, AutoBleem and RetroBoot games can be copied into LPSX. The plan only reads; applying it never overwrites an existing destination and makes a backup first.",
        );
        if self.library.is_none() {
            ui.label("Open a USB library first.");
            return;
        }
        if ui
            .add_enabled(
                self.pending.is_none(),
                egui::Button::new("Build migration plan"),
            )
            .clicked()
        {
            self.run_migration_plan(ctx);
        }
        let Some(plan) = self.migration_plan.clone() else {
            return;
        };
        if plan.frontends.is_empty() {
            ui.label("No supported frontend was found on this stick.");
            return;
        }
        ui.separator();
        for detection in &plan.frontends {
            ui.label(format!(
                "{}{}",
                detection.frontend.name(),
                detection
                    .version
                    .as_ref()
                    .map(|version| format!(" · {version}"))
                    .unwrap_or_default()
            ));
        }
        ui.label(plan.summarize());
        let candidates = plan
            .items
            .iter()
            .filter(|item| item.action != migrate::Action::Skip)
            .count();
        if candidates == 0 {
            ui.label("There is nothing to migrate.");
            return;
        }
        if ui
            .add_enabled(
                self.pending.is_none(),
                egui::Button::new("Choose backup folder and migrate"),
            )
            .clicked()
            && let Some(destination) = rfd::FileDialog::new()
                .set_title("Choose the backup folder")
                .pick_folder()
        {
            self.apply_migration(ctx, destination, plan.clone());
        }
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("migration")
            .show(ui, |ui| {
                for item in &plan.items {
                    ui.label(format!(
                        "{} · {} · {}",
                        item.action.label(),
                        item.kind.label(),
                        item.label
                    ));
                    if let Some(destination) = &item.dest {
                        ui.small(destination.display().to_string());
                    }
                    if let Some(reason) = &item.reason {
                        ui.small(format!("Skipped: {reason}"));
                    }
                    ui.separator();
                }
            });
    }

    fn run_music(&mut self, ctx: &Context) {
        let Some(library) = self.library.clone() else {
            return;
        };
        self.music_rows = None;
        self.start(ctx, "Reading the scenes index…", move || {
            let index = services::scenes().map_err(|error| error.to_string())?;
            Ok(Loaded::Music(music::plan(&library, &index)))
        });
    }

    fn install_music(&mut self, ctx: &Context, game: Game, system: System, scene: services::Scene) {
        let Some(library) = self.library.clone() else {
            return;
        };
        let root = library.root.clone();
        self.start(ctx, "Installing scene music…", move || {
            let written = music::install_scene(&library, &system, &game, &scene)?;
            Ok(Loaded::Library {
                library: Library::open(root)?,
                selected: Some(game.key),
                notice: format!("Installed {} scene files.", written.len()),
            })
        });
    }

    fn install_disc_music(&mut self, ctx: &Context, game: Game, track: disc_audio::AudioTrack) {
        let Some(library) = self.library.clone() else {
            return;
        };
        let root = library.root.clone();
        self.start(ctx, "Reading the disc track…", move || {
            let written = music::install_disc(&library, &game, &track)?;
            Ok(Loaded::Library {
                library: Library::open(root)?,
                selected: Some(game.key),
                notice: format!("Wrote {}.", written[0].display()),
            })
        });
    }

    fn import_music(&mut self, ctx: &Context, game: Game, source: PathBuf) {
        let Some(library) = self.library.clone() else {
            return;
        };
        let root = library.root.clone();
        self.start(ctx, "Copying your music…", move || {
            let written = music::import_own(&library, &game, &source)?;
            Ok(Loaded::Library {
                library: Library::open(root)?,
                selected: Some(game.key),
                notice: format!("Wrote {}.", written[0].display()),
            })
        });
    }

    fn install_xa_music(
        &mut self,
        ctx: &Context,
        game: Game,
        file: xa_audio::XaFile,
        stream: xa_audio::XaStream,
    ) {
        let Some(library) = self.library.clone() else {
            return;
        };
        let root = library.root.clone();
        self.start(ctx, "Decoding disc XA audio…", move || {
            let written = music::install_xa(&library, &game, &file, &stream)?;
            Ok(Loaded::Library {
                library: Library::open(root)?,
                selected: Some(game.key),
                notice: format!("Wrote {}.", written[0].display()),
            })
        });
    }

    fn install_sequence_music(&mut self, ctx: &Context, game: Game, sequence: seq::FoundSeq) {
        let Some(library) = self.library.clone() else {
            return;
        };
        let root = library.root.clone();
        self.start(ctx, "Rendering sequenced music…", move || {
            let written = music::install_seq(&library, &game, &sequence)?;
            Ok(Loaded::Library {
                library: Library::open(root)?,
                selected: Some(game.key),
                notice: format!("Wrote {}.", written[0].display()),
            })
        });
    }

    fn music_view(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        page_intro(
            ui,
            "MUSIC",
            "Music",
            "Find scenes with original music for the games on the stick. Existing music.ogg or music.wav files are never replaced.",
        );
        if self.library.is_none() {
            ui.label("Open a USB library first.");
            return;
        }
        if ui
            .add_enabled(self.pending.is_none(), egui::Button::new("Search music"))
            .clicked()
        {
            self.run_music(ctx);
        }
        let Some(rows) = self.music_rows.clone() else {
            return;
        };
        ui.separator();
        let mut install_scene = None;
        let mut install_disc = None;
        let mut install_xa = None;
        let mut install_sequence = None;
        let mut import = None;
        egui::ScrollArea::vertical()
            .id_salt("music")
            .show(ui, |ui| {
                for row in &rows {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&row.title).strong());
                        ui.small(row.status.label());
                    });
                    if let Some(local) = &row.local {
                        ui.small(format!("On stick: {}", local.display()));
                    }
                    if let Some(track) = disc_audio::default_track(&row.tracks) {
                        ui.small(format!(
                            "From your disc · track {} ({:.0} s)",
                            track.number, track.seconds
                        ));
                        if row.status == music::Status::Available
                            && ui.button("Install disc track").clicked()
                        {
                            install_disc = Some((row.key.clone(), track.clone()));
                        }
                    }
                    if let Some((file, stream)) = &row.xa {
                        ui.small(format!(
                            "From your disc (XA) · {} ({:.0} s)",
                            file.name, stream.seconds
                        ));
                        if row.status == music::Status::Available
                            && ui.button("Install XA audio").clicked()
                        {
                            install_xa = Some((row.key.clone(), file.clone(), stream.clone()));
                        }
                    }
                    if let Some(sequence) = &row.sequence {
                        ui.small(format!(
                            "From your disc (sequence) · {:.0} s · {} tracks",
                            sequence.seconds, sequence.tracks
                        ));
                        if row.status == music::Status::Available
                            && ui.button("Install sequenced music").clicked()
                        {
                            install_sequence = Some((row.key.clone(), sequence.clone()));
                        }
                    }
                    if let Some(scene) = &row.scene {
                        ui.small(format!(
                            "{} · {}{}",
                            scene.name,
                            scene.license,
                            row.matched_by
                                .map(|by| format!(" · matched by {by}"))
                                .unwrap_or_default()
                        ));
                        if row.status == music::Status::Available
                            && ui.button("Install scene music").clicked()
                        {
                            install_scene = Some((row.key.clone(), scene.clone()));
                        }
                    }
                    if ui.button("Use my file…").clicked()
                        && let Some(source) = rfd::FileDialog::new()
                            .add_filter(
                                "Audio",
                                &[
                                    "ogg", "wav", "mp3", "m4a", "aac", "flac", "aiff", "aif",
                                    "opus",
                                ],
                            )
                            .pick_file()
                    {
                        import = Some((row.key.clone(), source));
                    }
                    ui.separator();
                }
            });
        if let Some((key, source)) = import
            && let Some(library) = self.library.clone()
        {
            for system in &library.systems {
                if let Some(game) = system.games.iter().find(|game| game.key == key) {
                    self.import_music(ctx, game.clone(), source);
                    break;
                }
            }
        } else if let Some((key, track)) = install_disc
            && let Some(library) = self.library.clone()
        {
            for system in &library.systems {
                if let Some(game) = system.games.iter().find(|game| game.key == key) {
                    self.install_disc_music(ctx, game.clone(), track);
                    break;
                }
            }
        } else if let Some((key, file, stream)) = install_xa
            && let Some(library) = self.library.clone()
        {
            for system in &library.systems {
                if let Some(game) = system.games.iter().find(|game| game.key == key) {
                    self.install_xa_music(ctx, game.clone(), file, stream);
                    break;
                }
            }
        } else if let Some((key, sequence)) = install_sequence
            && let Some(library) = self.library.clone()
        {
            for system in &library.systems {
                if let Some(game) = system.games.iter().find(|game| game.key == key) {
                    self.install_sequence_music(ctx, game.clone(), sequence);
                    break;
                }
            }
        } else if let Some((key, scene)) = install_scene
            && let Some(library) = self.library.clone()
        {
            for system in &library.systems {
                if let Some(game) = system.games.iter().find(|game| game.key == key) {
                    self.install_music(ctx, game.clone(), system.clone(), scene);
                    break;
                }
            }
        }
    }
}

const SEARCH_FIELDS: [&str; 7] = [
    "Title",
    "Publisher",
    "Developer",
    "Year",
    "Players",
    "Genre",
    "Description",
];

fn metadata_values(result: &services::SearchResult) -> [Option<&str>; 7] {
    [
        Some(result.title.as_str()),
        result.publisher.as_deref(),
        result.developer.as_deref(),
        result.year.as_deref(),
        result.players.as_deref(),
        result.genre.as_deref(),
        result.description.as_deref(),
    ]
    .map(|value| value.filter(|text| !text.trim().is_empty()))
}

fn initial_fields(result: &services::SearchResult) -> [bool; 7] {
    let mut selected = metadata_values(result).map(|value| value.is_some());
    selected[0] = false;
    selected
}

fn text_field(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.vertical(|ui| {
        let caption = ui.label(label);
        ui.text_edit_singleline(value).labelled_by(caption.id);
    });
}

fn decode_art(data: &[u8]) -> Result<DynamicImage, String> {
    if data.len() > MAX_ART_BYTES {
        return Err("The image exceeds 32 MiB.".into());
    }
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|error| error.to_string())?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(|error| error.to_string())
}

fn read_image(path: &Path) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(MAX_ART_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    Ok(bytes)
}

fn title_from_path(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    let base = stem.split(['(', '[']).next().unwrap_or(stem).trim();
    if base.is_empty() {
        stem.to_owned()
    } else {
        base.to_owned()
    }
}

fn default_title(system: &System, paths: &[PathBuf]) -> String {
    let first = match system.layout {
        Layout::PlayStation => paths
            .iter()
            .find(|path| {
                matches!(
                    path.extension()
                        .and_then(|value| value.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .as_str(),
                    "m3u" | "cue" | "chd" | "pbp" | "iso"
                )
            })
            .unwrap_or(&paths[0]),
        Layout::Apps | Layout::Files => &paths[0],
    };
    let title = title_from_path(first);
    if title.is_empty() {
        "New game".into()
    } else {
        title
    }
}

impl eframe::App for Manager {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.finish(ctx);
        if ctx.input(|input| input.viewport().close_requested()) {
            if self.pending.is_some() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            } else if self.dirty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.confirm_close = true;
            }
        }
        if self.confirm_close {
            egui::Modal::new(egui::Id::new("discard-edits")).show(ctx, |ui| {
                ui.heading("Unsaved game information");
                ui.label("Closing the manager will discard these edits.");
                ui.horizontal(|ui| {
                    if ui.button("Keep editing").clicked() {
                        self.confirm_close = false;
                    }
                    if ui.button("Discard and close").clicked() {
                        self.confirm_close = false;
                        self.selected = None;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
        }
        if let Some(game) = self.confirm_remove.clone() {
            let mut decision = 0;
            egui::Modal::new(egui::Id::new("remove-game")).show(ctx, |ui| {
                ui.heading("Remove this game from the USB stick?");
                ui.label(format!(
                    "{} and its files will be removed. Other games stay untouched.",
                    game.metadata.title
                ));
                ui.horizontal(|ui| {
                    if ui.button("Keep game").clicked() {
                        decision = 1;
                    }
                    if ui.button("Remove game").clicked() {
                        decision = 2;
                    }
                });
            });
            if decision == 1 {
                self.confirm_remove = None;
            } else if decision == 2 {
                self.confirm_remove = None;
                if self.leave_game() {
                    let system = self.library.as_ref().and_then(|library| {
                        library
                            .systems
                            .iter()
                            .find(|system| system.id == game.system)
                            .cloned()
                    });
                    if let Some(system) = system {
                        self.delete_game(ctx, game, system);
                    }
                }
            }
        }
        self.navigation(ctx);
        if self.view == View::Library
            && let Some(game) = self.selected_game().cloned()
        {
            self.editor(ctx, game);
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::BG)
                    .inner_margin(egui::Margin::symmetric(32, 24)),
            )
            .show(ctx, |ui| match self.view {
                View::Library => self.library_view(ui, ctx),
                View::Check => self.check_view(ui, ctx),
                View::Bulk => self.bulk_view(ui, ctx),
                View::Backup => self.backup_view(ui, ctx),
                View::Migrate => self.migrate_view(ui, ctx),
                View::Music => self.music_view(ui, ctx),
                View::Updates => self.updates(ui, ctx),
            });
    }
}
