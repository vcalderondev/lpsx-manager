//! Migration from Project Eris, AutoBleem, BleemSync and RetroBoot. The plan only
//! reads; applying it copies games and generated metadata and never deletes or
//! overwrites an existing destination.

use crate::library::{Library, decode};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frontend {
    Eris,
    BleemSync,
    BleemSync0,
    AutoBleem,
    RetroBoot,
}

impl Frontend {
    pub fn name(self) -> &'static str {
        match self {
            Self::Eris => "Project Eris",
            Self::BleemSync => "BleemSync 1.x",
            Self::BleemSync0 => "BleemSync 0.x",
            Self::AutoBleem => "AutoBleem",
            Self::RetroBoot => "RetroArch (RetroBoot)",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Eris => "eris",
            Self::BleemSync => "bleemsync",
            Self::BleemSync0 => "bleemsync0",
            Self::AutoBleem => "autobleem",
            Self::RetroBoot => "retroboot",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Detection {
    pub frontend: Frontend,
    pub version: Option<String>,
    pub evidence: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Copy,
    Convert,
    Skip,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Convert => "convert",
            Self::Skip => "skip",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Game,
    Art,
    Save,
    State,
    System,
    Core,
    App,
    Config,
    Options,
    Remap,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Game => "game",
            Self::Art => "art",
            Self::Save => "save",
            Self::State => "state",
            Self::System => "system",
            Self::Core => "core",
            Self::App => "app",
            Self::Config => "config",
            Self::Options => "options",
            Self::Remap => "remap",
        }
    }
}

#[derive(Clone, Debug)]
pub enum Op {
    Copy { from: PathBuf, to: PathBuf },
    Write { to: PathBuf, bytes: Vec<u8> },
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: String,
    pub kind: Kind,
    pub action: Action,
    pub frontend: Frontend,
    pub label: String,
    pub system: Option<String>,
    pub sources: Vec<PathBuf>,
    pub dest: Option<PathBuf>,
    pub bytes: u64,
    pub ops: Vec<Op>,
    pub reason: Option<String>,
    pub detail: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub has_lpsx: bool,
    pub frontends: Vec<Detection>,
    pub items: Vec<Item>,
}

impl Plan {
    pub fn summarize(&self) -> String {
        let mut copy = 0;
        let mut convert = 0;
        let mut skip = 0;
        for item in &self.items {
            match item.action {
                Action::Copy => copy += 1,
                Action::Convert => convert += 1,
                Action::Skip => skip += 1,
            }
        }
        format!(
            "{} frontends, {copy} copy, {convert} convert, {skip} skipped",
            self.frontends.len()
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct Applied {
    pub written: usize,
    pub existed: usize,
}

fn exists(library: &Library, relative: &str) -> bool {
    fs::symlink_metadata(library.root.join(relative)).is_ok()
}

fn list_dirs(library: &Library, relative: impl AsRef<Path>) -> Vec<String> {
    let Ok(entries) = fs::read_dir(library.root.join(relative.as_ref())) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    names.sort();
    names
}

fn list_files(library: &Library, relative: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(library.root.join(relative)) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_file())
            && !entry.file_name().to_string_lossy().starts_with('.')
        {
            files.push(relative.join(entry.file_name()));
        }
    }
    files.sort();
    files
}

fn walk(library: &Library, relative: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(library.root.join(relative)) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = relative.join(entry.file_name());
        if kind.is_dir() {
            walk(library, &path, depth - 1, out);
        } else if kind.is_file() {
            out.push(path);
        }
    }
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

fn version_value(text: &str) -> Option<String> {
    for line in text.lines() {
        if let Some((key, value)) = line.split_once(':')
            && key.trim().eq_ignore_ascii_case("Version")
        {
            return Some(value.trim().to_owned());
        }
    }
    None
}

fn read_text(library: &Library, relative: &Path) -> Option<String> {
    library.read_file(relative).ok().map(|bytes| decode(&bytes))
}

fn safe_name(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || ch.is_control() {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let trimmed = out.trim_end_matches(['.', ' ']).trim();
    if trimmed.is_empty() {
        "game".into()
    } else {
        trimmed.chars().take(120).collect()
    }
}

fn title_from_stem(name: &str) -> String {
    let base = name.split(['(', '[']).next().unwrap_or(name).trim();
    if base.is_empty() {
        name.to_owned()
    } else {
        base.to_owned()
    }
}

fn claim(claimed: &mut BTreeSet<String>, destination: &Path) -> bool {
    claimed.insert(destination.to_string_lossy().to_lowercase())
}

fn memcard_raw(bytes: &[u8]) -> Option<Vec<u8>> {
    const SIZE: usize = 128 * 1024;
    let raw = if bytes.len() == SIZE && bytes.starts_with(b"MC") {
        bytes.to_vec()
    } else if bytes.len() == SIZE + 3904
        && bytes.starts_with(b"123-456-STD")
        && bytes[3904..].starts_with(b"MC")
    {
        bytes[3904..].to_vec()
    } else if bytes.len() == SIZE + 64
        && bytes.starts_with(b"VgsM")
        && bytes[64..].starts_with(b"MC")
    {
        bytes[64..].to_vec()
    } else {
        return None;
    };
    Some(raw)
}

fn memcard_empty(raw: &[u8]) -> bool {
    !(1..16).any(|index| raw.get(index * 128) == Some(&0x51))
}

fn retroarch_root(frontend: Frontend) -> Option<&'static str> {
    match frontend {
        Frontend::Eris => Some("project_eris/opt/retroarch"),
        Frontend::BleemSync => Some("bleemsync/opt/retroarch"),
        Frontend::AutoBleem | Frontend::RetroBoot => Some("retroarch"),
        Frontend::BleemSync0 => None,
    }
}

fn retroarch_dirs(frontend: Frontend) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let root = PathBuf::from(retroarch_root(frontend)?);
    match frontend {
        Frontend::Eris | Frontend::BleemSync => Some((
            root.join("config/retroarch/playlists"),
            root.join("config/retroarch/thumbnails"),
            root.join("config/retroarch/cores"),
        )),
        Frontend::AutoBleem | Frontend::RetroBoot => Some((
            root.join("playlists"),
            root.join("thumbnails"),
            root.join("cores"),
        )),
        Frontend::BleemSync0 => None,
    }
}

#[derive(Clone, Debug)]
struct PlaylistEntry {
    label: String,
    playlist: String,
}

fn stick_path(path: &str) -> Option<PathBuf> {
    let path = path.trim();
    if let Some(relative) = path.strip_prefix("/media/") {
        Some(PathBuf::from(relative))
    } else if !path.starts_with('/') && !path.is_empty() {
        Some(PathBuf::from(path))
    } else {
        None
    }
}

