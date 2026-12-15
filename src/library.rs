use crate::eris;
use encoding_rs::WINDOWS_1252;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, Metadata as FileMetadata};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use tempfile::NamedTempFile;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Metadata {
    pub title: String,
    pub publisher: String,
    pub developer: String,
    pub year: String,
    pub players: String,
    pub genre: String,
    pub description: String,
}

#[derive(Clone, Debug)]
pub struct Game {
    pub key: String,
    pub system: String,
    pub metadata: Metadata,
    pub cover: Option<PathBuf>,
    pub cover_target: Option<PathBuf>,
    pub background: Option<PathBuf>,
    pub media_art: Option<PathBuf>,
    pub logo: Option<PathBuf>,
    pub dir: PathBuf,
    pub ini: PathBuf,
    pub has_ini: bool,
    pub description: PathBuf,
    pub content: Vec<PathBuf>,
    pub discs: Vec<String>,
    pub folder: Option<String>,
    pub stem: Option<String>,
    pub exec: Option<String>,
    pub serial: String,
    pub missing_content: bool,
    pub native: bool,
    pub layout: Layout,
}

#[derive(Clone, Debug)]
pub struct System {
    pub id: String,
    pub name: String,
    pub dir: PathBuf,
    pub layout: Layout,
    pub extensions: Vec<String>,
    pub media_art: String,
    pub cover_aspect: f32,
    pub origin: Origin,
    pub games: Vec<Game>,
}

#[derive(Clone, Debug)]
pub struct Library {
    pub root: PathBuf,
    pub systems: Vec<System>,
    pub version: Option<String>,
    pub has_lpsx: bool,
    pub has_eris: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    PlayStation,
    Files,
    Apps,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Lpsx,
    Eris,
    Default,
}

struct Declaration {
    id: String,
    name: String,
    order: i32,
    layout: Layout,
    dir: PathBuf,
    extensions: Vec<String>,
    media_art: String,
    cover_aspect: f32,
    origin: Origin,
    ports: Vec<PathBuf>,
}

impl Library {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        let root = fs::canonicalize(path.as_ref()).map_err(|error| error.to_string())?;
        if !root.is_dir() {
            return Err("Select a directory on the USB drive.".into());
        }
        let home = ["lpsx", "lumen"]
            .into_iter()
            .find(|name| checked(&root, Path::new(name)).is_ok_and(|p| p.is_dir()));
        let has_eris = checked(&root, Path::new("project_eris")).is_ok_and(|p| p.is_dir());
        let mut library = Self {
            root,
            systems: Vec::new(),
            version: None,
            has_lpsx: home.is_some(),
            has_eris,
        };
        let mut declarations = Vec::new();
        if let Some(home) = home {
            let prefix = Path::new(home);
            library.version = optional_text(&library.root, &prefix.join("VERSION"))
                .and_then(|text| {
                    let version = text.lines().next()?.trim().trim_start_matches("LPSX ");
                    (!version.is_empty()).then(|| version.to_owned())
                })
                .or_else(|| {
                    let settings = optional_text(&library.root, &prefix.join("settings.ini"))?;
                    value(&settings, "version").map(str::to_owned)
                });
            for path in entries(&library.root, &prefix.join("systems"))? {
                if extension(&path) != "ini" {
                    continue;
                }
                let Some(id) = path.file_stem().and_then(|name| name.to_str()) else {
                    continue;
                };
                if let Some(text) = optional_text(&library.root, &path) {
                    if let Some(declaration) = declaration(&text, id) {
                        declarations.push(declaration);
                    }
                }
            }
            if declarations.is_empty() {
                declarations = defaults();
            }
        }

        let legacy = Declaration {
            id: "eris".into(),
            name: "PlayStation (legacy folders)".into(),
            order: 11,
            layout: Layout::PlayStation,
            dir: "games".into(),
            extensions: extensions("cue,pbp,chd,m3u"),
            media_art: "disc".into(),
            cover_aspect: box_aspect("psx", None),
            origin: Origin::Eris,
            ports: Vec::new(),
        };
        let has_games = checked(&library.root, &legacy.dir).is_ok_and(|p| p.is_dir());
        if has_games {
            declarations.push(legacy);
        }

        for path in entries(&library.root, Path::new("roms"))? {
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let mut recognized = BTreeSet::new();
            for entry in entries(&library.root, &path)? {
                let ext = extension(&entry);
                if !matches!(
                    ext.as_str(),
                    "" | "ini" | "png" | "jpg" | "jpeg" | "txt" | "xml" | "lpl"
                ) {
                    recognized.insert(ext);
                }
            }
            if !recognized.is_empty() {
                let cover_aspect = box_aspect(name, None);
                declarations.push(Declaration {
                    id: format!("roms-{name}"),
                    name: format!("{name} (ROMs)"),
                    order: 200,
                    layout: Layout::Files,
                    dir: path,
                    extensions: recognized.into_iter().collect(),
                    media_art: "cart".into(),
                    cover_aspect,
                    origin: Origin::Lpsx,
                    ports: Vec::new(),
                });
            }
        }

