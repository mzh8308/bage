//! 录音悬浮窗：复刻原版底部居中深色发光胶囊（`recordingPill`）与上方浮层提示卡。
//!
//! 视觉与交互对齐原版：
//! - 定位在主屏底部居中（任务栏正上方），置顶且不抢夺当前输入框焦点；
//! - 胶囊尺寸 160×40（错误时扩展至 245×40），口述/问答为蓝色发光描边（`#4698FF`），
//!   翻译为绿色发光描边（`#B9FF7D`）；
//! - 录音时展示 5 条实时音频电平波形 +「直接说 / 翻译中 / 请提问」文案，点击可结束录音；
//! - 整理/润色阶段展示「思考中…」脉冲动画；
//! - 录音超 2.5 秒仍无明显人声时，上方弹出原版同款「声音有点轻」深色提示卡；
//! - 支持开启实时字幕或结果卡片预览，完成后可点击胶囊一键复制。

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use bageshuo_rs::hotkey::HotkeyAction;
use gpui::prelude::*;
use gpui::{
    div, px, rgb, rgba, svg, ClickEvent, Context, FontWeight, IntoElement, Render, Rgba, Window,
};

use crate::state::Recorder;
use crate::theme as t;

/// 透明悬浮窗逻辑尺寸（底部放 40px 胶囊，上方留出提示卡/实时字幕空间）。
pub const OVERLAY_W: f32 = 300.0;
pub const OVERLAY_H: f32 = 156.0;

/// 悬浮窗发回主控 `Root` 的交互指令。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayCommand {
    /// 点击胶囊：停止当前录音。
    StopRecording,
    /// 关闭「声音有点轻」提示。
    DismissQuietTip,
    /// 点击结果卡右上角关闭按钮：立即隐藏悬浮窗。
    CloseOverlay,
}

/// 浮层共享状态：Root 写入，浮层窗口只读渲染。
pub struct OverlayState {
    pub recorder: Recorder,
    pub action: HotkeyAction,
    /// 是否显示实时转写（设置 `showLiveTranscript`）。
    pub show_partial: bool,
    /// 口述完成后是否展示结果卡（设置 `showDictationResult`）。
    pub show_dictation_result: bool,
    /// 翻译完成后是否展示结果卡（设置 `showTranslationResult`）。
    pub show_translation_result: bool,
    /// 是否自动粘贴（未开启自动粘贴时始终展示结果卡以便点击复制）。
    pub auto_paste: bool,
    /// 交互指令发送端。
    pub cmd_tx: Option<Sender<OverlayCommand>>,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            recorder: Recorder::default(),
            action: HotkeyAction::Polish,
            show_partial: false,
            show_dictation_result: false,
            show_translation_result: true,
            auto_paste: true,
            cmd_tx: None,
        }
    }
}

