//! CD audio tracks of a PlayStation disc image: a .cue next to the .bin holds the
//! track index; the audio tracks are raw 44.1 kHz stereo PCM. The manager reads only
//! the selected slice of the image, the same way the web manager does.

use crate::library::{Game, Library, decode};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub const CD_RATE: u32 = 44_100;
pub const WAV_RATE: u32 = 22_050;
pub const WAV_MAX_SECONDS: u32 = 120;
const SECTOR: u64 = 2352;
const FRAMES_PER_SECOND: u32 = 75;

#[derive(Clone, Debug)]
struct CueTrack {
    number: u32,
    audio: bool,
    file: String,
    start: Option<u32>,
    pregap: Option<u32>,
    sector_size: u64,
}

#[derive(Clone, Debug)]
pub struct AudioTrack {
    pub number: u32,
    pub path: PathBuf,
    pub offset: u64,
    pub bytes: u64,
    pub seconds: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Pcm {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    pub rate: u32,
}

fn parse_msf(text: &str) -> Option<u32> {
    let mut parts = text.trim().split(':');
    let minutes: u32 = parts.next()?.parse().ok()?;
    let seconds: u32 = parts.next()?.parse().ok()?;
    let frames: u32 = parts.next()?.parse().ok()?;
    Some((minutes * 60 + seconds) * FRAMES_PER_SECOND + frames)
}

fn parse_cue(text: &str) -> Vec<CueTrack> {
    let mut tracks = Vec::new();
    let mut file = String::new();
    let mut current: Option<CueTrack> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(rest) = line
            .strip_prefix("FILE ")
            .or_else(|| line.strip_prefix("file "))
            && let Some((name, _)) = parse_quoted_or_first(rest)
        {
            file = name;
            continue;
        }
        if let Some(rest) = line
            .strip_prefix("TRACK ")
            .or_else(|| line.strip_prefix("track "))
        {
            let mut parts = rest.split_whitespace();
            let Some(number) = parts.next().and_then(|value| value.parse::<u32>().ok()) else {
                continue;
            };
            let kind = parts.next().unwrap_or("").to_ascii_uppercase();
            let audio = kind == "AUDIO";
            let sector_size = if audio {
                SECTOR
            } else {
                kind.rsplit('/')
                    .next()
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(2048)
            };
            if let Some(previous) = current.take() {
                tracks.push(previous);
            }
            current = Some(CueTrack {
                number,
                audio,
                file: file.clone(),
                start: None,
                pregap: None,
                sector_size,
            });
            continue;
        }
        if let Some(rest) = line
            .strip_prefix("INDEX ")
            .or_else(|| line.strip_prefix("index "))
            && let Some(track) = current.as_mut()
        {
            let mut parts = rest.split_whitespace();
            let index = parts.next().and_then(|value| value.parse::<u32>().ok());
            let frames = parts.next().and_then(parse_msf);
            match (index, frames) {
                (Some(0), Some(at)) => track.pregap = Some(at),
                (Some(1), Some(at)) => track.start = Some(at),
                _ => {}
            }
        }
    }
    if let Some(track) = current {
        tracks.push(track);
    }
    tracks
        .into_iter()
        .filter(|track| !track.file.is_empty() && track.start.is_some())
        .collect()
}

fn parse_quoted_or_first(text: &str) -> Option<(String, String)> {
    let text = text.trim_start();
    if let Some(quoted) = text.strip_prefix('"') {
        let end = quoted.find('"')?;
        Some((
            quoted[..end].to_owned(),
            quoted[end + 1..].trim().to_owned(),
        ))
    } else {
        let mut parts = text.splitn(2, char::is_whitespace);
        let name = parts.next()?.to_owned();
        Some((name, parts.next().unwrap_or("").trim().to_owned()))
    }
}

