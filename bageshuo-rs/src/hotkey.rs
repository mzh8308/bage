//! 全局热键（P2）：解析 `RightAlt` / `RightAlt+Shift` 一类组合，Windows 下用低级键盘钩子监听。
//!
//! 设计取舍：钩子只上报「按下/松开」，是否吞掉按键由上层决定（默认透传，
//! 避免与中文输入法的 Alt 切换冲突，见蓝图风险 R3）。

use crate::error::{BsError, Result};

/// 需要修饰键。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

/// 主键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    RightAlt,
    LeftAlt,
    Space,
    Tab,
    Enter,
    /// 字母 A–Z。
    Letter(char),
    /// 数字 0–9。
    Digit(u8),
    F(u8),
}

impl Key {
    /// Windows 虚拟键码（非 Windows 平台仅用于解析测试）。
    pub fn virtual_key(self) -> u16 {
        match self {
            Key::RightAlt => 0xA5, // VK_RMENU
            Key::LeftAlt => 0xA4,  // VK_LMENU
            Key::Space => 0x20,
            Key::Tab => 0x09,
            Key::Enter => 0x0D,
            Key::Letter(c) => c.to_ascii_uppercase() as u16,
            Key::Digit(d) => 0x30 + d as u16,
            Key::F(n) => 0x70 + n.saturating_sub(1) as u16,
        }
    }
}

/// 一个热键组合。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCombo {
    pub modifiers: Modifiers,
    pub key: Key,
}

impl KeyCombo {
    /// 解析形如 `RightAlt`、`RightAlt+Shift`、`Ctrl+Alt+Space`、`F8` 的字符串。
    ///
    /// `RightAlt` 有两种语义：单独出现即「右 Alt 键」，与其它键组合时充当 Alt 修饰键
    /// （原版默认 `RightAlt` / `RightAlt+Shift` / `RightAlt+Space`）。
    pub fn parse(text: &str) -> Result<Self> {
        let mut modifiers = Modifiers::default();
        let mut key: Option<Key> = None;
        let mut alt_key: Option<Key> = None;
        for token in text.split('+').map(str::trim).filter(|t| !t.is_empty()) {
            let lower = token.to_ascii_lowercase();
            match lower.as_str() {
                "ctrl" | "control" => modifiers.ctrl = true,
                "alt" => modifiers.alt = true,
                "shift" => modifiers.shift = true,
                "win" | "meta" | "super" => modifiers.win = true,
                "rightalt" | "ralt" => {
                    modifiers.alt = true;
                    alt_key = Some(Key::RightAlt);
                }
                "leftalt" | "lalt" => {
                    modifiers.alt = true;
                    alt_key = Some(Key::LeftAlt);
                }
                _ => {
                    let parsed = match lower.as_str() {
                        "space" => Some(Key::Space),
                        "tab" => Some(Key::Tab),
                        "enter" | "return" => Some(Key::Enter),
                        _ => parse_simple_key(token),
                    };
                    match parsed {
                        Some(k) => {
                            if key.is_some() {
                                return Err(BsError::InvalidInput(format!(
                                    "热键「{}」包含多个主键",
                                    text
                                )));
                            }
                            key = Some(k);
                        }
                        None => {
                            return Err(BsError::InvalidInput(format!(
                                "无法识别的热键片段「{}」",
                                token
                            )))
                        }
                    }
                }
            }
        }
        if key.is_none() {
            // 只有 RightAlt 本身：它是主键，Alt 由该键自身提供，不再要求 Alt 修饰
            key = alt_key;
            modifiers.alt = false;
        }
        let key = key.ok_or_else(|| BsError::InvalidInput(format!("热键「{}」缺少主键", text)))?;
        Ok(Self { modifiers, key })
    }
}

fn parse_simple_key(token: &str) -> Option<Key> {
    let mut chars = token.chars();
    let first = chars.next()?;
    if chars.next().is_some() {
        let lower = token.to_ascii_lowercase();
        if let Some(num) = lower.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
            if (1..=12).contains(&num) {
                return Some(Key::F(num));
            }
        }
        return None;
    }
    if first.is_ascii_alphabetic() {
        return Some(Key::Letter(first.to_ascii_uppercase()));
    }
    if first.is_ascii_digit() {
        return Some(Key::Digit(first as u8 - b'0'));
    }
    None
}

/// 三种模式的热键绑定（每种支持多个组合，列表为空时回退默认）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyBindings {
    pub polish: Vec<KeyCombo>,
    pub translate: Vec<KeyCombo>,
    pub ask: Vec<KeyCombo>,
}

