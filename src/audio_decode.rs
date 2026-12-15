//! Decode the user's own audio files (MP3, FLAC, AAC/M4A, AIFF) to PCM for music.wav.

use crate::disc_audio::Pcm;
use std::fs::File;
use std::path::Path;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::common::Tier;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

pub fn decode_file(path: &Path, max_seconds: u32) -> Result<Pcm, String> {
    let file = Box::new(File::open(path).map_err(|error| error.to_string())?);
    let source = MediaSourceStream::new(file, Default::default());
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|value| value.to_str()) {
        hint.with_extension(extension);
    }
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            source,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|error| error.to_string())?;
    let mut codecs = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut codecs);
    codecs.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
    let (track_id, rate, channels, mut decoder) = {
        let track = format
            .default_track(TrackType::Audio)
            .ok_or("The audio file has no audio track.")?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|params| params.audio())
            .ok_or("The audio track has no audio codec parameters.")?;
        let rate = params
            .sample_rate
            .filter(|rate| *rate > 0)
            .ok_or("The audio track has no sample rate.")?;
        let channels = params
            .channels
            .as_ref()
            .map(|channels| channels.count())
            .unwrap_or(2);
        let decoder = codecs
            .make_audio_decoder(params, &AudioDecoderOptions::default())
            .map_err(|error| error.to_string())?;
        (track.id, rate, channels, decoder)
    };
    let channels = channels.max(1);
    let maximum = max_seconds.saturating_mul(rate) as usize;
    let mut interleaved: Vec<f32> = Vec::new();
    while let Some(packet) = format.next_packet().map_err(|error| error.to_string())? {
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buffer) => {
                let start = interleaved.len();
                interleaved.resize(start + buffer.samples_interleaved(), 0.0);
                buffer.copy_to_slice_interleaved(&mut interleaved[start..]);
            }
            Err(Error::DecodeError(_)) => continue,
            Err(_) => break,
        }
        if interleaved.len() / channels >= maximum {
            break;
        }
    }
    let frames = (interleaved.len() / channels).min(maximum);
    let mut left = Vec::with_capacity(frames);
    let mut right = Vec::with_capacity(frames);
    for frame in 0..frames {
        let base = frame * channels;
        left.push(interleaved[base]);
        right.push(if channels > 1 {
            interleaved[base + 1]
        } else {
            interleaved[base]
        });
    }
    Ok(Pcm { left, right, rate })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_a_wav_to_stereo_pcm() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("tone.wav");
        let pcm = Pcm {
            left: vec![0.25; 640],
            right: vec![-0.25; 640],
            rate: 22_050,
        };
        std::fs::write(&path, crate::disc_audio::stereo_wav(&pcm)).unwrap();
        let decoded = decode_file(&path, 2).unwrap();
        assert_eq!(decoded.rate, 22_050);
        assert_eq!(decoded.left.len(), 640);
        assert!((decoded.left[0] - 0.25).abs() < 0.001);
        assert!((decoded.right[0] + 0.25).abs() < 0.001);
    }
}
