//! `get_realtime_ticket` 签名（**Observed**，从 1.3.2 前端产物与二进制反汇编双重确认）。
//!
//! 证据来源：
//! - `reference/original-app/frontend/assets_index-Cpn7q-wO.js`（1.3.2 前端产物）
//! - 官方 1.3.2 `bageshuo.exe` 反汇编：`sign` / `pointParam` / `key` 三段常量拼接
//!
//! - `Yp(o, r)`：把参数对象里的空字符串值删除 → 键名 `Object.keys().sort()` 排序 →
//!   剔除 `undefined` → 追加键名 `key` 并把值设为 secret →
//!   拼接 `k=v&k=v&...&key=<secret>` → **MD5 取小写 hex 作为 sign**；
//!   返回值的第二项 `pointParam` 是「排序后的键名 + key」的逗号串。
//! - `vr(...)`：`keyid` 取 `VITE_TYPLESS_SERVER_KEY_ID`（PC 端为 `typeless_pc_main`），
//!   `mysticTime` 取 `Date.now()`（毫秒时间戳）。
//! - `get_realtime_ticket_signing_context` 命令把上述上下文交给前端；
//!   二进制字符串表可见 `keyid` / `mysticTime` / `sign` / `pointParams` 字段名。
//!
//! ## 凭据策略
//!
//! 与官方 1.3.2 保持一致：KeyId 与 secret **内置于程序**（官方同样把
//! `VITE_TYPLESS_SERVER_SECRET_KEY` 编进前端产物），因此安装即用、无需额外配置。
//! 运行时仍可用环境变量 [`ENV_KEY_ID`] / [`ENV_SECRET`] 覆盖（便于切测试环境
//! 或自建服务端），未设置时使用内置值。
//!
//! 安全性：`SignContext` 的 `Debug` 实现遮蔽 secret，避免误打印泄露。

use std::collections::BTreeMap;

use md5::{Digest, Md5};

use crate::error::{BsError, Result};

/// 鉴权字段名（Observed，二进制字符串表佐证）。
pub const FIELD_KEY_ID: &str = "keyid";
pub const FIELD_MYSTIC_TIME: &str = "mysticTime";
pub const FIELD_SIGN: &str = "sign";
pub const FIELD_POINT_PARAM: &str = "pointParam";

/// PC 端默认 KeyId（Observed，官方 1.3.2 `VITE_TYPLESS_SERVER_KEY_ID`）。
pub const DEFAULT_KEY_ID: &str = "typeless_pc_main";

/// PC 端默认签名 secret（Observed，官方 1.3.2 `VITE_TYPLESS_SERVER_SECRET_KEY`）。
///
/// 与官方行为一致：内置于程序，开箱即用。可被 [`ENV_SECRET`] 覆盖。
pub const DEFAULT_SECRET: &str = "xmSIEdTVvDTxMA6ei3GDn73yinz6THQE";

/// 环境变量名：签名 KeyId 与 secret 覆盖入口（未设置时使用内置值）。
pub const ENV_KEY_ID: &str = "BAGESHUO_KEY_ID";
pub const ENV_SECRET: &str = "BAGESHUO_SECRET";

/// 签名上下文。secret 只在内存中存在，`Debug` 输出被遮蔽。
pub struct SignContext {
    key_id: String,
    secret: String,
}

/// 一次签名的输出：`sign` 与 `pointParam`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignOutput {
    /// MD5(排序后的 `k=v&...&key=<secret>`) 小写 hex。
    pub sign: String,
    /// 参与签名的键名（字典序）+ `key`，以逗号连接。
    pub point_param: String,
}

impl SignContext {
    /// 构造上下文。`key_id` 与 `secret` 均不能为空。
    pub fn new(key_id: impl Into<String>, secret: impl Into<String>) -> Result<Self> {
        let key_id = key_id.into();
        let secret = secret.into();
        if key_id.trim().is_empty() {
            return Err(BsError::Protocol(format!("{} 不能为空", FIELD_KEY_ID)));
        }
        if secret.trim().is_empty() {
            return Err(BsError::Protocol("签名 secret 不能为空".into()));
        }
        Ok(Self { key_id, secret })
    }

