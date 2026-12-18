//! 全页面视图：侧栏 + 首页 / 历史 / 使用情况 / 词典 / 设置。
//! 布局基准为 1000×700 窗口、侧栏 203px、内容列 658px（x=268..926）。

use bageshuo_rs::history::{day_label, group_by_day, HistoryEntry};
use bageshuo_rs::hotkey::HotkeyAction;
use bageshuo_rs::usage::format_duration;
use gpui::prelude::*;
use gpui::{
    div, px, rgb, rgba, svg, ClickEvent, ClipboardItem, Context, Div, ElementId, FontWeight,
    IntoElement, Rgba, SharedString,
};

use crate::state::{AppModel, Filter, HotkeyTarget, Page, Toggle, VocabFilter};
use crate::theme as t;
use crate::Root;

const NAV_ITEMS: [Page; 4] = [Page::Home, Page::History, Page::Usage, Page::Vocabulary];

// ---------------------------------------------------------------- 通用小组件

fn icon(path: &'static str, size: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path(path)
        .size(px(size))
        .flex_none()
        .text_color(color)
}

fn keycap(label: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(26.))
        .px(px(9.))
        .rounded(px(6.))
        .border_1()
        .border_b_2()
        .border_color(rgba(0xd9dce2ff))
        .bg(t::surface())
        .child(t::label(label, 11.5, FontWeight::MEDIUM, t::ink2()))
}

fn tag(label: &str) -> Div {
    div()
        .flex()
        .flex_none()
        .px(px(8.))
        .py(px(3.))
        .rounded(px(4.))
        .bg(t::chip())
        .child(t::label(
            label.to_string(),
            10.5,
            FontWeight::NORMAL,
            t::muted(),
        ))
}

fn format_number(n: i64) -> String {
    let negative = n < 0;
    let digits = n.abs().to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    if negative {
        format!("-{out}")
    } else {
        out
    }
}

fn time_label(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|dt| dt.format("%H:%M").to_string())
        .unwrap_or_default()
}

fn pretty_key(raw: &str) -> String {
    match raw.trim().to_lowercase().as_str() {
        "fn" => "Fn".into(),
        "rightalt" | "right_alt" => "右 Alt".into(),
        "leftalt" | "left_alt" | "alt" => "左 Alt".into(),
        "rightshift" | "right_shift" => "右 Shift".into(),
        "leftshift" | "left_shift" | "shift" => "左 Shift".into(),
        "rightctrl" | "right_ctrl" => "右 Ctrl".into(),
        "leftctrl" | "left_ctrl" | "ctrl" => "左 Ctrl".into(),
        "space" => "空格".into(),
        _ => raw.trim().to_string(),
    }
}

/// 把设置里的快捷键（如 `RightAlt+Shift`）展开成可显示的键帽文字。
fn hotkey_caps(keys: &[String], fallback: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let list: Vec<&String> = keys.iter().filter(|k| !k.trim().is_empty()).collect();
    if list.is_empty() {
        for f in fallback {
            out.push((*f).to_string());
        }
    } else {
        for combo in list.into_iter().take(2) {
            for token in combo.split('+') {
                let pretty = pretty_key(token);
                if !pretty.is_empty() {
                    out.push(pretty);
                }
            }
        }
    }
    out.into_iter().take(4).collect()
}

// ---------------------------------------------------------------- 侧栏

pub fn sidebar(model: &AppModel, cx: &mut Context<Root>) -> impl IntoElement {
    // Logo
    let mut col = div()
        .flex()
        .flex_col()
        .w(px(t::SIDEBAR_W))
        .h_full()
        .flex_none()
        .p(px(18.))
        .bg(t::canvas());
    col = col.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .h(px(32.))
            .child(
                gpui::img(crate::assets::logo_image())
                    .size(px(24.))
                    .rounded(px(6.)),
            )
            .child(t::label("网易叭哥说", 13.5, FontWeight::BOLD, t::ink())),
    );
    col = col.child(div().h(px(14.)).w_full());

    // 导航
    for page in NAV_ITEMS {
        let active = model.page == page;
        let item = div()
            .id(ElementId::Name(SharedString::from(format!(
                "nav-{}",
                page.label()
            ))))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(11.))
            .h(px(38.))
            .w_full()
            .px(px(11.))
            .rounded(px(8.))
            .cursor_pointer()
            .bg(if active {
                t::nav_active()
            } else {
                rgba(0x00000000)
            })
            .hover(|s| s.bg(t::nav_active()))
            .on_click(cx.listener(move |this: &mut Root, _: &ClickEvent, _, cx| {
                this.model.page = page;
                this.model.close_search();
                this.model.confirm_clear = false;
                this.model.word_input = None;
                cx.notify();
            }))
            .child(icon(
                page.icon(),
                19.,
                if active { t::ink() } else { t::nav_icon() },
            ))
            .child(t::label(
                page.label(),
                13.5,
                if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                },
                t::body_text(),
            ));
        col = col.child(item);
    }

    col = col.child(div().flex_1());

    // 下载手机版（对齐原版白色圆角卡）
    col = col.child(
        div()
            .id(ElementId::Name("nav-download".into()))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .h(px(40.))
            .w_full()
            .px(px(14.))
            .rounded(px(12.))
            .border_1()
            .border_color(t::hairline())
            .bg(t::panel())
            .cursor_pointer()
            .hover(|s| s.bg(t::chip()))
            .on_click(cx.listener(|this: &mut Root, _: &ClickEvent, _, cx| {
                this.model.toast("手机版请在手机应用商店搜索「网易叭哥说」");
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(18.))
                    .rounded_full()
                    .bg(t::solid_dark())
                    .child(icon("icons/download.svg", 11., rgb(0xffffff))),
            )
            .child(t::label(
                "下载手机版",
                13.0,
                FontWeight::MEDIUM,
                t::ink(),
            )),
    );
    col = col.child(div().h(px(10.)).w_full());

    // 底部一体化白卡：本周已输入 + 分隔线 + 用户行 & 独立设置窗入口（对齐原版）
    col = col.child(
        div()
            .flex()
            .flex_col()
            .w_full()
            .p(px(12.))
            .gap(px(10.))
            .rounded(px(14.))
            .border_1()
            .border_color(t::hairline())
            .bg(t::panel())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(t::label("本周已输入", 11.0, FontWeight::NORMAL, t::muted()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(3.))
                            .child(t::label(
                                format_number(model.week_characters),
                                18.0,
                                FontWeight::BOLD,
                                t::ink(),
                            ))
                            .child(t::label("字", 11.5, FontWeight::NORMAL, t::muted())),
                    ),
            )
            .child(t::rule())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .w(px(24.))
                            .h(px(24.))
                            .rounded_full()
                            .bg(rgba(0xe8eaedff))
                            .child(icon("icons/user.svg", 13., t::muted())),
                    )
                    .child(
                        t::label(
                            model.account_name.clone(),
                            12.5,
                            FontWeight::MEDIUM,
                            t::ink2(),
                        )
                        .flex_1()
                        .min_w(px(0.))
                        .truncate(),
                    )
                    .child(
                        div()
                            .id(ElementId::Name("open-settings".into()))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .w(px(26.))
                            .h(px(26.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(t::nav_active()))
                            .on_click(cx.listener(|this: &mut Root, _: &ClickEvent, _, cx| {
                                this.open_settings_window(cx);
                            }))
                            .child(icon("icons/gear.svg", 16., t::ink2())),
                    ),
            ),
    );
    col
}