impl Default for HotkeyBindings {
    fn default() -> Self {
        Self {
            polish: vec![KeyCombo::parse("RightAlt").expect("默认热键合法")],
            translate: vec![KeyCombo::parse("RightAlt+Shift").expect("默认热键合法")],
            ask: vec![KeyCombo::parse("RightAlt+Space").expect("默认热键合法")],
        }
    }
}

impl HotkeyBindings {
    /// 从设置里的三个单键字符串构造；任一非法即报错。
    pub fn from_settings(polish: &str, translate: &str, ask: &str) -> Result<Self> {
        Self::from_settings_lists(
            &[polish.to_string()],
            &[translate.to_string()],
            &[ask.to_string()],
        )
    }

    /// 从设置里的三个快捷键列表构造；空白项忽略，整个列表为空时回退默认组合。
    pub fn from_settings_lists(
        polish: &[String],
        translate: &[String],
        ask: &[String],
    ) -> Result<Self> {
        Ok(Self {
            polish: parse_combo_list(polish, "RightAlt")?,
            translate: parse_combo_list(translate, "RightAlt+Shift")?,
            ask: parse_combo_list(ask, "RightAlt+Space")?,
        })
    }

    fn combos_for(&self, action: HotkeyAction) -> &[KeyCombo] {
        match action {
            HotkeyAction::Polish => &self.polish,
            HotkeyAction::Translate => &self.translate,
            HotkeyAction::Ask => &self.ask,
        }
    }

    /// 按主键 + 修饰键查动作；`ask` 优先于 `translate` 优先于 `polish`（更具体的组合先匹配）。
    ///
    /// 主键是 Alt 键时忽略运行时的 Alt 位（Alt 状态由该键自身产生）。
    pub fn match_action(&self, key: Key, modifiers: Modifiers) -> Option<HotkeyAction> {
        let mut runtime = modifiers;
        if matches!(key, Key::RightAlt | Key::LeftAlt) {
            runtime.alt = false;
        }
        for action in [
            HotkeyAction::Ask,
            HotkeyAction::Translate,
            HotkeyAction::Polish,
        ] {
            if self
                .combos_for(action)
                .iter()
                .any(|combo| combo.key == key && combo.modifiers == runtime)
            {
                return Some(action);
            }
        }
        None
    }

    /// 该按键是否属于指定动作的任一组合（用于松开判定）。
    pub fn key_matches_action(&self, action: HotkeyAction, key: Key) -> bool {
        self.combos_for(action).iter().any(|combo| combo.key == key)
    }
}

fn parse_combo_list(list: &[String], default: &str) -> Result<Vec<KeyCombo>> {
    let mut out = Vec::new();
    for text in list {
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        out.push(KeyCombo::parse(text)?);
    }
    if out.is_empty() {
        out.push(KeyCombo::parse(default)?);
    }
    Ok(out)
}

/// 触发的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    Polish,
    Translate,
    Ask,
}

/// 热键事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEvent {
    Pressed(HotkeyAction),
    Released(HotkeyAction),
}

/// 热键监听器句柄。
#[derive(Debug)]
pub struct HotkeyListener {
    #[cfg(windows)]
    thread_id: u32,
    #[cfg(windows)]
    handle: Option<std::thread::JoinHandle<()>>,
    #[cfg(not(windows))]
    _private: (),
}

impl HotkeyListener {
    /// 卸载监听。
    pub fn uninstall(&mut self) {
        #[cfg(windows)]
        {
            if let Some(handle) = self.handle.take() {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
                        self.thread_id,
                        windows::Win32::UI::WindowsAndMessaging::WM_QUIT,
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(0),
                    );
                }
                let _ = handle.join();
            }
        }
    }
}

impl Drop for HotkeyListener {
    fn drop(&mut self) {
        self.uninstall();
    }
}

#[cfg(not(windows))]
impl HotkeyListener {
    /// 非 Windows 平台没有全局低级钩子实现。
    pub fn install(
        _bindings: HotkeyBindings,
        _tx: tokio::sync::mpsc::UnboundedSender<HotkeyEvent>,
    ) -> Result<Self> {
        Err(BsError::Unsupported(
            "全局热键仅在 Windows 上实现（低级键盘钩子）".into(),
        ))
    }
}

#[cfg(windows)]
mod win {
    use std::sync::{Mutex, OnceLock};

    use tokio::sync::mpsc::UnboundedSender;
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage,
        UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP,
        WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    use super::{HotkeyAction, HotkeyBindings, HotkeyEvent, Key, Modifiers};

