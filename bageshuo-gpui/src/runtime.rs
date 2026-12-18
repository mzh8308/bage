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
}

/// 正在进行的会话控制句柄。
struct Active {
    action: HotkeyAction,
    stop: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
}

/// 串行听写任务（交给常驻工作线程）。
struct Job {
    settings_store: SettingsStore,
    action: HotkeyAction,
    stop: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    ui_update: mpsc::Sender<UiEvent>,
    ui_final: mpsc::Sender<UiEvent>,
    active: Arc<Mutex<Option<Active>>>,
}

/// 后台运行时句柄（持有 tokio 运行时与热键监听器生命周期）。
pub struct Runtime {
    /// UI 线程轮询事件用。
    pub events: Arc<Mutex<mpsc::Receiver<UiEvent>>>,
    /// 热键不可用时的提示（非 Windows 或安装失败）。
    pub hotkey_error: Option<String>,
    active: Arc<Mutex<Option<Active>>>,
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
                    hk_tx: None,
                    listener: None,
                    _tokio: None,
                };
            }
        };

        // 常驻听写工作线程：拥有自己的 current-thread 运行时，串行消费听写任务。
        // HistoryStore 内部含 `RefCell`（!Sync），放在独立线程里可以跨任务复用连接；
        // 同时复用并保活 WebSocket 长连接（预热 + 15s 心跳），省去每次按键取票与握手耗时。
        let (job_tx, job_rx) = mpsc::channel::<Job>();
        let warmup_settings = settings_store.clone();
        let worker = std::thread::Builder::new()
            .name("bageshuo-dictation".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(err) => {
                        while let Ok(job) = job_rx.recv() {
                            finish_job(
                                &job,
                                UiEvent::Finished {
                                    output: None,
                                    error: Some(format!("听写运行时启动失败：{err}")),
                                },
                            );
                        }
                        return;
                    }
                };
                let mut state = WorkerState::default();
                // 启动时静默预热一条 WS 长连接（仅当已登录/有凭据时），加速首次听写。
                rt.block_on(prewarm_session(&warmup_settings, &mut state));
                loop {
                    match job_rx.recv_timeout(Duration::from_secs(15)) {
                        Ok(job) => {
                            let outcome = rt.block_on(execute(
                                &job.settings_store,
                                &mut state,
                                job.action,
                                job.stop.clone(),
                                job.cancel.clone(),
                                job.ui_update.clone(),
                            ));
                            finish_job(&job, outcome);
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            // 空闲期间给已预热的 WS 发应用层心跳保活；若已断开则清理，下次按需重连。
                            if let Some(session) = state.session.as_mut() {
                                let ok = rt.block_on(session.ping()).is_ok();
                                if !ok {
                                    state.session = None;
                                }
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            });
        let job_tx = match worker {
            Ok(_handle) => Some(job_tx),
            Err(_) => None,
        };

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
                        if guard.is_some() {
                            continue;
                        }
                        let stop = Arc::new(AtomicBool::new(false));
                        let cancel = Arc::new(AtomicBool::new(false));
                        *guard = Some(Active {
                            action,
                            stop: stop.clone(),
                            cancel: cancel.clone(),
                        });
                        drop(guard);

                        let _ = events_for_dispatcher.send(UiEvent::Started { action });
                        let job = Job {
                            settings_store: settings_store.clone(),
                            action,
                            stop,
                            cancel,
                            ui_update: events_for_dispatcher.clone(),
                            ui_final: events_for_dispatcher.clone(),
                            active: active_for_dispatcher.clone(),
                        };
                        match job_tx.as_ref().and_then(|tx| tx.send(job).ok()) {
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
                        if let Ok(guard) = active_for_dispatcher.lock() {
                            if let Some(active) = guard.as_ref() {
                                if active.action == action {
                                    active.stop.store(true, Ordering::SeqCst);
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
            hk_tx: Some(hk_tx),
            listener,
            _tokio: Some(tokio_rt),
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
        device_name: if s.microphone_device_id.trim().is_empty() {
            None
        } else {
            Some(s.microphone_device_id.clone())
        },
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
