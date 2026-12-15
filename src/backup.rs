//! Backup of the selected stick to a folder on the computer. Every copied file is read
//! back and compared, and nothing on the stick is changed or deleted.

use crate::library::Library;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
pub struct BackupResult {
    pub folder: PathBuf,
    pub copied: usize,
    pub bytes: u64,
    pub skipped: usize,
}

const GAME_EXTENSIONS: [&str; 17] = [
    "cue", "bin", "img", "chd", "pbp", "m3u", "iso", "nes", "fds", "sfc", "smc", "z64", "n64",
    "v64", "gb", "gbc", "gba",
];

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn relative(root: &Path, path: &Path) -> Option<PathBuf> {
    path.strip_prefix(root).ok().map(Path::to_path_buf)
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        if name.to_string_lossy() == ".DS_Store" || name.to_string_lossy().starts_with("._") {
            continue;
        }
        let path = entry.path();
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            collect(root, &path, out)?;
        } else if let Some(relative) = relative(root, &path) {
            out.push(relative);
        }
    }
    Ok(())
}

fn is_game_image(path: &Path) -> bool {
    let text = path.to_string_lossy().replace('\\', "/");
    (text.starts_with("games/") || text.starts_with("roms/"))
        && GAME_EXTENSIONS.contains(&extension(path).as_str())
}

fn copy_verified(source: &Path, destination: &Path) -> Result<u64, String> {
    let parent = destination
        .parent()
        .ok_or("The backup file has no parent directory.")?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let mut staging = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    let mut input = fs::File::open(source).map_err(|error| error.to_string())?;
    let mut buffer = vec![0_u8; 1024 * 1024];
    let mut digest = Sha256::new();
    let mut bytes = 0_u64;
    loop {
        let read = input.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
        staging
            .write_all(&buffer[..read])
            .map_err(|error| error.to_string())?;
        bytes += read as u64;
    }
    staging
        .as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    staging
        .persist(destination)
        .map_err(|error| error.to_string())?;
    let mut written = fs::File::open(destination).map_err(|error| error.to_string())?;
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
        return Err(format!("Verification failed for {}", destination.display()));
    }
    Ok(bytes)
}

fn unique_folder(destination: &Path) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let mut folder = destination.join(format!("lpsx-backup-{stamp}"));
    let mut index = 2;
    while folder.exists() {
        folder = destination.join(format!("lpsx-backup-{stamp}-{index}"));
        index += 1;
    }
    folder
}

/// Copy the stick to a new dated folder. Game images are optional; saves, settings,
/// metadata and artwork are always included.
pub fn backup_stick(
    library: &Library,
    destination: &Path,
    include_games: bool,
) -> Result<BackupResult, String> {
    if destination == library.root {
        return Err("Choose a different folder for the backup.".into());
    }
    let folder = unique_folder(destination);
    fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let mut files = Vec::new();
    collect(&library.root, &library.root, &mut files)?;
    files.sort_by(|a, b| a.to_string_lossy().cmp(&b.to_string_lossy()));
    let mut copied = 0;
    let mut bytes = 0;
    let mut skipped = 0;
    for file in files {
        if !include_games && is_game_image(&file) {
            skipped += 1;
            continue;
        }
        let source = library.root.join(&file);
        let target = folder.join(&file);
        bytes += copy_verified(&source, &target)?;
        copied += 1;
    }
    Ok(BackupResult {
        folder,
        copied,
        bytes,
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backs_up_settings_and_metadata_but_skips_game_images_when_asked() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("stick");
        fs::create_dir_all(root.join("lpsx")).unwrap();
        fs::write(root.join("lpsx/VERSION"), b"LPSX v0.34.0\n").unwrap();
        fs::create_dir_all(root.join("games/gba")).unwrap();
        fs::write(root.join("games/gba/Adventure.gba"), b"rom").unwrap();
        fs::write(
            root.join("games/gba/Adventure.ini"),
            b"[Game]\nTitle=Adventure\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("games/gba/Sub")).unwrap();
        fs::write(root.join("games/gba/Sub/Adventure.srm"), b"save").unwrap();
        let library = Library::open(&root).unwrap();
        let destination = tmp.path().join("backup");
        fs::create_dir_all(&destination).unwrap();
        let result = backup_stick(&library, &destination, false).unwrap();
        assert_eq!(result.copied, 3);
        assert_eq!(result.skipped, 1);
        assert!(result.folder.join("games/gba/Adventure.ini").is_file());
        assert!(result.folder.join("games/gba/Sub/Adventure.srm").is_file());
        assert!(!result.folder.join("games/gba/Adventure.gba").exists());
    }
}
