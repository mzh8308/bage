//! 取票请求里要带的设备与平台信息，取值与 GPUI 版、官方 1.3.2 对齐。

/// 由持久化设备 ID 派生 16 位十六进制设备标识（官方 `imei` 形如 `5d41d9c2ca51d193`）。
pub fn device_imei(device_id: &str) -> String {
    let mut out = String::with_capacity(16);
    let clean: Vec<char> = device_id
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if clean.len() >= 16 {
        out.extend(clean.iter().take(16));
    } else {
        // 非十六进制或过短时用稳定哈希补齐，保证每次启动一致。
        let mut h: u64 = 0xcbf29ce484222325;
        for b in device_id.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        out = format!("{h:016x}");
    }
    out
}

/// 检测系统版本号（`mid`）与屏幕尺寸（`screen`: `宽x高`）。
pub fn detect_platform() -> (String, String) {
    let os_version = std::env::var("BAGESHUO_OS_VERSION")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "10.0.19045".to_string());
    let screen = detect_screen();
    (os_version, screen)
}

#[cfg(windows)]
fn detect_screen() -> String {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    if w > 0 && h > 0 {
        format!("{w}x{h}")
    } else {
        "1920x1080".to_string()
    }
}

#[cfg(not(windows))]
fn detect_screen() -> String {
    "1920x1080".to_string()
}

#[cfg(test)]
mod tests {
    use super::device_imei;

    #[test]
    fn hex_device_id_keeps_its_first_16_digits() {
        assert_eq!(device_imei("5D41D9C2CA51D193-abcdef"), "5d41d9c2ca51d193");
    }

    #[test]
    fn other_device_ids_hash_to_a_stable_16_hex_id() {
        let first = device_imei("6f1c2b3e-4d5a-4b6c-8d7e-9f0a1b2c3d4e");
        let again = device_imei("6f1c2b3e-4d5a-4b6c-8d7e-9f0a1b2c3d4e");
        assert_eq!(first, again);
        assert_eq!(first.len(), 16);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(first, device_imei("another device"));
    }
}
