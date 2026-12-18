//! 后台运行时：tokio 运行时 + 全局热键监听，把听写链路的事件转发给 UI 线程。
//!
//! UI 线程通过 [`Runtime::events`] 轮询 [`UiEvent`]，不直接接触网络/音频线程。
//! 听写在常驻工作线程（current-thread 运行时）里串行执行，复用 HTTP 连接池与 SQLite 连接，
//! 不再每次按下热键都新建线程 / Tokio 运行时 / ApiClient / SQLite。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use bageshuo_rs::account::AccountSession;
use bageshuo_rs::api::client::{ApiClient, DEFAULT_BASE_URL, ENV_BASE_URL, ENV_COOKIE, ENV_TOKEN};
use bageshuo_rs::config::{SettingsStore, SettingsV2};
use bageshuo_rs::hotkey::{HotkeyAction, HotkeyBindings, HotkeyEvent, HotkeyListener};
use bageshuo_rs::pipeline::{run_dictation_with_session, PipelineConfig, PipelineUpdate};
use bageshuo_rs::protocol::ticket::{RequestMeta, SignContext};
use bageshuo_rs::protocol::ws::Operation;
use bageshuo_rs::realtime::RealtimeSession;
use bageshuo_rs::store::HistoryStore;

/// 云端同步回来的单条热词。
#[derive(Debug, Clone)]
pub struct CloudHotWord {
    pub word: String,
    pub is_auto: bool,
}

/// 云端使用情况汇总（对齐官方 `/api/v1/usage/overview`）。
#[derive(Debug, Clone, Default)]
pub struct CloudUsageOverview {
    pub weekly_chars: i64,
    pub weekly_dictate_chars: i64,
    pub weekly_translate_chars: i64,
    pub total_chars: i64,
    pub total_duration_ms: i64,
    pub completed_count: i64,
    pub avg_speed: i64,
    pub speed_improvement_pct: i64,
    pub active_days: i64,
    pub longest_streak: i64,
    /// `(YYYY-MM-DD, chars)` 每日打卡计数。
    pub daily: Vec<(String, i64)>,
}

/// 启动或登录后从云端同步的账号数据（使用总览 + 本周字数 + 云端热词）。
#[derive(Debug, Clone, Default)]
pub struct CloudSyncData {
    pub weekly_characters: Option<i64>,
    pub overview: Option<CloudUsageOverview>,
    pub hot_words: Vec<CloudHotWord>,
}

/// 后台推送给 UI 的事件。
#[derive(Debug)]
pub enum UiEvent {
    /// 热键按下，开始一次听写。
    Started { action: HotkeyAction },
    /// 听写链路进度。
    Update(PipelineUpdate),
    /// 本次听写结束（成功给 output，失败给 error）。
    Finished {
        output: Option<String>,
        error: Option<String>,
    },
    /// 云端信息同步完成（使用情况总览、本周字数、热词词典）。
    CloudSynced(CloudSyncData),
}

/// 短按/长按分界阈值：按住短于 400ms 松开进入免手持（再次短按结束）；长于 400ms 松开即结束。
const TAP_THRESHOLD: Duration = Duration::from_millis(400);

/// 正在进行的会话控制句柄。
struct Active {
    action: HotkeyAction,
    stop: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    pressed_at: std::time::Instant,
    /// 是否处于「短按开始、再次短按结束」免手持锁定态。
    latched: bool,
}

/// 串行听写任务（交给常驻工作线程）。
struct Job {
    settings_store: SettingsStore,
    action: HotkeyAction,
    target_window: Option<isize>,
    stop: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    ui_update: mpsc::Sender<UiEvent>,
    ui_final: mpsc::Sender<UiEvent>,
    active: Arc<Mutex<Option<Active>>>,
}

/// 工作线程任务类型：语音听写或云端信息同步。
enum WorkerTask {
    Dictate(Job),
    SyncCloud(SettingsStore),
}