/// Windows 下把悬浮窗设为置顶、无任务栏图标、不抢夺前台输入焦点。
pub fn configure_overlay_window(window: &mut Window) {
    #[cfg(windows)]
    {
        if let Some(hwnd) = crate::tray::hwnd_of(window) {
            unsafe {
                use windows::Win32::UI::WindowsAndMessaging::{
                    GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, HWND_TOPMOST,
                    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
                    WS_EX_TOPMOST,
                };
                let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                let next = ex
                    | (WS_EX_TOPMOST.0 as isize)
                    | (WS_EX_TOOLWINDOW.0 as isize)
                    | (WS_EX_NOACTIVATE.0 as isize);
                let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
    }
}

/// 浮层视图。
pub struct OverlayView {
    state: Arc<Mutex<OverlayState>>,
}

impl OverlayView {
    pub fn new(state: Arc<Mutex<OverlayState>>) -> Self {
        Self { state }
    }

    fn send_cmd(&self, cmd: OverlayCommand) {
        if let Ok(state) = self.state.lock() {
            if let Some(tx) = &state.cmd_tx {
                let _ = tx.send(cmd);
            }
        }
    }

    fn on_pill_click(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let (active, processing, text) = self
            .state
            .lock()
            .map(|s| {
                (
                    s.recorder.active,
                    s.recorder.processing,
                    s.recorder.final_text.clone(),
                )
            })
            .unwrap_or((false, false, String::new()));

        if active && !processing {
            self.send_cmd(OverlayCommand::StopRecording);
        } else if !active && !text.trim().is_empty() {
            if bageshuo_rs::clipboard::copy_text(&text).is_ok() {
                if let Ok(mut s) = self.state.lock() {
                    s.recorder.copied = true;
                }
                cx.notify();
            }
        }
    }

    fn on_dismiss_quiet(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if let Ok(mut s) = self.state.lock() {
            s.recorder.quiet_dismissed = true;
        }
        self.send_cmd(OverlayCommand::DismissQuietTip);
        cx.notify();
    }

    fn on_close_result(&mut self, _: &ClickEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        self.send_cmd(OverlayCommand::CloseOverlay);
    }
}

impl Render for OverlayView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self
            .state
            .lock()
            .map(|s| {
                (
                    s.recorder.clone(),
                    s.action,
                    s.show_partial,
                    s.show_dictation_result,
                    s.show_translation_result,
                    s.auto_paste,
                )
            })
            .unwrap_or_else(|_| {
                (
                    Recorder::default(),
                    HotkeyAction::Polish,
                    false,
                    false,
                    true,
                    true,
                )
            });
        let (
            recorder,
            action,
            show_partial,
            show_dictation_result,
            show_translation_result,
            auto_paste,
        ) = snapshot;

        let active = recorder.active;
        let processing = recorder.processing;
        let failed = recorder.error.is_some();
        let is_translate = action == HotkeyAction::Translate;
        let voice_active = active && !processing && recorder.audio_rms > 0.015;

        // 决定胶囊上方是否需要弹出提示卡片（优先级：低音量提示 > 实时字幕 > 结果卡）。
        let show_quiet = recorder.should_show_quiet_tip();
        let show_live =
            active && !show_quiet && show_partial && !recorder.partial.trim().is_empty();
        let wants_result_card = !active
            && !failed
            && !recorder.final_text.trim().is_empty()
            && (!auto_paste
                || (is_translate && show_translation_result)
                || (!is_translate && show_dictation_result));

        let top_card = if show_quiet {
            Some(render_quiet_tip_card(cx))
        } else if show_live {
            Some(render_live_transcript_card(&recorder.partial))
        } else if wants_result_card {
            let title = if is_translate {
                "以下是本次翻译的内容"
            } else {
                "以下是本次口述的内容"
            };
            Some(render_result_card(title, &recorder.final_text, cx))
        } else {
            None
        };

        // 胶囊色彩（精确对齐原版 .recordingPill CSS）
        let (pill_bg, pill_border) = if failed {
            (rgba(0x1b1113ec), rgba(0xff9188ff))
        } else if is_translate {
            let border = if voice_active {
                rgba(0xd2ff9eff)
            } else {
                rgba(0xb9ff7dff)
            };
            (rgba(0x0f1a18ec), border)
        } else {
            let border = if voice_active {
                rgba(0x78c8ffff)
            } else {
                rgba(0x4698ffff)
            };
            (rgba(0x101520ec), border)
        };

        let pill_w = if failed { 245.0 } else { 160.0 };
        let elapsed_ms = recorder.elapsed().as_millis() as u64;

        let pill_content = if let Some(err) = &recorder.error {
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(7.))
                .w_full()
                .px(px(12.))
                .child(
                    svg()
                        .path("icons/info.svg")
                        .size(px(15.))
                        .flex_none()
                        .text_color(rgba(0xff9188ff)),
                )
                .child(
                    t::label(err.clone(), 12.5, FontWeight::MEDIUM, rgba(0xffd0ccff))
                        .truncate()
                        .flex_1()
                        .min_w(px(0.)),
                )
                .into_any_element()
        } else if active && processing {
            let dots = match (elapsed_ms / 320) % 4 {
                0 => "",
                1 => ".",
                2 => "..",
                _ => "...",
            };
            let accent = if is_translate {
                rgba(0xe5fbd5ff)
            } else {
                rgba(0xd8e9ffff)
            };
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .child(thinking_dots(elapsed_ms, is_translate))
                .child(t::label(
                    format!("思考中{dots}"),
                    13.0,
                    FontWeight::MEDIUM,
                    accent,
                ))
                .into_any_element()
        } else if active {
            let prompt = match action {
                HotkeyAction::Polish => "直接说",
                HotkeyAction::Translate => "翻译中",
                HotkeyAction::Ask => "请提问",
            };
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .child(waveform_bars(recorder.audio_rms, elapsed_ms, is_translate))
                .child(t::label(prompt, 13.5, FontWeight::MEDIUM, rgb(0xf2f4f8)))
                .into_any_element()
        } else {
            let accent = if is_translate {
                rgba(0xe5fbd5ff)
            } else {
                rgba(0xd8e9ffff)
            };
            let label = if recorder.copied {
                "已复制"
            } else if wants_result_card {
                "点击复制"
            } else if !recorder.final_text.trim().is_empty() {
                "已完成"
            } else {
                "已取消"
            };
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(7.))
                .child(t::label(label, 13.0, FontWeight::MEDIUM, accent))
                .into_any_element()
        };

        let mut root = div()
            .flex()
            .flex_col()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .size_full()
            .pb(px(6.))
            .bg(rgba(0x00000000));

        if let Some(card) = top_card {
            root = root.child(card);
        }

        root.child(
            div()
                .id("recording-pill")
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .w(px(pill_w))
                .h(px(40.))
                .rounded_full()
                .bg(pill_bg)
                .border_1()
                .border_color(pill_border)
                .overflow_hidden()
                .cursor_pointer()
                .on_click(cx.listener(Self::on_pill_click))
                .child(pill_content),
        )
    }
}