fn parse_playlist(text: &str) -> Vec<(String, String)> {
    let trimmed = text.trim();
    if trimmed.starts_with('{') {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            return Vec::new();
        };
        return value
            .get("items")
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|item| {
                        (
                            item.get("path")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("")
                                .to_owned(),
                            item.get("label")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("")
                                .to_owned(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
    }
    let lines = trimmed.lines().collect::<Vec<_>>();
    lines
        .chunks(6)
        .filter_map(|chunk| {
            let path = chunk.first()?.trim();
            if path.is_empty() {
                None
            } else {
                Some((
                    path.to_owned(),
                    chunk
                        .get(1)
                        .map(|line| line.trim())
                        .unwrap_or("")
                        .to_owned(),
                ))
            }
        })
        .collect()
}

fn playlist_index(library: &Library, frontend: Frontend) -> BTreeMap<String, PlaylistEntry> {
    let mut out = BTreeMap::new();
    let Some((playlists, _, _)) = retroarch_dirs(frontend) else {
        return out;
    };
    for file in list_files(library, &playlists) {
        if extension(&file) != "lpl" {
            continue;
        }
        let Some(text) = read_text(library, &file) else {
            continue;
        };
        let playlist = stem(&file);
        for (path, label) in parse_playlist(&text) {
            if let Some(stick) = stick_path(&path) {
                let key = stick.to_string_lossy().replace('\\', "/").to_lowercase();
                out.insert(
                    key,
                    PlaylistEntry {
                        label,
                        playlist: playlist.clone(),
                    },
                );
            }
        }
    }
    out
}

fn thumb_name(label: &str) -> String {
    label
        .chars()
        .map(|ch| {
            if matches!(
                ch,
                '&' | '*' | '/' | ':' | '`' | '<' | '>' | '?' | '\\' | '|'
            ) {
                '_'
            } else {
                ch
            }
        })
        .collect()
}

fn lpsx_core_for(file: &str) -> Option<&'static str> {
    let name = file.trim_end_matches(".so").trim_end_matches("_libretro");
    match name {
        "pcsx_rearmed"
        | "pcsx_rearmed_interpreter"
        | "pcsx_rearmed_neon"
        | "pcsx1"
        | "mednafen_psx"
        | "mednafen_psx_hw"
        | "swanstation"
        | "duckstation" => Some("pcsx_rearmed"),
        "fceumm" | "nestopia" | "quicknes" | "mesen" => Some("fceumm"),
        "snes9x"
        | "snes9x2002"
        | "snes9x2005"
        | "snes9x2005_plus"
        | "snes9x2010"
        | "bsnes_mercury_performance" => Some("snes9x"),
        "genesis_plus_gx" | "genesis_plus_gx_wide" | "picodrive" => Some("genesis_plus_gx"),
        "gambatte" | "gearboy" | "tgbdual" | "sameboy" => Some("gambatte"),
        "gpsp" | "mgba" | "vba_next" | "vbam" | "meteor" => Some("gpsp"),
        "mupen64plus_next" | "mupen64plus_next_gles3" | "mupen64plus" => Some("mupen64plus_next"),
        "ppsspp" => Some("ppsspp"),
        "fbneo" | "fbalpha" | "mame2003" | "mame2003_plus" => Some("fbneo"),
        _ => None,
    }
}

struct LpsxCore {
    opt_name: &'static str,
    prefix: &'static str,
    built: bool,
}

const LPSX_CORES: [LpsxCore; 9] = [
    LpsxCore {
        opt_name: "PCSX-ReARMed",
        prefix: "pcsx_rearmed_",
        built: true,
    },
    LpsxCore {
        opt_name: "FCEUmm",
        prefix: "fceumm_",
        built: true,
    },
    LpsxCore {
        opt_name: "Snes9x",
        prefix: "snes9x_",
        built: true,
    },
    LpsxCore {
        opt_name: "Genesis Plus GX",
        prefix: "genesis_plus_gx_",
        built: true,
    },
    LpsxCore {
        opt_name: "Gambatte",
        prefix: "gambatte_",
        built: true,
    },
    LpsxCore {
        opt_name: "gpSP",
        prefix: "gpsp_",
        built: true,
    },
    LpsxCore {
        opt_name: "Mupen64Plus-Next",
        prefix: "mupen64plus-",
        built: true,
    },
    LpsxCore {
        opt_name: "PPSSPP",
        prefix: "ppsspp_",
        built: true,
    },
    LpsxCore {
        opt_name: "FinalBurn Neo",
        prefix: "fbneo-",
        built: false,
    },
];

fn foreign_core_opt_name(name: &str) -> Option<&'static str> {
    let name = name.to_lowercase();
    Some(match name.as_str() {
        "pcsx-rearmed"
        | "pcsx-rearmed interpreter"
        | "pcsx-rearmed neon"
        | "pcsx1"
        | "beetle psx"
        | "beetle psx hw" => "PCSX-ReARMed",
        "fceumm" | "nestopia" | "quicknes" | "mesen" => "FCEUmm",
        "snes9x"
        | "snes9x 2002"
        | "snes9x 2005"
        | "snes9x 2005 plus"
        | "snes9x 2010"
        | "bsnes-mercury performance" => "Snes9x",
        "genesis plus gx" | "genesis plus gx wide" | "picodrive" => "Genesis Plus GX",
        "gambatte" | "gearboy" | "tgb dual" | "sameboy" => "Gambatte",
        "gpsp" | "mgba" | "vba next" | "vba-m" | "meteor" => "gpSP",
        "mupen64plus-next" | "mupen64plus-next gles3" | "mupen64plus" => "Mupen64Plus-Next",
        "ppsspp" => "PPSSPP",
        "fbneo" | "fb alpha" | "fb alpha 2012" | "mame 2003" | "mame 2003-plus" => "FinalBurn Neo",
        _ => return None,
    })
}

fn lpsx_core_by_opt(opt_name: &str) -> Option<&'static LpsxCore> {
    LPSX_CORES
        .iter()
        .find(|core| core.opt_name.eq_ignore_ascii_case(opt_name))
}

fn ra_config_dir(frontend: Frontend) -> Option<PathBuf> {
    let root = PathBuf::from(retroarch_root(frontend)?);
    Some(match frontend {
        Frontend::Eris | Frontend::BleemSync => root.join("config/retroarch/config"),
        Frontend::AutoBleem | Frontend::RetroBoot => root.join("config"),
        Frontend::BleemSync0 => return None,
    })
}

fn ra_remaps_dir(frontend: Frontend) -> Option<PathBuf> {
    Some(ra_config_dir(frontend)?.join("remaps"))
}

fn ra_cfg_file(library: &Library, frontend: Frontend) -> Option<PathBuf> {
    let root = PathBuf::from(retroarch_root(frontend)?);
    let candidates = match frontend {
        Frontend::Eris | Frontend::BleemSync => {
            vec![root.join("config/retroarch/retroarch.cfg")]
        }
        Frontend::AutoBleem | Frontend::RetroBoot => {
            vec![
                root.join("retroarch.cfg"),
                root.join("config/retroarch.cfg"),
            ]
        }
        Frontend::BleemSync0 => Vec::new(),
    };
    candidates
        .into_iter()
        .find(|path| library.file_len(path).ok().flatten().is_some())
}

fn ra_core_options_file(library: &Library, frontend: Frontend) -> Option<PathBuf> {
    let root = PathBuf::from(retroarch_root(frontend)?);
    let candidates = match frontend {
        Frontend::Eris | Frontend::BleemSync => {
            vec![root.join("config/retroarch/retroarch-core-options.cfg")]
        }
        Frontend::AutoBleem | Frontend::RetroBoot => vec![
            root.join("config/retroarch-core-options.cfg"),
            root.join("retroarch-core-options.cfg"),
        ],
        Frontend::BleemSync0 => Vec::new(),
    };
    candidates
        .into_iter()
        .find(|path| library.file_len(path).ok().flatten().is_some())
}