// ---------------------------------------------------------------- 共用：历史行 / 分段控件 / 搜索框

fn history_entry_row(
    entry: &HistoryEntry,
    idx: usize,
    deletable: bool,
    cx: &mut Context<Root>,
) -> Div {
    let is_empty = entry.primary.trim().is_empty();
    let muted_row = entry.failed || is_empty;
    let primary_color = if muted_row { t::muted() } else { t::ink2() };
    let display_text = if is_empty {
        "没有识别到有效语音，请重新录音。".to_string()
    } else {
        entry.primary.clone()
    };
    let mut title_row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.))
        .min_w(px(0.));
    if muted_row {
        title_row = title_row.child(icon("icons/info.svg", 13., t::muted()));
    }
    title_row = title_row.child(
        t::label(
            display_text,
            13.0,
            if muted_row {
                FontWeight::NORMAL
            } else {
                FontWeight::SEMIBOLD
            },
            primary_color,
        )
        .min_w(px(0.))
        .truncate(),
    );

    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .flex_1()
        .min_w(px(0.))
        .child(title_row);
    if let Some(secondary) = &entry.secondary {
        body = body.child(
            t::label(secondary.clone(), 11.0, FontWeight::NORMAL, t::muted())
                .min_w(px(0.))
                .truncate(),
        );
    }
    if entry.partial {
        body = body.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.))
                .child(icon("icons/info.svg", 13., t::muted()))
                .child(t::label(
                    "内容可能不完整，已保留识别的内容",
                    11.0,
                    FontWeight::NORMAL,
                    t::muted(),
                )),
        );
    }

    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.))
        .py(px(14.))
        .w_full()
        .child(
            t::label(
                time_label(entry.sort_time),
                11.0,
                FontWeight::NORMAL,
                t::muted(),
            )
            .w(px(44.))
            .flex_none(),
        )
        .child(body)
        .child(tag(entry.display_mode.label()));

    if deletable {
        let account = entry.account.clone();
        let id = entry.id.clone();
        row = row.child(
            div()
                .id(ElementId::NamedInteger(
                    SharedString::from("del-row"),
                    idx as u64,
                ))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(24.))
                .h(px(24.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(t::chip()))
                .on_click(cx.listener(move |this: &mut Root, _: &ClickEvent, _, cx| {
                    this.model.delete_entry(&account, &id);
                    cx.notify();
                }))
                .child(icon("icons/trash.svg", 14., t::muted())),
        );
    }
    row = row.child(
        div()
            .id(ElementId::NamedInteger(
                SharedString::from("copy-row"),
                idx as u64,
            ))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(px(24.))
            .px(px(6.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|s| s.bg(t::chip()))
            .child(t::label("复制", 11.0, FontWeight::NORMAL, t::muted()))
            .on_click(cx.listener({
                let mut text = entry.primary.clone();
                if let Some(secondary) = &entry.secondary {
                    text.push('\n');
                    text.push_str(secondary);
                }
                move |this: &mut Root, _: &ClickEvent, _, cx| {
                    if text.is_empty() {
                        this.model.toast("没有可复制的内容");
                    } else {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        this.model.toast("已复制到剪贴板");
                    }
                    cx.notify();
                }
            })),
    );
    row
}

fn filter_segmented(model: &AppModel, cx: &mut Context<Root>) -> impl IntoElement {
    let mut seg = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.))
        .p(px(3.))
        .flex_none()
        .rounded(px(8.))
        .bg(t::seg_bg());
    for f in [Filter::All, Filter::Dictate, Filter::Translate] {
        let active = model.filter == f;
        seg = seg.child(
            div()
                .id(ElementId::Name(SharedString::from(format!(
                    "filter-{}",
                    f.label()
                ))))
                .flex()
                .items_center()
                .justify_center()
                .h(px(26.))
                .px(px(12.))
                .rounded(px(6.))
                .cursor_pointer()
                .bg(if active {
                    t::surface()
                } else {
                    rgba(0x00000000)
                })
                .hover(|s| s.bg(t::surface()))
                .on_click(cx.listener(move |this: &mut Root, _: &ClickEvent, _, cx| {
                    this.model.filter = f;
                    cx.notify();
                }))
                .child(t::label(
                    f.label(),
                    12.0,
                    if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    },
                    if active { t::ink() } else { t::muted() },
                )),
        );
    }
    seg
}

fn search_box(model: &AppModel, cx: &mut Context<Root>) -> impl IntoElement {
    let empty = model.search_query.is_empty();
    let shown = if empty {
        "搜索…".to_string()
    } else {
        model.search_query.clone()
    };
    div()
        .id(ElementId::Name("search-box".into()))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .w(px(200.))
        .h(px(30.))
        .px(px(10.))
        .rounded(px(8.))
        .bg(t::seg_bg())
        .cursor_pointer()
        .on_click(cx.listener(|this: &mut Root, _: &ClickEvent, window, cx| {
            window.focus(&this.focus);
            cx.notify();
        }))
        .child(icon("icons/search.svg", 14., t::muted()))
        .child(
            t::label(
                shown,
                12.0,
                FontWeight::NORMAL,
                if empty { t::muted() } else { t::ink2() },
            )
            .flex_1()
            .min_w(px(0.))
            .truncate(),
        )
        .child(t::label("|", 12.0, FontWeight::NORMAL, t::blue()))
}

