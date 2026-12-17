//! 后台运行时：tokio 运行时 + 全局热键监听，把听写链路的事件转发给 UI 线程。
//!
//! UI 线程通过 [`Runtime::events`] 轮询 [`UiEvent`]，不直接接触网络/音频线程。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use bageshuo_rs::api::client::ApiClient;
use bageshuo_rs::config::{SettingsStore, SettingsV2};
use bageshuo_rs::hotkey::{HotkeyAction, HotkeyBindings, HotkeyEvent, HotkeyListener};
use bageshuo_rs::pipeline::{run_dictation, PipelineConfig, PipelineUpdate};
use bageshuo_rs::protocol::ticket::{RequestMeta, SignContext};
use bageshuo_rs::protocol::ws::Operation;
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
                        let store = settings_store.clone();
                        let ui_update = events_for_dispatcher.clone();
                        let ui_final = events_for_dispatcher.clone();
                        let active_inner = active_for_dispatcher.clone();
                        let active_cleanup = active_for_dispatcher.clone();
                        let ui_spawn_fail = events_for_dispatcher.clone();
                        // HistoryStore 内部含 `RefCell`（!Sync），因此整段听写在独立线程的
                        // current-thread 运行时里跑，避免 future 需要 Send。
                        let spawned = std::thread::Builder::new()
                            .name("bageshuo-dictation".into())
                            .spawn(move || {
                                let outcome = match tokio::runtime::Builder::new_current_thread()
                                    .enable_all()
                                    .build()
                                {
                                    Ok(rt) => {
                                        rt.block_on(execute(store, action, stop, cancel, ui_update))
                                    }
                                    Err(err) => UiEvent::Finished {
                                        output: None,
                                        error: Some(format!("听写运行时启动失败：{err}")),
                                    },
                                };
                                if let Ok(mut guard) = active_inner.lock() {
                                    if guard.as_ref().map(|a| a.action) == Some(action) {
                                        *guard = None;
                                    }
                                }
                                let _ = ui_final.send(outcome);
                            });
                        if spawned.is_err() {
                            if let Ok(mut guard) = active_cleanup.lock() {
                                *guard = None;
                            }
                            let _ = ui_spawn_fail.send(UiEvent::Finished {
                                output: None,
                                error: Some("无法启动听写线程".to_string()),
                            });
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

    /// 取消当前正在进行的听写（例如浮层按 Esc）。
    pub fn cancel_active(&self) {
        if let Ok(guard) = self.active.lock() {
            if let Some(active) = guard.as_ref() {
                active.cancel.store(true, Ordering::SeqCst);
            }
        }
    }
}

/// 执行一次完整听写，返回给 UI 的结束事件。
async fn execute(
    settings_store: SettingsStore,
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

    let client = match ApiClient::from_env() {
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
    let mut meta = RequestMeta::pc_default();
    meta.mid = settings_v2.device_id.clone();

    let history = if s.keep_history {
        let path = settings_store.history_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        HistoryStore::open(&path).ok()
    } else {
        None
    };
    let account = history
        .as_ref()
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
    let config = PipelineConfig {
        operation,
        target_language,
        auto_paste: s.auto_paste,
        keep_history: s.keep_history,
        remove_trailing_period: s.remove_trailing_period,
        whisper_mode: s.whisper_mode,
        account,
        mode_label: mode_label.to_string(),
        max_duration: Duration::from_secs(120),
        finalize_timeout: Duration::from_secs(8),
        device_name: if s.microphone_device_id.trim().is_empty() {
            None
        } else {
            Some(s.microphone_device_id.clone())
        },
    };

    let ui_update = ui.clone();
    let result = run_dictation(
        &client,
        &ctx,
        &meta,
        &config,
        history.as_ref(),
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
