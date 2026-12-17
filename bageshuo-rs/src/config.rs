//! 配置层：读写 `bageshuo-settings-v2.json`。
//!
//! 防御性要点：
//! - 所有字段都有 `serde(default)` 兜底，缺字段/旧版本配置不会导致解析失败。
//! - 未知字段被忽略，兼容未来版本新增键。
//! - 写入采用「临时文件 + fsync + 原子 rename」，避免中途崩溃损坏原配置。
//! - 目录不存在时自动创建；凭据类字段（PCI/PC/token）不建模、**不落日志**。

use std::path::{Path, PathBuf};

use crate::error::{BsError, Result};

/// 应用数据目录名（与原程序一致，保证迁移兼容）。
pub const APP_DIR_NAME: &str = "com.bageshuo";
/// 设置文件名（原名保持不变）。
pub const SETTINGS_FILE_NAME: &str = "bageshuo-settings-v2.json";
/// 历史库文件名。
pub const HISTORY_FILE_NAME: &str = "bageshuo-history.sqlite3";
/// store 文件名。
pub const STORE_FILE_NAME: &str = "bageshuo-store.json";

/// `settings` 内的 32 项用户设置，全部带默认值（camelCase 对齐原 JSON）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub theme: String,
    pub ui_language: String,
    pub polish_hotkey: String,
    pub translate_hotkey: String,
    pub ask_hotkey: String,
    pub polish_hotkeys: Vec<String>,
    pub translate_hotkeys: Vec<String>,
    pub ask_hotkeys: Vec<String>,
    pub asr_lang: String,
    pub booked_words: String,
    pub target_language: String,
    pub auto_paste: bool,
    pub smart_polish: bool,
    pub remove_trailing_period: bool,
    pub keep_history: bool,
    pub history_retention_days: i64,
    pub show_dictation_result: bool,
    pub show_translation_result: bool,
    pub show_live_transcript: bool,
    /// 桌面宠物默认关闭（实测 desktopPetEnabled=false，懒加载对象）
    pub desktop_pet_enabled: bool,
    pub desktop_pet_size: u32,
    pub desktop_pet_appearance: String,
    pub launch_at_startup: bool,
    pub hide_main_window_on_startup: bool,
    pub microphone_device_id: String,
    pub interaction_sounds: bool,
    pub mute_other_audio_during_input: bool,
    pub whisper_mode: bool,
    pub show_in_dock: bool,
    pub test_mode_enabled: bool,
    pub realtime_server_base_url: String,
    pub realtime_websocket_url: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "system".to_string(),
            ui_language: "zh-CN".to_string(),
            polish_hotkey: "RightAlt".into(),
            translate_hotkey: "RightAlt+Shift".into(),
            ask_hotkey: "RightAlt+Space".into(),
            polish_hotkeys: vec!["RightAlt".into()],
            translate_hotkeys: vec!["RightAlt+Shift".into()],
            ask_hotkeys: vec!["RightAlt+Space".into()],
            asr_lang: "zh-CN".into(),
            booked_words: String::new(),
            target_language: "en".into(),
            auto_paste: true,
            smart_polish: false,
            remove_trailing_period: false,
            keep_history: true,
            history_retention_days: 30,
            show_dictation_result: true,
            show_translation_result: true,
            show_live_transcript: true,
            desktop_pet_enabled: false,
            desktop_pet_size: 120,
            desktop_pet_appearance: "bage-pixel".into(),
            launch_at_startup: false,
            hide_main_window_on_startup: false,
            microphone_device_id: String::new(),
            interaction_sounds: true,
            mute_other_audio_during_input: false,
            whisper_mode: false,
            show_in_dock: false,
            test_mode_enabled: false,
            realtime_server_base_url: "https://dict-typeless.youdao.com".into(),
            realtime_websocket_url: "wss://dict-typeless.youdao.com/ws/v1/realtime".into(),
        }
    }
}

impl Settings {
    /// 防御性校验：修正越界值，保证运行时不出现非法状态。
    pub fn sanitize(&mut self) {
        if !(0..=3650).contains(&self.history_retention_days) {
            self.history_retention_days = 30;
        }
        if !(64..=512).contains(&self.desktop_pet_size) {
            self.desktop_pet_size = 120;
        }
        if self.asr_lang.trim().is_empty() {
            self.asr_lang = "zh-CN".into();
        }
        if self.realtime_websocket_url.trim().is_empty() {
            self.realtime_websocket_url = "wss://dict-typeless.youdao.com/ws/v1/realtime".into();
        }
        // 热键列表为空时回退到单键，避免运行时无热键可用
        if self.polish_hotkeys.is_empty() {
            self.polish_hotkeys.push(self.polish_hotkey.clone());
        }
    }
}

/// 配置根对象（对应 `bageshuo-settings-v2.json`）。未知字段忽略，缺字段走默认。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SettingsV2 {
    pub settings: Settings,
    pub install_channel: String,
    pub device_id: String,
    pub legacy_installation: bool,
    pub recorder_shortcut_tip_shown: bool,
}

impl Default for SettingsV2 {
    fn default() -> Self {
        Self {
            settings: Settings::default(),
            install_channel: "official".into(),
            device_id: uuid::Uuid::new_v4().to_string(),
            legacy_installation: false,
            recorder_shortcut_tip_shown: false,
        }
    }
}