fn audio_tracks(
    tracks: &[CueTrack],
    cue_dir: &Path,
    sizes: &BTreeMap<String, u64>,
) -> Vec<AudioTrack> {
    let mut by_file: BTreeMap<&str, Vec<&CueTrack>> = BTreeMap::new();
    for track in tracks {
        by_file.entry(track.file.as_str()).or_default().push(track);
    }
    let mut out = Vec::new();
    for (file, tracks) in by_file {
        let Some(size) = sizes.get(file).copied() else {
            continue;
        };
        let begin = tracks
            .iter()
            .enumerate()
            .map(|(index, track)| {
                if index == 0 {
                    0
                } else {
                    track.pregap.unwrap_or(track.start.unwrap_or(0))
                }
            })
            .collect::<Vec<_>>();
        let mut base = 0_u64;
        for index in 0..tracks.len() {
            if index > 0 {
                base += u64::from(begin[index] - begin[index - 1]) * tracks[index - 1].sector_size;
            }
            let track = tracks[index];
            if !track.audio {
                continue;
            }
            let start = track.start.unwrap_or(0);
            let offset = base + u64::from(start - begin[index]) * track.sector_size;
            let end = if index + 1 < tracks.len() {
                base + u64::from(begin[index + 1] - begin[index]) * track.sector_size
            } else {
                size
            };
            let bytes = end.min(size).saturating_sub(offset);
            let usable = bytes - (bytes % 4);
            if usable < SECTOR {
                continue;
            }
            out.push(AudioTrack {
                number: track.number,
                path: cue_dir.join(file),
                offset,
                bytes: usable,
                seconds: usable as f32 / 4.0 / CD_RATE as f32,
            });
        }
    }
    out.sort_by_key(|track| track.number);
    out
}

fn text_of(library: &Library, path: &Path) -> Option<String> {
    library.read_file(path).ok().map(|bytes| decode(&bytes))
}

fn track_sound(library: &Library, track: &AudioTrack) -> bool {
    const PROBES: usize = 12;
    const WINDOW: u64 = (CD_RATE / 4) as u64 * 4;
    if track.bytes < WINDOW || track.seconds < 10.0 {
        return false;
    }
    let Ok(mut file) = File::open(library.root.join(&track.path)) else {
        return false;
    };
    let mut loud = 0;
    for probe in 0..PROBES {
        let at = track.offset
            + ((track.bytes - WINDOW) as usize * (probe * 2 + 1) / (PROBES * 2) / 4 * 4) as u64;
        if file.seek(SeekFrom::Start(at)).is_err() {
            return false;
        }
        let mut bytes = vec![0_u8; WINDOW as usize];
        if file.read_exact(&mut bytes).is_err() {
            return false;
        }
        let mut sum = 0_f64;
        let mut count = 0;
        for chunk in bytes.chunks_exact(16) {
            let sample = i16::from_le_bytes([chunk[0], chunk[1]]) as f64;
            sum += sample * sample;
            count += 1;
        }
        if count > 0 && (sum / count as f64).sqrt() > 330.0 {
            loud += 1;
        }
    }
    loud * 5 >= PROBES
}

/// Audio tracks of the first disc that has a cue sheet with an audio track, with sound.
pub fn game_audio_tracks(library: &Library, game: &Game) -> Vec<AudioTrack> {
    let mut cues = game
        .content
        .iter()
        .filter(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("cue"))
        })
        .cloned()
        .collect::<Vec<_>>();
    let first = game
        .discs
        .first()
        .cloned()
        .unwrap_or_default()
        .to_lowercase();
    cues.sort_by_key(|path| {
        let lower = path.to_string_lossy().to_lowercase();
        !lower.ends_with(&format!("/{first}.cue"))
    });
    for cue in cues {
        let Some(text) = text_of(library, &cue) else {
            continue;
        };
        let tracks = parse_cue(&text);
        if !tracks.iter().any(|track| track.audio) {
            continue;
        }
        let cue_dir = cue.parent().unwrap_or(Path::new(""));
        let mut sizes = BTreeMap::new();
        for track in &tracks {
            let path = cue_dir.join(&track.file);
            if let Ok(Some(size)) = library.file_len(&path) {
                sizes.insert(track.file.clone(), size);
            }
        }
        let mut found = audio_tracks(&tracks, cue_dir, &sizes);
        found.retain(|track| track_sound(library, track));
        if !found.is_empty() {
            return found;
        }
    }
    Vec::new()
}

pub fn default_track(tracks: &[AudioTrack]) -> Option<&AudioTrack> {
    tracks
        .iter()
        .find(|track| track.seconds >= 30.0)
        .or_else(|| tracks.first())
}

