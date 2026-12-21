//! Native Windows 10/11 system toast notifications for microphone switches and
//! auto-learned NetEase hot words.
//!
//! Uses WinRT `ToastNotificationManager::CreateToastNotifierWithId` on a
//! dedicated background thread (with `<audio silent="true"/>`) so dictation
//! never blocks, no notification chime races Bluetooth HFP transitions, and
//! Windows 11 delivers the banner reliably via Action Center.

use std::sync::mpsc::{self, SyncSender};
use std::sync::{Mutex, OnceLock};

use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::HSTRING;
use winreg::RegKey;
use winreg::enums::HKEY_CURRENT_USER;

const APP_USER_MODEL_ID: &str = "Anomaly.Hex";
const APP_DISPLAY_NAME: &str = "Hex";

static LAST_MIC: Mutex<Option<String>> = Mutex::new(None);

/// Records the initial microphone at startup without popping a toast, so only
/// subsequent switches trigger a Windows system notification.
pub(crate) fn record_initial_microphone(device_name: &str) {
    let trimmed = device_name.trim();
    if trimmed.is_empty() {
        return;
    }
    let mut guard = LAST_MIC.lock().unwrap_or_else(|error| error.into_inner());
    *guard = Some(trimmed.to_owned());
}

/// Non-blocking: sends a silent native Windows system toast when the active
/// microphone changes to a different device (Bluetooth or wired/built-in).
pub(crate) fn notify_microphone_switch(device_name: &str, is_bluetooth: bool) {
    let trimmed = device_name.trim();
    if trimmed.is_empty() {
        return;
    }
    {
        let mut guard = LAST_MIC.lock().unwrap_or_else(|error| error.into_inner());
        if guard.as_deref() == Some(trimmed) {
            return;
        }
        *guard = Some(trimmed.to_owned());
    }

    let (title, body) = if is_bluetooth {
        (
            "已切换至蓝牙麦克风".to_owned(),
            format!("当前麦克风：{trimmed}（已启用蓝牙防卡顿模式，空闲自动释放）"),
        )
    } else {
        ("已切换麦克风".to_owned(), format!("当前麦克风：{trimmed}"))
    };

    send_notice(Notice { title, body });
}

/// Non-blocking: sends a silent native Windows system toast when auto-learned
/// NetEase hot words have been added to the user's cloud dictionary.
pub(crate) fn notify_hot_words_added(words: &[String]) {
    if words.is_empty() {
        return;
    }
    let joined = words.join("、");
    send_notice(Notice {
        title: "已自动添加热词".to_owned(),
        body: format!("「{joined}」已加入网易云端「自动识别」词典"),
    });
}

struct Notice {
    title: String,
    body: String,
}

fn send_notice(notice: Notice) {
    static WORKER: OnceLock<Option<SyncSender<Notice>>> = OnceLock::new();
    let Some(sender) = WORKER
        .get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<Notice>(8);
            std::thread::Builder::new()
                .name("hex-toast-notify".into())
                .spawn(move || run_worker(rx))
                .ok()?;
            Some(tx)
        })
        .as_ref()
    else {
        return;
    };
    let _ = sender.try_send(notice);
}

fn run_worker(rx: mpsc::Receiver<Notice>) {
    ensure_aumid_registered();

    // SAFETY: initializes COM/WinRT MTA on this dedicated worker thread;
    // paired with `CoUninitialize` before the thread exits.
    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let should_uninit = com_hr.is_ok();

    while let Ok(notice) = rx.recv() {
        let xml = build_toast_xml(&notice.title, &notice.body);
        match dispatch_toast(&xml) {
            Ok(()) => {
                tracing::info!(
                    title = %notice.title,
                    "dispatched Windows system toast notification"
                );
            }
            Err(error) => {
                tracing::warn!(
                    title = %notice.title,
                    error = %error,
                    "failed to dispatch Windows system toast notification"
                );
            }
        }
    }

    if should_uninit {
        // SAFETY: paired with successful `CoInitializeEx` above.
        unsafe { CoUninitialize() };
    }
}

/// Registers an HKCU AppUserModelId so Windows 10/11 accepts WinRT toast
/// notifications from an unpackaged desktop executable and labels them "Hex".
fn ensure_aumid_registered() {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let subkey = format!(r"Software\Classes\AppUserModelId\{APP_USER_MODEL_ID}");
    match hkcu.create_subkey(&subkey) {
        Ok((key, _)) => {
            if let Err(error) = key.set_value("DisplayName", &APP_DISPLAY_NAME) {
                tracing::warn!(error = %error, "failed to set AppUserModelId DisplayName");
            }
            let _ = key.set_value("ShowInSettings", &1_u32);
        }
        Err(error) => {
            tracing::warn!(error = %error, "failed to register AppUserModelId for toast notifications");
        }
    }
}

fn dispatch_toast(xml: &str) -> windows::core::Result<()> {
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(xml))?;
    let toast = ToastNotification::CreateToastNotification(&doc)?;
    let notifier =
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_USER_MODEL_ID))?;
    notifier.Show(&toast)?;
    Ok(())
}

fn build_toast_xml(title: &str, body: &str) -> String {
    let title = xml_escape(title);
    let body = xml_escape(body);
    format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>{title}</text><text>{body}</text></binding></visual><audio silent="true"/></toast>"#
    )
}

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_toast_xml_escapes_special_characters_and_is_silent() {
        let xml = build_toast_xml("Hex <Mic>", "AirPods & \"Pro\" '1'");
        assert!(xml.contains("<text>Hex &lt;Mic&gt;</text>"));
        assert!(xml.contains("<text>AirPods &amp; &quot;Pro&quot; &apos;1&apos;</text>"));
        assert!(xml.contains(r#"<audio silent="true"/>"#));
    }
}
