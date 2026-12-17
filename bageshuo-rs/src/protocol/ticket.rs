//! `get_realtime_ticket` 的 HMAC-SHA256 签名骨架（蓝图标注：Inferred）。
//!
//! 事实（Observed，来自蓝图）：
//! - 二进制含 `get_realtime_ticket_signing_context`、`VITE_TYPLESS_SERVER_KEY_ID`、
//!   `VITE_TYPLESS_SERVER_SECRET_KEY` 与 `hmac`/`sha2` crate。
//! - 票据端点：`POST /api/v1/realtime/tickets`；KeyId 推断为 `typeless_pc_main`。
//!
//! 推断（Inferred，待抓包还原）：
//! - 签名为 `HMAC-SHA256(secret, canonical_string)`，base64/hex 编码。
//! - 规范化串由 method + path + timestamp + nonce + body-hash 组成。
//!
//! 安全：本模块**不含任何真实密钥**。secret 由调用方在运行时从自有配置注入，
//! 且 `SigningContext` 的 `Debug` 实现主动遮蔽 secret，杜绝日志泄露。

use hmac::{Hmac, Mac};
use sha2::Sha256;
use uuid::Uuid;

use crate::error::{BsError, Result};

type HmacSha256 = Hmac<Sha256>;

/// 一次签名所需的上下文。secret 通过 `new` 注入，绝不硬编码。
pub struct SigningContext {
    key_id: String,
    secret: Vec<u8>,
    timestamp_ms: i64,
    nonce: String,
}

impl SigningContext {
    /// 构造上下文。校验：key_id 非空、secret 非空、时间戳合理。
    pub fn new(key_id: &str, secret: &[u8]) -> Result<Self> {
        if key_id.trim().is_empty() {
            return Err(BsError::Protocol("key_id 不能为空".into()));
        }
        if secret.is_empty() {
            return Err(BsError::Protocol("secret 不能为空".into()));
        }
        Ok(Self {
            key_id: key_id.to_string(),
            secret: secret.to_vec(),
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
            nonce: Uuid::new_v4().to_string(),
        })
    }

    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    pub fn timestamp_ms(&self) -> i64 {
        self.timestamp_ms
    }

    pub fn nonce(&self) -> &str {
        &self.nonce
    }

    /// 生成待签名的规范化串（Inferred 实现，可按抓包结果单点替换）。
    ///
    /// 形状：`method\npath\ntimestamp\nnonce\nbody_sha256_hex`
    pub fn canonical_string(&self, method: &str, path: &str, body: &[u8]) -> String {
        use sha2::Digest;
        let body_hash = hex::encode(Sha256::digest(body));
        format!(
            "{}\n{}\n{}\n{}\n{}",
            method.to_ascii_uppercase(),
            path,
            self.timestamp_ms,
            self.nonce,
            body_hash
        )
    }

    /// 计算 HMAC-SHA256，返回小写 hex。任何内部错误都转为 `BsError`。
    pub fn sign_hex(&self, method: &str, path: &str, body: &[u8]) -> Result<String> {
        let canonical = self.canonical_string(method, path, body);
        let mut mac = HmacSha256::new_from_slice(&self.secret)
            .map_err(|_| BsError::Protocol("HMAC 初始化失败".into()))?;
        mac.update(canonical.as_bytes());
        Ok(hex::encode(mac.finalize().into_bytes()))
    }

    /// 计算 HMAC-SHA256，返回标准 base64。
    pub fn sign_base64(&self, method: &str, path: &str, body: &[u8]) -> Result<String> {
        let canonical = self.canonical_string(method, path, body);
        let mut mac = HmacSha256::new_from_slice(&self.secret)
            .map_err(|_| BsError::Protocol("HMAC 初始化失败".into()))?;
        mac.update(canonical.as_bytes());
        Ok(base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            mac.finalize().into_bytes(),
        ))
    }

    /// 生成票据请求所需的匿名 header 集合（不含 secret）。
    pub fn auth_headers(&self, method: &str, path: &str, body: &[u8]) -> Result<AuthHeaders> {
        Ok(AuthHeaders {
            key_id: self.key_id.clone(),
            timestamp: self.timestamp_ms.to_string(),
            nonce: self.nonce.clone(),
            signature: self.sign_hex(method, path, body)?,
        })
    }
}

/// 出站鉴权头（值均为非敏感派生量；signature 为 HMAC 结果，可直接发送）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthHeaders {
    pub key_id: String,
    pub timestamp: String,
    pub nonce: String,
    pub signature: String,
}

/// 常量时间比较签名，防时序侧信道。
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// 票据响应体（只建模需要的字段，未知字段忽略）。
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketResponse {
    #[serde(default)]
    pub ticket: String,
    #[serde(default)]
    pub expires_in: i64,
}

// 自定义 Debug：遮蔽 secret，防止误打印泄露凭据。
impl std::fmt::Debug for SigningContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SigningContext")
            .field("key_id", &self.key_id)
            .field("timestamp_ms", &self.timestamp_ms)
            .field("nonce", &self.nonce)
            .field("secret", &"<redacted>")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_ID: &str = "typeless_pc_main";
    const SECRET: &[u8] = b"test-only-secret-not-a-real-key";

    #[test]
    fn reject_empty_inputs() {
        assert!(SigningContext::new("", SECRET).is_err());
        assert!(SigningContext::new(KEY_ID, b"").is_err());
    }

    #[test]
    fn signature_is_deterministic_for_same_context() {
        let ctx = SigningContext::new(KEY_ID, SECRET).expect("ctx");
        let a = ctx.sign_hex("POST", "/api/v1/realtime/tickets", b"{}").expect("sign");
        let b = ctx.sign_hex("POST", "/api/v1/realtime/tickets", b"{}").expect("sign");
        assert_eq!(a, b);
        assert_eq!(a.len(), 64, "HMAC-SHA256 hex 应为 64 字符");
    }

    #[test]
    fn different_body_changes_signature() {
        let ctx = SigningContext::new(KEY_ID, SECRET).expect("ctx");
        let a = ctx.sign_hex("POST", "/p", b"{}").expect("sign");
        let b = ctx.sign_hex("POST", "/p", b"{\"x\":1}").expect("sign");
        assert_ne!(a, b);
    }

    #[test]
    fn canonical_string_shape() {
        let ctx = SigningContext::new(KEY_ID, SECRET).expect("ctx");
        let cs = ctx.canonical_string("post", "/p", b"hello");
        let parts: Vec<&str> = cs.split('\n').collect();
        assert_eq!(parts.len(), 5);
        assert_eq!(parts[0], "POST");
        assert_eq!(parts[1], "/p");
        assert_eq!(parts[4], hex::encode(Sha256::digest(b"hello")));
    }

    #[test]
    fn auth_headers_no_secret_leak() {
        let ctx = SigningContext::new(KEY_ID, SECRET).expect("ctx");
        let headers = ctx.auth_headers("POST", "/p", b"{}").expect("headers");
        assert_eq!(headers.key_id, KEY_ID);
        assert!(!headers.signature.is_empty());
        let dbg = format!("{:?}", ctx);
        assert!(!dbg.contains("test-only-secret"));
        assert!(dbg.contains("<redacted>"));
    }

    #[test]
    fn constant_time_eq_correct() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }

    #[test]
    fn parse_ticket_response() {
        let r: TicketResponse = serde_json::from_str(
            r#"{"ticket":"t-123","expiresIn":300,"unknown":true}"#,
        ).expect("parse");
        assert_eq!(r.ticket, "t-123");
        assert_eq!(r.expires_in, 300);
    }

    use sha2::Digest;
}
