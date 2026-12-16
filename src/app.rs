use crate::{
    autofill, backup, disc_audio, health,
    images::{self, ArtKind},
    library::{Game, Layout, Library, Metadata, System},
    migrate, music, ops, seq, services, theme, thumbs, ui, update, xa_audio,
};
use eframe::egui::{self, Context, RichText};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
};

const MAX_ART_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Library,
    Tools,
    Check,
    Bulk,
    Backup,
    Migrate,
    Updates,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LibraryMode {
    Games,
    Music,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditorTab {
    Details,
    Artwork,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SortBy {
    Title,
    Year,
    Publisher,
}

impl SortBy {
    fn label(self) -> &'static str {
        match self {
            Self::Title => "Title",
            Self::Year => "Year",
            Self::Publisher => "Publisher",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GapFilter {
    All,
    Cover,
    Info,
    Disc,
}

impl GapFilter {
    fn label(self, apps: bool) -> &'static str {
        match self {
            Self::All => "All",
            Self::Cover => "No cover",
            Self::Info => "Missing info",
            Self::Disc if apps => "Program missing",
            Self::Disc => "Disc not found",
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct GapCounts {
    all: usize,
    cover: usize,
    info: usize,
    disc: usize,
}

impl GapCounts {
    fn count(self, filter: GapFilter) -> usize {
        match filter {
            GapFilter::All => self.all,
            GapFilter::Cover => self.cover,
            GapFilter::Info => self.info,
            GapFilter::Disc => self.disc,
        }
    }
}

struct ListCache {
    generation: u64,
    platform: Option<String>,
    query: String,
    sort: SortBy,
    gap: GapFilter,
    indices: Vec<usize>,
    counts: GapCounts,
}

struct AllCache {
    generation: u64,
    query: String,
    sort: SortBy,
    gap: GapFilter,
    entries: Vec<(usize, usize)>,
    counts: GapCounts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MusicFilter {
    All,
    Available,
    OnStick,
    None,
}

impl MusicFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Available => "Available",
            Self::OnStick => "Has music",
            Self::None => "Not found",
        }
    }

    fn matches(self, status: music::Status) -> bool {
        match self {
            Self::All => true,
            Self::Available => status == music::Status::Available,
            Self::OnStick => status == music::Status::OnStick,
            Self::None => status == music::Status::None,
        }
    }
}

fn default_music_filter(on_stick: usize, available: usize) -> MusicFilter {
    if on_stick > 0 {
        MusicFilter::OnStick
    } else if available > 0 {
        MusicFilter::Available
    } else {
        MusicFilter::All
    }
}

struct UpdateProgress {
    running: bool,
    done: u64,
    total: u64,
    status: String,
    log: Vec<String>,
    success: Option<bool>,
}

impl UpdateProgress {
    fn new() -> Self {
        Self {
            running: true,
            done: 0,
            total: 0,
            status: "Preparing the update…".into(),
            log: Vec::new(),
            success: None,
        }
    }

    fn log(&mut self, line: impl Into<String>) {
        let line = line.into();
        self.status = line.clone();
        self.log.push(line);
    }
}

fn update_log(progress: &Arc<Mutex<UpdateProgress>>, started: std::time::Instant, line: &str) {
    if let Ok(mut progress) = progress.lock() {
        progress.log(format!("[{:5.1}s] {line}", started.elapsed().as_secs_f64()));
    }
}

#[derive(Clone)]
struct UpdateSnapshot {
    running: bool,
    done: u64,
    total: u64,
    status: String,
    log: Vec<String>,
    success: Option<bool>,
}

fn update_snapshot(progress: &Option<Arc<Mutex<UpdateProgress>>>) -> Option<UpdateSnapshot> {
    let progress = progress.as_ref()?;
    let progress = progress.lock().ok()?;
    Some(UpdateSnapshot {
        running: progress.running,
        done: progress.done,
        total: progress.total,
        status: progress.status.clone(),
        log: progress.log.clone(),
        success: progress.success,
    })
}

pub struct Manager {
    view: View,
    library_mode: LibraryMode,
    editor_tab: EditorTab,
    add_game_open: bool,
    library: Option<Arc<Library>>,
    platform: Option<String>,
    selected: Option<String>,
    draft: Metadata,
    filter: String,
    gap_filter: GapFilter,
    sort: SortBy,
    search_query: String,
    matches: Option<services::SearchResults>,
    match_index: Option<usize>,
    match_fields: [bool; 7],
    release: Option<services::Release>,
    release_checked: bool,
    verified_manifest: Option<services::ReleaseManifest>,
    update_progress: Option<Arc<Mutex<UpdateProgress>>>,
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
    music_filter: MusicFilter,
    thumbs: thumbs::ThumbCache,
    mark: Option<egui::TextureHandle>,
    library_generation: u64,
    list_cache: Option<ListCache>,
    all_cache: Option<AllCache>,
}

impl Manager {
    pub fn new(ctx: &Context) -> Self {
        theme::apply(ctx);
        let mark = images::decode(include_bytes!("../assets/mark.png"))
            .ok()
            .map(|image| {
                let image = image.to_rgba8();
                let size = [image.width() as usize, image.height() as usize];
                ctx.load_texture(
                    "lpsx-mark",
                    egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
                    egui::TextureOptions::LINEAR,
                )
            });

        Self {
            view: View::Library,
            library_mode: LibraryMode::Games,
            editor_tab: EditorTab::Details,
            add_game_open: false,
            library: None,
            platform: None,
            selected: None,
            draft: Metadata::default(),
            filter: String::new(),
            gap_filter: GapFilter::All,
            sort: SortBy::Title,
            search_query: String::new(),
            matches: None,
            match_index: None,
            match_fields: [false; 7],
            release: None,
            release_checked: false,
            verified_manifest: None,
            update_progress: None,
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
            music_filter: MusicFilter::All,
            thumbs: thumbs::ThumbCache::new(ctx),
            mark,
            library_generation: 0,
            list_cache: None,
            all_cache: None,
        }
    }

    /// Open a stick passed on the command line, useful during development.
    pub fn open_path(&mut self, ctx: &Context, path: PathBuf) {
        self.load_library(ctx, path, None);
    }

    /// Reopen the stick from the previous session when the app starts without a
    /// path. A stale or missing folder is ignored and the welcome screen stays.
    pub fn open_last_library(&mut self, ctx: &Context) {
        if self.library.is_some() || self.pending.is_some() {
            return;
        }
        let Some(path) = last_library_path() else {
            return;
        };
        if is_stick_root(&path) {
            self.load_library(ctx, path, None);
        }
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
                    self.gap_filter = GapFilter::All;
                    self.library_mode = LibraryMode::Games;
                }
                let root = library.root.clone();
                self.library = Some(Arc::new(library));
                self.library_generation = self.library_generation.wrapping_add(1);
                self.list_cache = None;
                self.select(ctx, selected);
                self.status = notice;
                self.issues = None;
                self.bulk = None;
                self.migration_plan = None;
                self.music_rows = None;
                self.thumbs.clear();
                remember_library(&root);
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
                self.library_generation = self.library_generation.wrapping_add(1);
                self.list_cache = None;
                self.thumbs.clear();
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
                self.library_generation = self.library_generation.wrapping_add(1);
                self.list_cache = None;
                self.thumbs.clear();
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
                self.music_filter = default_music_filter(on_stick, available);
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

    fn reload_library(&mut self, ctx: &Context) {
        if self.pending.is_some() || !self.leave_game() {
            return;
        }
        if let Some(library) = self.library.clone() {
            self.load_library(ctx, library.root.clone(), self.selected.clone());
        }
    }

    fn close_library(&mut self, ctx: &Context) {
        if self.pending.is_some() || !self.leave_game() {
            return;
        }
        self.library = None;
        self.library_mode = LibraryMode::Games;
        self.select(ctx, None);
        self.status.clear();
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

    fn add_game_modal(&mut self, ctx: &Context) {
        if !self.add_game_open {
            return;
        }
        let Some(library) = self.library.clone() else {
            self.add_game_open = false;
            return;
        };
        let enabled = self.pending.is_none();
        let mut chosen = None;
        let mut cancel = false;
        let response = egui::Modal::new(egui::Id::new("add-game-platform")).show(ctx, |ui| {
            ui.set_width(430.0);
            ui.label(
                RichText::new("Add a game")
                    .family(theme::semibold())
                    .size(24.0)
                    .color(theme::TEXT),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new("Choose the platform first. You will pick its files or folder next.")
                    .size(14.0)
                    .color(theme::TEXT_2),
            );
            ui.add_space(12.0);
            egui::ScrollArea::vertical()
                .id_salt("add-game-platform-list")
                .max_height(360.0)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    for system in &library.systems {
                        let count = system.games.len();
                        let label = format!(
                            "{} · {count} {}",
                            system.name,
                            if count == 1 { "game" } else { "games" }
                        );
                        let icon = if system.layout == Layout::PlayStation {
                            ui::COMPACT_DISC
                        } else {
                            ui::SD_CARD
                        };
                        let button = egui::Button::new(ui::action_label(
                            Some(icon),
                            &label,
                            theme::TEXT,
                            13.0,
                            14.0,
                        ))
                        .corner_radius(egui::CornerRadius::same(18))
                        .min_size(egui::vec2(ui.available_width(), 36.0))
                        .fill(theme::SURFACE_2)
                        .stroke(egui::Stroke::new(1.0_f32, theme::LINE_STRONG));
                        if ui.add_enabled(enabled, button).clicked() {
                            chosen = Some(system.clone());
                        }
                    }
                });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui::button(ui, None, "Cancel", true, false).clicked() {
                    cancel = true;
                }
            });
        });
        if cancel || response.should_close() {
            self.add_game_open = false;
        }
        if let Some(system) = chosen {
            self.add_game_open = false;
            self.add_game(ctx, system);
        }
    }

    fn select(&mut self, _ctx: &Context, key: Option<String>) {
        let changed = self.selected != key;
        self.selected = key;
        if changed {
            self.editor_tab = EditorTab::Details;
        }
        let game = self.selected_game().cloned();
        self.draft = game
            .as_ref()
            .map(|game| game.metadata.clone())
            .unwrap_or_default();
        self.search_query = self.draft.title.clone();
        self.matches = None;
        self.match_index = None;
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
                    .inner_margin(egui::Margin::symmetric(16, 22)),
            )
            .show(ctx, |ui| {
                let available = ui.available_size();
                let body_height = (available.y - 112.0).max(0.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(available.x, body_height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("sidebar")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    if let Some(mark) = &self.mark {
                                        ui.add(
                                            egui::Image::new(mark)
                                                .fit_to_exact_size(egui::vec2(18.0, 31.0)),
                                        );
                                    }
                                    ui.label(
                                        RichText::new("LPSX")
                                            .family(theme::bold())
                                            .size(20.0)
                                            .color(theme::TEXT),
                                    );
                                });
                                ui.add_space(18.0);
                                let mut open = false;
                                let mut close = false;
                                ui::inset_frame().show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    if let Some(library) = self.library.clone() {
                                        let name = library
                                            .root
                                            .file_name()
                                            .map(|name| name.to_string_lossy().into_owned())
                                            .unwrap_or_else(|| {
                                                library.root.to_string_lossy().into_owned()
                                            });
                                        ui.horizontal(|ui| {
                                            ui::brand_icon(ui, ui::USB, 13.0, theme::ACCENT);
                                            ui.scope(|ui| {
                                                ui.set_max_width(
                                                    (ui.available_width() - 28.0).max(40.0),
                                                );
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(name)
                                                            .family(theme::medium())
                                                            .color(theme::TEXT),
                                                    )
                                                    .truncate(),
                                                );
                                            });
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui::icon_button(
                                                        ui,
                                                        ui::EJECT,
                                                        self.pending.is_none(),
                                                    )
                                                    .on_hover_text("Close stick")
                                                    .clicked()
                                                    {
                                                        close = true;
                                                    }
                                                },
                                            );
                                        });
                                        let mut details = Vec::new();
                                        if let Some(version) = &library.version {
                                            details.push(format!("LPSX {version}"));
                                        } else if library.has_eris {
                                            details.push("Project Eris".to_owned());
                                        } else if !library.has_lpsx {
                                            details.push("LPSX not installed".to_owned());
                                        }
                                        let games: usize = library
                                            .systems
                                            .iter()
                                            .map(|system| system.games.len())
                                            .sum();
                                        details.push(format!("{games} games"));
                                        ui.small(details.join(" · "));
                                    } else {
                                        ui.horizontal(|ui| {
                                            ui::brand_icon(ui, ui::USB, 13.0, theme::TEXT_3);
                                            ui.label(
                                                RichText::new("No stick open")
                                                    .family(theme::medium())
                                                    .color(theme::TEXT_2),
                                            );
                                        });
                                        ui.add_space(4.0);
                                        if ui::button(
                                            ui,
                                            Some(ui::FOLDER_OPEN),
                                            "Open USB folder",
                                            self.pending.is_none(),
                                            true,
                                        )
                                        .clicked()
                                        {
                                            open = true;
                                        }
                                    }
                                });
                                if open {
                                    self.open_folder(ctx);
                                } else if close {
                                    self.close_library(ctx);
                                }
                                ui.add_space(18.0);
                                for (view, code, label) in [
                                    (View::Library, ui::GAMEPAD, "Library"),
                                    (View::Tools, ui::TOOLS, "Tools"),
                                ] {
                                    let selected = if view == View::Library {
                                        self.view == View::Library
                                    } else {
                                        self.view != View::Library
                                    };
                                    if ui::nav_item(ui, code, label, selected).clicked() {
                                        self.view = view;
                                    }
                                }
                                ui.add_space(12.0);
                                if self.pending.is_some() {
                                    ui.horizontal(|ui| {
                                        ui.spinner();
                                        ui.label(
                                            RichText::new("Working…")
                                                .size(13.0)
                                                .color(theme::TEXT_2),
                                        );
                                    });
                                }
                                if !self.status.is_empty() {
                                    ui.label(RichText::new(&self.status).size(13.0).color(
                                        if self.error {
                                            theme::DANGER
                                        } else {
                                            theme::TEXT_2
                                        },
                                    ));
                                }
                            });
                    },
                );
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui::icon(ui, ui::GLOBE, 12.0, theme::TEXT_3);
                            ui.hyperlink_to(
                                RichText::new("lpsx.dev").size(13.0).color(theme::TEXT_3),
                                "https://lpsx.dev",
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().button_padding = egui::vec2(12.0, 6.0);
                                    if ui::small_button(ui, Some(ui::HEART), "Donate", true)
                                        .on_hover_text("Support LPSX with a donation on PayPal")
                                        .clicked()
                                    {
                                        ui.ctx().open_url(egui::OpenUrl::new_tab(
                                            "https://paypal.me/VictorCalderonOyarce",
                                        ));
                                    }
                                },
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            ui.label(RichText::new("Made by").size(11.5).color(theme::TEXT_3));
                            ui.hyperlink_to(
                                RichText::new("vcalderon.dev")
                                    .size(11.5)
                                    .color(theme::TEXT_3),
                                "https://vcalderon.dev",
                            );
                        });
                        ui.label(
                            RichText::new(concat!("LPSX Manager ", env!("CARGO_PKG_VERSION")))
                                .size(11.5)
                                .color(theme::TEXT_3),
                        );
                    });
                    ui.add_space(4.0);
                    ui.separator();
                });
            });
    }

    fn visible_indices(&mut self, system: &System) -> (Vec<usize>, GapCounts) {
        let platform = Some(system.id.clone());
        if let Some(cache) = &self.list_cache
            && cache.generation == self.library_generation
            && cache.platform == platform
            && cache.query == self.filter
            && cache.sort == self.sort
            && cache.gap == self.gap_filter
        {
            return (cache.indices.clone(), cache.counts);
        }
        let query = self.filter.trim().to_lowercase();
        let mut counts = GapCounts::default();
        let mut indices = Vec::new();
        for (index, game) in system.games.iter().enumerate() {
            let gaps = autofill::gaps(game);
            if !query.is_empty() {
                let haystack = format!(
                    "{} {} {}",
                    game.metadata.title, game.serial, game.metadata.publisher
                )
                .to_lowercase();
                if !haystack.contains(&query) {
                    continue;
                }
            }
            counts.all += 1;
            if gaps.contains(&"cover") {
                counts.cover += 1;
            }
            if gaps.contains(&"info") {
                counts.info += 1;
            }
            if gaps.contains(&"disc") {
                counts.disc += 1;
            }
            let matches_gap = match self.gap_filter {
                GapFilter::All => true,
                GapFilter::Cover => gaps.contains(&"cover"),
                GapFilter::Info => gaps.contains(&"info"),
                GapFilter::Disc => gaps.contains(&"disc"),
            };
            if !matches_gap {
                continue;
            }
            indices.push(index);
        }
        let sort = self.sort;
        let mut keyed = indices
            .into_iter()
            .map(|index| {
                let game = &system.games[index];
                let title = game.metadata.title.to_lowercase();
                let key = match sort {
                    SortBy::Title => title,
                    SortBy::Year => {
                        let year = if game.metadata.year.trim().is_empty() {
                            "9999".to_owned()
                        } else {
                            game.metadata.year.trim().to_owned()
                        };
                        format!("{year}|{title}")
                    }
                    SortBy::Publisher => {
                        let publisher = if game.metadata.publisher.trim().is_empty() {
                            "~".to_owned()
                        } else {
                            game.metadata.publisher.trim().to_lowercase()
                        };
                        format!("{publisher}|{title}")
                    }
                };
                (index, key)
            })
            .collect::<Vec<_>>();
        keyed.sort_by(|left, right| left.1.cmp(&right.1));
        let indices = keyed
            .into_iter()
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        self.list_cache = Some(ListCache {
            generation: self.library_generation,
            platform,
            query: self.filter.clone(),
            sort: self.sort,
            gap: self.gap_filter,
            indices: indices.clone(),
            counts,
        });
        (indices, counts)
    }

    fn all_game_indices(&mut self, library: &Library) -> (Vec<(usize, usize)>, GapCounts) {
        if let Some(cache) = &self.all_cache
            && cache.generation == self.library_generation
            && cache.query == self.filter
            && cache.sort == self.sort
            && cache.gap == self.gap_filter
        {
            return (cache.entries.clone(), cache.counts);
        }
        let query = self.filter.trim().to_lowercase();
        let mut counts = GapCounts::default();
        let mut entries = Vec::new();
        for (system_index, system) in library.systems.iter().enumerate() {
            for (game_index, game) in system.games.iter().enumerate() {
                let gaps = autofill::gaps(game);
                if !query.is_empty() {
                    let haystack = format!(
                        "{} {} {}",
                        game.metadata.title, game.serial, game.metadata.publisher
                    )
                    .to_lowercase();
                    if !haystack.contains(&query) {
                        continue;
                    }
                }
                counts.all += 1;
                if gaps.contains(&"cover") {
                    counts.cover += 1;
                }
                if gaps.contains(&"info") {
                    counts.info += 1;
                }
                if gaps.contains(&"disc") {
                    counts.disc += 1;
                }
                let matches_gap = match self.gap_filter {
                    GapFilter::All => true,
                    GapFilter::Cover => gaps.contains(&"cover"),
                    GapFilter::Info => gaps.contains(&"info"),
                    GapFilter::Disc => gaps.contains(&"disc"),
                };
                if !matches_gap {
                    continue;
                }
                entries.push((system_index, game_index));
            }
        }
        let sort = self.sort;
        let mut keyed = entries
            .into_iter()
            .map(|(system_index, game_index)| {
                let game = &library.systems[system_index].games[game_index];
                let title = game.metadata.title.to_lowercase();
                let key = match sort {
                    SortBy::Title => title,
                    SortBy::Year => {
                        let year = if game.metadata.year.trim().is_empty() {
                            "9999".to_owned()
                        } else {
                            game.metadata.year.trim().to_owned()
                        };
                        format!("{year}|{title}")
                    }
                    SortBy::Publisher => {
                        let publisher = if game.metadata.publisher.trim().is_empty() {
                            "~".to_owned()
                        } else {
                            game.metadata.publisher.trim().to_lowercase()
                        };
                        format!("{publisher}|{title}")
                    }
                };
                (system_index, game_index, key)
            })
            .collect::<Vec<_>>();
        keyed.sort_by(|left, right| left.2.cmp(&right.2));
        let entries = keyed
            .into_iter()
            .map(|(system_index, game_index, _)| (system_index, game_index))
            .collect::<Vec<_>>();
        self.all_cache = Some(AllCache {
            generation: self.library_generation,
            query: self.filter.clone(),
            sort,
            gap: self.gap_filter,
            entries: entries.clone(),
            counts,
        });
        (entries, counts)
    }

    fn tools_view(&mut self, ui: &mut egui::Ui) {
        ui::page_header(
            ui,
            ui::TOOLS,
            "TOOLS",
            "Tools",
            "The housekeeping tasks for your stick. They stay out of the way until you need them.",
        );
        let tools = [
            (
                View::Check,
                ui::STETHOSCOPE,
                "Library check",
                "Find missing files, broken paths and disc problems. Repair each finding in place.",
            ),
            (
                View::Bulk,
                ui::WAND,
                "Bulk autocomplete",
                "Fill empty info and covers in bulk. Only confident matches apply.",
            ),
            (
                View::Backup,
                ui::BOX_ARCHIVE,
                "Backup",
                "Copy the stick to a folder on this computer and verify every file.",
            ),
            (
                View::Migrate,
                ui::RIGHT_TO_BRACKET,
                "Migrate",
                "Bring games and saves from Eris, BleemSync, AutoBleem or RetroBoot.",
            ),
            (
                View::Updates,
                ui::CLOUD_ARROW_DOWN,
                "Update LPSX",
                "Check and install the latest LPSX release without losing saves, settings or games.",
            ),
        ];
        let gap = 16.0;
        let card_width = 300.0;
        let columns = (((ui.available_width() + gap) / (card_width + gap)).floor() as usize).max(1);
        let mut next = None;
        egui::ScrollArea::vertical()
            .id_salt("tools")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for row in tools.chunks(columns) {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for &(view, code, title, text) in row {
                            ui.allocate_ui_with_layout(
                                egui::vec2(card_width, 0.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui::card_frame().show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.set_min_height(185.0);
                                        ui.vertical(|ui| {
                                            ui::icon(ui, code, 18.0, theme::ACCENT);
                                            ui.add_space(8.0);
                                            ui.label(
                                                RichText::new(title)
                                                    .family(theme::semibold())
                                                    .size(20.0)
                                                    .color(theme::TEXT),
                                            );
                                            ui.add_space(4.0);
                                            ui.label(
                                                RichText::new(text).size(14.0).color(theme::TEXT_2),
                                            );
                                            ui.add_space(12.0);
                                            if ui::small_button(
                                                ui,
                                                None,
                                                "Open",
                                                self.pending.is_none(),
                                            )
                                            .clicked()
                                            {
                                                next = Some(view);
                                            }
                                        });
                                    });
                                },
                            );
                        }
                    });
                    ui.add_space(gap);
                }
            });
        if let Some(view) = next {
            self.view = view;
        }
    }

    fn library_view(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        let Some(library) = self.library.clone() else {
            ui::page_header(
                ui,
                ui::GAMEPAD,
                "LIBRARY MANAGER",
                "Open your LPSX stick.",
                "Plug the PlayStation Classic’s USB stick into this computer and choose its root folder — the one with lpsx/ and games/. Everything is read and written on your machine.",
            );
            let mut open = false;
            ui::card_frame().show(ui, |ui| {
                ui.set_max_width(680.0);
                ui.label(
                    RichText::new("No stick is open yet.")
                        .family(theme::medium())
                        .size(18.0)
                        .color(theme::TEXT),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Choose the folder that contains lpsx/ and games/. The manager reads and writes it on this computer.",
                    )
                    .color(theme::TEXT_2),
                );
                ui.add_space(14.0);
                if ui::button(
                    ui,
                    Some(ui::FOLDER_OPEN),
                    "Open USB folder",
                    self.pending.is_none(),
                    true,
                )
                .clicked()
                {
                    open = true;
                }
            });
            ui.add_space(16.0);
            let tips = [
                (
                    ui::BOX_ARCHIVE,
                    "Back it up first",
                    "Every file is read back and checked after writing, but a failing stick can still corrupt other files.",
                ),
                (
                    ui::EJECT,
                    "Eject before unplugging",
                    "Pulling the stick out while the manager is writing can damage the last files written.",
                ),
                (
                    ui::FOLDER_OPEN,
                    "Choose the root folder",
                    "The manager reads and writes the folder directly, without uploading anything.",
                ),
            ];
            let gap = 16.0;
            let card_width = ((ui.available_width() - gap * 2.0) / 3.0).clamp(230.0, 340.0);
            let columns =
                (((ui.available_width() + gap) / (card_width + gap)).floor() as usize).max(1);
            for row in tips.chunks(columns) {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for &(code, title, text) in row {
                        ui.allocate_ui_with_layout(
                            egui::vec2(card_width, 0.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui::card_frame().show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.set_min_height(150.0);
                                    ui.vertical(|ui| {
                                        ui::icon(ui, code, 18.0, theme::TEXT);
                                        ui.add_space(10.0);
                                        ui.label(
                                            RichText::new(title)
                                                .family(theme::medium())
                                                .color(theme::TEXT),
                                        );
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new(text).size(14.0).color(theme::TEXT_2),
                                        );
                                    });
                                });
                            },
                        );
                    }
                });
                ui.add_space(gap);
            }
            if open {
                self.open_folder(ctx);
            }
            return;
        };
        let mut reload = false;
        let mut close = false;
        let pending_actions = self.pending.is_none();
        if ui.available_width() < 620.0 {
            library_summary(ui, &library);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui::button(ui, Some(ui::ROTATE_RIGHT), "Reload", pending_actions, false)
                    .clicked()
                {
                    reload = true;
                }
                if ui::button(ui, Some(ui::CLOSE), "Close", pending_actions, false).clicked() {
                    close = true;
                }
            });
        } else {
            ui.horizontal(|ui| {
                library_summary(ui, &library);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui::button(ui, Some(ui::CLOSE), "Close", pending_actions, false).clicked() {
                        close = true;
                    }
                    ui.add_space(4.0);
                    if ui::button(ui, Some(ui::ROTATE_RIGHT), "Reload", pending_actions, false)
                        .clicked()
                    {
                        reload = true;
                    }
                });
            });
        }
        ui.add_space(6.0);
        if close {
            self.close_library(ctx);
            return;
        }
        if reload {
            self.reload_library(ctx);
            return;
        }
        let mut next_mode = self.library_mode;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if ui::section_tab(
                ui,
                ui::GAMEPAD,
                "Games",
                self.library_mode == LibraryMode::Games,
            )
            .clicked()
            {
                next_mode = LibraryMode::Games;
            }
            if ui::section_tab(
                ui,
                ui::MUSIC,
                "Music",
                self.library_mode == LibraryMode::Music,
            )
            .clicked()
            {
                next_mode = LibraryMode::Music;
            }
        });
        if next_mode != self.library_mode {
            self.library_mode = next_mode;
            if self.library_mode == LibraryMode::Music && self.music_rows.is_none() {
                self.run_music(ctx);
            }
        }
        if self.library_mode == LibraryMode::Music {
            ui.add_space(10.0);
            self.music_view(ui, ctx);
            return;
        }
        ui.add_space(6.0);
        if library.systems.is_empty() {
            ui::empty_state(
                ui,
                ui::CIRCLE_INFO,
                "No games found on this stick",
                "LPSX is installed but declares no platforms. Reinstall it from Updates or choose another USB folder.",
            );
            return;
        }

        let active = self
            .platform
            .as_deref()
            .and_then(|id| library.systems.iter().find(|system| system.id == id));
        let total_games: usize = library
            .systems
            .iter()
            .map(|system| system.games.len())
            .sum();
        let mut next_platform: Option<Option<String>> = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            if ui::tab(ui, "All", total_games, active.is_none()).clicked() {
                next_platform = Some(None);
            }
            for platform in &library.systems {
                let selected = active.is_some_and(|system| system.id == platform.id);
                if ui::tab(ui, &platform.name, platform.games.len(), selected).clicked() {
                    next_platform = Some(Some(platform.id.clone()));
                }
            }
        });
        if let Some(next) = next_platform
            && next != self.platform
            && self.pending.is_none()
            && self.leave_game()
        {
            self.platform = next;
            self.select(ctx, None);
            return;
        }

        ui.add_space(4.0);
        let mut add_game_open = false;
        if ui.available_width() >= 820.0 {
            ui.horizontal(|ui| {
                let search_width = (ui.available_width() - 390.0).clamp(220.0, 440.0);
                ui::search_input(ui, &mut self.filter, search_width);
                ui.add_space(4.0);
                egui::ComboBox::from_id_salt("sort")
                    .width(135.0)
                    .selected_text(self.sort.label())
                    .show_ui(ui, |ui| {
                        for sort in [SortBy::Title, SortBy::Year, SortBy::Publisher] {
                            ui.selectable_value(&mut self.sort, sort, sort.label());
                        }
                    });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui::button(
                        ui,
                        Some(ui::PLUS),
                        "Add game",
                        self.pending.is_none() && self.selected.is_none(),
                        false,
                    )
                    .clicked()
                    {
                        add_game_open = true;
                    }
                });
            });
        } else {
            ui.horizontal(|ui| {
                let search_width = (ui.available_width() - 145.0).max(140.0);
                ui::search_input(ui, &mut self.filter, search_width);
                if ui::button(
                    ui,
                    Some(ui::PLUS),
                    "Add game",
                    self.pending.is_none() && self.selected.is_none(),
                    false,
                )
                .clicked()
                {
                    add_game_open = true;
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("sort")
                    .width(135.0)
                    .selected_text(self.sort.label())
                    .show_ui(ui, |ui| {
                        for sort in [SortBy::Title, SortBy::Year, SortBy::Publisher] {
                            ui.selectable_value(&mut self.sort, sort, sort.label());
                        }
                    });
            });
        }
        if add_game_open {
            self.add_game_open = true;
        }
        let Some(active) = active else {
            self.all_games_view(ui, ctx, &library);
            return;
        };

        let (indices, counts) = self.visible_indices(active);
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
            for filter in [
                GapFilter::All,
                GapFilter::Cover,
                GapFilter::Info,
                GapFilter::Disc,
            ] {
                let count = counts.count(filter);
                if filter != GapFilter::All && count == 0 {
                    continue;
                }
                if ui::chip(
                    ui,
                    filter.label(active.layout == Layout::Apps),
                    count,
                    self.gap_filter == filter,
                )
                .clicked()
                {
                    self.gap_filter = filter;
                }
            }
        });
        ui.add_space(2.0);
        let layout_description = match active.layout {
            Layout::PlayStation => format!(
                "one folder per game with a Game.ini ({})",
                active.extensions.join(", ")
            ),
            Layout::Apps => "one folder per app with an app.ini".to_owned(),
            Layout::Files => format!("one file per game ({})", active.extensions.join(", ")),
        };
        ui.label(
            RichText::new(format!("{} · {layout_description}", active.dir.display()))
                .monospace()
                .size(12.0)
                .color(theme::TEXT_3),
        );
        if indices.is_empty() {
            if !self.filter.trim().is_empty() || self.gap_filter != GapFilter::All {
                ui::empty_state(
                    ui,
                    ui::SEARCH,
                    "Nothing matches.",
                    "Try a different search, platform or filter.",
                );
            } else if active.layout == Layout::Apps {
                ui::empty_state(
                    ui,
                    ui::BOX_ARCHIVE,
                    "No apps yet.",
                    &format!(
                        "Each app is a folder with an app.ini in {}.",
                        active.dir.display()
                    ),
                );
            } else {
                ui::empty_state(
                    ui,
                    ui::GAMEPAD,
                    "No games on this platform yet.",
                    "Add a game to this platform or choose another tab.",
                );
            }
            return;
        }

        let available = (ui.available_width() - 18.0).max(150.0);
        let gap = 16.0;
        let columns = (((available + gap) / (150.0 + gap)).floor() as usize).max(1);
        let card_width = ((available - columns.saturating_sub(1) as f32 * gap) / columns as f32)
            .clamp(150.0, 190.0);
        let card_height = ui::game_card_height(card_width, active.cover_aspect);
        let rows = indices.len().div_ceil(columns);
        let selected_key = self.selected.clone();
        let pending = self.pending.is_some();
        let media_icon = if active.media_art == "disc" {
            ui::COMPACT_DISC
        } else {
            ui::SD_CARD
        };
        let mut chosen = None;
        let thumbs = &mut self.thumbs;
        ui.spacing_mut().item_spacing.y = 18.0;
        egui::ScrollArea::vertical()
            .id_salt("games")
            .auto_shrink([false, false])
            .show_rows(ui, card_height, rows, |ui, range| {
                for row in range {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for column in 0..columns {
                            let position = row * columns + column;
                            let Some(&index) = indices.get(position) else {
                                break;
                            };
                            let Some(game) = active.games.get(index) else {
                                continue;
                            };
                            let state = thumbs.get(game, active.cover_aspect);
                            let (texture, loading) = match &state {
                                thumbs::ThumbState::Ready(texture) => (Some(texture), false),
                                thumbs::ThumbState::Loading => (None, true),
                                thumbs::ThumbState::Missing => (None, false),
                            };
                            let selected = selected_key.as_deref() == Some(game.key.as_str());
                            let meta = [
                                game.metadata.year.as_str(),
                                game.metadata.publisher.as_str(),
                            ]
                            .into_iter()
                            .filter(|value| !value.trim().is_empty())
                            .collect::<Vec<_>>()
                            .join(" · ");
                            let missing_info = autofill::gaps(game).contains(&"info");
                            let response = ui::game_card(
                                ui,
                                ui::GameCard {
                                    width: card_width,
                                    aspect: active.cover_aspect,
                                    title: &game.metadata.title,
                                    meta: &meta,
                                    texture,
                                    loading,
                                    selected,
                                    enabled: !pending,
                                    native: game.native,
                                    missing: game.missing_content,
                                    missing_info,
                                    media_icon,
                                },
                            );
                            if response.clicked() && !selected {
                                chosen = Some(game.key.clone());
                            }
                        }
                    });
                }
            });
        if let Some(key) = chosen
            && self.leave_game()
        {
            self.select(ctx, Some(key));
        }
    }

    fn all_games_view(&mut self, ui: &mut egui::Ui, ctx: &Context, library: &Library) {
        let (entries, counts) = self.all_game_indices(library);
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
            for filter in [
                GapFilter::All,
                GapFilter::Cover,
                GapFilter::Info,
                GapFilter::Disc,
            ] {
                let count = counts.count(filter);
                if filter != GapFilter::All && count == 0 {
                    continue;
                }
                if ui::chip(ui, filter.label(false), count, self.gap_filter == filter).clicked() {
                    self.gap_filter = filter;
                }
            }
        });
        ui.add_space(2.0);
        let summary = if self.filter.trim().is_empty() && self.gap_filter == GapFilter::All {
            format!("All platforms · {} games", entries.len())
        } else {
            format!("All platforms · {} matches", entries.len())
        };
        ui.label(
            RichText::new(summary)
                .monospace()
                .size(12.0)
                .color(theme::TEXT_3),
        );
        if entries.is_empty() {
            if !self.filter.trim().is_empty() || self.gap_filter != GapFilter::All {
                ui::empty_state(
                    ui,
                    ui::SEARCH,
                    "Nothing matches.",
                    "Try a different search, platform or filter.",
                );
            } else {
                ui::empty_state(
                    ui,
                    ui::GAMEPAD,
                    "No games on this stick yet.",
                    "Add a game or choose a platform tab to see its files.",
                );
            }
            return;
        }
        let selected_key = self.selected.clone();
        let thumbs = &mut self.thumbs;
        let mut chosen = None;
        ui.spacing_mut().item_spacing.y = 8.0;
        egui::ScrollArea::vertical()
            .id_salt("all-games")
            .auto_shrink([false, false])
            .show_rows(ui, 84.0, entries.len(), |ui, range| {
                for index in range {
                    let (system_index, game_index) = entries[index];
                    let system = &library.systems[system_index];
                    let game = &system.games[game_index];
                    let state = thumbs.get(game, system.cover_aspect);
                    let selected = selected_key.as_deref() == Some(game.key.as_str());
                    let frame = ui::inset_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height(56.0);
                        ui.horizontal(|ui| {
                            ui.allocate_ui_with_layout(
                                egui::vec2(80.0, 56.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| match &state {
                                    thumbs::ThumbState::Ready(texture) => {
                                        ui.add(
                                            egui::Image::new(texture)
                                                .max_size(egui::vec2(76.0, 52.0))
                                                .corner_radius(egui::CornerRadius::same(8)),
                                        );
                                    }
                                    thumbs::ThumbState::Loading => {
                                        ui.spinner();
                                    }
                                    thumbs::ThumbState::Missing => {
                                        ui::icon(ui, ui::IMAGE, 16.0, theme::TEXT_3);
                                    }
                                },
                            );
                            ui.vertical(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&game.metadata.title)
                                            .family(theme::medium())
                                            .size(16.0)
                                            .color(theme::TEXT),
                                    )
                                    .truncate(),
                                );
                                let mut meta = vec![system.name.as_str()];
                                for part in [
                                    game.metadata.year.as_str(),
                                    game.metadata.publisher.as_str(),
                                ] {
                                    if !part.trim().is_empty() {
                                        meta.push(part);
                                    }
                                }
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(meta.join(" · "))
                                            .size(12.5)
                                            .color(theme::TEXT_3),
                                    )
                                    .truncate(),
                                );
                            });
                        });
                    });
                    let response = ui.interact(
                        frame.response.rect,
                        ui.id().with(("all-game-row", index)),
                        egui::Sense::click(),
                    );
                    if response.hovered() || selected {
                        ui.painter().rect_stroke(
                            frame.response.rect,
                            egui::CornerRadius::same(14),
                            egui::Stroke::new(
                                if selected { 2.0_f32 } else { 1.0_f32 },
                                if selected {
                                    theme::FOCUS
                                } else {
                                    theme::GLASS_EDGE_STRONG
                                },
                            ),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if response.clicked() && !selected {
                        chosen = Some(game.key.clone());
                    }
                    response.on_hover_cursor(egui::CursorIcon::PointingHand);
                }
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
        let cover_aspect = system.as_ref().map_or(1.0, |system| system.cover_aspect);
        let cover_state = self.thumbs.get(&game, cover_aspect);
        let mut close_editor = false;
        egui::SidePanel::right("editor")
            .default_width(390.0)
            .width_range(300.0..=470.0)
            .frame(
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .stroke(egui::Stroke::new(1.0_f32, theme::GLASS_EDGE))
                    .inner_margin(egui::Margin::symmetric(18, 18)),
            )
            .show(ctx, |ui| {
                ui.add_enabled_ui(self.pending.is_none(), |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui::icon(ui, ui::GAMEPAD, 12.0, theme::TEXT_3);
                                ui.label(
                                    RichText::new("GAME")
                                        .family(theme::medium())
                                        .size(12.0)
                                        .color(theme::TEXT_3),
                                );
                            });
                            ui.heading(&game.metadata.title);
                            let mut meta_parts = Vec::new();
                            for part in [
                                game.metadata.year.as_str(),
                                game.metadata.publisher.as_str(),
                                game.metadata.developer.as_str(),
                                game.metadata.genre.as_str(),
                            ] {
                                if !part.trim().is_empty() {
                                    meta_parts.push(part);
                                }
                            }
                            if let Some(system) = &system {
                                meta_parts.push(system.name.as_str());
                            }
                            if meta_parts.is_empty() {
                                ui.label(
                                    RichText::new("No metadata yet")
                                        .size(13.0)
                                        .color(theme::TEXT_3),
                                );
                            } else {
                                ui.label(
                                    RichText::new(meta_parts.join(" · "))
                                        .size(13.0)
                                        .color(theme::TEXT_2),
                                );
                            }
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui::small_button(ui, Some(ui::CLOSE), "Close", true).clicked() {
                                close_editor = true;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if ui::section_tab(
                            ui,
                            ui::CIRCLE_INFO,
                            "Details",
                            self.editor_tab == EditorTab::Details,
                        )
                        .clicked()
                        {
                            self.editor_tab = EditorTab::Details;
                        }
                        if ui::section_tab(
                            ui,
                            ui::IMAGE,
                            "Artwork",
                            self.editor_tab == EditorTab::Artwork,
                        )
                        .clicked()
                        {
                            self.editor_tab = EditorTab::Artwork;
                        }
                    });
                    ui.add_space(4.0);
                    let tab = match self.editor_tab {
                        EditorTab::Details => "details",
                        EditorTab::Artwork => "artwork",
                    };
                    egui::ScrollArea::vertical()
                        .id_salt((game.key.as_str(), tab))
                        .show(ui, |ui| match self.editor_tab {
                            EditorTab::Details => {
                                ui::text_field(ui, "Title", &mut self.draft.title);
                                ui::text_field(ui, "Publisher", &mut self.draft.publisher);
                                ui::text_field(ui, "Developer", &mut self.draft.developer);
                                ui.horizontal(|ui| {
                                    ui::text_field(ui, "Year", &mut self.draft.year);
                                    ui::text_field(ui, "Players", &mut self.draft.players);
                                });
                                ui::text_field(ui, "Genre", &mut self.draft.genre);
                                ui.label("Description");
                                ui.add(
                                    egui::TextEdit::multiline(&mut self.draft.description)
                                        .desired_rows(4)
                                        .desired_width(f32::INFINITY),
                                );
                                ui.add_space(4.0);
                                ui.separator();
                                ui.horizontal(|ui| {
                                    if ui::button(
                                        ui,
                                        Some(ui::SAVE),
                                        "Save to USB",
                                        self.dirty(),
                                        true,
                                    )
                                    .clicked()
                                    {
                                        self.save_metadata(ctx, game.clone());
                                    }
                                    if ui::button(
                                        ui,
                                        Some(ui::CLOSE),
                                        "Discard edits",
                                        self.dirty(),
                                        false,
                                    )
                                    .clicked()
                                    {
                                        self.draft = game.metadata.clone();
                                    }
                                });
                                ui.add_space(8.0);
                                egui::CollapsingHeader::new("Find information online")
                                    .default_open(false)
                                    .show(ui, |ui| {
                                        self.search(ui, ctx, &game);
                                    });
                                egui::CollapsingHeader::new("USB files")
                                    .default_open(false)
                                    .show(ui, |ui| {
                                        ui.label(format!("Folder · {}", game.dir.display()));
                                        for file in &game.content {
                                            ui.label(file.display().to_string());
                                        }
                                    });
                                ui.add_space(8.0);
                                ui.separator();
                                if ui::danger_button(
                                    ui,
                                    Some(ui::TRASH),
                                    "Remove game from USB",
                                    self.pending.is_none(),
                                )
                                .clicked()
                                    && self.leave_game()
                                {
                                    self.confirm_remove = Some(game.clone());
                                }
                            }
                            EditorTab::Artwork => {
                                let mut set_kind = None;
                                let mut remove_kind = None;
                                if let Some(system) = &system {
                                    for kind in [
                                        ArtKind::Cover,
                                        ArtKind::Background,
                                        ArtKind::MediaArt,
                                        ArtKind::Logo,
                                    ] {
                                        if ops::art_path(&game, system, kind).is_none() {
                                            continue;
                                        }
                                        let path = match kind {
                                            ArtKind::Cover => game.cover.as_ref(),
                                            ArtKind::Background => game.background.as_ref(),
                                            ArtKind::MediaArt => game.media_art.as_ref(),
                                            ArtKind::Logo => game.logo.as_ref(),
                                        };
                                        ui::inset_frame().show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(kind.label())
                                                        .family(theme::medium())
                                                        .size(16.0)
                                                        .color(theme::TEXT),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if ops::has_art(&game, kind)
                                                            && ui::small_button(
                                                                ui,
                                                                Some(ui::TRASH),
                                                                "Remove",
                                                                self.pending.is_none(),
                                                            )
                                                            .clicked()
                                                        {
                                                            remove_kind = Some(kind);
                                                        }
                                                        if ui::small_button(
                                                            ui,
                                                            Some(ui::IMAGE),
                                                            "Set",
                                                            self.pending.is_none(),
                                                        )
                                                        .clicked()
                                                        {
                                                            set_kind = Some(kind);
                                                        }
                                                    },
                                                );
                                            });
                                            ui.add_space(6.0);
                                            let width = ui.available_width();
                                            if kind == ArtKind::Cover {
                                                art_preview(
                                                    ui,
                                                    &cover_state,
                                                    egui::vec2(width.min(184.0), 200.0),
                                                    "No cover yet",
                                                );
                                            } else {
                                                let (fit, display, empty) = match kind {
                                                    ArtKind::Background => (
                                                        [420, 260],
                                                        egui::vec2(width.min(320.0), 185.0),
                                                        "No background yet",
                                                    ),
                                                    ArtKind::MediaArt => (
                                                        [160, 160],
                                                        egui::vec2(width.min(120.0), 120.0),
                                                        "No disc or cartridge art yet",
                                                    ),
                                                    ArtKind::Logo => (
                                                        [420, 160],
                                                        egui::vec2(width.min(300.0), 110.0),
                                                        "No logo yet",
                                                    ),
                                                    ArtKind::Cover => unreachable!(),
                                                };
                                                if let Some(path) = path {
                                                    let state = self.thumbs.preview(
                                                        &format!(
                                                            "art:{}:{}",
                                                            game.key,
                                                            kind.label()
                                                        ),
                                                        path,
                                                        fit,
                                                    );
                                                    art_preview(ui, &state, display, empty);
                                                } else {
                                                    art_preview(
                                                        ui,
                                                        &thumbs::ThumbState::Missing,
                                                        display,
                                                        empty,
                                                    );
                                                }
                                            }
                                        });
                                        ui.add_space(8.0);
                                    }
                                }
                                if let Some(kind) = remove_kind {
                                    if self.leave_game() {
                                        self.remove_art(ctx, game.clone(), kind);
                                    }
                                } else if let Some(kind) = set_kind
                                    && self.leave_game()
                                    && let Some(path) = rfd::FileDialog::new()
                                        .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
                                        .pick_file()
                                    && let Some(system) = system.clone()
                                {
                                    self.set_art(ctx, game.clone(), system, kind, move || {
                                        read_image(&path)
                                    });
                                }
                                ui.add_space(2.0);
                                ui.label(
                                    RichText::new(
                                        "Artwork changes are written to the stick immediately.",
                                    )
                                    .size(12.5)
                                    .color(theme::TEXT_3),
                                );
                            }
                        });
                });
            });
        if close_editor && self.leave_game() {
            self.select(ctx, None);
        }
    }

    fn search(&mut self, ui: &mut egui::Ui, ctx: &Context, game: &Game) {
        ui.add(egui::TextEdit::singleline(&mut self.search_query).hint_text("Game title"));
        if ui::button(
            ui,
            Some(ui::SEARCH),
            "Search",
            self.pending.is_none(),
            false,
        )
        .clicked()
        {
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
                        && ui::small_button(
                            ui,
                            Some(ui::IMAGE),
                            "Use cover from this result",
                            self.pending.is_none(),
                        )
                        .clicked()
                    {
                        art = Some((ArtKind::Cover, url));
                    }
                    if ops::art_path(game, system, ArtKind::Logo).is_some()
                        && let Some(url) = result.logo_url(&system.id)
                        && ui::small_button(
                            ui,
                            Some(ui::IMAGE),
                            "Use logo from this result",
                            self.pending.is_none(),
                        )
                        .clicked()
                    {
                        art = Some((ArtKind::Logo, url));
                    }
                    if ops::art_path(game, system, ArtKind::Background).is_some() {
                        for (label, url) in result.background_urls(&system.id) {
                            if ui::small_button(
                                ui,
                                Some(ui::IMAGE),
                                &format!("Use {label} as background"),
                                self.pending.is_none(),
                            )
                            .clicked()
                            {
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
                    if ui::small_button(
                        ui,
                        Some(ui::CHECK),
                        if all_selected {
                            "Clear selection"
                        } else {
                            "Select all"
                        },
                        true,
                    )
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
                    if ui::button(
                        ui,
                        Some(ui::CHECK),
                        "Copy selected fields into editor",
                        self.match_fields.iter().any(|&selected| selected),
                        false,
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

    fn start_update(&mut self, ctx: &Context, library: Library, release: services::Release) {
        if self.pending.is_some() {
            return;
        }
        let progress = Arc::new(Mutex::new(UpdateProgress::new()));
        self.update_progress = Some(progress.clone());
        self.verified_manifest = None;
        let root = library.root.clone();
        let selected = self.selected.clone();
        let worker_ctx = ctx.clone();
        let progress_for_log = progress.clone();
        let progress_for_bytes = progress.clone();
        let ctx_for_log = worker_ctx.clone();
        let ctx_for_bytes = worker_ctx.clone();
        let started = std::time::Instant::now();
        self.start(ctx, "Installing or updating LPSX…", move || {
            update_log(&progress, started, &format!("Target: {}", release.tag));
            worker_ctx.request_repaint();
            let mut last_quarter = 0_u8;
            let outcome = update::apply_update_logged(
                &library,
                &release,
                move |done, total| {
                    if let Ok(mut progress) = progress_for_bytes.lock() {
                        progress.done = done;
                        progress.total = total;
                        if total > 0 {
                            let quarter = ((done.saturating_mul(4) / total).min(4)) as u8;
                            if quarter > last_quarter {
                                last_quarter = quarter;
                                progress.log(format!(
                                    "[{:5.1}s] Downloaded {}% ({:.1} / {:.1} MiB)",
                                    started.elapsed().as_secs_f64(),
                                    quarter * 25,
                                    done as f64 / 1048576.0,
                                    total as f64 / 1048576.0
                                ));
                            }
                        }
                    }
                    ctx_for_bytes.request_repaint();
                },
                move |line| {
                    update_log(&progress_for_log, started, line);
                    ctx_for_log.request_repaint();
                },
            )
            .and_then(|notice| {
                Ok(Loaded::Library {
                    library: Library::open(root)?,
                    selected,
                    notice,
                })
            });
            match &outcome {
                Ok(_) => {
                    if let Ok(mut progress) = progress.lock() {
                        progress.log(format!(
                            "[{:5.1}s] Update complete.",
                            started.elapsed().as_secs_f64()
                        ));
                        progress.running = false;
                        progress.success = Some(true);
                    }
                }
                Err(error) => {
                    update_log(&progress, started, &format!("Error: {error}"));
                    if let Ok(mut progress) = progress.lock() {
                        progress.running = false;
                        progress.success = Some(false);
                    }
                }
            }
            worker_ctx.request_repaint();
            outcome
        });
    }

    fn updates(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        ui::page_header(
            ui,
            ui::CLOUD_ARROW_DOWN,
            "UPDATE LPSX",
            "Update LPSX",
            "Check the latest release, verify its manifest and install it on this stick. Saves, settings and games are preserved.",
        );
        let installed = self
            .library
            .as_ref()
            .and_then(|library| library.version.clone());
        let release = self.release.clone();
        let verified_count = self
            .verified_manifest
            .as_ref()
            .map(|manifest| manifest.files.len());
        let progress = self.update_progress.clone();
        let snapshot = update_snapshot(&progress);
        let pending = self.pending.is_none();
        let checked = self.release_checked;
        let library = self.library.clone();
        let mut check = false;
        let mut verify = false;
        let mut install = false;
        egui::ScrollArea::vertical()
            .id_salt("update-panel")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui::card_frame().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui::icon(ui, ui::CLOUD_ARROW_DOWN, 17.0, theme::ACCENT);
                        ui.label(
                            RichText::new("LPSX update & install")
                                .family(theme::semibold())
                                .size(18.0)
                                .color(theme::TEXT),
                        );
                    });
                    ui.add_space(2.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(
                            RichText::new("Installed")
                                .size(13.0)
                                .color(theme::TEXT_3),
                        );
                        match &installed {
                            Some(version) => {
                                ui.label(
                                    RichText::new(format!("LPSX {version}"))
                                        .family(theme::medium())
                                        .color(theme::TEXT),
                                );
                            }
                            None => {
                                ui.label(
                                    RichText::new("LPSX is not installed")
                                        .color(theme::TEXT_2),
                                );
                            }
                        }
                        if let Some(release) = &release {
                            ui.label(RichText::new("·").color(theme::TEXT_3));
                            ui.label(
                                RichText::new(format!("Latest v{}", release.version))
                                    .family(theme::medium())
                                    .color(theme::TEXT),
                            );
                            let up_to_date = installed.as_deref().is_some_and(|version| {
                                version.trim_start_matches('v') == release.version
                            });
                            let (code, label, color) = if up_to_date {
                                (ui::CHECK, "Up to date", theme::OK)
                            } else {
                                (ui::DOWNLOAD, "Update available", theme::ACCENT)
                            };
                            ui::icon(ui, code, 12.0, color);
                            ui.label(RichText::new(label).size(13.0).color(color));
                        }
                    });
                    ui.add_space(8.0);
                    if let Some(release) = &release {
                        ui::inset_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            if !release.name.is_empty() {
                                ui.label(
                                    RichText::new(&release.name)
                                        .family(theme::medium())
                                        .color(theme::TEXT),
                                );
                            }
                            if let Ok(url) = url::Url::parse(&release.html_url)
                                && url.scheme() == "https"
                                && url.host_str() == Some("github.com")
                            {
                                ui.horizontal(|ui| {
                                    ui::icon(ui, ui::ARROW_UP_RIGHT, 12.0, theme::TEXT_3);
                                    ui.hyperlink_to(
                                        format!("Open {} on GitHub", release.tag),
                                        url.as_str(),
                                    );
                                });
                            }
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                if let Some(asset) = &release.asset {
                                    ui.small(format!(
                                        "{} · {} MiB",
                                        asset.name,
                                        asset.size / 1024 / 1024
                                    ));
                                }
                                if release.manifest.is_some() {
                                    ui.small("Manifest available");
                                } else {
                                    ui.small("No manifest available");
                                }
                                if let Some(count) = verified_count {
                                    ui.horizontal(|ui| {
                                        ui::icon(ui, ui::CHECK, 12.0, theme::OK);
                                        ui.small(format!("Verified {count} files"));
                                    });
                                }
                            });
                        });
                    } else if checked {
                        ui::inset_frame().show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui::icon(ui, ui::CIRCLE_INFO, 14.0, theme::TEXT_3);
                                ui.label(
                                    RichText::new("No LPSX release is available.")
                                        .color(theme::TEXT_2),
                                );
                            });
                        });
                    } else {
                        ui.label(
                            RichText::new(
                                "Check the public release service to see whether an update is available.",
                            )
                            .color(theme::TEXT_2),
                        );
                    }
                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        let check_label = if release.is_some() {
                            "Check again"
                        } else {
                            "Check latest release"
                        };
                        if ui::button(
                            ui,
                            Some(ui::ARROWS_ROTATE),
                            check_label,
                            pending,
                            release.is_none(),
                        )
                        .clicked()
                        {
                            check = true;
                        }
                        if release.is_some()
                            && ui::button(
                                ui,
                                Some(ui::CHECK),
                                "Verify release manifest",
                                pending
                                    && release
                                        .as_ref()
                                        .is_some_and(|release| release.manifest.is_some()),
                                false,
                            )
                            .clicked()
                        {
                            verify = true;
                        }
                        if release.is_some()
                            && ui::button(
                                ui,
                                Some(ui::CLOUD_ARROW_DOWN),
                                "Install or update on this USB stick",
                                pending
                                    && release
                                        .as_ref()
                                        .is_some_and(|release| release.manifest.is_some()),
                                true,
                            )
                            .clicked()
                        {
                            install = true;
                        }
                    });
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui::icon(ui, ui::ARROWS_ROTATE, 13.0, theme::TEXT_3);
                        ui.label(
                            RichText::new("Progress")
                                .family(theme::medium())
                                .color(theme::TEXT),
                        );
                        if snapshot.as_ref().is_some_and(|snapshot| snapshot.running) {
                            ui.spinner();
                        }
                    });
                    if let Some(snapshot) = &snapshot {
                        let fraction = if snapshot.total > 0 {
                            (snapshot.done as f32 / snapshot.total as f32).clamp(0.0, 1.0)
                        } else if snapshot.success == Some(true) {
                            1.0
                        } else {
                            0.0
                        };
                        let color = if snapshot.success == Some(false) {
                            theme::DANGER
                        } else if snapshot.success == Some(true) {
                            theme::OK
                        } else {
                            theme::ACCENT
                        };
                        let status = if snapshot.running && snapshot.total > 0 {
                            format!(
                                "Downloading {:.1} / {:.1} MiB",
                                snapshot.done as f64 / 1048576.0,
                                snapshot.total as f64 / 1048576.0
                            )
                        } else {
                            snapshot.status.clone()
                        };
                        let percent = if snapshot.total > 0 {
                            format!("{:.0}%", fraction * 100.0)
                        } else if snapshot.success == Some(true) {
                            "100%".to_owned()
                        } else {
                            String::new()
                        };
                        let text_color = if snapshot.success == Some(false) {
                            theme::DANGER
                        } else if snapshot.success == Some(true) {
                            theme::OK
                        } else {
                            theme::TEXT_2
                        };
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(status).size(14.0).color(text_color));
                            if !percent.is_empty() {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(percent)
                                                .family(theme::medium())
                                                .size(13.0)
                                                .color(color),
                                        );
                                    },
                                );
                            }
                        });
                        ui::progress(ui, fraction, color);
                    } else {
                        ui.label(
                            RichText::new("No update has been started in this session.")
                                .size(14.0)
                                .color(theme::TEXT_3),
                        );
                        ui::progress(ui, 0.0, theme::ACCENT);
                    }
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui::icon(ui, ui::TERMINAL, 13.0, theme::TEXT_3);
                        ui.label(
                            RichText::new("Debug log")
                                .family(theme::medium())
                                .color(theme::TEXT),
                        );
                        let has_log = snapshot
                            .as_ref()
                            .is_some_and(|snapshot| !snapshot.log.is_empty());
                        let can_clear = snapshot.as_ref().is_some_and(|snapshot| {
                            !snapshot.running && !snapshot.log.is_empty()
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui::small_button(ui, Some(ui::TRASH), "Clear", can_clear)
                                .clicked()
                                && let Some(shared) = &progress
                                && let Ok(mut progress) = shared.lock()
                            {
                                progress.log.clear();
                                progress.status.clear();
                            }
                            if ui::small_button(ui, Some(ui::COPY), "Copy", has_log).clicked()
                                && let Some(snapshot) = &snapshot
                            {
                                ui.ctx().copy_text(snapshot.log.join("\n"));
                            }
                        });
                    });
                    ui::inset_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if let Some(snapshot) = &snapshot
                            && !snapshot.log.is_empty()
                        {
                            egui::ScrollArea::vertical()
                                .id_salt("update-log")
                                .max_height(220.0)
                                .stick_to_bottom(snapshot.running)
                                .show(ui, |ui| {
                                    for line in &snapshot.log {
                                        ui.label(
                                            RichText::new(line)
                                                .monospace()
                                                .size(12.0)
                                                .color(theme::TEXT_2),
                                        );
                                    }
                                });
                        } else {
                            ui.label(
                                RichText::new(
                                    "Download and verification steps will appear here.",
                                )
                                .size(13.0)
                                .color(theme::TEXT_3),
                            );
                        }
                    });
                });
            });
        if check {
            self.start(ctx, "Checking releases…", || {
                services::latest_release()
                    .map(Loaded::Releases)
                    .map_err(|error| error.to_string())
            });
        } else if verify {
            if let Some(release) = release {
                let release = release.clone();
                self.start(ctx, "Verifying the release manifest…", move || {
                    services::fetch_manifest(&release)
                        .map(Loaded::VerifiedManifest)
                        .map_err(|error| error.to_string())
                });
            }
        } else if install {
            if let Some(release) = release
                && let Some(library) = library
            {
                self.start_update(ctx, (*library).clone(), release);
            }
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
        ui::page_header(
            ui,
            ui::STETHOSCOPE,
            "LIBRARY CHECK",
            "Library check",
            "Find misplaced games, incomplete metadata and disc files that would stop LPSX from listing or starting them.",
        );
        if self.library.is_none() {
            ui::empty_state(
                ui,
                ui::STETHOSCOPE,
                "Open a USB library first.",
                "Choose the LPSX stick folder to check its games and files.",
            );
            return;
        }
        if ui::button(
            ui,
            Some(ui::STETHOSCOPE),
            "Check the library",
            self.pending.is_none(),
            false,
        )
        .clicked()
        {
            self.run_check(ctx);
        }
        let Some(issues) = self.issues.clone() else {
            return;
        };
        ui.add_space(10.0);
        if issues.is_empty() {
            ui::inset_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui::icon(ui, ui::CHECK, 16.0, theme::OK);
                    ui.label(
                        RichText::new("No problems found.")
                            .family(theme::medium())
                            .color(theme::TEXT),
                    );
                });
            });
            return;
        }
        ui.label(RichText::new(health::summary(&issues)).color(theme::TEXT_2));
        ui.add_space(6.0);
        let mut repair = None;
        egui::ScrollArea::vertical()
            .id_salt("issues")
            .show(ui, |ui| {
                for issue in &issues {
                    let (color, code) = match issue.severity {
                        health::Severity::Error => (theme::DANGER, ui::TRIANGLE_EXCLAMATION),
                        health::Severity::Warning => (theme::WARNING, ui::TRIANGLE_EXCLAMATION),
                        health::Severity::Info => (theme::TEXT_2, ui::CIRCLE_INFO),
                    };
                    ui::inset_frame().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui::icon(ui, code, 14.0, color);
                            ui.label(
                                RichText::new(&issue.title)
                                    .family(theme::medium())
                                    .color(color),
                            );
                        });
                        ui.label(RichText::new(&issue.detail).color(theme::TEXT_2));
                        if let Some(path) = &issue.where_path {
                            ui.label(
                                RichText::new(path.clone())
                                    .monospace()
                                    .size(11.5)
                                    .color(theme::TEXT_3),
                            );
                        }
                        if let Some(fix) = &issue.fix
                            && ui::button(
                                ui,
                                Some(ui::WAND),
                                &fix.label,
                                self.pending.is_none(),
                                false,
                            )
                            .clicked()
                        {
                            repair = Some(fix.clone());
                        }
                    });
                    ui.add_space(6.0);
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
        ui::page_header(
            ui,
            ui::WAND,
            "BULK AUTOCOMPLETE",
            "Bulk autocomplete",
            "Only certain matches fill empty information and missing covers. Existing data is kept, and matches that need review are left for you.",
        );
        if self.library.is_none() {
            ui::empty_state(
                ui,
                ui::WAND,
                "Open a USB library first.",
                "Choose the LPSX stick folder to autocomplete its games.",
            );
            return;
        }
        if ui::button(
            ui,
            Some(ui::WAND),
            "Autocomplete games",
            self.pending.is_none(),
            false,
        )
        .clicked()
        {
            self.run_autocomplete(ctx);
        }
        let Some(outcomes) = self.bulk.clone() else {
            return;
        };
        ui.add_space(10.0);
        if outcomes.is_empty() {
            ui::empty_state(
                ui,
                ui::CIRCLE_INFO,
                "No games to autocomplete.",
                "Open a platform with games first.",
            );
            return;
        }
        ui.label(
            RichText::new(format!("{} games checked", outcomes.len()))
                .size(14.0)
                .color(theme::TEXT_2),
        );
        ui.add_space(6.0);
        const ROW_HEIGHT: f32 = 88.0;
        ui.spacing_mut().item_spacing.y = 10.0;
        egui::ScrollArea::vertical()
            .id_salt("bulk")
            .auto_shrink([false, false])
            .show_rows(ui, ROW_HEIGHT, outcomes.len(), |ui, range| {
                for row in range {
                    let outcome = &outcomes[row];
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), ROW_HEIGHT),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui::inset_frame().show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&outcome.title)
                                            .family(theme::medium())
                                            .color(theme::TEXT),
                                    )
                                    .truncate(),
                                );
                                if !outcome.filled.is_empty() {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!(
                                                "Filled: {}",
                                                outcome.filled.join(", ")
                                            ))
                                            .size(13.0)
                                            .color(theme::OK),
                                        )
                                        .truncate(),
                                    );
                                }
                                let note = if outcome.needs_review {
                                    if outcome.note.trim().is_empty() {
                                        "Needs review".to_owned()
                                    } else {
                                        format!("Needs review · {}", outcome.note)
                                    }
                                } else {
                                    outcome.note.clone()
                                };
                                if !note.trim().is_empty() {
                                    ui.add(
                                        egui::Label::new(RichText::new(note).size(13.0).color(
                                            if outcome.needs_review {
                                                theme::WARNING
                                            } else {
                                                theme::TEXT_3
                                            },
                                        ))
                                        .truncate(),
                                    );
                                }
                            });
                        },
                    );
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
        ui::page_header(
            ui,
            ui::BOX_ARCHIVE,
            "BACKUP",
            "Backup",
            "Copy the USB stick to a folder on this computer. The stick is only read; every backup file is verified after it is written.",
        );
        if self.library.is_none() {
            ui::empty_state(
                ui,
                ui::BOX_ARCHIVE,
                "Open a USB library first.",
                "Choose the LPSX stick folder to back it up.",
            );
            return;
        }
        ui::card_frame().show(ui, |ui| {
            ui.set_max_width(620.0);
            ui.checkbox(&mut self.backup_include_games, "Include game images");
            ui.add_space(8.0);
            if ui::button(
                ui,
                Some(ui::BOX_ARCHIVE),
                "Choose backup folder and copy",
                self.pending.is_none(),
                true,
            )
            .clicked()
                && let Some(destination) = rfd::FileDialog::new()
                    .set_title("Choose the backup folder")
                    .pick_folder()
            {
                self.run_backup(ctx, destination, self.backup_include_games);
            }
        });
        if let Some(result) = &self.backup_result {
            ui.add_space(12.0);
            ui::inset_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui::icon(ui, ui::CHECK, 15.0, theme::OK);
                    ui.label(RichText::new(result).color(theme::TEXT_2));
                });
            });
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
        ui::page_header(
            ui,
            ui::RIGHT_TO_BRACKET,
            "MIGRATE",
            "Migrate from another frontend",
            "Project Eris, BleemSync, AutoBleem and RetroBoot games can be copied into LPSX. The plan only reads; applying it never overwrites an existing destination and makes a backup first.",
        );
        if self.library.is_none() {
            ui::empty_state(
                ui,
                ui::RIGHT_TO_BRACKET,
                "Open a USB library first.",
                "Choose the LPSX stick folder to inspect it for another frontend.",
            );
            return;
        }
        if ui::button(
            ui,
            Some(ui::RIGHT_TO_BRACKET),
            "Build migration plan",
            self.pending.is_none(),
            false,
        )
        .clicked()
        {
            self.run_migration_plan(ctx);
        }
        let Some(plan) = self.migration_plan.clone() else {
            return;
        };
        if plan.frontends.is_empty() {
            ui.add_space(12.0);
            ui::empty_state(
                ui,
                ui::CIRCLE_INFO,
                "No supported frontend was found on this stick.",
                "Project Eris, BleemSync, AutoBleem and RetroBoot are detected from their files.",
            );
            return;
        }
        ui.add_space(12.0);
        ui::inset_frame().show(ui, |ui| {
            for detection in &plan.frontends {
                ui.horizontal(|ui| {
                    ui::icon(ui, ui::RIGHT_TO_BRACKET, 14.0, theme::ACCENT);
                    ui.label(
                        RichText::new(detection.frontend.name())
                            .family(theme::medium())
                            .color(theme::TEXT),
                    );
                    if let Some(version) = &detection.version {
                        ui.label(RichText::new(version).size(13.0).color(theme::TEXT_3));
                    }
                });
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new(plan.summarize()).color(theme::TEXT_2));
        let candidates = plan
            .items
            .iter()
            .filter(|item| item.action != migrate::Action::Skip)
            .count();
        if candidates == 0 {
            ui.add_space(10.0);
            ui::empty_state(
                ui,
                ui::CIRCLE_INFO,
                "There is nothing to migrate.",
                "The detected frontend has no content that can be carried into LPSX.",
            );
            return;
        }
        ui.add_space(8.0);
        if ui::button(
            ui,
            Some(ui::RIGHT_TO_BRACKET),
            "Choose backup folder and migrate",
            self.pending.is_none(),
            true,
        )
        .clicked()
            && let Some(destination) = rfd::FileDialog::new()
                .set_title("Choose the backup folder")
                .pick_folder()
        {
            self.apply_migration(ctx, destination, plan.clone());
        }
        ui.add_space(8.0);
        const ROW_HEIGHT: f32 = 74.0;
        ui.spacing_mut().item_spacing.y = 10.0;
        egui::ScrollArea::vertical()
            .id_salt("migration")
            .auto_shrink([false, false])
            .show_rows(ui, ROW_HEIGHT, plan.items.len(), |ui, range| {
                for row in range {
                    let item = &plan.items[row];
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), ROW_HEIGHT),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui::inset_frame().show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.spacing_mut().item_spacing.y = 2.0;
                                let color = match item.action {
                                    migrate::Action::Copy => theme::OK,
                                    migrate::Action::Convert => theme::ACCENT,
                                    migrate::Action::Skip => theme::TEXT_3,
                                };
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!(
                                            "{} · {} · {}",
                                            item.action.label(),
                                            item.kind.label(),
                                            item.label
                                        ))
                                        .family(theme::medium())
                                        .color(color),
                                    )
                                    .truncate(),
                                );
                                let detail = if let Some(reason) = &item.reason {
                                    format!("Skipped: {reason}")
                                } else if let Some(destination) = &item.dest {
                                    destination.display().to_string()
                                } else {
                                    String::new()
                                };
                                if !detail.is_empty() {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(detail).size(12.5).color(theme::TEXT_3),
                                        )
                                        .truncate(),
                                    );
                                }
                            });
                        },
                    );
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
        let mut search = false;
        ui.horizontal(|ui| {
            ui::icon(ui, ui::MUSIC, 15.0, theme::ACCENT);
            ui.label(
                RichText::new("Music in this library")
                    .family(theme::semibold())
                    .size(24.0)
                    .color(theme::TEXT),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if self.music_rows.is_some() {
                    "Search again"
                } else {
                    "Search music"
                };
                if ui::small_button(ui, Some(ui::ROTATE_RIGHT), label, self.pending.is_none())
                    .clicked()
                {
                    search = true;
                }
            });
        });
        ui.label(
            RichText::new(
                "Find original scenes, disc audio and sequences for the games in your library. Your own music files are never replaced.",
            )
            .size(14.0)
            .color(theme::TEXT_2),
        );
        if search {
            self.run_music(ctx);
        }
        let Some(rows) = self.music_rows.clone() else {
            ui.add_space(12.0);
            if self.pending.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new("Reading the scenes index…")
                            .size(14.0)
                            .color(theme::TEXT_2),
                    );
                });
            } else {
                ui::empty_state(
                    ui,
                    ui::MUSIC,
                    "Look for music in this library.",
                    "Search for original scenes and audio inside your own disc images.",
                );
            }
            return;
        };
        ui.add_space(4.0);
        if rows.is_empty() {
            ui::empty_state(
                ui,
                ui::MUSIC,
                "No games to check.",
                "Open a platform with games first.",
            );
            return;
        }
        let available = rows
            .iter()
            .filter(|row| row.status == music::Status::Available)
            .count();
        let on_stick = rows
            .iter()
            .filter(|row| row.status == music::Status::OnStick)
            .count();
        let not_found = rows
            .iter()
            .filter(|row| row.status == music::Status::None)
            .count();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
            for (filter, count) in [
                (MusicFilter::All, rows.len()),
                (MusicFilter::Available, available),
                (MusicFilter::OnStick, on_stick),
                (MusicFilter::None, not_found),
            ] {
                if filter != MusicFilter::All && count == 0 {
                    continue;
                }
                if ui::chip(ui, filter.label(), count, self.music_filter == filter).clicked() {
                    self.music_filter = filter;
                }
            }
        });
        let visible = rows
            .iter()
            .filter(|row| self.music_filter.matches(row.status))
            .collect::<Vec<_>>();
        if visible.is_empty() {
            ui.add_space(8.0);
            ui::empty_state(
                ui,
                ui::MUSIC,
                "No games in this filter.",
                "Try another status filter.",
            );
            return;
        }
        let mut install_scene = None;
        let mut install_disc = None;
        let mut install_xa = None;
        let mut install_sequence = None;
        let mut import = None;
        let pending = self.pending.is_none();
        let content_width = (ui.available_width() - 18.0).max(260.0);
        let row_height = if content_width >= 560.0 { 122.0 } else { 190.0 };
        ui.spacing_mut().item_spacing.y = 10.0;
        egui::ScrollArea::vertical()
            .id_salt("music")
            .auto_shrink([false, false])
            .show_rows(ui, row_height, visible.len(), |ui, range| {
                for index in range {
                    let row = visible[index];
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), row_height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui::inset_frame().show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.set_min_height(row_height - 28.0);
                                ui.spacing_mut().item_spacing.y = 2.0;
                                let status_color = match row.status {
                                    music::Status::OnStick => theme::OK,
                                    music::Status::Available => theme::ACCENT,
                                    music::Status::None => theme::TEXT_3,
                                };
                                let title_width = (ui.available_width() - 100.0).max(80.0);
                                ui.horizontal(|ui| {
                                    ui.scope(|ui| {
                                        ui.set_max_width(title_width);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&row.title)
                                                    .family(theme::medium())
                                                    .color(theme::TEXT),
                                            )
                                            .truncate(),
                                        );
                                    });
                                    ui.label(
                                        RichText::new(row.status.label())
                                            .size(13.0)
                                            .color(status_color),
                                    );
                                });
                                let mut lines = Vec::new();
                                if let Some(local) = &row.local {
                                    lines.push(format!("On stick: {}", local.display()));
                                }
                                if let Some(track) = disc_audio::default_track(&row.tracks) {
                                    lines.push(format!(
                                        "From your disc · track {} ({:.0} s)",
                                        track.number, track.seconds
                                    ));
                                }
                                if let Some((file, stream)) = &row.xa {
                                    lines.push(format!(
                                        "From your disc (XA) · {} ({:.0} s)",
                                        file.name, stream.seconds
                                    ));
                                }
                                if let Some(sequence) = &row.sequence {
                                    lines.push(format!(
                                        "From your disc (sequence) · {:.0} s · {} tracks",
                                        sequence.seconds, sequence.tracks
                                    ));
                                }
                                if let Some(scene) = &row.scene {
                                    lines.push(format!(
                                        "{} · {}{}",
                                        scene.name,
                                        scene.license,
                                        row.matched_by
                                            .map(|by| format!(" · matched by {by}"))
                                            .unwrap_or_default()
                                    ));
                                }
                                let no_music = lines.is_empty();
                                if no_music {
                                    lines.push(
                                        "No music found in the catalogue: use your own file."
                                            .to_owned(),
                                    );
                                }
                                for line in &lines {
                                    ui.add(
                                        egui::Label::new(RichText::new(line).size(12.5).color(
                                            if no_music {
                                                theme::TEXT_3
                                            } else {
                                                theme::TEXT_2
                                            },
                                        ))
                                        .truncate(),
                                    );
                                }
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                                    if let Some(track) = disc_audio::default_track(&row.tracks)
                                        && row.status == music::Status::Available
                                        && ui::small_button(
                                            ui,
                                            Some(ui::COMPACT_DISC),
                                            "Install disc track",
                                            pending,
                                        )
                                        .clicked()
                                    {
                                        install_disc = Some((row.key.clone(), track.clone()));
                                    }
                                    if let Some((file, stream)) = &row.xa
                                        && row.status == music::Status::Available
                                        && ui::small_button(
                                            ui,
                                            Some(ui::MUSIC),
                                            "Install XA audio",
                                            pending,
                                        )
                                        .clicked()
                                    {
                                        install_xa =
                                            Some((row.key.clone(), file.clone(), stream.clone()));
                                    }
                                    if let Some(sequence) = &row.sequence
                                        && row.status == music::Status::Available
                                        && ui::small_button(
                                            ui,
                                            Some(ui::MUSIC),
                                            "Install sequenced music",
                                            pending,
                                        )
                                        .clicked()
                                    {
                                        install_sequence =
                                            Some((row.key.clone(), sequence.clone()));
                                    }
                                    if let Some(scene) = &row.scene
                                        && row.status == music::Status::Available
                                        && ui::small_button(
                                            ui,
                                            Some(ui::DOWNLOAD),
                                            "Install scene music",
                                            pending,
                                        )
                                        .clicked()
                                    {
                                        install_scene = Some((row.key.clone(), scene.clone()));
                                    }
                                    let file_label = if row.status == music::Status::OnStick {
                                        "Replace"
                                    } else {
                                        "Use my file…"
                                    };
                                    if ui::small_button(
                                        ui,
                                        Some(ui::FOLDER_OPEN),
                                        file_label,
                                        pending,
                                    )
                                    .clicked()
                                        && let Some(source) = rfd::FileDialog::new()
                                            .add_filter(
                                                "Audio",
                                                &[
                                                    "ogg", "wav", "mp3", "m4a", "aac", "flac",
                                                    "aiff", "aif", "opus",
                                                ],
                                            )
                                            .pick_file()
                                    {
                                        import = Some((row.key.clone(), source));
                                    }
                                });
                            });
                        },
                    );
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

