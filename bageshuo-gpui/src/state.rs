//! 应用状态：页面、筛选、设置与历史数据的读写入口。
//!
//! 所有磁盘访问都在本模块内完成，视图层只消费内存数据；
//! 任何读失败都降级为空列表 + 错误提示，不 panic。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use bageshuo_rs::config::{SettingsStore, SettingsV2};
use bageshuo_rs::history::{DisplayMode, HistoryEntry};
use bageshuo_rs::store::HistoryStore;
use bageshuo_rs::usage::{self, DayCount, UsageSummary};

/// 主导航页面。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Home,
    History,
    Usage,
    Vocabulary,
    Settings,
}

impl Page {
    pub fn label(self) -> &'static str {
        match self {
            Page::Home => "首页",
            Page::History => "历史",
            Page::Usage => "使用情况",
            Page::Vocabulary => "词典",
            Page::Settings => "设置",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Page::Home => "icons/mic.svg",
            Page::History => "icons/clock.svg",
            Page::Usage => "icons/gauge.svg",
            Page::Vocabulary => "icons/book.svg",
            Page::Settings => "icons/gear.svg",
        }
    }
}

/// 列表筛选。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Dictate,
    Translate,
}

impl Filter {
    pub fn label(self) -> &'static str {
        match self {
            Filter::All => "全部",
            Filter::Dictate => "口述",
            Filter::Translate => "翻译",
        }
    }

    pub fn matches(self, mode: DisplayMode) -> bool {
        match self {
            Filter::All => true,
            Filter::Dictate => mode == DisplayMode::Dictate,
            Filter::Translate => mode == DisplayMode::Translate,
        }
    }
}

/// 词典筛选。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VocabFilter {
    All,
    Manual,
    Auto,
}

impl VocabFilter {
    pub fn label(self) -> &'static str {
        match self {
            VocabFilter::All => "全部",
            VocabFilter::Manual => "手动添加",
            VocabFilter::Auto => "自动识别",
        }
    }

    pub const ALL: [VocabFilter; 3] = [VocabFilter::All, VocabFilter::Manual, VocabFilter::Auto];
}

/// 设置页可切换的开关。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toggle {
    AutoPaste,
    KeepHistory,
    RemoveTrailingPeriod,
    SmartPolish,
    InteractionSounds,
    WhisperMode,
    ShowLiveTranscript,
    LaunchAtStartup,
    DesktopPet,
    TestMode,
}

impl Toggle {
    pub const ALL: [Toggle; 10] = [
        Toggle::AutoPaste,
        Toggle::KeepHistory,
        Toggle::RemoveTrailingPeriod,
        Toggle::SmartPolish,
        Toggle::InteractionSounds,
        Toggle::WhisperMode,
        Toggle::ShowLiveTranscript,
        Toggle::LaunchAtStartup,
        Toggle::DesktopPet,
        Toggle::TestMode,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Toggle::AutoPaste => "自动粘贴",
            Toggle::KeepHistory => "保存历史",
            Toggle::RemoveTrailingPeriod => "移除结尾句号",
            Toggle::SmartPolish => "智能润色",
            Toggle::InteractionSounds => "提示音",
            Toggle::WhisperMode => "耳语模式",
            Toggle::ShowLiveTranscript => "实时字幕",
            Toggle::LaunchAtStartup => "开机自启",
            Toggle::DesktopPet => "桌面宠物",
            Toggle::TestMode => "测试模式",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Toggle::AutoPaste => "识别完成后自动粘贴到当前输入框",
            Toggle::KeepHistory => "历史记录仅保存在本地数据库",
            Toggle::RemoveTrailingPeriod => "口述结果结尾不保留句号",
            Toggle::SmartPolish => "使用大模型整理口语表达",
            Toggle::InteractionSounds => "开始与结束时播放提示音",
            Toggle::WhisperMode => "降低收音增益，适合安静环境",
            Toggle::ShowLiveTranscript => "录音时在浮层显示识别结果",
            Toggle::LaunchAtStartup => "登录系统后自动启动",
            Toggle::DesktopPet => "显示桌面上的小蜜蜂",
            Toggle::TestMode => "使用调试端口与测试环境",
        }
    }
}

