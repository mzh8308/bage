//! API 客户端：实时票据与常用只读接口（**Observed**，1.3.2 实测）。
//!
//! - 端点根：`https://dict-typeless.youdao.com`
//! - 签名参数以 **query string** 提交：`product=typeless` / `client=windows` /
//!   `keyfrom=typeless.1.3.2.windows` / `keyid=typeless_pc_main` / `mysticTime` /
//!   `sign` / `pointParam` 等（见 [`crate::protocol::ticket`]）
//! - 登录态通过 **Cookie** 鉴权（`DICT_SESS` / `DICT_UT` / `DICT_LOGIN` 等，
//!   由登录页或账号会话提供）；未登录调票据接口返回 `401 AUTH_REQUIRED`
//! - 票据接口：`POST /api/v1/realtime/tickets?{signed}`，
//!   请求体固定为 `{"protocolVersion":1}`（`Content-Type: application/json`）
//! - 其它只读接口：`GET` + 同样的签名 query

use url::Url;

use crate::error::{BsError, Result};
use crate::protocol::ticket::{
    parse_envelope, ApiErrorData, RequestMeta, SignContext, TicketRequest, TicketResponse,
};

/// 生产环境 API 根地址（Observed）。
pub const DEFAULT_BASE_URL: &str = "https://dict-typeless.youdao.com";
/// 票据接口路径（Observed）。
pub const TICKET_PATH: &str = "/api/v1/realtime/tickets";
/// 服务端配置接口（Observed）。
pub const CONFIG_PATH: &str = "/api/v1/config";
/// 翻译目标语言列表（Observed）。
pub const TARGET_LANGUAGES_PATH: &str = "/api/v1/translation/target-languages";
/// 周额度使用情况（Observed）。
pub const USAGE_WEEKLY_PATH: &str = "/api/v1/usage/weekly";
/// 使用情况总览（Observed）。
pub const USAGE_OVERVIEW_PATH: &str = "/api/v1/usage/overview";
/// 账户服务范围 / 云端历史开关等配置（Observed）。
pub const PERSONALIZATION_PATH: &str = "/api/v1/personalization";
/// 热词列表（Observed）。
pub const HOT_WORDS_PATH: &str = "/api/v1/hot-words";
/// 批量/指定来源创建热词接口（Observed：支持 `addSource: "MANUAL" | "AUTO"`）。
pub const MULTI_HOT_WORDS_PATH: &str = "/api/v1/multi-hot-words";
/// 改字纠错上报接口前缀（Observed：`/api/v1/personalization/generations/{id}/correction`）。
pub const GENERATION_CORRECTION_PREFIX: &str = "/api/v1/personalization/generations";
/// 纠错热词建议处理接口前缀（Observed：`/api/v1/personalization/corrections/{id}/suggestion-action`）。
pub const CORRECTION_SUGGESTION_ACTION_PREFIX: &str = "/api/v1/personalization/corrections";
/// 登录用户标识头（Observed；部分模块会附带，网关主要按 Cookie 鉴权）。
pub const HEADER_USER: &str = "X-Typeless-User";

/// 环境变量：API 根地址。
pub const ENV_BASE_URL: &str = "BAGESHUO_BASE_URL";
/// 环境变量：登录 token。
pub const ENV_TOKEN: &str = "BAGESHUO_TOKEN";
/// 环境变量：Cookie 头覆盖（调试/自动化测试用）。
pub const ENV_COOKIE: &str = "BAGESHUO_COOKIE";

/// 翻译目标语言条目（`/api/v1/translation/target-languages` 返回 `data.value[]`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetLanguage {
    pub code: String,
    pub label: String,
    pub native_label: String,
}

impl TargetLanguage {
    /// 用于下拉菜单展示：`中文 (简体中文)`；两标签相同时只显示一个。
    pub fn display_name(&self) -> String {
        if self.native_label.is_empty() || self.native_label == self.label {
            if self.label.is_empty() {
                self.code.clone()
            } else {
                self.label.clone()
            }
        } else if self.label.is_empty() {
            self.native_label.clone()
        } else {
            format!("{} ({})", self.native_label, self.label)
        }
    }
}