// ---------------------------------------------------------------- 首页

#[allow(clippy::too_many_arguments)]
fn mode_row(
    id: &'static str,
    action: HotkeyAction,
    title: &'static str,
    subtitle: &'static str,
    icon_path: &'static str,
    keys: Vec<String>,
    credentials_ready: bool,
    active: bool,
    cx: &mut Context<Root>,
) -> impl IntoElement {
    let mut right = div().flex().flex_row().items_center().gap(px(5.));
    if active {
        right = right.child(t::label("点击结束", 11.5, FontWeight::SEMIBOLD, t::blue()));
    } else {
        for k in keys {
            right = right.child(keycap(k));
        }
    }
    div()
        .id(ElementId::Name(SharedString::from(id)))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.))
        .w_full()
        .p(px(14.))
        .rounded(px(12.))
        .border_1()
        .border_color(t::hairline())
        .bg(t::surface())
        .cursor_pointer()
        .hover(|s| s.bg(t::chip()))
        .on_click(cx.listener(move |this: &mut Root, _: &ClickEvent, _, cx| {
            if credentials_ready {
                this.toggle_dictation(action, cx);
            } else {
                this.model
                    .toast("尚未配置 BAGESHUO_SECRET，无法连接转写服务");
                cx.notify();
            }
        }))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(34.))
                .h(px(34.))
                .rounded(px(10.))
                .bg(t::chip())
                .child(icon(icon_path, 18., t::ink2())),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .flex_1()
                .min_w(px(0.))
                .child(t::label(title, 14.0, FontWeight::SEMIBOLD, t::ink()))
                .child(t::label(subtitle, 11.5, FontWeight::NORMAL, t::muted())),
        )
        .child(right)
}

pub fn home(model: &AppModel, cx: &mut Context<Root>) -> impl IntoElement {
    let today = model.today_entries();
    let today_count = model
        .entries
        .iter()
        .filter(|e| day_label(e.sort_time) == "今天")
        .count();
    let polish_keys = hotkey_caps(&model.settings.settings.polish_hotkeys, &["Right Alt"]);
    let translate_keys = hotkey_caps(
        &model.settings.settings.translate_hotkeys,
        &["Right Alt", "Shift"],
    );

    let mut title_row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .w_full()
        .child(t::label("按下", 20.0, FontWeight::BOLD, t::ink()));
    for k in polish_keys.clone() {
        title_row = title_row.child(keycap(k));
    }
    title_row = title_row
        .child(t::label(
            "立即开始，释放你的键盘",
            20.0,
            FontWeight::BOLD,
            t::ink(),
        ))
        .child(div().flex_1())
        .child(t::label("查看演示", 12.0, FontWeight::NORMAL, t::muted()))
        .child(icon("icons/info.svg", 14., t::muted()));

    let today_header = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .w_full()
        .child(t::label("今天", 13.0, FontWeight::SEMIBOLD, t::ink()))
        .child(t::label(
            today_count.to_string(),
            12.0,
            FontWeight::NORMAL,
            t::muted(),
        ))
        .child(div().flex_1())
        .child(
            div()
                .id(ElementId::Name("home-search".into()))
                .flex()
                .items_center()
                .justify_center()
                .w(px(26.))
                .h(px(26.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(t::chip()))
                .on_click(cx.listener(|this: &mut Root, _: &ClickEvent, window, cx| {
                    this.model.page = Page::History;
                    this.model.search_active = true;
                    window.focus(&this.focus);
                    cx.notify();
                }))
                .child(icon("icons/search.svg", 16., t::muted())),
        )
        .child(
            div()
                .id(ElementId::Name("home-goto-history".into()))
                .flex()
                .items_center()
                .justify_center()
                .w(px(26.))
                .h(px(26.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(t::chip()))
                .on_click(cx.listener(|this: &mut Root, _: &ClickEvent, _, cx| {
                    this.model.page = Page::History;
                    cx.notify();
                }))
                .child(icon("icons/chevron.svg", 16., t::muted())),
        );

    let mut list = div()
        .id(ElementId::Name("home-list".into()))
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .w_full()
        .overflow_y_scroll()
        .pt(px(4.));
    if today.is_empty() {
        let empty_text = if model.entries.is_empty() {
            "还没有历史记录，按下快捷键开始口述吧"
        } else {
            "今天还没有记录"
        };
        list = list.child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .py(px(64.))
                .w_full()
                .child(t::label(empty_text, 12.5, FontWeight::NORMAL, t::muted())),
        );
    } else {
        let total = today.len();
        for (i, entry) in today.iter().enumerate() {
            list = list.child(history_entry_row(entry, i, false, cx));
            if i + 1 < total {
                list = list.child(t::rule());
            }
        }
    }

    div()
        .flex()
        .flex_col()
        .size_full()
        .p(px(26.))
        .child(title_row)
        .child(div().h(px(18.)).w_full())
        .child(mode_row(
            "home-mode-dictate",
            HotkeyAction::Polish,
            "口述",
            "将你的想法变成文字",
            "icons/mic.svg",
            polish_keys,
            model.credentials_ready,
            model.recorder.active && model.recorder.action == Some(HotkeyAction::Polish),
            cx,
        ))
        .child(div().h(px(10.)).w_full())
        .child(mode_row(
            "home-mode-translate",
            HotkeyAction::Translate,
            "翻译",
            "地道的专业翻译",
            "icons/translate.svg",
            translate_keys,
            model.credentials_ready,
            model.recorder.active && model.recorder.action == Some(HotkeyAction::Translate),
            cx,
        ))
        .child(div().h(px(18.)).w_full())
        .child(today_header)
        .child(div().h(px(2.)).w_full())
        .child(list)
}

// ---------------------------------------------------------------- 历史

pub fn history(model: &AppModel, cx: &mut Context<Root>) -> impl IntoElement {
    let header = div()
        .flex()
        .flex_row()
        .items_center()
        .w_full()
        .child(t::title("历史"));

    let mut controls = div()
        .flex()
        .flex_row()
        .items_center()
        .w_full()
        .child(filter_segmented(model, cx))
        .child(div().flex_1());
    if model.search_active {
        controls = controls.child(search_box(model, cx));
    } else {
        controls = controls.child(
            div()
                .id(ElementId::Name("history-search-toggle".into()))
                .flex()
                .items_center()
                .justify_center()
                .w(px(28.))
                .h(px(28.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(t::chip()))
                .on_click(cx.listener(|this: &mut Root, _: &ClickEvent, window, cx| {
                    this.model.search_active = true;
                    window.focus(&this.focus);
                    cx.notify();
                }))
                .child(icon("icons/search.svg", 16., t::muted())),
        );
        controls = controls.child(
            div()
                .id(ElementId::Name("history-more".into()))
                .flex()
                .items_center()
                .justify_center()
                .w(px(28.))
                .h(px(28.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(t::chip()))
                .on_click(cx.listener(|this: &mut Root, _: &ClickEvent, _, cx| {
                    if this.model.confirm_clear {
                        this.model.clear_history();
                    } else {
                        this.model.confirm_clear = true;
                        this.model.toast("再次点击 ⋮ 确认清空全部本地历史");
                    }
                    cx.notify();
                }))
                .child(icon("icons/more.svg", 16., t::muted())),
        );
    }

    // 保存历史横幅（保留策略）
    let banner = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.))
        .w_full()
        .p(px(14.))
        .rounded(px(12.))
        .bg(t::seg_bg())
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .flex_1()
                .child(t::label("保存历史", 13.0, FontWeight::SEMIBOLD, t::ink()))
                .child(t::label(
                    "历史记录仅保存在本地",
                    11.0,
                    FontWeight::NORMAL,
                    t::muted(),
                )),
        )
        .child(
            div()
                .id(ElementId::Name("retention-cycle".into()))
                .flex()
                .flex_row()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .h(px(28.))
                .px(px(10.))
                .rounded(px(8.))
                .bg(t::surface())
                .border_1()
                .border_color(t::hairline())
                .cursor_pointer()
                .hover(|s| s.bg(t::chip()))
                .on_click(cx.listener(|this: &mut Root, _: &ClickEvent, _, cx| {
                    this.model.cycle_retention();
                    cx.notify();
                }))
                .child(t::label(
                    model.retention_label(),
                    12.0,
                    FontWeight::NORMAL,
                    t::ink2(),
                ))
                .child(icon("icons/chevron.svg", 12., t::muted())),
        );

    // 列表
    let groups = group_by_day(&model.visible_entries());
    let mut list = div()
        .id(ElementId::Name("history-list".into()))
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .w_full()
        .overflow_y_scroll();
    if let Some(err) = &model.load_error {
        list = list.child(div().pt(px(14.)).child(t::label(
            err.clone(),
            12.0,
            FontWeight::NORMAL,
            t::muted(),
        )));
    }
    if groups.is_empty() {
        let empty_text = if model.active_search_query().is_empty() {
            "暂无历史记录"
        } else {
            "没有匹配的记录"
        };
        list = list.child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .py(px(80.))
                .w_full()
                .child(t::label(empty_text, 12.5, FontWeight::NORMAL, t::muted())),
        );
    } else {
        let mut row_idx = 0usize;
        for (label, entries) in &groups {
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .pt(px(16.))
                    .pb(px(4.))
                    .w_full()
                    .child(t::label(
                        label.clone(),
                        12.5,
                        FontWeight::SEMIBOLD,
                        t::ink(),
                    ))
                    .child(t::label(
                        format!("{} 条", entries.len()),
                        11.0,
                        FontWeight::NORMAL,
                        t::muted(),
                    )),
            );
            for entry in entries {
                list = list.child(history_entry_row(entry, row_idx, true, cx));
                row_idx += 1;
                list = list.child(t::rule());
            }
        }
    }

    div()
        .flex()
        .flex_col()
        .size_full()
        .p(px(26.))
        .child(header)
        .child(div().h(px(14.)).w_full())
        .child(controls)
        .child(div().h(px(14.)).w_full())
        .child(banner)
        .child(div().h(px(4.)).w_full())
        .child(list)
}