/// 录音浮层状态。
#[derive(Debug, Clone, Default)]
pub struct Recorder {
    pub active: bool,
    /// 当前录音对应的动作（口述/翻译/问答），用于首页卡片高亮与结束判定。
    pub action: Option<bageshuo_rs::hotkey::HotkeyAction>,
    pub started_at: Option<Instant>,
    pub phase: String,
    pub partial: String,
    pub final_text: String,
    pub error: Option<String>,
    pub elapsed_ms: u64,
    /// 当前音频电平（归一化 RMS，0.0–1.0），驱动浮层实时波形。
    pub audio_rms: f32,
    /// 是否正在整理/生成结果（对应官方「思考中」状态）。
    pub processing: bool,
    /// 本次录音是否已检测到有效人声（用于判定「声音有点轻」）。
    pub heard_voice: bool,
    /// 用户是否手动关闭了「声音有点轻」提示卡片。
    pub quiet_dismissed: bool,
    /// 本次会话是否已播放结束提示音（避免 Finalizing 与 Finished 重复播放）。
    pub stop_sound_played: bool,
    /// 浮层点击复制后的短暂反馈标记。
    pub copied: bool,
}

impl Recorder {
    pub fn elapsed(&self) -> Duration {
        self.started_at
            .map(|t| t.elapsed())
            .unwrap_or(Duration::from_millis(self.elapsed_ms))
    }

    pub fn elapsed_label(&self) -> String {
        let secs = self.elapsed().as_secs();
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }

    /// 录音超过 2.5 秒仍未检测到有效人声时展示「声音有点轻」提示。
    pub fn should_show_quiet_tip(&self) -> bool {
        self.active
            && !self.processing
            && !self.heard_voice
            && !self.quiet_dismissed
            && self.partial.trim().is_empty()
            && self.elapsed() >= Duration::from_millis(2500)
    }
}

/// 快捷键配置目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyTarget {
    Polish,
    Translate,
    Ask,
}

/// 正在录制快捷键（替换当前绑定或追加一个）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeyRecording {
    pub target: HotkeyTarget,
    pub append: bool,
}

/// 播放开始/结束提示音（复刻原版正弦滑音）。
pub fn play_start_cue() {
    crate::sound::play_start();
}

pub fn play_stop_cue() {
    crate::sound::play_stop();
}

/// 同步系统开机自启项（Windows 写 `HKCU\...\Run`；其他平台无操作）。
pub fn sync_autostart(enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        const VALUE: &str = "BageShuo";
        let mut cmd = std::process::Command::new("reg");
        if enabled {
            let exe = std::env::current_exe().map_err(|e| format!("无法定位可执行文件：{e}"))?;
            let value = format!("\"{}\"", exe.to_string_lossy());
            cmd.args([
                "add", RUN_KEY, "/v", VALUE, "/t", "REG_SZ", "/d", &value, "/f",
            ]);
        } else {
            cmd.args(["delete", RUN_KEY, "/v", VALUE, "/f"]);
        }
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
        let status = cmd
            .status()
            .map_err(|e| format!("无法写入开机自启项：{e}"))?;
        if enabled && !status.success() {
            return Err(format!("写入开机自启项失败（退出码 {:?}）", status.code()));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
    }
    Ok(())
}

