//! 剪贴板与自动粘贴（P2）。
//!
//! 时序对齐原版：记录剪贴板快照 → 写入结果 → 合成 Ctrl+V → 短暂等待 → 恢复快照。
//! Windows 下快照覆盖所有 HGLOBAL 格式（文本、图片 DIB、文件列表 CF_HDROP 等），
//! 避免只备份纯文本导致用户的图片/文件剪贴板被冲掉。
//! 非 Windows 平台只做写入（没有 SendInput），返回 `Ok` 并标记未粘贴。

use std::time::Duration;

use crate::error::{BsError, Result};

/// 粘贴后等待目标程序读取剪贴板的时长，再恢复快照。
/// Chrome / Electron / Office 等跨进程读取剪贴板需要约 150–300ms，留足余量。
pub const RESTORE_DELAY: Duration = Duration::from_millis(350);

/// 写入剪贴板后等待系统通知稳定再发送 Ctrl+V 的短暂停顿。
#[cfg(windows)]
const PRE_PASTE_SETTLE: Duration = Duration::from_millis(25);

/// 合成 Ctrl+V 时按下与抬起之间的保持时长，兼容 Electron / Chromium / 游戏等输入栈。
#[cfg(windows)]
const KEY_HOLD_DURATION: Duration = Duration::from_millis(15);

/// 恢复外部前台窗口焦点后等待目标输入框重新激活的时长。
#[cfg(windows)]
const FOCUS_RESTORE_DELAY: Duration = Duration::from_millis(40);

/// 粘贴前等待用户松开修饰键的最长时间，避免 Ctrl+V 变成 Ctrl+Shift+V / AltGr 组合。
#[cfg(windows)]
const MODIFIER_RELEASE_TIMEOUT: Duration = Duration::from_millis(300);

/// 记录当前外部前台窗口句柄（按下全局热键瞬间调用，用于粘贴前防止本进程误抢焦点）。
/// 若当前前台就是本进程窗口或为空，返回 `None`。
pub fn capture_foreground_window() -> Option<isize> {
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::GetCurrentProcessId;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId,
        };
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.0.is_null() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == GetCurrentProcessId() {
                return None;
            }
            Some(hwnd.0 as isize)
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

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
    paste_text_to(text, None).await
}

/// 写入剪贴板并向目标窗口触发粘贴：若本进程浮层/主窗意外抢走了焦点，
/// 先把前台焦点还给按下热键时记录的外部窗口 `target_window`，再合成 `Ctrl+V`。
pub async fn paste_text_to(text: &str, target_window: Option<isize>) -> Result<bool> {
    if text.trim().is_empty() {
        return Err(BsError::InvalidInput("粘贴内容为空".into()));
    }
    #[cfg(windows)]
    {
        wait_modifiers_released().await;
        restore_foreground_if_stolen(target_window).await;
        let snapshot = windows_clipboard::snapshot();
        copy_text(text)?;
        tokio::time::sleep(PRE_PASTE_SETTLE).await;
        let sent = send_ctrl_v();
        if let Some(snapshot) = snapshot {
            // 在独立短生命周期线程里延迟恢复原剪贴板：既不阻塞当前链路进入「已完成」，
            // 也不受 current-thread tokio 运行时退出 block_on 后暂停调度的影响。
            let _ = std::thread::Builder::new()
                .name("bageshuo-clipboard-restore".into())
                .spawn(move || {
                    std::thread::sleep(RESTORE_DELAY);
                    windows_clipboard::restore(&snapshot);
                });
        }
        sent?;
        Ok(true)
    }
    #[cfg(not(windows))]
    {
        let _ = target_window;
        copy_text(text)?;
        Ok(false)
    }
}