/// 解析 `/api/v1/translation/target-languages` 响应（`data.value` 数组或裸数组）。
pub fn parse_target_languages(value: &serde_json::Value) -> Vec<TargetLanguage> {
    let items = value
        .get("value")
        .and_then(|v| v.as_array())
        .or_else(|| value.as_array());
    let Some(items) = items else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let code = item
            .get("code")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or_default();
        if code.is_empty() {
            continue;
        }
        let label = item
            .get("label")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or_default();
        let native_label = item
            .get("nativeLabel")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or_default();
        out.push(TargetLanguage {
            code: code.to_string(),
            label: label.to_string(),
            native_label: native_label.to_string(),
        });
    }
    out
}

/// 票据 / 业务接口客户端。
#[derive(Clone)]
pub struct ApiClient {
    http: reqwest::Client,
    base_url: String,
    token: Option<String>,
    cookie_header: Option<String>,
}

impl std::fmt::Debug for ApiClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiClient")
            .field("base_url", &self.base_url)
            .field("token", &self.token.as_ref().map(|_| "***"))
            .field("cookie", &self.cookie_header.as_ref().map(|_| "***"))
            .finish()
    }
}

impl ApiClient {
    /// 校验并规范化根地址（去掉结尾 `/`）。
    pub fn new(base_url: impl Into<String>, token: Option<String>) -> Result<Self> {
        Self::with_auth(base_url, token, None)
    }

