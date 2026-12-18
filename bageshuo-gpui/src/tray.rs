//! 系统托盘：常驻托盘图标、菜单（显示主窗口 / 退出）与主窗口显隐。
//!
//! Windows 下托盘图标运行在独立线程（带 Win32 消息循环），与 GPUI 事件循环解耦；
//! 其他平台降级为空实现，不阻断应用启动。

use std::sync::atomic::{AtomicBool, Ordering};

/// 托盘发来的用户操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    ShowMain,
    Quit,
}

static CLOSE_TO_TRAY: AtomicBool = AtomicBool::new(false);

/// 关闭主窗口时是否隐藏到托盘（仅 Windows 且托盘创建成功）。
pub fn close_hides_to_tray() -> bool {
    CLOSE_TO_TRAY.load(Ordering::Relaxed)
}

/// 隐藏主窗口（Windows 下 `ShowWindow(SW_HIDE)`；其他平台最小化）。
pub fn hide_window(window: &mut gpui::Window) {
    #[cfg(windows)]
    {
        if let Some(hwnd) = hwnd_of(window) {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    hwnd,
                    windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                );
            }
            return;
        }
    }
    window.minimize_window();
}

/// 显示并前置主窗口。
pub fn show_window(window: &mut gpui::Window) {
    #[cfg(windows)]
    {
        if let Some(hwnd) = hwnd_of(window) {
            unsafe {
                use windows::Win32::UI::WindowsAndMessaging::{
                    IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
                };
                let cmd = if IsIconic(hwnd).as_bool() {
                    SW_RESTORE
                } else {
                    SW_SHOW
                };
                let _ = ShowWindow(hwnd, cmd);
                let _ = SetForegroundWindow(hwnd);
            }
            return;
        }
    }
    window.activate_window();
}

#[cfg(windows)]
pub(crate) fn hwnd_of(window: &gpui::Window) -> Option<windows::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Some(windows::Win32::Foundation::HWND(
            h.hwnd.get() as *mut core::ffi::c_void
        )),
        _ => None,
    }
}

/// 托盘句柄：轮询托盘事件，退出前调用 [`Tray::shutdown`]（或 `Drop`）卸载图标。
pub struct Tray {
    enabled: bool,
    #[cfg(windows)]
    thread_id: Option<u32>,
    #[cfg(windows)]
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Tray {
    /// 启动托盘；失败时返回禁用状态（应用仍可正常使用）。
    pub fn start() -> Self {
        #[cfg(windows)]
        {
            let tray = start_windows();
            CLOSE_TO_TRAY.store(tray.enabled, Ordering::Relaxed);
            tray
        }
        #[cfg(not(windows))]
        {
            CLOSE_TO_TRAY.store(false, Ordering::Relaxed);
            Self { enabled: false }
        }
    }

    /// 是否成功启用托盘。
    #[allow(dead_code)]
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// 退出前主动卸载托盘图标并等待托盘线程结束，避免退出后残留图标。
    pub fn shutdown(&mut self) {
        self.enabled = false;
        #[cfg(windows)]
        {
            if let Some(thread_id) = self.thread_id.take() {
                unsafe {
                    use windows::Win32::Foundation::{LPARAM, WPARAM};
                    use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
                    let _ = PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    /// 取出自上次轮询以来的托盘事件（非阻塞）。
    pub fn poll(&self) -> Vec<TrayEvent> {
        if !self.enabled {
            return Vec::new();
        }
        let mut out = Vec::new();
        while let Ok(event) = tray_icon::TrayIconEvent::receiver().try_recv() {
            use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
            match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => out.push(TrayEvent::ShowMain),
                _ => {}
            }
        }
        while let Ok(event) = muda::MenuEvent::receiver().try_recv() {
            if event.id.0 == "show" {
                out.push(TrayEvent::ShowMain);
            } else if event.id.0 == "quit" {
                out.push(TrayEvent::Quit);
            }
        }
        out
    }
}

#[cfg(windows)]
impl Drop for Tray {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(windows)]
fn start_windows() -> Tray {
    use std::sync::mpsc;
    use std::time::Duration;

    let (ready_tx, ready_rx) = mpsc::channel::<Option<u32>>();
    let spawned = std::thread::Builder::new()
        .name("bageshuo-tray".into())
        .spawn(move || {
            use windows::Win32::System::Threading::GetCurrentThreadId;
            let thread_id = unsafe { GetCurrentThreadId() };
            match build_windows_tray() {
                Ok(icon) => {
                    let _ = ready_tx.send(Some(thread_id));
                    let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
                    unsafe {
                        use windows::Win32::Foundation::HWND;
                        use windows::Win32::UI::WindowsAndMessaging::{
                            DispatchMessageW, GetMessageW, TranslateMessage,
                        };
                        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                    // 消息循环结束（WM_QUIT）后卸载托盘图标。
                    drop(icon);
                }
                Err(_) => {
                    let _ = ready_tx.send(None);
                }
            }
        });
    let handle = match spawned {
        Ok(handle) => handle,
        Err(_) => {
            return Tray {
                enabled: false,
                thread_id: None,
                handle: None,
            };
        }
    };
    match ready_rx.recv_timeout(Duration::from_secs(3)) {
        Ok(Some(thread_id)) => Tray {
            enabled: true,
            thread_id: Some(thread_id),
            handle: Some(handle),
        },
        _ => {
            // 构建超时：不 join，避免托盘线程异常时卡死启动主流程。
            drop(handle);
            Tray {
                enabled: false,
                thread_id: None,
                handle: None,
            }
        }
    }
}

#[cfg(windows)]
fn build_windows_tray() -> Result<tray_icon::TrayIcon, Box<dyn std::error::Error>> {
    use muda::{Menu, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, TrayIconBuilder};

    const ICON_SIZE: u32 = 32;
    const ICON_RGBA: &[u8] = include_bytes!("../assets/tray-icon.rgba");
    let icon = Icon::from_rgba(ICON_RGBA.to_vec(), ICON_SIZE, ICON_SIZE)?;

    let show = MenuItem::with_id("show", "显示主窗口", true, None);
    let quit = MenuItem::with_id("quit", "退出网易叭哥说", true, None);
    let separator = PredefinedMenuItem::separator();
    let menu = Menu::with_items(&[&show, &separator, &quit])?;

    let tray = TrayIconBuilder::new()
        .with_id("bageshuo")
        .with_tooltip("网易叭哥说")
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?;
    Ok(tray)
}
