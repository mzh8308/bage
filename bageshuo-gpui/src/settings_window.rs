//! 独立设置窗口（对齐原版 `网易叭哥说设置` 676×480 双栏窗口）。
//!
//! 左侧 7 个分类标签：常规 / 快捷键 / 权限设置 / 账户 / 叭哥伙伴 / 意见反馈 / 关于；
//! 所有修改通过 [`SettingsCommand`] 同步回主控 `Root` 并即时落盘、生效（热键热重载、开机自启同步等）。

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use bageshuo_rs::config::SettingsV2;
use gpui::prelude::*;
use gpui::{
    div, img, px, rgb, rgba, svg, ClickEvent, Context, ElementId, FocusHandle, FontWeight,
    IntoElement, KeyDownEvent, Render, Rgba, SharedString, Window,
};

use crate::assets;
use crate::state::{HotkeyRecording, HotkeyTarget, Toggle};
use crate::theme as t;

/// 独立设置窗口逻辑尺寸（对齐原版 676×442，略增高以减少滚动）。
pub const SETTINGS_W: f32 = 684.0;
pub const SETTINGS_H: f32 = 492.0;

/// 左侧 7 个官方设置分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Hotkeys,
    Permissions,
    Account,
    Pet,
    Feedback,
    About,
}

impl SettingsTab {
    pub const ALL: [SettingsTab; 7] = [
        SettingsTab::General,
        SettingsTab::Hotkeys,
        SettingsTab::Permissions,
        SettingsTab::Account,
        SettingsTab::Pet,
        SettingsTab::Feedback,
        SettingsTab::About,
    ];

    fn label(self) -> &'static str {
        match self {
            SettingsTab::General => "常规",
            SettingsTab::Hotkeys => "快捷键",
            SettingsTab::Permissions => "权限设置",
            SettingsTab::Account => "账户",
            SettingsTab::Pet => "叭哥伙伴",
            SettingsTab::Feedback => "意见反馈",
            SettingsTab::About => "关于",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            SettingsTab::General => "icons/gear.svg",
            SettingsTab::Hotkeys => "icons/bolt.svg",
            SettingsTab::Permissions => "icons/shield.svg",
            SettingsTab::Account => "icons/user.svg",
            SettingsTab::Pet => "icons/mic.svg",
            SettingsTab::Feedback => "icons/share.svg",
            SettingsTab::About => "icons/info.svg",
        }
    }
}

/// 独立设置窗口发回 `Root` 的操作指令。
#[derive(Debug, Clone)]
pub enum SettingsCommand {
    FlipToggle(Toggle),
    SetTheme(String),
    SetUiLanguage(String),
    SetTargetLanguage(String),
    SetRemoveTrailingPeriod(bool),
    SetResultDisplay { dictation: bool, translation: bool },
    SetMuteOtherAudio(bool),
    SetMicrophone(String),
    TestSound,
    StartHotkeyRecord { target: HotkeyTarget, append: bool },
    ApplyHotkeyCombo(String),
    CancelHotkeyRecord,
    OpenLogin,
    RefreshAccountAndSync,
    Logout,
    SetPetSize(String),
}

/// 主控 `Root` 与独立设置窗口共享的只读视图快照。
#[derive(Clone)]
pub struct SettingsSnapshot {
    pub settings: SettingsV2,
    pub logged_in: bool,
    pub account_name: String,
    pub avatar_initial: String,
    pub recording_hotkey: Option<HotkeyRecording>,
    pub cmd_tx: Option<Sender<SettingsCommand>>,
}

impl Default for SettingsSnapshot {
    fn default() -> Self {
        Self {
            settings: SettingsV2::default(),
            logged_in: false,
            account_name: "本地用户".to_string(),
            avatar_initial: "本".to_string(),
            recording_hotkey: None,
            cmd_tx: None,
        }
    }
}

