//! CD-XA audio inside the data track of a PlayStation disc. The image is read as
//! 2352-byte raw sectors, the ISO 9660 files are listed, and the XA streams are
//! demultiplexed and decoded from ADPCM to PCM.

use crate::{
    disc_audio::{self, Pcm},
    library::{Game, Library},
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

const RAW: u64 = 2352;
const CHUNK: u64 = 1024;
const MIN_BYTES: u64 = 256 * 1024;

#[derive(Clone, Debug)]
pub struct DataTrack {
    pub path: PathBuf,
    pub sector_size: u64,
}

#[derive(Clone, Debug)]
pub struct XaFile {
    pub image: DataTrack,
    pub name: String,
    pub lba: u64,
    pub sectors: u64,
    pub bytes: u64,
}

#[derive(Clone, Debug)]
pub struct XaStream {
    pub file: u8,
    pub channel: u8,
    pub stereo: bool,
    pub rate: u32,
    pub bits: u8,
    pub first: u64,
    pub last: u64,
    pub count: u64,
    pub seconds: f32,
}

fn read_raw(library: &Library, image: &DataTrack, lba: u64, count: u64) -> Result<Vec<u8>, String> {
    let mut file = File::open(library.root.join(&image.path)).map_err(|error| error.to_string())?;
    file.seek(SeekFrom::Start(lba * image.sector_size))
        .map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(count * image.sector_size)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    Ok(bytes)
}

fn user_data(raw: &[u8], sector_size: u64) -> Vec<u8> {
    if sector_size == 2048 {
        return raw.to_vec();
    }
    let sectors = raw.len() / sector_size as usize;
    let mut out = vec![0_u8; sectors * 2048];
    for index in 0..sectors {
        let offset = index * sector_size as usize;
        if offset + 24 > raw.len() {
            break;
        }
        let user = if raw[offset + 15] == 2 { 24 } else { 16 };
        let source = offset + user;
        if source + 2048 <= raw.len() {
            out[index * 2048..(index + 1) * 2048].copy_from_slice(&raw[source..source + 2048]);
        }
    }
    out
}

fn u32_le(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *bytes.get(at)?,
        *bytes.get(at + 1)?,
        *bytes.get(at + 2)?,
        *bytes.get(at + 3)?,
    ]))
}

fn iso_files(library: &Library, image: &DataTrack) -> Vec<(String, u64, u64)> {
    let Ok(raw) = read_raw(library, image, 16, 1) else {
        return Vec::new();
    };
    let pvd = user_data(&raw, image.sector_size);
    if pvd.get(1..6) != Some(b"CD001") {
        return Vec::new();
    }
    let Some(root_lba) = u32_le(&pvd, 156 + 2).map(u64::from) else {
        return Vec::new();
    };
    let Some(root_size) = u32_le(&pvd, 156 + 10).map(u64::from) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    fn walk(
        library: &Library,
        image: &DataTrack,
        lba: u64,
        bytes: u64,
        path: &str,
        depth: usize,
        seen: &mut BTreeSet<u64>,
        out: &mut Vec<(String, u64, u64)>,
    ) {
        if depth > 8 || !seen.insert(lba) || out.len() >= 20_000 {
            return;
        }
        let sectors = bytes.div_ceil(2048).min(64);
        let Ok(raw) = read_raw(library, image, lba, sectors) else {
            return;
        };
        let data = user_data(&raw, image.sector_size);
        let mut offset = 0_usize;
        while offset < data.len() {
            let length = data[offset] as usize;
            if length == 0 {
                offset = (offset / 2048 + 1) * 2048;
                continue;
            }
            if offset + 33 > data.len() {
                break;
            }
            let Some(entry_lba) = u32_le(&data, offset + 2).map(u64::from) else {
                break;
            };
            let Some(entry_bytes) = u32_le(&data, offset + 10).map(u64::from) else {
                break;
            };
            let flags = data[offset + 25];
            let name_length = data[offset + 32] as usize;
            if offset + 33 + name_length > data.len() {
                break;
            }
            let raw_name = &data[offset + 33..offset + 33 + name_length];
            offset += length;
            if name_length == 1 && raw_name[0] <= 1 {
                continue;
            }
            let name = raw_name
                .iter()
                .map(|byte| *byte as char)
                .collect::<String>();
            let name = name.split(';').next().unwrap_or(&name).to_owned();
            let child = format!("{path}/{name}");
            if flags & 2 != 0 {
                walk(
                    library,
                    image,
                    entry_lba,
                    entry_bytes,
                    &child,
                    depth + 1,
                    seen,
                    out,
                );
            } else {
                out.push((child, entry_lba, entry_bytes));
            }
        }
    }
    walk(
        library, image, root_lba, root_size, "", 0, &mut seen, &mut out,
    );
    out
}

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn xa_score(name: &str) -> i32 {
    let upper = name.to_uppercase();
    let base = upper.rsplit('/').next().unwrap_or(&upper);
    if upper.contains(".STR")
        || [
            "VOICE", "VOX", "SPEECH", "TALK", "/VC/", "MOVIE", "FMV", "DEMO", "/SE/", "SFX",
            "EFFECT",
        ]
        .iter()
        .any(|needle| upper.contains(needle))
        || base.starts_with("SE_")
        || base.starts_with("SE.")
        || base.starts_with("SE1")
    {
        return -1;
    }
    let mut score = 0;
    if ["BGM", "MUSIC", "MUS", "SONG", "TUNE", "BG_AUDIO"]
        .iter()
        .any(|needle| base.contains(needle))
        || ["/BGM/", "/MUSIC/", "/MUS/", "/SOUND/", "/SND/"]
            .iter()
            .any(|needle| upper.contains(needle))
    {
        score += 4;
    }
    if matches!(
        extension(base).as_str(),
        "xa" | "xap" | "pxa" | "ixa" | "xab"
    ) {
        score += 1;
    }
    score
}

