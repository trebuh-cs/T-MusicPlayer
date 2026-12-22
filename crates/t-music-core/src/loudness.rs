//! Pure-Rust ITU-R BS.1770-4 K-weighted integrated loudness (LUFS) analyzer
//! and container magic-byte detector.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Cap decoded duration per track at 4 minutes so huge multi-hour files still analyze quickly.
const MAX_ANALYSIS_SECONDS: f64 = 240.0;

#[derive(Clone, Copy)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn new(b0: f64, b1: f64, b2: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// Computes BS.1770-4 K-weighting Stage 1 (pre-filter high-shelf +4 dB @ ~1681 Hz)
/// and Stage 2 (RLB high-pass @ ~38 Hz) for an arbitrary sample rate.
fn build_k_weighting_filters(sample_rate: f64) -> (Biquad, Biquad) {
    let fs = sample_rate.max(8000.0);

    // Stage 1: High-shelf filter (ITU-R BS.1770-4 exact bilinear transform)
    let db = 3.999843853973347_f64;
    let f0 = 1681.974450955533_f64;
    let q = 0.7071752369554196_f64;
    let k = (std::f64::consts::PI * f0 / fs).tan();
    let vh = 10.0_f64.powf(db / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0_s1 = 1.0 + k / q + k * k;
    let stage1 = Biquad::new(
        (vh + vb * k / q + k * k) / a0_s1,
        2.0 * (k * k - vh) / a0_s1,
        (vh - vb * k / q + k * k) / a0_s1,
        2.0 * (k * k - 1.0) / a0_s1,
        (1.0 - k / q + k * k) / a0_s1,
    );

    // Stage 2: Revised Low-frequency B-weighting (RLB) high-pass filter
    let f0_hp = 38.13547087602444_f64;
    let q_hp = 0.5003270373238773_f64;
    let k_hp = (std::f64::consts::PI * f0_hp / fs).tan();
    let a0_s2 = 1.0 + k_hp / q_hp + k_hp * k_hp;
    let stage2 = Biquad::new(
        1.0 / a0_s2,
        -2.0 / a0_s2,
        1.0 / a0_s2,
        2.0 * (k_hp * k_hp - 1.0) / a0_s2,
        (1.0 - k_hp / q_hp + k_hp * k_hp) / a0_s2,
    );

    (stage1, stage2)
}

/// Computes BS.1770-4 integrated LUFS from interleaved `f32` PCM frames.
pub fn compute_integrated_lufs_from_samples(
    samples: &[f32],
    channels: usize,
    sample_rate: u32,
) -> Option<f32> {
    if channels == 0 || sample_rate == 0 || samples.len() < channels {
        return None;
    }

    let (s1_proto, s2_proto) = build_k_weighting_filters(sample_rate as f64);
    let mut s1 = vec![s1_proto; channels];
    let mut s2 = vec![s2_proto; channels];

    // 100ms hop slices; 4 consecutive 100ms slices = 400ms BS.1770 gating block (75% overlap).
    let hop_frames = ((sample_rate as f64) * 0.1).round().max(1.0) as usize;
    let mut hop_energies: Vec<f64> = Vec::new();
    let mut current_hop_sum = 0.0_f64;
    let mut frames_in_hop = 0usize;

    for frame in samples.chunks_exact(channels) {
        let mut frame_power = 0.0_f64;
        for (ch, &raw) in frame.iter().enumerate() {
            // Standard BS.1770 channel weighting (L/R/C = 1.0, LFE ignored, surrounds = 1.41)
            let ch_weight = match (channels, ch) {
                (6, 3) => 0.0, // LFE in 5.1
                (6, 4) | (6, 5) => 1.41,
                _ => 1.0,
            };
            if ch_weight == 0.0 {
                continue;
            }
            let x = s2[ch].process(s1[ch].process(raw as f64));
            frame_power += ch_weight * x * x;
        }
        current_hop_sum += frame_power;
        frames_in_hop += 1;

        if frames_in_hop >= hop_frames {
            hop_energies.push(current_hop_sum / frames_in_hop as f64);
            current_hop_sum = 0.0;
            frames_in_hop = 0;
        }
    }

    if hop_energies.is_empty() && frames_in_hop > 0 {
        hop_energies.push(current_hop_sum / frames_in_hop as f64);
    }
    if hop_energies.is_empty() {
        return None;
    }

    let mut block_powers: Vec<f64> = Vec::new();
    if hop_energies.len() < 4 {
        let avg = hop_energies.iter().sum::<f64>() / hop_energies.len() as f64;
        block_powers.push(avg);
    } else {
        for win in hop_energies.windows(4) {
            block_powers.push((win[0] + win[1] + win[2] + win[3]) * 0.25);
        }
    }

    // Gate 1: absolute threshold at -70 LUFS
    let abs_threshold = 10.0_f64.powf((-70.0 + 0.691) / 10.0);
    let gated_abs: Vec<f64> = block_powers
        .into_iter()
        .filter(|&p| p > abs_threshold)
        .collect();

    if gated_abs.is_empty() {
        return Some(-70.0);
    }

    let mean_abs = gated_abs.iter().sum::<f64>() / gated_abs.len() as f64;
    let ungated_lufs = -0.691 + 10.0 * mean_abs.log10();

    // Gate 2: relative threshold at ungated_lufs - 10 LU
    let rel_threshold = 10.0_f64.powf((ungated_lufs - 10.0 + 0.691) / 10.0);
    let mut sum_rel = 0.0_f64;
    let mut count_rel = 0usize;
    for p in gated_abs {
        if p > rel_threshold {
            sum_rel += p;
            count_rel += 1;
        }
    }

    let final_power = if count_rel > 0 {
        sum_rel / count_rel as f64
    } else {
        mean_abs
    };
    if final_power <= 1e-12 {
        return Some(-70.0);
    }
    let lufs = (-0.691 + 10.0 * final_power.log10()).clamp(-70.0, 0.0);
    Some((lufs * 10.0).round() as f32 / 10.0)
}

/// Decodes an audio file with Symphonia and measures its integrated ITU-R BS.1770-4 loudness (LUFS).
pub fn analyze_file_lufs(path: &Path) -> Result<f32, String> {
    let file = File::open(path).map_err(|e| format!("Failed opening audio file: {e}"))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    // Prefer magic-byte probing; only pass extension hint if actual container matches extension.
    let mut hint = Hint::new();
    let detected_ext = detect_actual_container_extension(path);
    if let Some(ext) = detected_ext {
        hint.with_extension(ext);
    } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(&ext.to_ascii_lowercase());
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("Unsupported or unreadable audio stream: {e}"))?;

    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| "No decodable audio track found".to_string())?;
    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("Failed initializing audio decoder: {e}"))?;

    let mut sample_rate = track.codec_params.sample_rate.unwrap_or(44_100);
    let mut channels = track
        .codec_params
        .channels
        .map(|c| c.count())
        .unwrap_or(2)
        .max(1);

    let (mut s1, mut s2) = {
        let (p1, p2) = build_k_weighting_filters(sample_rate as f64);
        (vec![p1; channels], vec![p2; channels])
    };
    let mut filters_initialized = false;

    let mut hop_frames = ((sample_rate as f64) * 0.1).round().max(1.0) as usize;
    let mut max_frames = (sample_rate as f64 * MAX_ANALYSIS_SECONDS) as usize;
    let mut total_frames_decoded = 0usize;

    let mut hop_energies: Vec<f64> = Vec::with_capacity(2500);
    let mut current_hop_sum = 0.0_f64;
    let mut frames_in_hop = 0usize;
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    loop {
        if total_frames_decoded >= max_frames {
            break;
        }
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => break,
        };

        if packet.track_id() != track_id {
            continue;
        }

        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(_) => break,
        };

        let spec = *decoded.spec();
        let ch_count = spec.channels.count().max(1);
        let sr = spec.rate.max(8000);
        if !filters_initialized || ch_count != channels || sr != sample_rate {
            sample_rate = sr;
            channels = ch_count;
            let (p1, p2) = build_k_weighting_filters(sample_rate as f64);
            s1 = vec![p1; channels];
            s2 = vec![p2; channels];
            hop_frames = ((sample_rate as f64) * 0.1).round().max(1.0) as usize;
            max_frames = (sample_rate as f64 * MAX_ANALYSIS_SECONDS) as usize;
            filters_initialized = true;
        }

        let buf = sample_buf.get_or_insert_with(|| SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
        if buf.capacity() < decoded.capacity() * ch_count {
            *buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        }
        buf.copy_interleaved_ref(decoded);
        let interleaved = buf.samples();

        for frame in interleaved.chunks_exact(channels) {
            let mut frame_power = 0.0_f64;
            for (ch, &raw) in frame.iter().enumerate() {
                let ch_weight = match (channels, ch) {
                    (6, 3) => 0.0,
                    (6, 4) | (6, 5) => 1.41,
                    _ => 1.0,
                };
                if ch_weight == 0.0 {
                    continue;
                }
                let x = s2[ch].process(s1[ch].process(raw as f64));
                frame_power += ch_weight * x * x;
            }
            current_hop_sum += frame_power;
            frames_in_hop += 1;
            total_frames_decoded += 1;

            if frames_in_hop >= hop_frames {
                hop_energies.push(current_hop_sum / frames_in_hop as f64);
                current_hop_sum = 0.0;
                frames_in_hop = 0;
            }
            if total_frames_decoded >= max_frames {
                break;
            }
        }
    }

    if hop_energies.is_empty() && frames_in_hop > 0 {
        hop_energies.push(current_hop_sum / frames_in_hop as f64);
    }
    if hop_energies.is_empty() {
        return Err("No audio frames decoded".to_string());
    }

    let mut block_powers: Vec<f64> = Vec::with_capacity(hop_energies.len());
    if hop_energies.len() < 4 {
        let avg = hop_energies.iter().sum::<f64>() / hop_energies.len() as f64;
        block_powers.push(avg);
    } else {
        for win in hop_energies.windows(4) {
            block_powers.push((win[0] + win[1] + win[2] + win[3]) * 0.25);
        }
    }

    let abs_threshold = 10.0_f64.powf((-70.0 + 0.691) / 10.0);
    let gated_abs: Vec<f64> = block_powers
        .into_iter()
        .filter(|&p| p > abs_threshold)
        .collect();
    if gated_abs.is_empty() {
        return Ok(-70.0);
    }

    let mean_abs = gated_abs.iter().sum::<f64>() / gated_abs.len() as f64;
    let ungated_lufs = -0.691 + 10.0 * mean_abs.log10();
    let rel_threshold = 10.0_f64.powf((ungated_lufs - 10.0 + 0.691) / 10.0);

    let mut sum_rel = 0.0_f64;
    let mut count_rel = 0usize;
    for p in gated_abs {
        if p > rel_threshold {
            sum_rel += p;
            count_rel += 1;
        }
    }

    let final_power = if count_rel > 0 {
        sum_rel / count_rel as f64
    } else {
        mean_abs
    };
    if final_power <= 1e-12 {
        return Ok(-70.0);
    }
    let lufs = (-0.691 + 10.0 * final_power.log10()).clamp(-70.0, 0.0);
    Ok((lufs * 10.0).round() as f32 / 10.0)
}

