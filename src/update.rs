//! Install or update LPSX from a published release, preserving user settings, saves
//! and games. The release manifest decides what changed; every file is verified before
//! it is written and the stick is read back afterwards.

use crate::{
    library::Library,
    services::{self, Release, ReleaseManifest},
};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::{Cursor, Read};
use std::path::Path;

pub const MANIFEST_PATH: &str = "lpsx/MANIFEST";
const BOOT_DIR: &str = "d8781dae-c45c-4fc1-b961-e03eedebbffb";

fn is_preserved(path: &str) -> bool {
    path == "lpsx/settings.ini"
        || path == "lpsx/state.txt"
        || path == "lpsx/disable-boot"
        || path.starts_with("lpsx/profiles/")
        || path.starts_with("lpsx/logs/")
        || path.starts_with("lpsx/backup/")
        || (path.starts_with("lpsx/debug/") && path.ends_with(".log"))
}

fn is_config(path: &str) -> bool {
    path == "lpsx/lpsx.conf" || path == "lpsx/retroarch/retroarch.cfg"
}

fn is_boot(path: &str) -> bool {
    path.starts_with(&format!("{BOOT_DIR}/"))
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Change {
    Write,
    NewCopy,
}

struct Planned {
    path: String,
    change: Change,
}

fn manifest_path(path: &str) -> Result<String, String> {
    services::manifest_path(path).map_err(|error| error.to_string())
}

fn previous_manifest(library: &Library) -> Option<ReleaseManifest> {
    let bytes = library.read_file(Path::new(MANIFEST_PATH)).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    services::parse_manifest(&text).ok()
}

fn plan_changes(
    library: &Library,
    manifest: &ReleaseManifest,
    previous: Option<&ReleaseManifest>,
) -> Result<(Vec<Planned>, Vec<String>), String> {
    let mut writes = Vec::new();
    let mut deletes = Vec::new();
    let files = manifest
        .files
        .iter()
        .filter(|(path, _)| {
            path.as_str() != MANIFEST_PATH && (path.starts_with("lpsx/") || is_boot(path))
        })
        .collect::<Vec<_>>();
    for (path, file) in files {
        let size = library.file_len(Path::new(path))?;
        let change = if is_boot(path) {
            let same = match size {
                Some(_) => {
                    library.file_hash(Path::new(path))?.as_deref() == Some(file.sha256.as_str())
                }
                None => false,
            };
            (!same).then_some(Change::Write)
        } else if size.is_none() {
            Some(Change::Write)
        } else if is_preserved(path) {
            None
        } else {
            let old = previous.and_then(|previous| previous.files.get(path));
            let unchanged = old.is_some_and(|old| old.sha256 == file.sha256);
            if unchanged && size == Some(file.size) {
                None
            } else {
                let current = library.file_hash(Path::new(path))?;
                if current.as_deref() == Some(file.sha256.as_str()) {
                    None
                } else if !is_config(path) {
                    Some(Change::Write)
                } else if unchanged {
                    None
                } else if old.is_some() && current.as_deref() == old.map(|old| old.sha256.as_str())
                {
                    Some(Change::Write)
                } else {
                    Some(Change::NewCopy)
                }
            }
        };
        if let Some(change) = change {
            writes.push(Planned {
                path: path.clone(),
                change,
            });
        }
    }
    if let Some(previous) = previous {
        for old in previous.files.keys() {
            if manifest.files.contains_key(old)
                || old.as_str() == MANIFEST_PATH
                || !old.starts_with("lpsx/")
                || is_preserved(old)
            {
                continue;
            }
            let wanted = previous.files[old].sha256.as_str();
            if library.file_hash(Path::new(old))?.as_deref() == Some(wanted) {
                deletes.push(old.clone());
            }
        }
    }
    Ok((writes, deletes))
}

fn apply_planned(
    library: &Library,
    manifest: &ReleaseManifest,
    writes: &[Planned],
    deletes: &[String],
    zip_bytes: Option<&[u8]>,
) -> Result<(u64, u64, u64), String> {
    let mut written = 0_u64;
    let mut new_copies = 0_u64;
    let mut removed = 0_u64;
    if !writes.is_empty() {
        let zip_bytes = zip_bytes.ok_or("The release archive was not downloaded.")?;
        let needed = writes
            .iter()
            .map(|item| (item.path.clone(), item.change))
            .collect::<BTreeSet<_>>();
        let mut archive =
            zip::ZipArchive::new(Cursor::new(zip_bytes)).map_err(|error| error.to_string())?;
        let mut seen = BTreeSet::new();
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(|error| error.to_string())?;
            if entry.is_dir() {
                continue;
            }
            let raw = entry.name().to_owned();
            let path = manifest_path(&raw)?;
            let Some((_, change)) = needed
                .get(&(path.clone(), Change::Write))
                .or_else(|| needed.get(&(path.clone(), Change::NewCopy)))
            else {
                continue;
            };
            let file = manifest
                .files
                .get(&path)
                .ok_or_else(|| format!("{path} is not in the release manifest."))?;
            let mut bytes = Vec::with_capacity(file.size as usize);
            entry
                .read_to_end(&mut bytes)
                .map_err(|error| error.to_string())?;
            if bytes.len() as u64 != file.size || !sha256(&bytes).eq_ignore_ascii_case(&file.sha256)
            {
                return Err(format!(
                    "{path} does not match the release manifest. Nothing more was written."
                ));
            }
            if is_boot(&path) {
                let backup = format!("lpsx/backup/{path}");
                if library.file_len(Path::new(&backup))?.is_none()
                    && let Ok(original) = library.read_file(Path::new(&path))
                {
                    library.write_verified(Path::new(&backup), &original)?;
                }
            }
            let target = match change {
                Change::Write => path.clone(),
                Change::NewCopy => format!("{path}.new"),
            };
            library.write_verified(Path::new(&target), &bytes)?;
            seen.insert(path);
            match change {
                Change::Write => written += 1,
                Change::NewCopy => new_copies += 1,
            }
        }
        if seen.len() != needed.len() {
            return Err("The release archive is missing files the manifest lists.".into());
        }
    }
    for path in deletes {
        library.remove(Path::new(path), false)?;
        removed += 1;
    }
    library.write_verified(
        Path::new(MANIFEST_PATH),
        services::format_manifest(manifest).as_bytes(),
    )?;
    Ok((written, new_copies, removed))
}

