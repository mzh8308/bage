//! 网易实时语音内核：不跑本地模型，把 16 kHz 单声道音频推给网易的 WebSocket
//! 实时接口，收回 partial / final 文字。取票、签名与帧格式都在 `bageshuo_rs`。
//!
//! 引擎线程是同步的，`bageshuo_rs` 是 tokio 异步的：这里起一条常驻线程跑
//! current_thread 运行时，两边用通道通信。引擎线程上只有等终态会阻塞。
//!
//! 登录态：网关只认登录页写下的 `DICT_UT` / `DICT_SESS` / `DICT_LOGIN` Cookie，
//! 存在配置的 `login.cookies` 里。没有或失效时打开登录窗口（`bageshuo_login`），
//! 登录成功后落盘，下一次请求自然带上。

use std::time::Duration;

use super::Partial;

/// 等服务端 `utterance.ready` 的上限。
const READY_TIMEOUT: Duration = Duration::from_secs(15);
/// `utterance.end` 之后等终态的上限：识别之后润色还要走一次大模型。
const FINALIZE_TIMEOUT: Duration = Duration::from_secs(20);
/// 票据的 `maxAudioLeadMs` 报 0 时按这个值算；一次抓包样本是 3000。
const MAX_LEAD_MS: u64 = 3_000;
/// 音频领先实时量的余量：卡着上限发，网络抖一下就会超。
const LEAD_MARGIN_MS: u64 = 500;
/// 一帧 1280 字节是 40 ms 音频、640 个采样。
const FRAME_MS: u64 = 40;
const FRAME_SAMPLES: usize = 640;
/// 整段补传时一句最多带多长的音频，再长就切段（段尾找最安静处下刀）。
const PIECE_SAMPLES: usize = 20 * 16_000;
/// 切段时在段尾这么大的范围里找下刀点，避免切断字词。
const CUT_WINDOW: usize = 2 * 16_000;

pub(crate) use bageshuo_rs::api::client::TargetLanguage;
pub(crate) use service::{
    NeteaseStream, account_label, apply_punctuation_preferences, arm_mode, clear_mode, enabled,
    ensure_login, hot_words, hud_scale, large_hud, punctuation_to_space, remove_trailing_period,
    set_active_input_bluetooth, set_large_hud, set_punctuation_to_space,
    set_remove_trailing_period, set_smart_polish, set_target_language, set_whisper_mode,
    smart_polish, submit_correction, switch_account, take_last_generation, target_language,
    target_languages, transcribe_whole, whisper_active, whisper_mode,
};

/// 小声拾音（`whisperMode`）的客户端音频处理：连续一阶去直流 + 时间常数 AGC + 逐采样斜坡平滑。
///
/// 面向云端 ASR 声学模型优先保证线性无失真与频谱连续：
/// - 跨块连续 1-pole 高通去直流（~12.7 Hz），避免短块减均值挖掉人声基频或产生块边界跳变；
/// - 平滑系数按块时长 `dt` 归一化，10 ms 实时流回调与 40 ms 整段补传特性一致；
/// - 句间静音缓慢回落（1.5 s）保持字间连贯，轻声平滑抬升（200 ms），大声起音快速压住（25 ms）；
/// - 单帧线性峰值天花板（0.75）+ 块内逐采样线性斜坡插值，零削波、零拉链噪声；
/// - 实时流、整段补传与浮窗声波电平共用同一套增益曲线。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) struct QuietPickup {
    gain: f32,
    dc_x1: f32,
    dc_y1: f32,
}

impl Default for QuietPickup {
    fn default() -> Self {
        Self {
            gain: 1.0,
            dc_x1: 0.0,
            dc_y1: 0.0,
        }
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
impl QuietPickup {
    const SAMPLE_RATE: f32 = 16_000.0;
    /// 一阶去直流系数（16 kHz 下截止约 12.7 Hz）。
    const DC_POLE: f32 = 0.995;
    /// 目标 RMS（约 -23.7 dBFS），只把真正偏小的人声抬到清晰区，避免过度放大。
    const TARGET_RMS: f32 = 0.065;
    /// 纯设备静音底噪（约 -68 dBFS），低于此值不触发快降，避免字间抽风。
    const SILENCE_FLOOR: f32 = 0.0004;
    /// 轻声人声拐点（约 -55 dBFS），其间平滑过渡到完整 AGC。
    const SPEECH_KNEE: f32 = 0.0018;
    /// 正常音量过渡起点（约 -32 dBFS）：高于此值逐步把目标增益收回到 1x。
    const NORMAL_SPEECH_KNEE: f32 = 0.025;
    /// 正常说话音量阈值（约 -28 dBFS）：达到此音量即保持 1x 原音直通，不破坏音色与齿音。
    const NORMAL_SPEECH_FLOOR: f32 = 0.04;
    const MAX_GAIN: f32 = 12.0;
    /// 单帧线性峰值上限，保证不触发削波或非线性谐波失真。
    const PEAK_CEILING: f32 = 0.75;
    /// 轻声抬升时间常数（秒），放缓起音避免把句首擦音（如 sh）拉成塞擦瞬态（如 zh）。
    const TAU_UP_SEC: f32 = 0.260;
    /// 人声变大回落时间常数（秒），开口瞬间压住防过载。
    const TAU_DOWN_SPEECH_SEC: f32 = 0.025;
    /// 纯静音慢回落时间常数（秒），避免句间停顿把增益砸回 1x。
    const TAU_IDLE_DECAY_SEC: f32 = 1.500;

    fn next_gain(&mut self, block_len: usize, rms: f32, raw_peak: f32) -> (f32, f32) {
        let dt = block_len as f32 / Self::SAMPLE_RATE;
        let (target, tau) = if rms <= Self::SILENCE_FLOOR {
            (1.0, Self::TAU_IDLE_DECAY_SEC)
        } else {
            let target = if rms < Self::SPEECH_KNEE {
                let t = (rms - Self::SILENCE_FLOOR) / (Self::SPEECH_KNEE - Self::SILENCE_FLOOR);
                let full = (Self::TARGET_RMS / Self::SPEECH_KNEE).clamp(1.0, Self::MAX_GAIN);
                1.0 + (full - 1.0) * t
            } else if rms < Self::NORMAL_SPEECH_KNEE {
                (Self::TARGET_RMS / rms).clamp(1.0, Self::MAX_GAIN)
            } else if rms < Self::NORMAL_SPEECH_FLOOR {
                let t = (rms - Self::NORMAL_SPEECH_KNEE)
                    / (Self::NORMAL_SPEECH_FLOOR - Self::NORMAL_SPEECH_KNEE);
                let full = (Self::TARGET_RMS / rms).clamp(1.0, Self::MAX_GAIN);
                1.0 + (full - 1.0) * (1.0 - t)
            } else {
                1.0
            };
            let tau = if target > self.gain {
                Self::TAU_UP_SEC
            } else {
                Self::TAU_DOWN_SPEECH_SEC
            };
            (target, tau)
        };
        let alpha = 1.0 - (-dt / tau).exp();
        let prev_gain = self.gain;
        let mut new_gain = prev_gain + (target - prev_gain) * alpha;
        if raw_peak > 1e-6 {
            let safe_gain = (Self::PEAK_CEILING / raw_peak).max(1.0);
            if new_gain > safe_gain {
                new_gain = safe_gain;
            }
        }
        new_gain = new_gain.clamp(1.0, Self::MAX_GAIN);
        self.gain = new_gain;
        (prev_gain, new_gain)
    }

    pub(crate) fn process(&mut self, samples: &mut [f32]) {
        for block in samples.chunks_mut(FRAME_SAMPLES) {
            if block.is_empty() {
                continue;
            }
            let mut x1 = self.dc_x1;
            let mut y1 = self.dc_y1;
            let mut energy = 0.0_f32;
            let mut raw_peak = 0.0_f32;
            for sample in block.iter_mut() {
                let x = *sample;
                let y = x - x1 + Self::DC_POLE * y1;
                x1 = x;
                y1 = y;
                *sample = y;
                energy += y * y;
                raw_peak = raw_peak.max(y.abs());
            }
            self.dc_x1 = x1;
            self.dc_y1 = y1;

            let rms = (energy / block.len() as f32).sqrt();
            let (prev_gain, new_gain) = self.next_gain(block.len(), rms, raw_peak);
            let inv_len = 1.0 / block.len() as f32;
            for (idx, sample) in block.iter_mut().enumerate() {
                let t = (idx + 1) as f32 * inv_len;
                let g = prev_gain + (new_gain - prev_gain) * t;
                *sample = (*sample * g).clamp(-1.0, 1.0);
            }
        }
    }

    /// 零堆分配计算经小声拾音增益后的 `(average_rms, peak)`，供听写浮窗声波显示。
    pub(crate) fn meter(&mut self, samples: &[f32]) -> Option<(f32, f32)> {
        if samples.is_empty() {
            return None;
        }
        let mut sum_of_squares = 0.0_f32;
        let mut peak = 0.0_f32;
        for block in samples.chunks(FRAME_SAMPLES) {
            if block.is_empty() {
                continue;
            }
            let x1_start = self.dc_x1;
            let y1_start = self.dc_y1;
            let mut x1 = x1_start;
            let mut y1 = y1_start;
            let mut energy = 0.0_f32;
            let mut raw_peak = 0.0_f32;
            for &x in block {
                let y = x - x1 + Self::DC_POLE * y1;
                x1 = x;
                y1 = y;
                energy += y * y;
                raw_peak = raw_peak.max(y.abs());
            }
            self.dc_x1 = x1;
            self.dc_y1 = y1;

            let rms = (energy / block.len() as f32).sqrt();
            let (prev_gain, new_gain) = self.next_gain(block.len(), rms, raw_peak);
            let inv_len = 1.0 / block.len() as f32;
            let mut x1 = x1_start;
            let mut y1 = y1_start;
            for (idx, &x) in block.iter().enumerate() {
                let y = x - x1 + Self::DC_POLE * y1;
                x1 = x;
                y1 = y;
                let t = (idx + 1) as f32 * inv_len;
                let g = prev_gain + (new_gain - prev_gain) * t;
                let boosted = (y * g).clamp(-1.0, 1.0);
                sum_of_squares += boosted * boosted;
                peak = peak.max(boosted.abs());
            }
        }
        Some(((sum_of_squares / samples.len() as f32).sqrt(), peak))
    }
}

/// 网易实时语音单次请求的模式。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Polish,
    Translate {
        target_language: String,
    },
    Ask {
        selected_text: Option<String>,
    },
}

/// 一条网易云端热词（`/api/v1/hot-words` 返回项）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HotWord {
    pub(crate) id: String,
    pub(crate) word: String,
    /// `addSource: MANUAL`：手动添加；否则是网易自动识别的词。
    pub(crate) manual: bool,
    pub(crate) editable: bool,
}

