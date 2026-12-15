//! Changes to the library on the stick: adding and removing games and apps, and artwork.

use crate::{
    eris,
    images::{self, ArtKind},
    library::{Game, Layout, Library, Metadata, Origin, System, checked},
};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const DISC_MAIN: [&str; 5] = ["cue", "chd", "pbp", "m3u", "iso"];

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_owned()
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_owned()
}

fn clean(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn validate_meta(info: &Metadata) -> Result<(), String> {
    if clean(&info.title).is_empty() {
        return Err("The title cannot be empty.".into());
    }
    let year = info.year.trim();
    if !year.is_empty() && (year.len() != 4 || !year.bytes().all(|byte| byte.is_ascii_digit())) {
        return Err("The year must contain four digits.".into());
    }
    let players = info.players.trim();
    if !players.is_empty() && !matches!(players, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8") {
        return Err("The player count must be from 1 to 8.".into());
    }
    Ok(())
}

fn natural_compare(left: &str, right: &str) -> std::cmp::Ordering {
    let mut a = left.chars().peekable();
    let mut b = right.chars().peekable();
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut left_number = String::new();
                while let Some(ch) = a.peek().copied().filter(char::is_ascii_digit) {
                    left_number.push(ch);
                    a.next();
                }
                let mut right_number = String::new();
                while let Some(ch) = b.peek().copied().filter(char::is_ascii_digit) {
                    right_number.push(ch);
                    b.next();
                }
                let left_value: u128 = left_number.parse().unwrap_or(0);
                let right_value: u128 = right_number.parse().unwrap_or(0);
                if left_value != right_value {
                    return left_value.cmp(&right_value);
                }
            }
            (Some(x), Some(y)) => {
                let x = x.to_ascii_lowercase();
                let y = y.to_ascii_lowercase();
                if x != y {
                    return x.cmp(&y);
                }
                a.next();
                b.next();
            }
        }
    }
}

fn discs_of(files: &[PathBuf]) -> Vec<String> {
    let m3u = files
        .iter()
        .filter(|file| extension(file) == "m3u")
        .collect::<Vec<_>>();
    let main = if !m3u.is_empty() {
        m3u
    } else {
        files
            .iter()
            .filter(|file| DISC_MAIN.contains(&extension(file).as_str()))
            .collect::<Vec<_>>()
    };
    let mut discs = main.iter().map(|file| stem(file)).collect::<Vec<_>>();
    discs.sort_by(|a, b| natural_compare(a, b));
    discs
}

fn cue_refs(text: &str) -> Vec<String> {
    let mut refs = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.trim_start().strip_prefix("FILE ") else {
            continue;
        };
        let rest = rest.trim_start();
        if let Some(quoted) = rest.strip_prefix('"') {
            if let Some(end) = quoted.find('"') {
                refs.push(quoted[..end].to_owned());
            }
        } else if let Some(name) = rest.split_whitespace().next() {
            refs.push(name.to_owned());
        }
    }
    refs
}

fn next_folder(library: &Library, dir: &Path) -> Result<String, String> {
    let path = checked(&library.root, dir)?;
    let mut maximum = 0;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type().is_ok_and(|kind| kind.is_dir())
                && !name.starts_with('.')
                && name.bytes().all(|byte| byte.is_ascii_digit())
                && let Ok(value) = name.parse::<u32>()
            {
                maximum = maximum.max(value);
            }
        }
    }
    Ok((maximum + 1).to_string())
}