fn parse_ra_cfg(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let mut value = value.trim();
        if let Some(quoted) = value.strip_prefix('"') {
            value = quoted.split('"').next().unwrap_or(quoted);
        }
        out.entry(key.to_owned()).or_insert(value.to_owned());
    }
    out
}

fn ra_cfg_to_string(cfg: &BTreeMap<String, String>) -> String {
    let mut text = String::new();
    for (key, value) in cfg {
        text.push_str(&format!("{key} = \"{value}\"\n"));
    }
    text
}

fn is_portable_key(key: &str, same_driver: bool) -> bool {
    if key.contains("path") || key.contains("directory") || key.ends_with("_dir") {
        return false;
    }
    if matches!(
        key,
        "aspect_ratio_index"
            | "video_scale_integer"
            | "video_rotation"
            | "video_allow_rotate"
            | "fastforward_ratio"
            | "slowmotion_ratio"
            | "savestate_auto_index"
            | "input_turbo_period"
            | "input_duty_cycle"
            | "input_analog_deadzone"
            | "input_analog_sensitivity"
            | "audio_volume"
            | "audio_mute_enable"
            | "menu_swap_ok_cancel_buttons"
    ) || key.starts_with("rewind_")
        || key.starts_with("cheevos_")
        || key.starts_with("run_ahead_")
        || (key.starts_with("input_player") && key.ends_with("_analog_dpad_mode"))
        || key.starts_with("input_libretro_device_p")
    {
        return true;
    }
    same_driver
        && ((key.starts_with("input_") && (key.ends_with("_btn") || key.ends_with("_axis")))
            || matches!(
                key,
                "input_enable_hotkey"
                    | "input_hotkey_block_delay"
                    | "input_menu_toggle_gamepad_combo"
                    | "input_quit_gamepad_combo"
            ))
}

fn translate_ra_cfg(cfg: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let same_driver = cfg
        .get("input_joypad_driver")
        .is_some_and(|driver| driver == "udev");
    cfg.iter()
        .filter(|(key, _)| is_portable_key(key, same_driver))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

fn merged_cfg(
    library: &Library,
    destination: &Path,
    foreign: &BTreeMap<String, String>,
    prefix: Option<&str>,
) -> (Vec<u8>, usize) {
    let mut cfg = library
        .read_file(destination)
        .ok()
        .map(|bytes| parse_ra_cfg(&decode(&bytes)))
        .unwrap_or_default();
    let before = cfg.len();
    for (key, value) in foreign {
        if prefix.is_some_and(|prefix| !key.starts_with(prefix)) {
            continue;
        }
        cfg.entry(key.clone()).or_insert_with(|| value.clone());
    }
    let added = cfg.len().saturating_sub(before);
    (ra_cfg_to_string(&cfg).into_bytes(), added)
}

#[allow(clippy::too_many_arguments)]
fn plan_psc_saves(
    library: &Library,
    frontend: Frontend,
    name: &str,
    game_dir: &Path,
    ini_text: &str,
    disc1: &str,
    title: &str,
    items: &mut Vec<Item>,
    next: &mut usize,
    claimed: &mut BTreeSet<String>,
) {
    let shared = ini_value(ini_text, "memcard").unwrap_or_default();
    let card = if frontend == Frontend::AutoBleem
        && !shared.trim().is_empty()
        && !shared.trim().eq_ignore_ascii_case("SONY")
    {
        Some(
            PathBuf::from("Games/!MemCards")
                .join(shared.trim())
                .join("card1.mcd"),
        )
    } else if frontend == Frontend::AutoBleem {
        let path = PathBuf::from("Games/!SaveStates")
            .join(name)
            .join("card1.mcd");
        library.file_len(&path).ok().flatten().map(|_| path)
    } else {
        let path = game_dir.join(".pcsx/memcards/card1.mcd");
        library.file_len(&path).ok().flatten().map(|_| path)
    };
    if let Some(card) = card {
        let destination = PathBuf::from("lpsx/retroarch/saves").join(format!("{disc1}.srm"));
        let bytes = library.read_file(&card).ok();
        let raw = bytes.as_deref().and_then(memcard_raw);
        let (action, reason, data) = match raw {
            None => (Action::Skip, Some("bad-memcard".to_owned()), None),
            Some(raw) if memcard_empty(&raw) => {
                (Action::Skip, Some("empty-memcard".to_owned()), None)
            }
            Some(_) if exists(library, &destination.to_string_lossy()) => {
                (Action::Skip, Some("exists".to_owned()), None)
            }
            Some(raw) => {
                if claim(claimed, &destination) {
                    (Action::Convert, None, Some(raw))
                } else {
                    (Action::Skip, Some("duplicate".to_owned()), None)
                }
            }
        };
        let ops = data
            .map(|raw| {
                vec![Op::Write {
                    to: destination.clone(),
                    bytes: raw,
                }]
            })
            .unwrap_or_default();
        items.push(Item {
            id: format!("{}", *next + 1),
            kind: Kind::Save,
            action,
            frontend,
            label: title.to_owned(),
            system: Some("psx".into()),
            sources: vec![card],
            dest: Some(destination),
            bytes: 128 * 1024,
            ops,
            reason,
            detail: None,
        });
        *next += 1;
    }
    let card2 = game_dir.join(".pcsx/memcards/card2.mcd");
    if let Some(raw) = library
        .read_file(&card2)
        .ok()
        .and_then(|bytes| memcard_raw(&bytes))
        && !memcard_empty(&raw)
    {
        items.push(Item {
            id: format!("{}", *next + 1),
            kind: Kind::Save,
            action: Action::Skip,
            frontend,
            label: title.to_owned(),
            system: Some("psx".into()),
            sources: vec![card2],
            dest: None,
            bytes: 0,
            ops: Vec::new(),
            reason: Some("card2".into()),
            detail: None,
        });
        *next += 1;
    }
    let states_dir = game_dir.join(".pcsx/sstates");
    let mut states = Vec::new();
    walk(library, &states_dir, 1, &mut states);
    if !states.is_empty() {
        let count = states.len();
        items.push(Item {
            id: format!("{}", *next + 1),
            kind: Kind::State,
            action: Action::Skip,
            frontend,
            label: title.to_owned(),
            system: Some("psx".into()),
            sources: states,
            dest: None,
            bytes: 0,
            ops: Vec::new(),
            reason: Some("stock-state".into()),
            detail: Some(count.to_string()),
        });
        *next += 1;
    }
}

fn normalized(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .flat_map(char::to_lowercase)
        .collect()
}

fn system_from_folder(name: &str) -> Option<&'static str> {
    let name = normalized(name);
    Some(match name.as_str() {
        "psx" | "ps1" | "psone" | "playstation" | "sonyplaystation" => "psx",
        "nes" | "fc" | "famicom" | "fds" | "nintendo" => "nes",
        "snes" | "sfc" | "superfamicom" | "supernintendo" | "supernes" => "snes",
        "n64" | "nintendo64" => "n64",
        "md" | "megadrive" | "genesis" | "segagenesis" | "segamegadrive" => "megadrive",
        "gb" | "gameboy" | "gbc" | "gameboycolor" | "gameboycolour" => "gb",
        "gba" | "gameboyadvance" => "gba",
        "psp" | "playstationportable" => "psp",
        "arcade" | "mame" | "fba" | "fbneo" | "finalburn" | "fbalpha" | "neogeo" | "cps1"
        | "cps2" | "cps3" | "mame2003" | "mame2003plus" => "arcade",
        _ => return None,
    })
}