/// 5 条实时波形柱，高度由真实音频 RMS 与轻微相位波动共同驱动。
fn waveform_bars(rms: f32, elapsed_ms: u64, is_translate: bool) -> impl IntoElement {
    let color: Rgba = if is_translate {
        rgba(0xd8ffb8ff)
    } else {
        rgb(0xffffff)
    };
    // 归一化音量放大：人声通常 RMS 在 0.015–0.22 之间
    let level = (rms * 5.2).clamp(0.0, 1.0);
    let t = elapsed_ms as f32 * 0.008;
    let weights = [0.55f32, 0.85, 1.0, 0.82, 0.58];
    let phases = [0.0f32, 1.1, 2.2, 3.3, 4.4];

    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.5))
        .h(px(18.));
    for (weight, phase) in weights.into_iter().zip(phases) {
        let wave = ((t + phase).sin() * 0.5 + 0.5) * 0.35 + 0.65;
        let base_idle = 4.0 + ((t * 0.6 + phase).sin() * 0.5 + 0.5) * 2.5;
        let bar_h = if level > 0.05 {
            (4.0 + level * 14.0 * weight * wave).clamp(4.0, 18.0)
        } else {
            base_idle
        };
        row = row.child(div().w(px(2.5)).h(px(bar_h)).rounded_full().bg(color));
    }
    row
}

/// 整理/思考阶段的三点呼吸指示。
fn thinking_dots(elapsed_ms: u64, is_translate: bool) -> impl IntoElement {
    let active_idx = ((elapsed_ms / 240) % 3) as usize;
    let hi = if is_translate {
        rgba(0xb9ff7dff)
    } else {
        rgba(0x67ceffff)
    };
    let lo = rgba(0xffffff44);
    let mut row = div().flex().flex_row().items_center().gap(px(4.));
    for i in 0..3 {
        let color = if i == active_idx { hi } else { lo };
        row = row.child(div().size(px(5.)).rounded_full().bg(color));
    }
    row
}

/// 原版同款「声音有点轻」深色提示卡。
fn render_quiet_tip_card(cx: &mut Context<OverlayView>) -> gpui::AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .w(px(265.))
        .px(px(12.))
        .py(px(9.))
        .rounded(px(12.))
        .bg(rgba(0x1b1c20eb))
        .border_1()
        .border_color(rgba(0x3b3c40ff))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .child(t::label(
                    "声音有点轻",
                    12.0,
                    FontWeight::MEDIUM,
                    rgba(0xd2d3d6ff),
                ))
                .child(div().flex_1())
                .child(
                    div()
                        .id("dismiss-quiet")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(18.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .on_click(cx.listener(OverlayView::on_dismiss_quiet))
                        .child(
                            svg()
                                .path("icons/close.svg")
                                .size(px(11.))
                                .text_color(rgba(0x969799ff)),
                        ),
                ),
        )
        .child(t::label(
            "到设置 → 常规 → 麦克风，点击「试音」检查声音。",
            11.5,
            FontWeight::NORMAL,
            rgba(0xa8abb2ff),
        ))
        .into_any_element()
}

/// 实时字幕浮层卡（仅开启「实时字幕」且有内容时显示）。
fn render_live_transcript_card(partial: &str) -> gpui::AnyElement {
    div()
        .flex()
        .flex_col()
        .w(px(265.))
        .px(px(12.))
        .py(px(8.))
        .rounded(px(12.))
        .bg(rgba(0x1b1c20eb))
        .border_1()
        .border_color(rgba(0x3b3c40ff))
        .child(
            t::label(
                partial.trim().to_string(),
                12.5,
                FontWeight::NORMAL,
                rgba(0xe8eaedff),
            )
            .truncate()
            .w_full(),
        )
        .into_any_element()
}

/// 完成后的结果浮层卡。
fn render_result_card(
    title: &'static str,
    text: &str,
    cx: &mut Context<OverlayView>,
) -> gpui::AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .w(px(265.))
        .px(px(12.))
        .py(px(8.))
        .rounded(px(12.))
        .bg(rgba(0x1b1c20eb))
        .border_1()
        .border_color(rgba(0x3b3c40ff))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .child(t::label(title, 11.5, FontWeight::MEDIUM, rgba(0x969799ff)))
                .child(div().flex_1())
                .child(
                    div()
                        .id("close-result")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(18.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .on_click(cx.listener(OverlayView::on_close_result))
                        .child(
                            svg()
                                .path("icons/close.svg")
                                .size(px(11.))
                                .text_color(rgba(0x969799ff)),
                        ),
                ),
        )
        .child(
            t::label(
                text.trim().to_string(),
                12.5,
                FontWeight::NORMAL,
                rgba(0xe8eaedff),
            )
            .truncate()
            .w_full(),
        )
        .into_any_element()
}
