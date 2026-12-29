// SPDX-License-Identifier: GPL-3.0-only
//! Frame-aligned PCM16 gain ramps and click-free silence edges.

/// Applies a 10 ms gain ramp toward `target_gain`. When `valid_bytes < pcm.len()`,
/// the valid tail is faded out over 10 ms and the remainder is zeroed.
/// Returns the gain to use for the next buffer (`0` after a partial underrun).
pub fn apply_gain_and_fade(
    pcm: &mut [u8],
    channels: usize,
    sample_rate: u32,
    current_gain: f32,
    target_gain: f32,
    valid_bytes: usize,
) -> f32 {
    if channels == 0 || sample_rate == 0 {
        return current_gain;
    }
    let alignment = channels * 2;
    if pcm.len() % alignment != 0 {
        return current_gain;
    }
    let valid_bytes = valid_bytes.min(pcm.len());
    let valid_bytes = valid_bytes - (valid_bytes % alignment);
    let target = target_gain.clamp(0.0, 1.0);
    if valid_bytes < pcm.len() {
        pcm[valid_bytes..].fill(0);
    }
    let step = 1.0 / (sample_rate as f32 * 0.01).max(1.0);
    let fade_frames = (sample_rate as usize / 100).max(1);
    let frames = pcm.len() / alignment;
    let valid_frames = valid_bytes / alignment;
    let mut current = current_gain;
    for frame in 0..frames {
        current = if current < target {
            (current + step).min(target)
        } else {
            (current - step).max(target)
        };
        let mut frame_gain = current;
        if valid_bytes < pcm.len() && frame < valid_frames {
            let remain = (valid_frames - frame - 1) as f32 / fade_frames as f32;
            frame_gain *= remain.min(1.0);
        }
        for channel in 0..channels {
            let i = frame * alignment + channel * 2;
            let sample = i16::from_le_bytes([pcm[i], pcm[i + 1]]);
            let scaled = (sample as f32 * frame_gain).round() as i32;
            let out = scaled.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            let bytes = out.to_le_bytes();
            pcm[i] = bytes[0];
            pcm[i + 1] = bytes[1];
        }
    }
    if valid_bytes < pcm.len() {
        0.0
    } else {
        current
    }
}

/// Converts interleaved PCM16 little-endian samples to f32 in `-1.0..=1.0`.
/// Returns the number of samples written.
pub fn pcm16_to_f32(pcm: &[u8], out: &mut [f32]) -> usize {
    let samples = (pcm.len() / 2).min(out.len());
    for i in 0..samples {
        let sample = i16::from_le_bytes([pcm[i * 2], pcm[i * 2 + 1]]);
        out[i] = sample as f32 / 32768.0;
    }
    samples
}

/// Converts f32 samples in `-1.0..=1.0` to interleaved PCM16 little-endian.
/// Returns the number of samples written.
pub fn f32_to_pcm16(input: &[f32], out: &mut [u8]) -> usize {
    let samples = input.len().min(out.len() / 2);
    for i in 0..samples {
        let scaled = (input[i] * 32767.0).round() as i32;
        let sample = scaled.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        let bytes = sample.to_le_bytes();
        out[i * 2] = bytes[0];
        out[i * 2 + 1] = bytes[1];
    }
    samples
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stereo_const(frames: usize, sample: i16) -> Vec<u8> {
        let mut pcm = vec![0u8; frames * 4];
        let bytes = sample.to_le_bytes();
        for frame in 0..frames {
            for ch in 0..2 {
                let i = frame * 4 + ch * 2;
                pcm[i] = bytes[0];
                pcm[i + 1] = bytes[1];
            }
        }
        pcm
    }

    fn sample_at(buf: &[u8], frame: usize) -> i16 {
        i16::from_le_bytes([buf[frame * 4], buf[frame * 4 + 1]])
    }

    #[test]
    fn gain_ramp_reaches_target_over_10ms() {
        let rate = 48000u32;
        let frames = (rate as usize) / 100;
        let mut pcm = stereo_const(frames, 10000);
        let valid = pcm.len();
        let end = apply_gain_and_fade(&mut pcm, 2, rate, 0.0, 1.0, valid);
        assert!((end - 1.0).abs() < 1e-5);
        assert!(sample_at(&pcm, 0).abs() < 500);
        assert!(sample_at(&pcm, frames - 1) > 9500);
    }

    #[test]
    fn partial_underrun_fades_tail_and_zeros_rest() {
        let rate = 48000u32;
        let frames = 480usize;
        let valid_frames = 240usize;
        let mut pcm = stereo_const(frames, 12000);
        let end = apply_gain_and_fade(&mut pcm, 2, rate, 1.0, 1.0, valid_frames * 4);
        assert_eq!(end, 0.0);
        assert_eq!(sample_at(&pcm, frames - 1), 0);
        assert!(sample_at(&pcm, valid_frames - 1).abs() < sample_at(&pcm, 0).abs());
    }

    #[test]
    fn pcm16_float_roundtrip_near_full_scale() {
        let pcm = {
            let mut buf = [0u8; 4];
            buf[..2].copy_from_slice(&i16::MAX.to_le_bytes());
            buf[2..].copy_from_slice(&i16::MIN.to_le_bytes());
            buf
        };
        let mut floats = [0f32; 2];
        assert_eq!(pcm16_to_f32(&pcm, &mut floats), 2);
        assert!(floats[0] > 0.99);
        assert!(floats[1] < -0.99);
        let mut back = [0u8; 4];
        assert_eq!(f32_to_pcm16(&floats, &mut back), 2);
        let hi = i16::from_le_bytes([back[0], back[1]]);
        let lo = i16::from_le_bytes([back[2], back[3]]);
        assert!(hi > 32000);
        assert!(lo < -32000);
    }
}
