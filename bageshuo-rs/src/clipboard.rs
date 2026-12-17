//! 剪贴板与自动粘贴（P2）。
//!
//! 时序对齐原版：记录剪贴板快照 → 写入结果 → 合成 Ctrl+V → 短暂等待 → 恢复快照。
//! Windows 下快照覆盖所有 HGLOBAL 格式（文本、图片 DIB、文件列表 CF_HDROP 等），
//! 避免只备份纯文本导致用户的图片/文件剪贴板被冲掉。
//! 非 Windows 平台只做写入（没有 SendInput），返回 `Ok` 并标记未粘贴。

use std::time::Duration;

use crate::error::{BsError, Result};

/// 粘贴后等待目标程序读取剪贴板的时长，再恢复快照。
pub const RESTORE_DELAY: Duration = Duration::from_millis(150);

/// 粘贴前等待用户松开修饰键的最长时间，避免 Ctrl+V 变成 Ctrl+Shift+V / AltGr 组合。
#[cfg(windows)]
const MODIFIER_RELEASE_TIMEOUT: Duration = Duration::from_millis(400);

/// 只写入剪贴板。
pub fn copy_text(text: &str) -> Result<()> {
    let mut clipboard = arboard::Clipboard::new()
        .map_err(|e| BsError::Unsupported(format!("剪贴板不可用: {}", e)))?;
    clipboard
        .set_text(text.to_string())
        .map_err(|e| BsError::Unsupported(format!("写入剪贴板失败: {}", e)))
}

/// 写入剪贴板并触发粘贴（Windows 合成 Ctrl+V），随后恢复原剪贴板内容。
///
/// 返回值表示是否真的发送了粘贴按键（非 Windows 为 false）。
pub async fn paste_text(text: &str) -> Result<bool> {
    if text.trim().is_empty() {
        return Err(BsError::InvalidInput("粘贴内容为空".into()));
    }
    #[cfg(windows)]
    {
        wait_modifiers_released().await;
        let snapshot = windows_clipboard::snapshot();
        copy_text(text)?;
        let sent = send_ctrl_v();
        tokio::time::sleep(RESTORE_DELAY).await;
        if let Some(snapshot) = snapshot {
            windows_clipboard::restore(&snapshot);
        }
        sent?;
        Ok(true)
    }
    #[cfg(not(windows))]
    {
        copy_text(text)?;
        Ok(false)
    }
}

/// 读取当前选中的文本（Windows 下复制到剪贴板再恢复原剪贴板）。
///
/// 仅用于问答模式：先保存并清空剪贴板，合成 Ctrl+C，等待目标程序写入后读取文本，
/// 最后恢复原剪贴板；没有选中内容时返回 `None`。
pub async fn capture_selected_text() -> Option<String> {
    #[cfg(windows)]
    {
        let snapshot = windows_clipboard::snapshot();
        windows_clipboard::clear();
        if send_ctrl_key(windows::Win32::UI::Input::KeyboardAndMouse::VK_C).is_err() {
            if let Some(snapshot) = snapshot {
                windows_clipboard::restore(&snapshot);
            }
            return None;
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
        let selected = arboard::Clipboard::new()
            .ok()
            .and_then(|mut clipboard| clipboard.get_text().ok())
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty());
        if let Some(snapshot) = snapshot {
            windows_clipboard::restore(&snapshot);
        }
        selected
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// 等待 Shift / Alt / Win 等修饰键抬起（最多 400ms），确保 Ctrl+V 不被改写。
#[cfg(windows)]
async fn wait_modifiers_released() {
    let deadline = tokio::time::Instant::now() + MODIFIER_RELEASE_TIMEOUT;
    loop {
        let held = unsafe {
            // 0x10 Shift / 0x12 Alt / 0x5B LWin / 0x5C RWin
            [0x10, 0x12, 0x5B, 0x5C].into_iter().any(|vk| {
                (windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk) as u16 & 0x8000)
                    != 0
            })
        };
        if !held || tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

/// Windows 剪贴板快照：按格式复制所有 HGLOBAL 数据，恢复时逐格式写回。
#[cfg(windows)]
mod windows_clipboard {
    use windows::Win32::Foundation::{HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, OpenClipboard,
        SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
    };

    pub struct Snapshot {
        formats: Vec<(u32, Vec<u8>)>,
    }

    pub fn snapshot() -> Option<Snapshot> {
        unsafe {
            OpenClipboard(None).ok()?;
            let mut formats = Vec::new();
            let mut format = 0u32;
            loop {
                format = EnumClipboardFormats(format);
                if format == 0 {
                    break;
                }
                let Ok(handle) = GetClipboardData(format) else {
                    continue;
                };
                let hglobal = HGLOBAL(handle.0);
                let size = GlobalSize(hglobal);
                if size == 0 {
                    continue;
                }
                let ptr = GlobalLock(hglobal) as *const u8;
                if ptr.is_null() {
                    continue;
                }
                let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
                let _ = GlobalUnlock(hglobal);
                formats.push((format, bytes));
            }
            let _ = CloseClipboard();
            Some(Snapshot { formats })
        }
    }

    pub fn clear() {
        unsafe {
            if OpenClipboard(None).is_ok() {
                let _ = EmptyClipboard();
                let _ = CloseClipboard();
            }
        }
    }

    pub fn restore(snapshot: &Snapshot) {
        unsafe {
            if OpenClipboard(None).is_err() {
                return;
            }
            let _ = EmptyClipboard();
            for (format, bytes) in &snapshot.formats {
                let Ok(hglobal) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else {
                    continue;
                };
                let ptr = GlobalLock(hglobal) as *mut u8;
                if ptr.is_null() {
                    continue;
                }
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
                let _ = GlobalUnlock(hglobal);
                let _ = SetClipboardData(*format, HANDLE(hglobal.0));
            }
            let _ = CloseClipboard();
        }
    }
}

#[cfg(windows)]
fn send_ctrl_v() -> Result<()> {
    send_ctrl_key(windows::Win32::UI::Input::KeyboardAndMouse::VK_V)
}

/// 合成 Ctrl + 指定键的按下/抬起序列。
#[cfg(windows)]
fn send_ctrl_key(key: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) -> Result<()> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
        VK_CONTROL,
    };

    let sequence = [
        (VK_CONTROL, KEYBD_EVENT_FLAGS(0)),
        (key, KEYBD_EVENT_FLAGS(0)),
        (key, KEYEVENTF_KEYUP),
        (VK_CONTROL, KEYEVENTF_KEYUP),
    ];
    let mut inputs: [INPUT; 4] = unsafe { std::mem::zeroed() };
    for (slot, (vk, flags)) in inputs.iter_mut().zip(sequence.iter()) {
        slot.r#type = INPUT_KEYBOARD;
        slot.Anonymous = INPUT_0 {
            ki: KEYBDINPUT {
                wVk: *vk,
                wScan: 0,
                dwFlags: *flags,
                time: 0,
                dwExtraInfo: 0,
            },
        };
    }
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        return Err(BsError::Unsupported(format!(
            "SendInput 只发送了 {}/{} 个按键事件",
            sent,
            inputs.len()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rejects_empty_paste() {
        assert!(paste_text("   ").await.is_err());
    }

    #[test]
    fn restore_delay_is_short() {
        assert!(RESTORE_DELAY >= Duration::from_millis(50));
        assert!(RESTORE_DELAY <= Duration::from_millis(500));
    }
}
