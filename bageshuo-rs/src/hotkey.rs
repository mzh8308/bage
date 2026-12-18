//! 全局热键（P2）：解析 `RightAlt` / `RightAlt+Shift` 一类组合，Windows 下用低级键盘钩子监听。
//!
//! 命中已绑定热键（含 RightAlt 单键与组合键）时吞掉对应的按下/连发/松开事件，
//! 防止裸 RightAlt 触发目标窗口的菜单栏（`SC_KEYMENU`）抢走输入框焦点，
//! 也防止 `RightAlt+Space` 往输入框打入多余空格或 `RightAlt+Shift` 误切输入法。

use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::{BsError, Result};

static PAUSED: AtomicBool = AtomicBool::new(false);

/// 录制新快捷键期间临时暂停全局热键拦截，避免已绑定按键被吞掉导致设置页收不到按键。
pub fn set_paused(paused: bool) {
    PAUSED.store(paused, Ordering::Relaxed);
}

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
    /// 主键是 Alt 键时忽略运行时的 Alt 位（Alt 状态由该键自身产生）；
    /// 组合未要求 Ctrl 时忽略 AltGr（部分布局上 RightAlt 会附带 LCtrl）。
    pub fn match_action(&self, key: Key, modifiers: Modifiers) -> Option<HotkeyAction> {
        [
            HotkeyAction::Ask,
            HotkeyAction::Translate,
            HotkeyAction::Polish,
        ]
        .into_iter()
        .find(|&action| {
            self.combos_for(action)
                .iter()
                .any(|combo| combo.key == key && combo.matches_runtime(key, modifiers))
        })
    }

    /// 该按键是否属于指定动作的任一组合（用于松开判定）。
    pub fn key_matches_action(&self, action: HotkeyAction, key: Key) -> bool {
        self.combos_for(action).iter().any(|combo| combo.key == key)
    }
}

impl KeyCombo {
    /// 运行时修饰键是否满足本组合。
    ///
    /// Alt 键作主键时忽略其自身产生的 Alt 位；AltGr 附带的 Ctrl 在组合未要求 Ctrl 时忽略。
    pub(crate) fn matches_runtime(&self, key: Key, modifiers: Modifiers) -> bool {
        let mut runtime = modifiers;
        let is_alt_key = matches!(key, Key::RightAlt | Key::LeftAlt);
        if is_alt_key {
            runtime.alt = false;
        }
        if !self.modifiers.ctrl && (is_alt_key || self.modifiers.alt) {
            runtime.ctrl = false;
        }
        self.modifiers == runtime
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
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetMessageW, KillTimer, SetTimer, SetWindowsHookExW,
        TranslateMessage, UnhookWindowsHookEx, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
        WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
    };

    use super::{HotkeyAction, HotkeyBindings, HotkeyEvent, Key, Modifiers};

    /// 组合键前缀等待时长：先按下 RightAlt 后，在此窗口内按下 Space/Shift 视为组合键。
    const CHORD_WAIT_MS: u32 = 130;

    /// 正在进行的热键（记录松开判定所需的键）。
    #[derive(Clone)]
    struct Active {
        action: HotkeyAction,
        key: Key,
        watch_alt: bool,
        watch_shift: bool,
        watch_ctrl: bool,
        watch_win: bool,
    }

    impl Active {
        fn from_match(
            bindings: &HotkeyBindings,
            action: HotkeyAction,
            key: Key,
            modifiers: Modifiers,
        ) -> Self {
            let combo = bindings
                .combos_for(action)
                .iter()
                .find(|c| c.key == key && c.matches_runtime(key, modifiers))
                .copied();
            match combo {
                Some(c) => Self {
                    action,
                    key: c.key,
                    watch_alt: c.modifiers.alt || matches!(c.key, Key::RightAlt | Key::LeftAlt),
                    watch_shift: c.modifiers.shift,
                    watch_ctrl: c.modifiers.ctrl,
                    watch_win: c.modifiers.win,
                },
                None => Self {
                    action,
                    key,
                    watch_alt: false,
                    watch_shift: false,
                    watch_ctrl: false,
                    watch_win: false,
                },
            }
        }
    }

    struct Pending {
        active: Active,
        timer_id: usize,
    }

