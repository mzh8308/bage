//! Lightweight post-paste edit observer for NetEase auto-hot-word learning
//! (`Labs › Auto-learn hot words`, Windows only).
//!
//! Zero idle overhead: when disabled or not armed, the keyboard hook executes a
//! single `AtomicBool::load(Ordering::Relaxed)`. After a NetEase dictation is
//! pasted, a single background thread reads bounded UI Automation text snapshots
//! (with 200 ms provider timeouts) before and after paste, anchors the inserted
//! span via prefix/suffix matching, and submits the user's manual edit once
//! typing settles, Enter is pressed, or focus leaves the edited control.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement,
    IUIAutomationTextEditPattern, IUIAutomationTextPattern, IUIAutomationValuePattern,
    UIA_TextEditPatternId, UIA_TextPatternId, UIA_ValuePatternId,
};
use windows::core::Interface;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;
use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

/// Maximum document length read via UIA; larger editors are skipped silently.
const MAX_OBSERVED_CHARS: usize = 8_000;
/// Initial delay after paste before polling for the post-paste anchor snapshot.
const POST_PASTE_SETTLE: Duration = Duration::from_millis(120);
/// Maximum time spent polling UIA for the pasted text to appear in the target app.
const ANCHOR_POLL_TIMEOUT: Duration = Duration::from_millis(1_000);
/// Interval between anchor polling attempts.
const ANCHOR_POLL_STEP: Duration = Duration::from_millis(100);
/// Typing quiet period before extracting the edited text.
const EDIT_SETTLE_DELAY: Duration = Duration::from_millis(1_800);
/// Interval for opportunistic sampling while editing, so pressing Enter to send
/// (clearing a chat box) or switching windows still preserves the edited text.
const EDIT_SAMPLE_INTERVAL: Duration = Duration::from_millis(350);
/// Short confirmation interval to ensure text is stable and not mid-edit.
const CONFIRM_DELAY: Duration = Duration::from_millis(160);
/// Maximum time an armed observer watches a single paste.
const OBSERVE_WINDOW: Duration = Duration::from_secs(25);
/// UIA provider connection/transaction timeout in milliseconds.
const UIA_TIMEOUT_MS: u32 = 200;
/// Maximum prefix/suffix anchor length in Unicode scalar values.
const ANCHOR_CHARS: usize = 24;

static ARMED: AtomicBool = AtomicBool::new(false);
static ENTER_PRESSED: AtomicBool = AtomicBool::new(false);
static KEY_SEQ: AtomicU64 = AtomicU64::new(0);
static LAST_KEY_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// Snapshot captured before a paste so we can anchor the inserted span.
pub(crate) struct PrePasteSnapshot {
    hwnd: usize,
    text: Option<String>,
}

struct ArmRequest {
    hwnd: usize,
    before_text: Option<String>,
    pasted_text: String,
    generation_id: String,
    operation: String,
    original_text: String,
}

/// Called from the global Windows keyboard hook on `WM_KEYDOWN`.
/// Fast path when not armed: one relaxed atomic load.
pub(crate) fn on_key_down(vk: u32) {
    if !ARMED.load(Ordering::Relaxed) {
        return;
    }
    if vk == u32::from(VK_RETURN) {
        ENTER_PRESSED.store(true, Ordering::Release);
    }
    KEY_SEQ.fetch_add(1, Ordering::Release);
    if let Ok(mut guard) = LAST_KEY_AT.try_lock() {
        *guard = Some(Instant::now());
    }
}

/// Captures a bounded UIA snapshot of the currently focused input before paste.
/// Returns `None` immediately when Labs › Auto-learn hot words is off.
pub(crate) fn capture_before_paste() -> Option<PrePasteSnapshot> {
    if !crate::labs::auto_hot_words() || !crate::transcription::engine::netease::enabled() {
        return None;
    }
    // SAFETY: returns the foreground HWND (or null).
    let hwnd = unsafe { GetForegroundWindow() } as usize;
    if hwnd == 0 {
        return None;
    }
    let text = read_focused_text_bounded();
    Some(PrePasteSnapshot { hwnd, text })
}

