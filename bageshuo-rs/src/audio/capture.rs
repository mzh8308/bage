//! 麦克风采集（cpal）：设备 → 交错样本 → 单声道 → 16kHz → 1280 字节帧。
//!
//! 采集线程独占 `cpal::Stream`（该类型在部分平台非 `Send`），
//! 通过 [`CaptureMessage`] 把整帧或错误交给上层。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::Sample;
use tokio::sync::mpsc::UnboundedSender;

use super::framing::{f32_to_i16_into, AudioFramer, LinearResampler};
use crate::error::{BsError, Result};
use crate::protocol::ws::SAMPLE_RATE_HZ;

/// 采集线程 → 上层消息。
#[derive(Debug, Clone)]
pub enum CaptureMessage {
    /// 采集已启动（设备名 / 采样率 / 声道数）。
    Started {
        device: String,
        sample_rate: u32,
        channels: u16,
    },
    /// 一帧 PCM16LE 单声道 16kHz（≤ 1280 字节）。
    Frame(Vec<u8>),
    /// 采集过程中出错（设备拔出、格式不支持等）。
    Error(String),
}

/// 采集参数。
#[derive(Debug, Clone)]
pub struct CaptureOptions {
    /// 设备名子串匹配；`None` 用系统默认输入设备。
    pub device_name: Option<String>,
    /// 输出采样率（协议固定 16000）。
    pub target_rate: u32,
    /// 输入增益系数（耳语模式取 0.5，正常为 1.0）。
    pub gain: f32,
    /// 自测用：从 PCM16LE/16kHz/单声道文件读帧，代替麦克风采集。
    pub pcm_file: Option<std::path::PathBuf>,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            device_name: None,
            target_rate: SAMPLE_RATE_HZ,
            gain: 1.0,
            pcm_file: None,
        }
    }
}

/// 按增益缩放样本（防御性忽略非正/非有限增益）。
fn apply_gain(samples: &mut [f32], gain: f32) {
    if !gain.is_finite() || gain <= 0.0 || (gain - 1.0).abs() < f32::EPSILON {
        return;
    }
    for sample in samples.iter_mut() {
        *sample *= gain;
    }
}

/// 采集控制器：`stop()` 停止并回收线程；`Drop` 自动停止。
#[derive(Debug)]
pub struct CaptureController {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl CaptureController {
    /// 请求停止采集。
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }

    pub fn is_running(&self) -> bool {
        self.handle.is_some() && !self.stop.load(Ordering::SeqCst)
    }
}

impl Drop for CaptureController {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 在独立线程启动采集。错误通过 [`CaptureMessage::Error`] 回传。
pub fn spawn(
    options: CaptureOptions,
    tx: UnboundedSender<CaptureMessage>,
) -> Result<CaptureController> {
    if options.target_rate != SAMPLE_RATE_HZ {
        return Err(BsError::Audio(format!(
            "协议固定 {}Hz，不支持 {}",
            SAMPLE_RATE_HZ, options.target_rate
        )));
    }
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let err_tx = tx.clone();
    let handle = std::thread::Builder::new()
        .name("bageshuo-capture".into())
        .spawn(move || {
            if let Err(err) = run_capture(options, tx, thread_stop) {
                let _ = err_tx.send(CaptureMessage::Error(err.to_string()));
            }
        })
        .map_err(|e| BsError::Audio(format!("采集线程创建失败: {}", e)))?;
    Ok(CaptureController {
        stop,
        handle: Some(handle),
    })
}

fn run_capture(
    options: CaptureOptions,
    tx: UnboundedSender<CaptureMessage>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    if let Some(path) = options.pcm_file.clone() {
        return run_pcm_file(&path, tx, stop);
    }
    let host = cpal::default_host();
    let device = match &options.device_name {
        Some(wanted) => pick_device(&host, wanted)?,
        None => host
            .default_input_device()
            .ok_or_else(|| BsError::Audio("系统没有可用的输入设备".into()))?,
    };
    let device_name = device.name().unwrap_or_else(|_| "<unknown>".into());
    let supported = device
        .default_input_config()
        .map_err(|e| BsError::Audio(format!("读取默认输入配置失败: {}", e)))?;
    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.config();
    let resampler = LinearResampler::new(config.sample_rate.0, options.target_rate)?;

    let _ = tx.send(CaptureMessage::Started {
        device: device_name,
        sample_rate: config.sample_rate.0,
        channels: config.channels,
    });

    let framer = Arc::new(Mutex::new(AudioFramer::new()));
    let stream = build_stream(
        &device,
        &config,
        sample_format,
        resampler,
        options.gain,
        Arc::clone(&framer),
        tx.clone(),
    )?;
    stream
        .play()
        .map_err(|e| BsError::Audio(format!("启动采集失败: {}", e)))?;

    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(stream);
    // 停止采集时把不足一帧的尾音也发出去（最多 159ms），避免最后几个字被截断。
    if let Ok(mut framer) = framer.lock() {
        if let Some(tail) = framer.flush() {
            let _ = tx.send(CaptureMessage::Frame(tail));
        }
    }
    Ok(())
}

/// 自测输入：按真实节奏（40ms/帧）播放 PCM 文件，文件结束即返回（上层据此收尾）。
fn run_pcm_file(
    path: &std::path::Path,
    tx: UnboundedSender<CaptureMessage>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    let data = std::fs::read(path)
        .map_err(|e| BsError::Audio(format!("读取 PCM 文件失败 {}: {}", path.display(), e)))?;
    if data.is_empty() {
        return Err(BsError::Audio("PCM 文件为空".into()));
    }
    let _ = tx.send(CaptureMessage::Started {
        device: format!("PCM 文件 {}", path.display()),
        sample_rate: SAMPLE_RATE_HZ,
        channels: 1,
    });
    let frame_bytes = crate::protocol::ws::AUDIO_FRAME_BYTES;
    let frame_ms = crate::protocol::ws::FRAME_DURATION_MS as u64;
    for chunk in data.chunks(frame_bytes) {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if tx.send(CaptureMessage::Frame(chunk.to_vec())).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_millis(frame_ms));
    }
    Ok(())
}