/// 应用模型。
pub struct AppModel {
    pub page: Page,
    pub filter: Filter,
    pub vocab_filter: VocabFilter,
    pub settings_store: SettingsStore,
    pub settings: SettingsV2,
    pub store: Option<HistoryStore>,
    pub entries: Vec<HistoryEntry>,
    pub load_error: Option<String>,
    pub account_name: String,
    pub avatar_initial: String,
    /// 是否已从原版配置读到登录态。
    pub logged_in: bool,
    pub week_characters: i64,
    /// 云端同步回来的本周字数（取与本地统计的较大值，保证云端多端字数一致）。
    pub cloud_week_characters: Option<i64>,
    /// 云端使用情况总览（`/api/v1/usage/overview`）。
    pub cloud_overview: Option<crate::runtime::CloudUsageOverview>,
    /// 云端同步回来的热词（手动添加 / 自动识别）。
    pub cloud_manual_words: Vec<String>,
    pub cloud_auto_words: Vec<String>,
    pub search_active: bool,
    pub search_query: String,
    /// 清空历史的二次确认（点击 ⋮ 第一次置位，第二次执行）。
    pub confirm_clear: bool,
    /// `Some` 表示正在输入新词（内容即输入框文字）。
    pub word_input: Option<String>,
    pub toast: Option<(String, Instant)>,
    pub recorder: Recorder,
    /// 正在录制快捷键的目标；`Some` 时下一次按键写入该快捷键。
    pub recording_hotkey: Option<HotkeyRecording>,
    /// 是否已配置转写凭据（BAGESHUO_SECRET）。
    pub credentials_ready: bool,
}

impl AppModel {
    /// 从默认数据目录加载；任何失败都降级。
    pub fn load() -> Self {
        let settings_store = SettingsStore::with_default_dir()
            .unwrap_or_else(|_| SettingsStore::with_dir(fallback_dir()));
        let settings = settings_store
            .load()
            .unwrap_or_else(|_| SettingsV2::default().sanitized());

        let mut model = Self {
            page: Page::Home,
            filter: Filter::All,
            vocab_filter: VocabFilter::All,
            settings_store,
            settings,
            store: None,
            entries: Vec::new(),
            load_error: None,
            account_name: "本地用户".to_string(),
            avatar_initial: "本".to_string(),
            logged_in: false,
            week_characters: 0,
            cloud_week_characters: None,
            cloud_overview: None,
            cloud_manual_words: Vec::new(),
            cloud_auto_words: Vec::new(),
            search_active: false,
            search_query: String::new(),
            confirm_clear: false,
            word_input: None,
            toast: None,
            recorder: Recorder::default(),
            recording_hotkey: None,
            // 签名凭据已内置于程序（与官方一致），默认开箱即用；环境变量仅用于覆盖。
            credentials_ready: true,
        };
        if !model.settings_store.settings_path().exists() {
            // 首次运行时把随机生成的 deviceId 立即落盘，保证 imei/abtest 跨启动稳定。
            let _ = model.settings_store.save(&model.settings);
        }
        model.refresh_account();
        model.open_store();
        model
    }

    /// 重新读取原版配置里的 `login` 登录态，并同步内存 `settings.extra` 中的登录凭据。
    ///
    /// 外部登录后配置会变化；若不回写内存，之后保存任意设置就会用旧 extra 覆盖磁盘上的新登录态。
    pub fn refresh_account(&mut self) {
        let raw = self.settings_store.load_raw_json();
        let login = bageshuo_rs::auth::LoginState::from_value(&raw);
        self.logged_in = login.is_logged_in();
        self.account_name = login.display_name();
        self.avatar_initial = login.initial();
        let extra = &mut self.settings.extra.0;
        for key in ["login", "accountSessionToken"] {
            match raw.get(key) {
                Some(value) => {
                    extra.insert(key.to_string(), value.clone());
                }
                None => {
                    extra.remove(key);
                }
            }
        }
    }

    /// 打开登录窗口（Windows 为按需 WebView2 登录窗，其它平台回退系统浏览器）。
    pub fn open_login(&mut self) {
        #[cfg(windows)]
        {
            match crate::login_window::start_login(
                self.settings_store.clone(),
                self.settings.device_id.clone(),
            ) {
                Ok(()) => self.toast("请在登录窗口完成登录"),
                Err(err) => self.toast(format!("无法打开登录窗口：{err}")),
            }
        }
        #[cfg(not(windows))]
        {
            match open_login_page() {
                Ok(()) => self.toast("已在浏览器打开登录页，登录后点击「刷新」同步状态"),
                Err(err) => self.toast(format!("无法打开浏览器：{err}")),
            }
        }
    }