// ---------------------------------------------------------------- 使用情况

fn stat_item(icon_path: &'static str, value: String, label: &'static str) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(9.))
        .child(icon(icon_path, 15., t::amber()))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(t::label(value, 13.0, FontWeight::SEMIBOLD, t::ink()))
                .child(t::label(label, 10.5, FontWeight::NORMAL, t::muted())),
        )
}

pub fn usage(model: &AppModel, cx: &mut Context<Root>) -> impl IntoElement {
    let local_summary = model.summary();
    let local_heat = model.heatmap();
    let local_streak = model.streak();

    // 优先使用已同步的云端总览数据（对齐官方版「本周录入字数 / 速度提升 / 累计字数 / 打卡天数」）。
    let (
        weekly_chars,
        total_chars,
        total_duration_ms,
        completed_count,
        avg_speed,
        speed_boost_pct,
        dictate_pct,
        active_days,
        streak,
    ) = if let Some(ov) = &model.cloud_overview {
        let week_total = (ov.weekly_dictate_chars + ov.weekly_translate_chars).max(1);
        let dp = ((ov.weekly_dictate_chars as f64 / week_total as f64) * 100.0).round() as i64;
        (
            ov.weekly_chars.max(model.week_characters),
            ov.total_chars.max(local_summary.total_characters),
            ov.total_duration_ms.max(local_summary.total_duration_ms),
            ov.completed_count.max(local_summary.count),
            if ov.avg_speed > 0 {
                ov.avg_speed
            } else {
                local_summary.speed_or_estimate()
            },
            ov.speed_improvement_pct,
            dp,
            ov.active_days,
            ov.longest_streak.max(local_streak),
        )
    } else {
        (
            model.week_characters.max(local_summary.total_characters),
            local_summary.total_characters,
            local_summary.total_duration_ms,
            local_summary.count,
            local_summary.speed_or_estimate(),
            0,
            local_summary.dictate_percent(),
            local_heat.iter().filter(|d| d.count > 0).count() as i64,
            local_streak,
        )
    };

    // 将云端每日打卡数合并到本地 86 天热力图桶中。
    let mut heat = local_heat;
    if let Some(ov) = &model.cloud_overview {
        use chrono::TimeZone;
        for (date_str, chars) in &ov.daily {
            if *chars <= 0 {
                continue;
            }
            if let Ok(naive) = chrono::NaiveDate::parse_from_str(date_str, "%Y-%m-%d") {
                if let Some(dt) = naive
                    .and_hms_opt(0, 0, 0)
                    .and_then(|n| chrono::Local.from_local_datetime(&n).single())
                {
                    let ms = dt.timestamp_millis();
                    if let Some(slot) = heat
                        .iter_mut()
                        .find(|b| (b.day_start_ms - ms).abs() < 43_200_000)
                    {
                        slot.characters = slot.characters.max(*chars);
                        slot.count = slot.count.max(1);
                    }
                }
            }
        }
    }

    let share_text = format!(
        "我在网易叭哥说本周输入 {} 字、累计输入 {} 字，平均速度 {} 字/分钟，一起来试试吧！",
        format_number(weekly_chars),
        format_number(total_chars),
        avg_speed
    );

    // 顶部：标题 + 操作
    let controls = div()
        .flex()
        .flex_row()
        .items_center()
        .w_full()
        .child(filter_segmented(model, cx))
        .child(div().flex_1())
        .child(
            div()
                .id(ElementId::Name("usage-share".into()))
                .flex()
                .flex_row()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .h(px(32.))
                .px(px(12.))
                .rounded(px(8.))
                .bg(t::surface())
                .border_1()
                .border_color(t::hairline())
                .cursor_pointer()
                .hover(|s| s.bg(t::chip()))
                .on_click(cx.listener(move |this: &mut Root, _: &ClickEvent, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(share_text.clone()));
                    this.model.toast("已复制分享文案到剪贴板");
                    cx.notify();
                }))
                .child(icon("icons/share.svg", 14., t::ink2()))
                .child(t::label("分享给好友", 12.0, FontWeight::NORMAL, t::ink2())),
        );

    // 统计：左侧橙色大卡
    let ring = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(96.))
        .h(px(96.))
        .rounded(px(48.))
        .bg(t::amber())
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(2.))
                .w(px(80.))
                .h(px(80.))
                .rounded(px(40.))
                .bg(t::cream())
                .child(t::label(
                    format_number(weekly_chars),
                    15.0,
                    FontWeight::BOLD,
                    t::ink(),
                ))
                .child(t::label(
                    "本周录入字数",
                    9.0,
                    FontWeight::NORMAL,
                    t::muted(),
                )),
        );

    let middle_metric = if speed_boost_pct > 0 {
        stat_item(
            "icons/bolt.svg",
            format!("{speed_boost_pct}%"),
            "速度提升",
        )
    } else {
        stat_item("icons/gauge.svg", format!("{dictate_pct}%"), "口述占比")
    };

    let big_card = div()
        .flex()
        .flex_row()
        .flex_1()
        .min_w(px(0.))
        .items_center()
        .gap(px(18.))
        .p(px(16.))
        .rounded(px(14.))
        .border_1()
        .border_color(t::cream_border())
        .bg(t::cream())
        .child(ring)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .flex_1()
                .min_w(px(0.))
                .child(stat_item(
                    "icons/clock.svg",
                    format_duration(total_duration_ms),
                    "使用时长",
                ))
                .child(middle_metric)
                .child(stat_item(
                    "icons/mic.svg",
                    format_number(completed_count),
                    "使用次数",
                )),
        );

    let small_speed = div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .p(px(14.))
        .rounded(px(12.))
        .border_1()
        .border_color(t::hairline())
        .bg(t::surface())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(3.))
                .child(t::label(
                    format_number(avg_speed),
                    16.0,
                    FontWeight::BOLD,
                    t::ink(),
                ))
                .child(t::label("字/分钟", 10.0, FontWeight::NORMAL, t::muted())),
        )
        .child(t::label("平均速度", 11.0, FontWeight::NORMAL, t::muted()));

    let small_total = div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .p(px(14.))
        .rounded(px(12.))
        .border_1()
        .border_color(t::hairline())
        .bg(t::surface())
        .child(t::label(
            format_number(total_chars),
            16.0,
            FontWeight::BOLD,
            t::ink(),
        ))
        .child(t::label(
            "累计录入字数",
            11.0,
            FontWeight::NORMAL,
            t::muted(),
        ));

    let stats = div()
        .flex()
        .flex_row()
        .gap(px(12.))
        .w_full()
        .child(big_card)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .w(px(184.))
                .flex_none()
                .child(small_speed)
                .child(small_total),
        );

    // 头部：显示实际打卡天数与最长连续天数
    let heat_title = if active_days > 0 {
        format!("{active_days} 天打卡")
    } else {
        "86 天打卡".to_string()
    };
    let max_chars = heat.iter().map(|d| d.characters).max().unwrap_or(0).max(1);
    let mut grid = div().flex().flex_row().gap(px(5.));
    let cols = heat.len().div_ceil(7);
    for col in 0..cols {
        let mut column = div().flex().flex_col().gap(px(5.));
        for row in 0..7 {
            let idx = col * 7 + row;
            let dot = match heat.get(idx) {
                Some(day) if day.count > 0 => {
                    if day.characters * 2 >= max_chars {
                        t::amber()
                    } else {
                        t::amber_light()
                    }
                }
                _ => t::divider(),
            };
            column = column.child(div().w(px(11.)).h(px(11.)).rounded(px(3.)).bg(dot));
        }
        grid = grid.child(column);
    }

    let legend = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.))
        .child(t::label("少", 10.0, FontWeight::NORMAL, t::muted()))
        .child(div().w(px(9.)).h(px(9.)).rounded(px(2.)).bg(t::divider()))
        .child(
            div()
                .w(px(9.))
                .h(px(9.))
                .rounded(px(2.))
                .bg(t::amber_light()),
        )
        .child(div().w(px(9.)).h(px(9.)).rounded(px(2.)).bg(t::amber()))
        .child(t::label("多", 10.0, FontWeight::NORMAL, t::muted()));

    let heat_card = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .gap(px(14.))
        .p(px(16.))
        .w_full()
        .rounded(px(14.))
        .border_1()
        .border_color(t::hairline())
        .bg(t::surface())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .w_full()
                .child(t::label(heat_title, 13.5, FontWeight::SEMIBOLD, t::ink()))
                .child(div().flex_1())
                .child(t::label(
                    format!("最长连续 {streak} 天"),
                    11.0,
                    FontWeight::NORMAL,
                    t::muted(),
                )),
        )
        .child(grid)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .w_full()
                .child(t::label(
                    "近 86 天输入记录",
                    10.5,
                    FontWeight::NORMAL,
                    t::muted(),
                ))
                .child(div().flex_1())
                .child(legend),
        );

    div()
        .flex()
        .flex_col()
        .size_full()
        .p(px(26.))
        .child(t::title("使用情况"))
        .child(div().h(px(14.)).w_full())
        .child(controls)
        .child(div().h(px(14.)).w_full())
        .child(stats)
        .child(div().h(px(12.)).w_full())
        .child(heat_card)
}