/// Apply the release to the selected stick. Returns a short summary for the UI.
pub fn apply_update(
    library: &Library,
    release: &Release,
    on_progress: impl FnMut(u64, u64),
) -> Result<String, String> {
    apply_update_logged(library, release, on_progress, |_| {})
}

/// Apply the release and report the stages an update passes through.
pub fn apply_update_logged(
    library: &Library,
    release: &Release,
    mut on_progress: impl FnMut(u64, u64),
    mut log: impl FnMut(&str),
) -> Result<String, String> {
    log("Reading the release manifest…");
    let manifest = services::fetch_manifest(release)
        .map_err(|error| error.to_string())?
        .ok_or("This release has no manifest, so it cannot be installed safely.")?;
    log(&format!(
        "Manifest ready: {} files and {} directories.",
        manifest.files.len(),
        manifest.directories.len()
    ));
    log("Planning file changes…");
    let previous = previous_manifest(library);
    let (writes, deletes) = plan_changes(library, &manifest, previous.as_ref())?;
    log(&format!(
        "Plan ready: {} files to write and {} files to remove.",
        writes.len(),
        deletes.len()
    ));

    // A release may add folders that the stick does not have yet.
    log("Creating missing directories…");
    for directory in &manifest.directories {
        if directory.starts_with("lpsx/")
            || directory == "lpsx"
            || directory == BOOT_DIR
            || is_boot(directory)
            || directory.starts_with("games/")
        {
            library.create_dir(Path::new(directory))?;
        }
    }

    let zip_bytes = if writes.is_empty() {
        log("The stick already has every file in this release; no download is needed.");
        None
    } else {
        let asset = release
            .asset
            .as_ref()
            .ok_or("The release has no archive asset.")?;
        log("Downloading the release archive…");
        let zip_bytes = services::download_asset(asset, |done, total| on_progress(done, total))
            .map_err(|error| error.to_string())?;
        log(&format!(
            "Archive downloaded ({:.1} MiB).",
            zip_bytes.len() as f64 / 1048576.0
        ));
        let expected = release
            .sha256
            .as_deref()
            .ok_or("This release has no SHA256SUMS entry for its archive.")?;
        log("Verifying the archive checksum…");
        if !sha256(&zip_bytes).eq_ignore_ascii_case(expected) {
            log("Checksum mismatch; nothing was written.");
            return Err(
                "The release archive does not match SHA256SUMS. Nothing was written.".into(),
            );
        }
        log("Archive checksum verified.");
        Some(zip_bytes)
    };
    log("Writing the verified files…");
    let (written, new_copies, removed) =
        apply_planned(library, &manifest, &writes, &deletes, zip_bytes.as_deref())?;
    let summary = format!(
        "LPSX {}. {written} files written, {new_copies} saved as .new, {removed} removed.",
        release.version
    );
    log(&format!(
        "Finished: {written} written, {new_copies} saved as .new, {removed} removed."
    ));
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::ManifestFile;
    use std::fs;
    use std::io::Write;

    fn put(root: &Path, file: &str, contents: &[u8]) {
        let file = root.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, contents).unwrap();
    }

    fn entry(contents: &[u8]) -> ManifestFile {
        ManifestFile {
            sha256: sha256(contents),
            size: contents.len() as u64,
        }
    }

    #[test]
    fn preserves_settings_and_config_when_they_were_edited() {
        assert!(is_preserved("lpsx/settings.ini"));
        assert!(is_preserved("lpsx/profiles/profile1/state"));
        assert!(!is_preserved("lpsx/retroarch/retroarch.cfg"));
        assert!(is_config("lpsx/retroarch/retroarch.cfg"));
        assert!(!is_boot("lpsx/settings.ini"));
    }

    #[test]
    fn keeps_user_settings_and_saves_edited_configs_as_new() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        put(root, "lpsx/VERSION", b"LPSX v0.34.0\n");
        put(root, "lpsx/settings.ini", b"user settings");
        put(root, "lpsx/retroarch/retroarch.cfg", b"user cfg");
        put(root, "lpsx/old.txt", b"old");
        let library = Library::open(root).unwrap();

        let mut previous = ReleaseManifest::default();
        previous
            .files
            .insert("lpsx/retroarch/retroarch.cfg".into(), entry(b"old cfg"));
        previous.files.insert("lpsx/old.txt".into(), entry(b"old"));

        let mut next = ReleaseManifest::default();
        next.files
            .insert("lpsx/settings.ini".into(), entry(b"new settings"));
        next.files
            .insert("lpsx/retroarch/retroarch.cfg".into(), entry(b"new cfg"));

        let (writes, deletes) = plan_changes(&library, &next, Some(&previous)).unwrap();
        assert!(writes.iter().any(|item| {
            item.path == "lpsx/retroarch/retroarch.cfg" && item.change == Change::NewCopy
        }));
        assert!(!writes.iter().any(|item| item.path == "lpsx/settings.ini"));
        assert_eq!(deletes, vec!["lpsx/old.txt".to_owned()]);
    }

    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, data) in files {
            writer.start_file(*name, options).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn applies_a_verified_archive_and_removes_dropped_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        put(root, "lpsx/VERSION", b"LPSX v0.1.0\n");
        put(root, "lpsx/old.txt", b"old");
        let library = Library::open(root).unwrap();

        let mut previous = ReleaseManifest::default();
        previous.files.insert("lpsx/old.txt".into(), entry(b"old"));

        let mut next = ReleaseManifest::default();
        next.files
            .insert("lpsx/VERSION".into(), entry(b"LPSX v0.2.0\n"));
        next.files.insert("lpsx/new.txt".into(), entry(b"new"));
        let (writes, deletes) = plan_changes(&library, &next, Some(&previous)).unwrap();
        assert_eq!(writes.len(), 2);
        assert_eq!(deletes, vec!["lpsx/old.txt".to_owned()]);

        let archive = zip(&[("lpsx/VERSION", b"LPSX v0.2.0\n"), ("lpsx/new.txt", b"new")]);
        let (written, copies, removed) =
            apply_planned(&library, &next, &writes, &deletes, Some(&archive)).unwrap();
        assert_eq!((written, copies, removed), (2, 0, 1));
        assert_eq!(
            fs::read_to_string(root.join("lpsx/VERSION")).unwrap(),
            "LPSX v0.2.0\n"
        );
        assert!(root.join("lpsx/new.txt").is_file());
        assert!(!root.join("lpsx/old.txt").exists());
        assert!(root.join("lpsx/MANIFEST").is_file());
    }
}