    /// 处理登录窗口的最终结果。
    pub fn on_login_result(&mut self, result: crate::login_window::LoginResult) {
        match result {
            crate::login_window::LoginResult::Success { message, .. } => {
                self.refresh_account();
                self.toast(message);
            }
            crate::login_window::LoginResult::Failed(err) => {
                self.toast(format!("登录失败：{err}"));
            }
            crate::login_window::LoginResult::Cancelled => {
                self.toast("已取消登录");
            }
        }
    }

    /// 手动刷新登录态。
    pub fn refresh_account_with_feedback(&mut self) {
        self.refresh_account();
        if self.logged_in {
            self.toast(format!("已刷新账户：{}", self.account_name));
        } else {
            self.toast("尚未检测到登录态");
        }
    }

    /// 退出登录：清除配置中的 `login` 与 `accountSessionToken`，并同步清掉内存 extra。
    pub fn logout_account(&mut self) {
        match bageshuo_rs::auth::LoginState::clear(&self.settings_store) {
            Ok(()) => {
                crate::login_window::clear_login_data(&self.settings_store);
                let extra = &mut self.settings.extra.0;
                extra.remove("login");
                extra.remove("accountSessionToken");
                self.refresh_account();
                self.toast("已退出登录");
            }
            Err(err) => self.toast(format!("退出登录失败：{err}")),
        }
    }

    /// 当前生效的搜索关键词：搜索框关闭时恒为空，避免隐藏的旧关键词静默过滤其他页面。
    pub fn active_search_query(&self) -> &str {
        if self.search_active {
            self.search_query.trim()
        } else {
            ""
        }
    }

    /// 关闭搜索并清空关键词。
    pub fn close_search(&mut self) {
        self.search_active = false;
        self.search_query.clear();
    }

    fn open_store(&mut self) {
        let path: PathBuf = self.settings_store.history_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match HistoryStore::open(&path) {
            Ok(store) => {
                self.store = Some(store);
                self.reload_history();
                self.apply_retention();
            }
            Err(err) => {
                self.load_error = Some(format!("历史库打开失败：{err}"));
                self.entries.clear();
            }
        }
    }

    /// 重新读取历史（最近 500 条）。
    pub fn reload_history(&mut self) {
        let Some(store) = &self.store else {
            return;
        };
        let account = self.current_account_key(store);
        match store.list_history(&account, 500, 0) {
            Ok(rows) => {
                self.entries = rows.iter().map(HistoryEntry::from_row).collect();
                self.load_error = None;
            }
            Err(err) => {
                self.entries.clear();
                self.load_error = Some(format!("读取历史失败：{err}"));
            }
        }
        self.week_characters =
            week_characters(&self.entries).max(self.cloud_week_characters.unwrap_or(0));
    }

    /// 合并云端同步回来的使用总览、本周字数与热词词典。
    pub fn apply_cloud_sync(&mut self, data: crate::runtime::CloudSyncData) {
        if let Some(cloud_chars) = data.weekly_characters {
            self.cloud_week_characters = Some(cloud_chars);
            self.week_characters = self.week_characters.max(cloud_chars);
        }
        if let Some(ov) = data.overview {
            self.week_characters = self.week_characters.max(ov.weekly_chars);
            self.cloud_overview = Some(ov);
        }
        if !data.hot_words.is_empty() {
            let mut manual = Vec::new();
            let mut auto = Vec::new();
            for item in data.hot_words {
                if item.is_auto {
                    if !auto.iter().any(|w| w == &item.word) {
                        auto.push(item.word);
                    }
                } else if !manual.iter().any(|w| w == &item.word) {
                    manual.push(item.word);
                }
            }
            self.cloud_manual_words = manual;
            self.cloud_auto_words = auto;
        }
    }

    /// 历史表按 account 分区：优先用库中真实存在的账号，其次本地账号。
    fn current_account_key(&self, store: &HistoryStore) -> String {
        match store.any_account() {
            Ok(Some(account)) => account,
            _ => "legacy:account-local".to_string(),
        }
    }

    /// 当前筛选 + 搜索后的条目。
    pub fn visible_entries(&self) -> Vec<HistoryEntry> {
        let query = self.active_search_query().to_lowercase();
        self.entries
            .iter()
            .filter(|e| self.filter.matches(e.display_mode))
            .filter(|e| query.is_empty() || e.search_text().contains(&query))
            .cloned()
            .collect()
    }