fn system_from_ext(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "nes" | "fds" | "unf" => "nes",
        "sfc" | "smc" => "snes",
        "z64" | "n64" | "v64" => "n64",
        "md" | "gen" | "smd" => "megadrive",
        "gb" | "gbc" => "gb",
        "gba" => "gba",
        "cso" => "psp",
        _ => return None,
    })
}

fn supported_system(system: &str) -> bool {
    matches!(
        system,
        "psx" | "nes" | "snes" | "n64" | "megadrive" | "gb" | "gba" | "psp" | "arcade"
    )
}

fn marker(library: &Library, path: &str) -> bool {
    fs::symlink_metadata(library.root.join(path)).is_ok()
}

pub fn detect(library: &Library) -> Vec<Detection> {
    let mut out: Vec<Detection> = Vec::new();
    let layouts: [(&str, &[&str]); 5] = [
        (
            "eris",
            &[
                "project_eris/etc/project_eris",
                "project_eris/pe_payload_version",
                "project_eris/opt/retroarch",
            ],
        ),
        ("bleemsync", &["bleemsync/etc/bleemsync", "bleemsync/opt"]),
        ("bleemsync0", &["lolhack/lolhack.sh", "lolhack/boot.sh"]),
        (
            "autobleem",
            &[
                "Autobleem/bin/autobleem",
                "Autobleem/start.sh",
                "Games/!SaveStates",
            ],
        ),
        (
            "retroboot",
            &[
                "retroarch/retroboot",
                "retroarch/retroarch.cfg",
                "retroarch/config/retroarch.cfg",
            ],
        ),
    ];
    for (id, markers) in layouts {
        let evidence = markers
            .iter()
            .filter(|path| marker(library, path))
            .map(|path| (*path).to_owned())
            .collect::<Vec<_>>();
        if evidence.is_empty() {
            continue;
        }
        let frontend = match id {
            "eris" => Frontend::Eris,
            "bleemsync" => Frontend::BleemSync,
            "bleemsync0" => Frontend::BleemSync0,
            "autobleem" => Frontend::AutoBleem,
            _ => Frontend::RetroBoot,
        };
        if frontend == Frontend::RetroBoot
            && out
                .iter()
                .any(|detection| detection.frontend == Frontend::AutoBleem)
        {
            continue;
        }
        let version = if frontend == Frontend::Eris {
            read_text(library, Path::new("project_eris/pe_payload_version"))
                .and_then(|text| version_value(&text))
        } else {
            None
        };
        out.push(Detection {
            frontend,
            version,
            evidence,
        });
    }
    out
}

fn game_dirs(frontend: Frontend) -> Vec<(&'static str, bool)> {
    match frontend {
        Frontend::Eris | Frontend::BleemSync => vec![("games", true)],
        Frontend::BleemSync0 => vec![("Games", true)],
        Frontend::AutoBleem => vec![("Games", false)],
        Frontend::RetroBoot => Vec::new(),
    }
}

fn rom_dirs(frontend: Frontend) -> Vec<&'static str> {
    match frontend {
        Frontend::Eris | Frontend::BleemSync | Frontend::AutoBleem | Frontend::RetroBoot => {
            vec!["roms"]
        }
        Frontend::BleemSync0 => Vec::new(),
    }
}

fn lpsx_game_ini(title: &str, discs: &[String], text: &str) -> String {
    let mut lines = vec![
        "[Game]".to_owned(),
        format!("Discs={}", discs.join(",")),
        format!("Title={title}"),
    ];
    for key in ["Publisher", "Developer", "Year", "Players", "Genre"] {
        if let Some(value) = ini_value(text, key).filter(|value| !value.is_empty()) {
            lines.push(format!("{key}={value}"));
        }
    }
    lines.join("\n") + "\n"
}

