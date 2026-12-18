//! 统一错误类型。全库不使用 `unwrap` / `expect` / `panic!`（测试代码除外），
//! 所有可失败操作都返回 [`Result`]，便于上层防御性处理。

use thiserror::Error;

/// 叭哥说重构骨架的统一错误枚举。
#[derive(Debug, Error)]
pub enum BsError {
    /// 配置目录/文件读写或解析失败。
    #[error("配置错误: {0}")]
    Config(String),

    /// SQLite 存储层错误（由 rusqlite 转换而来）。
    #[error("存储错误: {0}")]
    Store(#[from] rusqlite::Error),

    /// 协议层（票据签名 / WS 帧编解码）错误。
    #[error("协议错误: {0}")]
    Protocol(String),

    /// 登录态缺失或已失效（服务端返回 401 / `AUTH_REQUIRED`）。
    #[error("需要登录: {0}")]
    Auth(String),

    /// 文件系统 IO 错误。
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),

    /// JSON 序列化/反序列化错误。
    #[error("JSON 错误: {0}")]
    Json(#[from] serde_json::Error),

    /// 音频采集/重采样的参数或帧不合法。
    #[error("音频参数错误: {0}")]
    Audio(String),

    /// 平台能力不可用（如无显示服务、无音频设备）。
    #[error("平台不可用: {0}")]
    Unsupported(String),

    /// 输入校验失败（防御性校验：空值、越界、格式错误）。
    #[error("非法输入: {0}")]
    InvalidInput(String),
}

/// 库内统一结果别名。
pub type Result<T> = std::result::Result<T, BsError>;