/// 独立设置窗口视图。
pub struct SettingsView {
    tab: SettingsTab,
    state: Arc<Mutex<SettingsSnapshot>>,
    focus: FocusHandle,
    microphones: Vec<String>,
    mic_status: String,
}

impl SettingsView {
    pub fn new(state: Arc<Mutex<SettingsSnapshot>>, cx: &mut Context<Self>) -> Self {
        let microphones = bageshuo_rs::audio::capture::list_input_devices().unwrap_or_default();
        let mic_status = if microphones.is_empty() {
            "未检测到可用麦克风".to_string()
        } else {
            format!("已检测到 {} 个输入设备", microphones.len())
        };
        Self {
            tab: SettingsTab::General,
            state,
            focus: cx.focus_handle(),
            microphones,
            mic_status,
        }
    }

    fn send(&self, cmd: SettingsCommand) {
        if let Ok(s) = self.state.lock() {
            if let Some(tx) = &s.cmd_tx {
                let _ = tx.send(cmd);
            }
        }
    }

    fn refresh_microphones(&mut self, cx: &mut Context<Self>) {
        self.microphones = bageshuo_rs::audio::capture::list_input_devices().unwrap_or_default();
        self.mic_status = if self.microphones.is_empty() {
            "未检测到可用麦克风，请检查系统隐私设置".to_string()
        } else {
            format!("麦克风正常（共 {} 个输入设备）", self.microphones.len())
        };
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let recording = self
            .state
            .lock()
            .map(|s| s.recording_hotkey.is_some())
            .unwrap_or(false);
        if !recording {
            return;
        }
        let ks = &event.keystroke;
        if ks.key.as_str() == "escape" {
            self.send(SettingsCommand::CancelHotkeyRecord);
        } else if let Some(combo) = crate::combo_from_keystroke(ks) {
            self.send(SettingsCommand::ApplyHotkeyCombo(combo));
        }
        cx.notify();
    }
}

fn amber_toggle(on: bool) -> impl IntoElement {
    let track = if on {
        rgba(0xf5a623ff)
    } else {
        rgba(0xd9dce2ff)
    };
    div()
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .w(px(38.))
        .h(px(22.))
        .p(px(2.))
        .rounded_full()
        .bg(track)
        .child(if on { div().flex_1() } else { div().w(px(0.)) })
        .child(div().size(px(18.)).rounded_full().bg(rgb(0xffffff)))
}

fn row_container(title: &str, subtitle: Option<&str>) -> gpui::Div {
    let mut left = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .gap(px(2.))
        .child(t::label(
            title.to_string(),
            13.0,
            FontWeight::MEDIUM,
            t::ink(),
        ));
    if let Some(sub) = subtitle {
        left = left.child(t::label(
            sub.to_string(),
            11.5,
            FontWeight::NORMAL,
            t::muted(),
        ));
    }
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.))
        .w_full()
        .py(px(11.))
        .child(left)
}

fn seg_btn(
    id: &'static str,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&mut SettingsView, &ClickEvent, &mut Window, &mut Context<SettingsView>) + 'static,
    cx: &mut Context<SettingsView>,
) -> impl IntoElement {
    div()
        .id(ElementId::Name(SharedString::from(id)))
        .flex()
        .items_center()
        .justify_center()
        .px(px(12.))
        .h(px(26.))
        .rounded(px(6.))
        .cursor_pointer()
        .bg(if active {
            rgb(0xffffff)
        } else {
            rgba(0x00000000)
        })
        .on_click(cx.listener(on_click))
        .child(t::label(
            label,
            12.0,
            if active {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            },
            if active { t::ink() } else { t::muted() },
        ))
}

fn pretty_zh_key(raw: &str) -> String {
    match raw.trim().to_lowercase().as_str() {
        "rightalt" | "right_alt" => "右 Alt".into(),
        "leftalt" | "left_alt" | "alt" => "左 Alt".into(),
        "rightshift" | "right_shift" => "右 Shift".into(),
        "leftshift" | "left_shift" | "shift" => "左 Shift".into(),
        "rightctrl" | "right_ctrl" => "右 Ctrl".into(),
        "leftctrl" | "left_ctrl" | "ctrl" => "左 Ctrl".into(),
        "space" => "空格".into(),
        other => other.to_uppercase(),
    }
}