/// 最近一次云端润色/翻译的元信息，供实验性「改字自动学习热词」上报纠错使用。
#[derive(Debug, Clone)]
pub(crate) struct GenerationMeta {
    pub(crate) generation_id: String,
    pub(crate) operation: String,
    pub(crate) original_text: String,
}

/// 一次热词操作：读列表，或先增/改/删再读回最新列表。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HotAction {
    List,
    Add(String),
    Rename(String, String),
    Remove(String),
}

/// 界面裁剪（网易版界面）是否生效：正常构建里等同于 `enabled()`，但仓库自带的
/// 单元测试跑在未设 `HEX_ENGINE` 的环境里，那些测试断言的是上游界面（语音模型行、
/// 助手卡片等）。`cargo test` 默认注入 `cfg(test)`，所以测试里默认不裁剪，
/// 需要验证裁剪后的界面时设 `HEX_ENGINE=netease`。
pub(crate) fn ui_enabled() -> bool {
    if cfg!(test) {
        std::env::var_os("HEX_ENGINE").is_some_and(|value| value == "netease")
    } else {
        enabled()
    }
}

#[cfg(target_os = "windows")]
mod service {
    use std::collections::VecDeque;
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, Once, OnceLock};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use bageshuo_rs::api::client::{
        ApiClient, DEFAULT_BASE_URL, ENV_BASE_URL, ENV_COOKIE, ENV_TOKEN,
    };
    use bageshuo_rs::config::SettingsStore;
    use bageshuo_rs::protocol::ticket::{RequestMeta, SignContext, TicketResponse};
    use bageshuo_rs::protocol::ws::{AUDIO_FRAME_BYTES, HotWordSuggestion, Operation, ServerEvent, StartPayload};
    use bageshuo_rs::realtime::RealtimeSession;
    use bageshuo_rs::BsError;
    use bageshuo_login::device::{detect_platform, device_imei};
    use bageshuo_login::login::{self as login_window, LoginResult};
    use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

    use super::super::streaming::StreamFeed;
    use super::{
        CUT_WINDOW, FINALIZE_TIMEOUT, FRAME_MS, FRAME_SAMPLES, LEAD_MARGIN_MS, MAX_LEAD_MS,
        PIECE_SAMPLES, READY_TIMEOUT,
    };
    use crate::transcription::Heard;

    use super::Partial;

    type Outcome<T> = std::result::Result<T, String>;

    /// 登录刚成功的这段时间里网关还报 401，就不再反复弹登录窗口。
    const LOGIN_GRACE: Duration = Duration::from_secs(2 * 60);
    static LAST_LOGIN: Mutex<Option<Instant>> = Mutex::new(None);

    /// 网易内核是否启用：这个构建默认启用，`HEX_ENGINE=local` 切回本地模型。
    pub(crate) fn enabled() -> bool {
        static ENABLED: OnceLock<bool> = OnceLock::new();
        *ENABLED.get_or_init(|| {
            std::env::var_os("HEX_ENGINE").map_or(true, |value| value != "local")
        })
    }

    /// 引擎线程 → 服务线程的音频。
    enum Feed {
        Samples(Vec<f32>),
        Finish,
    }

    /// 一次请求。`Stream` 是边录边传的实时流，`Whole` 是实时流失败后的整段补传。
    enum Job {
        Stream {
            audio: UnboundedReceiver<Feed>,
            shared: Arc<Shared>,
            reply: mpsc::Sender<Outcome<String>>,
        },
        Whole {
            clip: Vec<f32>,
            cancelled: Arc<AtomicBool>,
            reply: mpsc::Sender<Outcome<Heard>>,
        },
    }

    /// 无状态 HTTP 请求（热词 / 目标语言列表），独立并发执行，不与实时语音流排队阻塞。
    enum HttpJob {
        HotWords {
            action: super::HotAction,
            reply: mpsc::Sender<Outcome<Vec<super::HotWord>>>,
        },
        TargetLanguages {
            reply: mpsc::Sender<Outcome<Vec<super::TargetLanguage>>>,
        },
        SubmitCorrection {
            generation_id: String,
            operation_type: String,
            original_text: String,
            edited_text: String,
        },
        AutoAddHotWords {
            correction_id: Option<String>,
            words: Vec<String>,
        },
    }

    /// 最近一次完成生成的元信息，供粘贴后观察改字时取走。
    static LAST_GENERATION: Mutex<Option<super::GenerationMeta>> = Mutex::new(None);

    /// 供下一次 `utterance.start` 消费的模式（由 `Ctrl+Alt+T` / `Ctrl+Alt+A` 预先装填）。
    static NEXT_MODE: Mutex<Option<super::Mode>> = Mutex::new(None);
    /// 实时流失败后回退整段补传时保留的当次模式，避免翻译/问答静默退化为润色。
    static FALLBACK_MODE: Mutex<Option<super::Mode>> = Mutex::new(None);

    pub(crate) fn arm_mode(mode: super::Mode) {
        *FALLBACK_MODE.lock().unwrap_or_else(|error| error.into_inner()) = None;
        *NEXT_MODE.lock().unwrap_or_else(|error| error.into_inner()) = Some(mode);
    }

    pub(crate) fn clear_mode() {
        *FALLBACK_MODE.lock().unwrap_or_else(|error| error.into_inner()) = None;
        *NEXT_MODE.lock().unwrap_or_else(|error| error.into_inner()) = None;
    }

    fn take_whole_mode() -> super::Mode {
        if let Some(mode) = FALLBACK_MODE
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            return mode;
        }
        take_mode()
    }

    fn take_mode() -> super::Mode {
        if let Some(mode) = NEXT_MODE
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            return mode;
        }
        // 无快捷键端到端自测入口：`HEX_NETEASE_MODE=translate|ask`。
        match env_value("HEX_NETEASE_MODE")
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "translate" => super::Mode::Translate {
                target_language: target_language(),
            },
            "ask" => super::Mode::Ask {
                selected_text: None,
            },
            _ => super::Mode::Polish,
        }
    }

    /// 读取网易共享配置里的默认翻译目标语言（缺省 `en`）。
    pub(crate) fn target_language() -> String {
        text_at(&saved_settings(), &["settings", "targetLanguage"])
            .unwrap_or_else(|| "en".to_string())
    }

    /// Hex 独立的网易配置目录（与官方客户端完全隔离；首次缺失时仅只读迁移一次，永不回写官方文件）。
    fn hex_store() -> Result<SettingsStore, String> {
        let dir = crate::app_paths::support_dir()
            .map_err(|error| error.to_string())?
            .join("netease");
        let store = SettingsStore::with_dir(dir);
        static MIGRATED: Once = Once::new();
        MIGRATED.call_once(|| {
            if store.settings_path().exists() {
                return;
            }
            if let Ok(official) = SettingsStore::with_default_dir()
                && official.settings_path().exists()
            {
                let raw = official.load_raw_json();
                if raw.as_object().is_some_and(|map| !map.is_empty()) {
                    let _ = store.save_raw_json(&raw);
                }
            }
        });
        Ok(store)
    }

    /// 把默认翻译目标语言写回 Hex 独立的网易配置（局部 JSON 写入，绝不覆写整份文件）。
    pub(crate) fn set_target_language(code: &str) {
        let code = code.trim();
        if code.is_empty() {
            return;
        }
        let Ok(store) = hex_store() else {
            return;
        };
        let mut root = store.load_raw_json();
        if root.get("settings").and_then(|value| value.as_object()).is_none() {
            root["settings"] = serde_json::json!({});
        }
        if let Some(settings) = root.get_mut("settings").and_then(|value| value.as_object_mut()) {
            settings.insert("targetLanguage".to_string(), serde_json::Value::String(code.to_string()));
        }
        if let Err(error) = store.save_raw_json(&root) {
            tracing::warn!(%error, "could not save NetEase target language");
        }
    }

    /// 实时流期间两个线程共享的状态。
    #[derive(Default)]
    struct Shared {
        /// 最新一句 `transcript.partial` 的 `fullText`。
        partial: Mutex<String>,
        /// 第一个错误：之后的 `feed` 直接失败，不再上传。
        failure: Mutex<Option<String>>,
    }

    impl Shared {
        fn set_partial(&self, text: String) {
            *self.partial.lock().unwrap_or_else(|error| error.into_inner()) = text;
        }

        fn partial(&self) -> String {
            self.partial
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone()
        }

        fn fail(&self, message: &str) {
            let mut failure = self.failure.lock().unwrap_or_else(|error| error.into_inner());
            if failure.is_none() {
                *failure = Some(message.to_string());
            }
        }

        fn failure(&self) -> Option<String> {
            self.failure
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone()
        }
    }

    /// `utterance.ready` 的等待结果。
    enum Ready {
        Yes,
        /// 这条连接没等到 ready：被关掉，或服务端报错（后者带错误原文）。
        No(Option<String>),
    }

    /// 打开登录窗口的结果，决定给用户看哪句话。
    enum Login {
        Opened,
        AlreadyOpen,
        Unavailable(String),
    }

    /// f32 采样转 PCM16LE，按 1280 字节（40 ms）一帧切；尾帧补零。
    #[derive(Default)]
    struct PcmFrames {
        pending: Vec<u8>,
    }

    impl PcmFrames {
        fn extend(&mut self, samples: &[f32]) {
            self.pending.reserve(samples.len() * 2);
            for sample in samples {
                let value = (sample.clamp(-1.0, 1.0) * 32_767.0).round() as i16;
                self.pending.extend_from_slice(&value.to_le_bytes());
            }
        }

        fn take_frames(&mut self) -> Vec<Vec<u8>> {
            let whole = self.pending.len() / AUDIO_FRAME_BYTES * AUDIO_FRAME_BYTES;
            let rest = self.pending.split_off(whole);
            let bytes = std::mem::replace(&mut self.pending, rest);
            bytes
                .chunks_exact(AUDIO_FRAME_BYTES)
                .map(|chunk| chunk.to_vec())
                .collect()
        }

        fn finish(&mut self) -> Option<Vec<u8>> {
            if self.pending.is_empty() {
                return None;
            }
            let mut frame = std::mem::take(&mut self.pending);
            frame.resize(AUDIO_FRAME_BYTES, 0);
            Some(frame)
        }
    }

    struct Credentials {
        client: ApiClient,
        context: SignContext,
        meta: RequestMeta,
    }

    fn env_value(name: &str) -> Option<String> {
        std::env::var(name)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    }

    fn bool_at(root: &serde_json::Value, path: &[&str]) -> Option<bool> {
        let mut value = root;
        for key in path {
            value = value.get(*key)?;
        }
        value.as_bool()
    }

    fn write_setting_bool(key: &str, value: bool) {
        let Ok(store) = hex_store() else {
            return;
        };
        let mut root = store.load_raw_json();
        if root.get("settings").and_then(|value| value.as_object()).is_none() {
            root["settings"] = serde_json::json!({});
        }
        if let Some(settings) = root.get_mut("settings").and_then(|value| value.as_object_mut()) {
            settings.insert(key.to_string(), serde_json::Value::Bool(value));
        }
        if let Err(error) = store.save_raw_json(&root) {
            tracing::warn!(%error, key, "could not save NetEase preference");
        }
    }

    static WHISPER_MODE: OnceLock<AtomicBool> = OnceLock::new();

    fn whisper_mode_cell() -> &'static AtomicBool {
        WHISPER_MODE.get_or_init(|| {
            AtomicBool::new(
                bool_at(&saved_settings(), &["settings", "whisperMode"]).unwrap_or(false),
            )
        })
    }

    static ACTIVE_INPUT_IS_BLUETOOTH: AtomicBool = AtomicBool::new(false);
    static LARGE_HUD: OnceLock<AtomicBool> = OnceLock::new();

    fn large_hud_cell() -> &'static AtomicBool {
        LARGE_HUD.get_or_init(|| {
            AtomicBool::new(bool_at(&saved_settings(), &["settings", "largeHud"]).unwrap_or(false))
        })
    }

    /// 记录当前激活的输入麦克风是否为蓝牙 HFP 设备。
    /// 蓝牙耳机自带硬件 AGC + 窄带 mSBC 压缩，再叠客户端小声拾音反而会放大压缩伪影。
    pub(crate) fn set_active_input_bluetooth(is_bluetooth: bool) {
        ACTIVE_INPUT_IS_BLUETOOTH.store(is_bluetooth, Ordering::Relaxed);
    }

    /// 小声拾音设置开关（用户偏好）；内存缓存避免每帧读盘。默认关。
    pub(crate) fn whisper_mode() -> bool {
        whisper_mode_cell().load(Ordering::Relaxed)
    }

    /// 当前录音是否真正启用小声拾音增益：用户开启且当前非蓝牙 HFP 麦克风时生效。
    pub(crate) fn whisper_active() -> bool {
        whisper_mode() && !ACTIVE_INPUT_IS_BLUETOOTH.load(Ordering::Relaxed)
    }

    pub(crate) fn set_whisper_mode(on: bool) {
        whisper_mode_cell().store(on, Ordering::Relaxed);
        write_setting_bool("whisperMode", on);
    }

    static SMART_POLISH: OnceLock<AtomicBool> = OnceLock::new();

    fn smart_polish_cell() -> &'static AtomicBool {
        SMART_POLISH.get_or_init(|| {
            AtomicBool::new(
                bool_at(&saved_settings(), &["settings", "smartPolish"]).unwrap_or(true),
            )
        })
    }

    /// 智能润色：口述时是否使用大模型润色结果；关闭则直接保留原始语音转写。默认开。
    pub(crate) fn smart_polish() -> bool {
        smart_polish_cell().load(Ordering::Relaxed)
    }

    pub(crate) fn set_smart_polish(on: bool) {
        smart_polish_cell().store(on, Ordering::Relaxed);
        write_setting_bool("smartPolish", on);
    }

    /// 放大听写悬浮条（两档：默认 1.0x / 放大 1.28x）；内存缓存避免每帧读盘。默认关。
    pub(crate) fn large_hud() -> bool {
        large_hud_cell().load(Ordering::Relaxed)
    }

    /// 听写悬浮条缩放倍率（默认 1.0x，开启「放大悬浮条」后为 1.28x）。
    pub(crate) fn hud_scale() -> f32 {
        if large_hud() { 1.28 } else { 1.0 }
    }

    pub(crate) fn set_large_hud(on: bool) {
        large_hud_cell().store(on, Ordering::Relaxed);
        write_setting_bool("largeHud", on);
    }

    /// 去掉听写末尾的句号（保留问号、感叹号和省略号）；默认关。
    pub(crate) fn remove_trailing_period() -> bool {
        bool_at(&saved_settings(), &["settings", "removeTrailingPeriod"]).unwrap_or(false)
    }

    pub(crate) fn set_remove_trailing_period(on: bool) {
        write_setting_bool("removeTrailingPeriod", on);
    }

    /// 把识别结果里的标点替换成空格；默认关。
    pub(crate) fn punctuation_to_space() -> bool {
        bool_at(&saved_settings(), &["settings", "punctuationToSpace"]).unwrap_or(false)
    }

    pub(crate) fn set_punctuation_to_space(on: bool) {
        write_setting_bool("punctuationToSpace", on);
    }

    fn strip_trailing_period(text: &str) -> String {
        let trimmed = text.trim();
        if trimmed.is_empty()
            || trimmed.ends_with("...")
            || trimmed.ends_with('…')
        {
            return text.to_string();
        }
        trimmed
            .trim_end_matches(['.', '。', '．'])
            .trim_end()
            .to_string()
    }

    fn spaces_for_punctuation(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut last_space = false;
        for character in text.chars() {
            let mapped = match character {
                '，' | '。' | '！' | '？' | '；' | '：' | '、' | '．' | ',' | '.' | '!' | '?'
                | ';' | ':' => ' ',
                other => other,
            };
            if mapped == ' ' || mapped.is_whitespace() {
                if !last_space && !out.is_empty() {
                    out.push(' ');
                    last_space = true;
                }
            } else {
                out.push(mapped);
                last_space = false;
            }
        }
        out.trim().to_string()
    }

    /// 按网易共享配置里的两个标点偏好处理最终识别文本：先去掉句末标点，
    /// 再把标点换成空格（如果开启）。
    pub(crate) fn apply_punctuation_preferences(text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        let saved = saved_settings();
        let remove = bool_at(&saved, &["settings", "removeTrailingPeriod"]).unwrap_or(false);
        let to_space = bool_at(&saved, &["settings", "punctuationToSpace"]).unwrap_or(false);
        let mut out = text.to_string();
        if remove {
            out = strip_trailing_period(&out);
        }
        if to_space {
            out = spaces_for_punctuation(&out);
        }
        out
    }

    /// 本机已有的叭哥说配置原样读出来（与原版、GPUI 版共用
    /// `%APPDATA%\com.bageshuo`）；读不到当空配置。
    fn saved_settings() -> serde_json::Value {
        hex_store()
            .map(|store| store.load_raw_json())
            .unwrap_or_else(|_| serde_json::json!({}))
    }

    fn text_at(root: &serde_json::Value, path: &[&str]) -> Option<String> {
        let mut value = root;
        for key in path {
            value = value.get(*key)?;
        }
        value
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    }

    /// 网关认的登录态：环境变量 Cookie，其次配置里的 `login.cookies`。
    ///
    /// 官方版写进配置的 `pci` / `pc` / `accountSessionToken` 网关不认（实测
    /// 401 `AUTH_REQUIRED`），它的 Cookie 只存在官方版自己的 WebView 里。
    fn cookie() -> Option<String> {
        env_value(ENV_COOKIE).or_else(|| text_at(&saved_settings(), &["login", "cookies"]))
    }

    /// 登录态与取票参数，顺序与 GPUI 版一致：环境变量优先，其次配置。
    fn credentials() -> Outcome<Credentials> {
        report_login_results();
        let saved = saved_settings();
        let base = env_value(ENV_BASE_URL)
            .or_else(|| text_at(&saved, &["settings", "realtimeServerBaseUrl"]))
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        let token = env_value(ENV_TOKEN)
            .or_else(|| text_at(&saved, &["accountSessionToken"]));
        let client = ApiClient::with_auth(base, token, cookie())
            .map_err(|error| format!("语音服务配置不可用: {error}"))?;
        let device_id = text_at(&saved, &["deviceId"]).unwrap_or_default();
        let (os_version, screen) = detect_platform();
        let meta = RequestMeta::windows(&device_imei(&device_id), &os_version, &screen);
        Ok(Credentials {
            client,
            context: SignContext::from_env().map_err(|error| error.to_string())?,
            meta,
        })
    }

    /// 没有登录态就打开登录窗口。启动时调一次；之后的听写遇到 401 会再开。
    /// `HEX_ENGINE=local` 切回本地模型时什么都不做。
    pub(crate) fn ensure_login() {
        if enabled() && cookie().is_none() {
            open_login();
        }
    }

    fn open_login() -> Login {
        if login_window::login_open() {
            return Login::AlreadyOpen;
        }
        let Ok(store) = hex_store() else {
            return Login::Unavailable("找不到配置目录".into());
        };
        let device_id = text_at(&store.load_raw_json(), &["deviceId"]).unwrap_or_default();
        match login_window::start_login(store, device_id) {
            Ok(()) => Login::Opened,
            Err(error) => Login::Unavailable(error),
        }
    }

    /// 网关要登录：打开登录窗口并说明接下来做什么。刚登录成功过就不再重复弹，
    /// 免得登录态明明在、窗口却关不掉。
    fn relogin() -> String {
        let fresh = LAST_LOGIN
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some_and(|at| at.elapsed() < LOGIN_GRACE);
        if fresh {
            return "登录刚完成，网关仍然不认这个登录态，请稍后再试".to_string();
        }
        match open_login() {
            Login::Opened => "登录窗口已打开，登录后再试一次".to_string(),
            Login::AlreadyOpen => "请先在登录窗口完成登录".to_string(),
            Login::Unavailable(error) => format!("登录窗口没能打开：{error}"),
        }
    }

    /// 把登录线程的结果记进日志：这个宿主没有登录界面去轮询它。
    fn report_login_results() {
        while let Some(result) = login_window::poll_result() {
            let message = match result {
                LoginResult::Success { message, .. } => {
                    *LAST_LOGIN.lock().unwrap_or_else(|error| error.into_inner()) =
                        Some(Instant::now());
                    message
                }
                LoginResult::Failed(error) => format!("登录失败: {error}"),
                LoginResult::Cancelled => "登录窗口被关掉，没有登录".to_string(),
            };
            tracing::info!(result = %message, "login window finished");
        }
    }

    /// 当前登录的网易账号展示名（手机号脱敏）；没有登录态时返回 None。
    pub(crate) fn account_label() -> Option<String> {
        let saved = saved_settings();
        let has_cookie = saved
            .get("login")
            .and_then(|login| login.get("cookies"))
            .and_then(|value| value.as_str())
            .is_some_and(|value| !value.trim().is_empty());
        if !has_cookie {
            return None;
        }
        let name = text_at(&saved, &["login", "nickname"])
            .or_else(|| text_at(&saved, &["login", "account"]))
            .unwrap_or_else(|| "已登录".to_string());
        Some(bageshuo_rs::auth::mask_phone(&name))
    }

    /// 切换账号：清掉本地登录态和登录窗口的 WebView2 数据，再打开登录窗口。
    /// 不清理的话 WebView2 会带着旧账号的 Cookie 自动登录回去。
    pub(crate) fn switch_account() -> Result<(), String> {
        let store = hex_store()?;
        bageshuo_rs::auth::LoginState::clear(&store).map_err(|error| error.to_string())?;
        login_window::clear_login_data(&store);
        *LAST_LOGIN.lock().unwrap_or_else(|error| error.into_inner()) = None;
        if login_window::login_open() {
            return Ok(());
        }
        let device_id = store
            .load()
            .map(|settings| settings.device_id)
            .unwrap_or_default();
        login_window::start_login(store, device_id)
    }

    fn now_ms() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |passed| passed.as_millis() as i64)
    }

    struct Channels {
        speech: UnboundedSender<Job>,
        http: UnboundedSender<HttpJob>,
    }

    fn channels() -> &'static Channels {
        static CHANNELS: OnceLock<Channels> = OnceLock::new();
        CHANNELS.get_or_init(|| {
            let (speech, speech_rx) = unbounded_channel::<Job>();
            let (http, http_rx) = unbounded_channel::<HttpJob>();
            // 线程没起来时 receiver 随之丢弃，发送端会得到错误。
            let _ = std::thread::Builder::new()
                .name("netease-engine".into())
                .spawn(move || {
                    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    else {
                        return;
                    };
                    runtime.block_on(async move {
                        tokio::spawn(serve_http(http_rx));
                        serve(speech_rx).await;
                    });
                });
            Channels { speech, http }
        })
    }

    fn jobs() -> &'static UnboundedSender<Job> {
        &channels().speech
    }

    fn http_jobs() -> &'static UnboundedSender<HttpJob> {
        &channels().http
    }

    async fn serve_http(mut receiver: UnboundedReceiver<HttpJob>) {
        while let Some(job) = receiver.recv().await {
            tokio::spawn(async move {
                let credentials = credentials();
                match job {
                    HttpJob::HotWords { action, reply } => {
                        let outcome = match credentials {
                            Ok(credentials) => run_hot_words(&credentials, action).await,
                            Err(error) => Err(error),
                        };
                        let _ = reply.send(outcome);
                    }
                    HttpJob::TargetLanguages { reply } => {
                        let outcome = match credentials {
                            Ok(credentials) => run_target_languages(&credentials).await,
                            Err(error) => Err(error),
                        };
                        let _ = reply.send(outcome);
                    }
                    HttpJob::SubmitCorrection {
                        generation_id,
                        operation_type,
                        original_text,
                        edited_text,
                    } => {
                        if let Ok(credentials) = credentials {
                            run_submit_correction(
                                &credentials,
                                &generation_id,
                                &operation_type,
                                &original_text,
                                &edited_text,
                            )
                            .await;
                        }
                    }
                    HttpJob::AutoAddHotWords {
                        correction_id,
                        words,
                    } => {
                        if let Ok(credentials) = credentials {
                            run_auto_add_hot_words(
                                &credentials,
                                correction_id.as_deref(),
                                &words,
                            )
                            .await;
                        }
                    }
                }
            });
        }
    }

    async fn serve(mut receiver: UnboundedReceiver<Job>) {
        // 一条长连接复用于多次听写，省掉每次取票与握手的往返。
        let mut warm: Option<RealtimeSession> = None;
        loop {
            let job = if crate::labs::auto_hot_words() && warm.is_some() {
                let next_job = loop {
                    let Some(session) = warm.as_mut() else {
                        break receiver.recv().await;
                    };
                    tokio::select! {
                        job = receiver.recv() => break job,
                        event = session.next_event() => match event {
                            Ok(Some(ServerEvent::HotWordSuggestions {
                                correction_id,
                                generation_id,
                                suggestions,
                                ..
                            })) => {
                                dispatch_hot_word_suggestions(
                                    correction_id,
                                    generation_id,
                                    suggestions,
                                );
                            }
                            Ok(Some(_)) => {}
                            Ok(None) => {
                                tracing::info!(
                                    "idle NetEase websocket closed by server while listening for hot-word suggestions"
                                );
                                warm = None;
                            }
                            Err(error) => {
                                tracing::info!(
                                    %error,
                                    "idle NetEase websocket errored while listening for hot-word suggestions"
                                );
                                warm = None;
                            }
                        }
                    }
                };
                match next_job {
                    Some(job) => job,
                    None => break,
                }
            } else {
                match receiver.recv().await {
                    Some(job) => job,
                    None => break,
                }
            };
            let credentials = credentials();
            match job {
                Job::Stream { audio, shared, reply } => {
                    let mode = take_mode();
                    let outcome = match credentials {
                        Ok(credentials) => {
                            let outcome =
                                live(audio, &shared, &mut warm, &credentials, &mode).await;
                            if let Err(error) = &outcome {
                                shared.fail(error);
                            }
                            outcome
                        }
                        Err(error) => Err(error),
                    };
                    if outcome.is_ok() {
                        *FALLBACK_MODE.lock().unwrap_or_else(|error| error.into_inner()) = None;
                    } else {
                        *FALLBACK_MODE.lock().unwrap_or_else(|error| error.into_inner()) =
                            Some(mode);
                    }
                    let _ = reply.send(outcome);
                }
                Job::Whole {
                    clip,
                    cancelled,
                    reply,
                } => {
                    let outcome = match credentials {
                        Ok(credentials) => whole(clip, &credentials, &cancelled).await,
                        Err(error) => Err(error),
                    };
                    let _ = reply.send(outcome);
                }
            }
        }
    }

    /// 解析热词列表响应：`data` 是数组，或带 `items` / `list` / `records` 的对象。
    fn parse_hot_words(value: &serde_json::Value) -> Vec<super::HotWord> {
        let items = value
            .as_array()
            .or_else(|| value.get("items").and_then(|v| v.as_array()))
            .or_else(|| value.get("list").and_then(|v| v.as_array()))
            .or_else(|| value.get("records").and_then(|v| v.as_array()));
        let Some(items) = items else {
            return Vec::new();
        };
        let mut words = Vec::new();
        for item in items {
            let id = item
                .get("hotWordId")
                .or_else(|| item.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let word = item
                .get("word")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or_default();
            if id.is_empty() || word.is_empty() {
                continue;
            }
            let manual = item
                .get("addSource")
                .and_then(|v| v.as_str())
                .is_some_and(|source| source.eq_ignore_ascii_case("MANUAL"));
            let editable = item
                .get("editable")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            words.push(super::HotWord {
                id: id.to_string(),
                word: word.to_string(),
                manual,
                editable,
            });
        }
        words
    }

    /// 一次热词操作：先做增/改/删（如果有），再拉最新列表返回。
    async fn run_hot_words(
        credentials: &Credentials,
        action: super::HotAction,
    ) -> Outcome<Vec<super::HotWord>> {
        let now = now_ms();
        let client = &credentials.client;
        match action {
            super::HotAction::List => {}
            super::HotAction::Add(word) => {
                client
                    .add_hot_word(&credentials.context, &credentials.meta, now, &word)
                    .await
                    .map_err(|error| error.to_string())?;
            }
            super::HotAction::Rename(id, word) => {
                client
                    .update_hot_word(&credentials.context, &credentials.meta, now, &id, &word)
                    .await
                    .map_err(|error| error.to_string())?;
            }
            super::HotAction::Remove(id) => {
                client
                    .delete_hot_word(&credentials.context, &credentials.meta, now, &id)
                    .await
                    .map_err(|error| error.to_string())?;
            }
        }
        let value = client
            .fetch_hot_words(&credentials.context, &credentials.meta, now_ms())
            .await
            .map_err(|error| error.to_string())?;
        Ok(parse_hot_words(&value))
    }

    /// 拉取网易翻译目标语言列表（140+ 语种）。
    async fn run_target_languages(
        credentials: &Credentials,
    ) -> Outcome<Vec<super::TargetLanguage>> {
        let value = credentials
            .client
            .fetch_target_languages(&credentials.context, &credentials.meta, now_ms())
            .await
            .map_err(|error| error.to_string())?;
        Ok(bageshuo_rs::api::client::parse_target_languages(&value))
    }

    /// 网易 `utterance.start` 的 `sourceLanguage`：固定 `AUTO`（对齐官方两端不锁语种的行为）。
    async fn run_submit_correction(
        credentials: &Credentials,
        generation_id: &str,
        operation_type: &str,
        original_text: &str,
        edited_text: &str,
    ) {
        let now = now_ms();
        match credentials
            .client
            .submit_generation_correction(
                &credentials.context,
                &credentials.meta,
                now,
                generation_id,
                operation_type,
                original_text,
                edited_text,
                now,
            )
            .await
        {
            Ok(resp) => {
                tracing::info!(generation_id, %resp, "submitted NetEase correction");
                let words: Vec<String> = resp
                    .get("suggestions")
                    .and_then(|v| v.as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|item| item.get("word").and_then(|w| w.as_str()))
                    .map(|w| w.trim().to_owned())
                    .filter(|w| !w.is_empty())
                    .collect();
                let correction_id = resp
                    .get("correctionId")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if !words.is_empty() {
                    run_auto_add_hot_words(credentials, correction_id, &words).await;
                }
            }
            Err(error) => {
                tracing::warn!(%error, generation_id, "NetEase correction submission failed");
            }
        }
    }

    async fn run_auto_add_hot_words(
        credentials: &Credentials,
        correction_id: Option<&str>,
        words: &[String],
    ) {
        static AUTO_ADDED: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
        let seen = AUTO_ADDED.get_or_init(|| Mutex::new(std::collections::HashSet::new()));
        let mut pending = Vec::new();
        for raw in words {
            let word = raw.trim();
            if word.is_empty() {
                continue;
            }
            let already_seen = seen
                .lock()
                .map(|guard| guard.contains(word))
                .unwrap_or(false);
            if already_seen || pending.iter().any(|existing: &String| existing == word) {
                continue;
            }
            pending.push(word.to_owned());
        }
        if pending.is_empty() {
            return;
        }
        // 对齐官方流程：先调用 POST /api/v1/multi-hot-words 以 addSource="AUTO"
        // 真正写入云端「自动识别」词库，再调用 suggestion-action 标记为 ACCEPTED。
        // 逐词提交与官方一致，避免其中一个已存在热词导致整批失败。
        let mut added = Vec::new();
        for word in &pending {
            match credentials
                .client
                .create_hot_words(
                    &credentials.context,
                    &credentials.meta,
                    now_ms(),
                    std::slice::from_ref(word),
                    "AUTO",
                )
                .await
            {
                Ok(resp) => {
                    if let Ok(mut guard) = seen.lock() {
                        guard.insert(word.clone());
                    }
                    tracing::info!(%word, %resp, "created NetEase AUTO hot word");
                    added.push(word.clone());
                }
                Err(error) => {
                    tracing::warn!(%error, %word, "create NetEase AUTO hot word failed");
                }
            }
        }
        if added.is_empty() {
            return;
        }
        if let Some(correction_id) = correction_id.map(str::trim).filter(|id| !id.is_empty()) {
            match credentials
                .client
                .submit_suggestion_action(
                    &credentials.context,
                    &credentials.meta,
                    now_ms(),
                    correction_id,
                    "ACCEPTED",
                    &added,
                )
                .await
            {
                Ok(resp) => {
                    tracing::info!(
                        correction_id,
                        accepted = ?added,
                        %resp,
                        "accepted NetEase auto hot-word suggestions"
                    );
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        correction_id,
                        words = ?added,
                        "accept NetEase auto hot-word suggestions failed"
                    );
                }
            }
        }
        #[cfg(target_os = "windows")]
        crate::windows::bluetooth_notify::notify_hot_words_added(&added);
    }

    fn source_language() -> String {
        // 对齐官方行为：官方电脑端 1.3.2 的 buildStartPayload() 写死
        // sourceLanguage:"AUTO"，官方手机端更是完全不发该字段——两端都不锁语种，
        // 让云端按音频自动判断。此处若按 UI 选择下发 zh/ja 等会干扰云端检测，
        // 导致"哈基米曼波"这类空耳串被判成韩语。故固定返回 AUTO。
        "AUTO".to_string()
    }

    /// 发 `utterance.start`：口述走 `POLISH`，翻译走 `TRANSLATE` + `targetLanguage`，
    /// 问答走 `POLISH` + `selectedText`。
    async fn start(session: &mut RealtimeSession, mode: &super::Mode) -> Outcome<()> {
        let language = source_language();
        let (operation, target, selected_text, mode_name) = match mode {
            super::Mode::Polish => (Operation::Polish, None, None, "polish"),
            super::Mode::Translate { target_language } => (
                Operation::Translate,
                Some(target_language.clone()),
                None,
                "translate",
            ),
            super::Mode::Ask { selected_text } => (
                Operation::Polish,
                None,
                selected_text
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(4_000).collect::<String>()),
                "ask",
            ),
        };
        let mut payload =
            StartPayload::new(operation, target.clone()).map_err(|error| error.to_string())?;
        payload.source_language = language.clone();
        payload.selected_text = selected_text;
        tracing::info!(
            mode = mode_name,
            operation = ?operation,
            source_language = %language,
            target_language = target.as_deref().unwrap_or(""),
            has_selection = payload.selected_text.is_some(),
            "netease utterance.start"
        );
        session
            .start_utterance(payload)
            .await
            .map_err(|error| format!("语音服务启动失败: {error}"))?;
        Ok(())
    }

    /// 取票。登录态缺失或失效时打开登录窗口，错误里说清楚接下来做什么。
    async fn ticket(credentials: &Credentials) -> Outcome<TicketResponse> {
        match credentials
            .client
            .fetch_ticket(&credentials.context, &credentials.meta, now_ms())
            .await
        {
            Ok(ticket) => Ok(ticket),
            Err(BsError::Auth(_)) => Err(format!("需要登录有道账号：{}", relogin())),
            Err(error) => Err(format!("取票失败: {error}")),
        }
    }

    /// 在长连接上开一句新的，连接不可用就关掉重连。第二个值表示是否复用。
    async fn begin(
        credentials: &Credentials,
        warm: &mut Option<RealtimeSession>,
        mode: &super::Mode,
    ) -> Outcome<(RealtimeSession, bool)> {
        if let Some(mut session) = warm.take() {
            if !session.is_closed() {
                session.reset_utterance();
                if start(&mut session, mode).await.is_ok() {
                    return Ok((session, true));
                }
            }
            session.close().await;
        }
        let ticket = ticket(credentials).await?;
        let mut session = RealtimeSession::connect(ticket)
            .await
            .map_err(|error| format!("语音服务连接失败: {error}"))?;
        start(&mut session, mode).await?;
        Ok((session, false))
    }

    /// 等 `utterance.ready`：这之前不能发音频，先到的攒在 `buffered` 里。
    /// 这期间就松手只记一个标记：音频齐了也照样等 ready，发早了服务端不收。
    async fn await_ready(
        session: &mut RealtimeSession,
        audio: &mut UnboundedReceiver<Feed>,
        buffered: &mut Vec<Vec<f32>>,
        finished: &mut bool,
    ) -> Outcome<Ready> {
        let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
        loop {
            tokio::select! {
                biased;
                message = audio.recv() => match message {
                    Some(Feed::Samples(samples)) => buffered.push(samples),
                    Some(Feed::Finish) => *finished = true,
                    None => return Err("听写已取消".into()),
                },
                event = tokio::time::timeout_at(deadline, session.next_event()) => {
                    let event = match event {
                        Ok(Ok(event)) => event,
                        Ok(Err(error)) => return Err(error.to_string()),
                        Err(_) => return Err("语音服务连接超时，请检查网络后重试".into()),
                    };
                    match event {
                        Some(ServerEvent::Utterance { kind, .. }) if kind == "utterance.ready" => {
                            return Ok(Ready::Yes);
                        }
                        Some(ServerEvent::Error { message, .. }) => {
                            return Ok(Ready::No(Some(message)));
                        }
                        Some(_) => {}
                        None => return Ok(Ready::No(None)),
                    }
                }
            }
        }
    }

    /// 没等到 `utterance.ready` 时给用户看的那句话。
    fn not_ready(message: Option<String>) -> String {
        message.map_or_else(
            || "语音服务连接中断，请重试".into(),
            |message| format!("语音服务错误: {message}"),
        )
    }

    /// 润色结果为空时退回原始识别。
    fn usable(polished: &str, transcript: &str) -> String {
        if polished.trim().is_empty() {
            transcript.trim().to_string()
        } else {
            polished.to_string()
        }
    }

    /// 出错时，已经识别出原文就交原文，否则交错误。
    fn raw_or(transcript: &str, error: impl FnOnce() -> String) -> Outcome<String> {
        if transcript.trim().is_empty() {
            Err(error())
        } else {
            Ok(transcript.trim().to_string())
        }
    }

    /// 服务端一个事件是不是终态：是就给出结果，不是就返回 `None`
    /// （`transcript` 顺手更新成最新的 `transcript.final`）。
    fn dispatch_hot_word_suggestions(
        correction_id: String,
        generation_id: String,
        suggestions: Vec<HotWordSuggestion>,
    ) {
        let words: Vec<String> = suggestions
            .into_iter()
            .map(|s| s.word)
            .filter(|w| !w.trim().is_empty())
            .collect();
        tracing::info!(
            %correction_id,
            %generation_id,
            words = ?words,
            "received NetEase hot-word.suggestions"
        );
        if crate::labs::auto_hot_words() && !words.is_empty() {
            let correction_id = (!correction_id.trim().is_empty()).then_some(correction_id);
            let _ = http_jobs().send(HttpJob::AutoAddHotWords {
                correction_id,
                words,
            });
        }
    }

    fn terminal(
        event: ServerEvent,
        transcript: &mut String,
        use_polish: bool,
    ) -> Option<Outcome<String>> {
        match event {
            ServerEvent::HotWordSuggestions {
                correction_id,
                generation_id,
                suggestions,
                ..
            } => {
                dispatch_hot_word_suggestions(correction_id, generation_id, suggestions);
                None
            }
            ServerEvent::TranscriptFinal { text, .. } => {
                *transcript = text;
                None
            }
            // 开启润色（或翻译/问答模式）时优先贴大模型结果；关闭润色时优先贴原始语音转写。
            ServerEvent::GenerationCompleted {
                result_text,
                generation_id,
                operation,
                ..
            } => {
                let text = if use_polish {
                    usable(&result_text, transcript)
                } else {
                    usable(transcript, &result_text)
                };
                if !generation_id.is_empty() && !text.is_empty() {
                    *LAST_GENERATION
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()) = Some(super::GenerationMeta {
                        generation_id,
                        operation,
                        original_text: text.clone(),
                    });
                }
                Some(Ok(text))
            }
            // 没听出内容；万一识别出了原文而润色说空，原文照交。
            ServerEvent::GenerationFailed { code, .. } if code == "ASR_EMPTY_RESULT" => {
                Some(Ok(usable("", transcript)))
            }
            // 润色失败、服务端报错：不丢已经识别出的原文。
            ServerEvent::GenerationFailed { code, message, .. } => Some(raw_or(
                transcript,
                || format!("润色失败: {message} ({code})"),
            )),
            ServerEvent::Error { code, message, .. } => Some(raw_or(
                transcript,
                || format!("语音服务错误 {code}: {message}"),
            )),
            _ => None,
        }
    }

    /// 到 `deadline` 为止什么也不做；没有截止时间就一直等。
    async fn expire(deadline: Option<tokio::time::Instant>) {
        match deadline {
            Some(deadline) => tokio::time::sleep_until(deadline).await,
            None => std::future::pending::<()>().await,
        }
    }

    /// 票据允许的音频领先实时量，留出余量：卡着上限发，网络抖一下就会超。
    fn lead(session: &RealtimeSession) -> Duration {
        let reported = u64::from(session.ticket().audio_policy.max_audio_lead_ms);
        let allowed = if reported == 0 {
            MAX_LEAD_MS
        } else {
            reported.min(MAX_LEAD_MS)
        };
        Duration::from_millis(allowed.saturating_sub(LEAD_MARGIN_MS))
    }

    /// 把到点的帧发出去，返回下一帧的发送时刻（没有待发的帧就是 `None`）。
    async fn flush_due(
        session: &mut RealtimeSession,
        pending: &mut VecDeque<Vec<u8>>,
        index: &mut u64,
        begun: tokio::time::Instant,
        lead: Duration,
    ) -> Outcome<Option<tokio::time::Instant>> {
        while !pending.is_empty() {
            let due = begun + Duration::from_millis(FRAME_MS * *index).saturating_sub(lead);
            if due > tokio::time::Instant::now() {
                return Ok(Some(due));
            }
            let frame = pending.pop_front().unwrap_or_default();
            session
                .send_audio(&frame)
                .await
                .map_err(|error| error.to_string())?;
            *index += 1;
        }
        Ok(None)
    }

    /// 一次实时听写：边收音频边上传，松手后等服务端终态。
    ///
    /// 每一帧按"按下起第几帧"定发送时刻，整体只领先实时票据允许的那么多：
    /// 连接慢，或者松手之后才连上（整段音频一起到），多出来的部分就按实时
    /// 补着发，不会因为领先太多被服务端拒掉。
    async fn live(
        mut audio: UnboundedReceiver<Feed>,
        shared: &Shared,
        warm: &mut Option<RealtimeSession>,
        credentials: &Credentials,
        mode: &super::Mode,
    ) -> Outcome<String> {
        let mut buffered: Vec<Vec<f32>> = Vec::new();
        let mut finished = false;
        let (mut session, reused) = begin(credentials, warm, mode).await?;
        let mut ready = await_ready(&mut session, &mut audio, &mut buffered, &mut finished).await;
        if matches!(ready, Ok(Ready::No(_))) && reused {
            // 复用的连接在 ready 之前被服务端收掉（空闲超时、上一句还没收尾）：
            // 换一条新连接，攒下的音频照发，保持本次模式不变。
            session.close().await;
            let (fresh, _) = begin(credentials, warm, mode).await?;
            session = fresh;
            ready = await_ready(&mut session, &mut audio, &mut buffered, &mut finished).await;
        }
        match ready {
            Ok(Ready::Yes) => {}
            Ok(Ready::No(message)) => return Err(not_ready(message)),
            Err(error) => return Err(error),
        }

        let mut pcm = PcmFrames::default();
        for samples in buffered.drain(..) {
            pcm.extend(&samples);
        }
        let mut pending: VecDeque<Vec<u8>> = pcm.take_frames().into();
        let lead = lead(&session);
        let begun = tokio::time::Instant::now();
        let mut index: u64 = 0;
        let mut ended = false;

        let period = session.heartbeat_interval();
        let mut heartbeat =
            tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let use_polish = !matches!(mode, super::Mode::Polish) || smart_polish();
        let mut transcript = String::new();
        let mut deadline: Option<tokio::time::Instant> = None;
        let mut cancelled = false;
        let outcome = loop {
            let next_due =
                match flush_due(&mut session, &mut pending, &mut index, begun, lead).await {
                    Ok(next_due) => next_due,
                    Err(error) => break Err(error),
                };
            // 音频齐了、也发完了，才告诉服务端这句结束。
            if finished && !ended && pending.is_empty() {
                if let Err(error) = session.end_utterance().await {
                    break Err(error.to_string());
                }
                ended = true;
                deadline = Some(tokio::time::Instant::now() + FINALIZE_TIMEOUT);
            }
            let step = tokio::select! {
                biased;
                message = audio.recv(), if !finished => match message {
                    Some(Feed::Samples(samples)) => {
                        pcm.extend(&samples);
                        pending.extend(pcm.take_frames());
                        None
                    }
                    Some(Feed::Finish) => {
                        if let Some(tail) = pcm.finish() {
                            pending.push_back(tail);
                        }
                        finished = true;
                        None
                    }
                    None => {
                        cancelled = true;
                        Some(Err("听写已取消".into()))
                    }
                },
                // 下一帧到点了：回到循环头把它发出去。
                _ = expire(next_due), if next_due.is_some() => None,
                event = session.next_event() => {
                    let event = match event {
                        Ok(event) => event,
                        Err(error) => break raw_or(&transcript, || error.to_string()),
                    };
                    match event {
                        Some(ServerEvent::TranscriptPartial { full_text, .. }) => {
                            shared.set_partial(full_text);
                            None
                        }
                        Some(event) => terminal(event, &mut transcript, use_polish),
                        None => Some(raw_or(&transcript, || "语音服务连接中断，请重试".into())),
                    }
                }
                _ = heartbeat.tick() => {
                    if session.ping().await.is_err() {
                        Some(raw_or(&transcript, || "语音服务连接中断，请重试".into()))
                    } else {
                        None
                    }
                }
                _ = expire(deadline) => {
                    Some(raw_or(&transcript, || "语音服务没有及时返回结果，请重试".into()))
                }
            };
            if let Some(outcome) = step {
                break outcome;
            }
        };
        if cancelled {
            let _ = session.cancel_utterance().await;
        }
        // 说完的连接留着下一句复用；出了错的关掉，下次重新取票。
        if outcome.is_ok() && !session.is_closed() {
            *warm = Some(session);
        } else {
            session.close().await;
        }
        outcome
    }

    /// `samples` 里能量最低的 20 ms 窗口的起点，按帧对齐。
    fn quietest(samples: &[f32]) -> usize {
        const WINDOW: usize = 16_000 / 50;
        const HOP: usize = 16_000 / 100;
        let mut best = 0;
        let mut best_energy = f64::INFINITY;
        let mut at = 0;
        while at + WINDOW <= samples.len() {
            let energy: f64 = samples[at..at + WINDOW]
                .iter()
                .map(|sample| f64::from(*sample) * f64::from(*sample))
                .sum();
            if energy < best_energy {
                best_energy = energy;
                best = at;
            }
            at += HOP;
        }
        best / FRAME_SAMPLES * FRAME_SAMPLES
    }

    /// 把整段录音切成每段不超过 `PIECE_SAMPLES` 的几段；下刀点落在段尾两秒里
    /// 最安静的 20 ms 上，免得把一个字切成两半。
    fn pieces(clip: &[f32]) -> Vec<&[f32]> {
        let mut out = Vec::new();
        let mut start = 0;
        while start < clip.len() {
            let limit = (start + PIECE_SAMPLES).min(clip.len());
            let end = if limit < clip.len() {
                let from = limit.saturating_sub(CUT_WINDOW).max(start + PIECE_SAMPLES / 2);
                from + quietest(&clip[from..limit])
            } else {
                limit
            };
            out.push(&clip[start..end]);
            start = end;
        }
        out
    }

    /// 把各段文字接起来：上一段以标点收尾就直接接，否则补一个空格。
    fn join(texts: &[String]) -> String {
        let mut out = String::new();
        for text in texts {
            if !out.is_empty()
                && !out
                    .trim_end()
                    .ends_with(|c: char| "。！？；…，、,.!?;:：”』」）)".contains(c))
            {
                out.push(' ');
            }
            out.push_str(text);
        }
        out
    }

    /// 按票据允许的领先量把一段音频发完，然后等服务端终态。
    async fn send(
        session: &mut RealtimeSession,
        piece: &[f32],
        use_polish: bool,
    ) -> Outcome<String> {
        let mut pcm = PcmFrames::default();
        pcm.extend(piece);
        let mut frames = pcm.take_frames();
        if let Some(tail) = pcm.finish() {
            frames.push(tail);
        }
        // 票据限制音频领先实时的量：先领先一段，其余按实时发。
        let lead = lead(session);
        let begun = tokio::time::Instant::now();
        for (index, frame) in frames.iter().enumerate() {
            let due = begun + Duration::from_millis(FRAME_MS * index as u64).saturating_sub(lead);
            tokio::time::sleep_until(due).await;
            session
                .send_audio(frame)
                .await
                .map_err(|error| error.to_string())?;
        }
        session
            .end_utterance()
            .await
            .map_err(|error| error.to_string())?;

        let deadline = tokio::time::Instant::now() + FINALIZE_TIMEOUT;
        let mut transcript = String::new();
        loop {
            match tokio::time::timeout_at(deadline, session.next_event()).await {
                Ok(Ok(Some(event))) => {
                    if let Some(result) = terminal(event, &mut transcript, use_polish) {
                        return result;
                    }
                }
                Ok(Ok(None)) => {
                    return raw_or(&transcript, || "语音服务连接中断，请重试".into())
                }
                Err(_) => {
                    return raw_or(&transcript, || "语音服务没有及时返回结果，请重试".into())
                }
                Ok(Err(error)) => return Err(error.to_string()),
            }
        }
    }

    /// 补传一段：能复用长连接就复用，发完等终态。出错或中断的连接关掉，
    /// 下一段重新取票。
    async fn upload(
        piece: &[f32],
        credentials: &Credentials,
        warm: &mut Option<RealtimeSession>,
        mode: &super::Mode,
    ) -> Outcome<String> {
        let (mut session, reused) = begin(credentials, warm, mode).await?;
        // 没有实时音频可收：发端握在手里，等 ready 的循环就不会当成取消。
        let (_keep, mut idle) = unbounded_channel::<Feed>();
        let mut none = Vec::new();
        let mut finished = false;
        let mut ready =
            await_ready(&mut session, &mut idle, &mut none, &mut finished).await;
        if reused && !matches!(ready, Ok(Ready::Yes)) {
            // 复用的连接在 ready 之前被收掉：换一条新连接再试一次。
            session.close().await;
            let (fresh, _) = begin(credentials, warm, mode).await?;
            session = fresh;
            ready =
                await_ready(&mut session, &mut idle, &mut none, &mut finished).await;
        }
        let result = match ready {
            Ok(Ready::Yes) => {
                let use_polish = !matches!(mode, super::Mode::Polish) || smart_polish();
                send(&mut session, piece, use_polish).await
            }
            Ok(Ready::No(message)) => Err(not_ready(message)),
            Err(error) => Err(error),
        };
        if result.is_ok() && !session.is_closed() {
            *warm = Some(session);
        } else {
            session.close().await;
        }
        result
    }

    /// 实时流没建成或中途断了时的兜底：把整段录音按句补传给网易。
    ///
    /// 票据限制音频领先实时的量，所以每句都是掐着实时发的：一段 20 秒的录音
    /// 要传十几秒。更长的录音切段，每段各开一句。
    async fn whole(
        clip: Vec<f32>,
        credentials: &Credentials,
        cancelled: &AtomicBool,
    ) -> Outcome<Heard> {
        let mut warm: Option<RealtimeSession> = None;
        let mut texts: Vec<String> = Vec::new();
        let mode = take_whole_mode();
        let clip = if whisper_active() {
            let mut clip = clip;
            super::QuietPickup::default().process(&mut clip);
            clip
        } else {
            clip
        };
        for piece in pieces(&clip) {
            if cancelled.load(Ordering::Acquire) {
                if let Some(session) = warm.take() {
                    session.close().await;
                }
                return Err("transcription was abandoned".into());
            }
            let text = upload(piece, credentials, &mut warm, &mode).await?;
            if !text.trim().is_empty() {
                texts.push(text.trim().to_string());
            }
        }
        if let Some(session) = warm.take() {
            session.close().await;
        }
        Ok(Heard::new(join(&texts), None))
    }

    /// 引擎线程持有的实时流，实现引擎的 `StreamFeed`：`feed` 只入队，
    /// `finalize` 发结束指令并等服务端终态。
    pub(crate) struct NeteaseStream {
        audio: UnboundedSender<Feed>,
        shared: Arc<Shared>,
        reply: mpsc::Receiver<Outcome<String>>,
        quiet: Option<super::QuietPickup>,
    }

    impl NeteaseStream {
        pub(crate) fn open() -> Outcome<Self> {
            let (audio, receiver) = unbounded_channel();
            let (reply, replies) = mpsc::channel();
            let shared = Arc::new(Shared::default());
            jobs()
                .send(Job::Stream {
                    audio: receiver,
                    shared: shared.clone(),
                    reply,
                })
                .map_err(|_| "语音服务没有启动".to_string())?;
            Ok(Self {
                audio,
                shared,
                reply: replies,
                quiet: whisper_active().then(super::QuietPickup::default),
            })
        }
    }

    impl StreamFeed for NeteaseStream {
        fn feed(&mut self, samples: &[f32]) -> Outcome<()> {
            if let Some(failure) = self.shared.failure() {
                return Err(failure);
            }
            let mut samples = samples.to_vec();
            if let Some(quiet) = &mut self.quiet {
                quiet.process(&mut samples);
            }
            self.audio
                .send(Feed::Samples(samples))
                .map_err(|_| "语音服务已停止".to_string())
        }

        fn finalize(&mut self) -> Outcome<String> {
            self.audio
                .send(Feed::Finish)
                .map_err(|_| "语音服务已停止".to_string())?;
            // 服务线程自己有 20 秒的终态上限，这里多留一点余量收结果。
            let deadline = Instant::now() + FINALIZE_TIMEOUT + Duration::from_secs(5);
            loop {
                match self.reply.recv_timeout(Duration::from_millis(100)) {
                    Ok(outcome) => return outcome,
                    Err(RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
                    Err(RecvTimeoutError::Timeout) => {
                        return Err("语音服务没有及时返回结果，请重试".into());
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err("语音服务已停止".into());
                    }
                }
            }
        }

        fn partial(&self) -> Partial {
            Partial {
                stable: self.shared.partial(),
                tentative: String::new(),
            }
        }
    }

    /// 实时流没建成或中途断了时的兜底：把整段录音补传给网易。在引擎线程上阻塞，
    /// `canceled` 为真就放弃。
    pub(crate) fn transcribe_whole(clip: &[f32], canceled: &dyn Fn() -> bool) -> Outcome<Heard> {
        if clip.is_empty() {
            return Ok(Heard::from(String::new()));
        }
        let (reply, replies) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        jobs()
            .send(Job::Whole {
                clip: clip.to_vec(),
                cancelled: cancelled.clone(),
                reply,
            })
            .map_err(|_| "语音服务没有启动".to_string())?;
        // 取票、按实时发送、再等终态都要时间：等待上限按录音时长放宽。
        let clip_ms = clip.len() as u64 * 1_000 / 16_000;
        let deadline = Instant::now()
            + FINALIZE_TIMEOUT
            + Duration::from_secs(60)
            + Duration::from_millis(clip_ms);
        loop {
            if canceled() {
                cancelled.store(true, Ordering::Release);
                return Err("transcription was abandoned".into());
            }
            match replies.recv_timeout(Duration::from_millis(100)) {
                Ok(outcome) => return outcome,
                Err(RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
                Err(RecvTimeoutError::Timeout) => {
                    cancelled.store(true, Ordering::Release);
                    return Err("语音服务没有及时返回结果，请重试".into());
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("语音服务已停止".into());
                }
            }
        }
    }

    /// 在调用线程上阻塞地做一次热词操作（UI 在工作线程里调它）。
    pub(crate) fn hot_words(action: super::HotAction) -> Outcome<Vec<super::HotWord>> {
        let (reply, replies) = mpsc::channel();
        http_jobs()
            .send(HttpJob::HotWords { action, reply })
            .map_err(|_| "语音服务没有启动".to_string())?;
        match replies.recv_timeout(Duration::from_secs(20)) {
            Ok(outcome) => outcome,
            Err(RecvTimeoutError::Timeout) => Err("语音服务没有及时返回结果，请重试".into()),
            Err(RecvTimeoutError::Disconnected) => Err("语音服务已停止".into()),
        }
    }

    /// 在调用线程上阻塞地拉取翻译目标语言列表（UI 在工作线程里调它）。
    pub(crate) fn take_last_generation() -> Option<super::GenerationMeta> {
        LAST_GENERATION
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
    }

    pub(crate) fn submit_correction(
        generation_id: String,
        operation_type: String,
        original_text: String,
        edited_text: String,
    ) {
        let _ = http_jobs().send(HttpJob::SubmitCorrection {
            generation_id,
            operation_type,
            original_text,
            edited_text,
        });
    }

    pub(crate) fn target_languages() -> Outcome<Vec<super::TargetLanguage>> {
        let (reply, replies) = mpsc::channel();
        http_jobs()
            .send(HttpJob::TargetLanguages { reply })
            .map_err(|_| "语音服务没有启动".to_string())?;
        match replies.recv_timeout(Duration::from_secs(20)) {
            Ok(outcome) => outcome,
            Err(RecvTimeoutError::Timeout) => Err("语音服务没有及时返回结果，请重试".into()),
            Err(RecvTimeoutError::Disconnected) => Err("语音服务已停止".into()),
        }
    }

    #[cfg(test)]
    mod punctuation_tests {
        use super::{spaces_for_punctuation, strip_trailing_period};

        #[test]
        fn trailing_period_removal_keeps_questions_exclamations_and_ellipsis() {
            assert_eq!(strip_trailing_period("你好。"), "你好");
            assert_eq!(strip_trailing_period("hello."), "hello");
            assert_eq!(strip_trailing_period("你好？"), "你好？");
            assert_eq!(strip_trailing_period("真的吗！"), "真的吗！");
            assert_eq!(strip_trailing_period("等等..."), "等等...");
            assert_eq!(strip_trailing_period("等等…"), "等等…");
        }

        #[test]
        fn punctuation_to_spaces_replaces_marks_and_collapses_spaces() {
            assert_eq!(spaces_for_punctuation("你好，世界。"), "你好 世界");
            assert_eq!(spaces_for_punctuation("一、二；三：四"), "一 二 三 四");
            assert_eq!(spaces_for_punctuation("Wait, what? Yes!"), "Wait what Yes");
            assert_eq!(spaces_for_punctuation("no punctuation"), "no punctuation");
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod service {
    use super::super::streaming::StreamFeed;
    use super::Partial;
    use crate::transcription::Heard;

    type Outcome<T> = std::result::Result<T, String>;

    pub(crate) fn enabled() -> bool {
        false
    }

    pub(crate) fn ensure_login() {}

    pub(crate) fn account_label() -> Option<String> {
        None
    }

    pub(crate) fn set_active_input_bluetooth(_is_bluetooth: bool) {}

    pub(crate) fn whisper_mode() -> bool {
        false
    }

    pub(crate) fn whisper_active() -> bool {
        false
    }

    pub(crate) fn set_whisper_mode(_on: bool) {}

    pub(crate) fn smart_polish() -> bool {
        true
    }

    pub(crate) fn set_smart_polish(_on: bool) {}

    pub(crate) fn large_hud() -> bool {
        false
    }

    pub(crate) fn hud_scale() -> f32 {
        1.0
    }

    pub(crate) fn set_large_hud(_on: bool) {}

    pub(crate) fn remove_trailing_period() -> bool {
        false
    }

    pub(crate) fn set_remove_trailing_period(_on: bool) {}

    pub(crate) fn punctuation_to_space() -> bool {
        false
    }

    pub(crate) fn set_punctuation_to_space(_on: bool) {}

    pub(crate) fn apply_punctuation_preferences(text: &str) -> String {
        text.to_string()
    }

    pub(crate) fn arm_mode(_mode: super::Mode) {}

    pub(crate) fn clear_mode() {}

    pub(crate) fn target_language() -> String {
        "en".to_string()
    }

    pub(crate) fn set_target_language(_code: &str) {}

    pub(crate) fn switch_account() -> Outcome<()> {
        Err("the speech service is only built for Windows".into())
    }

    pub(crate) struct NeteaseStream;

    impl NeteaseStream {
        pub(crate) fn open() -> Outcome<Self> {
            Err("the speech service is only built for Windows".into())
        }
    }

    impl StreamFeed for NeteaseStream {
        fn feed(&mut self, _samples: &[f32]) -> Outcome<()> {
            Err("the speech service is unavailable".into())
        }

        fn finalize(&mut self) -> Outcome<String> {
            Err("the speech service is unavailable".into())
        }

        fn partial(&self) -> Partial {
            Partial::default()
        }
    }

    pub(crate) fn transcribe_whole(
        _clip: &[f32],
        _canceled: &dyn Fn() -> bool,
    ) -> Outcome<Heard> {
        Err("the speech service is unavailable".into())
    }

    pub(crate) fn hot_words(_action: super::HotAction) -> Outcome<Vec<super::HotWord>> {
        Err("the speech service is only built for Windows".into())
    }

    pub(crate) fn take_last_generation() -> Option<super::GenerationMeta> {
        None
    }

    pub(crate) fn submit_correction(
        _generation_id: String,
        _operation_type: String,
        _original_text: String,
        _edited_text: String,
    ) {
    }

    pub(crate) fn target_languages() -> Outcome<Vec<super::TargetLanguage>> {
        Err("the speech service is only built for Windows".into())
    }
}

#[cfg(test)]
mod quiet_pickup_tests {
    use super::QuietPickup;

    #[test]
    fn quiet_speech_is_boosted_and_silence_is_gated() {
        let mut pickup = QuietPickup::default();
        let mut quiet: Vec<f32> = (0..6400)
            .map(|i| 0.01 * (i as f32 * 0.08).sin())
            .collect();
        pickup.process(&mut quiet);
        let tail_rms = (quiet[3200..]
            .iter()
            .map(|s| s * s)
            .sum::<f32>()
            / 3200.0)
            .sqrt();
        assert!(tail_rms > 0.035, "quiet speech boosted, rms={tail_rms}");

        let mut silent = vec![0.0f32; 640];
        let mut quiet_fresh = QuietPickup::default();
        quiet_fresh.process(&mut silent);
        assert!(silent.iter().all(|s| *s == 0.0));

        // 正常说话音量（RMS 约 0.05 >= 0.04）应保持 1x 直通，不过度放大
        let mut normal: Vec<f32> = (0..6400)
            .map(|i| 0.07 * (i as f32 * 0.08).sin())
            .collect();
        let orig_rms = (normal[3200..].iter().map(|s| s * s).sum::<f32>() / 3200.0).sqrt();
        let mut normal_pickup = QuietPickup::default();
        normal_pickup.process(&mut normal);
        let after_rms = (normal[3200..].iter().map(|s| s * s).sum::<f32>() / 3200.0).sqrt();
        assert!(
            (after_rms - orig_rms).abs() < 0.005,
            "normal speech should stay near 1x, orig={orig_rms}, after={after_rms}"
        );

        let mut loud: Vec<f32> = (0..640)
            .map(|i| 0.5 * (i as f32 * 0.08).sin())
            .collect();
        let mut fresh = QuietPickup::default();
        fresh.process(&mut loud);
        assert!(loud.iter().all(|s| s.abs() <= 1.0));
    }
}