    struct HookState {
        tx: UnboundedSender<HotkeyEvent>,
        bindings: HotkeyBindings,
        active: Option<HotkeyAction>,
    }

    static STATE: OnceLock<Mutex<Option<HookState>>> = OnceLock::new();

    fn state() -> &'static Mutex<Option<HookState>> {
        STATE.get_or_init(|| Mutex::new(None))
    }

    pub(super) unsafe extern "system" fn hook_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code < 0 {
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }
        let message = wparam.0 as u32;
        let is_down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
        let is_up = message == WM_KEYUP || message == WM_SYSKEYUP;
        if !is_down && !is_up {
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let vk = info.vkCode as u16;
        let key = match decode_key(vk) {
            Some(key) => key,
            None => return unsafe { CallNextHookEx(None, code, wparam, lparam) },
        };
        let modifiers = current_modifiers();
        let mut guard = match state().lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        let Some(hook) = guard.as_mut() else {
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        };
        if is_down {
            if hook.active.is_none() {
                if let Some(action) = hook.bindings.match_action(key, modifiers) {
                    hook.active = Some(action);
                    let _ = hook.tx.send(HotkeyEvent::Pressed(action));
                }
            }
        } else if let Some(action) = hook.active {
            if hook.bindings.match_action(key, modifiers) == Some(action)
                || hook.bindings.key_matches_action(action, key)
            {
                hook.active = None;
                let _ = hook.tx.send(HotkeyEvent::Released(action));
            }
        }
        drop(guard);
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    fn decode_key(vk: u16) -> Option<Key> {
        match vk {
            0xA5 => Some(Key::RightAlt),
            0xA4 => Some(Key::LeftAlt),
            0x20 => Some(Key::Space),
            0x09 => Some(Key::Tab),
            0x0D => Some(Key::Enter),
            0x30..=0x39 => Some(Key::Digit((vk - 0x30) as u8)),
            0x41..=0x5A => Some(Key::Letter((vk as u8) as char)),
            0x70..=0x7B => Some(Key::F((vk - 0x70 + 1) as u8)),
            _ => None,
        }
    }

    fn pressed(vk: i32) -> bool {
        unsafe { GetAsyncKeyState(vk) as u16 & 0x8000 != 0 }
    }

    fn current_modifiers() -> Modifiers {
        Modifiers {
            ctrl: pressed(0x11),
            alt: pressed(0x12),
            shift: pressed(0x10),
            win: pressed(0x5B) || pressed(0x5C),
        }
    }

    pub(super) fn run(
        bindings: HotkeyBindings,
        tx: UnboundedSender<HotkeyEvent>,
    ) -> std::result::Result<u32, String> {
        {
            let mut guard = state().lock().map_err(|_| "热键状态锁失效".to_string())?;
            *guard = Some(HookState {
                tx,
                bindings,
                active: None,
            });
        }
        unsafe {
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), None, 0)
                .map_err(|e| format!("安装键盘钩子失败: {}", e))?;
            let thread_id = windows::Win32::System::Threading::GetCurrentThreadId();
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = UnhookWindowsHookEx(hook);
            if let Ok(mut guard) = state().lock() {
                *guard = None;
            }
            Ok(thread_id)
        }
    }
}

