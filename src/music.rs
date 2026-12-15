//! Scene music: matches a scene from the lpsx-scenes index with a game, downloads
//! its files, verifies them and renders its MIDI to the `music.wav` LPSX plays.

use crate::{
    audio_decode, disc_audio,
    library::{Game, Layout, Library, System},
    seq,
    services::{self, Scene, SceneIndex},
    synth, xa_audio,
};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    OnStick,
    Available,
    None,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::OnStick => "Has music",
            Self::Available => "Available",
            Self::None => "Not found",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Row {
    pub key: String,
    pub system: String,
    pub title: String,
    pub status: Status,
    pub local: Option<PathBuf>,
    pub tracks: Vec<disc_audio::AudioTrack>,
    pub xa: Option<(xa_audio::XaFile, xa_audio::XaStream)>,
    pub sequence: Option<seq::FoundSeq>,
    pub scene: Option<Scene>,
    pub matched_by: Option<&'static str>,
}

fn system_id(id: &str) -> &str {
    match id {
        "eris" | "psxstock" => "psx",
        other => other.strip_prefix("roms-").unwrap_or(other),
    }
}

fn normalize_title(text: &str) -> String {
    let lower = text.to_lowercase();
    let without_the = lower
        .trim_start()
        .strip_prefix("the ")
        .unwrap_or_else(|| lower.trim_start());
    without_the
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == ' ')
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("")
}

fn normalized_serial(text: &str) -> String {
    text.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_uppercase())
        .collect()
}

pub fn music_paths(game: &Game) -> (PathBuf, PathBuf, PathBuf) {
    if game.layout == Layout::Files {
        let stem = game.stem.as_deref().unwrap_or("");
        (
            game.dir.join(format!("{stem}-music.wav")),
            game.dir.join(format!("{stem}-music.ogg")),
            game.dir.join(format!("{stem}-scene")),
        )
    } else {
        (
            game.dir.join("music.wav"),
            game.dir.join("music.ogg"),
            game.dir.join("scene"),
        )
    }
}

pub fn local_music(library: &Library, game: &Game) -> Option<PathBuf> {
    let (wav, ogg, scene) = music_paths(game);
    if library.file_len(&ogg).ok().flatten().is_some() {
        return Some(ogg);
    }
    if library.file_len(&wav).ok().flatten().is_some() {
        return Some(wav);
    }
    let directory = library.root.join(&scene);
    let entries = std::fs::read_dir(directory).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if name.ends_with(".mid") {
            return Some(scene.join("music.mid"));
        }
    }
    None
}

pub fn match_scene<'a>(index: &'a SceneIndex, game: &Game) -> Option<(&'a Scene, &'static str)> {
    let system = system_id(&game.system);
    let mut serials = std::collections::BTreeSet::new();
    if !game.serial.trim().is_empty() {
        serials.insert(normalized_serial(&game.serial));
    }
    for disc in &game.discs {
        serials.insert(normalized_serial(disc));
    }
    let title = normalize_title(&game.metadata.title);
    let mut by_title = None;
    for scene in &index.scenes {
        if !scene.music {
            continue;
        }
        for game_entry in &scene.games {
            if game_entry.system != system {
                continue;
            }
            if game_entry
                .serials
                .iter()
                .any(|serial| serials.contains(&normalized_serial(serial)))
            {
                return Some((scene, "serial"));
            }
            if by_title.is_none()
                && !title.is_empty()
                && normalize_title(&game_entry.title) == title
            {
                by_title = Some(scene);
            }
        }
    }
    by_title.map(|scene| (scene, "title"))
}

pub fn plan(library: &Library, index: &SceneIndex) -> Vec<Row> {
    let mut rows = Vec::new();
    for system in &library.systems {
        for game in &system.games {
            let local = local_music(library, game);
            let tracks = if local.is_none() {
                disc_audio::game_audio_tracks(library, game)
            } else {
                Vec::new()
            };
            let xa = if local.is_none() && tracks.is_empty() {
                xa_audio::game_xa_files(library, game)
                    .into_iter()
                    .find_map(|file| {
                        let streams = xa_audio::analyze_xa(library, &file);
                        xa_audio::default_stream(&streams)
                            .cloned()
                            .map(|stream| (file, stream))
                    })
            } else {
                None
            };
            let sequence = if local.is_none() && tracks.is_empty() && xa.is_none() {
                find_sequences(library, game)
                    .into_iter()
                    .max_by(|left, right| left.seconds.total_cmp(&right.seconds))
            } else {
                None
            };
            let scene = match_scene(index, game);
            let status = if local.is_some() {
                Status::OnStick
            } else if !tracks.is_empty() || xa.is_some() || sequence.is_some() || scene.is_some() {
                Status::Available
            } else {
                Status::None
            };
            rows.push(Row {
                key: game.key.clone(),
                system: system.id.clone(),
                title: game.metadata.title.clone(),
                status,
                local,
                tracks,
                xa,
                sequence,
                scene: scene.map(|(scene, _)| scene.clone()),
                matched_by: scene.map(|(_, by)| by),
            });
        }
    }
    rows
}