pub fn game_xa_files(library: &Library, game: &Game) -> Vec<XaFile> {
    let Some((path, sector_size)) = disc_audio::game_data_track(library, game) else {
        return Vec::new();
    };
    if sector_size != RAW {
        return Vec::new();
    }
    let image = DataTrack { path, sector_size };
    let mut files = iso_files(library, &image)
        .into_iter()
        .filter(|(name, _, bytes)| *bytes >= MIN_BYTES && xa_score(name) >= 0)
        .collect::<Vec<_>>();
    files.sort_by(|a, b| {
        xa_score(&b.0)
            .cmp(&xa_score(&a.0))
            .then_with(|| b.2.cmp(&a.2))
    });
    files.truncate(200);
    let mut out = Vec::new();
    for (name, lba, bytes) in files {
        let Ok(raw) = read_raw(library, &image, lba, 16) else {
            continue;
        };
        let mut audio = 0;
        let mut total = 0;
        for sector in raw.chunks_exact(RAW as usize) {
            if sector[15] == 2 && sector[18] & 0x04 != 0 && sector[18] & 0x20 != 0 {
                audio += 1;
            }
            total += 1;
        }
        if total > 0 && audio * 2 >= total {
            out.push(XaFile {
                image: image.clone(),
                name,
                lba,
                sectors: bytes.div_ceil(2048),
                bytes,
            });
        }
    }
    out
}

fn samples_per_sector(bits: u8) -> u64 {
    if bits == 4 { 18 * 8 * 28 } else { 18 * 4 * 28 }
}

pub fn analyze_xa(library: &Library, file: &XaFile) -> Vec<XaStream> {
    let mut open: BTreeMap<(u8, u8), usize> = BTreeMap::new();
    let mut out = Vec::new();
    let mut start = 0_u64;
    while start < file.sectors {
        let count = (file.sectors - start).min(CHUNK);
        let Ok(raw) = read_raw(library, &file.image, file.lba + start, count) else {
            break;
        };
        for (index, sector) in raw.chunks_exact(RAW as usize).enumerate() {
            if sector[15] != 2 || sector[18] & 0x04 == 0 || sector[18] & 0x20 == 0 {
                continue;
            }
            let sub = sector[18];
            let ci = sector[19];
            let key = (sector[16], sector[17] & 0x1f);
            let at = start + index as u64;
            let entry = open.get(&key).copied();
            let position = match entry {
                Some(position) => position,
                None => {
                    let position = out.len();
                    out.push(XaStream {
                        file: key.0,
                        channel: key.1,
                        stereo: ci & 3 == 1,
                        rate: if ci & 4 != 0 { 18_900 } else { 37_800 },
                        bits: if ci & 0x30 == 0x10 { 8 } else { 4 },
                        first: at,
                        last: at,
                        count: 0,
                        seconds: 0.0,
                    });
                    open.insert(key, position);
                    position
                }
            };
            let stream = &mut out[position];
            stream.last = at;
            stream.count += 1;
            if sub & 0x80 != 0 {
                open.remove(&key);
            }
        }
        start += count;
    }
    for stream in &mut out {
        stream.seconds = (stream.count * samples_per_sector(stream.bits)) as f32
            / if stream.stereo { 2.0 } else { 1.0 }
            / stream.rate as f32;
    }
    out.sort_by(|a, b| b.seconds.total_cmp(&a.seconds));
    out
}

pub fn default_stream(streams: &[XaStream]) -> Option<&XaStream> {
    streams.first().filter(|stream| stream.seconds >= 20.0)
}

