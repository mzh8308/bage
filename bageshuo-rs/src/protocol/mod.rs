//! 协议层：实时票据签名（P0）与 `ws/v1/realtime` 帧编解码（P0）。
//!
//! 数据来源：交接包蓝图 §4/§5。签名规范化串与 WS 帧格式在原包中标注为
//! **Inferred / Assumed**——本实现提供结构清晰、可替换的骨架与严格校验，
//! 待拿到合法抓包样本后只需替换 [`ticket::SigningContext::canonical_string`] 与
//! [`ws`] 的帧映射即可，不改动调用方。

pub mod ticket;
pub mod ws;