/// Write the default XA stream of the disc as music.wav.
pub fn install_xa(
    library: &Library,
    game: &Game,
    file: &xa_audio::XaFile,
    stream: &xa_audio::XaStream,
) -> Result<Vec<PathBuf>, String> {
    let (wav, ogg, _) = music_paths(game);
    if library.file_len(&ogg).ok().flatten().is_some()
        || library.file_len(&wav).ok().flatten().is_some()
    {
        return Err("The game already has music.ogg or music.wav.".into());
    }
    let pcm = xa_audio::decode_xa(library, file, stream, disc_audio::WAV_MAX_SECONDS)?;
    let mut pcm = xa_audio::resample(pcm, disc_audio::WAV_RATE);
    disc_audio::fade_ends(&mut pcm);
    library.write_verified(&wav, &disc_audio::stereo_wav(&pcm))?;
    Ok(vec![wav])
}

/// Write the selected CD audio track as music.wav, the same 22.05 kHz stereo PCM the
/// browser manager produces. User music already on the stick is never replaced.
pub fn install_disc(
    library: &Library,
    game: &Game,
    track: &disc_audio::AudioTrack,
) -> Result<Vec<PathBuf>, String> {
    let (wav, ogg, _) = music_paths(game);
    if library.file_len(&ogg).ok().flatten().is_some()
        || library.file_len(&wav).ok().flatten().is_some()
    {
        return Err("The game already has music.ogg or music.wav.".into());
    }
    let pcm = disc_audio::read_track(library, track, disc_audio::WAV_MAX_SECONDS)?;
    let mut pcm = disc_audio::halve_rate(pcm);
    disc_audio::fade_ends(&mut pcm);
    library.write_verified(&wav, &disc_audio::stereo_wav(&pcm))?;
    Ok(vec![wav])
}

fn find_sequences(library: &Library, game: &Game) -> Vec<seq::FoundSeq> {
    let Some((path, sector_size)) = disc_audio::game_data_track(library, game) else {
        return Vec::new();
    };
    let Ok(mut file) = File::open(library.root.join(&path)) else {
        return Vec::new();
    };
    let mut finder = seq::SeqFinder::new(seq::akao_version_for(&game.metadata.title));
    let chunk_sectors = 1024_u64;
    let mut buffer = vec![0_u8; (sector_size * chunk_sectors) as usize];
    loop {
        let read = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(_) => break,
        };
        let user = seq::user_data(&buffer[..read], sector_size as usize);
        finder.feed(&user);
        if read < buffer.len() {
            break;
        }
    }
    finder.finish()
}

/// Render a sequenced song from the disc into music.wav.
pub fn install_seq(
    library: &Library,
    game: &Game,
    sequence: &seq::FoundSeq,
) -> Result<Vec<PathBuf>, String> {
    let (wav, ogg, _) = music_paths(game);
    if library.file_len(&ogg).ok().flatten().is_some()
        || library.file_len(&wav).ok().flatten().is_some()
    {
        return Err("The game already has music.ogg or music.wav.".into());
    }
    let rendered = synth::render_midi(
        &sequence.midi,
        disc_audio::WAV_RATE,
        disc_audio::WAV_MAX_SECONDS as f32,
    )?;
    let mono = rendered
        .left
        .iter()
        .zip(&rendered.right)
        .map(|(left, right)| (left + right) * 0.5)
        .collect::<Vec<_>>();
    let mut pcm = disc_audio::Pcm {
        left: mono.clone(),
        right: mono,
        rate: rendered.rate,
    };
    disc_audio::fade_ends(&mut pcm);
    library.write_verified(&wav, &synth::mono_wav_from(&pcm.left, pcm.rate))?;
    Ok(vec![wav])
}