/// 仅当当前前台窗口为空或落在本进程自己身上时，才把焦点归还给 `target_window`。
/// 若用户在录音期间主动切到了别的外部应用，则尊重用户的新焦点。
#[cfg(windows)]
async fn restore_foreground_if_stolen(target_window: Option<isize>) {
    let Some(raw) = target_window else {
        return;
    };
    let restored = unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::Threading::GetCurrentProcessId;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId, IsWindow, SetForegroundWindow,
        };
        let fg = GetForegroundWindow();
        let fg_is_ours_or_null = if fg.0.is_null() {
            true
        } else {
            let mut pid = 0u32;
            GetWindowThreadProcessId(fg, Some(&mut pid));
            pid == GetCurrentProcessId()
        };
        if !fg_is_ours_or_null {
            false
        } else {
            let target = HWND(raw as *mut core::ffi::c_void);
            if IsWindow(target).as_bool() {
                SetForegroundWindow(target).as_bool()
            } else {
                false
            }
        }
    };
    if restored {
        tokio::time::sleep(FOCUS_RESTORE_DELAY).await;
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

/// 等待 Shift / Ctrl / Alt / Win 等修饰键抬起（最多 300ms），确保 Ctrl+V 不被改写。
#[cfg(windows)]
async fn wait_modifiers_released() {
    let deadline = tokio::time::Instant::now() + MODIFIER_RELEASE_TIMEOUT;
    loop {
        let held = unsafe {
            // 0x10 Shift / 0x11 Ctrl / 0x12 Alt / 0x5B LWin / 0x5C RWin
            [0x10, 0x11, 0x12, 0x5B, 0x5C].into_iter().any(|vk| {
                (windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk) as u16 & 0x8000)
                    != 0
            })
        };
        if !held || tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// 仅允许备份明确以 `HGLOBAL` 存储的标准剪贴板格式：
/// `CF_TEXT`(1) / `CF_OEMTEXT`(7) / `CF_DIB`(8) / `CF_UNICODETEXT`(13) /
/// `CF_HDROP`(15) / `CF_LOCALE`(16) / `CF_DIBV5`(17)。
///
/// 绝不触碰 GDI 句柄（`CF_BITMAP`=2、`CF_METAFILEPICT`=3、`CF_PALETTE`=9、`CF_ENHMETAFILE`=14 等）
/// 或延迟渲染的私有格式——对 GDI 句柄调用 `GlobalSize`/`GlobalLock` 会直接触发
/// `STATUS_ACCESS_VIOLATION` 闪退。
///
/// 备份 `CF_DIB`(8) 与 `CF_DIBV5`(17) 时，Windows 会自动合成 `CF_BITMAP`，
/// 因此截图/图片、纯文本、文件列表都能安全无损恢复。
#[cfg(any(windows, test))]
fn is_safe_hglobal_format(format: u32) -> bool {
    matches!(format, 1 | 7 | 8 | 13 | 15 | 16 | 17)
}

/// Windows 剪贴板快照：仅安全复制 `HGLOBAL` 标准格式，恢复时逐格式写回。
#[cfg(windows)]
mod windows_clipboard {
    use std::time::Duration;

    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, OpenClipboard,
        SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GlobalAlloc, GlobalFlags, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
    };

    use super::is_safe_hglobal_format;

    /// `GlobalFlags` 在句柄无效时返回的标记值（Win32 `GMEM_INVALID_HANDLE`）。
    const GMEM_INVALID_HANDLE: u32 = 0x8000;

    /// 单格式快照上限（32 MB），防止超大位图拖慢粘贴或耗尽内存。
    const MAX_FORMAT_BYTES: usize = 32 * 1024 * 1024;

    pub struct Snapshot {
        formats: Vec<(u32, Vec<u8>)>,
    }

    fn open_with_retry() -> bool {
        for _ in 0..5 {
            if unsafe { OpenClipboard(None).is_ok() } {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    pub fn snapshot() -> Option<Snapshot> {
        if !open_with_retry() {
            return None;
        }
        unsafe {
            let mut formats = Vec::new();
            let mut format = 0u32;
            loop {
                format = EnumClipboardFormats(format);
                if format == 0 {
                    break;
                }
                if !is_safe_hglobal_format(format) {
                    continue;
                }
                let Ok(handle) = GetClipboardData(format) else {
                    continue;
                };
                if handle.0.is_null() {
                    continue;
                }
                let hglobal = HGLOBAL(handle.0);
                if GlobalFlags(hglobal) == GMEM_INVALID_HANDLE {
                    continue;
                }
                let size = GlobalSize(hglobal);
                if size == 0 || size > MAX_FORMAT_BYTES {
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
        if !open_with_retry() {
            return;
        }
        unsafe {
            let _ = EmptyClipboard();
            let _ = CloseClipboard();
        }
    }

    pub fn restore(snapshot: &Snapshot) {
        if snapshot.formats.is_empty() || !open_with_retry() {
            return;
        }
        unsafe {
            let _ = EmptyClipboard();
            for (format, bytes) in &snapshot.formats {
                let Ok(hglobal) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else {
                    continue;
                };
                let ptr = GlobalLock(hglobal) as *mut u8;
                if ptr.is_null() {
                    let _ = GlobalFree(hglobal);
                    continue;
                }
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
                let _ = GlobalUnlock(hglobal);
                if SetClipboardData(*format, HANDLE(hglobal.0)).is_err() {
                    let _ = GlobalFree(hglobal);
                }
            }
            let _ = CloseClipboard();
        }
    }
}

#[cfg(windows)]
fn send_ctrl_v() -> Result<()> {
    send_ctrl_key(windows::Win32::UI::Input::KeyboardAndMouse::VK_V)
}

/// 合成 Ctrl + 指定键的按下/抬起序列（带硬件扫描码 + 短暂保持，兼容 Chromium/Electron/Win32）。
#[cfg(windows)]
fn send_ctrl_key(key: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) -> Result<()> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
        KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, VIRTUAL_KEY, VK_LCONTROL,
    };

    let make_input = |vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS| -> INPUT {
        let scan = unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) as u16 };
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    };

    let down = [
        make_input(VK_LCONTROL, KEYBD_EVENT_FLAGS(0)),
        make_input(key, KEYBD_EVENT_FLAGS(0)),
    ];
    let sent_down = unsafe { SendInput(&down, std::mem::size_of::<INPUT>() as i32) };
    std::thread::sleep(KEY_HOLD_DURATION);
    let up = [
        make_input(key, KEYEVENTF_KEYUP),
        make_input(VK_LCONTROL, KEYEVENTF_KEYUP),
    ];
    let sent_up = unsafe { SendInput(&up, std::mem::size_of::<INPUT>() as i32) };
    let total = sent_down + sent_up;
    if total != 4 {
        return Err(BsError::Unsupported(format!(
            "SendInput 只发送了 {}/4 个按键事件",
            total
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

    #[test]
    fn safe_hglobal_format_rejects_gdi_handles() {
        // 标准 HGLOBAL 格式允许备份
        for fmt in [1, 7, 8, 13, 15, 16, 17] {
            assert!(is_safe_hglobal_format(fmt), "format {fmt} should be safe");
        }
        // GDI / 私有 / 延迟渲染格式必须跳过（防止 GlobalLock 触发 Access Violation）
        for fmt in [2, 3, 9, 14, 0x80, 0x82, 0x300, 0xC001] {
            assert!(
                !is_safe_hglobal_format(fmt),
                "format {fmt} must be rejected"
            );
        }
    }
}