    /// 带登录 Cookie 头构造客户端。
    pub fn with_auth(
        base_url: impl Into<String>,
        token: Option<String>,
        cookie_header: Option<String>,
    ) -> Result<Self> {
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
        let cookie_header = cookie_header
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty());
        let http = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| BsError::Config(format!("HTTP 客户端初始化失败: {}", e)))?;
        Ok(Self {
            http,
            base_url: base,
            token,
            cookie_header,
        })
    }

    /// 从 `BAGESHUO_BASE_URL` / `BAGESHUO_TOKEN` / `BAGESHUO_COOKIE` 构造。
    pub fn from_env() -> Result<Self> {
        let base = std::env::var(ENV_BASE_URL).unwrap_or_else(|_| DEFAULT_BASE_URL.to_string());
        let token = std::env::var(ENV_TOKEN).ok();
        let cookie = std::env::var(ENV_COOKIE).ok();
        Self::with_auth(base, token, cookie)
    }

    /// 替换登录 Cookie 头（登录/退出后刷新客户端用）。
    pub fn with_cookie_header(mut self, cookie_header: Option<String>) -> Self {
        self.cookie_header = cookie_header
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty());
        self
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn has_token(&self) -> bool {
        self.token.is_some()
    }

    pub fn has_cookie(&self) -> bool {
        self.cookie_header.is_some()
    }

    fn apply_auth(&self, mut builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(token) = &self.token {
            builder = builder.header(HEADER_USER, token);
        }
        if let Some(cookie) = &self.cookie_header {
            builder = builder.header(reqwest::header::COOKIE, cookie);
        }
        builder
    }

    /// 申请实时票据。
    ///
    /// `now_ms` 由调用方提供，便于测试与时间校准。
    pub async fn fetch_ticket(
        &self,
        ctx: &SignContext,
        meta: &RequestMeta,
        now_ms: i64,
    ) -> Result<TicketResponse> {
        let request = TicketRequest::build(ctx, meta, now_ms)?;
        let url = format!("{}{}", self.base_url, TICKET_PATH);
        let builder = self
            .http
            .post(&url)
            .query(&request.params)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(TicketRequest::body());
        let body = self.send(self.apply_auth(builder), "票据接口").await?;
        parse_envelope(&body)
    }

    /// 带签名 query 的 GET 请求，返回 `data` 字段反序列化结果。
    pub async fn signed_get<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        ctx: &SignContext,
        meta: &RequestMeta,
        now_ms: i64,
    ) -> Result<T> {
        self.signed_get_with_query(path, ctx, meta, now_ms, &[])
            .await
    }

    /// 带签名与额外业务 query 参数的 GET 请求，所有参数均纳入 MD5 签名。
    pub async fn signed_get_with_query<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        ctx: &SignContext,
        meta: &RequestMeta,
        now_ms: i64,
        extra: &[(&str, &str)],
    ) -> Result<T> {
        let request = TicketRequest::build_with_extra(ctx, meta, now_ms, extra)?;
        let url = format!("{}{}", self.base_url, path);
        let builder = self
            .http
            .get(&url)
            .query(&request.params)
            .header(reqwest::header::ACCEPT, "application/json");
        let body = self.send(self.apply_auth(builder), "接口").await?;
        parse_envelope(&body)
    }

    /// 拉取服务端润色配置：`{"polish":{"smartPolishEnabled":..,"removeTrailingPeriod":..}}`。
    pub async fn fetch_config(
        &self,
        ctx: &SignContext,
        meta: &RequestMeta,
        now_ms: i64,
    ) -> Result<serde_json::Value> {
        self.signed_get(CONFIG_PATH, ctx, meta, now_ms).await
    }

    /// 拉取翻译目标语言列表。
    pub async fn fetch_target_languages(
        &self,
        ctx: &SignContext,
        meta: &RequestMeta,
        now_ms: i64,
    ) -> Result<serde_json::Value> {
        self.signed_get(TARGET_LANGUAGES_PATH, ctx, meta, now_ms)
            .await
    }

    /// 拉取本周额度使用情况。
    pub async fn fetch_weekly_usage(
        &self,
        ctx: &SignContext,
        meta: &RequestMeta,
        now_ms: i64,
    ) -> Result<serde_json::Value> {
        self.signed_get(USAGE_WEEKLY_PATH, ctx, meta, now_ms).await
    }

    /// 拉取使用情况总览（包含本周字数、累计字数、平均速度、打卡天数与每日热力图）。
    pub async fn fetch_usage_overview(
        &self,
        ctx: &SignContext,
        meta: &RequestMeta,
        now_ms: i64,
        from_date: &str,
        to_date: &str,
    ) -> Result<serde_json::Value> {
        self.signed_get_with_query(
            USAGE_OVERVIEW_PATH,
            ctx,
            meta,
            now_ms,
            &[("from", from_date), ("to", to_date)],
        )
        .await
    }

    /// 拉取云端热词列表（手动添加 + 自动识别）。
    pub async fn fetch_hot_words(
        &self,
        ctx: &SignContext,
        meta: &RequestMeta,
        now_ms: i64,
    ) -> Result<serde_json::Value> {
        self.signed_get_with_query(
            HOT_WORDS_PATH,
            ctx,
            meta,
            now_ms,
            &[("page", "0"), ("limit", "200")],
        )
        .await
    }

    /// 添加一个手动热词（`addSource: MANUAL`）。请求体 `{"word": "..."}`。
    pub async fn add_hot_word(
        &self,
        ctx: &SignContext,
        meta: &RequestMeta,
        now_ms: i64,
        word: &str,
    ) -> Result<serde_json::Value> {
        let request = TicketRequest::build(ctx, meta, now_ms)?;
        let url = format!("{}{}", self.base_url, HOT_WORDS_PATH);
        let builder = self
            .http
            .post(&url)
            .query(&request.params)
            .header(reqwest::header::ACCEPT, "application/json")
            .json(&serde_json::json!({ "word": word }));
        let body = self.send(self.apply_auth(builder), "热词接口").await?;
        parse_envelope(&body)
    }

    /// 按来源批量创建热词：`POST /api/v1/multi-hot-words`，请求体为 JSON 数组
    /// `[{"word": "...", "addSource": "AUTO" | "MANUAL"}]`（对齐官方 `create_hot_words`）。
    pub async fn create_hot_words(
        &self,
        ctx: &SignContext,
        meta: &RequestMeta,
        now_ms: i64,
        words: &[String],
        add_source: &str,
    ) -> Result<serde_json::Value> {
        let request = TicketRequest::build(ctx, meta, now_ms)?;
        let url = format!("{}{}", self.base_url, MULTI_HOT_WORDS_PATH);
        let items: Vec<serde_json::Value> = words
            .iter()
            .map(|word| {
                serde_json::json!({
                    "word": word,
                    "addSource": add_source,
                })
            })
            .collect();
        let builder = self
            .http
            .post(&url)
            .query(&request.params)
            .header(reqwest::header::ACCEPT, "application/json")
            .json(&items);
        let body = self.send(self.apply_auth(builder), "热词接口").await?;
        parse_envelope(&body)
    }

    /// 给一个手动热词改名：`POST /api/v1/hot-words/{id}/update`，请求体 `{"word": "..."}`。
    pub async fn update_hot_word(
        &self,
        ctx: &SignContext,
        meta: &RequestMeta,
        now_ms: i64,
        id: &str,
        word: &str,
    ) -> Result<serde_json::Value> {
        check_hot_word_id(id)?;
        let request = TicketRequest::build(ctx, meta, now_ms)?;
        let url = format!("{}{}/{}/update", self.base_url, HOT_WORDS_PATH, id);
        let builder = self
            .http
            .post(&url)
            .query(&request.params)
            .header(reqwest::header::ACCEPT, "application/json")
            .json(&serde_json::json!({ "word": word }));
        let body = self.send(self.apply_auth(builder), "热词接口").await?;
        parse_envelope(&body)
    }

    /// 删除一个手动热词：`POST /api/v1/hot-words/{id}/delete`。
    pub async fn delete_hot_word(
        &self,
        ctx: &SignContext,
        meta: &RequestMeta,
        now_ms: i64,
        id: &str,
    ) -> Result<serde_json::Value> {
        check_hot_word_id(id)?;
        let request = TicketRequest::build(ctx, meta, now_ms)?;
        let url = format!("{}{}/{}/delete", self.base_url, HOT_WORDS_PATH, id);
        let builder = self
            .http
            .post(&url)
            .query(&request.params)
            .header(reqwest::header::ACCEPT, "application/json");
        let body = self.send(self.apply_auth(builder), "热词接口").await?;
        parse_envelope(&body)
    }

    /// 上报用户在粘贴后的手动改字纠错，供网易云端抽取并推送 `hot-word.suggestions`：
    /// `POST /api/v1/personalization/generations/{generation_id}/correction`。
    #[allow(clippy::too_many_arguments)]
    pub async fn submit_generation_correction(
        &self,
        ctx: &SignContext,
        meta: &RequestMeta,
        now_ms: i64,
        generation_id: &str,
        operation_type: &str,
        original_text: &str,
        edited_text: &str,
        edit_finished_at_ms: i64,
    ) -> Result<serde_json::Value> {
        check_hot_word_id(generation_id)?;
        let request = TicketRequest::build(ctx, meta, now_ms)?;
        let url = format!(
            "{}{}/{}/correction",
            self.base_url, GENERATION_CORRECTION_PREFIX, generation_id
        );
        let builder = self
            .http
            .post(&url)
            .query(&request.params)
            .header(reqwest::header::ACCEPT, "application/json")
            .json(&serde_json::json!({
                "generationId": generation_id,
                "operationType": operation_type,
                "originalText": original_text,
                "editedText": edited_text,
                "editFinishedAt": edit_finished_at_ms,
            }));
        let body = self.send(self.apply_auth(builder), "纠错学习接口").await?;
        parse_envelope(&body)
    }

    /// 处理服务端通过 `hot-word.suggestions` 推送的纠错热词建议（采纳后写入云端「自动识别」词库）：
    /// `POST /api/v1/personalization/corrections/{correction_id}/suggestion-action`。
    /// `action` 为 `"ACCEPTED"` 或 `"REJECTED"`，`words` 为本次处理的候选词列表。
    pub async fn submit_suggestion_action(
        &self,
        ctx: &SignContext,
        meta: &RequestMeta,
        now_ms: i64,
        correction_id: &str,
        action: &str,
        words: &[String],
    ) -> Result<serde_json::Value> {
        check_hot_word_id(correction_id)?;
        let request = TicketRequest::build(ctx, meta, now_ms)?;
        let url = format!(
            "{}{}/{}/suggestion-action",
            self.base_url, CORRECTION_SUGGESTION_ACTION_PREFIX, correction_id
        );
        let builder = self
            .http
            .post(&url)
            .query(&request.params)
            .header(reqwest::header::ACCEPT, "application/json")
            .json(&serde_json::json!({
                "action": action,
                "words": words,
            }));
        let body = self.send(self.apply_auth(builder), "热词建议接口").await?;
        parse_envelope(&body)
    }

    async fn send(&self, builder: reqwest::RequestBuilder, what: &str) -> Result<String> {
        let response = builder
            .send()
            .await
            .map_err(|e| BsError::Protocol(format!("{}请求失败: {}", what, e)))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|e| BsError::Protocol(format!("{}响应读取失败: {}", what, e)))?;
        if !status.is_success() {
            // 优先解析网关错误体，给出 errorCode 与可读提示。
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) {
                let msg = value
                    .get("msg")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let err = value
                    .get("data")
                    .map(ApiErrorData::from_value)
                    .unwrap_or_default();
                let detail = if err.error_code.is_empty() {
                    format!("{} {}", status, msg)
                } else {
                    format!("{} {}/{}", msg, err.error_code, status)
                };
                if err.error_code == "AUTH_REQUIRED" || status == reqwest::StatusCode::UNAUTHORIZED
                {
                    return Err(BsError::Auth(format!("{}（请先登录有道账号）", detail)));
                }
                return Err(BsError::Protocol(detail));
            }
            return Err(BsError::Protocol(format!(
                "{}返回 {}: {}",
                what,
                status,
                truncate(&body, 300)
            )));
        }
        Ok(body)
    }
}

