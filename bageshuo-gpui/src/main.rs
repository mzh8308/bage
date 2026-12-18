//! 网易叭哥说 · 纯 Rust 桌面端（GPUI）。
//! 单进程原生渲染，窗口基准 1000×700，复刻原版侧栏 + 五页面布局。

#![cfg_attr(windows, windows_subsystem = "windows")]

mod assets;
mod login_window;
mod overlay;
mod runtime;
mod selftest;
mod state;
mod theme;
mod tray;
mod views;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use assets::Assets;
use bageshuo_rs::hotkey::HotkeyAction;
use bageshuo_rs::pipeline::PipelineUpdate;
use gpui::prelude::*;
use gpui::{
    div, px, rgba, size, AnyWindowHandle, App, AppContext, Application, Bounds, Context,
    FocusHandle, IntoElement, KeyDownEvent, Render, TitlebarOptions, Window, WindowBounds,
    WindowHandle, WindowKind, WindowOptions,
};
use overlay::{OverlayState, OverlayView};
use runtime::{Runtime, UiEvent};
use state::{AppModel, Page, Recorder};
use tray::{Tray, TrayEvent};

pub struct Root {
    pub model: AppModel,
    pub focus: FocusHandle,
    runtime: Runtime,
    overlay: Option<WindowHandle<OverlayView>>,
    overlay_state: Arc<Mutex<OverlayState>>,
    overlay_gen: u64,
    main_handle: Option<AnyWindowHandle>,
}

