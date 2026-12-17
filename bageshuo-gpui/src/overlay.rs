//! 录音浮层窗口：独立小窗，显示状态、计时与实时字幕。

use std::sync::{Arc, Mutex};

use gpui::prelude::*;
use gpui::{div, px, rgb, rgba, svg, Context, FontWeight, IntoElement, Render, Window};

use crate::state::Recorder;
use crate::theme as t;

/// 浮层共享状态：Root 写入，浮层窗口只读渲染。
pub struct OverlayState {
    pub recorder: Recorder,
    pub action_label: String,
    /// 是否显示实时转写（设置 `showLiveTranscript`）。
    pub show_partial: bool,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            recorder: Recorder::default(),
            action_label: String::new(),
            show_partial: true,
        }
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
}

impl Render for OverlayView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let (recorder, action_label, show_partial) = self
            .state
            .lock()
            .map(|s| (s.recorder.clone(), s.action_label.clone(), s.show_partial))
            .unwrap_or_else(|_| (Recorder::default(), String::new(), true));

        let active = recorder.active;
        let failed = recorder.error.is_some();
        let status = if failed {
            "出错了".to_string()
        } else if active {
            recorder.phase.clone()
        } else {
            "已完成".to_string()
        };
        let elapsed = recorder.elapsed_label();
        let body = if let Some(err) = &recorder.error {
            err.clone()
        } else if !recorder.final_text.trim().is_empty() {
            recorder.final_text.clone()
        } else if show_partial && !recorder.partial.trim().is_empty() {
            recorder.partial.clone()
        } else if active {
            "正在聆听，松开快捷键结束…".to_string()
        } else {
            String::new()
        };
        let body_color = if failed {
            rgba(0xd93025ff)
        } else {
            t::body_text()
        };
        let dot_color = if failed {
            rgba(0xd93025ff)
        } else if active {
            t::amber()
        } else {
            t::success()
        };

        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.))
            .size_full()
            .px(px(16.))
            .py(px(12.))
            .bg(t::surface())
            .border_1()
            .border_color(t::hairline())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(38.))
                    .rounded_full()
                    .bg(dot_color)
                    .child(
                        svg()
                            .path("icons/mic.svg")
                            .size(px(20.))
                            .text_color(rgb(0xffffff)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.))
                            .child(t::label(
                                format!("{action_label} · {status}"),
                                13.0,
                                FontWeight::SEMIBOLD,
                                t::ink(),
                            ))
                            .child(div().flex_1())
                            .child(t::label(elapsed, 12.0, FontWeight::NORMAL, t::muted())),
                    )
                    .child(
                        t::label(body, 13.0, FontWeight::NORMAL, body_color)
                            .truncate()
                            .w_full(),
                    ),
            )
    }
}