#[cfg(windows)]
impl HotkeyListener {
    /// 安装全局热键监听。需在独立线程跑消息循环，本函数负责创建线程。
    pub fn install(
        bindings: HotkeyBindings,
        tx: tokio::sync::mpsc::UnboundedSender<HotkeyEvent>,
    ) -> Result<Self> {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<std::result::Result<u32, String>>();
        let handle = std::thread::Builder::new()
            .name("bageshuo-hotkey".into())
            .spawn(move || match win::run(bindings, tx) {
                Ok(thread_id) => {
                    let _ = ready_tx.send(Ok(thread_id));
                }
                Err(err) => {
                    let _ = ready_tx.send(Err(err));
                }
            })
            .map_err(|e| BsError::Unsupported(format!("热键线程创建失败: {}", e)))?;

        match ready_rx.recv_timeout(std::time::Duration::from_secs(3)) {
            Ok(Ok(thread_id)) => Ok(Self {
                thread_id,
                handle: Some(handle),
            }),
            Ok(Err(err)) => Err(BsError::Unsupported(err)),
            Err(_) => Err(BsError::Unsupported("热键线程启动超时".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_right_alt() {
        let combo = KeyCombo::parse("RightAlt").expect("parse");
        assert_eq!(combo.key, Key::RightAlt);
        assert!(
            !combo.modifiers.alt,
            "RightAlt 单独出现时是主键，不额外要求 Alt 修饰"
        );
    }

    #[test]
    fn parse_combination() {
        let combo = KeyCombo::parse("RightAlt+Shift").expect("parse");
        assert_eq!(combo.key, Key::RightAlt);
        assert!(combo.modifiers.shift);
        let combo = KeyCombo::parse("ctrl + alt + Space").expect("parse");
        assert_eq!(combo.key, Key::Space);
        assert!(combo.modifiers.ctrl && combo.modifiers.alt);
    }

    #[test]
    fn right_alt_acts_as_modifier_when_combined() {
        let combo = KeyCombo::parse("RightAlt+Space").expect("parse");
        assert_eq!(combo.key, Key::Space);
        assert!(combo.modifiers.alt, "RightAlt+Space 中 RightAlt 是修饰键");
    }

    #[test]
    fn parse_letters_digits_fkeys() {
        assert_eq!(KeyCombo::parse("Ctrl+K").expect("k").key, Key::Letter('K'));
        assert_eq!(KeyCombo::parse("Alt+5").expect("5").key, Key::Digit(5));
        assert_eq!(KeyCombo::parse("F8").expect("f8").key, Key::F(8));
    }

    #[test]
    fn parse_rejects_bad_input() {
        assert!(KeyCombo::parse("").is_err());
        assert!(KeyCombo::parse("Shift").is_err(), "缺主键");
        assert!(KeyCombo::parse("Ctrl+A+B").is_err(), "多个主键");
        assert!(KeyCombo::parse("Ctrl+??").is_err());
        assert!(KeyCombo::parse("F13").is_err());
    }

    #[test]
    fn virtual_keys_match_windows_codes() {
        assert_eq!(Key::RightAlt.virtual_key(), 0xA5);
        assert_eq!(Key::Space.virtual_key(), 0x20);
        assert_eq!(Key::Letter('a').virtual_key(), 0x41);
        assert_eq!(Key::Digit(0).virtual_key(), 0x30);
        assert_eq!(Key::F(1).virtual_key(), 0x70);
    }

    #[test]
    fn bindings_match_most_specific_first() {
        let bindings =
            HotkeyBindings::from_settings("RightAlt", "RightAlt+Shift", "RightAlt+Space")
                .expect("bindings");
        let no_mod = Modifiers::default();
        assert_eq!(
            bindings.match_action(Key::RightAlt, no_mod),
            Some(HotkeyAction::Polish)
        );
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };
        assert_eq!(
            bindings.match_action(Key::RightAlt, shift),
            Some(HotkeyAction::Translate)
        );
        assert_eq!(
            bindings.match_action(
                Key::RightAlt,
                Modifiers {
                    alt: true,
                    ..Default::default()
                }
            ),
            Some(HotkeyAction::Polish),
            "运行时 Alt 位由 RightAlt 自身产生，应被忽略"
        );
    }

    #[test]
    fn default_bindings_are_valid() {
        let bindings = HotkeyBindings::default();
        assert_eq!(bindings.polish[0].key, Key::RightAlt);
        assert!(bindings.translate[0].modifiers.shift);
        assert_eq!(bindings.ask[0].key, Key::Space);
    }

    #[test]
    fn from_settings_rejects_invalid() {
        assert!(HotkeyBindings::from_settings("RightAlt", "NotAKey", "RightAlt+Space").is_err());
        assert!(HotkeyBindings::from_settings("RightAlt", "", "RightAlt+Space").is_ok());
    }

    #[test]
    fn lists_support_multiple_combos_blank_fallback() {
        let bindings = HotkeyBindings::from_settings_lists(
            &["".to_string(), "F8".into(), "Ctrl+K".into()],
            &["".to_string()],
            &["Alt+Space".into()],
        )
        .expect("bindings");
        assert_eq!(bindings.polish.len(), 2);
        assert_eq!(
            bindings.match_action(Key::F(8), Modifiers::default()),
            Some(HotkeyAction::Polish)
        );
        assert_eq!(
            bindings.match_action(
                Key::Letter('K'),
                Modifiers {
                    ctrl: true,
                    ..Default::default()
                }
            ),
            Some(HotkeyAction::Polish)
        );
        assert_eq!(
            bindings.translate[0].key,
            Key::RightAlt,
            "空列表应回退默认组合"
        );
        assert_eq!(bindings.ask[0].key, Key::Space);
        assert!(HotkeyBindings::from_settings_lists(&["Bad+".into()], &[], &[]).is_err());
    }
}