// ---------------------------------------------------------------- 词典

pub fn vocabulary(model: &AppModel, cx: &mut Context<Root>) -> impl IntoElement {
    // 标题 + 添加词条
    let mut header = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .w_full()
        .child(t::title("词典"))
        .child(icon("icons/info.svg", 14., t::muted()))
        .child(div().flex_1());
    if model.word_input.is_none() {
        header = header.child(
            div()
                .id(ElementId::Name("vocab-add".into()))
                .flex()
                .flex_row()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .h(px(30.))
                .px(px(12.))
                .rounded(px(8.))
                .bg(t::solid_dark())
                .cursor_pointer()
                .on_click(cx.listener(|this: &mut Root, _: &ClickEvent, window, cx| {
                    this.model.word_input = Some(String::new());
                    this.model.close_search();
                    window.focus(&this.focus);
                    cx.notify();
                }))
                .child(icon("icons/plus.svg", 13., t::surface()))
                .child(t::label("添加词条", 12.0, FontWeight::MEDIUM, t::surface())),
        );
    }

    // 词条输入框（添加模式）
    let mut input_row = div().flex().flex_row().items_center().gap(px(8.)).w_full();
    if let Some(input) = &model.word_input {
        let empty = input.is_empty();
        let shown = if empty {
            "输入词条，回车保存".to_string()
        } else {
            input.clone()
        };
        input_row = input_row.child(
            div()
                .id(ElementId::Name("word-input-box".into()))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.))
                .flex_1()
                .h(px(34.))
                .px(px(10.))
                .rounded(px(8.))
                .bg(t::seg_bg())
                .cursor_pointer()
                .on_click(cx.listener(|this: &mut Root, _: &ClickEvent, window, cx| {
                    window.focus(&this.focus);
                    cx.notify();
                }))
                .child(
                    t::label(
                        shown,
                        12.5,
                        FontWeight::NORMAL,
                        if empty { t::muted() } else { t::ink2() },
                    )
                    .flex_1()
                    .min_w(px(0.))
                    .truncate(),
                )
                .child(t::label("|", 12.5, FontWeight::NORMAL, t::blue())),
        );
        input_row = input_row.child(div().flex_none().child(t::label(
            "Enter 保存 · Esc 取消",
            10.5,
            FontWeight::NORMAL,
            t::muted(),
        )));
    }

    // 筛选 + 搜索
    let mut seg = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.))
        .p(px(3.))
        .flex_none()
        .rounded(px(8.))
        .bg(t::seg_bg());
    for f in VocabFilter::ALL {
        let active = model.vocab_filter == f;
        seg = seg.child(
            div()
                .id(ElementId::Name(SharedString::from(format!(
                    "vocab-filter-{}",
                    f.label()
                ))))
                .flex()
                .items_center()
                .justify_center()
                .h(px(26.))
                .px(px(12.))
                .rounded(px(6.))
                .cursor_pointer()
                .bg(if active {
                    t::surface()
                } else {
                    rgba(0x00000000)
                })
                .hover(|s| s.bg(t::surface()))
                .on_click(cx.listener(move |this: &mut Root, _: &ClickEvent, _, cx| {
                    this.model.vocab_filter = f;
                    cx.notify();
                }))
                .child(t::label(
                    f.label(),
                    12.0,
                    if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    },
                    if active { t::ink() } else { t::muted() },
                )),
        );
    }

    let mut controls = div()
        .flex()
        .flex_row()
        .items_center()
        .w_full()
        .child(seg)
        .child(div().flex_1());
    if model.search_active {
        controls = controls.child(search_box(model, cx));
    } else {
        controls = controls.child(
            div()
                .id(ElementId::Name("vocab-search-toggle".into()))
                .flex()
                .items_center()
                .justify_center()
                .w(px(28.))
                .h(px(28.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(t::chip()))
                .on_click(cx.listener(|this: &mut Root, _: &ClickEvent, window, cx| {
                    this.model.search_active = true;
                    this.model.word_input = None;
                    window.focus(&this.focus);
                    cx.notify();
                }))
                .child(icon("icons/search.svg", 16., t::muted())),
        );
    }

    // 词条列表
    let words = model.visible_words();
    let mut list = div()
        .id(ElementId::Name("vocab-list".into()))
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .w_full()
        .overflow_y_scroll();
    if words.is_empty() {
        let empty_text = if !model.active_search_query().is_empty() {
            "没有匹配的词条"
        } else if model.vocab_filter == VocabFilter::Auto {
            "暂无自动识别的词条"
        } else {
            "还没有添加词条"
        };
        list = list.child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .py(px(90.))
                .w_full()
                .child(icon("icons/book.svg", 30., t::hairline()))
                .child(t::label(empty_text, 12.5, FontWeight::NORMAL, t::muted())),
        );
    } else {
        for (i, word) in words.iter().enumerate() {
            let target = word.clone();
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.))
                    .py(px(12.))
                    .w_full()
                    .child(icon("icons/book.svg", 15., t::muted()))
                    .child(
                        t::label(word.clone(), 13.5, FontWeight::NORMAL, t::ink2())
                            .flex_1()
                            .min_w(px(0.))
                            .truncate(),
                    )
                    .child(tag("手动添加"))
                    .child(
                        div()
                            .id(ElementId::NamedInteger(
                                SharedString::from("del-word"),
                                i as u64,
                            ))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .w(px(24.))
                            .h(px(24.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(t::chip()))
                            .on_click(cx.listener(move |this: &mut Root, _: &ClickEvent, _, cx| {
                                this.model.remove_word(&target);
                                cx.notify();
                            }))
                            .child(icon("icons/trash.svg", 14., t::muted())),
                    ),
            );
            list = list.child(t::rule());
        }
    }

    div()
        .flex()
        .flex_col()
        .size_full()
        .p(px(26.))
        .child(header)
        .child(div().h(px(12.)).w_full())
        .child(input_row)
        .child(controls)
        .child(div().h(px(6.)).w_full())
        .child(list)
}