/// 后台运行时句柄（持有 tokio 运行时与热键监听器生命周期）。
pub struct Runtime {
    /// UI 线程轮询事件用。
    pub events: Arc<Mutex<mpsc::Receiver<UiEvent>>>,
    /// 热键不可用时的提示（非 Windows 或安装失败）。
    pub hotkey_error: Option<String>,
    active: Arc<Mutex<Option<Active>>>,
    /// 工作线程任务发送端（供登录后主动触发云端同步）。
    worker_tx: Option<mpsc::Sender<WorkerTask>>,
    /// 热键事件发送端（重装监听器时复用）。
    hk_tx: Option<tokio::sync::mpsc::UnboundedSender<HotkeyEvent>>,
    listener: Option<HotkeyListener>,
    _tokio: Option<tokio::runtime::Runtime>,
}

/// 从设置构造热键绑定：优先使用列表，列表为空时回退到单键字符串。
fn bindings_from_settings(settings: &SettingsV2) -> bageshuo_rs::Result<HotkeyBindings> {
    let s = &settings.settings;
    let pick = |list: &[String], single: &str| -> Vec<String> {
        let items: Vec<String> = list
            .iter()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
            .collect();
        if items.is_empty() {
            vec![single.to_string()]
        } else {
            items
        }
    };
    HotkeyBindings::from_settings_lists(
        &pick(&s.polish_hotkeys, &s.polish_hotkey),
        &pick(&s.translate_hotkeys, &s.translate_hotkey),
        &pick(&s.ask_hotkeys, &s.ask_hotkey),
    )
}

/// 解析 API 根地址与登录 Token / Cookie：
/// 环境变量优先；其次配置里的 `realtimeServerBaseUrl` 与 `accountSessionToken`；
/// Cookie 来自 `BAGESHUO_COOKIE` 或配置的 `login.cookies`（真实网关按 Cookie 鉴权）。
fn resolve_api_config(
    settings: &SettingsV2,
    env_base: Option<String>,
    env_token: Option<String>,
) -> (String, Option<String>) {
    let env_base = env_base
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let configured_base = settings.settings.realtime_server_base_url.trim();
    let base = env_base
        .or_else(|| (!configured_base.is_empty()).then(|| configured_base.to_string()))
        .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());

    let env_token = env_token
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let configured_token = settings
        .extra
        .0
        .get("accountSessionToken")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    (base, env_token.or(configured_token))
}

fn install_listener(
    settings: &SettingsV2,
    tx: tokio::sync::mpsc::UnboundedSender<HotkeyEvent>,
) -> (Option<HotkeyListener>, Option<String>) {
    let fallback = || {
        HotkeyBindings::from_settings("RightAlt", "RightAlt+Shift", "RightAlt+Space")
            .expect("默认热键合法")
    };
    match bindings_from_settings(settings) {
        Ok(bindings) => match HotkeyListener::install(bindings, tx) {
            Ok(listener) => (Some(listener), None),
            Err(err) => (None, Some(format!("全局热键不可用：{err}"))),
        },
        Err(err) => match HotkeyListener::install(fallback(), tx) {
            Ok(listener) => (
                Some(listener),
                Some(format!("热键配置无效，已回退默认：{err}")),
            ),
            Err(install_err) => (
                None,
                Some(format!(
                    "热键配置无效（{err}），且默认热键不可用：{install_err}"
                )),
            ),
        },
    }
}