impl Root {
    fn new(cx: &mut Context<Self>) -> Self {
        let mut model = AppModel::load();
        let runtime = Runtime::start(model.settings_store.clone(), &model.settings);
        if let Some(err) = &runtime.hotkey_error {
            model.toast(err.clone());
        }

        // 轮询后台事件（热键 / 听写链路）与托盘事件，在主线程更新状态。
        let events = runtime.events.clone();
        let mut tray = Tray::start();
        let overlay_state = Arc::new(Mutex::new(OverlayState::default()));
        let overlay_state_poll = overlay_state.clone();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(40))
                .await;
            let batch: Vec<UiEvent> = {
                let mut out = Vec::new();
                if let Ok(rx) = events.lock() {
                    while let Ok(ev) = rx.try_recv() {
                        out.push(ev);
                    }
                }
                out
            };
            let tray_events = tray.poll();
            let mut login_results = Vec::new();
            while let Some(result) = login_window::poll_result() {
                login_results.push(result);
            }
            if tray_events.contains(&TrayEvent::Quit) {
                // 先卸载托盘图标，再退出事件循环，避免系统托盘残留。
                tray.shutdown();
            }
            let overlay_tick = overlay_state_poll
                .lock()
                .map(|s| s.recorder.active)
                .unwrap_or(false);
            // 提示条 3 秒后自动消失：存在提示时也进入主线程更新，过期后重绘去掉提示条。
            let toast_pending = this
                .read_with(cx, |root, _| root.model.toast.is_some())
                .unwrap_or(false);
            if batch.is_empty()
                && tray_events.is_empty()
                && login_results.is_empty()
                && !overlay_tick
                && !toast_pending
            {
                continue;
            }
            let updated = this.update(cx, |root, cx| {
                for event in tray_events {
                    match event {
                        TrayEvent::ShowMain => root.show_main_window(cx),
                        TrayEvent::Quit => cx.quit(),
                    }
                }
                for event in batch {
                    root.on_runtime_event(event, cx);
                }
                for result in login_results {
                    root.model.on_login_result(result);
                }
                if overlay_tick {
                    root.refresh_overlay(cx);
                }
                if toast_pending && root.model.toast_message().is_none() {
                    cx.notify();
                }
            });
            if updated.is_err() {
                break;
            }
        })
        .detach();

        Self {
            model,
            focus: cx.focus_handle(),
            runtime,
            overlay: None,
            overlay_state,
            overlay_gen: 0,
            main_handle: None,
        }
    }

    /// 从托盘恢复主窗口（隐藏后重新显示并前置）。
    fn show_main_window(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.main_handle {
            let _ = cx.update_window(handle, |_, window, _| {
                tray::show_window(window);
            });
        }
        cx.activate(true);
    }

    /// 首页卡片点击：开始听写；再次点击结束当前听写。
    pub(crate) fn toggle_dictation(&mut self, action: HotkeyAction, cx: &mut Context<Self>) {
        if self.model.recorder.active {
            // 点击任意卡片都结束当前录音（与松开热键等价）。
            let current = self.model.recorder.action.unwrap_or(action);
            self.runtime.stop_action(current);
        } else if !self.runtime.start_action(action) {
            self.model.toast("当前正在录音，请先结束当前录音");
        }
        cx.notify();
    }

    /// 快捷键改动后重装全局热键监听。
    pub(crate) fn reload_hotkeys(&mut self, cx: &mut Context<Self>) {
        if let Some(err) = self.runtime.reload_hotkeys(&self.model.settings) {
            self.model.toast(err);
        }
        cx.notify();
    }

    fn on_runtime_event(&mut self, event: UiEvent, cx: &mut Context<Self>) {
        match event {
            UiEvent::Started { action } => {
                let label = match action {
                    HotkeyAction::Polish => "口述",
                    HotkeyAction::Translate => "翻译",
                    HotkeyAction::Ask => "问答",
                };
                self.model.recorder = Recorder {
                    active: true,
                    action: Some(action),
                    started_at: Some(std::time::Instant::now()),
                    phase: "正在连接…".to_string(),
                    ..Default::default()
                };
                self.sync_overlay();
                if let Ok(mut state) = self.overlay_state.lock() {
                    state.action_label = label.to_string();
                }
                self.show_overlay(cx);
                self.refresh_overlay(cx);
                if self.model.settings.settings.interaction_sounds {
                    state::play_cue();
                }
                cx.notify();
            }
            UiEvent::Update(update) => {
                match update {
                    PipelineUpdate::Capturing { .. } => {
                        self.model.recorder.phase = "正在聆听…".to_string();
                    }
                    PipelineUpdate::Connected => {}
                    PipelineUpdate::Started { .. } => {
                        self.model.recorder.phase = "正在聆听…".to_string();
                    }
                    PipelineUpdate::Partial { text } => {
                        self.model.recorder.phase = "正在聆听…".to_string();
                        self.model.recorder.partial = text;
                    }
                    PipelineUpdate::Final { text } => {
                        self.model.recorder.phase = "正在整理…".to_string();
                        self.model.recorder.final_text = text;
                    }
                    PipelineUpdate::Generated { text } => {
                        self.model.recorder.final_text = text;
                    }
                    PipelineUpdate::Finalizing => {
                        self.model.recorder.phase = "正在生成结果…".to_string();
                    }
                    PipelineUpdate::Pasted => {
                        self.model.recorder.phase = "已粘贴".to_string();
                    }
                    PipelineUpdate::HistorySaved { .. } => {}
                }
                self.sync_overlay();
                self.refresh_overlay(cx);
                cx.notify();
            }
            UiEvent::Finished { output, error } => {
                self.model.recorder.active = false;
                self.model.recorder.action = None;
                match (output, error) {
                    (_, Some(err)) => {
                        self.model.recorder.error = Some(err.clone());
                        self.model.toast(format!("听写失败：{err}"));
                    }
                    (Some(text), None) => {
                        if text.trim().is_empty() {
                            self.model.toast("没有识别到内容");
                        } else {
                            self.model.recorder.final_text = text.clone();
                            self.model.recorder.phase = "已粘贴".to_string();
                            self.model
                                .toast(format!("已输出：{}", preview_text(&text, 24)));
                        }
                        self.model.reload_history();
                    }
                    (None, None) => {}
                }
                self.sync_overlay();
                self.refresh_overlay(cx);
                self.schedule_overlay_close(cx);
                if self.model.settings.settings.interaction_sounds {
                    state::play_cue();
                }
                cx.notify();
            }
        }
    }

    fn show_overlay(&mut self, cx: &mut Context<Self>) {
        if self.overlay.is_some() {
            // 复用了还开着的结果浮层：使旧的自动关闭任务失效。
            self.overlay_gen = self.overlay_gen.wrapping_add(1);
            return;
        }
        let state = self.overlay_state.clone();
        let bounds = Bounds::centered(None, size(px(440.), px(104.)), cx);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                focus: false,
                show: true,
                kind: WindowKind::PopUp,
                is_resizable: false,
                is_movable: true,
                is_minimizable: false,
                ..Default::default()
            },
            move |_, cx| cx.new(|_| OverlayView::new(state)),
        );
        if let Ok(handle) = opened {
            self.overlay = Some(handle);
            self.overlay_gen = self.overlay_gen.wrapping_add(1);
        }
    }

    fn refresh_overlay(&self, cx: &mut Context<Self>) {
        if let Some(handle) = &self.overlay {
            let _ = handle.update(cx, |_, _, cx| cx.notify());
        }
    }

    /// 把最新的 recorder 状态同步给浮层窗口（首次打开与后续每次更新都走这里）。
    fn sync_overlay(&self) {
        if let Ok(mut state) = self.overlay_state.lock() {
            state.recorder = self.model.recorder.clone();
            state.show_partial = self.model.settings.settings.show_live_transcript;
        }
    }

    fn schedule_overlay_close(&mut self, cx: &mut Context<Self>) {
        let generation = self.overlay_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1600))
                .await;
            let _ = this.update(cx, |root, cx| {
                if root.overlay_gen == generation {
                    if let Some(handle) = root.overlay.take() {
                        let _ = handle.update(cx, |_, window, _| window.remove_window());
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 搜索框 / 词条输入框的键盘输入（根元素持有焦点，点击输入框时聚焦到根）。
    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let key = keystroke.key.as_str();
        // 录制快捷键期间拦截所有按键。
        if self.model.recording_hotkey.is_some() {
            if key == "escape" {
                self.model.cancel_hotkey_record();
                self.model.toast("已取消快捷键录制");
            } else if let Some(combo) = combo_from_keystroke(keystroke) {
                if self.model.apply_hotkey(&combo) {
                    self.reload_hotkeys(cx);
                }
            } else if !matches!(key, "shift" | "control" | "alt" | "platform") {
                self.model
                    .toast("请按下字母、数字、空格、Tab、Enter 或 F1–F12 组合键");
            }
            cx.notify();
            return;
        }
        if key == "escape" {
            if self.model.recorder.active {
                self.runtime.cancel_active();
            }
            self.model.close_search();
            self.model.word_input = None;
        } else if key == "backspace" {
            if self.model.search_active {
                if self.model.search_query.pop().is_none() {
                    self.model.search_active = false;
                }
            } else if let Some(input) = &mut self.model.word_input {
                input.pop();
            }
        } else if key == "enter" {
            if let Some(word) = self.model.word_input.clone() {
                if self.model.add_word(&word) {
                    self.model.word_input = None;
                }
            }
        } else if let Some(ch) = &keystroke.key_char {
            if !keystroke.modifiers.control && !keystroke.modifiers.platform && !ch.is_empty() {
                if self.model.search_active {
                    self.model.search_query.push_str(ch);
                } else if let Some(input) = &mut self.model.word_input {
                    input.push_str(ch);
                }
            }
        }
        cx.notify();
    }
}

impl Render for Root {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toast = self.model.toast_message();
        let page = self.model.page;
        let content = match page {
            Page::Home => views::home(&self.model, cx).into_any_element(),
            Page::History => views::history(&self.model, cx).into_any_element(),
            Page::Usage => views::usage(&self.model, cx).into_any_element(),
            Page::Vocabulary => views::vocabulary(&self.model, cx).into_any_element(),
            Page::Settings => views::settings(&self.model, cx).into_any_element(),
        };

        let mut overlay = div()
            .flex()
            .flex_row()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(views::sidebar(&self.model, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .pl(px(65.))
                    .pr(px(74.))
                    .pt(px(18.))
                    .pb(px(18.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h(px(0.))
                            .w_full()
                            .rounded(px(14.))
                            .bg(theme::surface())
                            .child(content),
                    ),
            );
        if let Some(message) = toast {
            overlay = overlay.child(
                div()
                    .absolute()
                    .left(px(0.))
                    .right(px(0.))
                    .bottom(px(26.))
                    .flex()
                    .flex_row()
                    .justify_center()
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(8.))
                            .px(px(14.))
                            .py(px(8.))
                            .rounded(px(10.))
                            .bg(rgba(0x1f2023e6))
                            .child(theme::label(
                                message,
                                12.0,
                                gpui::FontWeight::MEDIUM,
                                gpui::rgb(0xffffff),
                            )),
                    ),
            );
        }
        div()
            .relative()
            .size_full()
            .bg(theme::canvas())
            .child(overlay)
    }
}

fn preview_text(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim().replace('\n', " ");
    if trimmed.chars().count() <= max_chars {
        trimmed
    } else {
        let mut out: String = trimmed.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

/// 主键名归一化：只接受 `KeyCombo::parse` 支持的键。
fn normalize_hotkey_key(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    match lower.as_str() {
        "space" => return Some("Space".to_string()),
        "tab" => return Some("Tab".to_string()),
        "enter" => return Some("Enter".to_string()),
        _ => {}
    }
    if let Some(num) = lower.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        if (1..=12).contains(&num) {
            return Some(format!("F{num}"));
        }
        return None;
    }
    let mut chars = raw.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    if ch.is_ascii_alphanumeric() {
        Some(ch.to_ascii_uppercase().to_string())
    } else {
        None
    }
}

/// 把 GPUI 按键事件转成设置里的快捷键文本（如 `Ctrl+Alt+Space`）。
fn combo_from_keystroke(keystroke: &gpui::Keystroke) -> Option<String> {
    let key = normalize_hotkey_key(&keystroke.key)?;
    let m = &keystroke.modifiers;
    let mut parts: Vec<String> = Vec::new();
    if m.control {
        parts.push("Ctrl".to_string());
    }
    if m.alt {
        parts.push("Alt".to_string());
    }
    if m.shift {
        parts.push("Shift".to_string());
    }
    if m.platform {
        parts.push("Win".to_string());
    }
    parts.push(key);
    Some(parts.join("+"))
}

fn main() {
    // 命令行自测：不创建窗口，直接用 PCM 文件跑真实转写链路。
    if let Some(code) = selftest::maybe_run() {
        std::process::exit(code);
    }
    Application::new().with_assets(Assets).run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(theme::WINDOW_W), px(theme::WINDOW_H)), cx);
        let result = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("网易叭哥说".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |_, cx| cx.new(Root::new),
        );
        let handle = match result {
            Ok(handle) => handle,
            Err(err) => {
                eprintln!("主窗口创建失败：{err}");
                return;
            }
        };
        // 记录主窗口句柄（托盘恢复用），并接管关闭按钮：隐藏到托盘而非退出。
        let _ = handle.update(cx, |root, window, cx| {
            root.main_handle = Some(window.window_handle());
            window.on_window_should_close(cx, |window, _| {
                if tray::close_hides_to_tray() {
                    tray::hide_window(window);
                    false
                } else {
                    true
                }
            });
        });
        cx.activate(true);
    });
}