/// Arms the background observer for a completed paste. Non-blocking.
pub(crate) fn arm_after_paste(before: Option<PrePasteSnapshot>, pasted_text: &str) {
    let Some(before) = before else {
        return;
    };
    let Some(meta) = crate::transcription::engine::netease::take_last_generation() else {
        return;
    };
    let trimmed = pasted_text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 600 {
        return;
    }
    let Some(sender) = worker() else {
        return;
    };
    let _ = sender.try_send(ArmRequest {
        hwnd: before.hwnd,
        before_text: before.text,
        pasted_text: pasted_text.to_owned(),
        generation_id: meta.generation_id,
        operation: meta.operation,
        original_text: meta.original_text,
    });
}

fn worker() -> Option<&'static SyncSender<ArmRequest>> {
    static WORKER: OnceLock<Option<SyncSender<ArmRequest>>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<ArmRequest>(2);
            std::thread::Builder::new()
                .name("hex-hotword-learn".into())
                .spawn(move || run_worker(rx))
                .ok()?;
            Some(tx)
        })
        .as_ref()
}

fn run_worker(rx: mpsc::Receiver<ArmRequest>) {
    while let Ok(req) = rx.recv() {
        observe_one(req, &rx);
    }
}

fn observe_one(req: ArmRequest, rx: &mpsc::Receiver<ArmRequest>) {
    // Wait briefly for the target app to apply Ctrl+V, then poll up to 1 s
    // so slower browsers/editors have time to update their UIA text tree.
    if let Ok(newer) = rx.recv_timeout(POST_PASTE_SETTLE) {
        return observe_one(newer, rx);
    }
    let poll_deadline = Instant::now() + ANCHOR_POLL_TIMEOUT;
    let mut had_uia_text = false;
    let (prefix, suffix) = loop {
        if foreground_hwnd() != req.hwnd {
            return;
        }
        if let Some(after_text) = read_focused_text_bounded() {
            if !after_text.is_empty() {
                had_uia_text = true;
            }
            if let Some(anchors) =
                locate_anchors(req.before_text.as_deref(), &after_text, &req.pasted_text)
            {
                tracing::info!(
                    generation_id = %req.generation_id,
                    "hot-word observer anchored pasted text via UIA"
                );
                break anchors;
            }
        }
        if Instant::now() >= poll_deadline {
            tracing::info!(
                generation_id = %req.generation_id,
                had_uia_text,
                "hot-word observer could not anchor pasted text via UIA"
            );
            return;
        }
        match rx.recv_timeout(ANCHOR_POLL_STEP) {
            Ok(newer) => return observe_one(newer, rx),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    };

    let start_seq = KEY_SEQ.load(Ordering::Acquire);
    ENTER_PRESSED.store(false, Ordering::Release);
    if let Ok(mut guard) = LAST_KEY_AT.lock() {
        *guard = None;
    }
    ARMED.store(true, Ordering::Release);

    let deadline = Instant::now() + OBSERVE_WINDOW;
    let mut saw_edit_key = false;
    let mut composing_skips: u32 = 0;
    let mut last_valid_edit: Option<String> = None;
    let mut last_sample_at: Option<Instant> = None;
    let mut submitted = false;
    let mut exit_reason = "timeout";

    loop {
        let now = Instant::now();
        if now >= deadline {
            exit_reason = "timeout";
            break;
        }
        if foreground_hwnd() != req.hwnd {
            exit_reason = "window_changed";
            break;
        }
        let seq = KEY_SEQ.load(Ordering::Acquire);
        if seq != start_seq {
            saw_edit_key = true;
        }
        let enter = ENTER_PRESSED.load(Ordering::Acquire);
        if saw_edit_key {
            let settled = LAST_KEY_AT
                .lock()
                .ok()
                .and_then(|g| *g)
                .is_some_and(|at| now.saturating_duration_since(at) >= EDIT_SETTLE_DELAY);

            if !enter
                && !settled
                && last_sample_at
                    .is_none_or(|at| now.saturating_duration_since(at) >= EDIT_SAMPLE_INTERVAL)
            {
                last_sample_at = Some(now);
                if let Some(snap) = read_focused_snapshot_bounded()
                    && !snap.composing
                    && let Some(edited) = extract_edited(&snap.text, &prefix, &suffix)
                    && is_valid_correction(&req.pasted_text, &edited)
                {
                    last_valid_edit = Some(edited);
                }
            }

            if enter || settled {
                let seq_before = KEY_SEQ.load(Ordering::Acquire);
                let Some(first) = read_focused_snapshot_bounded() else {
                    exit_reason = "uia_lost";
                    break;
                };
                if first.composing {
                    composing_skips = composing_skips.saturating_add(1);
                    reset_settle_after_activity();
                    continue;
                }
                if !enter {
                    match rx.recv_timeout(CONFIRM_DELAY) {
                        Ok(newer) => {
                            ARMED.store(false, Ordering::Release);
                            return observe_one(newer, rx);
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => {
                            exit_reason = "disconnected";
                            break;
                        }
                    }
                    if foreground_hwnd() != req.hwnd {
                        exit_reason = "window_changed";
                        break;
                    }
                    let seq_after = KEY_SEQ.load(Ordering::Acquire);
                    let Some(second) = read_focused_snapshot_bounded() else {
                        exit_reason = "uia_lost";
                        break;
                    };
                    if !snapshot_is_stable(
                        &first.text,
                        &second.text,
                        second.composing,
                        seq_before,
                        seq_after,
                    ) {
                        if second.composing {
                            composing_skips = composing_skips.saturating_add(1);
                        }
                        reset_settle_after_activity();
                        continue;
                    }
                    if let Some(edited) = extract_edited(&second.text, &prefix, &suffix)
                        && is_valid_correction(&req.pasted_text, &edited)
                    {
                        submit_and_log(&req, edited, "settle");
                        submitted = true;
                        break;
                    }
                } else {
                    // Enter was pressed: in chat apps Enter often sends and clears
                    // the input box before our poll runs, so fall back to the last
                    // valid edit snapshot captured just prior to Enter.
                    let edited = extract_edited(&first.text, &prefix, &suffix)
                        .filter(|e| is_valid_correction(&req.pasted_text, e))
                        .or_else(|| last_valid_edit.take());
                    if let Some(edited) = edited {
                        submit_and_log(&req, edited, "enter");
                        submitted = true;
                        break;
                    }
                }
                // Text did not yet show a valid edit (e.g. arrow key / pause /
                // IME commit before typing the replacement); keep watching.
                reset_settle_after_activity();
                saw_edit_key = false;
            }
        }
        match rx.recv_timeout(Duration::from_millis(120)) {
            Ok(newer) => {
                ARMED.store(false, Ordering::Release);
                return observe_one(newer, rx);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                exit_reason = "disconnected";
                break;
            }
        }
    }

    ARMED.store(false, Ordering::Release);

    if !submitted {
        if let Some(edited) = last_valid_edit.take() {
            submit_and_log(&req, edited, exit_reason);
        } else {
            tracing::info!(
                generation_id = %req.generation_id,
                reason = exit_reason,
                saw_edit_key,
                composing_skips,
                "hot-word observer exited without submitting correction"
            );
        }
    }
}

fn submit_and_log(req: &ArmRequest, edited: String, trigger: &'static str) {
    let edited = edited.trim().to_owned();
    let (removed_chars, added_chars) = edit_diff_span_counts(&req.pasted_text, &edited);
    tracing::info!(
        generation_id = %req.generation_id,
        trigger,
        orig_chars = req.original_text.chars().count(),
        edited_chars = edited.chars().count(),
        removed_chars,
        added_chars,
        "submitting post-paste correction for NetEase hot-word learning"
    );
    crate::transcription::engine::netease::submit_correction(
        req.generation_id.clone(),
        req.operation.clone(),
        req.original_text.clone(),
        edited,
    );
}

fn foreground_hwnd() -> usize {
    // SAFETY: returns current foreground window handle or null.
    let hwnd: HWND = unsafe { GetForegroundWindow() };
    hwnd as usize
}

struct FocusedSnapshot {
    text: String,
    composing: bool,
}

fn reset_settle_after_activity() {
    ENTER_PRESSED.store(false, Ordering::Release);
    if let Ok(mut guard) = LAST_KEY_AT.lock() {
        *guard = Some(Instant::now());
    }
}

/// Returns `true` when two snapshots agree, no IME composition is active, and
/// no new keystrokes arrived during the confirmation window.
fn snapshot_is_stable(
    first: &str,
    second: &str,
    composing: bool,
    seq_before: u64,
    seq_after: u64,
) -> bool {
    !composing && first == second && seq_before == seq_after
}

/// Reads the focused element's text through Windows UI Automation with a 200 ms
/// provider timeout. Returns `None` if unavailable or longer than `MAX_OBSERVED_CHARS`.
fn read_focused_text_bounded() -> Option<String> {
    read_focused_snapshot_bounded().map(|snapshot| snapshot.text)
}

/// Reads the focused element's text and IME composition status through Windows
/// UI Automation with a 200 ms provider timeout.
fn read_focused_snapshot_bounded() -> Option<FocusedSnapshot> {
    // SAFETY: initializes COM on this thread (balanced by `CoUninitialize` below).
    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let should_uninit = com_hr.is_ok();
    let result = read_focused_snapshot_inner();
    if should_uninit {
        // SAFETY: paired with successful `CoInitializeEx` above.
        unsafe { CoUninitialize() };
    }
    result.filter(|s| s.text.chars().count() <= MAX_OBSERVED_CHARS)
}

fn is_ime_composing(elem: &IUIAutomationElement) -> bool {
    // SAFETY: queries TextEditPattern when the focused control supports it.
    let Ok(pat) = (unsafe { elem.GetCurrentPattern(UIA_TextEditPatternId) }) else {
        return false;
    };
    let Ok(edit_pat) = pat.cast::<IUIAutomationTextEditPattern>() else {
        return false;
    };
    // SAFETY: Chromium can return an empty `IUIAutomationTextRange` even when
    // no IME composition is active; only treat a non-empty range as composing.
    let Ok(range) = (unsafe { edit_pat.GetActiveComposition() }) else {
        return false;
    };
    unsafe { range.GetText(1) }
        .map(|bstr| !bstr.is_empty())
        .unwrap_or(false)
}

fn read_focused_snapshot_inner() -> Option<FocusedSnapshot> {
    // SAFETY: creates the in-proc Windows UI Automation client object.
    let auto: IUIAutomation = unsafe {
        CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
            .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
            .ok()?
    };
    if let Ok(auto2) = auto.cast::<IUIAutomation2>() {
        // SAFETY: sets bounded UIA timeouts on our own client instance.
        unsafe {
            let _ = auto2.SetConnectionTimeout(UIA_TIMEOUT_MS);
            let _ = auto2.SetTransactionTimeout(UIA_TIMEOUT_MS);
        }
    }
    // SAFETY: queries the currently focused UIA element.
    let elem = unsafe { auto.GetFocusedElement().ok()? };
    let composing = is_ime_composing(&elem);
    let mut fallback_text: Option<String> = None;
    // SAFETY: prefers TextPattern first (Chromium/Edge/Electron contenteditable,
    // RichEdit, Word, VS Code) because Chromium often exposes an empty
    // ValuePattern alongside a populated TextPattern.
    if let Ok(pat) = unsafe { elem.GetCurrentPattern(UIA_TextPatternId) }
        && let Ok(text_pat) = pat.cast::<IUIAutomationTextPattern>()
        && let Ok(range) = unsafe { text_pat.DocumentRange() }
        && let Ok(bstr) = unsafe { range.GetText(MAX_OBSERVED_CHARS as i32) }
    {
        let text = bstr.to_string();
        if !text.is_empty() {
            return Some(FocusedSnapshot { text, composing });
        }
        fallback_text = Some(text);
    }
    // SAFETY: falls back to ValuePattern (single-line inputs, address bars,
    // Win32 Edit controls) when TextPattern is absent or empty.
    if let Ok(pat) = unsafe { elem.GetCurrentPattern(UIA_ValuePatternId) }
        && let Ok(val) = pat.cast::<IUIAutomationValuePattern>()
        && let Ok(bstr) = unsafe { val.CurrentValue() }
    {
        let text = bstr.to_string();
        if !text.is_empty() {
            return Some(FocusedSnapshot { text, composing });
        }
        if fallback_text.is_none() {
            fallback_text = Some(text);
        }
    }
    fallback_text.map(|text| FocusedSnapshot { text, composing })
}

/// Locates short prefix and suffix anchors around `pasted` inside `after`.
fn locate_anchors(before: Option<&str>, after: &str, pasted: &str) -> Option<(String, String)> {
    if pasted.is_empty() {
        return None;
    }
    // Prefer the rightmost occurrence if `before` is absent, or the occurrence
    // right after the common prefix with `before` when `before` is available.
    let start = if let Some(before) = before {
        let common_prefix_bytes = before
            .char_indices()
            .zip(after.char_indices())
            .take_while(|((_, a), (_, b))| a == b)
            .last()
            .map(|((idx, ch), _)| idx + ch.len_utf8())
            .unwrap_or(0);
        let search_from = common_prefix_bytes.min(after.len());
        after[search_from..]
            .find(pasted)
            .map(|rel| search_from + rel)
            .or_else(|| after.rfind(pasted))?
    } else {
        after.rfind(pasted)?
    };
    let end = start + pasted.len();
    let prefix = tail_chars(&after[..start], ANCHOR_CHARS);
    let suffix = head_chars(&after[end..], ANCHOR_CHARS);
    Some((prefix, suffix))
}

fn extract_edited(current: &str, prefix: &str, suffix: &str) -> Option<String> {
    let start = if prefix.is_empty() {
        0
    } else {
        current.rfind(prefix)? + prefix.len()
    };
    let rest = &current[start..];
    let end = if suffix.is_empty() {
        rest.len()
    } else {
        rest.find(suffix)?
    };
    Some(rest[..end].to_string())
}

/// Strips the longest common character prefix and suffix between `pasted` and
/// `edited`, returning `(removed_middle, added_middle)` as char slices.
fn edit_diff_spans(pasted: &str, edited: &str) -> (Vec<char>, Vec<char>) {
    let p: Vec<char> = pasted.trim().chars().collect();
    let e: Vec<char> = edited.trim().chars().collect();
    let prefix = p.iter().zip(e.iter()).take_while(|(a, b)| a == b).count();
    let p_rem = &p[prefix..];
    let e_rem = &e[prefix..];
    let suffix = p_rem
        .iter()
        .rev()
        .zip(e_rem.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (
        p_rem[..p_rem.len() - suffix].to_vec(),
        e_rem[..e_rem.len() - suffix].to_vec(),
    )
}

fn edit_diff_span_counts(pasted: &str, edited: &str) -> (usize, usize) {
    let (removed, added) = edit_diff_spans(pasted, edited);
    (removed.len(), added.len())
}

fn is_valid_correction(pasted: &str, edited: &str) -> bool {
    let p = pasted.trim();
    let e = edited.trim();
    if e.is_empty() || e == p {
        return false;
    }
    let p_len = p.chars().count();
    let e_len = e.chars().count();
    // Reject massive rewrites or unrelated buffer changes.
    if e_len > p_len.saturating_mul(2).saturating_add(20) {
        return false;
    }
    // Reject pure deletions (e.g. user pressed Backspace to delete a wrong word
    // and paused before typing the replacement) and whitespace/punctuation-only
    // tweaks, which can never introduce a new hot word.
    let (_, added) = edit_diff_spans(p, e);
    added.iter().any(|ch| ch.is_alphanumeric())
}

fn tail_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_owned()
    } else {
        s.chars().skip(count - max_chars).collect()
    }
}

fn head_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_extract_manual_edit_cleanly() {
        let before = "今天测试一下";
        let pasted = "八哥说语音输入";
        let after = "今天测试一下八哥说语音输入";
        let (prefix, suffix) = locate_anchors(Some(before), after, pasted).unwrap();
        let current = "今天测试一下叭哥说语音输入";
        let edited = extract_edited(current, &prefix, &suffix).unwrap();
        assert_eq!(edited, "叭哥说语音输入");
        assert!(is_valid_correction(pasted, &edited));
    }

    #[test]
    fn identical_or_empty_edits_are_ignored() {
        assert!(!is_valid_correction("叭哥说", "叭哥说"));
        assert!(!is_valid_correction("叭哥说", "   "));
    }

    #[test]
    fn pure_deletion_and_punctuation_only_edits_are_ignored() {
        // User deleted a wrong word ("新穷") and paused before typing replacement.
        assert!(!is_valid_correction("今天测试一下新穷铁道。", "今天测试一下铁道。"));
        // Punctuation or newline tweaks only.
        assert!(!is_valid_correction("今天测试一下星穹铁道", "今天测试一下星穹铁道。"));
        assert!(!is_valid_correction("今天测试一下星穹铁道。", "今天测试一下星穹铁道。\r\n"));
        // Real replacement introduces new characters -> valid.
        assert!(is_valid_correction("今天测试一下新穷铁道。", "今天测试一下星穹铁道。"));
        assert!(is_valid_correction("今天测试一下新穷铁道。", "今天测试一下星穹铁道。\r\n"));
    }

    #[test]
    fn snapshot_stability_blocks_composing_or_concurrent_edits() {
        assert!(snapshot_is_stable("叭哥说", "叭哥说", false, 5, 5));
        assert!(!snapshot_is_stable("叭哥说", "叭哥说", true, 5, 5));
        assert!(!snapshot_is_stable("叭哥", "叭哥说", false, 5, 5));
        assert!(!snapshot_is_stable("叭哥说", "叭哥说", false, 5, 6));
    }
}
