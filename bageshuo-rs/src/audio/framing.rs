//! 音频分帧与重采样（纯逻辑，不依赖设备，可单测）。
//!
//! 协议要求：PCM16LE、单声道、16000Hz、每帧 160ms（5120 字节），
//! 见 [`crate::protocol::ws`]。

use crate::error::{BsError, Result};
use crate::protocol::ws::{AUDIO_FRAME_BYTES, FRAME_DURATION_MS, SAMPLE_RATE_HZ};

/// 每帧样本数：16000 × 0.16 = 2560。
pub const FRAME_SAMPLES: usize = (SAMPLE_RATE_HZ as usize * FRAME_DURATION_MS as usize) / 1000;

/// 待发送缓冲上限（1 秒），防止消费端阻塞时无限增长。
const MAX_PENDING_SAMPLES: usize = SAMPLE_RATE_HZ as usize;

/// 把任意长度的单声道 16kHz PCM 累积成 5120 字节的整帧。
#[derive(Debug, Default)]
pub struct AudioFramer {
    pending: Vec<i16>,
}

impl AudioFramer {
    pub fn new() -> Self {
        Self {
            pending: Vec::with_capacity(FRAME_SAMPLES * 2),
        }
    }

    /// 追加样本，返回本次凑满的整帧（PCM16LE 小端字节）。
    pub fn push(&mut self, samples: &[i16]) -> Vec<Vec<u8>> {
        if samples.is_empty() {
            return Vec::new();
        }
        self.pending.extend_from_slice(samples);
        if self.pending.len() > MAX_PENDING_SAMPLES {
            let drop_count = self.pending.len() - MAX_PENDING_SAMPLES;
            self.pending.drain(..drop_count);
        }
        let mut frames = Vec::new();
        while self.pending.len() >= FRAME_SAMPLES {
            frames.push(samples_to_pcm16le(&self.pending[..FRAME_SAMPLES]));
            self.pending.drain(..FRAME_SAMPLES);
        }
        frames
    }

    /// 收尾：把不足一帧的残留也编码发出（结束说话时调用）。
    pub fn flush(&mut self) -> Option<Vec<u8>> {
        if self.pending.is_empty() {
            return None;
        }
        if self.pending.len() > FRAME_SAMPLES {
            self.pending.truncate(FRAME_SAMPLES);
        }
        let chunk = std::mem::take(&mut self.pending);
        Some(samples_to_pcm16le(&chunk))
    }

    pub fn pending_samples(&self) -> usize {
        self.pending.len()
    }
}

/// i16 样本 → PCM16LE 字节。
pub fn samples_to_pcm16le(samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    debug_assert!(out.len() <= AUDIO_FRAME_BYTES);
    out
}

/// 二阶低通滤波器（RBJ Butterworth），用于降采样前的抗混叠。
#[derive(Debug, Clone)]
struct LowPass {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl LowPass {
    fn new(cutoff_hz: f64, sample_rate_hz: f64) -> Self {
        let w0 = 2.0 * std::f64::consts::PI * cutoff_hz / sample_rate_hz;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 - cos_w0) / 2.0 / a0) as f32,
            b1: ((1.0 - cos_w0) / a0) as f32,
            b2: ((1.0 - cos_w0) / 2.0 / a0) as f32,
            a1: (-2.0 * cos_w0 / a0) as f32,
            a2: ((1.0 - alpha) / a0) as f32,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// 任意采样率之间的线性插值重采样（单声道 f32）。
///
/// 设备采样率不一定是 16k 的整数倍（如 44100），因此不能只靠整数倍抽取。
/// 降采样时先经二阶低通（截止为输出奈奎斯特的 80%），避免高频混叠到语音带内。
#[derive(Debug, Clone)]
pub struct LinearResampler {
    from_rate: u32,
    to_rate: u32,
    step: f64,
    pos: f64,
    low_pass: Option<LowPass>,
}

impl LinearResampler {
    pub fn new(from_rate: u32, to_rate: u32) -> Result<Self> {
        if from_rate == 0 || to_rate == 0 {
            return Err(BsError::Audio("采样率必须 > 0".into()));
        }
        let step = from_rate as f64 / to_rate as f64;
        let low_pass = if from_rate > to_rate {
            let cutoff = 0.4 * to_rate as f64;
            Some(LowPass::new(cutoff, from_rate as f64))
        } else {
            None
        };
        Ok(Self {
            from_rate,
            to_rate,
            step,
            pos: 0.0,
            low_pass,
        })
    }

