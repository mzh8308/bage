//! 106 个原 IPC 命令的功能规格清单。纯 Rust 单进程架构中不再需要 IPC，
//! 但保留此注册表作为「功能覆盖清单」——P3 阶段逐项打勾用。
//! 来源：交接包蓝图 §2（Observed，从前端 invoke("...") 提取）。

/// 命令所属功能域。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Domain {
    Recording,
    History,
    Settings,
    Window,
    Diagnostics,
}

/// 一条命令规格。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandSpec {
    pub name: &'static str,
    pub domain: Domain,
}

macro_rules! specs {
    ($domain:expr; $($name:literal),* $(,)?) => {
        &[$(CommandSpec { name: $name, domain: $domain }),*]
    };
}

/// 录音 / 语音会话 / 实时流（31）
pub const RECORDING: &[CommandSpec] = specs![Domain::Recording;
    "append_local_recording", "begin_local_recording", "begin_recording_network_retry",
    "cancel_dictation", "cancel_native_audio_capture", "complete_realtime_dictation",
    "discard_local_recording", "finalize_history_audio", "finish_dictation",
    "get_realtime_ticket", "get_realtime_ticket_signing_context", "get_recorder_mode",
    "list_audio_input_devices", "main_renderer_ready", "notify_input_stopped",
    "prepare_native_audio_capture", "record_realtime_failure", "recorder_ready",
    "recover_local_recording", "set_active_mode", "set_recorder_cursor_passthrough",
    "set_recorder_duration_warning_visible", "set_recorder_shortcut_tip_visible",
    "start_audio_input_preview", "start_native_audio_capture", "stop_audio_input_preview",
    "stop_dictation", "stop_native_audio_capture", "toggle_dictation",
    "update_local_recording", "update_transcript"
];

/// 历史 / 云同步 / 用量 / 词汇（25）
pub const HISTORY: &[CommandSpec] = specs![Domain::History;
    "account", "cleanup_history_audio", "clear_history", "delete_cloud_history_items",
    "delete_history", "delete_history_batch", "export_history_document",
    "get_cloud_history_candidates", "get_cloud_history_snapshot", "get_history_item",
    "get_homepage_activity", "get_local_history_characters", "get_local_history_usage",
    "get_usage_overview", "has_local_history", "history", "home", "list_history",
    "list_history_ids", "list_history_page", "resolve_failed_history_retry",
    "retry_failed_history", "save_history_audio", "save_share_image", "vocabulary"
];

/// 设置 / 账号 / 权限 / 窗口 / 诊断 / 更新 / 退出（50）
pub const CONTROL: &[CommandSpec] = specs![Domain::Settings;
    "acknowledge_app_exit", "begin_api_monitor_observation", "check_for_update",
    "clear_login_state", "close_ask_result", "close_language_picker",
    "get_app_launch_popup", "get_ask_result", "get_channel_diagnostics", "get_login_state",
    "get_permission_state", "get_sentry_user_id", "get_settings", "get_target_languages",
    "get_telemetry_system_info", "handle_diagnostic_logs", "install_update",
    "is_legacy_installation", "mark_app_launch_popup_shown", "open_app_launch_popup_link",
    "open_homepage_activity_link", "open_language_picker", "open_login_window",
    "open_permission_settings", "open_privacy_policy", "open_settings_window",
    "open_terms_of_service", "present_update_notice", "report_api_monitor_observation",
    "report_login_event", "report_permission_required", "request_permission", "restart_app",
    "save_account_avatar", "save_account_nickname", "select_target_language",
    "send_telemetry_event", "set_dictation_context", "set_feature_enabled",
    "set_history_retention", "set_hot_word_toast_visible", "set_hotkey_capture_mode",
    "set_hotkeys", "set_login_state", "set_onboarding_active", "set_settings",
    "submit_feedback", "sync_permission_state", "write_clipboard", "write_diagnostic_log"
];

/// 全部命令列表（31 + 25 + 50 = 106）。
pub fn all() -> Vec<CommandSpec> {
    let mut v = Vec::with_capacity(106);
    v.extend_from_slice(RECORDING);
    v.extend_from_slice(HISTORY);
    v.extend_from_slice(CONTROL);
    v
}

/// 查询某命令是否属于规格清单。
pub fn contains(name: &str) -> bool {
    all().iter().any(|c| c.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_count_is_106() {
        assert_eq!(RECORDING.len(), 31);
        assert_eq!(HISTORY.len(), 25);
        assert_eq!(CONTROL.len(), 50);
        assert_eq!(all().len(), 106);
    }

    #[test]
    fn no_duplicate_names() {
        let names: Vec<&str> = all().iter().map(|c| c.name).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), names.len(), "命令名应唯一");
    }

    #[test]
    fn key_commands_present() {
        assert!(contains("get_realtime_ticket"));
        assert!(contains("toggle_dictation"));
        assert!(contains("list_history"));
        assert!(contains("set_settings"));
        assert!(!contains("not_a_real_command"));
    }
}