fn cue_or_m3u_companions(library: &Library, path: &Path) -> Vec<PathBuf> {
    let Some(text) = read_text(library, path) else {
        return Vec::new();
    };
    let names = if extension(path) == "cue" {
        text.lines()
            .filter_map(|line| {
                let rest = line.trim_start().strip_prefix("FILE ")?;
                let rest = rest.trim_start();
                if let Some(quoted) = rest.strip_prefix('"') {
                    quoted.find('"').map(|end| quoted[..end].to_owned())
                } else {
                    rest.split_whitespace().next().map(str::to_owned)
                }
            })
            .collect::<Vec<_>>()
    } else {
        text.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let directory = path.parent().unwrap_or(Path::new(""));
    let mut out = Vec::new();
    for name in names {
        let relative = directory.join(name.replace('\\', "/"));
        if library.file_len(&relative).ok().flatten().is_some() {
            out.push(relative.clone());
            if extension(&relative) == "cue" {
                for nested in cue_or_m3u_companions(library, &relative) {
                    if !out.contains(&nested) {
                        out.push(nested);
                    }
                }
            }
        }
    }
    out
}

fn plan_psc_games(
    library: &Library,
    frontend: Frontend,
    items: &mut Vec<Item>,
    next: &mut usize,
    claimed: &mut BTreeSet<String>,
) {
    for (directory, game_data) in game_dirs(frontend) {
        for name in list_dirs(library, directory) {
            if name.starts_with(['!', '.']) {
                continue;
            }
            if directory == "games"
                && [
                    "psx",
                    "nes",
                    "snes",
                    "n64",
                    "megadrive",
                    "gb",
                    "gba",
                    "psp",
                    "arcade",
                    "apps",
                    "psx-native",
                ]
                .contains(&name.as_str())
            {
                continue;
            }
            let game_dir = PathBuf::from(directory).join(&name);
            let data = if game_data && exists(library, &game_dir.join("GameData").to_string_lossy())
            {
                game_dir.join("GameData")
            } else {
                game_dir.clone()
            };
            let files = list_files(library, &data);
            if files.is_empty() {
                continue;
            }
            let names = files
                .iter()
                .map(|file| file_name(file).to_lowercase())
                .collect::<Vec<_>>();
            if names.iter().any(|name| name.starts_with("racore-")) {
                items.push(Item {
                    id: format!("{}", *next + 1),
                    kind: Kind::Game,
                    action: Action::Skip,
                    frontend,
                    label: name.clone(),
                    system: Some("psx".into()),
                    sources: vec![game_dir],
                    dest: None,
                    bytes: 0,
                    ops: Vec::new(),
                    reason: Some("racore".into()),
                    detail: None,
                });
                *next += 1;
                continue;
            }
            if names.contains(&"launch.sh".into()) {
                items.push(Item {
                    id: format!("{}", *next + 1),
                    kind: Kind::Game,
                    action: Action::Skip,
                    frontend,
                    label: name.clone(),
                    system: Some("apps".into()),
                    sources: vec![game_dir],
                    dest: None,
                    bytes: 0,
                    ops: Vec::new(),
                    reason: Some("launcher".into()),
                    detail: None,
                });
                *next += 1;
                continue;
            }
            let ini = files
                .iter()
                .find(|file| file_name(file).eq_ignore_ascii_case("game.ini"))
                .cloned();
            let ini_text = ini
                .as_ref()
                .and_then(|path| read_text(library, path))
                .unwrap_or_default();
            let mut discs = ini_value(&ini_text, "Discs")
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|disc| !disc.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>();
            if discs.is_empty() {
                discs = files
                    .iter()
                    .filter(|file| matches!(extension(file).as_str(), "cue" | "pbp" | "chd"))
                    .map(|file| stem(file))
                    .collect::<Vec<_>>();
            }
            let title = ini_value(&ini_text, "Title")
                .filter(|title| !title.is_empty())
                .or_else(|| discs.first().cloned())
                .unwrap_or_else(|| name.clone());
            let disc1 = discs.first().cloned().unwrap_or_default();
            let has_disc = !disc1.is_empty()
                && files.iter().any(|file| {
                    stem(file) == disc1
                        && matches!(extension(file).as_str(), "cue" | "pbp" | "chd" | "m3u")
                });
            if !has_disc {
                items.push(Item {
                    id: format!("{}", *next + 1),
                    kind: Kind::Game,
                    action: Action::Skip,
                    frontend,
                    label: title,
                    system: Some("psx".into()),
                    sources: vec![game_dir],
                    dest: None,
                    bytes: 0,
                    ops: Vec::new(),
                    reason: Some("no-disc".into()),
                    detail: None,
                });
                *next += 1;
                continue;
            }
            let base = safe_name(&name);
            let mut folder = base.clone();
            let mut destination = PathBuf::from("games/psx").join(&folder);
            let mut existing = false;
            if exists(library, &destination.to_string_lossy()) {
                let their = read_text(library, &destination.join("Game.ini"))
                    .and_then(|text| ini_value(&text, "Discs"))
                    .and_then(|discs| discs.split(',').next().map(str::to_owned));
                if their.as_deref() == Some(disc1.as_str()) {
                    existing = true;
                } else {
                    folder = format!("{base}-{}", frontend.id());
                    destination = PathBuf::from("games/psx").join(&folder);
                    existing = exists(library, &destination.to_string_lossy());
                }
            }
            let content = files
                .iter()
                .filter(|file| {
                    let name = file_name(file).to_lowercase();
                    name != "game.ini"
                        && !matches!(extension(file).as_str(), "lic" | "cfg")
                        && (extension(file) != "txt" || name == "description.txt")
                })
                .cloned()
                .collect::<Vec<_>>();
            let mut ops = content
                .iter()
                .map(|file| Op::Copy {
                    from: file.clone(),
                    to: destination.join(file_name(file)),
                })
                .collect::<Vec<_>>();
            ops.push(Op::Write {
                to: destination.join("Game.ini"),
                bytes: lpsx_game_ini(&title, &discs, &ini_text).into_bytes(),
            });
            let bytes = content
                .iter()
                .filter_map(|file| library.file_len(file).ok().flatten())
                .sum();
            plan_psc_saves(
                library, frontend, &name, &game_dir, &ini_text, &disc1, &title, items, next,
                claimed,
            );
            items.push(Item {
                id: format!("{}", *next + 1),
                kind: Kind::Game,
                action: if existing {
                    Action::Skip
                } else {
                    Action::Convert
                },
                frontend,
                label: title,
                system: Some("psx".into()),
                sources: content.into_iter().chain(ini).collect(),
                dest: Some(destination),
                bytes,
                ops: if existing { Vec::new() } else { ops },
                reason: existing.then(|| "exists".to_owned()),
                detail: None,
            });
            *next += 1;
        }
    }
}

fn plan_roms(
    library: &Library,
    frontend: Frontend,
    playlists: &BTreeMap<String, PlaylistEntry>,
    thumbnails: Option<&Path>,
    items: &mut Vec<Item>,
    next: &mut usize,
) {
    for roms_dir in rom_dirs(frontend) {
        for folder in list_dirs(library, roms_dir) {
            let folder_system = system_from_folder(&folder);
            let mut files = Vec::new();
            walk(
                library,
                &PathBuf::from(roms_dir).join(&folder),
                2,
                &mut files,
            );
            for file in files {
                let name = file_name(&file);
                if name.starts_with('.') || is_metadata(&file) {
                    continue;
                }
                let system = folder_system
                    .map(str::to_owned)
                    .or_else(|| system_from_ext(&extension(&file)).map(str::to_owned));
                if extension(&file) == "bin"
                    && (system.as_deref() == Some("psx") || system.is_none())
                {
                    continue;
                }
                let key = file.to_string_lossy().replace('\\', "/").to_lowercase();
                let meta = playlists.get(&key);
                let file_label = title_from_stem(&stem(&file));
                let label = meta
                    .map(|entry| entry.label.trim())
                    .filter(|label| !label.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| file_label.clone());
                let Some(system) = system else {
                    items.push(Item {
                        id: format!("{}", *next + 1),
                        kind: Kind::Game,
                        action: Action::Skip,
                        frontend,
                        label,
                        system: None,
                        sources: vec![file],
                        dest: None,
                        bytes: 0,
                        ops: Vec::new(),
                        reason: Some("unknown-system".into()),
                        detail: None,
                    });
                    *next += 1;
                    continue;
                };
                if !supported_system(&system) {
                    items.push(Item {
                        id: format!("{}", *next + 1),
                        kind: Kind::Game,
                        action: Action::Skip,
                        frontend,
                        label,
                        system: Some(system),
                        sources: vec![file],
                        dest: None,
                        bytes: 0,
                        ops: Vec::new(),
                        reason: Some("no-core".into()),
                        detail: None,
                    });
                    *next += 1;
                    continue;
                }
                if system == "psx" {
                    let ext = extension(&file);
                    if !matches!(ext.as_str(), "cue" | "pbp" | "chd" | "m3u") {
                        continue;
                    }
                    let source_stem = stem(&file);
                    let destination = PathBuf::from("games/psx").join(safe_name(&source_stem));
                    let mut bundle = vec![file.clone()];
                    for companion in cue_or_m3u_companions(library, &file) {
                        if !bundle.contains(&companion) {
                            bundle.push(companion);
                        }
                    }
                    let directory = file.parent().unwrap_or(Path::new(""));
                    for image in ["png", "jpg"] {
                        let art = directory.join(format!("{source_stem}.{image}"));
                        if library.file_len(&art).ok().flatten().is_some() && !bundle.contains(&art)
                        {
                            bundle.push(art);
                        }
                    }
                    let existing = exists(library, &destination.to_string_lossy());
                    let mut ops = bundle
                        .iter()
                        .map(|source| Op::Copy {
                            from: source.clone(),
                            to: destination.join(file_name(source)),
                        })
                        .collect::<Vec<_>>();
                    ops.push(Op::Write {
                        to: destination.join("Game.ini"),
                        bytes: lpsx_game_ini(&label, &[source_stem.clone()], "").into_bytes(),
                    });
                    let bytes = bundle
                        .iter()
                        .filter_map(|file| library.file_len(file).ok().flatten())
                        .sum();
                    items.push(Item {
                        id: format!("{}", *next + 1),
                        kind: Kind::Game,
                        action: if existing {
                            Action::Skip
                        } else {
                            Action::Convert
                        },
                        frontend,
                        label,
                        system: Some("psx".into()),
                        sources: bundle,
                        dest: Some(destination),
                        bytes,
                        ops: if existing { Vec::new() } else { ops },
                        reason: existing.then(|| "exists".to_owned()),
                        detail: None,
                    });
                    *next += 1;
                    continue;
                }
                let destination = PathBuf::from("games").join(&system).join(&name);
                let existing = exists(library, &destination.to_string_lossy());
                let mut ops = vec![Op::Copy {
                    from: file.clone(),
                    to: destination.clone(),
                }];
                let source_stem = stem(&file);
                let directory = file.parent().unwrap_or(Path::new(""));
                for image in ["png", "jpg"] {
                    let art = directory.join(format!("{source_stem}.{image}"));
                    if library.file_len(&art).ok().flatten().is_some() {
                        let to = PathBuf::from("games")
                            .join(&system)
                            .join(format!("{source_stem}.png"));
                        if !existing {
                            ops.push(Op::Copy { from: art, to });
                        }
                        break;
                    }
                }
                if let Some(entry) = meta {
                    let title = entry.label.trim();
                    if !title.is_empty() && title != file_label {
                        let ini = PathBuf::from("games")
                            .join(&system)
                            .join(format!("{source_stem}.ini"));
                        if !existing && !exists(library, &ini.to_string_lossy()) {
                            let text = format!(
                                "[Game]\nTitle={}\n",
                                title.replace('\n', " ").replace('\r', " ")
                            );
                            ops.push(Op::Write {
                                to: ini,
                                bytes: text.into_bytes(),
                            });
                        }
                    }
                    if let Some(thumbnails) = thumbnails
                        && !existing
                    {
                        let folder = thumbnails.join(&entry.playlist);
                        let boxart = folder
                            .join("Named_Boxarts")
                            .join(format!("{}.png", thumb_name(&entry.label)));
                        if library.file_len(&boxart).ok().flatten().is_some() {
                            let to = PathBuf::from("games")
                                .join(&system)
                                .join(format!("{source_stem}.png"));
                            if !ops.iter().any(
                                |op| matches!(op, Op::Copy { to: target, .. } if target == &to),
                            ) {
                                ops.push(Op::Copy { from: boxart, to });
                            }
                        }
                        let snap = folder
                            .join("Named_Snaps")
                            .join(format!("{}.png", thumb_name(&entry.label)));
                        if library.file_len(&snap).ok().flatten().is_some() {
                            let to = PathBuf::from("games")
                                .join(&system)
                                .join(format!("{source_stem}-background.png"));
                            if !ops.iter().any(
                                |op| matches!(op, Op::Copy { to: target, .. } if target == &to),
                            ) {
                                ops.push(Op::Copy { from: snap, to });
                            }
                        }
                    }
                }
                let bytes = library.file_len(&file).ok().flatten().unwrap_or(0);
                items.push(Item {
                    id: format!("{}", *next + 1),
                    kind: Kind::Game,
                    action: if existing { Action::Skip } else { Action::Copy },
                    frontend,
                    label,
                    system: Some(system),
                    sources: vec![file],
                    dest: Some(destination),
                    bytes,
                    ops: if existing { Vec::new() } else { ops },
                    reason: existing.then(|| "exists".to_owned()),
                    detail: None,
                });
                *next += 1;
            }
        }
    }
}

fn is_metadata(file: &Path) -> bool {
    matches!(
        extension(file).as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "txt"
            | "xml"
            | "lpl"
            | "ini"
            | "nfo"
            | "srm"
            | "sav"
            | "db"
            | "dat"
            | "cfg"
            | "sh"
            | "md"
    ) || file
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|ext| ext.starts_with("state"))
}

