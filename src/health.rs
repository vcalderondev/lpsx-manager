//! Library check: finds what keeps LPSX from showing or launching a game and proposes
//! simple, verified steps to repair it.

use crate::library::{Game, Layout, Library, System, checked, decode};
use std::fs;
use std::path::{Path, PathBuf};

const DISC_MAIN: [&str; 5] = ["cue", "chd", "pbp", "iso", "m3u"];
const META_ONLY: [&str; 9] = [
    "ini", "png", "jpg", "jpeg", "txt", "ogg", "wav", "sbi", "xml",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Debug)]
pub enum Step {
    Move {
        from: PathBuf,
        to: PathBuf,
    },
    SetDiscs {
        dir: PathBuf,
        discs: Vec<String>,
        title: Option<String>,
    },
    RemoveDir {
        dir: PathBuf,
    },
}

#[derive(Clone, Debug)]
pub struct Fix {
    pub label: String,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug)]
pub struct Issue {
    pub id: String,
    pub severity: Severity,
    pub system: String,
    pub title: String,
    pub detail: String,
    pub where_path: Option<String>,
    pub fix: Option<Fix>,
}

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

fn entries(library: &Library, dir: &Path) -> Result<Vec<(PathBuf, bool)>, String> {
    let path = checked(&library.root, dir)?;
    let mut out = Vec::new();
    let list = match fs::read_dir(&path) {
        Ok(list) => list,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(error) => return Err(error.to_string()),
    };
    for entry in list {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let relative = dir.join(entry.file_name());
        let is_dir = entry
            .file_type()
            .map_err(|error| error.to_string())?
            .is_dir();
        out.push((relative, is_dir));
    }
    out.sort_by(|a, b| natural_compare(&a.0.to_string_lossy(), &b.0.to_string_lossy()));
    Ok(out)
}

