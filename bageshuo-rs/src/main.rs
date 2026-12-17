//! bageshuo-rs 二进制入口：iced 单进程窗口 + 托盘骨架。
//! 防御性：任何初始化失败都记录并降级为默认，绝不 panic。

use bageshuo_rs::app::{AppState, DictationPhase, Mode};
use bageshuo_rs::config::SettingsStore;
use bageshuo_rs::ipc;

use iced::widget::{button, column, container, row, text};
use iced::{Alignment, Element, Length, Subscription, Task, Theme};

fn main() -> iced::Result {
    // 防御性预检：无显示环境时 iced 会在内部 panic；此处提前检测并优雅退出，
    // 给出明确提示（而不是用户看到一段 Rust 调用栈）。
    #[cfg(not(target_os = "windows"))]
    let has_display = std::env::var_os("DISPLAY").is_some()
        || std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var_os("WAYLAND_SOCKET").is_some();
    #[cfg(not(target_os = "windows"))]
    if !has_display {
        eprintln!(
            "bageshuo-rs：未检测到图形显示环境（DISPLAY / WAYLAND_DISPLAY 均未设置）。\n\
             本程序为 GUI 应用，请在桌面会话中运行，或使用 xvfb-run 进行无头测试。"
        );
        // 返回 Ok 而非让 GUI 框架 panic，符合防御性编程要求。
        return Ok(());
    }

    // 初始化阶段：配置读取失败不应导致启动崩溃，降级为默认并在 UI 提示。
    let config_status = match SettingsStore::with_default_dir().and_then(|s| s.load()) {
        Ok(cfg) => format!(
            "配置已加载 · 记录保留 {} 天 · 自动粘贴 {}",
            cfg.settings.history_retention_days,
            if cfg.settings.auto_paste {
                "开"
            } else {
                "关"
            }
        ),
        Err(e) => format!("配置降级为默认（{}）", e),
    };

    let command_count = ipc::all().len();

    iced::application("叭哥说 · Rust 重构骨架", update, view)
        .theme(|_| Theme::Dark)
        .subscription(subscription)
        .run_with(move || {
            (
                App {
                    state: AppState::new(),
                    status: config_status,
                    command_count,
                },
                Task::none(),
            )
        })
}

#[derive(Debug)]
struct App {
    state: AppState,
    status: String,
    command_count: usize,
}

#[derive(Debug, Clone)]
enum Message {
    StartDictation,
    StartAsk,
    StartTranslate,
    Reset,
    Tick,
}

fn update(state: &mut App, msg: Message) -> Task<Message> {
    match msg {
        Message::StartDictation => start(state, Mode::Dictation),
        Message::StartAsk => start(state, Mode::Ask),
        Message::StartTranslate => start(state, Mode::Translate),
        Message::Reset => {
            state.state.reset();
            state.status = "已重置为空闲".to_string();
        }
        Message::Tick => {
            // 防御性：若处于终止态，定时回到空闲，允许下一轮。
            if matches!(
                state.state.phase,
                DictationPhase::Done | DictationPhase::Failed
            ) {
                state.state.reset();
            }
        }
    }
    Task::none()
}

fn start(state: &mut App, mode: Mode) {
    if state.state.begin(mode) {
        state.status = format!("已进入 {} 模式（阶段机就绪）", mode.as_label());
    } else {
        state.status = "当前会话进行中，忽略重复启动".to_string();
    }
}

fn view(state: &App) -> Element<'_, Message> {
    let header = text("网易叭哥说 · 纯 Rust 重构骨架（P0 协议 + P1 骨架）").size(20);
    let mode_row = row![
        button("听写 (RightAlt)").on_press(Message::StartDictation),
        button("问答").on_press(Message::StartAsk),
        button("翻译").on_press(Message::StartTranslate),
        button("重置").on_press(Message::Reset),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    let body = column![
        header,
        text(format!("状态：{}", state.status)),
        text(format!("当前阶段：{:?}", state.state.phase)),
        text(format!(
            "IPC 规格清单：{} 个命令（P3 逐项覆盖）",
            state.command_count
        )),
        mode_row,
        text("说明：协议模块 ticket/ws 已就绪；真实转写需自有合法凭据与抓包还原。").size(12),
    ]
    .spacing(12)
    .padding(24);

    container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .into()
}

fn subscription(_state: &App) -> Subscription<Message> {
    iced::time::every(std::time::Duration::from_secs(1)).map(|_| Message::Tick)
}