fn library_summary(ui: &mut egui::Ui, library: &Library) {
    let root_name = library
        .root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| library.root.to_string_lossy().into_owned());
    let total_games: usize = library
        .systems
        .iter()
        .map(|system| system.games.len())
        .sum();
    let platform_count = library.systems.len();
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui::brand_icon(ui, ui::USB, 13.0, theme::ACCENT);
            ui.label(
                RichText::new("STICK OPEN")
                    .family(theme::medium())
                    .size(12.0)
                    .color(theme::TEXT_3),
            );
        });
        ui.label(
            RichText::new(root_name)
                .family(theme::semibold())
                .size(40.0)
                .color(theme::TEXT),
        );
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(
                RichText::new(format!("{total_games} games on {platform_count} platforms"))
                    .size(14.0)
                    .color(theme::TEXT_2),
            );
            if let Some(version) = &library.version {
                ui.label(RichText::new("·").size(14.0).color(theme::TEXT_3));
                ui.label(
                    RichText::new(format!("LPSX {version}"))
                        .size(14.0)
                        .color(theme::TEXT_2),
                );
            } else if library.has_eris {
                ui.label(RichText::new("·").size(14.0).color(theme::TEXT_3));
                ui.label(
                    RichText::new("Project Eris detected")
                        .size(14.0)
                        .color(theme::TEXT_2),
                );
            } else if !library.has_lpsx {
                ui.label(RichText::new("·").size(14.0).color(theme::TEXT_3));
                ui.label(
                    RichText::new("LPSX is not installed")
                        .size(14.0)
                        .color(theme::TEXT_2),
                );
            }
        });
    });
}

