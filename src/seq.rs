//! PlayStation sequenced music: Sony SEQ/SEP and Square AKAO scores turned into
//! Standard MIDI Files for LPSX's synth. This is a Rust translation of the browser
//! manager's `seq.ts` (VGMTrans opcode tables, AKAO 1.0-3.2).

use std::collections::{BTreeMap, BTreeSet, HashSet};

const NOTE_LEN: [usize; 11] = [192, 96, 48, 24, 12, 6, 3, 32, 16, 8, 4];
const PPQN: u16 = 48;
const TICK_CAP_QUARTERS: i64 = 640;
const OPS_CAP: usize = 400_000;
const MIN_SEQ_SECONDS: f32 = 15.0;
const WINDOW: usize = 256 * 1024;

pub fn byte(data: &[u8], at: usize) -> u8 {
    data.get(at).copied().unwrap_or(0)
}

pub fn u16le(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([byte(data, at), byte(data, at + 1)])
}

pub fn s16le(data: &[u8], at: usize) -> i16 {
    i16::from_le_bytes([byte(data, at), byte(data, at + 1)])
}

pub fn u32le(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([
        byte(data, at),
        byte(data, at + 1),
        byte(data, at + 2),
        byte(data, at + 3),
    ])
}

pub fn u16be(data: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([byte(data, at), byte(data, at + 1)])
}

pub fn u32be(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([
        byte(data, at),
        byte(data, at + 1),
        byte(data, at + 2),
        byte(data, at + 3),
    ])
}

#[derive(Clone, Debug)]
struct Event {
    tick: i64,
    order: u32,
    data: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
struct Score {
    events: Vec<Event>,
}

impl Score {
    fn add(&mut self, tick: i64, data: &[u8]) {
        let order = self.events.len() as u32;
        self.events.push(Event {
            tick: tick.max(0),
            order,
            data: data.to_vec(),
        });
    }

    fn tempo(&mut self, tick: i64, microseconds: u32) {
        let value = microseconds.clamp(1, 0xffffff);
        self.add(
            tick,
            &[
                0xff,
                0x51,
                3,
                (value >> 16) as u8,
                (value >> 8) as u8,
                value as u8,
            ],
        );
    }

    fn to_midi(&self, division: u16) -> Vec<u8> {
        let mut events = self.events.iter().collect::<Vec<_>>();
        events.sort_by_key(|event| (event.tick, event.order));
        let mut body = Vec::new();
        let mut last = 0_i64;
        for event in events {
            write_vlq(&mut body, (event.tick - last) as u32);
            last = event.tick;
            body.extend_from_slice(&event.data);
        }
        write_vlq(&mut body, 0);
        body.extend_from_slice(&[0xff, 0x2f, 0]);
        let mut out = Vec::with_capacity(22 + body.len());
        out.extend_from_slice(b"MThd");
        out.extend_from_slice(&6_u32.to_be_bytes());
        out.extend_from_slice(&0_u16.to_be_bytes());
        out.extend_from_slice(&1_u16.to_be_bytes());
        out.extend_from_slice(&division.to_be_bytes());
        out.extend_from_slice(b"MTrk");
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&body);
        out
    }
}

fn write_vlq(out: &mut Vec<u8>, mut value: u32) {
    let mut bytes = vec![(value & 0x7f) as u8];
    value >>= 7;
    while value > 0 {
        bytes.push(((value & 0x7f) as u8) | 0x80);
        value >>= 7;
    }
    bytes.reverse();
    out.extend_from_slice(&bytes);
}

fn seconds_at(events: &[Event], division: u16, tick: i64) -> f64 {
    let mut tempos = events
        .iter()
        .filter(|event| event.data.first() == Some(&0xff) && event.data.get(1) == Some(&0x51))
        .collect::<Vec<_>>();
    tempos.sort_by_key(|event| (event.tick, event.order));
    let mut seconds = 0.0;
    let mut previous = 0_i64;
    let mut tempo = 500_000_u32;
    for event in tempos {
        if event.tick >= tick {
            break;
        }
        seconds +=
            (event.tick - previous) as f64 * tempo as f64 / (f64::from(division) * 1_000_000.0);
        previous = event.tick;
        tempo = (u32::from(event.data[3]) << 16)
            | (u32::from(event.data[4]) << 8)
            | u32::from(event.data[5]);
    }
    seconds + (tick - previous) as f64 * f64::from(tempo) / (f64::from(division) * 1_000_000.0)
}

fn assign_programs(score: &mut Score) {
    let mut notes: BTreeMap<u8, Vec<u8>> = BTreeMap::new();
    for event in &score.events {
        if event.data.first().is_some_and(|byte| byte & 0xf0 == 0x90)
            && event.data.get(2).is_some_and(|velocity| *velocity > 0)
        {
            let channel = event.data[0] & 0x0f;
            let note = event.data[1];
            notes.entry(channel).or_default().push(note);
        }
    }
    let mut low = BTreeSet::new();
    for (channel, mut values) in notes {
        values.sort_unstable();
        if values[values.len() / 2] < 45 {
            low.insert(channel);
        }
    }
    const PALETTE: [u8; 8] = [48, 0, 73, 56, 46, 88, 71, 11];
    for event in &mut score.events {
        if event.data.first().is_some_and(|byte| byte & 0xf0 == 0xc0) {
            let channel = event.data[0] & 0x0f;
            event.data[1] = if low.contains(&channel) {
                33
            } else {
                PALETTE[event.data[1] as usize % PALETTE.len()]
            };
        }
    }
}