    /// 从环境变量读取 KeyId 与 secret；未设置时回落到内置的官方 1.3.2 取值。
    ///
    /// 环境变量用于覆盖（切测试环境 / 自建服务端），正常使用时无需设置。
    pub fn from_env() -> Result<Self> {
        let key_id = std::env::var(ENV_KEY_ID)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_KEY_ID.to_string());
        let secret = std::env::var(ENV_SECRET)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_SECRET.to_string());
        Self::new(key_id, secret)
    }

    /// 使用内置的官方 1.3.2 凭据构造（不读环境变量）。
    pub fn builtin() -> Result<Self> {
        Self::new(DEFAULT_KEY_ID, DEFAULT_SECRET)
    }

    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    /// 按 Observed 算法计算 `sign` 与 `pointParam`。
    ///
    /// 空字符串值会被剔除（与原版 `n[d]==="" && delete n[d]` 一致），
    /// 键名按字典序排序（`BTreeMap` 迭代序即字典序）。
    pub fn sign(&self, params: &BTreeMap<String, String>) -> Result<SignOutput> {
        let keys: Vec<&str> = params
            .iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(key, _)| key.as_str())
            .collect();

        let mut canonical = String::new();
        for key in &keys {
            let value = params.get(*key).map(String::as_str).unwrap_or_default();
            canonical.push_str(key);
            canonical.push('=');
            canonical.push_str(value);
            canonical.push('&');
        }
        canonical.push_str("key=");
        canonical.push_str(&self.secret);

        let mut hasher = Md5::new();
        hasher.update(canonical.as_bytes());
        let sign = hex::encode(hasher.finalize());

        let mut names: Vec<&str> = keys;
        names.push("key");
        Ok(SignOutput {
            sign,
            point_param: names.join(","),
        })
    }

    /// 生成票据请求需要的字段集合（键值 + sign + pointParam）。
    pub fn sign_params(
        &self,
        params: &BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>> {
        let output = self.sign(params)?;
        let mut out = params.clone();
        out.insert(FIELD_SIGN.into(), output.sign);
        out.insert(FIELD_POINT_PARAM.into(), output.point_param);
        Ok(out)
    }
}

/// 参与签名的固定参数（Observed：`wx(...)` 的默认字段）。
///
/// 官方前端 `wx` 的默认值为 `client="web"` / `vendor="web"` / `screen=1` /
/// `model=1` / `imei=1` / `network="wifi"` / `yduuid="abcdefg"`；但 PC 端实际
/// 由 Rust 侧 `get_realtime_ticket_signing_context` 覆盖为 Windows 取值
/// （Observed：二进制字符串表含 `windows`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestMeta {
    pub product: String,
    pub app_version: String,
    pub client: String,
    pub mid: String,
    pub vendor: String,
    pub screen: String,
    pub model: String,
    pub imei: String,
    pub network: String,
    pub keyfrom: String,
    pub yduuid: String,
    /// AB 实验分组（Observed：官方 `vr()` 以 `{...r, abtest: o.abtest}` 传入）。
    /// 通常为空字符串，空值会在签名时被剔除。
    pub abtest: String,
}

impl RequestMeta {
    /// 官方 1.3.2 的 PC 端取值（Observed）。
    ///
    /// `app_version` 对齐官方 1.3.2；`mid` 由调用方覆盖（官方传系统版本标识）。
    pub fn pc_default() -> Self {
        Self {
            product: "bageshuo".into(),
            app_version: "1.3.2".into(),
            client: "pc".into(),
            mid: String::new(),
            vendor: "windows".into(),
            screen: "1".into(),
            model: "1".into(),
            imei: "1".into(),
            network: "wifi".into(),
            keyfrom: "bageshuo".into(),
            yduuid: "abcdefg".into(),
            abtest: String::new(),
        }
    }
}

/// 票据请求：键值表 + sign + pointParam。
///
/// 请求体的最终形状未在 bundle 中确认（前端通过 IPC `get_realtime_ticket` 触发，
/// 由 Rust 侧组包），此处以参数表序列化为 JSON 提交，待端到端联调校验。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketRequest {
    pub params: BTreeMap<String, String>,
}

