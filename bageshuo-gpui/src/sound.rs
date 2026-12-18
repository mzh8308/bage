//! 交互提示音：复刻原版 WebAudio 正弦滑音（开始上扬 620→820Hz，结束下沉 520→390Hz）。
//!
//! 音频在首次播放时于内存中合成为 44.1kHz PCM16 单声道 WAV（约 10KB），
//! Windows 下通过 `PlaySoundW(SND_MEMORY | SND_ASYNC | SND_NODEFAULT)` 异步播放，
//! 零磁盘 I/O、零额外依赖、不阻塞 UI 与音频采集线程。

use std::f64::consts::PI;
use std::sync::OnceLock;

const SAMPLE_RATE: u32 = 44_100;
const DURATION_SECS: f64 = 0.12;
const SWEEP_SECS: f64 = 0.09;
const ATTACK_SECS: f64 = 0.012;
const DECAY_END_SECS: f64 = 0.11;
const PEAK_GAIN: f64 = 0.18;
const FLOOR_GAIN: f64 = 1e-4;

static START_WAV: OnceLock<Vec<u8>> = OnceLock::new();
static STOP_WAV: OnceLock<Vec<u8>> = OnceLock::new();

/// 播放「开始录音」提示音（620Hz → 820Hz 轻快上扬滑音）。
pub fn play_start() {
    let wav = START_WAV.get_or_init(|| synthesize_chirp_wav(620.0, 820.0));
    play_wav_async(wav);
}

/// 播放「结束录音」提示音（520Hz → 390Hz 柔和下沉滑音）。
pub fn play_stop() {
    let wav = STOP_WAV.get_or_init(|| synthesize_chirp_wav(520.0, 390.0));
    play_wav_async(wav);
}

#[cfg(windows)]
fn play_wav_async(wav: &'static [u8]) {
    use windows::core::PCWSTR;
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    unsafe {
        let _ = PlaySoundW(
            PCWSTR::from_raw(wav.as_ptr() as *const u16),
            None,
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

#[cfg(not(windows))]
fn play_wav_async(_wav: &'static [u8]) {}

/// 按原版指数频率滑音 + 指数包络合成内存 WAV（44 字节头 + PCM16LE 单声道）。
fn synthesize_chirp_wav(f_start: f64, f_end: f64) -> Vec<u8> {
    let num_samples = (SAMPLE_RATE as f64 * DURATION_SECS).round() as usize;
    let data_bytes = (num_samples * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);

    // RIFF / WAVE header
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());

    let mut phase = 0.0f64;
    let freq_ratio = f_end / f_start;
    let attack_ratio = PEAK_GAIN / FLOOR_GAIN;
    let decay_ratio = FLOOR_GAIN / PEAK_GAIN;
    let decay_span = DECAY_END_SECS - ATTACK_SECS;

    for i in 0..num_samples {
        let t = i as f64 / SAMPLE_RATE as f64;
        let freq = if t <= SWEEP_SECS {
            f_start * freq_ratio.powf(t / SWEEP_SECS)
        } else {
            f_end
        };
        let gain = if t < ATTACK_SECS {
            FLOOR_GAIN * attack_ratio.powf(t / ATTACK_SECS)
        } else if t <= DECAY_END_SECS {
            PEAK_GAIN * decay_ratio.powf((t - ATTACK_SECS) / decay_span)
        } else {
            0.0
        };
        let sample = (phase.sin() * gain * i16::MAX as f64)
            .clamp(i16::MIN as f64, i16::MAX as f64) as i16;
        wav.extend_from_slice(&sample.to_le_bytes());
        phase += 2.0 * PI * freq / SAMPLE_RATE as f64;
    }

    wav
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chirp_wav_has_valid_header_and_nonzero_audio() {
        let wav = synthesize_chirp_wav(620.0, 820.0);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[36..40], b"data");
        let peak = wav[44..]
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]).abs())
            .max()
            .unwrap_or(0);
        assert!(peak > 1000, "peak too quiet: {peak}");
    }
}