/// 热词 id 只允许字母、数字和连字符，免得拼进 URL 路径时被注入。
fn check_hot_word_id(id: &str) -> Result<()> {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(BsError::InvalidInput(format!("热词 id 非法: {id}")));
    }
    Ok(())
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
        assert!(!client.has_cookie());
    }

    #[test]
    fn rejects_bad_url() {
        assert!(ApiClient::new("not a url", None).is_err());
        assert!(ApiClient::new("ftp://example.com", None).is_err());
    }

    #[test]
    fn blank_token_and_cookie_are_none() {
        let client =
            ApiClient::with_auth("https://example.com", Some("   ".into()), Some("  ".into()))
                .expect("client");
        assert!(!client.has_token());
        assert!(!client.has_cookie());
    }

    #[test]
    fn cookie_header_is_applied() {
        let client = ApiClient::with_auth("https://example.com", None, Some("DICT_SESS=x".into()))
            .expect("client");
        assert!(client.has_cookie());
        let replaced = client.with_cookie_header(Some("DICT_SESS=y".into()));
        assert!(replaced.has_cookie());
        let cleared = replaced.with_cookie_header(None);
        assert!(!cleared.has_cookie());
    }

    #[test]
    fn truncate_keeps_short_text() {
        assert_eq!(truncate("abc", 10), "abc");
        assert_eq!(truncate("abcdef", 3), "abc…");
    }

    #[test]
    fn parses_target_languages_envelope() {
        let data = serde_json::json!({
            "value": [
                {"code": "zh-CHS", "label": "中文", "nativeLabel": "简体中文"},
                {"code": "en", "label": "英文", "nativeLabel": "English"},
                {"code": "", "label": "空"}
            ]
        });
        let langs = parse_target_languages(&data);
        assert_eq!(langs.len(), 2);
        assert_eq!(langs[0].code, "zh-CHS");
        assert_eq!(langs[0].display_name(), "简体中文 (中文)");
        assert_eq!(langs[1].code, "en");
        assert_eq!(langs[1].display_name(), "English (英文)");
    }

    #[test]
    fn debug_redacts_token_and_cookie() {
        let client = ApiClient::with_auth(
            "https://example.com",
            Some("secret-token".into()),
            Some("DICT_SESS=secret-cookie".into()),
        )
        .expect("client");
        let debug = format!("{:?}", client);
        assert!(!debug.contains("secret-token"));
        assert!(!debug.contains("secret-cookie"));
        assert!(debug.contains("***"));
    }
}