fn keycap_3d(label: String) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .h(px(28.))
        .px(px(10.))
        .rounded(px(6.))
        .bg(rgb(0xffffff))
        .border_1()
        .border_color(rgba(0xd9dce2ff))
        .border_b_2()
        .child(t::label(label, 12.0, FontWeight::MEDIUM, t::ink2()))
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.state.lock().map(|s| s.clone()).unwrap_or_default();
        let s = &snap.settings.settings;

        // 左侧 7 项导航栏
        let mut nav = div()
            .flex()
            .flex_col()
            .w(px(148.))
            .h_full()
            .flex_none()
            .px(px(12.))
            .py(px(16.))
            .gap(px(4.))
            .bg(t::canvas())
            .border_r_1()
            .border_color(t::hairline());

        for tab in SettingsTab::ALL {
            let active = self.tab == tab;
            let icon_color: Rgba = if active { t::ink() } else { t::nav_icon() };
            nav = nav.child(
                div()
                    .id(ElementId::Name(SharedString::from(format!(
                        "set-tab-{}",
                        tab.label()
                    ))))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(9.))
                    .h(px(34.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .bg(if active {
                        t::nav_active()
                    } else {
                        rgba(0x00000000)
                    })
                    .hover(|st| st.bg(t::nav_active()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.tab = tab;
                        cx.notify();
                    }))
                    .child(svg().path(tab.icon()).size(px(16.)).text_color(icon_color))
                    .child(t::label(
                        tab.label(),
                        13.0,
                        if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        },
                        if active { t::ink() } else { t::body_text() },
                    )),
            );
        }

        // 右侧正文区
        let body = match self.tab {
            SettingsTab::General => self.render_general(s, cx),
            SettingsTab::Hotkeys => self.render_hotkeys(&snap, cx),
            SettingsTab::Permissions => self.render_permissions(cx),
            SettingsTab::Account => self.render_account(&snap, cx),
            SettingsTab::Pet => self.render_pet(s, cx),
            SettingsTab::Feedback => self.render_feedback(),
            SettingsTab::About => self.render_about(),
        };

        div()
            .flex()
            .flex_row()
            .size_full()
            .bg(rgb(0xffffff))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(nav)
            .child(
                div()
                    .id("settings-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .overflow_y_scroll()
                    .px(px(26.))
                    .py(px(20.))
                    .child(t::label(self.tab.label(), 18.0, FontWeight::BOLD, t::ink()))
                    .child(div().h(px(10.)))
                    .child(body),
            )
    }
}

