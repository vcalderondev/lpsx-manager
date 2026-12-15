//! The small General MIDI synthesizer LPSX uses for scene music. It is a Rust
//! translation of lpsx-scenes' reference player: same instruments, envelopes, drum
//! kit, echo and soft clip, so a scene sounds the same in the manager and on the
//! console.

use std::f32::consts::TAU;

#[derive(Clone, Debug)]
enum Kind {
    Tempo(u32),
    End,
    On { ch: u8, note: u8, velocity: u8 },
    Off { ch: u8, note: u8 },
    Cc { ch: u8, control: u8, value: u8 },
    Bend { ch: u8, value: i32 },
    Program { ch: u8, program: u8 },
}

#[derive(Clone, Debug)]
struct Event {
    tick: u32,
    order: u32,
    kind: Kind,
}

fn read_u16(data: &[u8], position: &mut usize) -> Result<u16, String> {
    let bytes = data
        .get(*position..*position + 2)
        .ok_or("The MIDI file ended unexpectedly.")?;
    *position += 2;
    Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn read_u32(data: &[u8], position: &mut usize) -> Result<u32, String> {
    let bytes = data
        .get(*position..*position + 4)
        .ok_or("The MIDI file ended unexpectedly.")?;
    *position += 4;
    Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_vlq(data: &[u8], position: &mut usize, end: usize) -> Result<u32, String> {
    let mut value = 0_u32;
    loop {
        let byte = *data
            .get(*position)
            .filter(|_| *position < end)
            .ok_or("The MIDI track ended unexpectedly.")?;
        *position += 1;
        value = (value << 7) | u32::from(byte & 0x7f);
        if byte & 0x80 == 0 || *position >= end {
            return Ok(value);
        }
    }
}

fn parse_midi(data: &[u8]) -> Result<(u16, Vec<Event>), String> {
    if data.len() < 14 || &data[..4] != b"MThd" {
        return Err("Not a MIDI file (no MThd).".into());
    }
    let mut position = 4;
    let header_length = read_u32(data, &mut position)? as usize;
    let format = read_u16(data, &mut position)?;
    let tracks = read_u16(data, &mut position)?;
    let division = read_u16(data, &mut position)?;
    if division & 0x8000 != 0 {
        return Err("SMPTE time division is not supported.".into());
    }
    if format > 1 {
        return Err("MIDI format 2 is not supported.".into());
    }
    position = 8 + header_length;
    let mut events = Vec::new();
    let mut order = 0_u32;
    for _ in 0..tracks {
        if position + 8 > data.len() {
            break;
        }
        let id = &data[position..position + 4];
        position += 4;
        let length = read_u32(data, &mut position)? as usize;
        let end = (position + length).min(data.len());
        if id != b"MTrk" {
            position = end;
            continue;
        }
        let mut tick = 0_u32;
        let mut status = 0_u8;
        while position < end {
            tick += read_vlq(data, &mut position, end)?;
            let mut byte = data[position];
            if byte & 0x80 != 0 {
                status = byte;
                position += 1;
            } else if status == 0 {
                return Err("Running MIDI status without a status byte.".into());
            } else {
                byte = status;
            }
            let hi = status & 0xf0;
            let ch = status & 0x0f;
            if status == 0xff {
                let kind = data[position];
                position += 1;
                let length = read_vlq(data, &mut position, end)? as usize;
                if kind == 0x51 && length == 3 {
                    let tempo = (u32::from(data[position]) << 16)
                        | (u32::from(data[position + 1]) << 8)
                        | u32::from(data[position + 2]);
                    events.push(Event {
                        tick,
                        order,
                        kind: Kind::Tempo(tempo),
                    });
                    order += 1;
                } else if kind == 0x2f {
                    events.push(Event {
                        tick,
                        order,
                        kind: Kind::End,
                    });
                    order += 1;
                }
                position += length;
                status = 0;
            } else if status == 0xf0 || status == 0xf7 {
                let length = read_vlq(data, &mut position, end)? as usize;
                position += length;
                status = 0;
            } else if matches!(hi, 0x80 | 0x90 | 0xa0 | 0xb0 | 0xe0) {
                let a = data[position];
                let c = data[position + 1];
                position += 2;
                if hi == 0x90 && c > 0 {
                    events.push(Event {
                        tick,
                        order,
                        kind: Kind::On {
                            ch,
                            note: a,
                            velocity: c,
                        },
                    });
                    order += 1;
                } else if hi == 0x80 || hi == 0x90 {
                    events.push(Event {
                        tick,
                        order,
                        kind: Kind::Off { ch, note: a },
                    });
                    order += 1;
                } else if hi == 0xb0 {
                    events.push(Event {
                        tick,
                        order,
                        kind: Kind::Cc {
                            ch,
                            control: a,
                            value: c,
                        },
                    });
                    order += 1;
                } else if hi == 0xe0 {
                    events.push(Event {
                        tick,
                        order,
                        kind: Kind::Bend {
                            ch,
                            value: i32::from((c << 7) | a) - 8192,
                        },
                    });
                    order += 1;
                }
            } else if hi == 0xc0 || hi == 0xd0 {
                let a = data[position];
                position += 1;
                if hi == 0xc0 {
                    events.push(Event {
                        tick,
                        order,
                        kind: Kind::Program { ch, program: a },
                    });
                    order += 1;
                }
            } else {
                return Err(format!("Bad MIDI status 0x{status:02x}."));
            }
        }
        position = end;
    }
    events.sort_by_key(|event| (event.tick, event.order));
    Ok((division, events))
}

#[derive(Clone, Copy)]
struct Patch {
    wave: u8,
    attack: f32,
    decay: f32,
    sustain: f32,
    release: f32,
    lowpass: f32,
    detune: f32,
    harmonic: f32,
    gain: f32,
}

const PATCHES: [Patch; 16] = [
    Patch {
        wave: 1,
        attack: 0.003,
        decay: 1.6,
        sustain: 0.0,
        release: 0.35,
        lowpass: 0.0,
        detune: 0.0,
        harmonic: 0.25,
        gain: 0.9,
    },
    Patch {
        wave: 0,
        attack: 0.001,
        decay: 0.9,
        sustain: 0.0,
        release: 0.5,
        lowpass: 0.0,
        detune: 0.0,
        harmonic: 0.4,
        gain: 0.7,
    },
    Patch {
        wave: 3,
        attack: 0.01,
        decay: 0.1,
        sustain: 0.8,
        release: 0.12,
        lowpass: 1800.0,
        detune: 0.0,
        harmonic: 0.0,
        gain: 0.3,
    },
    Patch {
        wave: 2,
        attack: 0.002,
        decay: 0.7,
        sustain: 0.0,
        release: 0.25,
        lowpass: 2200.0,
        detune: 0.0,
        harmonic: 0.0,
        gain: 0.45,
    },
    Patch {
        wave: 1,
        attack: 0.004,
        decay: 0.5,
        sustain: 0.6,
        release: 0.12,
        lowpass: 0.0,
        detune: 0.0,
        harmonic: 0.0,
        gain: 1.0,
    },
    Patch {
        wave: 2,
        attack: 0.25,
        decay: 0.5,
        sustain: 0.8,
        release: 0.6,
        lowpass: 2600.0,
        detune: 8.0,
        harmonic: 0.0,
        gain: 0.3,
    },
    Patch {
        wave: 2,
        attack: 0.35,
        decay: 0.5,
        sustain: 0.85,
        release: 0.9,
        lowpass: 2000.0,
        detune: 10.0,
        harmonic: 0.0,
        gain: 0.28,
    },
    Patch {
        wave: 2,
        attack: 0.05,
        decay: 0.3,
        sustain: 0.7,
        release: 0.2,
        lowpass: 1600.0,
        detune: 4.0,
        harmonic: 0.0,
        gain: 0.35,
    },
    Patch {
        wave: 3,
        attack: 0.03,
        decay: 0.3,
        sustain: 0.7,
        release: 0.15,
        lowpass: 1400.0,
        detune: 0.0,
        harmonic: 0.0,
        gain: 0.3,
    },
    Patch {
        wave: 0,
        attack: 0.06,
        decay: 0.2,
        sustain: 0.85,
        release: 0.25,
        lowpass: 0.0,
        detune: 3.0,
        harmonic: 0.0,
        gain: 0.75,
    },
    Patch {
        wave: 3,
        attack: 0.01,
        decay: 0.2,
        sustain: 0.7,
        release: 0.15,
        lowpass: 3000.0,
        detune: 6.0,
        harmonic: 0.0,
        gain: 0.28,
    },
    Patch {
        wave: 2,
        attack: 0.8,
        decay: 1.0,
        sustain: 0.8,
        release: 1.5,
        lowpass: 1200.0,
        detune: 12.0,
        harmonic: 0.0,
        gain: 0.3,
    },
    Patch {
        wave: 1,
        attack: 0.3,
        decay: 0.8,
        sustain: 0.6,
        release: 1.2,
        lowpass: 0.0,
        detune: 9.0,
        harmonic: 0.0,
        gain: 0.5,
    },
    Patch {
        wave: 4,
        attack: 0.002,
        decay: 0.6,
        sustain: 0.0,
        release: 0.3,
        lowpass: 2500.0,
        detune: 0.0,
        harmonic: 0.0,
        gain: 0.4,
    },
    Patch {
        wave: 0,
        attack: 0.001,
        decay: 0.3,
        sustain: 0.0,
        release: 0.15,
        lowpass: 0.0,
        detune: 0.0,
        harmonic: 0.0,
        gain: 0.9,
    },
    Patch {
        wave: 5,
        attack: 0.05,
        decay: 0.5,
        sustain: 0.3,
        release: 0.5,
        lowpass: 3000.0,
        detune: 0.0,
        harmonic: 0.0,
        gain: 0.25,
    },
];

fn drum_for(note: u8) -> (u8, f32, f32, f32) {
    match note {
        35 | 36 => (0, 0.3, 1.0, 120.0),
        37 | 39 => (5, 0.08, 0.35, 0.0),
        38 | 40 => (1, 0.15, 0.7, 190.0),
        42 | 44 => (2, 0.04, 0.3, 0.0),
        46 => (2, 0.25, 0.3, 0.0),
        49 | 52 | 55 | 57 => (3, 1.0, 0.3, 0.0),
        51 | 53 | 59 => (3, 0.45, 0.22, 0.0),
        41 => (4, 0.3, 0.8, 90.0),
        43 => (4, 0.3, 0.8, 110.0),
        45 => (4, 0.3, 0.8, 130.0),
        47 => (4, 0.3, 0.8, 150.0),
        48 => (4, 0.3, 0.8, 170.0),
        50 => (4, 0.3, 0.8, 200.0),
        _ => (5, 0.08, 0.3, 0.0),
    }
}

struct Rng(u32);

impl Rng {
    fn next(&mut self) -> f32 {
        let mut value = self.0;
        value ^= value << 13;
        value ^= value >> 17;
        value ^= value << 5;
        self.0 = value;
        value as f32 / 4_294_967_296.0
    }
}

fn oscillator(wave: u8, phase: f32, noise: &mut Rng) -> f32 {
    match wave {
        0 => (TAU * phase).sin(),
        1 => 1.0 - 4.0 * (phase - 0.5).abs(),
        2 => 2.0 * phase - 1.0,
        3 => {
            if phase < 0.5 {
                1.0
            } else {
                -1.0
            }
        }
        4 => {
            if phase < 0.25 {
                1.0
            } else {
                -1.0
            }
        }
        _ => noise.next() * 2.0 - 1.0,
    }
}

fn soft_clip(value: f32) -> f32 {
    if value >= 1.0 {
        1.0
    } else if value <= -1.0 {
        -1.0
    } else {
        1.5 * value - 0.5 * value * value * value
    }
}

#[derive(Clone, Default)]
struct Channel {
    program: u8,
    volume: f32,
    expression: f32,
    pan: f32,
    bend: f32,
    sustain: bool,
}

struct Voice {
    ch: usize,
    note: u8,
    age: u32,
    velocity: f32,
    envelope: f32,
    stage: u8,
    t: f32,
    ph: f32,
    ph2: f32,
    ph3: f32,
    lp: f32,
    held: bool,
    drum: Option<u8>,
    patch: Patch,
    f0: f32,
    frequency: f32,
    ka: f32,
    k_attack: f32,
    k_decay: f32,
    k_release: f32,
    dead: bool,
}

pub struct Rendered {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    pub rate: u32,
    pub loop_start: usize,
    pub seconds: f32,
}

fn frame_at(tick: u32, division: u16, rate: u32, tempos: &[(u32, u32)]) -> usize {
    let mut seconds = 0.0_f64;
    let mut previous_tick = 0_u32;
    let mut tempo = 500_000_u32;
    for &(at, value) in tempos {
        if at >= tick {
            break;
        }
        seconds +=
            f64::from(at - previous_tick) * f64::from(tempo) / (f64::from(division) * 1_000_000.0);
        previous_tick = at;
        tempo = value;
    }
    seconds +=
        f64::from(tick - previous_tick) * f64::from(tempo) / (f64::from(division) * 1_000_000.0);
    (seconds * f64::from(rate)).round() as usize
}

pub fn render_midi(data: &[u8], rate: u32, max_seconds: f32) -> Result<Rendered, String> {
    let (division, events) = parse_midi(data)?;
    let last_tick = events.iter().map(|event| event.tick).max().unwrap_or(0);
    let tempos = events
        .iter()
        .filter_map(|event| match event.kind {
            Kind::Tempo(value) => Some((event.tick, value)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let total = frame_at(last_tick, division, rate, &tempos)
        .min((max_seconds * rate as f32).round() as usize);
    let mut left = vec![0.0_f32; total];
    let mut right = vec![0.0_f32; total];
    let mut channels = vec![Channel::default(); 16];
    for channel in &mut channels {
        channel.volume = 100.0 / 127.0;
        channel.expression = 1.0;
        channel.pan = 0.5;
    }
    let mut voices: Vec<Voice> = Vec::new();
    let mut noise = Rng(0x2545_f491);
    let mut loop_start = -1_i32;
    let mut age = 0_u32;
    let mut rendered_to = 0_usize;
    let mut dl_l = vec![0.0_f32; (0.27 * rate as f32).round() as usize];
    let mut dl_r = vec![0.0_f32; (0.36 * rate as f32).round() as usize];
    let mut dl_i_l = 0_usize;
    let mut dl_i_r = 0_usize;

    let note_on = |ch: usize,
                   note: u8,
                   velocity: u8,
                   channels: &[Channel],
                   voices: &mut Vec<Voice>,
                   age: &mut u32| {
        if voices.len() >= 32 {
            let oldest = voices
                .iter()
                .enumerate()
                .min_by_key(|(_, voice)| voice.age)
                .map(|(index, _)| index)
                .unwrap_or(0);
            voices.remove(oldest);
        }
        *age += 1;
        let mut voice = Voice {
            ch,
            note,
            age: *age,
            velocity: f32::from(velocity) / 127.0,
            envelope: 0.0,
            stage: 0,
            t: 0.0,
            ph: 0.0,
            ph2: 0.0,
            ph3: 0.0,
            lp: 0.0,
            held: false,
            drum: None,
            patch: PATCHES[0],
            f0: 0.0,
            frequency: 0.0,
            ka: 1.0,
            k_attack: 1.0,
            k_decay: 1.0,
            k_release: 1.0,
            dead: false,
        };
        if ch == 9 {
            let (kind, decay, gain, hz) = drum_for(note);
            voice.drum = Some(kind);
            voice.patch = Patch {
                wave: 0,
                attack: 0.001,
                decay,
                sustain: 0.0,
                release: decay,
                lowpass: 0.0,
                detune: 0.0,
                harmonic: 0.0,
                gain,
            };
            voice.f0 = hz;
            voice.ka =
                1.0 - ((-TAU * (if kind == 1 { 5000.0 } else { 7000.0 })) / rate as f32).exp();
        } else {
            voice.patch = PATCHES[((channels[ch].program >> 3) & 15) as usize];
            voice.frequency = 440.0 * 2.0_f32.powf((f32::from(note) - 69.0) / 12.0);
            voice.ka = if voice.patch.lowpass > 0.0 {
                1.0 - ((-TAU * voice.patch.lowpass.min(rate as f32 * 0.45)) / rate as f32).exp()
            } else {
                1.0
            };
        }
        let patch = voice.patch;
        voice.k_attack = 1.0 / (patch.attack * rate as f32).max(1.0);
        voice.k_decay = (-1.0 / ((patch.decay * rate as f32) / 3.0).max(1.0)).exp();
        voice.k_release = (-1.0 / ((patch.release * rate as f32) / 5.0).max(1.0)).exp();
        voices.push(voice);
    };

    let render_to = |end: usize,
                     left: &mut [f32],
                     right: &mut [f32],
                     voices: &mut Vec<Voice>,
                     channels: &[Channel],
                     noise: &mut Rng,
                     dl_l: &mut [f32],
                     dl_r: &mut [f32],
                     dl_i_l: &mut usize,
                     dl_i_r: &mut usize,
                     rendered_to: &mut usize| {
        for i in *rendered_to..end {
            let mut out_l = 0.0_f32;
            let mut out_r = 0.0_f32;
            for k in (0..voices.len()).rev() {
                let voice = &mut voices[k];
                if voice.stage == 0 {
                    voice.envelope += voice.k_attack;
                    if voice.envelope >= 1.0 {
                        voice.envelope = 1.0;
                        voice.stage = 1;
                    }
                } else if voice.stage == 1 {
                    voice.envelope = voice.patch.sustain
                        + (voice.envelope - voice.patch.sustain) * voice.k_decay;
                } else {
                    voice.envelope *= voice.k_release;
                }
                if (voice.stage == 2 || (voice.stage == 1 && voice.patch.sustain == 0.0))
                    && voice.envelope < 0.0005
                {
                    voice.dead = true;
                    continue;
                }
                let channel = &channels[voice.ch];
                let x;
                if let Some(drum) = voice.drum {
                    let t = voice.t / rate as f32;
                    if drum == 0 || drum == 4 {
                        let f = if drum == 0 {
                            45.0 + (voice.f0 - 45.0) * (-t / 0.03).exp()
                        } else {
                            voice.f0 * (0.7 + 0.3 * (-t / 0.05).exp())
                        };
                        voice.ph += f / rate as f32;
                        voice.ph -= voice.ph.floor();
                        x = (TAU * voice.ph).sin();
                    } else if drum == 1 {
                        voice.ph += voice.f0 / rate as f32;
                        voice.ph -= voice.ph.floor();
                        let n = noise.next() * 2.0 - 1.0;
                        voice.lp += voice.ka * (n - voice.lp);
                        x = 0.6 * voice.lp + 0.4 * (1.0 - 4.0 * (voice.ph - 0.5).abs());
                    } else {
                        let n = noise.next() * 2.0 - 1.0;
                        voice.lp += voice.ka * (n - voice.lp);
                        x = if drum == 5 { n * 0.6 } else { n - voice.lp };
                    }
                    voice.t += 1.0;
                } else {
                    let f = voice.frequency * 2.0_f32.powf(channel.bend / 12.0);
                    voice.ph += f / rate as f32;
                    voice.ph -= voice.ph.floor();
                    let mut value = oscillator(voice.patch.wave, voice.ph, noise);
                    if voice.patch.detune > 0.0 {
                        voice.ph2 += f * 2.0_f32.powf(voice.patch.detune / 1200.0) / rate as f32;
                        voice.ph2 -= voice.ph2.floor();
                        value = 0.5 * (value + oscillator(voice.patch.wave, voice.ph2, noise));
                    }
                    if voice.patch.harmonic > 0.0 {
                        voice.ph3 += 2.0 * f / rate as f32;
                        voice.ph3 -= voice.ph3.floor();
                        value += voice.patch.harmonic * (TAU * voice.ph3).sin();
                    }
                    if voice.patch.lowpass > 0.0 {
                        voice.lp += voice.ka * (value - voice.lp);
                        value = voice.lp;
                    }
                    x = value;
                }
                let amp = x
                    * voice.envelope
                    * voice.velocity
                    * voice.patch.gain
                    * channel.volume
                    * channel.expression;
                out_l += amp * (2.0 * (1.0 - channel.pan)).min(1.0);
                out_r += amp * (2.0 * channel.pan).min(1.0);
            }
            voices.retain(|voice| !voice.dead);
            let echo_l = dl_l[*dl_i_l];
            let echo_r = dl_r[*dl_i_r];
            dl_l[*dl_i_l] = out_l + echo_r * 0.3;
            dl_r[*dl_i_r] = out_r + echo_l * 0.3;
            *dl_i_l += 1;
            if *dl_i_l >= dl_l.len() {
                *dl_i_l = 0;
            }
            *dl_i_r += 1;
            if *dl_i_r >= dl_r.len() {
                *dl_i_r = 0;
            }
            left[i] = soft_clip(0.5 * (out_l + 0.22 * echo_l));
            right[i] = soft_clip(0.5 * (out_r + 0.22 * echo_r));
        }
        *rendered_to = end;
    };

    for event in &events {
        let at = frame_at(event.tick, division, rate, &tempos).min(total);
        if at > rendered_to {
            render_to(
                at,
                &mut left,
                &mut right,
                &mut voices,
                &channels,
                &mut noise,
                &mut dl_l,
                &mut dl_r,
                &mut dl_i_l,
                &mut dl_i_r,
                &mut rendered_to,
            );
        }
        match &event.kind {
            Kind::On { ch, note, velocity } => note_on(
                *ch as usize,
                *note,
                *velocity,
                &channels,
                &mut voices,
                &mut age,
            ),
            Kind::Off { ch, note } => {
                if *ch != 9 {
                    for voice in &mut voices {
                        if voice.ch == *ch as usize && voice.note == *note && voice.stage < 2 {
                            if channels[*ch as usize].sustain {
                                voice.held = true;
                            } else {
                                voice.stage = 2;
                            }
                        }
                    }
                }
            }
            Kind::Program { ch, program } => channels[*ch as usize].program = *program,
            Kind::Bend { ch, value } => {
                channels[*ch as usize].bend = (*value as f32 / 8192.0) * 2.0
            }
            Kind::Cc { ch, control, value } => {
                let channel = &mut channels[*ch as usize];
                match *control {
                    7 => channel.volume = f32::from(*value) / 127.0,
                    11 => channel.expression = f32::from(*value) / 127.0,
                    10 => channel.pan = f32::from(*value) / 127.0,
                    64 => {
                        channel.sustain = *value >= 64;
                        if !channel.sustain {
                            for voice in &mut voices {
                                if voice.ch == *ch as usize && voice.held {
                                    voice.held = false;
                                    voice.stage = 2;
                                }
                            }
                        }
                    }
                    111 if loop_start < 0 => loop_start = at as i32,
                    120 | 123 => {
                        for voice in &mut voices {
                            if voice.ch == *ch as usize {
                                voice.stage = 2;
                            }
                        }
                    }
                    _ => {}
                }
            }
            Kind::Tempo(_) | Kind::End => {}
        }
    }
    if total > rendered_to {
        render_to(
            total,
            &mut left,
            &mut right,
            &mut voices,
            &channels,
            &mut noise,
            &mut dl_l,
            &mut dl_r,
            &mut dl_i_l,
            &mut dl_i_r,
            &mut rendered_to,
        );
    }
    Ok(Rendered {
        left,
        right,
        rate,
        loop_start: if loop_start >= 0 && (loop_start as usize) < total {
            loop_start as usize
        } else {
            0
        },
        seconds: total as f32 / rate as f32,
    })
}

/// A 16-bit PCM mono WAV, the format LPSX plays from `music.wav`.
pub fn mono_wav(rendered: &Rendered) -> Vec<u8> {
    let samples = rendered
        .left
        .iter()
        .zip(&rendered.right)
        .map(|(left, right)| (left + right) * 0.5)
        .collect::<Vec<_>>();
    mono_wav_from(&samples, rendered.rate)
}

pub fn mono_wav_from(samples: &[f32], rate: u32) -> Vec<u8> {
    let data_bytes = samples.len() * 2;
    let mut out = Vec::with_capacity(44 + data_bytes);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((36 + data_bytes) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_bytes as u32).to_le_bytes());
    for sample in samples {
        let value = (sample * 32767.0).clamp(-32768.0, 32767.0).round() as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One note, 96 ticks per quarter, 120 bpm.
    fn note_midi() -> Vec<u8> {
        let track: Vec<u8> = vec![
            0x00, 0x90, 60, 100, // note on
            0x60, 0x80, 60, 0, // note off
            0x00, 0xff, 0x2f, 0x00,
        ];
        let mut data = b"MThd\x00\x00\x00\x06\x00\x00\x00\x01\x00\x60".to_vec();
        data.extend_from_slice(b"MTrk");
        data.extend_from_slice(&(track.len() as u32).to_be_bytes());
        data.extend(track);
        data
    }

    #[test]
    fn renders_a_midi_note_to_a_mono_wav() {
        let rendered = render_midi(&note_midi(), 22050, 2.0).unwrap();
        assert!(rendered.left.len() > 1000);
        let wav = mono_wav(&rendered);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + rendered.left.len() * 2);
        assert!(wav[44..].iter().any(|byte| *byte != 0));
    }
}
