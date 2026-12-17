//! 协议层：实时票据签名（P0）与 `ws/v1/realtime` 帧编解码（P0）。
//!
//! # 证据来源（Observed）
//!
//! 全部结论来自 1.3.2 前端构建产物
//! `reference/original-app/frontend/assets_index-Cpn7q-wO.js`（该文件含第三方凭据，
//! 已移出仓库、仅本地保留），以及 `bageshuo.exe` 的字符串表：
//!
//! | 结论 | 证据 |
//! |---|---|
//! | `sign = MD5(字典序 k=v 串 + "&key=<secret>")` | 函数 `Yp` |
//! | `pointParam = 排序键名 + "key"` 逗号串 | 函数 `Yp` 返回值第二项 |
//! | KeyId = `typeless_pc_main` | `vr()` 内 `VITE_TYPLESS_SERVER_KEY_ID` |
//! | `mysticTime = Date.now()` | `genParamV3` |
//! | 协议版本 `v = 1` | 常量 `At` |
//! | 音频 16kHz/单声道/PCM16/160ms/5120B | `Nc=16000`、`Lc=160`、`Rn` |
//! | 音频走二进制帧 | `socket.binaryType="arraybuffer"` |
//! | 控制帧 `{v,type,requestId,utteranceId,payload}` | `sendControl({...})` 调用点 |
//! | 事件 `{type,payload}`、事件名全集 | 事件派发 `switch` |
//! | 关闭码 4001/4002/4003 | `en` 常量表 |
//! | 字段名 `keyid/mysticTime/sign/pointParams` | `bageshuo.exe` 字符串表 |
//!
//! # 安全约束
//!
//! 原版把签名 secret 编进前端产物；本重构**不在仓库内保存该值**，
//! 由运行时的 `BAGESHUO_SECRET` 环境变量（或后续用户配置）注入，
//! 见 [`ticket::SignContext::from_env`]。
//!
//! # 待联调确认
//!
//! - 票据请求体形状（前端走 IPC，实际组包在 Rust 侧，未在产物中可见）。
//! - `utterance.start` 之外的 `payload` 细节（`polishOptions` 字段等）。

pub mod ticket;
pub mod ws;