// ---------------------------------------------------------------- 设置

fn perm_row(
    icon_path: &'static str,
    title: &'static str,
    desc: &'static str,
    status: &'static str,
    hint: &'static str,
    idx: u64,
    cx: &mut Context<Root>,
) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .py(px(4.))
        .w_full()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(32.))
                .h(px(32.))
                .rounded(px(16.))
                .bg(t::success_bg())
                .child(icon(icon_path, 16., t::success())),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .flex_1()
                .min_w(px(0.))
                .child(t::label(title, 13.0, FontWeight::MEDIUM, t::ink2()))
                .child(t::label(desc, 11.0, FontWeight::NORMAL, t::muted())),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(4.))
                        .bg(t::success_bg())
                        .child(t::label(status, 10.5, FontWeight::NORMAL, t::success())),
                )
                .child(
                    div()
                        .id(ElementId::NamedInteger(
                            SharedString::from("perm-manage"),
                            idx,
                        ))
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(px(24.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(t::hairline())
                        .cursor_pointer()
                        .hover(|s| s.bg(t::chip()))
                        .on_click(cx.listener(move |this: &mut Root, _: &ClickEvent, _, cx| {
                            this.model.toast(hint);
                            cx.notify();
                        }))
                        .child(t::label("管理", 11.5, FontWeight::NORMAL, t::ink2())),
                ),
        )
}