impl SettingsV2 {
    /// 载入后统一做防御性清洗。
    pub fn sanitized(mut self) -> Self {
        self.settings.sanitize();
        if self.device_id.trim().is_empty() {
            self.device_id = uuid::Uuid::new_v4().to_string();
        }
        self
    }
}

/// 跨平台的配置存储。负责路径解析、原子读写与备份。
#[derive(Debug, Clone)]
pub struct SettingsStore {
    data_dir: PathBuf,
}

impl SettingsStore {
    /// 使用跨平台默认数据目录（`dirs::config_dir()/com.bageshuo`）。
    /// Windows 上等价于 `%APPDATA%\com.bageshuo`，与原程序一致。
    pub fn with_default_dir() -> Result<Self> {
        let base = dirs::config_dir()
            .ok_or_else(|| BsError::Config("无法确定系统配置目录".into()))?;
        Ok(Self { data_dir: base.join(APP_DIR_NAME) })
    }

    /// 使用显式目录（测试 / 自定义迁移路径）。
    pub fn with_dir(data_dir: impl Into<PathBuf>) -> Self {
        Self { data_dir: data_dir.into() }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn settings_path(&self) -> PathBuf {
        self.data_dir.join(SETTINGS_FILE_NAME)
    }

    pub fn history_path(&self) -> PathBuf {
        self.data_dir.join(HISTORY_FILE_NAME)
    }

    /// 读取配置；文件不存在时返回已清洗的默认值（首次运行友好）。
    pub fn load(&self) -> Result<SettingsV2> {
        let path = self.settings_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                if text.trim().is_empty() {
                    return Ok(SettingsV2::default().sanitized());
                }
                let parsed: SettingsV2 = serde_json::from_str(&text).map_err(|e| {
                    BsError::Config(format!("解析 {} 失败: {}", path.display(), e))
                })?;
                Ok(parsed.sanitized())
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Ok(SettingsV2::default().sanitized())
            }
            Err(e) => Err(BsError::Io(e)),
        }
    }

    /// 原子写入：写临时文件 → fsync → rename。避免半写入损坏配置。
    pub fn save(&self, cfg: &SettingsV2) -> Result<()> {
        std::fs::create_dir_all(&self.data_dir)?;
        let target = self.settings_path();
        let tmp = target.with_extension("json.tmp");
        let mut cfg = cfg.clone();
        cfg.settings.sanitize();

        let text = serde_json::to_string_pretty(&cfg)?;
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(text.as_bytes())?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, &target).map_err(|e| {
            BsError::Io(e)
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let s = Settings::default();
        assert_eq!(s.theme, "system");
        assert!(!s.desktop_pet_enabled, "desktop pet 默认应关闭");
        assert!(s.auto_paste);
        assert_eq!(s.history_retention_days, 30);
    }

    #[test]
    fn sanitize_clamps_out_of_range() {
        let mut s = Settings::default();
        s.history_retention_days = -5;
        s.desktop_pet_size = 9999;
        s.asr_lang.clear();
        s.sanitize();
        assert_eq!(s.history_retention_days, 30);
        assert_eq!(s.desktop_pet_size, 120);
        assert_eq!(s.asr_lang, "zh-CN");
    }

    #[test]
    fn deserialize_partial_json_fills_defaults() {
        let json = r#"{"settings":{"keepHistory":false,"historyRetentionDays":7}}"#;
        let file: SettingsV2 = serde_json::from_str(json).expect("test json");
        assert!(!file.settings.keep_history);
        assert_eq!(file.settings.history_retention_days, 7);
        assert_eq!(file.settings.asr_lang, "zh-CN");
        assert!(!file.settings.desktop_pet_enabled);
    }

    #[test]
    fn credentials_not_modeled_or_serialized() {
        let json = r#"{"settings":{},"login":{"pci":"SECRET_SHOULD_NOT_BE_COPIED"}}"#;
        let file: SettingsV2 = serde_json::from_str(json).expect("test json");
        let serialized = serde_json::to_string(&file).expect("serialize");
        assert!(!serialized.contains("SECRET_SHOULD_NOT_BE_COPIED"));
    }

    #[test]
    fn load_missing_file_returns_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = SettingsStore::with_dir(dir.path());
        let cfg = store.load().expect("load");
        assert_eq!(cfg.settings.asr_lang, "zh-CN");
        assert!(!cfg.settings.desktop_pet_enabled);
    }

    #[test]
    fn save_then_load_roundtrip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = SettingsStore::with_dir(dir.path());
        let mut cfg = SettingsV2::default();
        cfg.settings.keep_history = false;
        cfg.settings.history_retention_days = 90;
        store.save(&cfg).expect("save");
        let loaded = store.load().expect("load");
        assert!(!loaded.settings.keep_history);
        assert_eq!(loaded.settings.history_retention_days, 90);
    }

    #[test]
    fn corrupt_json_is_reported_not_panicked() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = SettingsStore::with_dir(dir.path());
        std::fs::write(store.settings_path(), "{not valid json").expect("write");
        assert!(store.load().is_err());
    }
}