/// The data track (track 1) of the first disc with a cue sheet, used by the XA reader.
pub fn game_data_track(library: &Library, game: &Game) -> Option<(PathBuf, u64)> {
    let mut cues = game
        .content
        .iter()
        .filter(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("cue"))
        })
        .cloned()
        .collect::<Vec<_>>();
    let first = game
        .discs
        .first()
        .cloned()
        .unwrap_or_default()
        .to_lowercase();
    cues.sort_by_key(|path| {
        let lower = path.to_string_lossy().to_lowercase();
        !lower.ends_with(&format!("/{first}.cue"))
    });
    for cue in cues {
        let Some(text) = text_of(library, &cue) else {
            continue;
        };
        if let Some(track) = parse_cue(&text).into_iter().find(|track| !track.audio) {
            let directory = cue.parent().unwrap_or(Path::new(""));
            return Some((
                directory.join(track.file),
                if track.sector_size == 2048 {
                    2048
                } else {
                    SECTOR
                },
            ));
        }
    }
    game.content.iter().find_map(|path| {
        let ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "iso" | "img" | "bin") {
            Some((path.clone(), if ext == "iso" { 2048 } else { SECTOR }))
        } else {
            None
        }
    })
}

pub fn read_track(library: &Library, track: &AudioTrack, max_seconds: u32) -> Result<Pcm, String> {
    let mut file = File::open(library.root.join(&track.path)).map_err(|error| error.to_string())?;
    let length = track
        .bytes
        .min(u64::from(max_seconds) * 4 * u64::from(CD_RATE));
    file.seek(SeekFrom::Start(track.offset))
        .map_err(|error| error.to_string())?;
    let mut bytes = vec![0_u8; length as usize];
    file.read_exact(&mut bytes)
        .map_err(|error| error.to_string())?;
    let frames = bytes.len() / 4;
    let mut left = Vec::with_capacity(frames);
    let mut right = Vec::with_capacity(frames);
    for chunk in bytes.chunks_exact(4) {
        left.push(f32::from(i16::from_le_bytes([chunk[0], chunk[1]])) / 32768.0);
        right.push(f32::from(i16::from_le_bytes([chunk[2], chunk[3]])) / 32768.0);
    }
    Ok(Pcm {
        left,
        right,
        rate: CD_RATE,
    })
}

pub fn halve_rate(pcm: Pcm) -> Pcm {
    let frames = pcm.left.len() / 2;
    let mut left = Vec::with_capacity(frames);
    let mut right = Vec::with_capacity(frames);
    for index in 0..frames {
        left.push((pcm.left[index * 2] + pcm.left[index * 2 + 1]) * 0.5);
        right.push((pcm.right[index * 2] + pcm.right[index * 2 + 1]) * 0.5);
    }
    Pcm {
        left,
        right,
        rate: pcm.rate / 2,
    }
}

pub fn fade_ends(pcm: &mut Pcm) {
    let fade = (pcm.rate as f32 * 1.5) as usize;
    let fade = fade.min(pcm.left.len() / 2);
    for index in 0..fade {
        let gain = index as f32 / fade as f32;
        let end = pcm.left.len() - 1 - index;
        pcm.left[index] *= gain;
        pcm.right[index] *= gain;
        pcm.left[end] *= gain;
        pcm.right[end] *= gain;
    }
}

/// A 16-bit PCM stereo WAV.
pub fn stereo_wav(pcm: &Pcm) -> Vec<u8> {
    let frames = pcm.left.len();
    let data_bytes = frames * 4;
    let mut out = Vec::with_capacity(44 + data_bytes);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((36 + data_bytes) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&pcm.rate.to_le_bytes());
    out.extend_from_slice(&(pcm.rate * 4).to_le_bytes());
    out.extend_from_slice(&4_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_bytes as u32).to_le_bytes());
    for index in 0..frames {
        let left = (pcm.left[index] * 32767.0).clamp(-32768.0, 32767.0).round() as i16;
        let right = (pcm.right[index] * 32767.0)
            .clamp(-32768.0, 32767.0)
            .round() as i16;
        out.extend_from_slice(&left.to_le_bytes());
        out.extend_from_slice(&right.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_audio_tracks_in_a_cue() {
        let tracks = parse_cue(
            "FILE \"Game.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 01 00:02:00\n",
        );
        let sizes = BTreeMap::from([("Game.bin".to_owned(), 200_u64 * SECTOR)]);
        let audio = audio_tracks(&tracks, Path::new("games/psx/1"), &sizes);
        assert_eq!(audio.len(), 1);
        assert_eq!(audio[0].number, 2);
        assert_eq!(audio[0].offset, 150 * SECTOR);
        assert_eq!(audio[0].bytes, 50 * SECTOR);
    }
}