        declarations.sort_by(|a, b| (a.order, &a.name).cmp(&(b.order, &b.name)));
        for declaration in declarations {
            let mut games = scan(
                &library.root,
                &declaration,
                &declaration.dir,
                declaration.layout,
                false,
            )?;
            for port in &declaration.ports {
                games.extend(scan(&library.root, &declaration, port, Layout::Apps, true)?);
            }
            if declaration.id == "eris" && library.has_lpsx && games.is_empty() {
                continue;
            }
            games.sort_by_cached_key(|game| game.metadata.title.to_lowercase());
            library.systems.push(System {
                id: declaration.id,
                name: declaration.name,
                dir: declaration.dir,
                layout: declaration.layout,
                extensions: declaration.extensions,
                media_art: declaration.media_art,
                cover_aspect: declaration.cover_aspect,
                origin: declaration.origin,
                games,
            });
        }
        Ok(library)
    }

    pub fn read_file(&self, relative: &Path) -> Result<Vec<u8>, String> {
        read_optional(&checked(&self.root, relative)?)?
            .ok_or_else(|| format!("Could not find {}", relative.display()))
    }

    pub fn read_file_limited(&self, relative: &Path, limit: u64) -> Result<Vec<u8>, String> {
        let target = checked(&self.root, relative)?;
        let info = fs::symlink_metadata(&target).map_err(|error| error.to_string())?;
        if !info.is_file() || redirected(&info) {
            return Err(format!("{} is not a regular file", relative.display()));
        }
        let too_large = || {
            format!(
                "{} exceeds the {} MiB file limit.",
                relative.display(),
                limit / (1024 * 1024)
            )
        };
        if info.len() > limit {
            return Err(too_large());
        }
        let file = fs::File::open(target).map_err(|error| error.to_string())?;
        let mut bytes = Vec::new();
        file.take(limit.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() as u64 > limit {
            return Err(too_large());
        }
        Ok(bytes)
    }

    pub fn file_len(&self, relative: &Path) -> Result<Option<u64>, String> {
        let target = checked(&self.root, relative)?;
        match fs::symlink_metadata(&target) {
            Ok(meta) if meta.is_file() && !redirected(&meta) => Ok(Some(meta.len())),
            Ok(_) => Err(format!("{} is not a regular file", relative.display())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    pub fn file_hash(&self, relative: &Path) -> Result<Option<String>, String> {
        let target = checked(&self.root, relative)?;
        let meta = match fs::symlink_metadata(&target) {
            Ok(meta) if meta.is_file() && !redirected(&meta) => meta,
            Ok(_) => return Err(format!("{} is not a regular file", relative.display())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let _ = meta;
        let mut file = fs::File::open(target).map_err(|error| error.to_string())?;
        let mut digest = Sha256::new();
        let mut buffer = vec![0_u8; 1024 * 1024];
        loop {
            let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
        }
        Ok(Some(format!("{:x}", digest.finalize())))
    }

    pub fn write_verified(&self, relative: &Path, bytes: &[u8]) -> Result<(), String> {
        let target = checked(&self.root, relative)?;
        let parent = target.parent().ok_or("The file has no parent directory.")?;
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        let mut staging = NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
        staging
            .write_all(bytes)
            .map_err(|error| error.to_string())?;
        staging
            .as_file()
            .sync_all()
            .map_err(|error| error.to_string())?;
        if checked(&self.root, relative)? != target {
            return Err("The USB file path changed before the write completed.".into());
        }
        staging.persist(target).map_err(|error| error.to_string())?;
        let written = self.read_file(relative)?;
        if Sha256::digest(written) != Sha256::digest(bytes) {
            return Err(format!("Verification failed for {}", relative.display()));
        }
        Ok(())
    }

    /// Create a stick folder, checking every component like any other write.
    pub fn create_dir(&self, relative: &Path) -> Result<(), String> {
        let target = checked(&self.root, relative)?;
        fs::create_dir_all(target).map_err(|error| error.to_string())
    }

    /// Remove a file or a folder (with its contents) under the selected stick.
    pub fn remove(&self, relative: &Path, recursive: bool) -> Result<(), String> {
        let target = checked(&self.root, relative)?;
        let meta = match fs::symlink_metadata(&target) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.to_string()),
        };
        let result = if meta.is_dir() {
            if recursive {
                fs::remove_dir_all(&target)
            } else {
                fs::remove_dir(&target)
            }
        } else {
            fs::remove_file(&target)
        };
        result.map_err(|error| error.to_string())
    }

    /// Copy a file from the computer to the stick, streaming, then verify its SHA-256
    /// by reading the stick back.
    pub fn copy_verified(&self, relative: &Path, source: &Path) -> Result<(), String> {
        let target = checked(&self.root, relative)?;
        let parent = target.parent().ok_or("The file has no parent directory.")?;
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        let mut staging = NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
        let mut input = fs::File::open(source).map_err(|error| error.to_string())?;
        let mut buffer = vec![0_u8; 1024 * 1024];
        let mut digest = Sha256::new();
        loop {
            let read = input.read(&mut buffer).map_err(|error| error.to_string())?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
            staging
                .write_all(&buffer[..read])
                .map_err(|error| error.to_string())?;
        }
        staging
            .as_file()
            .sync_all()
            .map_err(|error| error.to_string())?;
        if checked(&self.root, relative)? != target {
            return Err("The USB file path changed before the copy completed.".into());
        }
        staging
            .persist(&target)
            .map_err(|error| error.to_string())?;
        let mut written = fs::File::open(&target).map_err(|error| error.to_string())?;
        let mut check = Sha256::new();
        loop {
            let read = written
                .read(&mut buffer)
                .map_err(|error| error.to_string())?;
            if read == 0 {
                break;
            }
            check.update(&buffer[..read]);
        }
        if digest.finalize() != check.finalize() {
            return Err(format!("Verification failed for {}", relative.display()));
        }
        Ok(())
    }

    /// Move a file or folder inside the selected stick, falling back to a verified copy.
    pub fn move_path(&self, from: &Path, to: &Path) -> Result<(), String> {
        let source = checked(&self.root, from)?;
        let target = checked(&self.root, to)?;
        if source == target {
            return Ok(());
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        match fs::rename(&source, &target) {
            Ok(()) => Ok(()),
            Err(_) => {
                self.copy_verified(to, &source)?;
                self.remove(from, false)
            }
        }
    }

    pub fn save_metadata(&self, game: &Game, info: &Metadata) -> Result<(), String> {
        if info.title.trim().is_empty() {
            return Err("Enter a title.".into());
        }
        let year = info.year.trim();
        if !year.is_empty() && (year.len() != 4 || !year.bytes().all(|byte| byte.is_ascii_digit()))
        {
            return Err("The year must contain four digits.".into());
        }
        let players = info.players.trim();
        if !players.is_empty() && !matches!(players, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8")
        {
            return Err("The player count must be from 1 to 8.".into());
        }
        let ini_path = checked(&self.root, &game.ini)?;
        let description_path = checked(&self.root, &game.description)?;
        let old = read_optional(&ini_path)?;
        let ini = old
            .as_deref()
            .map(decode)
            .unwrap_or_else(|| "[Game]\n".into());
        let text = serialize_metadata(&ini, info, game.layout);
        let description = info.description.trim();
        let description_before = read_optional(&description_path)?;
        self.write_verified(&game.ini, text.as_bytes())?;
        let result = if description.is_empty() {
            if description_before.is_some() {
                fs::remove_file(&description_path).map_err(|error| error.to_string())
            } else {
                Ok(())
            }
        } else {
            self.write_verified(&game.description, format!("{description}\n").as_bytes())
        };
        if let Err(error) = result {
            let rollback = if let Some(previous) = old {
                self.write_verified(&game.ini, &previous)
            } else {
                fs::remove_file(ini_path).map_err(|error| error.to_string())
            };
            return match rollback {
                Ok(()) => Err(error),
                Err(rollback) => Err(format!(
                    "{error}. Restoring the metadata also failed: {rollback}"
                )),
            };
        }
        if game.layout == Layout::PlayStation {
            eris::update(&self.root, game, info)?;
        }
        Ok(())
    }
}

pub(crate) fn checked(root: &Path, relative: &Path) -> Result<PathBuf, String> {
    if relative.as_os_str().is_empty() {
        return Err("An empty path does not identify a USB file.".into());
    }
    let mut result = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err("A USB path must stay inside the selected folder.".into());
        };
        let name_text = name.to_string_lossy();
        if name_text.contains([':', '\\', '<', '>', '"', '|', '?', '*'])
            || name_text.chars().any(char::is_control)
            || name_text.ends_with([' ', '.'])
            || reserved_windows_name(&name_text)
        {
            return Err("A USB path contains an unsupported character.".into());
        }
        result.push(name);
        match fs::symlink_metadata(&result) {
            Ok(meta) if redirected(&meta) => {
                return Err(format!("Ignoring redirected path {}", relative.display()));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(result)
}

fn reserved_windows_name(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

fn redirected(meta: &FileMetadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

fn entries(root: &Path, relative: &Path) -> Result<Vec<PathBuf>, String> {
    let path = match checked(root, relative) {
        Ok(path) => path,
        Err(_) => return Ok(Vec::new()),
    };
    let list = match fs::read_dir(path) {
        Ok(list) => list,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(Vec::new());
        }
        Err(error) => return Err(error.to_string()),
    };
    let mut paths = Vec::new();
    for item in list {
        let item = item.map_err(|error| error.to_string())?;
        let name = item.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let child = relative.join(name);
        if checked(root, &child).is_ok() {
            paths.push(child);
        }
    }
    paths.sort();
    Ok(paths)
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !redirected(&meta) => {
            fs::read(path).map(Some).map_err(|error| error.to_string())
        }
        Ok(_) => Err(format!("{} is not a regular file", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn optional_text(root: &Path, relative: &Path) -> Option<String> {
    let path = checked(root, relative).ok()?;
    read_optional(&path)
        .ok()
        .flatten()
        .map(|bytes| decode(&bytes))
}

pub(crate) fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => WINDOWS_1252.decode(bytes).0.into_owned(),
    }
}

fn key_value(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if line.starts_with([';', '#', '[']) {
        return None;
    }
    let (key, value) = line.split_once('=')?;
    Some((key.trim(), value.trim()))
}

fn value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| {
        let (name, value) = key_value(line)?;
        name.eq_ignore_ascii_case(key).then_some(value)
    })
}

fn declaration(text: &str, fallback: &str) -> Option<Declaration> {
    let mut section = String::new();
    let mut parts = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            section = name.to_ascii_lowercase();
        } else if let Some((name, value)) = key_value(line) {
            parts.insert((section.clone(), name.to_ascii_lowercase()), value);
        }
    }
    let get = |section: &str, key: &str| {
        parts
            .get(&(section.to_owned(), key.to_owned()))
            .copied()
            .filter(|v| !v.is_empty())
    };
    let id = get("system", "id").unwrap_or(fallback);
    let layout = match get("library", "layout") {
        Some("stock") => return None,
        Some("psc") => Layout::PlayStation,
        Some("apps") => Layout::Apps,
        _ => Layout::Files,
    };
    let dir = match get("library", "paths") {
        Some(paths) => console_path(paths.split(';').next()?)?,
        None => PathBuf::from("games").join(id),
    };
    let ports = if layout == Layout::Apps {
        Vec::new()
    } else if let Some(ports) = get("library", "ports") {
        ports.split(';').filter_map(console_path).collect()
    } else {
        vec![PathBuf::from("games").join(format!("{id}-native"))]
    };
    let fallback_extensions = if layout == Layout::PlayStation {
        "cue,pbp"
    } else {
        ""
    };
    let media_art = get("media", "media_art")
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if layout == Layout::PlayStation {
                "disc".into()
            } else {
                "cart".into()
            }
        });
    let cover_aspect = box_aspect(id, get("media", "cover"));
    Some(Declaration {
        id: id.into(),
        name: get("system", "name").unwrap_or(id).into(),
        order: get("system", "order")
            .and_then(|num| num.parse().ok())
            .unwrap_or(50),
        layout,
        dir,
        extensions: extensions(get("library", "extensions").unwrap_or(fallback_extensions)),
        media_art,
        cover_aspect,
        origin: Origin::Lpsx,
        ports,
    })
}

fn console_path(path: &str) -> Option<PathBuf> {
    let path = path.trim().strip_prefix("/media/").unwrap_or(path.trim());
    let path = PathBuf::from(path);
    (!path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_))))
    .then_some(path)
}