fn gm_drum(key: i32) -> u8 {
    const DRUMS: [u8; 12] = [36, 38, 42, 46, 49, 45, 40, 44, 51, 47, 39, 50];
    DRUMS[((key % 12) + 12) as usize % 12]
}

fn clamp7(value: i32) -> u8 {
    value.clamp(0, 127) as u8
}

fn channel_for(index: usize) -> u8 {
    let channel = (index % 15) as u8;
    if channel >= 9 { channel + 1 } else { channel }
}

#[derive(Clone, Debug)]
pub struct ParsedSeq {
    pub midi: Vec<u8>,
    pub seconds: f32,
    pub tracks: usize,
    pub end: usize,
}

pub fn is_sony_seq(data: &[u8], at: usize) -> bool {
    &data.get(at..at + 4).unwrap_or(&[]) == b"pQES"
}

fn sony_vlq(data: &[u8], q: &mut usize, end: usize) -> Option<u32> {
    let mut value = 0_u32;
    for count in 0..4 {
        let byte = *data.get(*q).filter(|_| *q < end)?;
        *q += 1;
        value = (value << 7) | u32::from(byte & 0x7f);
        if byte & 0x80 == 0 || count == 3 {
            return Some(value);
        }
    }
    Some(value)
}

fn run_sony(
    data: &[u8],
    start: usize,
    division: u16,
    loop_: bool,
) -> Option<(Score, i64, usize, usize)> {
    let mut score = Score::default();
    let mut q = start;
    let mut tick = 0_i64;
    let mut status = 0_u8;
    let mut loop_at = -1_i64;
    let mut ops = 0_usize;
    let mut ended = false;
    let mut one_end = -1_i64;
    let mut used = BTreeSet::new();
    let mut programs = BTreeSet::new();
    let cap = TICK_CAP_QUARTERS * i64::from(division);
    while q < data.len() && ops < OPS_CAP && tick < cap {
        ops += 1;
        tick += i64::from(sony_vlq(data, &mut q, data.len())?);
        let first = byte(data, q);
        if first & 0x80 != 0 {
            status = first;
            q += 1;
        } else if status == 0 {
            return None;
        }
        let hi = status & 0xf0;
        let ch = status & 0x0f;
        if status == 0xff {
            let kind = byte(data, q);
            q += 1;
            if kind == 0x51 {
                let tempo = (u32::from(byte(data, q)) << 16)
                    | (u32::from(byte(data, q + 1)) << 8)
                    | u32::from(byte(data, q + 2));
                score.tempo(tick, tempo);
                q += 3;
            } else if kind == 0x2f {
                ended = true;
                break;
            } else {
                return None;
            }
            status = 0;
        } else if matches!(hi, 0x90 | 0x80 | 0xa0 | 0xe0) {
            let a = byte(data, q);
            let b = byte(data, q + 1);
            q += 2;
            if a > 127 || b > 127 {
                return None;
            }
            if hi == 0x90 && b > 0 && !programs.contains(&ch) {
                score.add(tick, &[0xc0 | ch, 0]);
                programs.insert(ch);
            }
            if hi != 0xa0 {
                score.add(tick, &[status, a, b]);
            }
            used.insert(ch);
        } else if hi == 0xb0 {
            let a = byte(data, q);
            let b = byte(data, q + 1);
            q += 2;
            if a > 127 || b > 127 {
                return None;
            }
            if a == 99 && b == 20 {
                loop_at = q as i64;
            } else if a == 99 && b == 30 {
                if one_end < 0 {
                    one_end = tick;
                }
                if !loop_ {
                    ended = true;
                    break;
                }
                if loop_at >= 0 {
                    q = loop_at as usize;
                    status = 0;
                    continue;
                }
            } else if matches!(a, 7 | 10 | 11 | 64 | 91) {
                score.add(tick, &[status, a, b]);
            }
        } else if hi == 0xc0 {
            let a = byte(data, q);
            q += 1;
            if a > 127 {
                return None;
            }
            score.add(tick, &[status, a]);
            programs.insert(ch);
        } else if hi == 0xd0 {
            q += 1;
        } else {
            return None;
        }
    }
    if !loop_ && !ended {
        return None;
    }
    Some((
        score,
        if one_end >= 0 { one_end } else { tick },
        used.len(),
        q,
    ))
}