/// Add a PlayStation game from the selected disc files into the next numbered folder.
pub fn add_psc_game(
    library: &Library,
    system: &System,
    files: &[PathBuf],
    info: &Metadata,
) -> Result<String, String> {
    if system.layout != Layout::PlayStation {
        return Err("This platform does not use PlayStation game folders.".into());
    }
    let discs = discs_of(files);
    if discs.is_empty() {
        return Err(
            "Choose at least one disc file (.cue with its .bin files, .chd, .pbp or .m3u).".into(),
        );
    }
    validate_meta(info)?;
    let mut selected = BTreeSet::new();
    for file in files {
        let name = file_name(file).to_lowercase();
        if !selected.insert(name.clone()) {
            return Err(format!("Two selected files have the same name: {name}."));
        }
    }
    for file in files.iter().filter(|file| extension(file) == "cue") {
        let text = fs::read_to_string(file).unwrap_or_default();
        let missing = cue_refs(&text)
            .into_iter()
            .filter(|name| !selected.contains(&name.to_lowercase()))
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            return Err(format!(
                "{} needs {}: add it to the selection.",
                file_name(file),
                missing.join(", ")
            ));
        }
    }
    let folder = next_folder(library, &system.dir)?;
    let game_dir = system.dir.join(&folder);
    library.create_dir(&game_dir)?;
    let result = (|| -> Result<(), String> {
        for file in files {
            let name = file_name(file);
            if name.is_empty() {
                return Err("A selected file has no usable name.".into());
            }
            library.copy_verified(&game_dir.join(&name), file)?;
        }
        let mut text = String::from("[Game]\n");
        let fields = [
            ("Discs", discs.join(",")),
            ("Title", clean(&info.title)),
            ("Publisher", clean(&info.publisher)),
            ("Developer", clean(&info.developer)),
            (
                "Players",
                if clean(&info.players).is_empty() {
                    "1".into()
                } else {
                    clean(&info.players)
                },
            ),
            ("Year", clean(&info.year)),
            ("Genre", clean(&info.genre)),
            ("Automation", "0".into()),
            ("Highres", "0".into()),
            ("Imagetype", "0".into()),
            ("Memcard", "SONY".into()),
        ];
        for (key, value) in fields {
            if !value.is_empty() || matches!(key, "Title" | "Publisher" | "Year") {
                text.push_str(&format!("{key}={value}\n"));
            }
        }
        library.write_verified(&game_dir.join("Game.ini"), text.as_bytes())?;
        let description = info.description.trim();
        if !description.is_empty() {
            library.write_verified(
                &game_dir.join("description.txt"),
                format!("{description}\n").as_bytes(),
            )?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = library.remove(&game_dir, true);
        return Err(error);
    }
    if system.origin == Origin::Eris {
        eris::insert(&library.root, &folder, info, &discs)?;
    }
    Ok(game_dir.to_string_lossy().into_owned())
}

/// Add cartridge or other single-file games to a files-layout platform.
pub fn add_files_game(
    library: &Library,
    system: &System,
    files: &[PathBuf],
) -> Result<Vec<String>, String> {
    if system.layout != Layout::Files {
        return Err("This platform stores games as individual files.".into());
    }
    let accepted = files
        .iter()
        .filter(|file| system.extensions.contains(&extension(file)))
        .cloned()
        .collect::<Vec<_>>();
    if accepted.is_empty() {
        return Err(format!(
            "Accepted formats for {}: {}",
            system.name,
            system
                .extensions
                .iter()
                .map(|ext| format!(".{ext}"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let mut names = BTreeSet::new();
    for file in &accepted {
        let name = file_name(file).to_lowercase();
        if !names.insert(name.clone()) {
            return Err(format!("Two selected files have the same name: {name}."));
        }
    }
    let mut written = Vec::new();
    for file in accepted {
        let name = file_name(&file);
        let destination = system.dir.join(&name);
        library.copy_verified(&destination, &file)?;
        written.push(destination.to_string_lossy().into_owned());
    }
    Ok(written)
}

fn relative_to(library: &Library, path: &Path) -> Option<PathBuf> {
    path.strip_prefix(&library.root).ok().map(Path::to_path_buf)
}

fn current_art(game: &Game, kind: ArtKind) -> Option<&PathBuf> {
    match kind {
        ArtKind::Cover => game.cover.as_ref(),
        ArtKind::Background => game.background.as_ref(),
        ArtKind::MediaArt => game.media_art.as_ref(),
        ArtKind::Logo => game.logo.as_ref(),
    }
}

pub fn has_art(game: &Game, kind: ArtKind) -> bool {
    current_art(game, kind).is_some()
}

/// Where LPSX looks for each image on the stick, or None when the layout has no slot for it.
pub fn art_path(game: &Game, system: &System, kind: ArtKind) -> Option<PathBuf> {
    match game.layout {
        Layout::Apps => match kind {
            ArtKind::Cover => Some(game.dir.join("icon.png")),
            ArtKind::Background => Some(game.dir.join("background.jpg")),
            ArtKind::MediaArt | ArtKind::Logo => None,
        },
        Layout::PlayStation => match kind {
            ArtKind::Cover => {
                let disc = game.discs.first()?;
                Some(game.dir.join(format!("{disc}.png")))
            }
            ArtKind::Background => Some(game.dir.join("background.jpg")),
            ArtKind::MediaArt => Some(game.dir.join(format!("{}.png", system.media_art))),
            ArtKind::Logo => Some(game.dir.join("logo.png")),
        },
        Layout::Files => {
            let stem = game.stem.as_deref()?;
            match kind {
                ArtKind::Cover => Some(game.dir.join(format!("{stem}.png"))),
                ArtKind::Background => Some(game.dir.join(format!("{stem}-background.jpg"))),
                ArtKind::MediaArt => {
                    Some(game.dir.join(format!("{stem}-{}.png", system.media_art)))
                }
                ArtKind::Logo => Some(game.dir.join(format!("{stem}-logo.png"))),
            }
        }
    }
}

pub fn set_art(
    library: &Library,
    system: &System,
    game: &Game,
    kind: ArtKind,
    data: &[u8],
) -> Result<PathBuf, String> {
    let target = art_path(game, system, kind)
        .ok_or_else(|| format!("{}: not available on this platform", kind.label()))?;
    let image = images::convert_image(data, kind)?;
    library.write_verified(&target, &image)?;
    if let Some(current) = current_art(game, kind)
        && let Some(current) = relative_to(library, current)
        && current != target
    {
        library.remove(&current, false)?;
    }
    Ok(target)
}

pub fn remove_art(library: &Library, game: &Game, kind: ArtKind) -> Result<(), String> {
    if let Some(current) = current_art(game, kind)
        && let Some(current) = relative_to(library, current)
    {
        library.remove(&current, false)?;
    }
    Ok(())
}

/// Remove a game and the files that belong to it, leaving other games untouched.
pub fn delete_game(library: &Library, system: &System, game: &Game) -> Result<(), String> {
    match game.layout {
        Layout::Apps => library.remove(&game.dir, true),
        Layout::PlayStation => {
            library.remove(&game.dir, true)?;
            if system.origin == Origin::Eris {
                eris::delete(&library.root, game)?;
            }
            Ok(())
        }
        Layout::Files => {
            let mut paths = vec![game.ini.clone(), game.description.clone()];
            paths.extend(game.content.iter().cloned());
            for art in [&game.cover, &game.background, &game.media_art, &game.logo]
                .into_iter()
                .flatten()
            {
                if let Some(path) = relative_to(library, art) {
                    paths.push(path);
                }
            }
            for path in paths {
                library.remove(&path, false)?;
            }
            Ok(())
        }
    }
}

fn walk_files(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    fn visit(base: &Path, dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
        for entry in fs::read_dir(dir).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let name = entry.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let path = entry.path();
            if entry
                .file_type()
                .map_err(|error| error.to_string())?
                .is_dir()
            {
                visit(base, &path, files)?;
            } else {
                files.push(path.strip_prefix(base).unwrap_or(&path).to_path_buf());
            }
        }
        Ok(())
    }
    visit(root, root, &mut files)?;
    files.sort_by(|a, b| natural_compare(&a.to_string_lossy(), &b.to_string_lossy()));
    Ok(files)
}

pub fn guess_exec(names: &[String]) -> String {
    let relevant = names
        .iter()
        .filter(|name| {
            !matches!(
                extension(Path::new(name)).as_str(),
                "png" | "jpg" | "jpeg" | "ogg" | "wav" | "ini" | "txt" | "md"
            )
        })
        .collect::<Vec<_>>();
    relevant
        .iter()
        .find(|name| Path::new(name).extension().is_none())
        .or_else(|| {
            relevant
                .iter()
                .find(|name| matches!(extension(Path::new(name)).as_str(), "elf" | "bin"))
        })
        .or_else(|| {
            relevant
                .iter()
                .find(|name| extension(Path::new(name)) == "sh")
        })
        .or_else(|| relevant.first())
        .map(|name| (*name).clone())
        .unwrap_or_else(|| names.first().cloned().unwrap_or_default())
}

fn slug(title: &str) -> String {
    let mut out = String::new();
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "app".into()
    } else {
        trimmed.chars().take(40).collect()
    }
}

fn app_folder(library: &Library, dir: &Path, title: &str) -> Result<String, String> {
    let path = checked(&library.root, dir)?;
    let mut taken = BTreeSet::new();
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            taken.insert(entry.file_name().to_string_lossy().to_lowercase());
        }
    }
    let base = slug(title);
    let mut name = base.clone();
    for index in 2.. {
        if !taken.contains(&name.to_lowercase()) {
            break;
        }
        name = format!("{base}-{index}");
    }
    Ok(name)
}

/// Add a homebrew app from a folder; its program is guessed from the files it contains.
pub fn add_app_folder(
    library: &Library,
    system: &System,
    source: &Path,
    info: &Metadata,
) -> Result<String, String> {
    if system.layout != Layout::Apps {
        return Err("This platform does not accept apps.".into());
    }
    validate_meta(info)?;
    if !source.is_dir() {
        return Err("Select a folder with the program's files.".into());
    }
    let files = walk_files(source)?;
    if files.is_empty() {
        return Err("Choose the program's files.".into());
    }
    let names = files
        .iter()
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect::<Vec<_>>();
    let exec = guess_exec(&names);
    let folder = app_folder(library, &system.dir, &info.title)?;
    let app_dir = system.dir.join(&folder);
    library.create_dir(&app_dir)?;
    let result = (|| -> Result<(), String> {
        for file in &files {
            let relative = file.to_string_lossy().replace('\\', "/");
            if relative
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
            {
                return Err(format!("Invalid file name: {relative}"));
            }
            library.copy_verified(&app_dir.join(file), &source.join(file))?;
        }
        let mut text = String::from("[App]\n");
        let fields = [
            ("Title", clean(&info.title)),
            ("Exec", exec.clone()),
            ("Publisher", clean(&info.publisher)),
            ("Year", clean(&info.year)),
            ("Players", clean(&info.players)),
        ];
        for (key, value) in fields {
            if !value.is_empty() {
                text.push_str(&format!("{key}={value}\n"));
            }
        }
        library.write_verified(&app_dir.join("app.ini"), text.as_bytes())?;
        let description = info.description.trim();
        if !description.is_empty() {
            library.write_verified(
                &app_dir.join("description.txt"),
                format!("{description}\n").as_bytes(),
            )?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = library.remove(&app_dir, true);
        return Err(error);
    }
    Ok(app_dir.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Library;

    fn put(root: &Path, file: &str, contents: &[u8]) {
        let file = root.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, contents).unwrap();
    }

    fn metadata(title: &str) -> Metadata {
        Metadata {
            title: title.into(),
            ..Metadata::default()
        }
    }

    #[test]
    fn adds_a_cue_game_and_rejects_a_missing_track() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        put(root, "lpsx/VERSION", b"LPSX v0.34.0\n");
        let source = tempfile::tempdir().unwrap();
        let cue = source.path().join("Game.cue");
        fs::write(&cue, "FILE \"Game.bin\" BINARY\n").unwrap();
        let track = source.path().join("Game.bin");
        fs::write(&track, b"disc").unwrap();
        let library = Library::open(root).unwrap();
        let system = library.systems.iter().find(|s| s.id == "psx").unwrap();
        assert!(
            add_psc_game(&library, system, &[cue.clone()], &metadata("Game"))
                .unwrap_err()
                .contains("Game.bin")
        );
        let added = add_psc_game(&library, system, &[cue, track], &metadata("Game")).unwrap();
        assert!(root.join(&added).join("Game.ini").exists());
        assert!(root.join(&added).join("Game.bin").exists());
        let library = Library::open(root).unwrap();
        let system = library.systems.iter().find(|s| s.id == "psx").unwrap();
        assert_eq!(system.games.len(), 1);
        assert_eq!(system.games[0].discs, vec!["Game".to_owned()]);
    }

    #[test]
    fn adds_files_and_deletes_only_the_removed_game() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        put(root, "lpsx/VERSION", b"LPSX v0.34.0\n");
        let source = tempfile::tempdir().unwrap();
        let rom = source.path().join("Adventure.gba");
        fs::write(&rom, b"rom").unwrap();
        let ignored = source.path().join("notes.txt");
        fs::write(&ignored, b"notes").unwrap();
        let library = Library::open(root).unwrap();
        let system = library.systems.iter().find(|s| s.id == "gba").unwrap();
        let written = add_files_game(&library, system, &[rom.clone(), ignored]).unwrap();
        assert_eq!(written.len(), 1);
        assert!(root.join("games/gba/Adventure.gba").is_file());
        let library = Library::open(root).unwrap();
        let system = library.systems.iter().find(|s| s.id == "gba").unwrap();
        let game = &system.games[0];
        delete_game(&library, system, game).unwrap();
        let library = Library::open(root).unwrap();
        let system = library.systems.iter().find(|s| s.id == "gba").unwrap();
        assert!(system.games.is_empty());
    }

    #[test]
    fn adds_an_app_folder_with_a_guessed_exec_and_description() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        put(source.path(), "My App/run.sh", b"#!/bin/sh\n");
        put(source.path(), "My App/readme.txt", b"readme");
        let root = tmp.path();
        put(root, "lpsx/VERSION", b"LPSX v0.34.0\n");
        put(
            root,
            "lpsx/systems/apps.ini",
            b"[System]\nid=apps\nname=Apps\n[Library]\nlayout=apps\npaths=/media/games/apps\n",
        );
        let library = Library::open(root).unwrap();
        let system = library.systems.iter().find(|s| s.id == "apps").unwrap();
        let app = add_app_folder(
            &library,
            system,
            &source.path().join("My App"),
            &metadata("My App"),
        )
        .unwrap();
        assert!(root.join(&app).join("run.sh").is_file());
        let ini = fs::read_to_string(root.join(&app).join("app.ini")).unwrap();
        assert!(ini.contains("Exec=run.sh"));
        assert!(ini.contains("Title=My App"));
    }

    #[test]
    fn sets_artwork_at_the_platform_target_and_removes_the_old_one() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        put(root, "lpsx/VERSION", b"LPSX v0.34.0\n");
        put(
            root,
            "games/psx/1/Game.ini",
            b"[Game]\nTitle=Game\nDiscs=SLUS-00001\n",
        );
        put(root, "games/psx/1/SLUS-00001.chd", b"disc");
        let library = Library::open(root).unwrap();
        let system = library.systems.iter().find(|s| s.id == "psx").unwrap();
        let game = &system.games[0];
        let source = tempfile::tempdir().unwrap();
        let image = source.path().join("cover.png");
        let bytes = image_bytes();
        fs::write(&image, &bytes).unwrap();
        let target = set_art(&library, system, game, ArtKind::Cover, &bytes).unwrap();
        assert_eq!(target, PathBuf::from("games/psx/1/SLUS-00001.png"));
        assert!(root.join(&target).is_file());
        let library = Library::open(root).unwrap();
        let system = library.systems.iter().find(|s| s.id == "psx").unwrap();
        let game = &system.games[0];
        remove_art(&library, game, ArtKind::Cover).unwrap();
        assert!(!root.join(&target).exists());
    }

    fn image_bytes() -> Vec<u8> {
        use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
        let image = RgbaImage::from_pixel(8, 8, Rgba([20, 40, 60, 255]));
        let mut bytes = Vec::new();
        DynamicImage::ImageRgba8(image)
            .write_to(&mut std::io::Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();
        bytes
    }
}
