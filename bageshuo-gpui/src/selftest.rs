//! 命令行自测入口：不创建窗口、不使用麦克风，直接用 PCM 文件跑一遍真实听写链路。
//!
//! 用法：
//! ```text
//! bageshuo.exe --selftest-dictation <pcm16k-mono-s16le.raw> [--selftest-out result.json]
//!              [--selftest-mode dictate|translate] [--selftest-target en]
//! ```
//! 也可用环境变量 `BAGESHUO_SELFTEST_PCM` / `BAGESHUO_SELFTEST_OUT` 触发。
//! 登录态读取顺序：`BAGESHUO_COOKIE` 环境变量 → 配置 `login.cookies`。
//! 结果以 JSON 写入 `--selftest-out`（缺省为系统临时目录 `bageshuo-selftest.json`）。

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use bageshuo_rs::account::AccountSession;
use bageshuo_rs::api::client::{ApiClient, DEFAULT_BASE_URL, ENV_BASE_URL, ENV_COOKIE};
use bageshuo_rs::config::SettingsStore;
use bageshuo_rs::pipeline::{run_dictation, PipelineConfig, PipelineUpdate};
use bageshuo_rs::protocol::ticket::{RequestMeta, SignContext};
use bageshuo_rs::protocol::ws::Operation;
use bageshuo_rs::BsError;
use serde_json::{json, Value};

/// 如果命令行/环境变量要求自测，执行并返回进程退出码；否则返回 `None` 正常启动界面。
pub fn maybe_run() -> Option<i32> {
    let mut pcm: Option<String> = std::env::var("BAGESHUO_SELFTEST_PCM")
        .ok()
        .filter(|v| !v.trim().is_empty());
    let mut out: Option<String> = std::env::var("BAGESHUO_SELFTEST_OUT")
        .ok()
        .filter(|v| !v.trim().is_empty());
    let mut mode = std::env::var("BAGESHUO_SELFTEST_MODE").unwrap_or_else(|_| "dictate".into());
    let mut target: Option<String> = std::env::var("BAGESHUO_SELFTEST_TARGET")
        .ok()
        .filter(|v| !v.trim().is_empty());

    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--selftest-dictation" => {
                i += 1;
                pcm = args.get(i).cloned();
            }
            "--selftest-out" => {
                i += 1;
                out = args.get(i).cloned();
            }
            "--selftest-mode" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    mode = v.clone();
                }
            }
            "--selftest-target" => {
                i += 1;
                target = args.get(i).cloned();
            }
            _ => {}
        }
        i += 1;
    }
    let pcm = pcm?;

    let report = match run(&pcm, &mode, target.as_deref()) {
        Ok(data) => json!({ "ok": true, "data": data }),
        Err(err) => json!({ "ok": false, "error": err.to_string() }),
    };
    let pretty = serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".into());
    let path = out.unwrap_or_else(|| {
        std::env::temp_dir()
            .join("bageshuo-selftest.json")
            .to_string_lossy()
            .into_owned()
    });
    let _ = std::fs::write(&path, format!("{pretty}\n"));
    eprintln!("{pretty}");
    let ok = report["ok"].as_bool().unwrap_or(false);
    Some(if ok { 0 } else { 1 })
}

fn run(pcm: &str, mode: &str, target: Option<&str>) -> bageshuo_rs::Result<Value> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| BsError::Config(format!("tokio 运行时创建失败: {e}")))?;
    rt.block_on(async move {
        let fallback_dir = std::env::temp_dir().join("bageshuo-selftest");
        let store = SettingsStore::with_default_dir()
            .unwrap_or_else(|_| SettingsStore::with_dir(fallback_dir));
        let settings = store.load().map(|s| s.sanitized()).unwrap_or_default();
        let base = std::env::var(ENV_BASE_URL)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        let cookie = std::env::var(ENV_COOKIE)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| AccountSession::load_cookies(&store));
        let client = ApiClient::with_auth(base, None, cookie)?;
        let ctx = SignContext::from_env()?;
        let (os_version, screen) = crate::runtime::detect_platform();
        let meta = RequestMeta::windows(
            &crate::runtime::device_imei(&settings.device_id),
            &os_version,
            &screen,
        );

        let operation = if mode == "translate" {
            Operation::Translate
        } else {
            Operation::Polish
        };
        let target_language = if operation == Operation::Translate {
            Some(
                target
                    .map(str::to_string)
                    .unwrap_or_else(|| settings.settings.target_language.clone()),
            )
        } else {
            None
        };
        let config = PipelineConfig {
            operation,
            target_language,
            auto_paste: false,
            keep_history: false,
            remove_trailing_period: false,
            smart_polish: true,
            whisper_mode: false,
            selected_text: None,
            account: "selftest".into(),
            mode_label: mode.to_string(),
            max_duration: Duration::from_secs(60),
            finalize_timeout: Duration::from_secs(12),
            device_name: None,
            target_window: None,
            pcm_file: Some(std::path::PathBuf::from(pcm)),
        };

        let mut updates: Vec<String> = Vec::new();
        let outcome = run_dictation(
            &client,
            &ctx,
            &meta,
            &config,
            None,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
            |update| {
                let label = match update {
                    PipelineUpdate::Capturing { device, .. } => format!("capturing:{device}"),
                    PipelineUpdate::AudioLevel { .. } => String::new(),
                    PipelineUpdate::Connected => "connected".into(),
                    PipelineUpdate::Started { request_id } => format!("started:{request_id}"),
                    PipelineUpdate::Partial { text } => format!("partial:{text}"),
                    PipelineUpdate::Final { text } => format!("final:{text}"),
                    PipelineUpdate::Generated { text } => format!("generated:{text}"),
                    PipelineUpdate::Finalizing => "finalizing".into(),
                    PipelineUpdate::Pasted => "pasted".into(),
                    PipelineUpdate::HistorySaved { .. } => String::new(),
                };
                if !label.is_empty() {
                    updates.push(label);
                }
            },
        )
        .await?;

        Ok(json!({
            "transcript": outcome.transcript,
            "generated": outcome.generated,
            "output": outcome.output,
            "durationMs": outcome.duration_ms,
            "updates": updates,
        }))
    })
}