pub fn sony_seq_to_midi(data: &[u8], at: usize) -> Option<ParsedSeq> {
    if !is_sony_seq(data, at) || at + 0x14 > data.len() {
        return None;
    }
    let version = u32be(data, at + 4);
    let p = match version {
        1 => at + 8,
        0 => at + 8 + 2,
        _ => return None,
    };
    let division = u16be(data, p);
    let tempo = (u32::from(byte(data, p + 2)) << 16)
        | (u32::from(byte(data, p + 3)) << 8)
        | u32::from(byte(data, p + 4));
    let numer = byte(data, p + 5);
    if division == 0 || division > 2000 || tempo == 0 || numer == 0 || numer > 32 {
        return None;
    }
    let start = if version == 0 { p + 7 + 4 } else { p + 7 };
    let once = run_sony(data, start, division, false)?;
    if once.2 == 0 || once.1 <= 0 {
        return None;
    }
    let full = run_sony(data, start, division, true).unwrap_or_else(|| once.clone());
    let mut full = full;
    assign_programs(&mut full.0);
    Some(ParsedSeq {
        midi: full.0.to_midi(division),
        seconds: seconds_at(&once.0.events, division, once.1) as f32,
        tracks: once.2,
        end: once.3,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AkaoVersion {
    V1_0,
    V1_1,
    V1_2,
    V2,
    V3_0,
    V3_1,
    V3_2,
}

impl AkaoVersion {
    fn is_v3(self) -> bool {
        matches!(self, Self::V3_0 | Self::V3_1 | Self::V3_2)
    }
}

pub fn is_akao(data: &[u8], at: usize) -> bool {
    data.get(at..at + 4) == Some(b"AKAO")
}

pub fn guess_akao_version(data: &[u8], at: usize) -> Option<AkaoVersion> {
    if !is_akao(data, at) || at + 0x60 > data.len() || u16le(data, at + 6) == 0 {
        return None;
    }
    if u32le(data, at + 0x2c) == 0 {
        if u32le(data, at + 0x28) != 0 || u32le(data, at + 0x38) != 0 || u32le(data, at + 0x3c) != 0
        {
            return None;
        }
        return Some(AkaoVersion::V3_2);
    }
    let version = if u32le(data, at + 0x1c) == 0 {
        AkaoVersion::V2
    } else {
        AkaoVersion::V1_1
    };
    (u32le(data, at + 0x10) & !0xffffff == 0).then_some(version)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    End,
    Prog,
    Once,
    Vol,
    Octave,
    Up,
    Down,
    Expr,
    Pan,
    TransAbs,
    TransRel,
    LoopStart,
    LoopUntil,
    LoopAgain,
    SlurOn,
    SlurOff,
    LegatoOn,
    LegatoOff,
    Fixed,
    Tempo,
    Jump,
    Cjump,
    Branch,
    Break,
    DrumOn,
    DrumOff,
    Pattern,
    EndPattern,
    Stop,
    Skip(u8),
}

struct OpTable {
    main: Vec<Op>,
    sub: Vec<Op>,
    sub_op: Option<u8>,
}

fn op_table(version: AkaoVersion) -> OpTable {
    let mut main = vec![Op::Stop; 0x60];
    let mut sub = vec![Op::Stop; 0x20];
    let common: [(u8, Op); 64] = [
        (0xa0, Op::End),
        (0xa1, Op::Prog),
        (0xa2, Op::Once),
        (0xa3, Op::Vol),
        (0xa4, Op::Skip(2)),
        (0xa5, Op::Octave),
        (0xa6, Op::Up),
        (0xa7, Op::Down),
        (0xa8, Op::Expr),
        (0xa9, Op::Skip(2)),
        (0xaa, Op::Pan),
        (0xab, Op::Skip(2)),
        (0xac, Op::Skip(1)),
        (0xad, Op::Skip(1)),
        (0xae, Op::Skip(1)),
        (0xaf, Op::Skip(1)),
        (0xb0, Op::Skip(2)),
        (0xb1, Op::Skip(1)),
        (0xb2, Op::Skip(1)),
        (0xb3, Op::Skip(0)),
        (0xb4, Op::Skip(3)),
        (0xb5, Op::Skip(1)),
        (0xb6, Op::Skip(0)),
        (0xb7, Op::Skip(1)),
        (0xb8, Op::Skip(3)),
        (0xb9, Op::Skip(1)),
        (0xba, Op::Skip(0)),
        (0xbb, Op::Skip(1)),
        (0xbc, Op::Skip(2)),
        (0xbd, Op::Skip(1)),
        (0xbe, Op::Skip(0)),
        (0xbf, Op::Skip(1)),
        (0xc0, Op::TransAbs),
        (0xc1, Op::TransRel),
        (0xc2, Op::Skip(0)),
        (0xc3, Op::Skip(0)),
        (0xc4, Op::Skip(0)),
        (0xc5, Op::Skip(0)),
        (0xc6, Op::Skip(0)),
        (0xc7, Op::Skip(0)),
        (0xc8, Op::LoopStart),
        (0xc9, Op::LoopUntil),
        (0xca, Op::LoopAgain),
        (0xcb, Op::Skip(0)),
        (0xcc, Op::SlurOn),
        (0xcd, Op::SlurOff),
        (0xce, Op::Skip(1)),
        (0xcf, Op::Skip(1)),
        (0xd0, Op::LegatoOn),
        (0xd1, Op::LegatoOff),
        (0xd2, Op::Skip(1)),
        (0xd3, Op::Skip(1)),
        (0xd4, Op::Skip(0)),
        (0xd5, Op::Skip(0)),
        (0xd6, Op::Skip(0)),
        (0xd7, Op::Skip(0)),
        (0xd8, Op::Skip(1)),
        (0xd9, Op::Skip(1)),
        (0xda, Op::Skip(1)),
        (0xdb, Op::Skip(0)),
        (0xdc, Op::Fixed),
        (0xdd, Op::Skip(2)),
        (0xde, Op::Skip(2)),
        (0xdf, Op::Skip(2)),
    ];
    for (op, value) in common {
        main[(op - 0xa0) as usize] = value;
    }
    if matches!(version, AkaoVersion::V1_0 | AkaoVersion::V1_1) {
        let old: [(u8, Op); 20] = [
            (0xe8, Op::Tempo),
            (0xe9, Op::Skip(3)),
            (0xea, Op::Skip(2)),
            (0xeb, Op::Skip(3)),
            (0xec, Op::DrumOn),
            (0xed, Op::DrumOff),
            (0xee, Op::Jump),
            (0xef, Op::Cjump),
            (0xf0, Op::Branch),
            (0xf1, Op::Break),
            (0xf2, Op::Prog),
            (0xf3, Op::Skip(0)),
            (0xf4, Op::Skip(2)),
            (0xf5, Op::Skip(0)),
            (0xf6, Op::Skip(1)),
            (0xf7, Op::Skip(2)),
            (0xf8, Op::Skip(1)),
            (0xf9, Op::Skip(0)),
            (0xfd, Op::Skip(2)),
            (0xfe, Op::Skip(2)),
        ];
        for (op, value) in old {
            main[(op - 0xa0) as usize] = value;
        }
        if version == AkaoVersion::V1_1 {
            for op in [0xf4, 0xf5, 0xf6, 0xf7] {
                main[(op - 0xa0) as usize] = Op::Stop;
            }
            main[(0xfc - 0xa0) as usize] = Op::Prog;
        }
        return OpTable {
            main,
            sub,
            sub_op: None,
        };
    }
    main[(0xe0 - 0xa0) as usize] = Op::Skip(0);
    let ext: [(u8, Op); 15] = [
        (0x00, Op::Tempo),
        (0x01, Op::Skip(3)),
        (0x02, Op::Skip(2)),
        (0x03, Op::Skip(3)),
        (0x05, Op::DrumOff),
        (0x06, Op::Jump),
        (0x07, Op::Cjump),
        (0x08, Op::Branch),
        (0x09, Op::Break),
        (0x0a, Op::Prog),
        (0x12, Op::Skip(2)),
        (0x14, Op::Prog),
        (0x15, Op::Skip(2)),
        (0x16, Op::Skip(2)),
        (0x04, Op::DrumOn),
    ];
    for (op, value) in ext {
        sub[op as usize] = value;
    }
    if matches!(version, AkaoVersion::V1_2 | AkaoVersion::V2) {
        sub[0x0c] = Op::Skip(2);
        sub[0x0d] = Op::Skip(0);
        sub[0x0e] = Op::Skip(1);
        sub[0x0f] = Op::Skip(2);
        sub[0x10] = Op::Skip(0);
        sub[0x11] = Op::Skip(0);
        return OpTable {
            main,
            sub,
            sub_op: Some(0xfc),
        };
    }
    sub[0x10] = Op::Skip(1);
    sub[0x11] = Op::Skip(0);
    sub[0x19] = Op::Skip(2);
    sub[0x1d] = Op::Skip(0);
    sub[0x1e] = Op::Skip(0);
    if version == AkaoVersion::V3_2 {
        main[(0xe1 - 0xa0) as usize] = Op::Skip(0);
        main[(0xe2 - 0xa0) as usize] = Op::Skip(0);
        main[(0xe4 - 0xa0) as usize] = Op::Skip(2);
        main[(0xe5 - 0xa0) as usize] = Op::Skip(2);
        main[(0xe6 - 0xa0) as usize] = Op::Skip(2);
        sub[0x0e] = Op::Pattern;
        sub[0x0f] = Op::EndPattern;
    } else {
        sub[0x0e] = Op::Skip(1);
        sub[0x0f] = Op::Skip(2);
        sub[0x1c] = Op::Skip(1);
    }
    OpTable {
        main,
        sub,
        sub_op: Some(0xfe),
    }
}

fn akao_tempo(raw: u16, version: AkaoVersion) -> u32 {
    if raw == 0 {
        return 60_000_000;
    }
    let frequency = if version == AkaoVersion::V1_0 {
        0x43d1 as f64
    } else {
        0x44e8 as f64
    };
    let bpm =
        60.0 / (f64::from(PPQN) * (65536.0 / f64::from(raw)) * (frequency / (33_868_800.0 / 8.0)));
    (60_000_000.0 / bpm).round() as u32
}

fn jump_to(
    destination: i64,
    origin: usize,
    end: usize,
    start: usize,
    q: &mut usize,
    tick: i64,
    track_end: &mut i64,
    loop_: bool,
) -> bool {
    if destination < start as i64 - 0x10000
        || destination < origin as i64
        || destination >= end as i64
    {
        return false;
    }
    if destination <= *q as i64 && !loop_ {
        if *track_end < 0 {
            *track_end = tick;
        }
        return false;
    }
    if destination <= *q as i64 && *track_end < 0 {
        *track_end = tick;
    }
    *q = destination as usize;
    true
}

fn close_note(score: &mut Score, note_on: &mut Option<u8>, note_end: i64, channel: u8) {
    if let Some(note) = note_on.take() {
        score.add(note_end, &[0x80 | channel, note, 0]);
    }
}

fn run_akao(
    data: &[u8],
    origin: usize,
    end: usize,
    starts: &[usize],
    version: AkaoVersion,
    table: &OpTable,
    loop_: bool,
) -> Option<(Score, usize, i64)> {
    let mut score = Score::default();
    let v3 = version.is_v3();
    let mut tracks = 0_usize;
    let mut one_end = 0_i64;
    let mut ok = true;
    for (index, start) in starts.iter().copied().enumerate() {
        let ch0 = channel_for(index);
        let mut q = start;
        let mut tick = 0_i64;
        let mut ops = 0_usize;
        let mut octave = 4_u8;
        let mut transpose = 0_i32;
        let mut drum = false;
        let mut slur = false;
        let mut legato = false;
        let mut once = 0_u8;
        let mut fixed = 0_u8;
        let mut last_len = 0_usize;
        let mut prog = 0_u8;
        let mut pattern_ret: Option<usize> = None;
        let mut note_on: Option<u8> = None;
        let mut note_end = 0_i64;
        let mut notes = 0_usize;
        let mut track_end = -1_i64;
        let mut loop_at = [0_usize; 4];
        let mut loop_n = [0_usize; 4];
        let mut layer = 0_usize;
        let cap = TICK_CAP_QUARTERS * i64::from(PPQN);
        score.add(0, &[0xc0 | ch0, 0]);
        while q < end && ops < OPS_CAP && tick < cap {
            ops += 1;
            let b = byte(data, q);
            q += 1;
            let with_len = v3 && (0xf0..=0xfd).contains(&b);
            if b <= 0x99 || with_len {
                let nb = if with_len {
                    usize::from(b - 0xf0) * 11
                } else {
                    usize::from(b)
                };
                let mut len = if with_len {
                    let value = byte(data, q) as usize;
                    q += 1;
                    value
                } else {
                    0
                };
                if once != 0 {
                    len = once as usize;
                    once = 0;
                }
                if fixed != 0 {
                    len = fixed as usize;
                }
                if len == 0 {
                    len = NOTE_LEN[nb % 11];
                }
                last_len = len;
                let dur = if !v3 && !slur && !legato {
                    len.saturating_sub(2).max(1)
                } else {
                    len
                };
                let channel = if drum { 9 } else { ch0 };
                if nb < 0x83 {
                    close_note(&mut score, &mut note_on, note_end, channel);
                    let relative = (nb / 11) as i32;
                    let key = if drum {
                        gm_drum(i32::from(octave) * 12 + relative)
                    } else {
                        clamp7(i32::from(octave) * 12 + relative + transpose)
                    };
                    score.add(tick, &[0x90 | channel, key, 100]);
                    note_on = Some(key);
                    note_end = tick + dur as i64;
                    notes += 1;
                } else if nb < 0x8f {
                    if note_on.is_some() {
                        note_end = tick + dur as i64;
                    }
                } else {
                    close_note(&mut score, &mut note_on, note_end, channel);
                }
                tick += len as i64;
                continue;
            }
            if (0x9a..=0x9f).contains(&b) {
                break;
            }
            let op = if Some(b) == table.sub_op {
                let x = byte(data, q);
                q += 1;
                if usize::from(x) < table.sub.len() {
                    table.sub[usize::from(x)]
                } else {
                    Op::Stop
                }
            } else {
                table.main[usize::from(b - 0xa0)]
            };
            if let Op::Skip(count) = op {
                q += usize::from(count);
                continue;
            }
            let channel = if drum { 9 } else { ch0 };
            match op {
                Op::End | Op::Stop => q = end,
                Op::Prog => {
                    prog = byte(data, q);
                    q += 1;
                    if !drum {
                        score.add(tick, &[0xc0 | ch0, prog & 0x7f]);
                    }
                }
                Op::Once => {
                    once = byte(data, q);
                    q += 1;
                    last_len = once as usize;
                }
                Op::Vol => {
                    let value = clamp7(i32::from(byte(data, q)));
                    q += 1;
                    score.add(tick, &[0xb0 | ch0, 7, value]);
                }
                Op::Expr => {
                    let value = clamp7(i32::from(byte(data, q)));
                    q += 1;
                    score.add(tick, &[0xb0 | ch0, 11, value]);
                }
                Op::Pan => {
                    let value = clamp7(i32::from(byte(data, q)));
                    q += 1;
                    score.add(tick, &[0xb0 | ch0, 10, value]);
                }
                Op::Octave => {
                    octave = byte(data, q) & 0x0f;
                    q += 1;
                }
                Op::Up => {
                    octave = (octave + 1) & 0x0f;
                }
                Op::Down => {
                    octave = (octave + 0x0f) & 0x0f;
                }
                Op::TransAbs => {
                    transpose = i32::from(s8(byte(data, q)));
                    q += 1;
                }
                Op::TransRel => {
                    transpose += i32::from(s8(byte(data, q)));
                    q += 1;
                }
                Op::SlurOn => slur = true,
                Op::SlurOff => slur = false,
                Op::LegatoOn => legato = true,
                Op::LegatoOff => legato = false,
                Op::Fixed => {
                    let relative = i32::from(s8(byte(data, q)));
                    q += 1;
                    fixed = if relative != 0 {
                        (last_len as i32 + relative).clamp(1, 255) as u8
                    } else {
                        0
                    };
                }
                Op::Tempo => {
                    let raw = u16le(data, q);
                    q += 2;
                    score.tempo(tick, akao_tempo(raw, version));
                }
                Op::LoopStart => {
                    layer = (layer + 1) & 3;
                    loop_at[layer] = q;
                    loop_n[layer] = 0;
                }
                Op::LoopUntil => {
                    let count = byte(data, q) as usize;
                    q += 1;
                    let count = if count == 0 { 256 } else { count };
                    loop_n[layer] += 1;
                    if loop_n[layer] >= count {
                        layer = (layer + 3) & 3;
                    } else {
                        q = loop_at[layer];
                    }
                }
                Op::LoopAgain => {
                    loop_n[layer] += 1;
                    if !jump_to(
                        loop_at[layer] as i64,
                        origin,
                        end,
                        start,
                        &mut q,
                        tick,
                        &mut track_end,
                        loop_,
                    ) {
                        q = end;
                    }
                }
                Op::Jump => {
                    let relative = i32::from(s16le(data, q));
                    q += 2;
                    let destination = q as i64 - 2 + i64::from(relative) + if v3 { 0 } else { 2 };
                    if !jump_to(
                        destination,
                        origin,
                        end,
                        start,
                        &mut q,
                        tick,
                        &mut track_end,
                        loop_,
                    ) {
                        q = end;
                    }
                }
                Op::Cjump => q += 3,
                Op::Branch | Op::Break => {
                    let count = byte(data, q) as usize;
                    q += 1;
                    let count = if count == 0 { 256 } else { count };
                    let relative = i32::from(s16le(data, q));
                    q += 2;
                    if loop_n[layer] + 1 == count {
                        let destination =
                            q as i64 - 2 + i64::from(relative) + if v3 { 0 } else { 2 };
                        q = destination.clamp(0, end as i64) as usize;
                    }
                    if op == Op::Break {
                        layer = (layer + 3) & 3;
                    }
                }
                Op::DrumOn => {
                    if !v3 {
                        q += 2;
                    }
                    close_note(&mut score, &mut note_on, note_end, channel);
                    drum = true;
                }
                Op::DrumOff => {
                    close_note(&mut score, &mut note_on, note_end, channel);
                    drum = false;
                    score.add(tick, &[0xc0 | ch0, prog & 0x7f]);
                }
                Op::Pattern => {
                    let relative = i32::from(s16le(data, q));
                    q += 2;
                    pattern_ret = Some(q);
                    q = (q as i64 - 2 + i64::from(relative)).clamp(0, end as i64) as usize;
                }
                Op::EndPattern => {
                    if let Some(return_to) = pattern_ret.take() {
                        q = return_to;
                    } else {
                        q = end;
                    }
                }
                Op::Skip(_) => {}
            }
            if q < origin || q > end {
                ok = false;
                q = end;
            }
            let _ = channel;
        }
        let channel = if drum { 9 } else { ch0 };
        close_note(&mut score, &mut note_on, note_end, channel);
        if notes > 0 {
            tracks += 1;
        }
        one_end = one_end.max(if track_end >= 0 { track_end } else { tick });
    }
    ok.then_some((score, tracks, one_end))
}

fn s8(value: u8) -> i8 {
    value as i8
}

fn has_tempo(score: &Score) -> bool {
    score
        .events
        .iter()
        .any(|event| event.data.first() == Some(&0xff))
}

pub fn akao_to_midi(data: &[u8], origin: usize, version: Option<AkaoVersion>) -> Option<ParsedSeq> {
    let guess = guess_akao_version(data, origin)?;
    let version = match version {
        Some(version)
            if version.is_v3() == guess.is_v3()
                && (guess.is_v3()
                    || (version == AkaoVersion::V2) == (guess == AkaoVersion::V2)) =>
        {
            version
        }
        _ => guess,
    };
    let v3 = version.is_v3();
    let bits = if v3 {
        u32le(data, origin + 0x20)
    } else {
        u32le(data, origin + 0x10)
    };
    let pointers = if v3 {
        0x40
    } else if version == AkaoVersion::V2 {
        0x20
    } else {
        0x14
    };
    let length = if v3 {
        usize::from(u16le(data, origin + 6))
    } else {
        0x10 + usize::from(u16le(data, origin + 6))
    };
    let count = bits.count_ones() as usize;
    if count == 0 || count > 32 || length < pointers + count * 2 || origin + length > data.len() {
        return None;
    }
    let end = origin + length;
    let mut starts = Vec::with_capacity(count);
    for index in 0..count {
        let pointer = pointers + index * 2;
        let target =
            origin + pointer + if v3 { 0 } else { 2 } + usize::from(u16le(data, origin + pointer));
        if target < origin + pointers + count * 2 || target >= end {
            return None;
        }
        starts.push(target);
    }
    let table = op_table(version);
    let once = run_akao(data, origin, end, &starts, version, &table, false)?;
    if once.1 == 0 || once.2 <= 0 {
        return None;
    }
    let mut once = once;
    let mut full =
        run_akao(data, origin, end, &starts, version, &table, true).unwrap_or_else(|| once.clone());
    if !has_tempo(&full.0) {
        full.0.tempo(0, 500_000);
    }
    if !has_tempo(&once.0) {
        once.0.tempo(0, 500_000);
    }
    assign_programs(&mut full.0);
    Some(ParsedSeq {
        midi: full.0.to_midi(PPQN),
        seconds: seconds_at(&once.0.events, PPQN, once.2) as f32,
        tracks: once.1,
        end,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeqFormat {
    Akao,
    Seq,
}

#[derive(Clone, Debug)]
pub struct FoundSeq {
    pub format: SeqFormat,
    pub id: u16,
    pub offset: usize,
    pub tracks: usize,
    pub seconds: f32,
    pub midi: Vec<u8>,
}

fn fnv1a(data: &[u8], start: usize, end: usize) -> u32 {
    let mut hash = 0x811c9dc5_u32;
    for byte in &data[start..end.min(data.len())] {
        hash = (hash ^ u32::from(*byte)).wrapping_mul(0x01000193);
    }
    hash
}

pub struct SeqFinder {
    buffer: Vec<u8>,
    base: usize,
    scanned: usize,
    seen: HashSet<u32>,
    found: Vec<FoundSeq>,
    akao: Option<AkaoVersion>,
}

impl SeqFinder {
    pub fn new(akao: Option<AkaoVersion>) -> Self {
        Self {
            buffer: Vec::new(),
            base: 0,
            scanned: 0,
            seen: HashSet::new(),
            found: Vec::new(),
            akao,
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.buffer.extend_from_slice(chunk);
        let up_to = self.buffer.len().saturating_sub(WINDOW);
        self.scan(up_to);
        let keep = self.buffer.len().min(WINDOW);
        self.base += self.buffer.len() - keep;
        let start = self.buffer.len() - keep;
        self.buffer = self.buffer[start..].to_vec();
    }

    pub fn finish(&mut self) -> Vec<FoundSeq> {
        self.scan(self.buffer.len());
        self.buffer.clear();
        self.found.sort_by(|a, b| b.seconds.total_cmp(&a.seconds));
        std::mem::take(&mut self.found)
    }

    fn scan(&mut self, up_to: usize) {
        let start = self.scanned.saturating_sub(self.base).min(up_to);
        for index in start..up_to {
            let marker = byte(&self.buffer, index);
            if marker != 0x41 && marker != 0x70 {
                continue;
            }
            let akao = is_akao(&self.buffer, index);
            if !akao && !is_sony_seq(&self.buffer, index) {
                continue;
            }
            let parsed = if akao {
                akao_to_midi(&self.buffer, index, self.akao)
            } else {
                sony_seq_to_midi(&self.buffer, index)
            };
            let Some(parsed) = parsed else {
                continue;
            };
            if parsed.seconds < MIN_SEQ_SECONDS || parsed.tracks < 2 {
                continue;
            }
            let hash = fnv1a(&self.buffer, index, parsed.end);
            if !self.seen.insert(hash) {
                continue;
            }
            self.found.push(FoundSeq {
                format: if akao {
                    SeqFormat::Akao
                } else {
                    SeqFormat::Seq
                },
                id: if akao {
                    u16le(&self.buffer, index + 4)
                } else {
                    0
                },
                offset: self.base + index,
                tracks: parsed.tracks,
                seconds: parsed.seconds,
                midi: parsed.midi,
            });
        }
        self.scanned = self.base + up_to;
    }
}

pub fn user_data(raw: &[u8], sector_size: usize) -> Vec<u8> {
    if sector_size == 2048 {
        return raw.to_vec();
    }
    let sectors = raw.len() / sector_size;
    let mut out = Vec::with_capacity(sectors * 2048);
    for index in 0..sectors {
        let offset = index * sector_size;
        let mode = byte(raw, offset + 15);
        if mode == 2 && byte(raw, offset + 18) & 0x20 != 0 {
            continue;
        }
        let user = if mode == 2 { 24 } else { 16 };
        let from = offset + user;
        if from + 2048 <= raw.len() {
            out.extend_from_slice(&raw[from..from + 2048]);
        }
    }
    out
}

pub fn akao_version_for(title: &str) -> Option<AkaoVersion> {
    let title = title.to_lowercase();
    if title.contains("final fantasy viii")
        || title.contains("final fantasy 8")
        || title.contains("chocobo racing")
        || title.contains("saga frontier 2")
        || title.contains("racing lagoon")
        || (title.contains("chocobo") && title.contains("dungeon 2"))
    {
        return Some(AkaoVersion::V3_1);
    }
    if title.contains("final fantasy vii") || title.contains("final fantasy 7") {
        return Some(AkaoVersion::V1_0);
    }
    if title.contains("another mind") {
        return Some(AkaoVersion::V3_0);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An AKAO 3.x sequence: two tracks, 20 whole notes each at 120 bpm, then a jump back.
    fn akao() -> Vec<u8> {
        let raw = ((120.0 * 48.0 * 65536.0 * (0x44e8 as f64 / (33_868_800.0 / 8.0))) / 60.0).round()
            as u16;
        let track = |octave: u8| {
            let mut t = vec![
                0xfe,
                0x00,
                raw as u8,
                (raw >> 8) as u8,
                0xa5,
                octave,
                0xa1,
                5,
            ];
            let loop_start = t.len();
            for index in 0..20 {
                t.push(if index % 2 == 1 { 0x8f } else { 0x00 });
            }
            t.extend_from_slice(&[0xfe, 0x06]);
            let at = t.len();
            let relative = (loop_start as i16) - (at as i16);
            t.push(relative as u8);
            t.push((relative >> 8) as u8);
            t.push(0xa0);
            t
        };
        let a = track(4);
        let b = track(2);
        let mut data = vec![0_u8; 0x44 + a.len() + b.len() + 0x20];
        data[..6].copy_from_slice(&[0x41, 0x4b, 0x41, 0x4f, 0x12, 0x00]);
        let length = 0x44 + a.len() + b.len();
        data[6] = length as u8;
        data[7] = (length >> 8) as u8;
        data[0x20] = 0b11;
        data[0x40] = 0x04;
        data[0x42] = (2 + a.len()) as u8;
        data[0x44..0x44 + a.len()].copy_from_slice(&a);
        data[0x44 + a.len()..0x44 + a.len() + b.len()].copy_from_slice(&b);
        data
    }

    fn seq() -> Vec<u8> {
        let mut ev = vec![0x00, 0xc0, 0x10, 0x00, 0xb0, 99, 20];
        for index in 0..8 {
            ev.extend_from_slice(&[0x00, 0x90, 60 + index, 100, 0x83, 0x60, 0x80, 60 + index, 0]);
        }
        ev.extend_from_slice(&[0x00, 0xb0, 99, 30, 0x00, 0xff, 0x2f]);
        let mut data = vec![
            0x70, 0x51, 0x45, 0x53, 0, 0, 0, 1, 0x01, 0xe0, 0x07, 0xa1, 0x20, 4, 2,
        ];
        data.extend(ev);
        data
    }

    #[test]
    fn reads_akao_and_sony_seq() {
        let data = akao();
        assert_eq!(guess_akao_version(&data, 0), Some(AkaoVersion::V3_2));
        let parsed = akao_to_midi(&data, 0, Some(AkaoVersion::V3_1)).unwrap();
        assert_eq!(parsed.tracks, 2);
        assert!((parsed.seconds - 40.0).abs() < 1.0);
        assert_eq!(&parsed.midi[..4], b"MThd");
        crate::synth::render_midi(&parsed.midi, 22_050, 30.0).unwrap();

        let parsed = sony_seq_to_midi(&seq(), 0).unwrap();
        assert_eq!(parsed.tracks, 1);
        assert!((parsed.seconds - 4.0).abs() < 0.1);
        crate::synth::render_midi(&parsed.midi, 22_050, 10.0).unwrap();
    }

    #[test]
    fn finds_a_sequence_once_across_chunks_and_skips_form_two_sectors() {
        let song = akao();
        let mut data = vec![0_u8; 300_000];
        data[70_000..70_000 + song.len()].copy_from_slice(&song);
        data[200_000..200_000 + song.len()].copy_from_slice(&song);
        let mut finder = SeqFinder::new(Some(AkaoVersion::V3_1));
        for chunk in data.chunks(65_536) {
            finder.feed(chunk);
        }
        let found = finder.finish();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].format, SeqFormat::Akao);
        assert_eq!(found[0].id, 0x12);
        assert_eq!(found[0].offset, 70_000);

        let mut raw = vec![0_u8; 2352 * 2];
        raw[15] = 2;
        raw[24..24 + 2048].fill(7);
        raw[2352 + 15] = 2;
        raw[2352 + 18] = 0x24;
        assert_eq!(user_data(&raw, 2352), vec![7_u8; 2048]);
    }

    #[test]
    fn knows_some_akao_versions_by_title() {
        assert_eq!(
            akao_version_for("Final Fantasy VIII"),
            Some(AkaoVersion::V3_1)
        );
        assert_eq!(
            akao_version_for("Final Fantasy VII"),
            Some(AkaoVersion::V1_0)
        );
        assert_eq!(akao_version_for("Final Fantasy IX"), None);
    }
}
