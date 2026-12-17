//! 剪贴板与自动粘贴（P2）。
//!
//! 时序对齐原版：记录剪贴板快照 → 写入结果 → 合成 Ctrl+V → 短暂等待 → 恢复快照。
//! 非 Windows 平台只做写入（没有 SendInput），返回 `Ok` 并标记未粘贴。

use std::time::Duration;

use crate::error::{BsError, Result};

/// 粘贴后等待目标程序读取剪贴板的时长，再恢复快照。
pub const RESTORE_DELAY: Duration = Duration::from_millis(150);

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
pub fn paste_text(text: &str) -> Result<bool> {
    if text.trim().is_empty() {
        return Err(BsError::InvalidInput("粘贴内容为空".into()));
    }
    let mut clipboard = arboard::Clipboard::new()
        .map_err(|e| BsError::Unsupported(format!("剪贴板不可用: {}", e)))?;
    let backup = clipboard.get_text().ok();
    clipboard
        .set_text(text.to_string())
        .map_err(|e| BsError::Unsupported(format!("写入剪贴板失败: {}", e)))?;

    #[cfg(windows)]
    {
        send_ctrl_v()?;
        std::thread::sleep(RESTORE_DELAY);
        if let Some(previous) = backup {
            let mut clipboard = arboard::Clipboard::new()
                .map_err(|e| BsError::Unsupported(format!("剪贴板不可用: {}", e)))?;
            let _ = clipboard.set_text(previous);
        }
        Ok(true)
    }
    #[cfg(not(windows))]
    {
        let _ = backup;
        Ok(false)
    }
}

#[cfg(windows)]
fn send_ctrl_v() -> Result<()> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
        VK_CONTROL, VK_V,
    };

    let sequence = [
        (VK_CONTROL, KEYBD_EVENT_FLAGS(0)),
        (VK_V, KEYBD_EVENT_FLAGS(0)),
        (VK_V, KEYEVENTF_KEYUP),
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

    #[test]
    fn rejects_empty_paste() {
        assert!(paste_text("   ").is_err());
    }

    #[test]
    fn restore_delay_is_short() {
        assert!(RESTORE_DELAY >= Duration::from_millis(50));
        assert!(RESTORE_DELAY <= Duration::from_millis(500));
    }
}