fn plan_retroarch(
    library: &Library,
    frontend: Frontend,
    items: &mut Vec<Item>,
    next: &mut usize,
    claimed: &mut BTreeSet<String>,
) {
    let Some(root) = retroarch_root(frontend) else {
        return;
    };
    if let Some((_, _, cores)) = retroarch_dirs(frontend) {
        for file in list_files(library, &cores) {
            if extension(&file) != "so" {
                continue;
            }
            let label = file_name(&file);
            items.push(Item {
                id: format!("{}", *next + 1),
                kind: Kind::Core,
                action: Action::Skip,
                frontend,
                label: label.clone(),
                system: None,
                sources: vec![file],
                dest: None,
                bytes: 0,
                ops: Vec::new(),
                reason: Some("binary-core".into()),
                detail: lpsx_core_for(&label).map(str::to_owned),
            });
            *next += 1;
        }
    }
    let saves_root = PathBuf::from(root).join("saves");
    let mut saves = Vec::new();
    walk(library, &saves_root, 4, &mut saves);
    for file in saves {
        let relative = file
            .strip_prefix(&saves_root)
            .unwrap_or(&file)
            .to_path_buf();
        let relative_text = relative.to_string_lossy().replace('\\', "/");
        let destination = if relative_text.to_lowercase().starts_with("psp/") {
            PathBuf::from("lpsx/retroarch/saves").join(&relative)
        } else {
            let ext = extension(&file);
            if !matches!(
                ext.as_str(),
                "srm" | "sav" | "rtc" | "eep" | "sra" | "fla" | "mpk" | "ldci"
            ) {
                continue;
            }
            PathBuf::from("lpsx/retroarch/saves").join(file_name(&file))
        };
        let (action, reason) = if exists(library, &destination.to_string_lossy()) {
            (Action::Skip, Some("exists".to_owned()))
        } else if claim(claimed, &destination) {
            (Action::Copy, None)
        } else {
            (Action::Skip, Some("duplicate".to_owned()))
        };
        let label = file_name(&file);
        let bytes = library.file_len(&file).ok().flatten().unwrap_or(0);
        let source = file.clone();
        let target = destination.clone();
        items.push(Item {
            id: format!("{}", *next + 1),
            kind: Kind::Save,
            action,
            frontend,
            label,
            system: None,
            sources: vec![file],
            dest: Some(destination),
            bytes,
            ops: if action == Action::Skip {
                Vec::new()
            } else {
                vec![Op::Copy {
                    from: source,
                    to: target,
                }]
            },
            reason,
            detail: None,
        });
        *next += 1;
    }
    let system_root = PathBuf::from(root).join("system");
    let mut system_files = Vec::new();
    walk(library, &system_root, 3, &mut system_files);
    for file in system_files {
        let relative = file
            .strip_prefix(&system_root)
            .unwrap_or(&file)
            .to_path_buf();
        if relative
            .to_string_lossy()
            .replace('\\', "/")
            .to_lowercase()
            .starts_with("ppsspp/")
        {
            continue;
        }
        let destination = PathBuf::from("lpsx/retroarch/system").join(&relative);
        let exists_here = exists(library, &destination.to_string_lossy());
        items.push(Item {
            id: format!("{}", *next + 1),
            kind: Kind::System,
            action: if exists_here {
                Action::Skip
            } else {
                Action::Copy
            },
            frontend,
            label: relative.to_string_lossy().into_owned(),
            system: None,
            sources: vec![file.clone()],
            dest: Some(destination.clone()),
            bytes: library.file_len(&file).ok().flatten().unwrap_or(0),
            ops: if exists_here {
                Vec::new()
            } else {
                vec![Op::Copy {
                    from: file,
                    to: destination,
                }]
            },
            reason: exists_here.then(|| "exists".to_owned()),
            detail: None,
        });
        *next += 1;
    }
    plan_config(library, frontend, items, next);
}