fn pick_device(host: &cpal::Host, wanted: &str) -> Result<cpal::Device> {
    let wanted_lower = wanted.to_lowercase();
    let devices = host
        .input_devices()
        .map_err(|e| BsError::Audio(format!("枚举输入设备失败: {}", e)))?;
    for device in devices {
        if let Ok(name) = device.name() {
            if name.to_lowercase().contains(&wanted_lower) {
                return Ok(device);
            }
        }
    }
    Err(BsError::Audio(format!(
        "未找到名称包含「{}」的输入设备",
        wanted
    )))
}

fn build_stream(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    sample_format: cpal::SampleFormat,
    resampler: LinearResampler,
    gain: f32,
    framer: Arc<Mutex<AudioFramer>>,
    tx: UnboundedSender<CaptureMessage>,
) -> Result<cpal::Stream> {
    match sample_format {
        cpal::SampleFormat::F32 => build_typed::<f32>(device, config, resampler, gain, framer, tx),
        cpal::SampleFormat::I16 => build_typed::<i16>(device, config, resampler, gain, framer, tx),
        cpal::SampleFormat::U16 => build_typed::<u16>(device, config, resampler, gain, framer, tx),
        other => Err(BsError::Audio(format!("不支持的采样格式: {:?}", other))),
    }
}

fn build_typed<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    resampler: LinearResampler,
    gain: f32,
    framer: Arc<Mutex<AudioFramer>>,
    tx: UnboundedSender<CaptureMessage>,
) -> Result<cpal::Stream>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let channels = config.channels as usize;
    let mut resampler = resampler;
    let mut scratch: Vec<f32> = Vec::new();
    let mut mono: Vec<f32> = Vec::new();
    let mut resampled: Vec<f32> = Vec::new();
    let mut pcm: Vec<i16> = Vec::new();
    let err_tx = tx.clone();

    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                scratch.clear();
                scratch.extend(data.iter().map(|s| f32::from_sample(*s)));
                mono.clear();
                LinearResampler::downmix_into(&scratch, channels, &mut mono);
                resampled.clear();
                resampler.process_into(&mono, &mut resampled);
                apply_gain(&mut resampled, gain);
                pcm.clear();
                f32_to_i16_into(&resampled, &mut pcm);
                let frames = match framer.lock() {
                    Ok(mut framer) => framer.push(&pcm),
                    Err(_) => return,
                };
                for frame in frames {
                    if tx.send(CaptureMessage::Frame(frame)).is_err() {
                        return;
                    }
                }
            },
            move |err| {
                let _ = err_tx.send(CaptureMessage::Error(format!("音频流错误: {}", err)));
            },
            None,
        )
        .map_err(|e| BsError::Audio(format!("构建输入流失败: {}", e)))
}

/// 设备列表（供设置页使用）。
pub fn list_input_devices() -> Result<Vec<String>> {
    let host = cpal::default_host();
    let devices = host
        .input_devices()
        .map_err(|e| BsError::Audio(format!("枚举输入设备失败: {}", e)))?;
    Ok(devices.filter_map(|d| d.name().ok()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_protocol_rate() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let opts = CaptureOptions {
            device_name: None,
            target_rate: 44_100,
            gain: 1.0,
            pcm_file: None,
        };
        assert!(spawn(opts, tx).is_err());
    }

    #[test]
    fn apply_gain_scales_and_ignores_invalid() {
        let mut samples = [0.4_f32, -0.8, 1.0];
        apply_gain(&mut samples, 0.5);
        assert!((samples[0] - 0.2).abs() < 1e-6);
        assert!((samples[1] + 0.4).abs() < 1e-6);
        assert!((samples[2] - 0.5).abs() < 1e-6);
        let mut untouched = [0.4_f32];
        apply_gain(&mut untouched, f32::NAN);
        assert_eq!(untouched[0], 0.4);
    }

    #[test]
    fn default_options_use_protocol_rate() {
        assert_eq!(CaptureOptions::default().target_rate, SAMPLE_RATE_HZ);
    }

    #[test]
    fn stop_flag_transitions() {
        let stop = Arc::new(AtomicBool::new(false));
        let mut controller = CaptureController {
            stop: Arc::clone(&stop),
            handle: None,
        };
        assert!(!controller.is_running());
        controller.stop();
        assert!(stop.load(Ordering::SeqCst));
    }
}