impl TicketRequest {
    /// 用 `mystic_time_ms` 组装并签名。空值参数会被签名逻辑剔除。
    pub fn build(ctx: &SignContext, meta: &RequestMeta, mystic_time_ms: i64) -> Result<Self> {
        if mystic_time_ms <= 0 {
            return Err(BsError::Protocol(format!(
                "{} 必须为正毫秒时间戳",
                FIELD_MYSTIC_TIME
            )));
        }
        let mut params = BTreeMap::new();
        params.insert("product".into(), meta.product.clone());
        params.insert("appVersion".into(), meta.app_version.clone());
        params.insert("client".into(), meta.client.clone());
        params.insert("mid".into(), meta.mid.clone());
        params.insert("vendor".into(), meta.vendor.clone());
        params.insert("screen".into(), meta.screen.clone());
        params.insert("model".into(), meta.model.clone());
        params.insert("imei".into(), meta.imei.clone());
        params.insert("network".into(), meta.network.clone());
        params.insert("keyfrom".into(), meta.keyfrom.clone());
        params.insert("yduuid".into(), meta.yduuid.clone());
        params.insert("abtest".into(), meta.abtest.clone());
        params.insert(FIELD_KEY_ID.into(), ctx.key_id().to_string());
        params.insert(FIELD_MYSTIC_TIME.into(), mystic_time_ms.to_string());

        let signed = ctx.sign_params(&params)?;
        Ok(Self { params: signed })
    }
}

/// 票据响应（Observed 字段集；未知字段忽略、缺失字段取默认值）。
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketResponse {
    #[serde(default)]
    pub websocket_url: String,
    #[serde(default)]
    pub ticket: String,
    /// 原版按字符串处理（`Ac(n.ticketExpiresAt, ...)`）。
    #[serde(default)]
    pub ticket_expires_at: String,
    #[serde(default)]
    pub protocol_version: u32,
    #[serde(default)]
    pub connection_policy: ConnectionPolicy,
    #[serde(default)]
    pub audio_policy: AudioPolicy,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub capabilities: Capabilities,
}

#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionPolicy {
    #[serde(default)]
    pub heartbeat_interval_ms: u64,
    #[serde(default)]
    pub heartbeat_timeout_ms: u64,
    #[serde(default)]
    pub idle_timeout_ms: u64,
    #[serde(default)]
    pub max_lifetime_ms: u64,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioPolicy {
    #[serde(default = "default_encoding")]
    pub encoding: String,
    #[serde(default = "default_sample_rate")]
    pub sample_rate_hz: u32,
    #[serde(default = "default_channels")]
    pub channels: u8,
    #[serde(default)]
    pub recommended_frame_duration_ms: u32,
    #[serde(default)]
    pub max_audio_frame_bytes: u32,
    #[serde(default)]
    pub max_audio_lead_ms: u32,
    #[serde(default)]
    pub max_recording_duration_ms: u64,
    #[serde(default)]
    pub max_audio_bytes: u64,
}

impl Default for AudioPolicy {
    fn default() -> Self {
        Self {
            encoding: default_encoding(),
            sample_rate_hz: default_sample_rate(),
            channels: default_channels(),
            recommended_frame_duration_ms: 0,
            max_audio_frame_bytes: 0,
            max_audio_lead_ms: 0,
            max_recording_duration_ms: 0,
            max_audio_bytes: 0,
        }
    }
}

fn default_encoding() -> String {
    "PCM_S16LE".to_string()
}

fn default_sample_rate() -> u32 {
    16_000
}

fn default_channels() -> u8 {
    1
}

#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    #[serde(default)]
    pub max_recording_duration_ms: u64,
    #[serde(default)]
    pub max_audio_bytes: u64,
    #[serde(default)]
    pub max_active_recordings: u32,
    #[serde(default)]
    pub max_in_flight_generations: u32,
}

#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    #[serde(default)]
    pub generation_streaming: bool,
    #[serde(default)]
    pub segment_resume_v1: bool,
}