impl SettingsView {
    fn render_general(
        &self,
        s: &bageshuo_rs::config::Settings,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = s.theme.as_str();
        let is_en = s.ui_language.to_lowercase().starts_with("en");
        let lang_code = s.target_language.as_str();
        let lang_label = crate::target_language_display(lang_code);
        let mic_label =
            if s.microphone_device_id.trim().is_empty() || s.microphone_device_id == "auto" {
                "系统默认".to_string()
            } else {
                s.microphone_device_id.clone()
            };
        let next_mic = {
            let mut choices = vec!["auto".to_string()];
            choices.extend(self.microphones.iter().cloned());
            let cur_idx = choices
                .iter()
                .position(|c| c == &s.microphone_device_id)
                .unwrap_or(0);
            choices[(cur_idx + 1) % choices.len()].clone()
        };
        let next_lang = match lang_code.to_ascii_lowercase().as_str() {
            "en" => "ja",
            "ja" => "ko",
            "ko" => "zh",
            "zh" => "fr",
            "fr" => "de",
            "de" => "es",
            _ => "en",
        }
        .to_string();

        let show_none = !s.show_dictation_result && !s.show_translation_result;
        let show_dict = s.show_dictation_result;
        let show_trans = s.show_translation_result;

        div()
            .flex()
            .flex_col()
            .w_full()
            .child(
                row_container("皮肤主题", None).child(
                    div()
                        .flex()
                        .flex_row()
                        .p(px(3.))
                        .rounded(px(8.))
                        .bg(t::seg_bg())
                        .child(seg_btn(
                            "theme-sys",
                            "跟随系统",
                            theme == "system" || theme.is_empty(),
                            |this, _, _, _| {
                                this.send(SettingsCommand::SetTheme("system".into()));
                            },
                            cx,
                        ))
                        .child(seg_btn(
                            "theme-light",
                            "浅色",
                            theme == "light",
                            |this, _, _, _| {
                                this.send(SettingsCommand::SetTheme("light".into()));
                            },
                            cx,
                        ))
                        .child(seg_btn(
                            "theme-dark",
                            "深色",
                            theme == "dark",
                            |this, _, _, _| {
                                this.send(SettingsCommand::SetTheme("dark".into()));
                            },
                            cx,
                        )),
                ),
            )
            .child(t::rule())
            .child(
                row_container("系统语言", None).child(
                    div()
                        .flex()
                        .flex_row()
                        .p(px(3.))
                        .rounded(px(8.))
                        .bg(t::seg_bg())
                        .child(seg_btn(
                            "lang-zh",
                            "中文",
                            !is_en,
                            |this, _, _, _| {
                                this.send(SettingsCommand::SetUiLanguage("zh".into()));
                            },
                            cx,
                        ))
                        .child(seg_btn(
                            "lang-en",
                            "English",
                            is_en,
                            |this, _, _, _| {
                                this.send(SettingsCommand::SetUiLanguage("en".into()));
                            },
                            cx,
                        )),
                ),
            )
            .child(t::rule())
            .child(
                row_container("智能润色", Some("使用大模型整理口语表达与断句")).child(
                    div()
                        .id("tog-polish")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, _| {
                            this.send(SettingsCommand::FlipToggle(Toggle::SmartPolish));
                        }))
                        .child(amber_toggle(s.smart_polish)),
                ),
            )
            .child(t::rule())
            .child(
                row_container("翻译语种", Some("点击切换默认翻译目标语言")).child(
                    div()
                        .id("cycle-target-lang")
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(12.))
                        .h(px(30.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(t::hairline())
                        .bg(t::surface())
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, _| {
                            this.send(SettingsCommand::SetTargetLanguage(next_lang.clone()));
                        }))
                        .child(t::label(lang_label, 12.5, FontWeight::MEDIUM, t::ink()))
                        .child(t::label("▾", 11.0, FontWeight::NORMAL, t::muted())),
                ),
            )
            .child(t::rule())
            .child(
                row_container("自动粘贴", Some("识别完成后自动写入当前输入框")).child(
                    div()
                        .id("tog-autopaste")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, _| {
                            this.send(SettingsCommand::FlipToggle(Toggle::AutoPaste));
                        }))
                        .child(amber_toggle(s.auto_paste)),
                ),
            )
            .child(t::rule())
            .child(
                row_container("标点显示", None).child(
                    div()
                        .flex()
                        .flex_row()
                        .p(px(3.))
                        .rounded(px(8.))
                        .bg(t::seg_bg())
                        .child(seg_btn(
                            "punct-smart",
                            "智能标点",
                            !s.remove_trailing_period,
                            |this, _, _, _| {
                                this.send(SettingsCommand::SetRemoveTrailingPeriod(false));
                            },
                            cx,
                        ))
                        .child(seg_btn(
                            "punct-no-end",
                            "移除句尾句号",
                            s.remove_trailing_period,
                            |this, _, _, _| {
                                this.send(SettingsCommand::SetRemoveTrailingPeriod(true));
                            },
                            cx,
                        )),
                ),
            )
            .child(t::rule())
            .child(
                row_container("实时预览", Some("录音时在悬浮窗上方实时显示转写内容")).child(
                    div()
                        .id("tog-live")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, _| {
                            this.send(SettingsCommand::FlipToggle(Toggle::ShowLiveTranscript));
                        }))
                        .child(amber_toggle(s.show_live_transcript)),
                ),
            )
            .child(t::rule())
            // 原版三卡片「识别结果展示」
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .py(px(12.))
                    .child(t::label("识别结果展示", 13.0, FontWeight::MEDIUM, t::ink()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(10.))
                            .child(result_mode_card(
                                "res-none",
                                "不展示",
                                "仅显示胶囊",
                                show_none,
                                rgba(0x4698ffff),
                                |this, _, _, _| {
                                    this.send(SettingsCommand::SetResultDisplay {
                                        dictation: false,
                                        translation: false,
                                    });
                                },
                                cx,
                            ))
                            .child(result_mode_card(
                                "res-dict",
                                "口述结果",
                                "展示口述浮层卡",
                                show_dict,
                                rgba(0x4698ffff),
                                move |this, _, _, _| {
                                    this.send(SettingsCommand::SetResultDisplay {
                                        dictation: !show_dict,
                                        translation: show_trans,
                                    });
                                },
                                cx,
                            ))
                            .child(result_mode_card(
                                "res-trans",
                                "翻译结果",
                                "展示译文浮层卡",
                                show_trans,
                                rgba(0xb9ff7dff),
                                move |this, _, _, _| {
                                    this.send(SettingsCommand::SetResultDisplay {
                                        dictation: show_dict,
                                        translation: !show_trans,
                                    });
                                },
                                cx,
                            )),
                    ),
            )
            .child(t::rule())
            .child(
                row_container("开机自启动", Some("登录 Windows 后自动启动并常驻托盘")).child(
                    div()
                        .id("tog-autostart")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, _| {
                            this.send(SettingsCommand::FlipToggle(Toggle::LaunchAtStartup));
                        }))
                        .child(amber_toggle(s.launch_at_startup)),
                ),
            )
            .child(t::rule())
            .child(div().h(px(8.)))
            .child(t::label("音频", 13.5, FontWeight::SEMIBOLD, t::ink()))
            .child(
                row_container("麦克风", Some("点击切换输入设备")).child(
                    div()
                        .id("cycle-mic")
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .max_w(px(210.))
                        .px(px(10.))
                        .h(px(30.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(t::hairline())
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, _| {
                            this.send(SettingsCommand::SetMicrophone(next_mic.clone()));
                        }))
                        .child(
                            t::label(mic_label, 12.0, FontWeight::NORMAL, t::ink2())
                                .truncate()
                                .flex_1(),
                        )
                        .child(t::label("▾", 11.0, FontWeight::NORMAL, t::muted())),
                ),
            )
            .child(t::rule())
            .child(
                row_container("交互声音", Some("开始与结束录音时播放提示音"))
                    .child(
                        div()
                            .id("test-sound")
                            .px(px(10.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .bg(t::seg_bg())
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, _| {
                                this.send(SettingsCommand::TestSound);
                            }))
                            .child(t::label("试听", 11.5, FontWeight::MEDIUM, t::ink2())),
                    )
                    .child(
                        div()
                            .id("tog-sound")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, _| {
                                this.send(SettingsCommand::FlipToggle(Toggle::InteractionSounds));
                            }))
                            .child(amber_toggle(s.interaction_sounds)),
                    ),
            )
            .child(t::rule())
            .child(
                row_container("语音输入时静音", Some("录音期间静音其他应用播放声音")).child(
                    div()
                        .id("tog-mute")
                        .cursor_pointer()
                        .on_click(cx.listener({
                            let cur = s.mute_other_audio_during_input;
                            move |this, _, _, _| {
                                this.send(SettingsCommand::SetMuteOtherAudio(!cur));
                            }
                        }))
                        .child(amber_toggle(s.mute_other_audio_during_input)),
                ),
            )
            .child(t::rule())
            .child(
                row_container("耳语模式", Some("降低收音增益，适合安静环境轻声说话")).child(
                    div()
                        .id("tog-whisper")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, _| {
                            this.send(SettingsCommand::FlipToggle(Toggle::WhisperMode));
                        }))
                        .child(amber_toggle(s.whisper_mode)),
                ),
            )
            .into_any_element()
    }

    fn render_hotkeys(&self, snap: &SettingsSnapshot, cx: &mut Context<Self>) -> gpui::AnyElement {
        let s = &snap.settings.settings;
        let rec = snap.recording_hotkey;

        let hotkey_card = |id: &'static str,
                           title: &'static str,
                           desc: &'static str,
                           target: HotkeyTarget,
                           keys: &[String],
                           fallback: &str,
                           cx: &mut Context<Self>| {
            let active_list: Vec<String> = keys
                .iter()
                .filter(|k| !k.trim().is_empty())
                .cloned()
                .collect();
            let first = active_list.first().map(String::as_str).unwrap_or(fallback);
            let is_rec = rec.is_some_and(|r| r.target == target);
            let mut caps = div().flex().flex_row().items_center().gap(px(6.));
            for tok in first.split('+') {
                caps = caps.child(keycap_3d(pretty_zh_key(tok)));
            }

            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .p(px(14.))
                .rounded(px(12.))
                .border_1()
                .border_color(if is_rec { t::blue() } else { t::hairline() })
                .bg(if is_rec {
                    rgba(0xf0f6ffff)
                } else {
                    t::surface()
                })
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .gap(px(2.))
                                .child(t::label(title, 13.5, FontWeight::SEMIBOLD, t::ink()))
                                .child(t::label(desc, 11.5, FontWeight::NORMAL, t::muted())),
                        )
                        .child(caps),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .child(if is_rec {
                            t::label(
                                "请按下新快捷键（Esc 取消）…",
                                11.5,
                                FontWeight::MEDIUM,
                                t::blue(),
                            )
                        } else {
                            t::label(
                                format!("当前绑定：{}", first),
                                11.5,
                                FontWeight::NORMAL,
                                t::muted(),
                            )
                        })
                        .child(div().flex_1())
                        .child(
                            div()
                                .id(ElementId::Name(SharedString::from(format!("rec-{id}"))))
                                .px(px(10.))
                                .py(px(4.))
                                .rounded(px(6.))
                                .bg(t::seg_bg())
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.focus(&this.focus);
                                    this.send(SettingsCommand::StartHotkeyRecord {
                                        target,
                                        append: false,
                                    });
                                    cx.notify();
                                }))
                                .child(t::label("修改", 11.5, FontWeight::MEDIUM, t::ink2())),
                        )
                        .child(
                            div()
                                .id(ElementId::Name(SharedString::from(format!("add-{id}"))))
                                .px(px(10.))
                                .py(px(4.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(t::hairline())
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.focus(&this.focus);
                                    this.send(SettingsCommand::StartHotkeyRecord {
                                        target,
                                        append: true,
                                    });
                                    cx.notify();
                                }))
                                .child(t::label(
                                    "+ 添加另一个",
                                    11.5,
                                    FontWeight::NORMAL,
                                    t::ink2(),
                                )),
                        ),
                )
        };

        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(10.))
                    .bg(t::cream())
                    .border_1()
                    .border_color(t::cream_border())
                    .child(t::label(
                        "触发方式：短按开始 → 再次短按结束（免手持）；长按说话 → 松开即结束；按 Esc 取消。",
                        12.0,
                        FontWeight::NORMAL,
                        t::ink2(),
                    )),
            )
            .child(hotkey_card(
                "polish",
                "语音润色快捷键",
                "口述整理 ASR 原文",
                HotkeyTarget::Polish,
                &s.polish_hotkeys,
                &s.polish_hotkey,
                cx,
            ))
            .child(hotkey_card(
                "translate",
                "翻译快捷键",
                "说出后自动翻译成目标语言",
                HotkeyTarget::Translate,
                &s.translate_hotkeys,
                &s.translate_hotkey,
                cx,
            ))
            .child(hotkey_card(
                "ask",
                "问答快捷键",
                "结合当前选中文本语音提问",
                HotkeyTarget::Ask,
                &s.ask_hotkeys,
                &s.ask_hotkey,
                cx,
            ))
            .into_any_element()
    }

    fn render_permissions(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .p(px(16.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(t::hairline())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .gap(px(4.))
                            .child(t::label("麦克风", 14.0, FontWeight::SEMIBOLD, t::ink()))
                            .child(t::label(
                                self.mic_status.clone(),
                                12.0,
                                FontWeight::NORMAL,
                                t::muted(),
                            )),
                    )
                    .child(
                        div()
                            .id("check-mic-btn")
                            .px(px(14.))
                            .py(px(7.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(t::hairline())
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_microphones(cx);
                            }))
                            .child(t::label("检查麦克风", 12.5, FontWeight::MEDIUM, t::ink())),
                    ),
            )
            .into_any_element()
    }

    fn render_account(&self, snap: &SettingsSnapshot, cx: &mut Context<Self>) -> gpui::AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .p(px(16.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(t::hairline())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(40.))
                            .rounded_full()
                            .bg(rgba(0xe8eaedff))
                            .child(t::label(
                                snap.avatar_initial.clone(),
                                16.0,
                                FontWeight::SEMIBOLD,
                                t::ink2(),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .gap(px(2.))
                            .child(t::label(
                                snap.account_name.clone(),
                                14.0,
                                FontWeight::SEMIBOLD,
                                t::ink(),
                            ))
                            .child(t::label(
                                if snap.logged_in {
                                    "已登录有道账号 · 云端热词与使用情况同步已启用"
                                } else {
                                    "尚未登录，登录后可启用实时语音与云端同步"
                                },
                                12.0,
                                FontWeight::NORMAL,
                                t::muted(),
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(10.))
                    .child(
                        div()
                            .id("acct-sync-btn")
                            .px(px(14.))
                            .py(px(8.))
                            .rounded(px(8.))
                            .bg(t::solid_dark())
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, _| {
                                this.send(SettingsCommand::RefreshAccountAndSync);
                            }))
                            .child(t::label(
                                "立即同步云端数据",
                                12.5,
                                FontWeight::MEDIUM,
                                rgb(0xffffff),
                            )),
                    )
                    .child(
                        div()
                            .id("acct-login-btn")
                            .px(px(14.))
                            .py(px(8.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(t::hairline())
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, _| {
                                this.send(SettingsCommand::OpenLogin);
                            }))
                            .child(t::label(
                                if snap.logged_in {
                                    "切换账号"
                                } else {
                                    "登录有道账号"
                                },
                                12.5,
                                FontWeight::MEDIUM,
                                t::ink(),
                            )),
                    )
                    .child(if snap.logged_in {
                        div()
                            .id("acct-logout-btn")
                            .px(px(14.))
                            .py(px(8.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgba(0xf5c2c0ff))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, _| {
                                this.send(SettingsCommand::Logout);
                            }))
                            .child(t::label(
                                "退出登录",
                                12.5,
                                FontWeight::MEDIUM,
                                rgba(0xd93025ff),
                            ))
                            .into_any_element()
                    } else {
                        div().into_any_element()
                    }),
            )
            .into_any_element()
    }

    fn render_pet(
        &self,
        s: &bageshuo_rs::config::Settings,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let size_val = s.desktop_pet_size.as_str();
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                row_container(
                    "开启桌面悬浮球",
                    Some("在桌面展示小叭哥伙伴（默认关闭以保持极低内存）"),
                )
                .child(
                    div()
                        .id("tog-pet")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, _| {
                            this.send(SettingsCommand::FlipToggle(Toggle::DesktopPet));
                        }))
                        .child(amber_toggle(s.desktop_pet_enabled)),
                ),
            )
            .child(t::rule())
            .child(
                row_container("伙伴尺寸", None).child(
                    div()
                        .flex()
                        .flex_row()
                        .p(px(3.))
                        .rounded(px(8.))
                        .bg(t::seg_bg())
                        .child(seg_btn(
                            "pet-sm",
                            "小",
                            size_val == "small",
                            |this, _, _, _| this.send(SettingsCommand::SetPetSize("small".into())),
                            cx,
                        ))
                        .child(seg_btn(
                            "pet-md",
                            "中",
                            size_val == "medium" || size_val.is_empty(),
                            |this, _, _, _| this.send(SettingsCommand::SetPetSize("medium".into())),
                            cx,
                        ))
                        .child(seg_btn(
                            "pet-lg",
                            "大",
                            size_val == "large",
                            |this, _, _, _| this.send(SettingsCommand::SetPetSize("large".into())),
                            cx,
                        )),
                ),
            )
            .into_any_element()
    }

    fn render_feedback(&self) -> gpui::AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(16.))
            .rounded(px(12.))
            .border_1()
            .border_color(t::hairline())
            .child(t::label(
                "欢迎提交问题与建议",
                14.0,
                FontWeight::SEMIBOLD,
                t::ink(),
            ))
            .child(t::label(
                "本版本为纯 Rust GPUI 轻量重构版，若遇到识别、悬浮窗或同步问题，可在 GitHub 仓库提交 Issue。",
                12.5,
                FontWeight::NORMAL,
                t::muted(),
            ))
            .into_any_element()
    }

    fn render_about(&self) -> gpui::AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .p(px(16.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(t::hairline())
                    .child(img(assets::logo_image()).size(px(40.)).rounded(px(10.)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(t::label("网易叭哥说", 16.0, FontWeight::BOLD, t::ink()))
                            .child(t::label(
                                "纯 Rust GPUI 轻量桌面端 · 协议兼容 v1.3.2",
                                12.0,
                                FontWeight::NORMAL,
                                t::muted(),
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(14.))
                    .rounded(px(12.))
                    .bg(t::canvas())
                    .child(t::label(
                        "单进程原生 DX11 渲染 · 无常驻 WebView2 进程树",
                        12.5,
                        FontWeight::MEDIUM,
                        t::ink2(),
                    ))
                    .child(t::label(
                        "数据目录与官方版共用 %APPDATA%\\com.bageshuo\\，支持平滑切换。",
                        12.0,
                        FontWeight::NORMAL,
                        t::muted(),
                    )),
            )
            .into_any_element()
    }
}

fn result_mode_card(
    id: &'static str,
    title: &'static str,
    hint: &'static str,
    selected: bool,
    pill_accent: Rgba,
    on_click: impl Fn(&mut SettingsView, &ClickEvent, &mut Window, &mut Context<SettingsView>) + 'static,
    cx: &mut Context<SettingsView>,
) -> impl IntoElement {
    div()
        .id(ElementId::Name(SharedString::from(id)))
        .flex()
        .flex_col()
        .flex_1()
        .items_center()
        .gap(px(6.))
        .p(px(10.))
        .rounded(px(10.))
        .border_1()
        .border_color(if selected {
            rgba(0xf5a623ff)
        } else {
            t::hairline()
        })
        .bg(if selected { t::cream() } else { t::canvas() })
        .cursor_pointer()
        .on_click(cx.listener(on_click))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(76.))
                .h(px(22.))
                .rounded_full()
                .bg(rgba(0x101520ff))
                .border_1()
                .border_color(pill_accent)
                .child(t::label("直接说", 9.5, FontWeight::MEDIUM, rgb(0xf2f4f8))),
        )
        .child(t::label(title, 12.0, FontWeight::MEDIUM, t::ink()))
        .child(t::label(hint, 10.5, FontWeight::NORMAL, t::muted()))
}