    struct HookState {
        tx: UnboundedSender<HotkeyEvent>,
        bindings: HotkeyBindings,
        active: Option<Active>,
        pending: Option<Pending>,
        /// 已吞掉按下事件的虚拟键码：连发与松开一并吞掉，防止裸 Alt 激活菜单栏。
        swallowed_vks: Vec<u16>,
        /// 物理左右 Alt 按下态（被吞掉时 `GetAsyncKeyState` 不可见，供组合键判定）。
        right_alt_down: bool,
        left_alt_down: bool,
    }

    impl HookState {
        fn swallow_vk(&mut self, vk: u16) {
            if !self.swallowed_vks.contains(&vk) {
                self.swallowed_vks.push(vk);
            }
        }

        fn take_swallowed_vk(&mut self, vk: u16) -> bool {
            if let Some(pos) = self.swallowed_vks.iter().position(|&v| v == vk) {
                self.swallowed_vks.swap_remove(pos);
                true
            } else {
                false
            }
        }
    }

    static STATE: OnceLock<Mutex<Option<HookState>>> = OnceLock::new();

    fn state() -> &'static Mutex<Option<HookState>> {
        STATE.get_or_init(|| Mutex::new(None))
    }

    /// 是否存在「以 RightAlt 为前缀」的其它动作组合（需要延迟判定单键 Polish）。
    fn has_right_alt_chords(bindings: &HotkeyBindings, excluding: HotkeyAction) -> bool {
        [
            HotkeyAction::Polish,
            HotkeyAction::Translate,
            HotkeyAction::Ask,
        ]
        .into_iter()
        .filter(|a| *a != excluding)
        .flat_map(|a| bindings.combos_for(a).iter())
        .any(|combo| match combo.key {
            Key::RightAlt | Key::LeftAlt => {
                combo.modifiers.shift || combo.modifiers.ctrl || combo.modifiers.win
            }
            _ => combo.modifiers.alt,
        })
    }

    fn kill_timer(timer_id: usize) {
        unsafe {
            let _ = KillTimer(HWND::default(), timer_id);
        }
    }

    fn send_press(hook: &HookState, active: Active) {
        let _ = hook.tx.send(HotkeyEvent::Pressed(active.action));
    }

    /// 消息循环收到 WM_TIMER：把等待中的 RightAlt 提升为单键动作。
    fn on_timer() {
        let mut guard = match state().lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        let Some(hook) = guard.as_mut() else {
            return;
        };
        let Some(pending) = hook.pending.take() else {
            return;
        };
        kill_timer(pending.timer_id);
        if hook.active.is_none() {
            send_press(hook, pending.active.clone());
            hook.active = Some(pending.active);
        }
    }

    /// 用当前按键 + 修饰键匹配动作；命中后切换为 active 并上报 Pressed。
    fn activate(hook: &mut HookState, key: Key, modifiers: Modifiers) -> bool {
        let Some(action) = hook.bindings.match_action(key, modifiers) else {
            return false;
        };
        let active = Active::from_match(&hook.bindings, action, key, modifiers);
        send_press(hook, active.clone());
        hook.active = Some(active);
        true
    }

    fn release(hook: &mut HookState) {
        if let Some(active) = hook.active.take() {
            let _ = hook.tx.send(HotkeyEvent::Released(active.action));
        }
    }

    pub(super) unsafe extern "system" fn hook_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code < 0 || super::PAUSED.load(super::Ordering::Relaxed) {
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }
        let message = wparam.0 as u32;
        let is_down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
        let is_up = message == WM_KEYUP || message == WM_SYSKEYUP;
        if !is_down && !is_up {
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        // 忽略程序注入的按键（自动粘贴等），避免自触发。
        if info.flags.0 & LLKHF_INJECTED.0 != 0 {
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }
        let vk = info.vkCode as u16;
        let mut modifiers = current_modifiers();
        // 修饰键本身不在 decode_key 中，这里单独处理按下/松开。
        // 低级钩子可能上报通用码（0x10–0x12）或左右区分码（0xA0–0xA3）。
        let is_shift = matches!(vk, 0x10 | 0xA0 | 0xA1);
        let is_ctrl = matches!(vk, 0x11 | 0xA2 | 0xA3);
        let is_alt_mod = vk == 0x12;
        let is_win = matches!(vk, 0x5B | 0x5C);
        if is_shift {
            modifiers.shift = is_down;
        } else if is_ctrl {
            modifiers.ctrl = is_down;
        } else if is_alt_mod {
            modifiers.alt = is_down;
        } else if is_win {
            modifiers.win = is_down;
        }

        let mut guard = match state().lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        let Some(hook) = guard.as_mut() else {
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        };

        if vk == 0xA5 {
            hook.right_alt_down = is_down;
        } else if vk == 0xA4 {
            hook.left_alt_down = is_down;
        }
        if hook.right_alt_down || hook.left_alt_down {
            modifiers.alt = true;
        }

        // 长按期间系统产生的按键连发（auto-repeat）：已吞掉的键继续吞掉。
        if is_down && hook.swallowed_vks.contains(&vk) {
            drop(guard);
            return LRESULT(1);
        }

        // 修饰键：用于 RightAlt 前缀组合（如先按 RightAlt 再按 Shift）与松开判定。
        if is_shift || is_ctrl || is_alt_mod || is_win {
            if is_down {
                if let Some(pending) = hook.pending.take() {
                    let pending_active = pending.active;
                    // 组合键仍以 RightAlt 为主键时匹配（RightAlt+Shift）。
                    if let Some(action) = hook.bindings.match_action(
                        Key::RightAlt,
                        Modifiers {
                            alt: true,
                            ..modifiers
                        },
                    ) {
                        if action != pending_active.action {
                            kill_timer(pending.timer_id);
                            let active = Active::from_match(
                                &hook.bindings,
                                action,
                                Key::RightAlt,
                                modifiers,
                            );
                            send_press(hook, active.clone());
                            hook.active = Some(active);
                            hook.swallow_vk(vk);
                            drop(guard);
                            return LRESULT(1);
                        }
                    }
                    // 与组合无关的修饰键：恢复单键动作。
                    kill_timer(pending.timer_id);
                    send_press(hook, pending_active.clone());
                    hook.active = Some(pending_active);
                }
            } else {
                if let Some(active) = hook.active.as_ref() {
                    let should_release = (is_shift && active.watch_shift)
                        || (is_ctrl && active.watch_ctrl)
                        || (is_win && active.watch_win)
                        || (is_alt_mod && active.watch_alt);
                    if should_release {
                        release(hook);
                    }
                }
                if hook.take_swallowed_vk(vk) {
                    drop(guard);
                    return LRESULT(1);
                }
            }
            drop(guard);
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }

        let Some(key) = decode_key(vk) else {
            // 非绑定键：若仍在等待 RightAlt 组合，视为放弃组合，恢复单键动作。
            if is_down {
                if let Some(pending) = hook.pending.take() {
                    kill_timer(pending.timer_id);
                    if hook.active.is_none() {
                        send_press(hook, pending.active.clone());
                        hook.active = Some(pending.active);
                    }
                }
            } else if hook.take_swallowed_vk(vk) {
                drop(guard);
                return LRESULT(1);
            }
            drop(guard);
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        };

        let mut swallow = false;
        if is_down {
            // 已有等待中的 RightAlt：检查是否构成组合键。
            if let Some(pending) = hook.pending.take() {
                let pending_active = pending.active;
                let mut chord_mods = modifiers;
                if pending_active.key == Key::RightAlt {
                    chord_mods.alt = true;
                }
                if let Some(action) = hook.bindings.match_action(key, chord_mods) {
                    if action != pending_active.action || key != pending_active.key {
                        kill_timer(pending.timer_id);
                        let active = Active::from_match(&hook.bindings, action, key, chord_mods);
                        send_press(hook, active.clone());
                        hook.active = Some(active);
                        hook.swallow_vk(vk);
                        drop(guard);
                        return LRESULT(1);
                    }
                }
                // 不构成组合：恢复单键并按原逻辑处理本次按键。
                kill_timer(pending.timer_id);
                send_press(hook, pending_active.clone());
                hook.active = Some(pending_active);
            }

            if hook.active.is_some() {
                drop(guard);
                return unsafe { CallNextHookEx(None, code, wparam, lparam) };
            }

            // RightAlt 单键可能是组合键前缀：延迟 CHORD_WAIT_MS 再判定。
            if matches!(key, Key::RightAlt | Key::LeftAlt) {
                if let Some(action) = hook.bindings.match_action(key, modifiers) {
                    if action == HotkeyAction::Polish
                        && has_right_alt_chords(&hook.bindings, action)
                    {
                        let active = Active::from_match(&hook.bindings, action, key, modifiers);
                        let timer_id = unsafe { SetTimer(HWND::default(), 0, CHORD_WAIT_MS, None) };
                        if timer_id != 0 {
                            hook.pending = Some(Pending { active, timer_id });
                        } else {
                            send_press(hook, active.clone());
                            hook.active = Some(active);
                        }
                        hook.swallow_vk(vk);
                        drop(guard);
                        return LRESULT(1);
                    }
                }
            }

            if activate(hook, key, modifiers) {
                hook.swallow_vk(vk);
                swallow = true;
            }
        } else {
            // 等待中的 RightAlt 在组合键形成前松开：按一次点按处理。
            if let Some(pending) = hook.pending.take() {
                kill_timer(pending.timer_id);
                send_press(hook, pending.active.clone());
                hook.active = Some(pending.active);
            }
            if let Some(active) = hook.active.as_ref() {
                let should_release = key == active.key
                    || hook.bindings.key_matches_action(active.action, key)
                    || (matches!(key, Key::RightAlt | Key::LeftAlt) && active.watch_alt);
                if should_release {
                    release(hook);
                }
            }
            swallow = hook.take_swallowed_vk(vk);
        }
        drop(guard);
        if swallow {
            LRESULT(1)
        } else {
            unsafe { CallNextHookEx(None, code, wparam, lparam) }
        }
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

    /// 运行钩子消息循环；`ready_tx` 在钩子安装成功后（进入循环前）立即发送线程 id。
    pub(super) fn run(
        bindings: HotkeyBindings,
        tx: UnboundedSender<HotkeyEvent>,
        ready_tx: std::sync::mpsc::Sender<std::result::Result<u32, String>>,
    ) {
        {
            let mut guard = match state().lock() {
                Ok(g) => g,
                Err(_) => {
                    let _ = ready_tx.send(Err("热键状态锁失效".to_string()));
                    return;
                }
            };
            *guard = Some(HookState {
                tx,
                bindings,
                active: None,
                pending: None,
                swallowed_vks: Vec::new(),
                right_alt_down: false,
                left_alt_down: false,
            });
        }
        unsafe {
            let hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), None, 0) {
                Ok(hook) => hook,
                Err(err) => {
                    if let Ok(mut guard) = state().lock() {
                        *guard = None;
                    }
                    let _ = ready_tx.send(Err(format!("安装键盘钩子失败: {}", err)));
                    return;
                }
            };
            let thread_id = windows::Win32::System::Threading::GetCurrentThreadId();
            let _ = ready_tx.send(Ok(thread_id));
            let mut msg = MSG::default();
            loop {
                let ret = GetMessageW(&mut msg, HWND::default(), 0, 0);
                if ret.0 <= 0 {
                    break;
                }
                if msg.message == WM_TIMER {
                    on_timer();
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if let Ok(mut guard) = state().lock() {
                if let Some(hook_state) = guard.as_mut() {
                    if let Some(pending) = hook_state.pending.take() {
                        kill_timer(pending.timer_id);
                    }
                }
                *guard = None;
            }
            let _ = UnhookWindowsHookEx(hook);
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
            .spawn(move || win::run(bindings, tx, ready_tx))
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
            "RightAlt 主键应忽略自身产生的 Alt 位"
        );
        assert_eq!(
            bindings.match_action(
                Key::RightAlt,
                Modifiers {
                    alt: true,
                    ctrl: true,
                    ..Default::default()
                }
            ),
            Some(HotkeyAction::Polish),
            "AltGr 附带的 Ctrl 应被忽略"
        );
        assert_eq!(
            bindings.match_action(
                Key::Space,
                Modifiers {
                    alt: true,
                    ctrl: true,
                    ..Default::default()
                }
            ),
            Some(HotkeyAction::Ask),
            "RightAlt+Space 在 AltGr 布局附带 LCtrl 时仍应匹配"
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