    /// 今日条目（首页展示）。
    pub fn today_entries(&self) -> Vec<HistoryEntry> {
        self.entries
            .iter()
            .filter(|e| bageshuo_rs::history::day_label(e.sort_time) == "今天")
            .take(5)
            .cloned()
            .collect()
    }

    /// 使用情况汇总（跟随当前筛选）。
    pub fn summary(&self) -> UsageSummary {
        usage::summarize(&self.visible_entries())
    }

    /// 最近 86 天打卡。
    pub fn heatmap(&self) -> Vec<DayCount> {
        usage::daily_counts(&self.visible_entries(), 86)
    }

    pub fn streak(&self) -> i64 {
        usage::longest_streak(&self.entries)
    }

    /// 历史保留策略（天）；0 = 永久。
    pub fn retention_days(&self) -> i64 {
        self.settings.settings.history_retention_days
    }

    pub fn retention_label(&self) -> &'static str {
        match self.retention_days() {
            0 => "永久",
            30 => "1 个月",
            90 => "3 个月",
            365 => "1 年",
            _ => "自定义",
        }
    }

    /// 在 1 个月 → 3 个月 → 1 年 → 永久 之间循环并保存。
    pub fn cycle_retention(&mut self) {
        let next = match self.retention_days() {
            30 => 90,
            90 => 365,
            365 => 0,
            _ => 30,
        };
        self.settings.settings.history_retention_days = next;
        self.persist_settings();
        self.apply_retention();
        self.toast(format!("历史保留已设为 {}", self.retention_label()));
    }

    /// 批量删除超过保留期的历史（保留策略为永久时不删除）。
    ///
    /// 直接按时间条件清理 SQLite 全表，不受界面只展示最近 500 条的限制。
    pub fn apply_retention(&mut self) -> usize {
        let days = self.retention_days();
        if days <= 0 {
            return 0;
        }
        let cutoff = chrono::Local::now().timestamp_millis() - days * 86_400_000;
        let removed = match self.store.as_ref() {
            Some(store) => store.purge_before(cutoff).unwrap_or(0),
            None => return 0,
        };
        if removed > 0 {
            self.reload_history();
        }
        removed
    }

    pub fn delete_entry(&mut self, account: &str, id: &str) {
        if let Some(store) = &self.store {
            match store.delete_history(account, id) {
                Ok(()) => {
                    self.reload_history();
                    self.toast("已删除该条记录");
                }
                Err(err) => self.toast(format!("删除失败：{err}")),
            }
        }
    }

    pub fn clear_history(&mut self) {
        self.confirm_clear = false;
        if let Some(store) = &self.store {
            match store.clear_history() {
                Ok(()) => {
                    self.reload_history();
                    self.toast("已清空本地历史");
                }
                Err(err) => self.toast(format!("清空失败：{err}")),
            }
        }
    }

    /// 词典条目（从 `bookedWords` 按行/逗号拆分）。
    pub fn words(&self) -> Vec<String> {
        self.settings
            .settings
            .booked_words
            .split(['\n', ',', '，', '、'])
            .map(|w| w.trim().to_string())
            .filter(|w| !w.is_empty())
            .collect()
    }

    /// 词典筛选 + 搜索后的条目：合并本地 `bookedWords` 与云端热词（手动添加 + 自动识别）。
    pub fn visible_words(&self) -> Vec<String> {
        let query = self.active_search_query().to_lowercase();
        let mut all = Vec::new();
        let mut push_unique = |w: &str| {
            if !all.iter().any(|x: &String| x == w) {
                all.push(w.to_string());
            }
        };
        match self.vocab_filter {
            VocabFilter::All => {
                for w in &self.cloud_manual_words {
                    push_unique(w);
                }
                for w in &self.cloud_auto_words {
                    push_unique(w);
                }
                for w in self.words() {
                    push_unique(&w);
                }
            }
            VocabFilter::Manual => {
                for w in &self.cloud_manual_words {
                    push_unique(w);
                }
                for w in self.words() {
                    push_unique(&w);
                }
            }
            VocabFilter::Auto => {
                for w in &self.cloud_auto_words {
                    push_unique(w);
                }
            }
        }
        all.into_iter()
            .filter(|w| query.is_empty() || w.to_lowercase().contains(&query))
            .collect()
    }

    pub fn add_word(&mut self, word: &str) -> bool {
        let word = word.trim();
        if word.is_empty() || word.chars().count() > 32 {
            self.toast("词条需为 1–32 个字符");
            return false;
        }
        let mut words = self.words();
        if words.iter().any(|w| w == word) {
            self.toast("该词条已存在");
            return false;
        }
        words.push(word.to_string());
        self.settings.settings.booked_words = words.join("\n");
        self.persist_settings();
        self.toast("已添加词条");
        true
    }

    pub fn remove_word(&mut self, word: &str) {
        let mut words = self.words();
        words.retain(|w| w != word);
        self.settings.settings.booked_words = words.join("\n");
        self.persist_settings();
        self.toast("已删除词条");
    }

    /// 开关取值。
    pub fn toggle_value(&self, toggle: Toggle) -> bool {
        let s = &self.settings.settings;
        match toggle {
            Toggle::AutoPaste => s.auto_paste,
            Toggle::KeepHistory => s.keep_history,
            Toggle::RemoveTrailingPeriod => s.remove_trailing_period,
            Toggle::SmartPolish => s.smart_polish,
            Toggle::InteractionSounds => s.interaction_sounds,
            Toggle::WhisperMode => s.whisper_mode,
            Toggle::ShowLiveTranscript => s.show_live_transcript,
            Toggle::LaunchAtStartup => s.launch_at_startup,
            Toggle::DesktopPet => s.desktop_pet_enabled,
            Toggle::TestMode => s.test_mode_enabled,
        }
    }

    /// 切换开关并落盘。
    pub fn flip_toggle(&mut self, toggle: Toggle) {
        let next = !self.toggle_value(toggle);
        {
            let s = &mut self.settings.settings;
            match toggle {
                Toggle::AutoPaste => s.auto_paste = next,
                Toggle::KeepHistory => s.keep_history = next,
                Toggle::RemoveTrailingPeriod => s.remove_trailing_period = next,
                Toggle::SmartPolish => s.smart_polish = next,
                Toggle::InteractionSounds => s.interaction_sounds = next,
                Toggle::WhisperMode => s.whisper_mode = next,
                Toggle::ShowLiveTranscript => s.show_live_transcript = next,
                Toggle::LaunchAtStartup => s.launch_at_startup = next,
                Toggle::DesktopPet => s.desktop_pet_enabled = next,
                Toggle::TestMode => s.test_mode_enabled = next,
            }
        }
        if matches!(toggle, Toggle::LaunchAtStartup) {
            if let Err(err) = sync_autostart(next) {
                self.settings.settings.launch_at_startup = !next;
                self.persist_settings();
                self.toast(err);
                return;
            }
        }
        self.persist_settings();
    }

    /// 界面语言（仅影响展示，设置项本身持久化）。
    pub fn set_ui_language(&mut self, lang: &str) {
        self.settings.settings.ui_language = lang.to_string();
        self.persist_settings();
    }

    pub fn is_chinese(&self) -> bool {
        !self
            .settings
            .settings
            .ui_language
            .to_lowercase()
            .starts_with("en")
    }

    /// 开始录制快捷键：`append=false` 替换当前绑定，`true` 追加一个组合。
    pub fn start_hotkey_record(&mut self, target: HotkeyTarget, append: bool) {
        self.recording_hotkey = Some(HotkeyRecording { target, append });
        bageshuo_rs::hotkey::set_paused(true);
    }

    pub fn cancel_hotkey_record(&mut self) {
        self.recording_hotkey = None;
        bageshuo_rs::hotkey::set_paused(false);
    }

    /// 把录制到的快捷键写入设置并落盘；成功返回 `true`（调用方负责重载热键监听）。
    pub fn apply_hotkey(&mut self, combo: &str) -> bool {
        bageshuo_rs::hotkey::set_paused(false);
        let Some(recording) = self.recording_hotkey.take() else {
            return false;
        };
        if let Err(err) = bageshuo_rs::hotkey::KeyCombo::parse(combo) {
            self.toast(format!("快捷键无效：{err}"));
            return false;
        }
        let mut rejected: Option<String> = None;
        {
            let s = &mut self.settings.settings;
            let (single, list) = match recording.target {
                HotkeyTarget::Polish => (&mut s.polish_hotkey, &mut s.polish_hotkeys),
                HotkeyTarget::Translate => (&mut s.translate_hotkey, &mut s.translate_hotkeys),
                HotkeyTarget::Ask => (&mut s.ask_hotkey, &mut s.ask_hotkeys),
            };
            if recording.append {
                if list.iter().any(|k| k.trim().eq_ignore_ascii_case(combo)) {
                    rejected = Some("该快捷键已存在".to_string());
                } else if list.len() >= 4 {
                    rejected = Some("最多绑定 4 个快捷键".to_string());
                } else {
                    list.push(combo.to_string());
                    if single.trim().is_empty() {
                        *single = combo.to_string();
                    }
                }
            } else {
                *single = combo.to_string();
                *list = vec![combo.to_string()];
            }
        }
        if let Some(message) = rejected {
            self.toast(message);
            return false;
        }
        self.persist_settings();
        self.toast(format!("快捷键已设为 {}", combo));
        true
    }

    pub fn persist_settings(&mut self) {
        if let Err(err) = self.settings_store.save(&self.settings) {
            self.toast(format!("设置保存失败：{err}"));
        }
    }

    pub fn toast(&mut self, message: impl Into<String>) {
        self.toast = Some((message.into(), Instant::now()));
    }

    /// 3 秒后自动消失的提示。
    pub fn toast_message(&mut self) -> Option<String> {
        match &self.toast {
            Some((msg, at)) if at.elapsed() < Duration::from_secs(3) => Some(msg.clone()),
            Some(_) => {
                self.toast = None;
                None
            }
            None => None,
        }
    }
}

