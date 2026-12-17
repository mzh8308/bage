//! 网易叭哥说 · 纯 Rust 桌面端（GPUI）。
//! 单进程原生渲染，窗口基准 1000×700，复刻原版侧栏 + 五页面布局。

#![cfg_attr(windows, windows_subsystem = "windows")]

mod assets;
mod state;
mod theme;
mod views;

use assets::Assets;
use gpui::prelude::*;
use gpui::{
    div, px, rgba, size, App, Application, Bounds, Context, FocusHandle, IntoElement, KeyDownEvent,
    Render, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use state::{AppModel, Page};

pub struct Root {
    pub model: AppModel,
    pub focus: FocusHandle,
}

impl Root {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            model: AppModel::load(),
            focus: cx.focus_handle(),
        }
    }

    /// 搜索框 / 词条输入框的键盘输入（根元素持有焦点，点击输入框时聚焦到根）。
    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let key = keystroke.key.as_str();
        if key == "escape" {
            self.model.search_active = false;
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

fn main() {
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
        if let Err(err) = result {
            eprintln!("主窗口创建失败：{err}");
            return;
        }
        cx.activate(true);
    });
}