fn action_button(
    id: &'static str,
    label: &'static str,
    primary: bool,
    cx: &mut Context<Root>,
    action: impl Fn(&mut Root, &mut Context<Root>) + 'static,
) -> impl IntoElement {
    div()
        .id(ElementId::Name(SharedString::from(id)))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(28.))
        .px(px(12.))
        .rounded(px(6.))
        .border_1()
        .border_color(if primary { t::amber() } else { t::hairline() })
        .bg(if primary { t::amber() } else { t::surface() })
        .cursor_pointer()
        .hover(|s| s.opacity(0.9))
        .on_click(cx.listener(move |this: &mut Root, _: &ClickEvent, _, cx| {
            action(this, cx);
        }))
        .child(t::label(
            label,
            12.0,
            FontWeight::MEDIUM,
            if primary { t::surface() } else { t::ink2() },
        ))
}

fn hotkey_row(
    title: &'static str,
    desc: &'static str,
    keys: Vec<String>,
    target: HotkeyTarget,
    recording: bool,
    idx: u64,
    cx: &mut Context<Root>,
) -> impl IntoElement {
    let caps_inner = if recording {
        div().flex().flex_row().items_center().gap(px(5.)).child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .h(px(24.))
                .px(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(t::amber())
                .bg(t::surface())
                .child(t::label(
                    "按下快捷键…",
                    11.5,
                    FontWeight::MEDIUM,
                    t::amber(),
                )),
        )
    } else {
        let mut caps = div().flex().flex_row().items_center().gap(px(5.));
        for k in keys {
            caps = caps.child(keycap(k));
        }
        caps
    };
    let caps = div()
        .id(ElementId::NamedInteger(
            SharedString::from("record-hotkey"),
            idx,
        ))
        .cursor_pointer()
        .on_click(cx.listener(move |this: &mut Root, _: &ClickEvent, _, cx| {
            this.model.start_hotkey_record(target, false);
            cx.notify();
        }))
        .child(caps_inner);
    let secondary = if recording {
        div()
            .id(ElementId::NamedInteger(
                SharedString::from("cancel-hotkey"),
                idx,
            ))
            .cursor_pointer()
            .on_click(cx.listener(|this: &mut Root, _: &ClickEvent, _, cx| {
                this.model.cancel_hotkey_record();
                cx.notify();
            }))
            .child(t::label("取消录制", 10.5, FontWeight::NORMAL, t::muted()))
    } else {
        div()
            .id(ElementId::NamedInteger(
                SharedString::from("add-hotkey"),
                idx,
            ))
            .cursor_pointer()
            .on_click(cx.listener(move |this: &mut Root, _: &ClickEvent, _, cx| {
                this.model.start_hotkey_record(target, true);
                cx.notify();
            }))
            .child(t::label(
                "+ 添加另一个",
                10.5,
                FontWeight::NORMAL,
                t::muted(),
            ))
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.))
        .py(px(10.))
        .w_full()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .flex_1()
                .min_w(px(0.))
                .child(t::label(title, 13.0, FontWeight::MEDIUM, t::ink2()))
                .child(t::label(desc, 11.0, FontWeight::NORMAL, t::muted())),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_end()
                .gap(px(5.))
                .child(caps)
                .child(secondary),
        )
}