fn state_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("LPSX_MANAGER_STATE") {
        return Some(PathBuf::from(dir));
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|home| {
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("lpsx-manager")
        })
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA").map(|dir| PathBuf::from(dir).join("lpsx-manager"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .map(|dir| dir.join("lpsx-manager"))
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        None
    }
}

fn remember_library_in(dir: &Path, root: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("last-library"), root.to_string_lossy().as_bytes())
}

fn remember_library(root: &Path) {
    if let Some(dir) = state_dir() {
        let _ = remember_library_in(&dir, root);
    }
}

fn last_library_in(dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(dir.join("last-library")).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| PathBuf::from(text))
}

fn last_library_path() -> Option<PathBuf> {
    last_library_in(&state_dir()?)
}

fn is_stick_root(path: &Path) -> bool {
    path.is_dir() && (path.join("lpsx").is_dir() || path.join("games").is_dir())
}

fn art_preview(ui: &mut egui::Ui, state: &thumbs::ThumbState, max_size: egui::Vec2, empty: &str) {
    match state {
        thumbs::ThumbState::Ready(texture) => {
            ui.add(
                egui::Image::new(texture)
                    .max_size(max_size)
                    .corner_radius(egui::CornerRadius::same(12)),
            );
        }
        thumbs::ThumbState::Loading => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Loading preview…")
                        .size(12.5)
                        .color(theme::TEXT_3),
                );
            });
        }
        thumbs::ThumbState::Missing => {
            ui.horizontal(|ui| {
                ui::icon(ui, ui::IMAGE, 18.0, theme::TEXT_3);
                ui.label(RichText::new(empty).size(13.0).color(theme::TEXT_3));
            });
        }
    }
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
        self.thumbs.poll(ctx);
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
                    if ui::button(ui, None, "Keep editing", true, false).clicked() {
                        self.confirm_close = false;
                    }
                    if ui::button(ui, Some(ui::CLOSE), "Discard and close", true, false).clicked() {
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
                    if ui::button(ui, None, "Keep game", true, false).clicked() {
                        decision = 1;
                    }
                    if ui::danger_button(ui, Some(ui::TRASH), "Remove game", true).clicked() {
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
        self.add_game_modal(ctx);
        self.navigation(ctx);
        if self.view == View::Library
            && let Some(game) = self.selected_game().cloned()
        {
            self.editor(ctx, game);
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG))
            .show(ctx, |ui| {
                let full = ui.max_rect();
                let content = full.shrink2(egui::vec2(32.0, 24.0));
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(content)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                    |ui| match self.view {
                        View::Library => self.library_view(ui, ctx),
                        View::Tools => self.tools_view(ui),
                        View::Check => self.check_view(ui, ctx),
                        View::Bulk => self.bulk_view(ui, ctx),
                        View::Backup => self.backup_view(ui, ctx),
                        View::Migrate => self.migrate_view(ui, ctx),
                        View::Updates => self.updates(ui, ctx),
                    },
                );
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Game, Layout, Metadata, Origin, System};
    use std::path::PathBuf;

    fn game(
        title: &str,
        year: &str,
        publisher: &str,
        has_cover: bool,
        has_ini: bool,
        missing: bool,
    ) -> Game {
        Game {
            key: format!("psx:{title}"),
            system: "psx".into(),
            metadata: Metadata {
                title: title.into(),
                year: year.into(),
                publisher: publisher.into(),
                ..Metadata::default()
            },
            cover: has_cover.then(|| PathBuf::from(format!("{title}.png"))),
            cover_target: None,
            background: None,
            media_art: None,
            logo: None,
            dir: "games/psx".into(),
            ini: PathBuf::from(format!("{title}.ini")),
            has_ini,
            description: "description.txt".into(),
            content: Vec::new(),
            discs: Vec::new(),
            folder: None,
            stem: Some(title.into()),
            exec: None,
            serial: String::new(),
            missing_content: missing,
            native: false,
            layout: Layout::PlayStation,
        }
    }

    fn system(games: Vec<Game>) -> System {
        System {
            id: "psx".into(),
            name: "PlayStation".into(),
            dir: "games/psx".into(),
            layout: Layout::PlayStation,
            extensions: vec!["cue".into()],
            media_art: "disc".into(),
            cover_aspect: 1.0,
            origin: Origin::Lpsx,
            games,
        }
    }

    fn titles<'a>(system: &'a System, indices: &[usize]) -> Vec<&'a str> {
        indices
            .iter()
            .map(|&index| system.games[index].metadata.title.as_str())
            .collect()
    }

    #[test]
    fn filters_and_sorts_large_game_lists_with_counts() {
        let mut manager = Manager::new(&egui::Context::default());
        let system = system(vec![
            game("Zeta", "2001", "Studio B", true, false, false),
            game("Alpha", "1999", "Studio A", false, false, false),
            game("Beta", "2000", "Studio C", true, true, false),
            game("Gamma", "1998", "Studio A", false, true, true),
        ]);
        let (mut indices, counts) = manager.visible_indices(&system);
        assert_eq!(
            titles(&system, &indices),
            ["Alpha", "Beta", "Gamma", "Zeta"]
        );
        assert_eq!(
            (counts.all, counts.cover, counts.info, counts.disc),
            (4, 2, 2, 1)
        );

        manager.sort = SortBy::Year;
        indices = manager.visible_indices(&system).0;
        assert_eq!(
            titles(&system, &indices),
            ["Gamma", "Alpha", "Beta", "Zeta"]
        );

        manager.sort = SortBy::Title;
        manager.gap_filter = GapFilter::Cover;
        indices = manager.visible_indices(&system).0;
        assert_eq!(titles(&system, &indices), ["Alpha", "Gamma"]);

        manager.gap_filter = GapFilter::All;
        manager.sort = SortBy::Publisher;
        manager.filter = "studio".into();
        indices = manager.visible_indices(&system).0;
        assert_eq!(
            titles(&system, &indices),
            ["Alpha", "Gamma", "Zeta", "Beta"]
        );

        manager.filter = "nothing".into();
        indices = manager.visible_indices(&system).0;
        assert!(indices.is_empty());
    }

    #[test]
    fn update_snapshot_keeps_progress_and_debug_log() {
        let shared = Arc::new(Mutex::new(UpdateProgress::new()));
        {
            let mut progress = shared.lock().unwrap();
            progress.log("Reading the release manifest…");
            progress.done = 5;
            progress.total = 10;
            progress.running = false;
            progress.success = Some(true);
        }
        let snapshot = update_snapshot(&Some(shared)).unwrap();
        assert_eq!(snapshot.status, "Reading the release manifest…");
        assert_eq!(snapshot.log, vec!["Reading the release manifest…"]);
        assert_eq!((snapshot.done, snapshot.total), (5, 10));
        assert!(!snapshot.running);
        assert_eq!(snapshot.success, Some(true));
        assert!(update_snapshot(&None).is_none());
    }

    #[test]
    fn update_panel_renders_active_progress_and_log() {
        let ctx = egui::Context::default();
        let mut manager = Manager::new(&ctx);
        manager.update_progress = Some(Arc::new(Mutex::new(UpdateProgress {
            running: true,
            done: 5 * 1024 * 1024,
            total: 10 * 1024 * 1024,
            status: "Downloading…".into(),
            log: vec![
                "[  0.0s] Reading the release manifest…".into(),
                "[  1.0s] Downloaded 50% (5.0 / 10.0 MiB)".into(),
            ],
            success: None,
        })));
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1160.0, 800.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                manager.updates(ui, ctx);
            });
        });
        assert_eq!(
            update_snapshot(&manager.update_progress)
                .expect("update state")
                .log
                .len(),
            2
        );
    }

    #[test]
    fn remembers_the_last_library_path() {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("state");
        let stick = tmp.path().join("SONY");
        std::fs::create_dir_all(stick.join("lpsx")).unwrap();
        assert!(is_stick_root(&stick));
        remember_library_in(&state, &stick).unwrap();
        assert_eq!(last_library_in(&state), Some(stick));
        std::fs::write(state.join("last-library"), b"  \n").unwrap();
        assert!(last_library_in(&state).is_none());
    }

    #[test]
    fn all_game_indices_search_every_platform() {
        let mut manager = Manager::new(&egui::Context::default());
        let psx = system(vec![
            game("Zeta", "2001", "Studio B", false, false, false),
            game("Alpha", "1999", "Studio A", false, false, false),
        ]);
        let mut snes = system(vec![game("Mario", "1991", "Nintendo", true, false, false)]);
        snes.id = "snes".into();
        snes.name = "Super Nintendo".into();
        let library = Library {
            root: PathBuf::new(),
            systems: vec![psx, snes],
            version: None,
            has_lpsx: true,
            has_eris: false,
        };
        let (entries, counts) = manager.all_game_indices(&library);
        assert_eq!(entries.len(), 3);
        assert_eq!(counts.all, 3);
        assert_eq!(counts.cover, 2);
        let names = entries
            .iter()
            .map(|&(system, game)| library.systems[system].games[game].metadata.title.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["Alpha", "Mario", "Zeta"]);

        manager.filter = "nintendo".into();
        let (entries, counts) = manager.all_game_indices(&library);
        assert_eq!(entries.len(), 1);
        assert_eq!((counts.all, counts.cover), (1, 0));
        assert_eq!(
            library.systems[entries[0].0].games[entries[0].1]
                .metadata
                .title,
            "Mario"
        );

        manager.filter.clear();
        manager.gap_filter = GapFilter::Cover;
        let (entries, counts) = manager.all_game_indices(&library);
        assert_eq!(entries.len(), 2);
        assert_eq!((counts.all, counts.cover), (3, 2));
    }

    #[test]
    fn music_mode_opens_on_the_most_relevant_filter() {
        assert_eq!(default_music_filter(3, 0), MusicFilter::OnStick);
        assert_eq!(default_music_filter(0, 2), MusicFilter::Available);
        assert_eq!(default_music_filter(3, 2), MusicFilter::OnStick);
        assert_eq!(default_music_filter(0, 0), MusicFilter::All);
    }
}
