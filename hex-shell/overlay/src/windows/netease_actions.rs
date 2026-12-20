//! 网易版翻译/问答全局快捷键（Phase 3）：
//! - `Ctrl+Alt+T`：装填 `Mode::Translate`（目标语言取自网易配置 `settings.targetLanguage`）并切换听写；
//! - `Ctrl+Alt+A`：抓取当前选中文本文本（`Ctrl+C` + 剪贴板序号校验 + 自动还原），
//!   装填 `Mode::Ask { selected_text }` 并切换听写。

use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Once, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MOD_ALT, MOD_CONTROL,
    MOD_NOREPEAT, RegisterHotKey, SendInput, UnregisterHotKey, VK_CONTROL,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

use crate::control::CaptureAction;
use crate::transcription::engine::netease::{self, Mode};
use crate::windows::dictation::{self, ListenerCommand};

const ID_TRANSLATE: i32 = 0xB46E;
const ID_ASK: i32 = 0xB46F;
const VK_T: u32 = b'T' as u32;
const VK_A: u32 = b'A' as u32;
const VK_C: u16 = b'C' as u16;

static RECORDING: AtomicBool = AtomicBool::new(false);
static COMMANDS: Mutex<Option<mpsc::Sender<ListenerCommand>>> = Mutex::new(None);
static STARTED: Once = Once::new();

/// 由 `windows::dictation` 在主循环更新当前是否正在录音。
pub(crate) fn set_recording(recording: bool) {
    RECORDING.store(recording, Ordering::Relaxed);
}

/// 注册或更新听写命令通道，并确保后台快捷键线程只启动一次。
pub(crate) fn install(commands: mpsc::Sender<ListenerCommand>) {
    *COMMANDS.lock().unwrap_or_else(|error| error.into_inner()) = Some(commands);
    STARTED.call_once(|| {
        let _ = thread::Builder::new()
            .name("netease-actions".into())
            .spawn(run);
    });
}

fn trigger(mode: Mode) {
    let recording = RECORDING.load(Ordering::Relaxed);
    if !recording {
        netease::arm_mode(mode);
    }
    let sender = COMMANDS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let Some(sender) = sender else {
        netease::clear_mode();
        return;
    };
    if sender
        .send(ListenerCommand::Dictation {
            action: CaptureAction::Toggle,
            raw: false,
        })
        .is_ok()
    {
        dictation::wake();
    } else if !recording {
        netease::clear_mode();
    }
}

fn key_input(vk: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: crate::windows::input::HEX_INJECTED,
            },
        },
    }
}

/// 通过 `SendInput(Ctrl+C)` 抓取当前选中文本，用剪贴板序号判断是否有新复制内容，并还原原文本。
fn capture_selected_text() -> Option<String> {
    let previous = arboard::Clipboard::new()
        .ok()
        .and_then(|mut cb| cb.get_text().ok());
    let before_seq = unsafe { GetClipboardSequenceNumber() };

    let inputs = [
        key_input(VK_CONTROL, 0),
        key_input(VK_C, 0),
        key_input(VK_C, KEYEVENTF_KEYUP),
        key_input(VK_CONTROL, KEYEVENTF_KEYUP),
    ];
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    };
    if sent != inputs.len() as u32 {
        return None;
    }

    let deadline = Instant::now() + Duration::from_millis(360);
    let mut after_seq = unsafe { GetClipboardSequenceNumber() };
    while after_seq == before_seq && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(15));
        after_seq = unsafe { GetClipboardSequenceNumber() };
    }
    let selected = if after_seq != before_seq {
        arboard::Clipboard::new()
            .ok()
            .and_then(|mut cb| cb.get_text().ok())
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
    } else {
        None
    };

    if after_seq != before_seq
        && let Some(prev) = previous
    {
        if let Ok(mut cb) = arboard::Clipboard::new() {
            let _ = cb.set_text(prev);
        }
    }
    selected
}

fn run() {
    let mods = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
    let translate_ok = unsafe { RegisterHotKey(std::ptr::null_mut(), ID_TRANSLATE, mods, VK_T) };
    let ask_ok = unsafe { RegisterHotKey(std::ptr::null_mut(), ID_ASK, mods, VK_A) };
    if translate_ok == 0 {
        tracing::warn!("could not register Ctrl+Alt+T for NetEase translate");
    }
    if ask_ok == 0 {
        tracing::warn!("could not register Ctrl+Alt+A for NetEase ask");
    }
    if translate_ok == 0 && ask_ok == 0 {
        return;
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
        if msg.message != WM_HOTKEY {
            continue;
        }
        match msg.wParam as i32 {
            ID_TRANSLATE => {
                let target_language = netease::target_language();
                tracing::info!(target_language = %target_language, "Ctrl+Alt+T translate shortcut");
                trigger(Mode::Translate { target_language });
            }
            ID_ASK => {
                let selected_text = if RECORDING.load(Ordering::Relaxed) {
                    None
                } else {
                    capture_selected_text()
                };
                tracing::info!(
                    has_selection = selected_text.is_some(),
                    "Ctrl+Alt+A ask shortcut"
                );
                trigger(Mode::Ask { selected_text });
            }
            _ => {}
        }
    }

    unsafe {
        if translate_ok != 0 {
            let _ = UnregisterHotKey(std::ptr::null_mut(), ID_TRANSLATE);
        }
        if ask_ok != 0 {
            let _ = UnregisterHotKey(std::ptr::null_mut(), ID_ASK);
        }
    }
}