// 自定义 Debug：遮蔽 secret，防止误打印泄露凭据。
impl std::fmt::Debug for SignContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignContext")
            .field("key_id", &self.key_id)
            .field("secret", &"<redacted>")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_ID: &str = "typeless_pc_main";
    const SECRET: &str = "test-only-secret-not-a-real-key";

    fn params(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn reject_empty_inputs() {
        assert!(SignContext::new("", SECRET).is_err());
        assert!(SignContext::new(KEY_ID, "").is_err());
        assert!(SignContext::new(KEY_ID, "   ").is_err());
    }

    #[test]
    fn sign_matches_md5_of_canonical_string() {
        let ctx = SignContext::new(KEY_ID, SECRET).expect("ctx");
        let p = params(&[("b", "2"), ("a", "1")]);
        let out = ctx.sign(&p).expect("sign");
        // 规范化串：a=1&b=2&key=<secret>
        let canonical = format!("a=1&b=2&key={}", SECRET);
        let mut hasher = Md5::new();
        hasher.update(canonical.as_bytes());
        assert_eq!(out.sign, hex::encode(hasher.finalize()));
        assert_eq!(out.sign.len(), 32, "MD5 hex 应为 32 字符");
        assert_eq!(out.point_param, "a,b,key");
    }

    #[test]
    fn empty_values_are_dropped() {
        let ctx = SignContext::new(KEY_ID, SECRET).expect("ctx");
        let with_empty = params(&[("a", "1"), ("b", "")]);
        let without = params(&[("a", "1")]);
        assert_eq!(
            ctx.sign(&with_empty).expect("sign"),
            ctx.sign(&without).expect("sign")
        );
        assert_eq!(ctx.sign(&with_empty).expect("sign").point_param, "a,key");
    }

    #[test]
    fn different_secret_changes_signature() {
        let p = params(&[("a", "1")]);
        let a = SignContext::new(KEY_ID, "secret-a")
            .expect("a")
            .sign(&p)
            .expect("sign a");
        let b = SignContext::new(KEY_ID, "secret-b")
            .expect("b")
            .sign(&p)
            .expect("sign b");
        assert_ne!(a.sign, b.sign);
    }

    #[test]
    fn sign_is_deterministic() {
        let ctx = SignContext::new(KEY_ID, SECRET).expect("ctx");
        let p = params(&[("a", "1")]);
        assert_eq!(ctx.sign(&p).expect("x").sign, ctx.sign(&p).expect("y").sign);
    }

    #[test]
    fn debug_hides_secret() {
        let ctx = SignContext::new(KEY_ID, SECRET).expect("ctx");
        let dbg = format!("{:?}", ctx);
        assert!(!dbg.contains(SECRET));
        assert!(dbg.contains("<redacted>"));
    }

    #[test]
    fn from_env_falls_back_to_builtin_credentials() {
        // 未设置环境变量时使用内置的官方 1.3.2 凭据，保证开箱即用。
        if std::env::var(ENV_SECRET).is_err() {
            let ctx = SignContext::from_env().expect("builtin credentials");
            assert_eq!(ctx.key_id(), DEFAULT_KEY_ID);
        }
    }

    #[test]
    fn builtin_credentials_are_usable() {
        let ctx = SignContext::builtin().expect("builtin");
        assert_eq!(ctx.key_id(), DEFAULT_KEY_ID);
        // 签名可正常产出，证明内置凭据可用。
        let p = params(&[("a", "1")]);
        assert_eq!(ctx.sign(&p).expect("sign").sign.len(), 32);
    }

    #[test]
    fn env_overrides_builtin_secret() {
        // 环境变量存在时应覆盖内置值（用于切测试环境）。
        if let Ok(secret) = std::env::var(ENV_SECRET) {
            if !secret.trim().is_empty() {
                let ctx = SignContext::from_env().expect("env override");
                let p = params(&[("a", "1")]);
                let builtin = SignContext::builtin().expect("builtin").sign(&p).expect("s");
                if secret.trim() != DEFAULT_SECRET {
                    assert_ne!(ctx.sign(&p).expect("s").sign, builtin.sign);
                }
            }
        }
    }

    #[test]
    fn pc_default_matches_official_values() {
        let meta = RequestMeta::pc_default();
        assert_eq!(meta.product, "bageshuo");
        assert_eq!(meta.app_version, "1.3.2");
        assert_eq!(meta.client, "pc");
        assert_eq!(meta.vendor, "windows");
        assert_eq!(meta.keyfrom, "bageshuo");
        assert_eq!(meta.yduuid, "abcdefg");
        assert_eq!(meta.network, "wifi");
        // abtest 默认为空，签名时会被剔除。
        assert!(meta.abtest.is_empty());
    }

    #[test]
    fn ticket_request_contains_sign_fields() {
        let ctx = SignContext::new(KEY_ID, SECRET).expect("ctx");
        let meta = RequestMeta::pc_default();
        let req = TicketRequest::build(&ctx, &meta, 1_700_000_000_000).expect("build");
        assert_eq!(
            req.params.get(FIELD_KEY_ID).map(String::as_str),
            Some(KEY_ID)
        );
        assert_eq!(
            req.params.get(FIELD_MYSTIC_TIME).map(String::as_str),
            Some("1700000000000")
        );
        assert_eq!(req.params.get(FIELD_SIGN).map(|s| s.len()), Some(32));
        assert!(req.params.contains_key(FIELD_POINT_PARAM));
        assert!(TicketRequest::build(&ctx, &meta, 0).is_err());
    }

    #[test]
    fn ticket_request_requests_sign_not_signed_twice() {
        let ctx = SignContext::new(KEY_ID, SECRET).expect("ctx");
        let meta = RequestMeta::pc_default();
        let req = TicketRequest::build(&ctx, &meta, 1_700_000_000_000).expect("build");
        // sign 不应进入 pointParam（自己签自己会导致校验失败）
        let point = req.params.get(FIELD_POINT_PARAM).expect("point");
        assert!(!point.split(',').any(|k| k == FIELD_SIGN));
        assert!(!point.split(',').any(|k| k == FIELD_POINT_PARAM));
    }

    #[test]
    fn parse_ticket_response_full() {
        let raw = r#"{
            "websocketUrl": "wss://example/ws/v1/realtime",
            "ticket": "t-123",
            "ticketExpiresAt": "2026-12-17T10:00:00Z",
            "protocolVersion": 1,
            "connectionPolicy": {"heartbeatIntervalMs": 15000, "heartbeatTimeoutMs": 5000,
                                 "idleTimeoutMs": 60000, "maxLifetimeMs": 900000},
            "audioPolicy": {"encoding": "PCM_S16LE", "sampleRateHz": 16000, "channels": 1,
                            "recommendedFrameDurationMs": 160, "maxAudioFrameBytes": 5120,
                            "maxAudioLeadMs": 3000},
            "limits": {"maxRecordingDurationMs": 120000, "maxAudioBytes": 3840000,
                       "maxActiveRecordings": 1, "maxInFlightGenerations": 3},
            "capabilities": {"generationStreaming": true, "segmentResumeV1": false},
            "unknownField": {"ignored": true}
        }"#;
        let r: TicketResponse = serde_json::from_str(raw).expect("parse");
        assert_eq!(r.ticket, "t-123");
        assert_eq!(r.websocket_url, "wss://example/ws/v1/realtime");
        assert_eq!(r.connection_policy.heartbeat_interval_ms, 15000);
        assert_eq!(r.audio_policy.recommended_frame_duration_ms, 160);
        assert_eq!(r.limits.max_in_flight_generations, 3);
        assert!(r.capabilities.generation_streaming);
        assert!(!r.capabilities.segment_resume_v1);
    }

    #[test]
    fn parse_ticket_response_minimal_uses_defaults() {
        let r: TicketResponse = serde_json::from_str("{}").expect("parse");
        assert!(r.ticket.is_empty());
        assert_eq!(r.audio_policy.encoding, "PCM_S16LE");
        assert_eq!(r.audio_policy.sample_rate_hz, 16_000);
        assert_eq!(r.audio_policy.channels, 1);
        assert!(!r.capabilities.segment_resume_v1);
    }
}
