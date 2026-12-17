//! API 客户端：实时票据接口（P0 签名 + P1 调用）。
//!
//! - 端点：`{base}/api/v1/realtime/tickets`（Observed）
//! - 请求携带签名参数（`keyid` / `mysticTime` / `sign` / `pointParam`，见 [`SignContext`]）
//! - 若提供登录 token，则附带 `X-Typeless-User` 头（Observed）
//!
//! 待联调确认：票据请求体是否为参数 JSON（原版由 Rust 侧组包，前端不可见）。

use url::Url;

use crate::error::{BsError, Result};
use crate::protocol::ticket::{RequestMeta, SignContext, TicketRequest, TicketResponse};

/// 生产环境 API 根地址（Observed）。
pub const DEFAULT_BASE_URL: &str = "https://dict-typeless.youdao.com";
/// 票据接口路径（Observed）。
pub const TICKET_PATH: &str = "/api/v1/realtime/tickets";
/// 登录用户标识头（Observed）。
pub const HEADER_USER: &str = "X-Typeless-User";

/// 环境变量：API 根地址。
pub const ENV_BASE_URL: &str = "BAGESHUO_BASE_URL";
/// 环境变量：登录 token。
pub const ENV_TOKEN: &str = "BAGESHUO_TOKEN";

/// 票据接口客户端。
#[derive(Clone)]
pub struct ApiClient {
    http: reqwest::Client,
    base_url: String,
    token: Option<String>,
}

impl std::fmt::Debug for ApiClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiClient")
            .field("base_url", &self.base_url)
            .field("token", &self.token.as_ref().map(|_| "***"))
            .finish()
    }
}

impl ApiClient {
    /// 校验并规范化根地址（去掉结尾 `/`）。
    pub fn new(base_url: impl Into<String>, token: Option<String>) -> Result<Self> {
        let mut base = base_url.into();
        while base.ends_with('/') {
            base.pop();
        }
        let parsed =
            Url::parse(&base).map_err(|e| BsError::Config(format!("API 根地址非法: {}", e)))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(BsError::Config("API 根地址必须是 http/https".into()));
        }
        let token = token
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        let http = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| BsError::Config(format!("HTTP 客户端初始化失败: {}", e)))?;
        Ok(Self {
            http,
            base_url: base,
            token,
        })
    }

    /// 从 `BAGESHUO_BASE_URL` / `BAGESHUO_TOKEN` 构造；地址缺省用生产环境。
    pub fn from_env() -> Result<Self> {
        let base = std::env::var(ENV_BASE_URL).unwrap_or_else(|_| DEFAULT_BASE_URL.to_string());
        let token = std::env::var(ENV_TOKEN).ok();
        Self::new(base, token)
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn has_token(&self) -> bool {
        self.token.is_some()
    }

    /// 申请实时票据。`now_ms` 由调用方提供，便于测试与时间校准。
    ///
    /// 签名参数以 **query string** 提交（Observed：服务端按 query 校验签名，
    /// 提交为 JSON body 会被判 `SIGNATURE_INVALID`）。
    pub async fn fetch_ticket(
        &self,
        ctx: &SignContext,
        meta: &RequestMeta,
        now_ms: i64,
    ) -> Result<TicketResponse> {
        let request = TicketRequest::build(ctx, meta, now_ms)?;
        let url = format!("{}{}", self.base_url, TICKET_PATH);
        let mut builder = self.http.post(&url).query(&request.params);
        if let Some(token) = &self.token {
            builder = builder.header(HEADER_USER, token);
        }
        let response = builder
            .send()
            .await
            .map_err(|e| BsError::Protocol(format!("票据请求失败: {}", e)))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|e| BsError::Protocol(format!("票据响应读取失败: {}", e)))?;
        if !status.is_success() {
            return Err(BsError::Protocol(format!(
                "票据接口返回 {}: {}",
                status,
                truncate(&body, 300)
            )));
        }
        serde_json::from_str(&body)
            .map_err(|e| BsError::Protocol(format!("票据响应解析失败: {}", e)))
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    text.chars().take(max).collect::<String>() + "…"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_trailing_slashes() {
        let client = ApiClient::new("https://example.com///", None).expect("client");
        assert_eq!(client.base_url(), "https://example.com");
        assert!(!client.has_token());
    }

    #[test]
    fn rejects_bad_url() {
        assert!(ApiClient::new("not a url", None).is_err());
        assert!(ApiClient::new("ftp://example.com", None).is_err());
    }

    #[test]
    fn blank_token_is_none() {
        let client = ApiClient::new("https://example.com", Some("   ".into())).expect("client");
        assert!(!client.has_token());
    }

    #[test]
    fn truncate_keeps_short_text() {
        assert_eq!(truncate("abc", 10), "abc");
        assert_eq!(truncate("abcdef", 3), "abc…");
    }

    #[test]
    fn debug_redacts_token() {
        let client =
            ApiClient::new("https://example.com", Some("secret-token".into())).expect("client");
        let debug = format!("{:?}", client);
        assert!(!debug.contains("secret-token"));
        assert!(debug.contains("***"));
    }
}