const K0: [i32; 4] = [0, 60, 115, 98];
const K1: [i32; 4] = [0, 0, -52, -55];

fn sign_extend(value: i32, bits: u32) -> i32 {
    (value << (32 - bits)) >> (32 - bits)
}

fn decode_sector(
    data: &[u8],
    stereo: bool,
    bits: u8,
    left_history: &mut [i32; 2],
    right_history: &mut [i32; 2],
    left: &mut Vec<i32>,
    right: &mut Vec<i32>,
) {
    let units = if bits == 4 { 8 } else { 4 };
    for group in 0..18 {
        let base = group * 128;
        for unit in 0..units {
            let head = data[base + 4 + unit];
            let shift = u32::from(head & 0x0f).min(12);
            let filter = ((head >> 4) & 3) as usize;
            let is_right = stereo && unit & 1 == 1;
            let history = if is_right {
                &mut *right_history
            } else {
                &mut *left_history
            };
            for j in 0..28 {
                let sample = if bits == 4 {
                    let byte = data[base + 16 + j * 4 + (unit >> 1)];
                    let nibble = if unit & 1 == 1 {
                        byte >> 4
                    } else {
                        byte & 0x0f
                    };
                    sign_extend(i32::from(nibble), 4) * 4096
                } else {
                    let byte = data[base + 16 + j * 4 + unit];
                    sign_extend(i32::from(byte), 8) * 256
                };
                let value = ((sample >> shift)
                    + ((history[0] * K0[filter] + history[1] * K1[filter] + 32) >> 6))
                    .clamp(-32768, 32767);
                history[1] = history[0];
                history[0] = value;
                if is_right {
                    right.push(value);
                } else {
                    left.push(value);
                }
            }
        }
    }
}

pub fn decode_xa(
    library: &Library,
    file: &XaFile,
    stream: &XaStream,
    max_seconds: u32,
) -> Result<Pcm, String> {
    let maximum = (max_seconds as u64 * u64::from(stream.rate)) as usize;
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut left_history = [0_i32; 2];
    let mut right_history = [0_i32; 2];
    let mut sector = stream.first;
    while sector <= stream.last && left.len() < maximum {
        let mut raw = read_raw(library, &file.image, file.lba + sector, 1)?;
        if raw.len() < RAW as usize {
            break;
        }
        if raw[15] == 2
            && raw[18] & 0x04 != 0
            && raw[18] & 0x20 != 0
            && raw[16] == stream.file
            && raw[17] & 0x1f == stream.channel
        {
            decode_sector(
                &raw[24..24 + 2304],
                stream.stereo,
                stream.bits,
                &mut left_history,
                &mut right_history,
                &mut left,
                &mut right,
            );
        }
        sector += 1;
    }
    left.truncate(maximum);
    right.truncate(maximum);
    let left = left
        .into_iter()
        .map(|sample| sample as f32 / 32768.0)
        .collect::<Vec<_>>();
    let right = if stream.stereo {
        right
            .into_iter()
            .map(|sample| sample as f32 / 32768.0)
            .collect::<Vec<_>>()
    } else {
        left.clone()
    };
    Ok(Pcm {
        left,
        right,
        rate: stream.rate,
    })
}

pub fn resample(pcm: Pcm, rate: u32) -> Pcm {
    if pcm.rate == rate {
        return pcm;
    }
    let count = (pcm.left.len() as u64 * u64::from(rate) / u64::from(pcm.rate)) as usize;
    let step = pcm.rate as f64 / f64::from(rate);
    let mut left = Vec::with_capacity(count);
    let mut right = Vec::with_capacity(count);
    for index in 0..count {
        let position = index as f64 * step;
        let base = position.floor() as usize;
        let fraction = (position - base as f64) as f32;
        let next = (base + 1).min(pcm.left.len().saturating_sub(1));
        let left_here = pcm.left.get(base).copied().unwrap_or(0.0);
        let right_here = pcm.right.get(base).copied().unwrap_or(0.0);
        left.push(left_here + (pcm.left[next] - left_here) * fraction);
        right.push(right_here + (pcm.right[next] - right_here) * fraction);
    }
    Pcm { left, right, rate }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_music_names_and_decodes_an_empty_sector() {
        assert!(xa_score("/XA/BGM.XA") > xa_score("/XA/OTHER.XA"));
        assert_eq!(xa_score("/XA/VOICE.XA"), -1);
        let mut left = Vec::new();
        let mut right = Vec::new();
        decode_sector(
            &[0_u8; 2304],
            false,
            4,
            &mut [0; 2],
            &mut [0; 2],
            &mut left,
            &mut right,
        );
        assert_eq!(left.len(), 18 * 8 * 28);
        assert!(right.is_empty());
    }
}