fn extensions(list: &str) -> Vec<String> {
    list.split(',')
        .map(|ext| ext.trim().to_ascii_lowercase())
        .filter(|ext| !ext.is_empty())
        .collect()
}

/// The retail box proportions of a system, matching LPSX's shelf layout. A
/// `[media] cover` declaration wins; otherwise the system id picks the box from
/// the same table the console uses.
fn box_aspect(id: &str, declared: Option<&str>) -> f32 {
    let declared = declared.and_then(|text| {
        let text = text.trim();
        if let Some((width, height)) = text.split_once(':') {
            let width: f32 = width.trim().parse().ok()?;
            let height: f32 = height.trim().parse().ok()?;
            (width > 0.0 && height > 0.0).then_some(width / height)
        } else {
            let value: f32 = text.parse().ok()?;
            (value > 0.0).then_some(value)
        }
    });
    let fallback = match id.to_ascii_lowercase().as_str() {
        "psx" | "psxstock" | "ps1" => 1.0,
        "ps2" => 0.71,
        "ps3" => 0.87,
        "psp" => 0.59,
        "psvita" => 0.78,
        "nes" | "famicom" => 0.71,
        "fds" => 0.86,
        "snes" => 1.40,
        "sfc" | "superfamicom" => 0.56,
        "n64" => 1.40,
        "gamecube" | "gc" | "wii" => 0.71,
        "virtualboy" | "gb" | "gbc" | "gba" | "gameandwatch" | "dreamcast" | "pcengine" | "pce"
        | "tg16" | "pcenginecd" | "pcecd" | "supergrafx" | "neogeocd" => 1.0,
        "nds" | "3ds" => 1.10,
        "sg1000" | "mastersystem" | "sms" | "megadrive" | "genesis" | "md" | "sega32x" | "32x"
        | "megacd" | "gamegear" | "gg" | "wonderswan" | "wonderswancolor" | "cdi" | "msx"
        | "msx2" | "c64" => 0.71,
        "segacd" | "saturn" | "3do" => 0.60,
        "neogeo" => 0.74,
        "ngp" | "ngpc" => 0.86,
        "atari2600" | "atari5200" | "atari7800" | "jaguar" | "colecovision" | "intellivision"
        | "vectrex" => 0.72,
        "lynx" | "amiga" | "atarist" | "dos" | "pc" | "scummvm" | "x68000" | "pc98" => 0.80,
        "arcade" | "mame" | "fbneo" | "cps1" | "cps2" | "cps3" => 0.75,
        "zxspectrum" | "amstradcpc" => 0.64,
        _ => 1.0,
    };
    declared.unwrap_or(fallback).clamp(0.55, 1.5)
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn defaults() -> Vec<Declaration> {
    [
        ("psx", "PlayStation", 10, "cue,pbp,chd,m3u"),
        ("nes", "NES", 15, "nes,fds,unf,zip"),
        ("snes", "Super Nintendo", 20, "sfc,smc,zip"),
        ("n64", "Nintendo 64", 25, "z64,n64,v64,zip"),
        ("megadrive", "Mega Drive", 30, "md,gen,smd,zip"),
        ("gb", "Game Boy", 35, "gb,gbc,zip"),
        ("gba", "Game Boy Advance", 40, "gba,zip"),
        ("psp", "PlayStation Portable", 45, "iso,cso,chd,pbp"),
        ("arcade", "Arcade", 90, "zip,7z"),
    ]
    .into_iter()
    .map(|(id, name, order, exts)| Declaration {
        id: id.into(),
        name: name.into(),
        order,
        layout: if id == "psx" {
            Layout::PlayStation
        } else {
            Layout::Files
        },
        dir: PathBuf::from("games").join(id),
        extensions: extensions(exts),
        media_art: if id == "psx" {
            "disc".into()
        } else if id == "arcade" {
            "flyer".into()
        } else {
            "cart".into()
        },
        cover_aspect: box_aspect(id, None),
        origin: Origin::Default,
        ports: vec![PathBuf::from("games").join(format!("{id}-native"))],
    })
    .collect()
}

fn scan(
    root: &Path,
    declaration: &Declaration,
    dir: &Path,
    layout: Layout,
    native: bool,
) -> Result<Vec<Game>, String> {
    if layout == Layout::Files {
        let files = indexed_files(root, dir)?;
        return Ok(files
            .values()
            .filter(|file| declaration.extensions.contains(&extension(file)))
            .filter_map(|file| scan_file(root, dir, file, declaration, &files))
            .collect());
    }
    let mut games = Vec::new();
    for path in entries(root, dir)? {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let game = match layout {
            Layout::PlayStation | Layout::Apps if root.join(&path).is_dir() => {
                scan_folder(root, &path, declaration, layout, native)?
            }
            _ => None,
        };
        games.extend(game);
    }
    Ok(games)
}

fn indexed_files(root: &Path, dir: &Path) -> Result<BTreeMap<String, PathBuf>, String> {
    Ok(entries(root, dir)?
        .into_iter()
        .filter(|path| root.join(path).is_file())
        .filter_map(|path| Some((path.file_name()?.to_str()?.to_lowercase(), path)))
        .collect())
}

fn scan_folder(
    root: &Path,
    dir: &Path,
    system: &Declaration,
    layout: Layout,
    native: bool,
) -> Result<Option<Game>, String> {
    let files = indexed_files(root, dir)?;
    let find = |names: &[&str]| -> Option<PathBuf> {
        names
            .iter()
            .find_map(|name| files.get(&name.to_lowercase()).cloned())
    };
    let ini_name = if layout == Layout::Apps {
        "app.ini"
    } else {
        "game.ini"
    };
    let Some(ini) = files.get(ini_name) else {
        return Ok(None);
    };
    let text = optional_text(root, ini).unwrap_or_default();
    let description = files
        .get("description.txt")
        .cloned()
        .unwrap_or_else(|| dir.join("description.txt"));
    let mut metadata = read_metadata(&text, optional_text(root, &description));
    let name = dir.file_name().and_then(|s| s.to_str()).unwrap_or_default();
    let mut disc = "";
    let mut discs = Vec::new();
    let mut exec = None;
    let missing_content;
    let cover_target;
    let mut serial = String::new();
    let content;
    let background;
    let media_art;
    let logo;
    if layout == Layout::Apps {
        if metadata.publisher.is_empty() {
            metadata.publisher = value(&text, "Author").unwrap_or("").to_owned();
        }
        exec = Some(value(&text, "Exec").unwrap_or("").trim().to_owned());
        let program = value(&text, "Exec")
            .and_then(console_path)
            .map(|relative| dir.join(relative));
        missing_content = !program
            .as_ref()
            .is_some_and(|program| checked(root, program).is_ok_and(|file| file.is_file()));
        content = program.into_iter().collect();
        cover_target = Some(
            files
                .get("icon.png")
                .cloned()
                .unwrap_or_else(|| dir.join("icon.png")),
        );
        background = find(&["background.jpg", "background.png", "bg.jpg", "bg.png"])
            .map(|path| root.join(path));
        media_art = None;
        logo = None;
    } else {
        discs = value(&text, "Discs")
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .filter(|disc| !disc.is_empty())
            .map(str::to_owned)
            .collect();
        disc = discs.first().map(String::as_str).unwrap_or("");
        let valid_cover_name =
            !disc.is_empty() && !disc.contains(['/', '\\', ':']) && !disc.ends_with('.');
        cover_target = valid_cover_name.then(|| {
            let name = format!("{disc}.png");
            files
                .get(&name.to_lowercase())
                .cloned()
                .unwrap_or_else(|| dir.join(name))
        });
        missing_content = !discs.iter().any(|disc| {
            system
                .extensions
                .iter()
                .any(|ext| files.contains_key(&format!("{disc}.{ext}").to_lowercase()))
        });
        content = files
            .values()
            .filter(|file| {
                matches!(
                    extension(file).as_str(),
                    "bin" | "img" | "sub" | "sbi" | "iso" | "ccd" | "chd" | "pbp" | "m3u" | "cue"
                ) || system.extensions.contains(&extension(file))
            })
            .cloned()
            .collect();
        serial = discs
            .iter()
            .find_map(|name| find_serial(name))
            .or_else(|| files.keys().find_map(|name| find_serial(name)))
            .unwrap_or_default();
        background = find(&["background.jpg", "background.png", "bg.jpg", "bg.png"])
            .map(|path| root.join(path));
        media_art = find(&[
            &format!("{}.png", system.media_art),
            &format!("{}.jpg", system.media_art),
        ])
        .map(|path| root.join(path));
        logo = find(&["logo.png"]).map(|path| root.join(path));
    }
    if metadata.title.is_empty() {
        metadata.title = if disc.is_empty() {
            name.to_owned()
        } else {
            disc.to_owned()
        };
    }
    let cover = if layout == Layout::Apps {
        find(&["icon.png", "cover.png", "icon.jpg", "cover.jpg"]).map(|path| root.join(path))
    } else {
        cover_target
            .as_ref()
            .and_then(|path| checked(root, path).ok())
            .filter(|path| path.is_file())
    };
    Ok(Some(Game {
        key: format!("{}:{}", system.id, dir.display()),
        system: system.id.clone(),
        metadata,
        cover,
        cover_target,
        background,
        media_art,
        logo,
        dir: dir.into(),
        ini: ini.clone(),
        has_ini: true,
        description,
        content,
        discs,
        folder: Some(name.to_owned()),
        stem: None,
        exec,
        serial,
        missing_content,
        native,
        layout,
    }))
}

fn scan_file(
    root: &Path,
    dir: &Path,
    path: &Path,
    system: &Declaration,
    files: &BTreeMap<String, PathBuf>,
) -> Option<Game> {
    let stem = path.file_stem()?.to_str()?;
    // Preserve the spelling already on the drive rather than creating a second sidecar.
    let sidecar = |name: String| {
        files
            .get(&name.to_lowercase())
            .cloned()
            .unwrap_or_else(|| dir.join(name))
    };
    let ini = sidecar(format!("{stem}.ini"));
    let has_ini = files.contains_key(&format!("{stem}.ini").to_lowercase());
    let description = sidecar(format!("{stem}-description.txt"));
    let text = optional_text(root, &ini).unwrap_or_default();
    let mut metadata = read_metadata(&text, optional_text(root, &description));
    if metadata.title.is_empty() {
        let in_parentheses = stem.split(['(', '[']).next().unwrap_or(stem).trim();
        metadata.title = if in_parentheses.is_empty() {
            stem.to_owned()
        } else {
            in_parentheses.to_owned()
        };
    }
    let cover_target = Some(sidecar(format!("{stem}.png")));
    let cover = ["png", "jpg"].into_iter().find_map(|ext| {
        files
            .get(&format!("{stem}.{ext}").to_lowercase())
            .map(|file| root.join(file))
    });
    let find_art = |suffixes: &[String]| -> Option<PathBuf> {
        suffixes.iter().find_map(|suffix| {
            let name = format!("{stem}{suffix}");
            files
                .get(&name.to_lowercase())
                .cloned()
                .map(|path| root.join(path))
        })
    };
    Some(Game {
        key: format!("{}:{}", system.id, path.display()),
        system: system.id.clone(),
        metadata,
        cover,
        cover_target,
        background: find_art(&[
            "-background.jpg".into(),
            "-background.png".into(),
            "-bg.jpg".into(),
            "-bg.png".into(),
        ]),
        media_art: find_art(&[
            format!("-{}.png", system.media_art),
            format!("-{}.jpg", system.media_art),
        ]),
        logo: find_art(&["-logo.png".into()]),
        dir: dir.into(),
        ini,
        has_ini,
        description,
        content: vec![path.into()],
        discs: Vec::new(),
        folder: None,
        stem: Some(stem.to_owned()),
        exec: None,
        serial: find_serial(stem).unwrap_or_default(),
        missing_content: false,
        native: false,
        layout: Layout::Files,
    })
}

fn find_serial(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    for index in 0..bytes.len().saturating_sub(8) {
        let Some(prefix) = bytes.get(index..index + 4) else {
            continue;
        };
        if !prefix.iter().all(u8::is_ascii_alphabetic)
            || index
                .checked_sub(1)
                .is_some_and(|previous| bytes[previous].is_ascii_alphanumeric())
        {
            continue;
        }
        let mut offset = index + 4;
        if matches!(bytes.get(offset), Some(b'-' | b'_' | b' ')) {
            offset += 1;
        }
        let Some(first) = bytes.get(offset..offset + 3) else {
            continue;
        };
        offset += 3;
        if bytes.get(offset) == Some(&b'.') {
            offset += 1;
        }
        let Some(second) = bytes.get(offset..offset + 2) else {
            continue;
        };
        if first.iter().chain(second).all(u8::is_ascii_digit)
            && !bytes.get(offset + 2).is_some_and(u8::is_ascii_alphanumeric)
        {
            return Some(format!(
                "{}-{}{}",
                String::from_utf8_lossy(prefix).to_uppercase(),
                String::from_utf8_lossy(first),
                String::from_utf8_lossy(second)
            ));
        }
    }
    None
}

fn read_metadata(ini: &str, description: Option<String>) -> Metadata {
    let get = |name| value(ini, name).unwrap_or("").to_owned();
    Metadata {
        title: get("Title"),
        publisher: get("Publisher"),
        developer: get("Developer"),
        year: get("Year"),
        players: get("Players"),
        genre: get("Genre"),
        description: description.unwrap_or_default().trim().to_owned(),
    }
}

fn serialize_metadata(original: &str, info: &Metadata, layout: Layout) -> String {
    let clean = |value: &str| value.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut fields = vec![
        ("Title", clean(&info.title)),
        ("Publisher", clean(&info.publisher)),
        ("Developer", clean(&info.developer)),
        ("Year", clean(&info.year)),
        (
            "Players",
            if info.players.trim().is_empty() && layout == Layout::PlayStation {
                "1".into()
            } else {
                clean(&info.players)
            },
        ),
        ("Genre", clean(&info.genre)),
    ];
    if layout == Layout::Apps && value(original, "Author").is_some() {
        fields.push(("Author", clean(&info.publisher)));
    }
    let eol = if original.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut output = Vec::new();
    let mut applied = BTreeSet::new();
    let mut section_header = None;
    let mut preferred_header = None;
    let mut preferred_found = false;
    for line in original.lines() {
        if line.trim().starts_with('[') {
            section_header = Some(output.len());
        }
        if let Some((key, _)) = key_value(line) {
            if !preferred_found
                && ["Title", "Exec", "Discs"]
                    .iter()
                    .any(|name| key.eq_ignore_ascii_case(name))
            {
                preferred_header = section_header;
                preferred_found = true;
            }
            if let Some((name, value)) = fields
                .iter()
                .find(|(name, _)| key.eq_ignore_ascii_case(name))
            {
                applied.insert(*name);
                if !value.is_empty()
                    || layout == Layout::PlayStation && matches!(*name, "Publisher" | "Year")
                {
                    output.push(format!("{key}={value}"));
                }
                continue;
            }
        }
        output.push(line.to_owned());
    }
    let target = if preferred_found {
        preferred_header
    } else {
        let section = if layout == Layout::Apps {
            "[App]"
        } else {
            "[Game]"
        };
        output
            .iter()
            .position(|line| line.trim().eq_ignore_ascii_case(section))
            .or_else(|| {
                output.push(section.into());
                Some(output.len() - 1)
            })
    };
    let start = target.map_or(0, |header| header + 1);
    let end = output
        .iter()
        .enumerate()
        .skip(start)
        .find(|(_, line)| line.trim().starts_with('['))
        .map_or(output.len(), |(index, _)| index);
    output.splice(
        end..end,
        fields
            .into_iter()
            .filter(|(name, value)| {
                !applied.contains(name)
                    && (!value.is_empty()
                        || layout == Layout::PlayStation && matches!(*name, "Publisher" | "Year"))
            })
            .map(|(key, value)| format!("{key}={value}")),
    );
    output.join(eol) + eol
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, file: &str, contents: &[u8]) {
        let file = root.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, contents).unwrap();
    }

    #[test]
    fn recognizes_lumen_legacy_games_and_custom_declarations() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        put(root, "lumen/VERSION", b"LPSX v0.34.0\n");
        put(root, "lumen/systems/gba.ini", b"[System]\nid=gba\nname=Handheld\n[Library]\nlayout=files\npaths=/media/roms/gba\nextensions=gba\n");
        put(root, "roms/gba/Adventure (USA).gba", b"rom");
        put(
            root,
            "roms/gba/Adventure (USA).INI",
            b"[Game]\nPublisher=Studio\n",
        );
        put(root, "games/1/Game.ini", b"[Game]\nDiscs=SLUS-12345\n");
        put(root, "games/1/SLUS-12345.chd", b"rom");
        let library = Library::open(root).unwrap();
        assert_eq!(library.version.as_deref(), Some("v0.34.0"));
        let gba = library
            .systems
            .iter()
            .find(|system| system.id == "gba")
            .unwrap();
        assert_eq!(gba.name, "Handheld");
        assert_eq!(gba.games[0].metadata.title, "Adventure");
        assert_eq!(gba.games[0].metadata.publisher, "Studio");
        assert!(gba.games[0].ini.ends_with("Adventure (USA).INI"));
        let eris = library
            .systems
            .iter()
            .find(|system| system.id == "eris")
            .unwrap();
        assert_eq!(eris.games[0].serial, "SLUS-12345");
        assert!(!eris.games[0].missing_content);
    }

    #[test]
    fn saves_original_ini_and_preserves_unrelated_lines_and_line_endings() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        put(
            root,
            "games/1/Game.ini",
            b"; comment\r\n[Game]\r\nTitle=Old\r\nDiscs=SLUS-12345\r\n[Other]\r\nCustom=1\r\n",
        );
        let library = Library::open(root).unwrap();
        let game = &library.systems[0].games[0];
        let info = Metadata {
            title: "New title".into(),
            description: "Description".into(),
            ..game.metadata.clone()
        };
        library.save_metadata(game, &info).unwrap();
        let ini = fs::read_to_string(root.join("games/1/Game.ini")).unwrap();
        assert!(ini.contains("; comment\r\n[Game]\r\nTitle=New title\r\nDiscs=SLUS-12345"));
        assert!(ini.contains("[Other]\r\nCustom=1\r\n"));
        assert_eq!(
            fs::read_to_string(root.join("games/1/description.txt")).unwrap(),
            "Description\n"
        );
    }

    #[test]
    fn updates_legacy_metadata_and_the_eris_database() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let ini = b"[Game]\nTitle=Original\nDiscs=SLUS-00001\n";
        put(root, "games/1/Game.ini", ini);
        let db_path = root.join(eris::ERIS_DB);
        fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let connection = rusqlite::Connection::open(&db_path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE \"MENU_ENTRIES\" (\"GAME_ID\" INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT, \"GAME_TITLE_STRING\" TEXT NULL, \"PUBLISHER_NAME\" TEXT NULL, \"RELEASE_YEAR\" INTEGER NOT NULL, \"PLAYERS\" INTEGER NOT NULL, \"RATING_IMAGE\" TEXT NULL, \"GAME_MANUAL_QR_IMAGE\" TEXT NULL, \"LINK_GAME_ID\" TEXT NULL, \"POSITION\" INTEGER NULL);
                 CREATE TABLE \"DISC\" (\"DISC_ID\" INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT, \"GAME_ID\" INTEGER NOT NULL, \"DISC_NUMBER\" INTEGER NOT NULL, \"BASENAME\" TEXT NULL);
                 INSERT INTO MENU_ENTRIES (GAME_ID, GAME_TITLE_STRING, PUBLISHER_NAME, RELEASE_YEAR, PLAYERS) VALUES (1,'Original','Old',1996,1);
                 INSERT INTO DISC (GAME_ID, DISC_NUMBER, BASENAME) VALUES (1,1,'SLUS-00001');",
            )
            .unwrap();
        drop(connection);
        let library = Library::open(root).unwrap();
        let game = &library.systems[0].games[0];
        let info = Metadata {
            title: "Edited".into(),
            publisher: "Studio".into(),
            year: "2001".into(),
            players: "2".into(),
            ..game.metadata.clone()
        };
        library.save_metadata(game, &info).unwrap();
        assert!(
            fs::read_to_string(root.join("games/1/Game.ini"))
                .unwrap()
                .contains("Title=Edited")
        );
        let connection = rusqlite::Connection::open(&db_path).unwrap();
        let row: (String, String, i64, i64) = connection
            .query_row(
                "SELECT GAME_TITLE_STRING, PUBLISHER_NAME, RELEASE_YEAR, PLAYERS FROM MENU_ENTRIES WHERE GAME_ID=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(row, ("Edited".into(), "Studio".into(), 2001, 2));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_to_write_through_a_redirected_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        put(external.path(), "settings.ini", b"unchanged");
        std::os::unix::fs::symlink(external.path(), tmp.path().join("lpsx")).unwrap();
        let library = Library::open(tmp.path()).unwrap();
        assert!(!library.has_lpsx);
        assert!(
            library
                .write_verified(Path::new("lpsx/settings.ini"), b"changed")
                .is_err()
        );
        assert_eq!(
            fs::read(external.path().join("settings.ini")).unwrap(),
            b"unchanged"
        );
    }

    #[test]
    fn cover_aspect_matches_the_console_box_shapes() {
        assert!((box_aspect("nes", None) - 0.71).abs() < 0.001);
        assert!((box_aspect("snes", None) - 1.40).abs() < 0.001);
        assert!((box_aspect("n64", None) - 1.40).abs() < 0.001);
        assert!((box_aspect("megadrive", None) - 0.71).abs() < 0.001);
        assert!((box_aspect("psx", None) - 1.0).abs() < 0.001);
        assert!((box_aspect("homebrew", None) - 1.0).abs() < 0.001);
        assert!((box_aspect("thing", Some("4:3")) - 4.0 / 3.0).abs() < 0.001);
        assert!((box_aspect("thing", Some("2")) - 1.5).abs() < 0.001);
        assert!((box_aspect("thing", Some("0.1")) - 0.55).abs() < 0.001);
    }
}