pub fn settings(model: &AppModel, cx: &mut Context<Root>) -> impl IntoElement {
    // 语言切换
    let zh = model.is_chinese();
    let mut lang = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.))
        .p(px(3.))
        .flex_none()
        .rounded(px(8.))
        .bg(t::seg_bg());
    for (label, code, active) in [("中文", "zh-CN", zh), ("EN", "en-US", !zh)] {
        lang = lang.child(
            div()
                .id(ElementId::Name(SharedString::from(format!("lang-{code}"))))
                .flex()
                .items_center()
                .justify_center()
                .h(px(24.))
                .px(px(10.))
                .rounded(px(6.))
                .cursor_pointer()
                .bg(if active {
                    t::surface()
                } else {
                    rgba(0x00000000)
                })
                .on_click(cx.listener(move |this: &mut Root, _: &ClickEvent, _, cx| {
                    this.model.set_ui_language(code);
                    cx.notify();
                }))
                .child(t::label(
                    label,
                    11.5,
                    if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    },
                    if active { t::ink() } else { t::muted() },
                )),
        );
    }

    let header = div()
        .flex()
        .flex_row()
        .items_center()
        .w_full()
        .child(t::title("设置"))
        .child(div().flex_1())
        .child(lang);

    // 账户卡片
    let mut account_buttons = div().flex().flex_row().items_center().gap(px(8.));
    if model.logged_in {
        account_buttons = account_buttons
            .child(action_button(
                "account-refresh",
                "刷新",
                false,
                cx,
                |this, cx| {
                    this.model.refresh_account_with_feedback();
                    cx.notify();
                },
            ))
            .child(action_button(
                "account-logout",
                "退出登录",
                false,
                cx,
                |this, cx| {
                    this.model.logout_account();
                    cx.notify();
                },
            ));
    } else {
        account_buttons = account_buttons
            .child(action_button(
                "account-refresh",
                "刷新",
                false,
                cx,
                |this, cx| {
                    this.model.refresh_account_with_feedback();
                    cx.notify();
                },
            ))
            .child(action_button(
                "account-login",
                "登录",
                true,
                cx,
                |this, cx| {
                    this.model.open_login();
                    cx.notify();
                },
            ));
    }
    let account_card = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.))
        .p(px(16.))
        .w_full()
        .rounded(px(12.))
        .border_1()
        .border_color(t::hairline())
        .bg(t::surface())
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(36.))
                .h(px(36.))
                .rounded(px(18.))
                .bg(t::amber())
                .child(t::label(
                    model.avatar_initial.clone(),
                    14.0,
                    FontWeight::BOLD,
                    t::surface(),
                )),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .flex_1()
                .min_w(px(0.))
                .child(t::label(
                    model.account_name.clone(),
                    13.5,
                    FontWeight::SEMIBOLD,
                    t::ink(),
                ))
                .child(t::label(
                    if model.logged_in {
                        "已登录"
                    } else {
                        "未登录 · 本地模式"
                    },
                    11.0,
                    FontWeight::NORMAL,
                    t::muted(),
                )),
        )
        .child(account_buttons);

    // 权限设置卡片
    let permission_card = div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .p(px(16.))
        .w_full()
        .rounded(px(12.))
        .border_1()
        .border_color(t::hairline())
        .bg(t::surface())
        .child(t::label("权限设置", 13.5, FontWeight::SEMIBOLD, t::ink()))
        .child(t::label(
            "权限只在对应功能需要时使用。修改系统设置后，本页会自动刷新。",
            11.0,
            FontWeight::NORMAL,
            t::muted(),
        ))
        .child(perm_row(
            "icons/mic.svg",
            "麦克风",
            "用于录制语音并发送给语音识别服务。",
            "系统管理",
            "在 系统设置 > 隐私和安全性 > 麦克风 中允许应用使用麦克风",
            1,
            cx,
        ))
        .child(t::rule())
        .child(perm_row(
            "icons/shield.svg",
            "辅助功能",
            "用于监听全局快捷键，并将结果写入当前输入框。",
            "系统提供",
            "全局热键与自动粘贴由系统接口提供，无需额外授权",
            2,
            cx,
        ));

    // 快捷键设置卡片
    let polish_keys = hotkey_caps(&model.settings.settings.polish_hotkeys, &["Right Alt"]);
    let translate_keys = hotkey_caps(
        &model.settings.settings.translate_hotkeys,
        &["Right Alt", "Shift"],
    );
    let polish_recording = model
        .recording_hotkey
        .is_some_and(|r| r.target == HotkeyTarget::Polish);
    let translate_recording = model
        .recording_hotkey
        .is_some_and(|r| r.target == HotkeyTarget::Translate);
    let hotkey_card = div()
        .flex()
        .flex_col()
        .p(px(16.))
        .w_full()
        .rounded(px(12.))
        .border_1()
        .border_color(t::hairline())
        .bg(t::surface())
        .child(t::label("快捷键设置", 13.5, FontWeight::SEMIBOLD, t::ink()))
        .child(div().h(px(6.)).w_full())
        .child(hotkey_row(
            "语音润色快捷键",
            "LLM 整理 ASR 原文",
            polish_keys,
            HotkeyTarget::Polish,
            polish_recording,
            1,
            cx,
        ))
        .child(t::rule())
        .child(hotkey_row(
            "翻译快捷键",
            "翻译已选中的目标语言",
            translate_keys,
            HotkeyTarget::Translate,
            translate_recording,
            2,
            cx,
        ));

    // 更多设置（开关列表）
    let mut toggle_card = div()
        .flex()
        .flex_col()
        .p(px(16.))
        .w_full()
        .rounded(px(12.))
        .border_1()
        .border_color(t::hairline())
        .bg(t::surface())
        .child(t::label("更多设置", 13.5, FontWeight::SEMIBOLD, t::ink()))
        .child(div().h(px(4.)).w_full());
    let total = Toggle::ALL.len();
    for (i, toggle) in Toggle::ALL.iter().enumerate() {
        let toggle = *toggle;
        let on = model.toggle_value(toggle);
        let track = div()
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .w(px(34.))
            .h(px(20.))
            .px(px(2.))
            .rounded(px(10.))
            .bg(if on { t::blue() } else { t::hairline() });
        let track = if on {
            track.justify_end()
        } else {
            track.justify_start()
        };
        let track = track.child(div().w(px(16.)).h(px(16.)).rounded(px(8.)).bg(t::surface()));
        toggle_card = toggle_card.child(
            div()
                .id(ElementId::NamedInteger(
                    SharedString::from("toggle-row"),
                    i as u64,
                ))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.))
                .py(px(11.))
                .w_full()
                .cursor_pointer()
                .on_click(cx.listener(move |this: &mut Root, _: &ClickEvent, _, cx| {
                    this.model.flip_toggle(toggle);
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .flex_1()
                        .min_w(px(0.))
                        .child(t::label(
                            toggle.label(),
                            13.0,
                            FontWeight::MEDIUM,
                            t::ink2(),
                        ))
                        .child(t::label(
                            toggle.description(),
                            11.0,
                            FontWeight::NORMAL,
                            t::muted(),
                        )),
                )
                .child(track),
        );
        if i + 1 < total {
            toggle_card = toggle_card.child(t::rule());
        }
    }

    let scroll = div()
        .id(ElementId::Name("settings-scroll".into()))
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .w_full()
        .overflow_y_scroll()
        .gap(px(12.))
        .pt(px(14.))
        .child(account_card)
        .child(permission_card)
        .child(hotkey_card)
        .child(toggle_card)
        .child(div().h(px(8.)).w_full());

    div()
        .flex()
        .flex_col()
        .size_full()
        .p(px(26.))
        .child(header)
        .child(div().h(px(6.)).w_full())
        .child(t::label(
            "修改快捷键和语音处理选项",
            12.0,
            FontWeight::NORMAL,
            t::muted(),
        ))
        .child(scroll)
}