fn walk(library: &Library, dir: &Path, depth: usize, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if depth == 0 {
        return Ok(());
    }
    for (path, is_dir) in entries(library, dir)? {
        if is_dir {
            walk(library, &path, depth - 1, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

fn ini_value(text: &str, wanted: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with([';', '#', '[']) {
            continue;
        }
        if let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case(wanted)
        {
            return Some(value.trim().to_owned());
        }
    }
    None
}

fn cue_refs(library: &Library, cue: &Path) -> Vec<String> {
    let Ok(bytes) = library.read_file(cue) else {
        return Vec::new();
    };
    let text = decode(&bytes);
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

fn known_path(files: &[PathBuf], wanted: &Path) -> Option<PathBuf> {
    let wanted = wanted.to_string_lossy().to_lowercase();
    files
        .iter()
        .find(|file| file.to_string_lossy().to_lowercase() == wanted)
        .cloned()
}

fn disc_bundle(library: &Library, main: &Path, files: &[PathBuf]) -> Vec<PathBuf> {
    let mut bundle = vec![main.to_path_buf()];
    let Some(dir) = main.parent() else {
        return bundle;
    };
    if extension(main) == "cue" {
        for reference in cue_refs(library, main) {
            if let Some(found) = known_path(files, &dir.join(reference))
                && !bundle.contains(&found)
            {
                bundle.push(found);
            }
        }
    }
    let sbi = dir.join(format!("{}.sbi", stem(main)));
    if let Some(found) = known_path(files, &sbi)
        && !bundle.contains(&found)
    {
        bundle.push(found);
    }
    bundle
}

fn ordered(names: Vec<String>) -> Vec<String> {
    let mut names = names;
    names.sort_by(|a, b| natural_compare(a, b));
    names.dedup();
    names
}

fn title_from_stem(name: &str) -> String {
    let base = name.split(['(', '[']).next().unwrap_or(name).trim();
    if base.is_empty() {
        name.to_owned()
    } else {
        base.to_owned()
    }
}

fn check_psc(library: &Library, system: &System) -> Result<Vec<Issue>, String> {
    let mut issues = Vec::new();
    let disc_exts = system
        .extensions
        .iter()
        .filter(|ext| DISC_MAIN.contains(&ext.as_str()))
        .cloned()
        .chain(std::iter::once("iso".into()))
        .collect::<Vec<_>>();
    let list = entries(library, &system.dir)?;
    let mut folders = Vec::new();
    let mut loose = Vec::new();
    for (path, is_dir) in &list {
        if *is_dir {
            folders.push(path.clone());
        } else if disc_exts.contains(&extension(path)) {
            loose.push(path.clone());
        }
    }
    let mut max = 0_u32;
    for folder in &folders {
        if let Some(name) = folder.file_name().and_then(|value| value.to_str())
            && name.bytes().all(|byte| byte.is_ascii_digit())
            && let Ok(value) = name.parse::<u32>()
        {
            max = max.max(value);
        }
    }
    let mut next = max + 1;
    let top_files = list
        .iter()
        .filter(|(_, is_dir)| !*is_dir)
        .map(|(path, _)| path.clone())
        .collect::<Vec<_>>();

    for main in loose {
        let game_dir = system.dir.join(next.to_string());
        next += 1;
        let bundle = disc_bundle(library, &main, &top_files);
        let mut steps = bundle
            .iter()
            .map(|file| Step::Move {
                from: file.clone(),
                to: game_dir.join(file_name(file)),
            })
            .collect::<Vec<_>>();
        let disc = stem(&main);
        steps.push(Step::SetDiscs {
            dir: game_dir.clone(),
            discs: vec![disc.clone()],
            title: Some(title_from_stem(disc.replace("(PS1) ", "").trim())),
        });
        issues.push(Issue {
            id: format!("loose:{}", main.display()),
            severity: Severity::Error,
            system: system.id.clone(),
            title: format!("{} is not in a game folder", file_name(&main)),
            detail: "LPSX only lists games that have their own folder with a Game.ini.".into(),
            where_path: Some(main.to_string_lossy().into_owned()),
            fix: Some(Fix {
                label: format!("Move it to {}", game_dir.display()),
                steps,
            }),
        });
    }

    for folder in folders {
        let mut files = Vec::new();
        walk(library, &folder, 3, &mut files)?;
        let top = files
            .iter()
            .filter(|file| file.parent() == Some(folder.as_path()))
            .cloned()
            .collect::<Vec<_>>();
        let nested = files
            .iter()
            .filter(|file| {
                file.parent() != Some(folder.as_path()) && disc_exts.contains(&extension(file))
            })
            .cloned()
            .collect::<Vec<_>>();
        let ini_file = top
            .iter()
            .find(|file| file_name(file).eq_ignore_ascii_case("game.ini"))
            .cloned();
        let (discs, title) = match &ini_file {
            Some(ini) => {
                let text = library
                    .read_file(ini)
                    .map(|bytes| decode(&bytes))
                    .unwrap_or_default();
                let discs = ini_value(&text, "Discs")
                    .unwrap_or_default()
                    .split(',')
                    .map(str::trim)
                    .filter(|disc| !disc.is_empty())
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                (discs, ini_value(&text, "Title").unwrap_or_default())
            }
            None => (Vec::new(), String::new()),
        };
        let mains = top
            .iter()
            .filter(|file| disc_exts.contains(&extension(file)))
            .cloned()
            .collect::<Vec<_>>();
        if ini_file.is_none() && mains.is_empty() && nested.is_empty() {
            continue;
        }
        let label = if title.trim().is_empty() {
            file_name(&folder)
        } else {
            title
        };
        if !nested.is_empty() {
            let mut steps = Vec::new();
            for main in &nested {
                let bundle = disc_bundle(library, main, &files);
                for file in bundle {
                    steps.push(Step::Move {
                        from: file.clone(),
                        to: folder.join(file_name(&file)),
                    });
                }
            }
            let names = mains
                .iter()
                .chain(nested.iter())
                .map(|main| stem(main))
                .collect::<Vec<_>>();
            let discs = ordered(names);
            steps.push(Step::SetDiscs {
                dir: folder.clone(),
                discs: discs.clone(),
                title: Some(if label.trim().is_empty() {
                    title_from_stem(discs.first().map(String::as_str).unwrap_or(""))
                } else {
                    label.clone()
                }),
            });
            issues.push(Issue {
                id: format!("nested:{}", folder.display()),
                severity: Severity::Error,
                system: system.id.clone(),
                title: format!("{label}: discs inside a subfolder"),
                detail: "LPSX only looks for disc files directly in the game folder.".into(),
                where_path: Some(folder.to_string_lossy().into_owned()),
                fix: Some(Fix {
                    label: "Move the disc files up into the game folder".into(),
                    steps,
                }),
            });
            continue;
        }
        let main_stems = mains.iter().map(|main| stem(main)).collect::<Vec<_>>();
        if ini_file.is_none() {
            let discs = ordered(main_stems);
            issues.push(Issue {
                id: format!("noini:{}", folder.display()),
                severity: Severity::Error,
                system: system.id.clone(),
                title: format!("{}: no Game.ini", file_name(&folder)),
                detail: "LPSX skips folders without a Game.ini.".into(),
                where_path: Some(folder.to_string_lossy().into_owned()),
                fix: Some(Fix {
                    label: format!("Create Game.ini with Discs={}", discs.join(",")),
                    steps: vec![Step::SetDiscs {
                        dir: folder.clone(),
                        discs: discs.clone(),
                        title: Some(title_from_stem(
                            discs.first().map(String::as_str).unwrap_or(""),
                        )),
                    }],
                }),
            });
            continue;
        }
        let missing = discs
            .iter()
            .filter(|disc| {
                !main_stems
                    .iter()
                    .any(|stem| stem.eq_ignore_ascii_case(disc))
            })
            .cloned()
            .collect::<Vec<_>>();
        let unlisted = main_stems
            .iter()
            .filter(|stem| !discs.iter().any(|disc| disc.eq_ignore_ascii_case(stem)))
            .cloned()
            .collect::<Vec<_>>();
        if discs.is_empty() || !missing.is_empty() || !unlisted.is_empty() {
            let ordered_discs = ordered(main_stems);
            let mut detail = Vec::new();
            if discs.is_empty() {
                detail.push("Game.ini has no Discs=.".to_owned());
            }
            if !missing.is_empty() {
                detail.push(format!("Listed but not found: {}.", missing.join(", ")));
            }
            if !unlisted.is_empty() {
                detail.push(format!("Not listed: {}.", unlisted.join(", ")));
            }
            issues.push(Issue {
                id: format!("discs:{}", folder.display()),
                severity: if missing.is_empty() && !discs.is_empty() {
                    Severity::Warning
                } else {
                    Severity::Error
                },
                system: system.id.clone(),
                title: format!("{label}: Discs= does not match the disc files"),
                detail: detail.join(" "),
                where_path: Some(folder.to_string_lossy().into_owned()),
                fix: (!ordered_discs.is_empty()).then(|| Fix {
                    label: format!("Set Discs={}", ordered_discs.join(",")),
                    steps: vec![Step::SetDiscs {
                        dir: folder.clone(),
                        discs: ordered_discs,
                        title: None,
                    }],
                }),
            });
        }
        for main in mains.iter().filter(|main| extension(main) == "cue") {
            let lost = cue_refs(library, main)
                .into_iter()
                .filter(|reference| {
                    let path = main
                        .parent()
                        .unwrap_or(Path::new(""))
                        .join(reference)
                        .to_string_lossy()
                        .to_lowercase();
                    !files
                        .iter()
                        .any(|file| file.to_string_lossy().to_lowercase() == path)
                })
                .collect::<Vec<_>>();
            if !lost.is_empty() {
                issues.push(Issue {
                    id: format!("cue:{}", main.display()),
                    severity: Severity::Error,
                    system: system.id.clone(),
                    title: format!("{label}: {} points to missing files", file_name(main)),
                    detail: format!(
                        "Missing: {}. The game will not start until they are copied next to the .cue.",
                        lost.join(", ")
                    ),
                    where_path: Some(main.to_string_lossy().into_owned()),
                    fix: None,
                });
            }
        }
    }
    let no_cover = system
        .games
        .iter()
        .filter(|game| game.cover.is_none())
        .count();
    if no_cover > 0 {
        issues.push(Issue {
            id: format!("covers:{}", system.id),
            severity: Severity::Info,
            system: system.id.clone(),
            title: format!("{no_cover} {} games without a cover", system.name),
            detail: "Open a game and fetch or choose its cover.".into(),
            where_path: None,
            fix: None,
        });
    }
    Ok(issues)
}

fn check_files(library: &Library, system: &System) -> Result<Vec<Issue>, String> {
    let mut issues = Vec::new();
    let mut files = Vec::new();
    walk(library, &system.dir, 3, &mut files)?;
    let top = files
        .iter()
        .filter(|file| file.parent() == Some(system.dir.as_path()))
        .map(|file| file_name(file).to_lowercase())
        .collect::<std::collections::BTreeSet<_>>();
    for file in &files {
        if file.parent() == Some(system.dir.as_path())
            || !system.extensions.contains(&extension(file))
        {
            continue;
        }
        let directory = file.parent().unwrap_or(Path::new(""));
        let file_stem = stem(file);
        let companions = files
            .iter()
            .filter(|other| {
                other.parent() == Some(directory)
                    && *other != file
                    && stem(other).starts_with(&file_stem)
                    && META_ONLY.contains(&extension(other).as_str())
            })
            .cloned()
            .collect::<Vec<_>>();
        let clash = top.contains(&file_name(file).to_lowercase());
        let mut destinations = vec![file.clone()];
        destinations.extend(companions);
        issues.push(Issue {
            id: format!("sub:{}", file.display()),
            severity: Severity::Error,
            system: system.id.clone(),
            title: format!("{} is in a subfolder", title_from_stem(&file_stem)),
            detail: format!(
                "LPSX only lists ROMs directly in {}.{}",
                system.dir.display(),
                if clash {
                    " A file with the same name is already there."
                } else {
                    ""
                }
            ),
            where_path: Some(file.to_string_lossy().into_owned()),
            fix: (!clash).then(|| Fix {
                label: format!("Move it to {}", system.dir.display()),
                steps: destinations
                    .into_iter()
                    .map(|source| Step::Move {
                        from: source.clone(),
                        to: system.dir.join(file_name(&source)),
                    })
                    .collect(),
            }),
        });
    }
    let odd = files
        .iter()
        .filter(|file| {
            file.parent() == Some(system.dir.as_path())
                && !system.extensions.contains(&extension(file))
                && !META_ONLY.contains(&extension(file).as_str())
        })
        .cloned()
        .collect::<Vec<_>>();
    if !odd.is_empty() {
        issues.push(Issue {
            id: format!("ext:{}", system.id),
            severity: Severity::Warning,
            system: system.id.clone(),
            title: format!("{} files {} can’t open", odd.len(), system.name),
            detail: format!(
                "Accepted: {}. Found: {}.",
                system
                    .extensions
                    .iter()
                    .map(|ext| format!(".{ext}"))
                    .collect::<Vec<_>>()
                    .join(", "),
                odd.iter()
                    .map(|file| file_name(file))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            where_path: Some(system.dir.to_string_lossy().into_owned()),
            fix: None,
        });
    }
    let no_cover = system
        .games
        .iter()
        .filter(|game| game.cover.is_none())
        .count();
    if no_cover > 0 {
        issues.push(Issue {
            id: format!("covers:{}", system.id),
            severity: Severity::Info,
            system: system.id.clone(),
            title: format!("{no_cover} {} games without a cover", system.name),
            detail: "Open a game and fetch or choose its cover.".into(),
            where_path: None,
            fix: None,
        });
    }
    let no_info = system
        .games
        .iter()
        .filter(|game| library.file_len(&game.ini).ok().flatten().is_none())
        .count();
    if no_info > 0 {
        issues.push(Issue {
            id: format!("info:{}", system.id),
            severity: Severity::Info,
            system: system.id.clone(),
            title: format!("{no_info} {} games without details", system.name),
            detail: "Open a game and fill in its information.".into(),
            where_path: None,
            fix: None,
        });
    }
    Ok(issues)
}

pub fn check_library(library: &Library) -> Result<Vec<Issue>, String> {
    let mut issues = Vec::new();
    for system in &library.systems {
        match system.layout {
            Layout::PlayStation => issues.extend(check_psc(library, system)?),
            Layout::Files => issues.extend(check_files(library, system)?),
            Layout::Apps => {}
        }
    }
    issues.sort_by_key(|issue| issue.severity);
    Ok(issues)
}

fn set_ini_values(original: Option<&str>, values: &[(&str, String)]) -> String {
    let default = "[Game]\n";
    let text = original.unwrap_or(default);
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines = text.lines().map(str::to_owned).collect::<Vec<_>>();
    let mut applied = std::collections::BTreeSet::new();
    for line in &mut lines {
        let trimmed = line.trim();
        if trimmed.starts_with([';', '#', '[']) {
            continue;
        }
        if let Some((key, _)) = trimmed.split_once('=')
            && let Some((name, value)) = values
                .iter()
                .find(|(name, _)| key.trim().eq_ignore_ascii_case(name))
        {
            *line = format!("{key}={value}");
            applied.insert((*name).to_owned());
        }
    }
    if lines.is_empty() {
        lines.push("[Game]".into());
    }
    let target = lines
        .iter()
        .position(|line| line.trim().eq_ignore_ascii_case("[Game]"));
    let insert_at = match target {
        Some(index) => {
            let next_section = lines
                .iter()
                .enumerate()
                .skip(index + 1)
                .find(|(_, line)| line.trim().starts_with('['))
                .map_or(lines.len(), |(index, _)| index);
            next_section
        }
        None => {
            lines.push("[Game]".into());
            lines.len()
        }
    };
    let additions = values
        .iter()
        .filter(|(name, value)| !applied.contains(*name) && !value.is_empty())
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>();
    lines.splice(insert_at..insert_at, additions);
    lines.join(eol) + eol
}

pub fn apply_fix(library: &Library, fix: &Fix) -> Result<(), String> {
    for step in &fix.steps {
        match step {
            Step::Move { from, to } => library.move_path(from, to)?,
            Step::SetDiscs { dir, discs, title } => {
                let ini = dir.join("Game.ini");
                let existing = library
                    .file_len(&ini)?
                    .is_some()
                    .then(|| library.read_file(&ini).map(|bytes| decode(&bytes)))
                    .transpose()
                    .map_err(|error| error.to_string())?;
                let original = existing.as_deref();
                let mut values = vec![("Discs", discs.join(","))];
                if let Some(title) = title {
                    values.push(("Title", title.clone()));
                }
                if original.is_none() {
                    values.push(("Publisher", String::new()));
                    values.push(("Players", "1".into()));
                    values.push(("Year", String::new()));
                }
                let text = set_ini_values(original, &values);
                library.write_verified(&ini, text.as_bytes())?;
            }
            Step::RemoveDir { dir } => {
                let mut files = Vec::new();
                walk(library, dir, 3, &mut files)?;
                if files.iter().all(|file| {
                    META_ONLY.contains(&extension(file).as_str())
                        || file.to_string_lossy().contains("/.pcsx/")
                }) {
                    library.remove(dir, true)?;
                }
            }
        }
    }
    Ok(())
}

pub fn summary(issues: &[Issue]) -> String {
    let errors = issues
        .iter()
        .filter(|issue| issue.severity == Severity::Error)
        .count();
    let warnings = issues
        .iter()
        .filter(|issue| issue.severity == Severity::Warning)
        .count();
    let info = issues
        .iter()
        .filter(|issue| issue.severity == Severity::Info)
        .count();
    format!("{errors} errors, {warnings} warnings, {info} notes")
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

    fn fix_issue(library: &Library, issues: &[Issue], id: &str) {
        let issue = issues
            .iter()
            .find(|issue| issue.id == id)
            .unwrap_or_else(|| panic!("missing issue {id}"));
        apply_fix(library, issue.fix.as_ref().unwrap()).unwrap();
    }

    #[test]
    fn proposes_and_repairs_a_loose_loose_disc_and_a_missing_ini() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        put(root, "lpsx/VERSION", b"LPSX v0.34.0\n");
        put(root, "games/psx/LOOSE.chd", b"disc");
        put(root, "games/psx/1/Game.ini", b"[Game]\nTitle=No Discs\n");
        put(root, "games/psx/1/Disc.chd", b"disc");
        let library = Library::open(root).unwrap();
        let issues = check_library(&library).unwrap();
        assert!(issues.iter().any(|issue| issue.id.starts_with("loose:")));
        assert!(issues.iter().any(|issue| issue.id.starts_with("discs:")));

        fix_issue(&library, &issues, "loose:games/psx/LOOSE.chd");
        fix_issue(&library, &issues, "discs:games/psx/1");

        let library = Library::open(root).unwrap();
        let system = library.systems.iter().find(|s| s.id == "psx").unwrap();
        assert_eq!(system.games.len(), 2);
        assert!(system.games.iter().all(|game| !game.missing_content));
        assert!(
            fs::read_to_string(root.join("games/psx/1/Game.ini"))
                .unwrap()
                .contains("Discs=Disc")
        );
        assert!(
            fs::read_to_string(root.join("games/psx/2/Game.ini"))
                .unwrap()
                .contains("Discs=LOOSE")
        );
    }

    #[test]
    fn moves_a_rom_and_its_metadata_out_of_a_subfolder() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        put(root, "lpsx/VERSION", b"LPSX v0.34.0\n");
        put(root, "games/gba/Sub/Adventure.gba", b"rom");
        put(
            root,
            "games/gba/Sub/Adventure.ini",
            b"[Game]\nTitle=Adventure\n",
        );
        let library = Library::open(root).unwrap();
        let issues = check_library(&library).unwrap();
        let issue = issues
            .iter()
            .find(|issue| issue.id.starts_with("sub:"))
            .unwrap();
        apply_fix(&library, issue.fix.as_ref().unwrap()).unwrap();
        assert!(root.join("games/gba/Adventure.gba").is_file());
        assert!(root.join("games/gba/Adventure.ini").is_file());
    }
}