fn plan_apps(library: &Library, frontend: Frontend, items: &mut Vec<Item>, next: &mut usize) {
    if frontend != Frontend::AutoBleem {
        return;
    }
    for name in list_dirs(library, "Apps") {
        if name.starts_with('.') {
            continue;
        }
        items.push(Item {
            id: format!("{}", *next + 1),
            kind: Kind::App,
            action: Action::Skip,
            frontend,
            label: name.clone(),
            system: None,
            sources: vec![PathBuf::from("Apps").join(&name)],
            dest: None,
            bytes: 0,
            ops: Vec::new(),
            reason: Some("app".into()),
            detail: None,
        });
        *next += 1;
    }
}

fn plan_config(library: &Library, frontend: Frontend, items: &mut Vec<Item>, next: &mut usize) {
    if let Some(cfg_path) = ra_cfg_file(library, frontend)
        && let Some(text) = read_text(library, &cfg_path)
    {
        let kept = translate_ra_cfg(&parse_ra_cfg(&text));
        if kept.is_empty() {
            items.push(Item {
                id: format!("{}", *next + 1),
                kind: Kind::Config,
                action: Action::Skip,
                frontend,
                label: file_name(&cfg_path),
                system: None,
                sources: vec![cfg_path],
                dest: None,
                bytes: 0,
                ops: Vec::new(),
                reason: Some("nothing-portable".into()),
                detail: None,
            });
            *next += 1;
        } else {
            let detail = kept.keys().cloned().collect::<Vec<_>>().join(", ");
            for core in LPSX_CORES.iter().filter(|core| core.built) {
                let destination = PathBuf::from("lpsx/retroarch/config")
                    .join(core.opt_name)
                    .join(format!("{}.cfg", core.opt_name));
                let (bytes, _) = merged_cfg(library, &destination, &kept, None);
                items.push(Item {
                    id: format!("{}", *next + 1),
                    kind: Kind::Config,
                    action: Action::Convert,
                    frontend,
                    label: file_name(&cfg_path),
                    system: None,
                    sources: vec![cfg_path.clone()],
                    dest: Some(destination.clone()),
                    bytes: 0,
                    ops: vec![Op::Write {
                        to: destination,
                        bytes,
                    }],
                    reason: None,
                    detail: Some(detail.clone()),
                });
                *next += 1;
            }
        }
    }

    if let Some(options_path) = ra_core_options_file(library, frontend)
        && let Some(text) = read_text(library, &options_path)
    {
        let all = parse_ra_cfg(&text);
        for core in LPSX_CORES.iter().filter(|core| core.built) {
            if !all.keys().any(|key| key.starts_with(core.prefix)) {
                continue;
            }
            let destination = PathBuf::from("lpsx/retroarch/config")
                .join(core.opt_name)
                .join(format!("{}.opt", core.opt_name));
            let (bytes, added) = merged_cfg(library, &destination, &all, Some(core.prefix));
            if added == 0 {
                continue;
            }
            items.push(Item {
                id: format!("{}", *next + 1),
                kind: Kind::Options,
                action: Action::Convert,
                frontend,
                label: core.opt_name.to_owned(),
                system: None,
                sources: vec![options_path.clone()],
                dest: Some(destination.clone()),
                bytes: 0,
                ops: vec![Op::Write {
                    to: destination,
                    bytes,
                }],
                reason: None,
                detail: None,
            });
            *next += 1;
        }
    }

    let Some(config_dir) = ra_config_dir(frontend) else {
        return;
    };
    for folder in list_dirs(library, &config_dir) {
        if folder.eq_ignore_ascii_case("remaps") {
            continue;
        }
        let folder_path = config_dir.join(&folder);
        let opt_name = foreign_core_opt_name(&folder);
        for file in list_files(library, &folder_path) {
            let ext = extension(&file);
            if !matches!(ext.as_str(), "opt" | "cfg") {
                continue;
            }
            let Some(opt_name) = opt_name else {
                items.push(Item {
                    id: format!("{}", *next + 1),
                    kind: Kind::Options,
                    action: Action::Skip,
                    frontend,
                    label: format!("{folder}/{}", file_name(&file)),
                    system: None,
                    sources: vec![file],
                    dest: None,
                    bytes: 0,
                    ops: Vec::new(),
                    reason: Some("no-core".into()),
                    detail: None,
                });
                *next += 1;
                continue;
            };
            let Some(core) = lpsx_core_by_opt(opt_name) else {
                continue;
            };
            if !core.built {
                items.push(Item {
                    id: format!("{}", *next + 1),
                    kind: Kind::Options,
                    action: Action::Skip,
                    frontend,
                    label: format!("{folder}/{}", file_name(&file)),
                    system: None,
                    sources: vec![file],
                    dest: None,
                    bytes: 0,
                    ops: Vec::new(),
                    reason: Some("core-not-built".into()),
                    detail: None,
                });
                *next += 1;
                continue;
            }
            let Some(text) = read_text(library, &file) else {
                continue;
            };
            let foreign = if ext == "cfg" {
                translate_ra_cfg(&parse_ra_cfg(&text))
            } else {
                parse_ra_cfg(&text)
            };
            if foreign.is_empty() {
                items.push(Item {
                    id: format!("{}", *next + 1),
                    kind: if ext == "cfg" {
                        Kind::Config
                    } else {
                        Kind::Options
                    },
                    action: Action::Skip,
                    frontend,
                    label: format!("{folder}/{}", file_name(&file)),
                    system: None,
                    sources: vec![file],
                    dest: None,
                    bytes: 0,
                    ops: Vec::new(),
                    reason: Some("nothing-portable".into()),
                    detail: None,
                });
                *next += 1;
                continue;
            }
            let is_core = stem(&file).eq_ignore_ascii_case(&folder);
            let destination =
                PathBuf::from("lpsx/retroarch/config")
                    .join(opt_name)
                    .join(if is_core {
                        format!("{opt_name}.{ext}")
                    } else {
                        file_name(&file)
                    });
            let (bytes, _) = merged_cfg(library, &destination, &foreign, None);
            items.push(Item {
                id: format!("{}", *next + 1),
                kind: if ext == "cfg" {
                    Kind::Config
                } else {
                    Kind::Options
                },
                action: Action::Convert,
                frontend,
                label: format!("{folder}/{}", file_name(&file)),
                system: None,
                sources: vec![file],
                dest: Some(destination.clone()),
                bytes: 0,
                ops: vec![Op::Write {
                    to: destination,
                    bytes,
                }],
                reason: None,
                detail: Some(format!("{} keys", foreign.len())),
            });
            *next += 1;
        }
    }

    if let Some(remaps_dir) = ra_remaps_dir(frontend) {
        let mut files = Vec::new();
        walk(library, &remaps_dir, 2, &mut files);
        for file in files {
            if extension(&file) != "rmp" {
                continue;
            }
            let relative = file.strip_prefix(&remaps_dir).unwrap_or(&file);
            let folder = relative
                .parent()
                .and_then(|path| path.file_name())
                .and_then(|name| name.to_str())
                .unwrap_or("");
            let Some(opt_name) = foreign_core_opt_name(folder) else {
                items.push(Item {
                    id: format!("{}", *next + 1),
                    kind: Kind::Remap,
                    action: Action::Skip,
                    frontend,
                    label: relative.to_string_lossy().into_owned(),
                    system: None,
                    sources: vec![file],
                    dest: None,
                    bytes: 0,
                    ops: Vec::new(),
                    reason: Some("unknown-system".into()),
                    detail: None,
                });
                *next += 1;
                continue;
            };
            let is_core = stem(&file).eq_ignore_ascii_case(folder);
            let destination = PathBuf::from("lpsx/retroarch/config/remaps")
                .join(opt_name)
                .join(if is_core {
                    format!("{opt_name}.rmp")
                } else {
                    file_name(&file)
                });
            let exists_here = exists(library, &destination.to_string_lossy());
            items.push(Item {
                id: format!("{}", *next + 1),
                kind: Kind::Remap,
                action: if exists_here {
                    Action::Skip
                } else if is_core && !opt_name.eq_ignore_ascii_case(folder) {
                    Action::Convert
                } else {
                    Action::Copy
                },
                frontend,
                label: relative.to_string_lossy().into_owned(),
                system: None,
                sources: vec![file.clone()],
                dest: Some(destination.clone()),
                bytes: library.file_len(&file).ok().flatten().unwrap_or(0),
                ops: if exists_here {
                    Vec::new()
                } else {
                    vec![Op::Copy {
                        from: file,
                        to: destination,
                    }]
                },
                reason: exists_here.then(|| "exists".to_owned()),
                detail: None,
            });
            *next += 1;
        }
    }
}