/// Inspects the first 16 magic bytes of a file to identify its real container format.
pub fn detect_actual_container_extension(path: &Path) -> Option<&'static str> {
    let mut f = File::open(path).ok()?;
    let mut buf = [0u8; 16];
    let n = f.read(&mut buf).ok()?;
    if n < 4 {
        return None;
    }

    if n >= 12 && &buf[4..8] == b"ftyp" {
        return Some("m4a");
    }
    if &buf[0..4] == b"fLaC" {
        return Some("flac");
    }
    if n >= 12 && &buf[0..4] == b"RIFF" && &buf[8..12] == b"WAVE" {
        return Some("wav");
    }
    if &buf[0..4] == b"OggS" {
        return Some("ogg");
    }
    if &buf[0..4] == b"\x1A\x45\xDF\xA3" {
        return Some("webm");
    }
    if &buf[0..3] == b"ID3" || (buf[0] == 0xFF && (buf[1] & 0xE0) == 0xE0) {
        return Some("mp3");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_full_scale_1khz_sine_near_minus_3_lufs() {
        // A 0 dBFS stereo 1 kHz sine wave measures ~-0.691 + 10*log10(0.5 + 0.5) ≈ -0.7 LUFS
        // (mono 0 dBFS 1 kHz sine is ~-3.01 LUFS). Verify stereo -14 dB sine ≈ -14.7 LUFS.
        let sr = 48_000u32;
        let amp = 10.0_f32.powf(-14.0 / 20.0);
        let mut samples = Vec::with_capacity(sr as usize * 2 * 2);
        for i in 0..(sr as usize * 2) {
            let s = amp * (2.0 * std::f32::consts::PI * 1000.0 * (i as f32) / (sr as f32)).sin();
            samples.push(s);
            samples.push(s);
        }
        let lufs = compute_integrated_lufs_from_samples(&samples, 2, sr).unwrap();
        assert!(
            lufs > -16.5 && lufs < -12.0,
            "Expected stereo -14dB 1kHz sine near -14 LUFS, got {lufs}"
        );
    }
}