impl Runtime {
    /// 启动后台运行时；任何失败都降级（热键不可用时仅记录提示）。
    pub fn start(settings_store: SettingsStore, settings: &SettingsV2) -> Self {
        let (events_tx, events_rx) = mpsc::channel();
        let active: Arc<Mutex<Option<Active>>> = Arc::new(Mutex::new(None));

        let tokio_rt = match tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("bageshuo-rt")
            .build()
        {
            Ok(rt) => rt,
            Err(err) => {
                return Self {
                    events: Arc::new(Mutex::new(events_rx)),
                    hotkey_error: Some(format!("后台运行时启动失败：{err}")),
                    active,
                    worker_tx: None,
                    hk_tx: None,
                    listener: None,
                    _tokio: None,
                };
            }
        };

        // 常驻听写工作线程：拥有自己的 current-thread 运行时，串行消费听写与同步任务。
        // HistoryStore 内部含 `RefCell`（!Sync），放在独立线程里可以跨任务复用连接；
        // 同时复用并保活 WebSocket 长连接（预热 + 15s 心跳），省去每次按键取票与握手耗时。
        let (task_tx, task_rx) = mpsc::channel::<WorkerTask>();
        let warmup_settings = settings_store.clone();
        let sync_ui_tx = events_tx.clone();
        let worker = std::thread::Builder::new()
            .name("bageshuo-dictation".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(err) => {
                        while let Ok(task) = task_rx.recv() {
                            if let WorkerTask::Dictate(job) = task {
                                finish_job(
                                    &job,
                                    UiEvent::Finished {
                                        output: None,
                                        error: Some(format!("听写运行时启动失败：{err}")),
                                    },
                                );
                            }
                        }
                        return;
                    }
                };
                let mut state = WorkerState::default();
                // 启动时静默同步云端使用总览与热词，并预热一条 WS 长连接（仅在已登录时执行）。
                rt.block_on(async {
                    if let Some(data) = sync_cloud_data(&warmup_settings, &mut state).await {
                        let _ = sync_ui_tx.send(UiEvent::CloudSynced(data));
                    }
                    prewarm_session(&warmup_settings, &mut state).await;
                });
                loop {
                    match task_rx.recv_timeout(Duration::from_secs(15)) {
                        Ok(WorkerTask::SyncCloud(store)) => {
                            rt.block_on(async {
                                if let Some(data) = sync_cloud_data(&store, &mut state).await {
                                    let _ = sync_ui_tx.send(UiEvent::CloudSynced(data));
                                }
                                if state.session.is_none() {
                                    prewarm_session(&store, &mut state).await;
                                }
                            });
                        }
                        Ok(WorkerTask::Dictate(job)) => {
                            let outcome = rt.block_on(execute(
                                &job.settings_store,
                                &mut state,
                                job.action,
                                job.target_window,
                                job.stop.clone(),
                                job.cancel.clone(),
                                job.ui_update.clone(),
                            ));
                            let succeeded = matches!(
                                &outcome,
                                UiEvent::Finished {
                                    output: Some(_),
                                    error: None
                                }
                            );
                            finish_job(&job, outcome);
                            // 通知 UI 完成后，在后台排空服务端 audio.stored / utterance.completed 尾包，
                            // 确保下一句复用该 WS 时不会遇到 UTTERANCE_ALREADY_ACTIVE。
                            if let Some(session) = state.session.as_mut() {
                                let clean = rt
                                    .block_on(session.drain_until_idle(Duration::from_millis(800)));
                                if !clean {
                                    state.session = None;
                                    rt.block_on(prewarm_session(&job.settings_store, &mut state));
                                }
                            }
                            if succeeded {
                                if let Some(data) =
                                    rt.block_on(sync_cloud_data(&job.settings_store, &mut state))
                                {
                                    let _ = sync_ui_tx.send(UiEvent::CloudSynced(data));
                                }
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            // 空闲期间发送 ping 并检查服务端是否已 4001 断开；断开则清理。
                            if let Some(session) = state.session.as_mut() {
                                let ok = rt.block_on(session.keepalive_ping());
                                if !ok {
                                    state.session = None;
                                }
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            });
        let worker_tx = match worker {
            Ok(_handle) => Some(task_tx),
            Err(_) => None,
        };
        let worker_tx_for_dispatcher = worker_tx.clone();

        let (hk_tx, mut hk_rx) = tokio::sync::mpsc::unbounded_channel();
        let (listener, hotkey_error) = install_listener(settings, hk_tx.clone());

        let active_for_dispatcher = active.clone();
        let events_for_dispatcher = events_tx;
        tokio_rt.spawn(async move {
            while let Some(event) = hk_rx.recv().await {
                match event {
                    HotkeyEvent::Pressed(action) => {
                        let mut guard = match active_for_dispatcher.lock() {
                            Ok(g) => g,
                            Err(_) => continue,
                        };
                        if let Some(active) = guard.as_ref() {
                            // 免手持（短按开始）状态下再次按下热键 → 立即结束录音。
                            if active.latched {
                                active.stop.store(true, Ordering::SeqCst);
                            }
                            continue;
                        }
                        let stop = Arc::new(AtomicBool::new(false));
                        let cancel = Arc::new(AtomicBool::new(false));
                        *guard = Some(Active {
                            action,
                            stop: stop.clone(),
                            cancel: cancel.clone(),
                            pressed_at: std::time::Instant::now(),
                            latched: false,
                        });
                        drop(guard);

                        // 在通知 UI 弹出悬浮窗之前先记录外部前台窗口句柄，供自动粘贴做焦点兜底。
                        let target_window = bageshuo_rs::clipboard::capture_foreground_window();
                        let _ = events_for_dispatcher.send(UiEvent::Started { action });
                        let job = Job {
                            settings_store: settings_store.clone(),
                            action,
                            target_window,
                            stop,
                            cancel,
                            ui_update: events_for_dispatcher.clone(),
                            ui_final: events_for_dispatcher.clone(),
                            active: active_for_dispatcher.clone(),
                        };
                        match worker_tx_for_dispatcher
                            .as_ref()
                            .and_then(|tx| tx.send(WorkerTask::Dictate(job)).ok())
                        {
                            Some(()) => {}
                            None => {
                                if let Ok(mut guard) = active_for_dispatcher.lock() {
                                    *guard = None;
                                }
                                let _ = events_for_dispatcher.send(UiEvent::Finished {
                                    output: None,
                                    error: Some("无法启动听写线程".to_string()),
                                });
                            }
                        }
                    }
                    HotkeyEvent::Released(action) => {
                        if let Ok(mut guard) = active_for_dispatcher.lock() {
                            if let Some(active) = guard.as_mut() {
                                if active.action == action && !active.stop.load(Ordering::SeqCst) {
                                    if !active.latched
                                        && active.pressed_at.elapsed() < TAP_THRESHOLD
                                    {
                                        // 短按松开：锁定为免手持录音，再次短按热键或点击胶囊结束。
                                        active.latched = true;
                                    } else if !active.latched {
                                        // 长按松开：立即结束录音。
                                        active.stop.store(true, Ordering::SeqCst);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        });

        Self {
            events: Arc::new(Mutex::new(events_rx)),
            hotkey_error,
            active,
            worker_tx,
            hk_tx: Some(hk_tx),
            listener,
            _tokio: Some(tokio_rt),
        }
    }

    /// 主动触发一次云端同步（登录后、点击刷新或切换账号时调用）。
    pub fn trigger_cloud_sync(&self, settings_store: SettingsStore) {
        if let Some(tx) = &self.worker_tx {
            let _ = tx.send(WorkerTask::SyncCloud(settings_store));
        }
    }

    /// 设置里的快捷键变更后重装全局热键监听；成功返回 `None`，失败返回提示。
    pub fn reload_hotkeys(&mut self, settings: &SettingsV2) -> Option<String> {
        let Some(tx) = self.hk_tx.clone() else {
            return Some("后台运行时未启动，无法重载热键".to_string());
        };
        if let Some(mut old) = self.listener.take() {
            old.uninstall();
        }
        let (listener, err) = install_listener(settings, tx);
        self.listener = listener;
        self.hotkey_error = err.clone();
        err
    }

    /// 以程序方式触发一次听写（点击首页卡片），等同按下全局热键；返回是否成功派发。
    pub fn start_action(&self, action: HotkeyAction) -> bool {
        if let Ok(guard) = self.active.lock() {
            if guard.is_some() {
                return false;
            }
        }
        match &self.hk_tx {
            Some(tx) => tx.send(HotkeyEvent::Pressed(action)).is_ok(),
            None => false,
        }
    }

    /// 请求结束正在进行的听写；仅当该动作正在运行时返回 true。
    pub fn stop_action(&self, action: HotkeyAction) -> bool {
        if let Ok(guard) = self.active.lock() {
            if let Some(active) = guard.as_ref() {
                if active.action == action {
                    active.stop.store(true, Ordering::SeqCst);
                    return true;
                }
                return false;
            }
        }
        false
    }

    /// 取消当前正在进行的听写（例如浮层按 Esc）。
    pub fn cancel_active(&self) {
        if let Ok(guard) = self.active.lock() {
            if let Some(active) = guard.as_ref() {
                active.cancel.store(true, Ordering::SeqCst);
            }
        }
    }
}

fn finish_job(job: &Job, outcome: UiEvent) {
    if let Ok(mut guard) = job.active.lock() {
        if guard.as_ref().map(|a| a.action) == Some(job.action) {
            *guard = None;
        }
    }
    let _ = job.ui_final.send(outcome);
}

/// 听写工作线程内跨任务复用的资源。
#[derive(Default)]
struct WorkerState {
    history: Option<HistoryStore>,
    client: Option<CachedClient>,
    session: Option<RealtimeSession>,
}

/// 静默预热一条实时语音 WS 长连接（仅在已有登录 Cookie 或 Token 时执行）。
async fn prewarm_session(settings_store: &SettingsStore, state: &mut WorkerState) {
    let settings_v2 = settings_store
        .load()
        .map(|s| s.sanitized())
        .unwrap_or_default();
    let (base_url, token) = resolve_api_config(
        &settings_v2,
        std::env::var(ENV_BASE_URL).ok(),
        std::env::var(ENV_TOKEN).ok(),
    );
    let cookie = std::env::var(ENV_COOKIE)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .or_else(|| AccountSession::load_cookies(settings_store));
    if token.is_none() && cookie.is_none() {
        return;
    }
    let Ok(client) = state.client_for(base_url, token, cookie) else {
        return;
    };
    let Ok(ctx) = SignContext::from_env() else {
        return;
    };
    let (os_version, screen) = detect_platform();
    let imei = device_imei(&settings_v2.device_id);
    let meta = RequestMeta::windows(&imei, &os_version, &screen);
    let now_ms = chrono::Utc::now().timestamp_millis();
    if let Ok(ticket) = client.fetch_ticket(&ctx, &meta, now_ms).await {
        if let Ok(session) = RealtimeSession::connect(ticket).await {
            state.session = Some(session);
        }
    }
}

/// 从云端拉取本周输入字数与云端热词（手动 + 自动），静默容错。
async fn sync_cloud_data(
    settings_store: &SettingsStore,
    state: &mut WorkerState,
) -> Option<CloudSyncData> {
    let settings_v2 = settings_store
        .load()
        .map(|s| s.sanitized())
        .unwrap_or_default();
    let (base_url, token) = resolve_api_config(
        &settings_v2,
        std::env::var(ENV_BASE_URL).ok(),
        std::env::var(ENV_TOKEN).ok(),
    );
    let cookie = std::env::var(ENV_COOKIE)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .or_else(|| AccountSession::load_cookies(settings_store));
    if token.is_none() && cookie.is_none() {
        return None;
    }
    let client = state.client_for(base_url, token, cookie).ok()?;
    let ctx = SignContext::from_env().ok()?;
    let (os_version, screen) = detect_platform();
    let imei = device_imei(&settings_v2.device_id);
    let meta = RequestMeta::windows(&imei, &os_version, &screen);
    let now_ms = chrono::Utc::now().timestamp_millis();

    let mut data = CloudSyncData::default();
    let today = chrono::Local::now().date_naive();
    let from_str = (today - chrono::Duration::days(90))
        .format("%Y-%m-%d")
        .to_string();
    let to_str = (today + chrono::Duration::days(1))
        .format("%Y-%m-%d")
        .to_string();
    if let Ok(ov) = client
        .fetch_usage_overview(&ctx, &meta, now_ms, &from_str, &to_str)
        .await
    {
        if let Some(parsed) = parse_usage_overview(&ov) {
            data.weekly_characters = Some(parsed.weekly_chars);
            data.overview = Some(parsed);
        }
    }
    if data.weekly_characters.is_none() {
        if let Ok(weekly) = client.fetch_weekly_usage(&ctx, &meta, now_ms).await {
            data.weekly_characters = extract_weekly_characters(&weekly);
        }
    }
    if let Ok(hw) = client.fetch_hot_words(&ctx, &meta, now_ms).await {
        data.hot_words = extract_hot_words(&hw);
    }
    if data.weekly_characters.is_some() || data.overview.is_some() || !data.hot_words.is_empty() {
        Some(data)
    } else {
        None
    }
}

fn parse_usage_overview(v: &serde_json::Value) -> Option<CloudUsageOverview> {
    let weekly_input = v.get("weeklyInput")?;
    let weekly_chars = weekly_input.get("asrChars").and_then(|x| x.as_i64())?;
    let mut weekly_dictate = 0i64;
    let mut weekly_translate = 0i64;
    if let Some(arr) = weekly_input.get("byType").and_then(|x| x.as_array()) {
        for item in arr {
            let kind = item.get("type").and_then(|x| x.as_str()).unwrap_or("");
            let used = item.get("used").and_then(|x| x.as_i64()).unwrap_or(0);
            if kind == "POLISH" {
                weekly_dictate = used;
            } else if kind == "TRANSLATE" {
                weekly_translate = used;
            }
        }
    }
    let all = v.get("lifetime").and_then(|l| l.get("all"));
    let act = v.get("activity").and_then(|a| a.get("all"));
    let mut daily = Vec::new();
    if let Some(arr) = v.get("daily").and_then(|x| x.as_array()) {
        for item in arr {
            if let Some(date) = item.get("date").and_then(|x| x.as_str()) {
                let chars = item.get("asrChars").and_then(|x| x.as_i64()).unwrap_or(0);
                daily.push((date.to_string(), chars));
            }
        }
    }
    Some(CloudUsageOverview {
        weekly_chars,
        weekly_dictate_chars: weekly_dictate,
        weekly_translate_chars: weekly_translate,
        total_chars: all
            .and_then(|x| x.get("asrChars"))
            .and_then(|x| x.as_i64())
            .unwrap_or(0),
        total_duration_ms: all
            .and_then(|x| x.get("speechDurationMs"))
            .and_then(|x| x.as_i64())
            .unwrap_or(0),
        completed_count: all
            .and_then(|x| x.get("completedCount"))
            .and_then(|x| x.as_i64())
            .unwrap_or(0),
        avg_speed: all
            .and_then(|x| x.get("averageSpeedCharsPerMinute"))
            .and_then(|x| x.as_i64())
            .unwrap_or(0),
        speed_improvement_pct: all
            .and_then(|x| x.get("speedImprovementPercent"))
            .and_then(|x| x.as_i64())
            .unwrap_or(0),
        active_days: act
            .and_then(|x| x.get("activeDays"))
            .and_then(|x| x.as_i64())
            .unwrap_or(0),
        longest_streak: act
            .and_then(|x| x.get("longestStreakDays"))
            .and_then(|x| x.as_i64())
            .unwrap_or(0),
        daily,
    })
}

fn extract_weekly_characters(v: &serde_json::Value) -> Option<i64> {
    for key in [
        "usedChars",
        "asrChars",
        "weeklyCharacters",
        "usedCharacters",
        "characters",
        "totalChars",
        "weekChars",
    ] {
        if let Some(n) = v.get(key).and_then(|x| x.as_i64()) {
            return Some(n);
        }
    }
    if let Some(usage) = v.get("usage") {
        return extract_weekly_characters(usage);
    }
    None
}

fn extract_hot_words(v: &serde_json::Value) -> Vec<CloudHotWord> {
    let arr = v
        .as_array()
        .or_else(|| v.get("items").and_then(|x| x.as_array()))
        .or_else(|| v.get("list").and_then(|x| x.as_array()))
        .or_else(|| v.get("hotWords").and_then(|x| x.as_array()))
        .or_else(|| v.get("records").and_then(|x| x.as_array()));
    let Some(items) = arr else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let word = item
            .get("word")
            .or_else(|| item.get("text"))
            .or_else(|| item.get("name"))
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let Some(word) = word else {
            continue;
        };
        // 官方 /api/v1/hot-words 用 addSource: "AUTO" | "MANUAL" 区分自动识别与手动添加。
        let add_source = item
            .get("addSource")
            .or_else(|| item.get("origin"))
            .or_else(|| item.get("addType"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_auto = add_source.contains("auto") || add_source.contains("suggest");
        out.push(CloudHotWord {
            word: word.to_string(),
            is_auto,
        });
    }
    out
}

struct CachedClient {
    base_url: String,
    token: Option<String>,
    cookie: Option<String>,
    client: ApiClient,
}

impl WorkerState {
    fn client_for(
        &mut self,
        base_url: String,
        token: Option<String>,
        cookie: Option<String>,
    ) -> bageshuo_rs::Result<ApiClient> {
        if let Some(cached) = &self.client {
            if cached.base_url == base_url && cached.token == token && cached.cookie == cookie {
                return Ok(cached.client.clone());
            }
        }
        let client = ApiClient::with_auth(base_url.clone(), token.clone(), cookie.clone())?;
        self.client = Some(CachedClient {
            base_url,
            token,
            cookie,
            client: client.clone(),
        });
        Ok(client)
    }
}

/// 由持久化设备 ID 派生 16 位十六进制设备标识（官方 `imei` 形如 `5d41d9c2ca51d193`）。
pub fn device_imei(device_id: &str) -> String {
    let mut out = String::with_capacity(16);
    let clean: Vec<char> = device_id
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if clean.len() >= 16 {
        out.extend(clean.iter().take(16));
    } else {
        // 非十六进制或过短时用稳定哈希补齐，保证每次启动一致。
        let mut h: u64 = 0xcbf29ce484222325;
        for b in device_id.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        out = format!("{:016x}", h);
    }
    out
}

/// 检测系统版本号（`mid`）与屏幕尺寸（`screen`: `宽x高`）。
pub(crate) fn detect_platform() -> (String, String) {
    let os_version = std::env::var("BAGESHUO_OS_VERSION")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "10.0.19045".to_string());
    let screen = detect_screen();
    (os_version, screen)
}

#[cfg(windows)]
fn detect_screen() -> String {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    if w > 0 && h > 0 {
        format!("{w}x{h}")
    } else {
        "1920x1080".to_string()
    }
}

#[cfg(not(windows))]
fn detect_screen() -> String {
    "1920x1080".to_string()
}

/// 执行一次完整听写，返回给 UI 的结束事件。
async fn execute(
    settings_store: &SettingsStore,
    state: &mut WorkerState,
    action: HotkeyAction,
    target_window: Option<isize>,
    stop: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    ui: mpsc::Sender<UiEvent>,
) -> UiEvent {
    let settings_v2 = settings_store
        .load()
        .map(|s| s.sanitized())
        .unwrap_or_default();
    let s = &settings_v2.settings;

    let (base_url, token) = resolve_api_config(
        &settings_v2,
        std::env::var(ENV_BASE_URL).ok(),
        std::env::var(ENV_TOKEN).ok(),
    );
    let cookie = std::env::var(ENV_COOKIE)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .or_else(|| AccountSession::load_cookies(settings_store));
    let client = match state.client_for(base_url, token, cookie) {
        Ok(client) => client,
        Err(err) => {
            return UiEvent::Finished {
                output: None,
                error: Some(format!("API 客户端初始化失败：{err}")),
            };
        }
    };
    let ctx = match SignContext::from_env() {
        Ok(ctx) => ctx,
        Err(err) => {
            return UiEvent::Finished {
                output: None,
                error: Some(format!("签名凭据缺失：{err}")),
            };
        }
    };
    let (os_version, screen) = detect_platform();
    let imei = device_imei(&settings_v2.device_id);
    let meta = RequestMeta::windows(&imei, &os_version, &screen);

    if s.keep_history && state.history.is_none() {
        let path = settings_store.history_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        state.history = HistoryStore::open(&path).ok();
    }
    let history = if s.keep_history {
        state.history.as_ref()
    } else {
        None
    };
    let account = history
        .and_then(|h| h.any_account().ok().flatten())
        .unwrap_or_else(|| "legacy:account-local".to_string());

    let (operation, target_language, mode_label) = match action {
        HotkeyAction::Polish => (Operation::Polish, None, "dictate"),
        HotkeyAction::Translate => (
            Operation::Translate,
            Some(s.target_language.clone()),
            "translate",
        ),
        HotkeyAction::Ask => (Operation::Polish, None, "ask"),
    };
    let selected_text = if matches!(action, HotkeyAction::Ask) {
        bageshuo_rs::clipboard::capture_selected_text().await
    } else {
        None
    };
    let config = PipelineConfig {
        operation,
        target_language,
        auto_paste: s.auto_paste,
        keep_history: s.keep_history,
        remove_trailing_period: s.remove_trailing_period,
        smart_polish: s.smart_polish,
        whisper_mode: s.whisper_mode,
        selected_text,
        account,
        mode_label: mode_label.to_string(),
        max_duration: Duration::from_secs(120),
        finalize_timeout: Duration::from_secs(8),
        device_name: {
            let mic = s.microphone_device_id.trim();
            if mic.is_empty() || mic.eq_ignore_ascii_case("auto") {
                None
            } else {
                Some(mic.to_string())
            }
        },
        target_window,
        pcm_file: None,
    };

    let ui_update = ui.clone();
    let result = run_dictation_with_session(
        &client,
        &ctx,
        &meta,
        &config,
        history,
        &mut state.session,
        stop,
        cancel,
        move |update| {
            let _ = ui_update.send(UiEvent::Update(update));
        },
    )
    .await;

    match result {
        Ok(outcome) => UiEvent::Finished {
            output: Some(outcome.output),
            error: None,
        },
        Err(err) => UiEvent::Finished {
            output: None,
            error: Some(err.to_string()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_api_config_prefers_env_then_settings() {
        let mut settings = SettingsV2::default();
        settings.settings.realtime_server_base_url = "https://cfg.example.com".into();
        settings.extra.0.insert(
            "accountSessionToken".into(),
            serde_json::Value::String("cfg-token".into()),
        );

        let (base, token) = resolve_api_config(&settings, None, None);
        assert_eq!(base, "https://cfg.example.com");
        assert_eq!(token.as_deref(), Some("cfg-token"));

        let (base, token) = resolve_api_config(
            &settings,
            Some("https://env.example.com".into()),
            Some("env-token".into()),
        );
        assert_eq!(base, "https://env.example.com");
        assert_eq!(token.as_deref(), Some("env-token"));

        let mut empty = SettingsV2::default();
        empty.settings.realtime_server_base_url = "  ".into();
        let (base, token) = resolve_api_config(&empty, Some(" ".into()), None);
        assert_eq!(base, DEFAULT_BASE_URL);
        assert!(token.is_none());
    }
}
