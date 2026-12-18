//! # bageshuo-rs
//!
//! 网易叭哥说桌面端的纯 Rust 重构骨架。本 crate 提供平台无关的**核心层**：
//!
//! - [`config`]：读写 `bageshuo-settings-v2.json`（32 项设置，serde 容错默认值）
//! - [`store`]：`rusqlite` 读写 `history` / `cloud_history_state`（沿用原 schema）
//! - [`history`]：把历史行解析成 UI 需要的「原文 / 译文」模型
//! - [`usage`]：使用情况统计（字符数、时长、速度、打卡热力图）
//! - [`protocol`]：`get_realtime_ticket` HMAC-SHA256 签名骨架 + `ws/v1/realtime` 帧编解码
//! - [`ipc`]：106 个原 IPC 命令的注册表（作为功能规格清单）
//! - [`app`]：应用状态机（Ask / Dictation / Translate）
//! - [`audio`]：采集参数与 48k→16k 重采样的平台无关实现
//!
//! 设计原则：**防御性编程**——生产代码路径不 panic，全部返回 [`error::Result`]；
//! 所有外部输入（文件、网络、音频帧、配置）都经过校验；凭据永不写入代码或日志。

pub mod account;
pub mod api;
pub mod app;
#[cfg(feature = "capture")]
pub mod audio;
pub mod auth;
#[cfg(feature = "clipboard")]
pub mod clipboard;
pub mod config;
pub mod error;
pub mod history;
pub mod hotkey;
pub mod ipc;
#[cfg(all(feature = "capture", feature = "clipboard"))]
pub mod pipeline;
pub mod protocol;
pub mod realtime;
pub mod store;
pub mod usage;

pub use error::{BsError, Result};

// 配置模块按需公开具体类型，避免暴露内部实现细节。
pub use config::{Settings, SettingsStore, SettingsV2};
