//! 音频模块：采集参数、重采样、分帧与 cpal 采集。
//!
//! - [`framing`]：纯逻辑（任意采样率线性重采样、5120 字节分帧），可单测；
//! - [`capture`]：cpal 采集线程，输出协议要求的 PCM16LE 16kHz 单声道帧。

pub mod capture;
pub mod framing;

use crate::error::{BsError, Result};

/// 校验过的音频参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioConfig {
    pub channels: u16,
    pub input_rate: u32,
    pub output_rate: u32,
    pub frame_ms: u32,
}

impl AudioConfig {
    /// 原程序口径：48kHz / 4ch 采集 → 16kHz mono，每 160ms 一帧。
    pub fn original() -> Self {
        Self {
            channels: 4,
            input_rate: 48_000,
            output_rate: 16_000,
            frame_ms: 160,
        }
    }

    /// 防御性校验：参数必须在合理范围，且只支持整数倍降采样。
    pub fn validate(&self) -> Result<()> {
        if self.channels == 0 || self.channels > 32 {
            return Err(BsError::Audio("声道数应在 1..=32".into()));
        }
        if self.input_rate == 0 || self.output_rate == 0 {
            return Err(BsError::Audio("采样率必须 > 0".into()));
        }
        if self.input_rate < self.output_rate {
            return Err(BsError::Audio("输入采样率不能低于输出采样率".into()));
        }
        if self.input_rate % self.output_rate != 0 {
            return Err(BsError::Audio("仅支持整数倍降采样".into()));
        }
        if !(10..=1000).contains(&self.frame_ms) {
            return Err(BsError::Audio("帧时长应在 10..=1000ms".into()));
        }
        Ok(())
    }

    /// 每帧输出样本数（output_rate × frame_ms / 1000）。
    pub fn samples_per_frame(&self) -> Result<usize> {
        self.validate()?;
        Ok((self.output_rate as usize * self.frame_ms as usize) / 1000)
    }
}

/// 将交错多声道 PCM16 降混为单声道，并做整数倍抽取降采样。
/// 仅当 input_rate 是 output_rate 的整数倍时精确，否则返回错误。
pub fn downmix_to_mono_16k(
    interleaved: &[i16],
    channels: usize,
    input_rate: u32,
    output_rate: u32,
) -> Result<Vec<i16>> {
    if channels == 0 {
        return Err(BsError::Audio("声道数不能为 0".into()));
    }
    if input_rate == 0 || output_rate == 0 {
        return Err(BsError::Audio("采样率不能为 0".into()));
    }
    if input_rate < output_rate {
        return Err(BsError::Audio("输入采样率不能低于输出采样率".into()));
    }
    if input_rate % output_rate != 0 {
        return Err(BsError::Audio(
            "仅支持整数倍降采样，请改用线性重采样".into(),
        ));
    }
    if interleaved.len() % channels != 0 {
        return Err(BsError::Audio("PCM 数据长度不是声道数的整数倍".into()));
    }
    let factor = (input_rate / output_rate) as usize;
    let frames = interleaved.len() / channels;
    let out_frames = frames / factor;
    let mut mono = Vec::with_capacity(out_frames);
    for out_i in 0..out_frames {
        let base = (out_i * factor) * channels;
        let mut sum: i64 = 0;
        for ch in 0..channels {
            sum += interleaved[base + ch] as i64;
        }
        mono.push((sum / channels as i64) as i16);
    }
    Ok(mono)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_config_valid() {
        let c = AudioConfig::original();
        assert!(c.validate().is_ok());
        assert_eq!(c.samples_per_frame().expect("spf"), 2560); // 16k*160ms
    }

    #[test]
    fn downmix_48k_4ch_to_16k_mono() {
        // 3 帧 48k/4ch，每 3 帧抽 1 → 1 帧输出
        let data = [1000, 2000, 3000, 4000, 10, 20, 30, 40, 7, 8, 9, 10];
        let out = downmix_to_mono_16k(&data, 4, 48000, 16000).expect("downmix");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0], 2500); // (1000+2000+3000+4000)/4
    }

    #[test]
    fn rejects_non_integer_ratio() {
        let data = [1i16; 100];
        assert!(downmix_to_mono_16k(&data, 1, 44100, 16000).is_err());
    }

    #[test]
    fn rejects_bad_params() {
        let data = [1i16; 8];
        assert!(downmix_to_mono_16k(&data, 0, 48000, 16000).is_err());
        assert!(downmix_to_mono_16k(&data, 3, 48000, 16000).is_err()); // 8%3
        assert!(downmix_to_mono_16k(&data, 1, 8000, 16000).is_err()); // 升采样
    }

    #[test]
    fn config_validation_guards() {
        let mut c = AudioConfig::original();
        c.channels = 0;
        assert!(c.validate().is_err());
        c = AudioConfig::original();
        c.frame_ms = 5000;
        assert!(c.validate().is_err());
    }
}