/// 极少数环境拿不到配置目录时的兜底（当前目录下的数据文件夹）。
fn fallback_dir() -> PathBuf {
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("bageshuo-data")
}

/// 打开系统默认浏览器访问登录页。
#[cfg_attr(windows, allow(dead_code))]
pub fn open_login_page() -> std::io::Result<()> {
    let url = bageshuo_rs::auth::LOGIN_PAGE_URL;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW：避免 GUI 子系统下启动 cmd 时闪出黑色控制台窗口。
        std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .creation_flags(0x0800_0000)
            .spawn()
            .map(|_| ())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(url)
            .spawn()
            .map(|_| ())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map(|_| ())
    }
}

/// 本周（周一 0 点起）录入字符数。
fn week_characters(entries: &[HistoryEntry]) -> i64 {
    use chrono::{Datelike, Local, TimeZone};
    let now = Local::now();
    let weekday = now.weekday().num_days_from_monday() as i64;
    let today_start = now
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).single())
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0);
    let week_start = today_start - weekday * 86_400_000;
    entries
        .iter()
        .filter(|e| e.sort_time >= week_start)
        .map(|e| e.characters.max(0))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use bageshuo_rs::store::demo_history_row;

    fn model_in(dir: &std::path::Path) -> AppModel {
        AppModel {
            page: Page::Home,
            filter: Filter::All,
            vocab_filter: VocabFilter::All,
            settings_store: SettingsStore::with_dir(dir),
            settings: SettingsV2::default(),
            store: Some(HistoryStore::open(dir.join("h.sqlite3")).expect("store")),
            entries: Vec::new(),
            load_error: None,
            account_name: "测试".into(),
            avatar_initial: "测".into(),
            logged_in: false,
            week_characters: 0,
            cloud_week_characters: None,
            cloud_overview: None,
            cloud_manual_words: Vec::new(),
            cloud_auto_words: Vec::new(),
            search_active: false,
            search_query: String::new(),
            confirm_clear: false,
            word_input: None,
            toast: None,
            recorder: Recorder::default(),
            recording_hotkey: None,
            credentials_ready: false,
        }
    }

    #[test]
    fn words_roundtrip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut m = model_in(dir.path());
        assert!(m.words().is_empty());
        assert!(m.add_word("叭哥说"));
        assert!(!m.add_word("叭哥说"), "重复词条应被拒绝");
        assert_eq!(m.words(), vec!["叭哥说".to_string()]);
        m.remove_word("叭哥说");
        assert!(m.words().is_empty());
    }

    #[test]
    fn filter_and_search() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut m = model_in(dir.path());
        let mut row = demo_history_row("acct");
        row.characters = 6;
        m.store
            .as_ref()
            .expect("store")
            .upsert_history(&row)
            .expect("insert");
        m.reload_history();
        assert_eq!(m.entries.len(), 1);
        m.filter = Filter::Translate;
        assert!(m.visible_entries().is_empty());
        m.filter = Filter::All;
        m.search_active = true;
        m.search_query = "演示".into();
        assert_eq!(m.visible_entries().len(), 1);
        m.search_query = "不存在".into();
        assert!(m.visible_entries().is_empty());
        // 关闭搜索后不再受旧关键词过滤（即使关键词没清）。
        m.close_search();
        assert_eq!(m.visible_entries().len(), 1);
        m.search_active = false;
        m.search_query = "不存在".into();
        assert_eq!(m.visible_entries().len(), 1, "搜索未激活时不应用关键词");
    }

    #[test]
    fn logout_clears_in_memory_login_and_refresh_syncs_disk() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut m = model_in(dir.path());
        let raw = r#"{
            "login": {"loggedIn": true, "account": "13800000000", "nickname": "小明", "pci": "SECRET"},
            "accountSessionToken": "TOKEN",
            "history": {"cursor": 1}
        }"#;
        std::fs::write(m.settings_store.settings_path(), raw).expect("seed");
        m.refresh_account();
        assert!(m.logged_in);
        assert_eq!(m.settings.extra.0["login"]["pci"], "SECRET");
        assert_eq!(m.settings.extra.0["accountSessionToken"], "TOKEN");

        // 退出后内存 extra 同步清掉，随后保存设置不会把登录态写回。
        m.logout_account();
        assert!(!m.logged_in);
        assert!(m.settings.extra.0.get("login").is_none());
        assert!(m.settings.extra.0.get("accountSessionToken").is_none());
        m.persist_settings();
        let root = m.settings_store.load_raw_json();
        assert!(root.get("login").is_none());
        assert!(root.get("accountSessionToken").is_none());

        // 外部重新登录后刷新会把新凭据同步进内存，再保存设置不会覆盖掉。
        std::fs::write(m.settings_store.settings_path(), raw).expect("seed again");
        m.refresh_account();
        assert!(m.logged_in);
        m.persist_settings();
        let root = m.settings_store.load_raw_json();
        assert_eq!(root["login"]["nickname"], "小明");
        assert_eq!(root["login"]["pci"], "SECRET");
        assert_eq!(root["accountSessionToken"], "TOKEN");
    }

    #[test]
    fn retention_cycles_and_labels() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut m = model_in(dir.path());
        m.settings.settings.history_retention_days = 30;
        assert_eq!(m.retention_label(), "1 个月");
        m.cycle_retention();
        assert_eq!(m.retention_days(), 90);
        m.cycle_retention();
        assert_eq!(m.retention_days(), 365);
        m.cycle_retention();
        assert_eq!(m.retention_days(), 0);
        assert_eq!(m.retention_label(), "永久");
        m.cycle_retention();
        assert_eq!(m.retention_days(), 30);
    }

    #[test]
    fn toggles_flip_and_persist() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut m = model_in(dir.path());
        assert!(m.toggle_value(Toggle::AutoPaste));
        m.flip_toggle(Toggle::AutoPaste);
        assert!(!m.toggle_value(Toggle::AutoPaste));
        let reloaded = m.settings_store.load().expect("load");
        assert!(!reloaded.settings.auto_paste, "开关应落盘");
    }
}