/// Import a user's own Ogg or WAV file as the game's music. The other format is removed
/// so LPSX plays the selected file, as in the browser manager.
pub fn import_own(library: &Library, game: &Game, source: &Path) -> Result<Vec<PathBuf>, String> {
    let (wav, ogg, _) = music_paths(game);
    let extension = source
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "ogg" => {
            let mut file = File::open(source).map_err(|error| error.to_string())?;
            let mut header = [0_u8; 12];
            file.read_exact(&mut header)
                .map_err(|error| error.to_string())?;
            if &header[..4] != b"OggS" {
                return Err("The selected file is not an Ogg file.".into());
            }
            library.copy_verified(&ogg, source)?;
            library.remove(&wav, false)?;
            Ok(vec![ogg])
        }
        "wav" => {
            let mut file = File::open(source).map_err(|error| error.to_string())?;
            let mut header = [0_u8; 12];
            file.read_exact(&mut header)
                .map_err(|error| error.to_string())?;
            if &header[..4] != b"RIFF" || &header[8..12] != b"WAVE" {
                return Err("The selected file is not a WAV file.".into());
            }
            library.copy_verified(&wav, source)?;
            library.remove(&ogg, false)?;
            Ok(vec![wav])
        }
        "mp3" | "m4a" | "aac" | "flac" | "aiff" | "aif" | "opus" => {
            let mut pcm = audio_decode::decode_file(source, disc_audio::WAV_MAX_SECONDS)?;
            if pcm.left.is_empty() {
                return Err("The selected audio file has no playable samples.".into());
            }
            disc_audio::fade_ends(&mut pcm);
            library.write_verified(&wav, &disc_audio::stereo_wav(&pcm))?;
            library.remove(&ogg, false)?;
            Ok(vec![wav])
        }
        _ => Err("Choose an Ogg, WAV, MP3, M4A, AAC, FLAC, AIFF or Opus audio file.".into()),
    }
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Download a scene, verify every file and write it next to the game. A MIDI file is
/// also rendered into music.wav unless the user already has music.ogg or music.wav.
pub fn install_scene(
    library: &Library,
    _system: &System,
    game: &Game,
    scene: &Scene,
) -> Result<Vec<PathBuf>, String> {
    let (wav, ogg, scene_dir) = music_paths(game);
    let mut written = Vec::new();
    let mut midi: Option<Vec<u8>> = None;
    for file in &scene.files {
        if file.path.contains("..") || file.size > 1024 * 1024 {
            return Err(format!("{} is outside the scene file limits.", file.path));
        }
        let bytes =
            services::scene_file(&scene.id, &file.path).map_err(|error| error.to_string())?;
        if bytes.len() as u64 != file.size || !sha256(&bytes).eq_ignore_ascii_case(&file.sha256) {
            return Err(format!(
                "{} does not match the scenes index (download corrupted).",
                file.path
            ));
        }
        let target = scene_dir.join(&file.path);
        library.write_verified(&target, &bytes)?;
        if file.path.to_lowercase().ends_with(".mid") {
            midi = Some(bytes);
        }
        written.push(target);
    }
    let own_music = library.file_len(&ogg).ok().flatten().is_some()
        || library.file_len(&wav).ok().flatten().is_some();
    if !own_music && let Some(midi) = midi {
        let rendered = synth::render_midi(&midi, 22_050, 120.0)?;
        library.write_verified(&wav, &synth::mono_wav(&rendered))?;
        written.push(wav);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Metadata;
    use crate::services::{Scene, SceneGame};

    fn game() -> Game {
        Game {
            key: "psx:1".into(),
            system: "psx".into(),
            metadata: Metadata {
                title: "Bloody Roar II".into(),
                ..Metadata::default()
            },
            cover: None,
            cover_target: None,
            background: None,
            media_art: None,
            logo: None,
            dir: "games/psx/1".into(),
            ini: "games/psx/1/Game.ini".into(),
            has_ini: true,
            description: "games/psx/1/description.txt".into(),
            content: Vec::new(),
            discs: vec!["SLUS-00001".into()],
            folder: Some("1".into()),
            stem: None,
            exec: None,
            serial: "SLUS-00001".into(),
            missing_content: false,
            native: false,
            layout: Layout::PlayStation,
        }
    }

    fn scene() -> Scene {
        Scene {
            id: "bloody-roar-ii".into(),
            version: 1,
            name: "Bloody Roar II".into(),
            author: "".into(),
            license: "CC0-1.0".into(),
            description: None,
            games: vec![SceneGame {
                system: "psx".into(),
                title: "Bloody Roar II".into(),
                serials: vec!["SLUS-00001".into()],
            }],
            music: true,
            bytes: 1,
            files: Vec::new(),
        }
    }

    #[test]
    fn matches_by_serial_and_uses_layout_specific_music_paths() {
        let index = SceneIndex {
            scenes: vec![scene()],
        };
        let game = game();
        assert_eq!(match_scene(&index, &game).unwrap().1, "serial");
        let (wav, ogg, scenes) = music_paths(&game);
        assert_eq!(wav, PathBuf::from("games/psx/1/music.wav"));
        assert_eq!(ogg, PathBuf::from("games/psx/1/music.ogg"));
        assert_eq!(scenes, PathBuf::from("games/psx/1/scene"));
    }

    #[test]
    fn imports_own_ogg_and_wav_and_removes_the_other_format() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("stick");
        std::fs::create_dir_all(root.join("lpsx")).unwrap();
        std::fs::write(root.join("lpsx/VERSION"), b"LPSX v0.34.0\n").unwrap();
        let library = Library::open(&root).unwrap();
        let game = game();
        std::fs::create_dir_all(root.join("games/psx/1")).unwrap();
        std::fs::write(root.join("games/psx/1/music.wav"), b"old").unwrap();

        let source = tmp.path().join("mine.ogg");
        std::fs::write(&source, b"OggS000000000000").unwrap();
        import_own(&library, &game, &source).unwrap();
        assert!(root.join("games/psx/1/music.ogg").is_file());
        assert!(!root.join("games/psx/1/music.wav").exists());

        let source = tmp.path().join("mine.wav");
        std::fs::write(&source, b"RIFF0000WAVE0000").unwrap();
        import_own(&library, &game, &source).unwrap();
        assert!(root.join("games/psx/1/music.wav").is_file());
        assert!(!root.join("games/psx/1/music.ogg").exists());
    }
}