pub fn build_plan(library: &Library) -> Plan {
    let frontends = detect(library);
    let mut items = Vec::new();
    let mut next = 0;
    let mut claimed = BTreeSet::new();
    for detection in &frontends {
        let playlists = playlist_index(library, detection.frontend);
        let thumbnails = retroarch_dirs(detection.frontend).map(|(_, thumbnails, _)| thumbnails);
        plan_psc_games(
            library,
            detection.frontend,
            &mut items,
            &mut next,
            &mut claimed,
        );
        plan_roms(
            library,
            detection.frontend,
            &playlists,
            thumbnails.as_deref(),
            &mut items,
            &mut next,
        );
        plan_retroarch(
            library,
            detection.frontend,
            &mut items,
            &mut next,
            &mut claimed,
        );
        plan_apps(library, detection.frontend, &mut items, &mut next);
    }
    Plan {
        has_lpsx: exists(library, "lpsx"),
        frontends,
        items,
    }
}

/// Apply the non-skipped items. Existing destinations are left untouched.
pub fn apply_plan(library: &Library, plan: &Plan) -> Result<Applied, String> {
    let mut applied = Applied::default();
    for item in &plan.items {
        if item.action == Action::Skip {
            continue;
        }
        for op in &item.ops {
            match op {
                Op::Copy { from, to } => {
                    if library.file_len(to)?.is_some() {
                        applied.existed += 1;
                        continue;
                    }
                    let source = library.root.join(from);
                    library.copy_verified(to, &source)?;
                    applied.written += 1;
                }
                Op::Write { to, bytes } => {
                    if library.file_len(to)?.is_some() {
                        applied.existed += 1;
                        continue;
                    }
                    library.write_verified(to, bytes)?;
                    applied.written += 1;
                }
            }
        }
    }
    Ok(applied)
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
    fn detects_eris_and_migrates_a_psc_game_and_a_rom() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        put(root, "lpsx/VERSION", b"LPSX v0.34.0\n");
        put(
            root,
            "project_eris/pe_payload_version",
            b"Version: v1.1.0\n",
        );
        put(
            root,
            "games/12/Game.ini",
            b"[Game]\nDiscs=SLUS-00001\nTitle=Game One\nPublisher=Pub\nYear=1998\n",
        );
        put(
            root,
            "games/12/SLUS-00001.cue",
            b"FILE \"SLUS-00001.bin\" BINARY\n",
        );
        put(root, "games/12/SLUS-00001.bin", b"disc");
        let mut card = vec![0_u8; 128 * 1024];
        card[..2].copy_from_slice(b"MC");
        card[128] = 0x51;
        put(root, "games/12/.pcsx/memcards/card1.mcd", &card);
        put(root, "project_eris/opt/retroarch/saves/Zelda.srm", b"save");
        put(
            root,
            "project_eris/opt/retroarch/system/scph1001.bin",
            b"bios",
        );
        put(root, "roms/snes/Zelda (USA).sfc", b"rom");
        let library = Library::open(root).unwrap();
        let detections = detect(&library);
        assert_eq!(detections[0].frontend, Frontend::Eris);
        assert_eq!(detections[0].version.as_deref(), Some("v1.1.0"));
        let plan = build_plan(&library);
        assert!(
            plan.items
                .iter()
                .any(|item| item.dest == Some("games/psx/12".into()))
        );
        assert!(
            plan.items
                .iter()
                .any(|item| item.dest == Some("games/snes/Zelda (USA).sfc".into()))
        );
        assert!(plan.items.iter().any(|item| {
            item.kind == Kind::Save
                && item.dest == Some("lpsx/retroarch/saves/SLUS-00001.srm".into())
                && item.action == Action::Convert
        }));
        assert!(plan.items.iter().any(|item| {
            item.kind == Kind::Save && item.label == "Zelda.srm" && item.action == Action::Copy
        }));
        assert!(plan.items.iter().any(|item| {
            item.kind == Kind::System
                && item.dest == Some("lpsx/retroarch/system/scph1001.bin".into())
        }));
        let applied = apply_plan(&library, &plan).unwrap();
        assert!(applied.written > 0);
        assert!(root.join("games/psx/12/SLUS-00001.bin").is_file());
        assert!(root.join("games/psx/12/Game.ini").is_file());
        assert_eq!(
            fs::read(root.join("lpsx/retroarch/saves/SLUS-00001.srm")).unwrap(),
            card
        );
        assert!(root.join("lpsx/retroarch/system/scph1001.bin").is_file());
        assert!(root.join("games/snes/Zelda (USA).sfc").is_file());
        let applied_again = apply_plan(&library, &plan).unwrap();
        assert_eq!(applied_again.written, 0);
        assert!(applied_again.existed > 0);
    }

    #[test]
    fn reads_playlist_labels_and_maps_foreign_cores() {
        let entries = parse_playlist(
            r#"{"items":[{"path":"/media/roms/snes/Zelda.sfc","label":"The Legend of Zelda"}]}"#,
        );
        assert_eq!(
            entries,
            vec![(
                "/media/roms/snes/Zelda.sfc".to_owned(),
                "The Legend of Zelda".to_owned()
            )]
        );
        assert_eq!(lpsx_core_for("snes9x2005_libretro.so"), Some("snes9x"));
        assert_eq!(thumb_name("A/B: C"), "A_B_ C");
    }
    #[test]
    fn keeps_portable_retroarch_settings_only() {
        let cfg = parse_ra_cfg(
            "input_joypad_driver = \"udev\"\ninput_player1_a_btn = \"1\"\nvideo_driver = \"gl\"\nrewind_enable = \"true\"\nsavestate_directory = \":/savestates\"\ninput_player1_a_axis = \"2\"\n",
        );
        let kept = translate_ra_cfg(&cfg);
        assert!(kept.contains_key("rewind_enable"));
        assert!(kept.contains_key("input_player1_a_btn"));
        assert!(kept.contains_key("input_player1_a_axis"));
        assert!(!kept.contains_key("video_driver"));
        assert!(!kept.contains_key("savestate_directory"));
        assert_eq!(foreign_core_opt_name("Snes9x 2005"), Some("Snes9x"));
    }
}