    pub fn from_rate(&self) -> u32 {
        self.from_rate
    }

    pub fn to_rate(&self) -> u32 {
        self.to_rate
    }

    /// 恒定比率时（16k 输入不重采样）快速返回克隆，避免无谓损耗。
    pub fn is_identity(&self) -> bool {
        self.from_rate == self.to_rate
    }

    /// 处理一段输入，返回重采样后的输出。
    pub fn process(&mut self, input: &[f32]) -> Vec<f32> {
        let mut out = Vec::new();
        self.process_into(input, &mut out);
        out
    }

    /// 处理一段输入，把结果追加进 `out`（复用调用方缓冲，避免回调里反复分配）。
    pub fn process_into(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if input.is_empty() {
            return;
        }
        if self.is_identity() {
            out.extend_from_slice(input);
            return;
        }
        out.reserve((input.len() as f64 / self.step).ceil() as usize + 1);
        let len = input.len();
        if let Some(lp) = self.low_pass.as_mut() {
            // 降采样：先过滤再抽取。插值需要相邻样本，过滤后的副本只在此分支使用。
            let mut filtered = Vec::with_capacity(len);
            for &sample in input {
                filtered.push(lp.process(sample));
            }
            while self.pos < len as f64 {
                let idx = self.pos.floor() as usize;
                let frac = (self.pos - idx as f64) as f32;
                let s0 = filtered[idx];
                let s1 = if idx + 1 < len { filtered[idx + 1] } else { s0 };
                out.push(s0 + (s1 - s0) * frac);
                self.pos += self.step;
            }
        } else {
            while self.pos < len as f64 {
                if self.pos < 0.0 {
                    self.pos += self.step;
                    continue;
                }
                let idx = self.pos.floor() as usize;
                let frac = (self.pos - idx as f64) as f32;
                let s0 = input[idx];
                let s1 = if idx + 1 < len { input[idx + 1] } else { s0 };
                out.push(s0 + (s1 - s0) * frac);
                self.pos += self.step;
            }
        }
        self.pos -= len as f64;
    }

    /// 交错多声道 → 单声道平均值。
    pub fn downmix_f32(input: &[f32], channels: usize) -> Vec<f32> {
        let mut out = Vec::new();
        Self::downmix_into(input, channels, &mut out);
        out
    }

    /// 交错多声道 → 单声道平均值，写入调用方复用的 `out`。
    pub fn downmix_into(input: &[f32], channels: usize, out: &mut Vec<f32>) {
        if channels <= 1 {
            out.extend_from_slice(input);
            return;
        }
        let frames = input.len() / channels;
        out.reserve(frames);
        for frame in 0..frames {
            let base = frame * channels;
            let mut sum = 0.0f32;
            for ch in 0..channels {
                sum += input[base + ch];
            }
            out.push(sum / channels as f32);
        }
    }
}

/// f32 [-1,1] → i16，做饱和裁剪防溢出。
pub fn f32_to_i16(samples: &[f32]) -> Vec<i16> {
    let mut out = Vec::with_capacity(samples.len());
    f32_to_i16_into(samples, &mut out);
    out
}

/// f32 → i16，写入调用方复用的 `out`。
pub fn f32_to_i16_into(samples: &[f32], out: &mut Vec<i16>) {
    out.reserve(samples.len());
    for s in samples {
        let clamped = if s.is_finite() {
            s.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        out.push((clamped * i16::MAX as f32) as i16);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framer_emits_full_frames_only() {
        let mut framer = AudioFramer::new();
        assert!(framer.push(&vec![0i16; FRAME_SAMPLES - 1]).is_empty());
        assert_eq!(framer.pending_samples(), FRAME_SAMPLES - 1);
        let frames = framer.push(&[0i16; 1]);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].len(), AUDIO_FRAME_BYTES);
        assert_eq!(framer.pending_samples(), 0);
    }

    #[test]
    fn framer_multiple_frames_and_flush() {
        let mut framer = AudioFramer::new();
        let frames = framer.push(&vec![0i16; FRAME_SAMPLES * 2 + 100]);
        assert_eq!(frames.len(), 2);
        assert_eq!(framer.pending_samples(), 100);
        let tail = framer.flush().expect("tail");
        assert_eq!(tail.len(), 200);
        assert!(framer.flush().is_none());
    }

    #[test]
    fn framer_caps_pending_buffer() {
        let mut framer = AudioFramer::new();
        framer.push(&vec![0i16; MAX_PENDING_SAMPLES + 5_000]);
        assert!(framer.pending_samples() <= MAX_PENDING_SAMPLES);
    }

    #[test]
    fn pcm16le_is_little_endian() {
        assert_eq!(samples_to_pcm16le(&[1, -1]), vec![0x01, 0x00, 0xFF, 0xFF]);
    }

    #[test]
    fn resampler_48k_to_16k_third_length() {
        let mut r = LinearResampler::new(48_000, 16_000).expect("resampler");
        let out = r.process(&vec![0.0f32; 4_800]);
        assert_eq!(out.len(), 1_600);
    }

    #[test]
    fn resampler_44k1_to_16k_approximate_length() {
        let mut r = LinearResampler::new(44_100, 16_000).expect("resampler");
        let out = r.process(&vec![0.0f32; 44_100]);
        let expected = 16_000;
        assert!(
            (out.len() as i64 - expected as i64).abs() <= 2,
            "实际 {}",
            out.len()
        );
    }

    #[test]
    fn resampler_identity_is_passthrough() {
        let mut r = LinearResampler::new(16_000, 16_000).expect("resampler");
        let input = vec![0.1f32, -0.2];
        assert_eq!(r.process(&input), input);
    }

    #[test]
    fn resampler_rejects_zero_rate() {
        assert!(LinearResampler::new(0, 16_000).is_err());
        assert!(LinearResampler::new(16_000, 0).is_err());
    }

    #[test]
    fn resampler_downsampling_attenuates_aliasing_tone() {
        // 48k 输入的 12kHz 正弦在 16k 输出中会混叠到 4kHz，低通应显著衰减它。
        let input: Vec<f32> = (0..48_000)
            .map(|i| (2.0 * std::f32::consts::PI * 12_000.0 * i as f32 / 48_000.0).sin())
            .collect();
        let mut r = LinearResampler::new(48_000, 16_000).expect("resampler");
        let out = r.process(&input);
        // 跳过滤波器起振段
        let tail = &out[200..];
        let rms = (tail.iter().map(|s| s * s).sum::<f32>() / tail.len() as f32).sqrt();
        assert!(rms < 0.35, "混叠抑制不足，rms={}", rms);
    }

    #[test]
    fn resampler_downsampling_keeps_voice_band_tone() {
        let input: Vec<f32> = (0..48_000)
            .map(|i| (2.0 * std::f32::consts::PI * 1_000.0 * i as f32 / 48_000.0).sin())
            .collect();
        let mut r = LinearResampler::new(48_000, 16_000).expect("resampler");
        let out = r.process(&input);
        let tail = &out[200..];
        let rms = (tail.iter().map(|s| s * s).sum::<f32>() / tail.len() as f32).sqrt();
        assert!(rms > 0.6, "语音带信号被过度衰减，rms={}", rms);
    }

    #[test]
    fn process_into_reuses_buffer() {
        let mut r = LinearResampler::new(16_000, 16_000).expect("resampler");
        let mut out = Vec::new();
        r.process_into(&[0.1, 0.2], &mut out);
        assert_eq!(out, vec![0.1, 0.2]);
    }

    #[test]
    fn downmix_averages_channels() {
        let out = LinearResampler::downmix_f32(&[1.0, 3.0, 2.0, 4.0], 2);
        assert_eq!(out, vec![2.0, 3.0]);
    }

    #[test]
    fn f32_to_i16_clamps_and_ignores_nan() {
        let out = f32_to_i16(&[2.0, -2.0, f32::NAN]);
        assert_eq!(out, vec![i16::MAX, -i16::MAX, 0]);
    }
}
