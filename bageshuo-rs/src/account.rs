//! 账号登录与凭据管理（Observed，对齐官方 1.3.2 的 `account.rs` / `account_cookies.rs`）。
//!
//! ## 官方登录流程（Observed）
//!
//! 1. 打开内嵌 WebView 窗口（label = `account-login`）加载
//!    [`LOGIN_PAGE_URL`](crate::auth::LOGIN_PAGE_URL)；
//! 2. 用户在窗口内完成扫码 / 密码 / 第三方登录，网易在 `.youdao.com` 下写入
//!    会话 cookie（官方关注 `urs-phone-web`）；
//! 3. 原生侧读取 cookie，调用 [`ACCOUNT_INFO_PATH`] 校验会话并拉取账号资料；
//! 4. 校验通过后把非凭据字段写入 `bageshuo-settings-v2.json` 的 `login` 段，
//!    凭据字段（`pci` / `pc` / `tp` / `accountSessionToken`）一并持久化。
//!
//! ## 本模块的职责
//!
//! 提供与 WebView 无关的**纯协议层**：
//!
//! - [`AccountClient::fetch_account_info`]：带 cookie 调账号信息接口，解析账号资料；
//! - [`AccountClient::poll_login`]：轮询登录是否完成（官方 `waiting for
//!   server-verified login attempt` 阶段）；
//! - [`AccountSession`]：把接口返回的账号资料落盘（保留未知字段与凭据）。
//!
//! WebView 窗口的创建与 cookie 读取由 UI 层（`bageshuo-gpui`）负责，
//! 它把 cookie 交给本模块即可——这样协议逻辑可独立测试，不依赖图形环境。
//!
//! ## 安全性
//!
//! - 凭据只写入用户配置目录，从不进入日志；
//! - [`AccountSession`] 与 [`AccountClient`] 的 `Debug` 实现均遮蔽凭据；
//! - 账号接口**不需要签名**（Observed：无凭据时返回 `NO_LOGIN` / `code=2035`）。

use serde_json::{Map, Value};

use crate::auth::LoginState;
use crate::config::SettingsStore;
use crate::error::{BsError, Result};

/// 账号接口根地址（Observed）。
pub const ACCOUNT_BASE_URL: &str = "https://dict.youdao.com";

/// 账号信息接口（Observed）：校验会话并返回账号资料。
pub const ACCOUNT_INFO_PATH: &str = "/login/acc/query/accountinfo";

/// 登录轮询接口（Observed）：返回 `{"login": bool}`。
pub const POLL_PATH: &str = "/login/acc/poll";

/// 登出接口（Observed）。
pub const LOGOUT_PATH: &str = "/login/acc/se/reset";

/// 账号接口通用查询参数（Observed：`appclientproductDICTdeskdictkeyfrom`）。
pub const PARAM_APP: &str = "client";
pub const PARAM_CLIENT: &str = "pc";
pub const PARAM_PRODUCT: &str = "DICT";
pub const PARAM_KEYFROM: &str = "deskdict";

/// 未登录时账号接口返回的 code（Observed）。
pub const CODE_NO_LOGIN: i64 = 2035;

/// 官方重点关注的会话 cookie 名（Observed）。
pub const SESSION_COOKIE: &str = "urs-phone-web";

/// 账号资料（**非凭据**字段）。
///
/// 凭据（`pci` / `pc` / `tp` / `accountSessionToken`）由 [`AccountSession`]
/// 以原样透传方式保留，不在此结构中建模，避免误打印。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AccountProfile {
    /// 账号标识（手机号 / 邮箱 / 昵称，取决于登录方式）。
    pub account: String,
    /// 用户 ID。
    pub user_id: String,
    /// 昵称。
    pub nickname: String,
    /// 头像 URL。
    pub avatar: String,
}

impl AccountProfile {
    /// 从账号接口响应解析资料。
    ///
    /// 官方响应形态多样（不同登录方式字段位置不同），这里做宽松解析：
    /// 依次尝试顶层、`data`、`user` 三处，取第一个非空值。
    pub fn from_response(value: &Value) -> Self {
        let mut profile = Self::default();
        for container in [
            Some(value),
            value.get("data"),
            value.get("user"),
            value.get("data").and_then(|d| d.get("user")),
        ]
        .into_iter()
        .flatten()
        {
            let obj = container.as_object();
            let Some(obj) = obj else { continue };
            take_str(obj, &mut profile.account, &["account", "userName", "username", "email"]);
            take_str(obj, &mut profile.user_id, &["userId", "userid", "uid", "id"]);
            take_str(obj, &mut profile.nickname, &["nickname", "nickName", "name"]);
            take_str(obj, &mut profile.avatar, &["avatar", "avatarUrl", "photo", "image"]);
        }
        profile
    }

    /// 是否解析出任何有效资料。
    pub fn is_empty(&self) -> bool {
        self.account.trim().is_empty()
            && self.user_id.trim().is_empty()
            && self.nickname.trim().is_empty()
    }
}

fn take_str(obj: &Map<String, Value>, out: &mut String, keys: &[&str]) {
    if !out.trim().is_empty() {
        return;
    }
    for key in keys {
        if let Some(Value::String(s)) = obj.get(*key) {
            if !s.trim().is_empty() {
                *out = s.clone();
                return;
            }
        }
        // 兼容数字型 userId
        if let Some(Value::Number(n)) = obj.get(*key) {
            if *key == "userId" || *key == "userid" || *key == "uid" || *key == "id" {
                *out = n.to_string();
                return;
            }
        }
    }
}

/// 账号接口响应。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AccountInfoResponse {
    /// 业务码；`0` 表示成功，`2035` 表示未登录。
    #[serde(default)]
    pub code: i64,
    /// 提示信息。
    #[serde(default)]
    pub msg: String,
    /// 账号资料（可能缺失）。
    #[serde(default)]
    pub data: Value,
}

impl AccountInfoResponse {
    /// 会话是否有效。
    pub fn is_signed_in(&self) -> bool {
        self.code != CODE_NO_LOGIN && !self.msg.eq_ignore_ascii_case("NO_LOGIN")
    }
}

/// 登录轮询响应。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PollResponse {
    /// 是否已完成登录。
    #[serde(default)]
    pub login: bool,
}

/// 账号接口客户端。
///
/// 所有请求都携带 cookie（由调用方从 WebView 读取后传入），
/// 并带上官方的通用参数 `app` / `client` / `product` / `keyfrom`。
#[derive(Clone)]
pub struct AccountClient {
    http: reqwest::Client,
    base_url: String,
}

impl std::fmt::Debug for AccountClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountClient")
            .field("base_url", &self.base_url)
            .finish()
    }
}

impl AccountClient {
    /// 构造客户端。`base_url` 缺省用官方地址。
    pub fn new(base_url: Option<&str>) -> Result<Self> {
        let base = base_url.unwrap_or(ACCOUNT_BASE_URL).trim_end_matches('/');
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            return Err(BsError::Config("账号接口地址必须是 http/https".into()));
        }
        let http = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|e| BsError::Config(format!("账号 HTTP 客户端初始化失败: {e}")))?;
        Ok(Self {
            http,
            base_url: base.to_string(),
        })
    }

    /// 通用查询串（Observed）。
    fn common_query() -> Vec<(&'static str, &'static str)> {
        vec![
            ("app", PARAM_APP),
            ("client", PARAM_CLIENT),
            ("product", PARAM_PRODUCT),
            ("keyfrom", PARAM_KEYFROM),
        ]
    }

    /// 拉取账号资料。`cookie_header` 为 WebView 中读到的 cookie 头
    /// （形如 `k1=v1; k2=v2`），可为空（此时必然返回未登录）。
    pub async fn fetch_account_info(
        &self,
        cookie_header: Option<&str>,
    ) -> Result<AccountInfoResponse> {
        let url = format!("{}{}", self.base_url, ACCOUNT_INFO_PATH);
        let mut req = self
            .http
            .get(&url)
            .query(&Self::common_query())
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(cookie) = cookie_header.map(str::trim).filter(|c| !c.is_empty()) {
            req = req.header(reqwest::header::COOKIE, cookie);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| BsError::Protocol(format!("账号信息请求失败: {e}")))?;
        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| BsError::Protocol(format!("账号信息响应读取失败: {e}")))?;
        if !status.is_success() {
            return Err(BsError::Protocol(format!(
                "账号信息接口返回 {status}: {}",
                truncate(&body, 200)
            )));
        }
        serde_json::from_str(&body)
            .map_err(|e| BsError::Protocol(format!("账号信息响应解析失败: {e}")))
    }

    /// 轮询登录是否完成（Observed：`/login/acc/poll` 返回 `{"login": bool}`）。
    pub async fn poll_login(&self, cookie_header: Option<&str>) -> Result<bool> {
        let url = format!("{}{}", self.base_url, POLL_PATH);
        let mut req = self
            .http
            .get(&url)
            .query(&Self::common_query())
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(cookie) = cookie_header.map(str::trim).filter(|c| !c.is_empty()) {
            req = req.header(reqwest::header::COOKIE, cookie);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| BsError::Protocol(format!("登录轮询失败: {e}")))?;
        let body = resp
            .text()
            .await
            .map_err(|e| BsError::Protocol(format!("登录轮询响应读取失败: {e}")))?;
        let parsed: PollResponse = serde_json::from_str(&body)
            .map_err(|e| BsError::Protocol(format!("登录轮询响应解析失败: {e}")))?;
        Ok(parsed.login)
    }

    /// 登出（Observed：`/login/acc/se/reset`）。失败不算致命错误。
    pub async fn logout(&self, cookie_header: Option<&str>) -> Result<()> {
        let url = format!("{}{}", self.base_url, LOGOUT_PATH);
        let mut req = self
            .http
            .get(&url)
            .query(&Self::common_query())
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(cookie) = cookie_header.map(str::trim).filter(|c| !c.is_empty()) {
            req = req.header(reqwest::header::COOKIE, cookie);
        }
        req.send()
            .await
            .map_err(|e| BsError::Protocol(format!("登出请求失败: {e}")))?;
        Ok(())
    }
}

/// 会话落盘：把账号资料与凭据写入配置。
///
/// 凭据以**原样透传**方式保存（不解析、不打印），保证与官方配置结构兼容，
/// 重启后可直接复用会话。
#[derive(Clone, Default)]
pub struct AccountSession {
    profile: AccountProfile,
    /// 登录方式（`phone` / `email` / `wechat` 等，Observed 字段 `method`）。
    method: String,
    /// 凭据字段（`pci` / `pc` / `tp`），原样保存。
    credentials: Map<String, Value>,
    /// 顶层 `accountSessionToken`，原样保存。
    session_token: Option<String>,
}

impl std::fmt::Debug for AccountSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountSession")
            .field("profile", &self.profile)
            .field("method", &self.method)
            .field("credential_keys", &self.credentials.keys().collect::<Vec<_>>())
            .field("session_token", &self.session_token.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

impl AccountSession {
    /// 由账号接口响应与会话 cookie 构造。
    ///
    /// `cookie_header` 形如 `urs-phone-web=xxx; P_INFO=yyy`。已知凭据 cookie
    /// 会被写入 `pci` / `pc` / `tp` / `accountSessionToken`（与官方字段同名），
    /// 其余 cookie 保留在会话凭据里以便后续请求复用。
    pub fn from_response(resp: &AccountInfoResponse, cookie_header: Option<&str>) -> Self {
        let profile = AccountProfile::from_response(&resp.data);
        let mut credentials = Map::new();
        let mut session_token = None;
        if let Some(header) = cookie_header {
            for (name, value) in parse_cookie_header(header) {
                match name.as_str() {
                    // 官方 `login` 段的凭据字段（Observed）。
                    "pci" => {
                        credentials.insert("pci".into(), Value::String(value));
                    }
                    "pc" => {
                        credentials.insert("pc".into(), Value::String(value));
                    }
                    "tp" => {
                        credentials.insert("tp".into(), Value::String(value));
                    }
                    "accountSessionToken" => {
                        session_token = Some(value);
                    }
                    _ => {}
                }
            }
            // 官方重点关注的会话 cookie 兜底写入 pci（Observed：rehydrate 策略含 pci）。
            if !credentials.contains_key("pci") {
                if let Some(v) = cookie_value(header, SESSION_COOKIE) {
                    credentials.insert("pci".into(), Value::String(v));
                }
            }
        }
        Self {
            profile,
            method: String::new(),
            credentials,
            session_token,
        }
    }

    pub fn profile(&self) -> &AccountProfile {
        &self.profile
    }

    /// 设置登录方式。
    pub fn with_method(mut self, method: impl Into<String>) -> Self {
        self.method = method.into();
        self
    }

    /// 是否持有任何凭据。
    pub fn has_credentials(&self) -> bool {
        !self.credentials.is_empty() || self.session_token.is_some()
    }

    /// 拼出后续 API 请求要用的 cookie 头。
    pub fn cookie_header(&self) -> Option<String> {
        let mut parts: Vec<String> = self
            .credentials
            .iter()
            .filter_map(|(k, v)| v.as_str().map(|s| format!("{k}={s}")))
            .collect();
        if let Some(token) = &self.session_token {
            parts.push(format!("accountSessionToken={token}"));
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("; "))
        }
    }

    /// 落盘到配置的 `login` 段与 `accountSessionToken`。
    ///
    /// 合并写入：保留配置中已有的其它字段（如 `accountProfiles`），
    /// 只覆盖登录相关键。
    pub fn persist(&self, store: &SettingsStore, now_ms: i64) -> Result<()> {
        let mut root = store.load_raw_json();
        let Some(obj) = root.as_object_mut() else {
            return Err(BsError::Config("配置根节点不是对象".into()));
        };
        let login = obj
            .entry("login")
            .or_insert_with(|| Value::Object(Map::new()));
        if !login.is_object() {
            *login = Value::Object(Map::new());
        }
        let Some(login_obj) = login.as_object_mut() else {
            return Err(BsError::Config("login 节点不是对象".into()));
        };
        login_obj.insert("loggedIn".into(), Value::Bool(true));
        login_obj.insert("method".into(), Value::String(self.method.clone()));
        login_obj.insert("account".into(), Value::String(self.profile.account.clone()));
        login_obj.insert("userId".into(), Value::String(self.profile.user_id.clone()));
        login_obj.insert("nickname".into(), Value::String(self.profile.nickname.clone()));
        login_obj.insert("avatar".into(), Value::String(self.profile.avatar.clone()));
        login_obj.insert("loggedInAt".into(), Value::from(now_ms));
        // 凭据原样写入（不打印）。
        for (key, value) in &self.credentials {
            login_obj.insert(key.clone(), value.clone());
        }
        if let Some(token) = &self.session_token {
            obj.insert("accountSessionToken".into(), Value::String(token.clone()));
        }
        store.save_raw_json(&root)
    }

    /// 转换为 UI 用的登录态视图。
    pub fn to_login_state(&self, now_ms: i64) -> LoginState {
        LoginState {
            logged_in: true,
            method: self.method.clone(),
            account: self.profile.account.clone(),
            user_id: self.profile.user_id.clone(),
            nickname: self.profile.nickname.clone(),
            avatar: self.profile.avatar.clone(),
            logged_in_at: now_ms,
        }
    }
}

/// 解析 `Cookie` 头为 `(name, value)` 列表（忽略属性与空段）。
pub fn parse_cookie_header(header: &str) -> Vec<(String, String)> {
    header
        .split(';')
        .filter_map(|pair| {
            let pair = pair.trim();
            if pair.is_empty() {
                return None;
            }
            let (name, value) = pair.split_once('=')?;
            let name = name.trim();
            if name.is_empty() {
                return None;
            }
            Some((name.to_string(), value.trim().to_string()))
        })
        .collect()
}

/// 取 cookie 头中指定名字的值。
pub fn cookie_value(header: &str, name: &str) -> Option<String> {
    parse_cookie_header(header)
        .into_iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v)
        .filter(|v| !v.is_empty())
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
    fn common_query_matches_official_params() {
        let q = AccountClient::common_query();
        assert!(q.contains(&("app", "client")));
        assert!(q.contains(&("client", "pc")));
        assert!(q.contains(&("product", "DICT")));
        assert!(q.contains(&("keyfrom", "deskdict")));
    }

    #[test]
    fn rejects_bad_base_url() {
        assert!(AccountClient::new(Some("ftp://x")).is_err());
        assert!(AccountClient::new(Some("not a url")).is_err());
        assert!(AccountClient::new(None).is_ok());
    }

    #[test]
    fn no_login_response_is_detected() {
        let resp: AccountInfoResponse =
            serde_json::from_str(r#"{"msg":"NO_LOGIN","code":2035}"#).expect("parse");
        assert!(!resp.is_signed_in());

        let ok: AccountInfoResponse =
            serde_json::from_str(r#"{"code":0,"data":{"account":"a"}}"#).expect("parse");
        assert!(ok.is_signed_in());
    }

    #[test]
    fn profile_parses_flat_and_nested_shapes() {
        let flat = serde_json::json!({"account":"13800000000","userId":"u1","nickname":"小明","avatar":"http://a"});
        let p = AccountProfile::from_response(&flat);
        assert_eq!(p.account, "13800000000");
        assert_eq!(p.user_id, "u1");
        assert_eq!(p.nickname, "小明");
        assert_eq!(p.avatar, "http://a");

        let nested = serde_json::json!({"data":{"user":{"userName":"u@x.com","userid":12345,"nickName":"小红"}}});
        let p2 = AccountProfile::from_response(&nested);
        assert_eq!(p2.account, "u@x.com");
        assert_eq!(p2.user_id, "12345");
        assert_eq!(p2.nickname, "小红");

        let empty = serde_json::json!({"code":2035});
        assert!(AccountProfile::from_response(&empty).is_empty());
    }

    #[test]
    fn cookie_header_parsing() {
        let parsed = parse_cookie_header("a=1; b=2;  c=3 ;");
        assert_eq!(
            parsed,
            vec![
                ("a".to_string(), "1".to_string()),
                ("b".to_string(), "2".to_string()),
                ("c".to_string(), "3".to_string())
            ]
        );
        assert_eq!(cookie_value("a=1; b=2", "b").as_deref(), Some("2"));
        assert!(cookie_value("a=1", "zz").is_none());
        assert!(parse_cookie_header("novalue").is_empty());
        assert!(parse_cookie_header("=v").is_empty());
    }

    #[test]
    fn session_extracts_credentials_and_redacts_debug() {
        let resp: AccountInfoResponse = serde_json::from_str(
            r#"{"code":0,"data":{"account":"13800000000","userId":"u1","nickname":"小明"}}"#,
        )
        .expect("parse");
        let session = AccountSession::from_response(
            &resp,
            Some("urs-phone-web=SECRET_A; pc=SECRET_B; tp=SECRET_C; other=x"),
        )
        .with_method("phone");

        assert!(session.has_credentials());
        assert_eq!(session.profile().nickname, "小明");
        let dbg = format!("{session:?}");
        assert!(!dbg.contains("SECRET_A"));
        assert!(!dbg.contains("SECRET_B"));
        assert!(dbg.contains("<redacted>") || dbg.contains("credential_keys"));

        let cookie = session.cookie_header().expect("cookie");
        assert!(cookie.contains("pc=SECRET_B"));
        assert!(cookie.contains("tp=SECRET_C"));
    }

    #[test]
    fn session_persist_writes_login_and_preserves_other_keys() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = SettingsStore::with_dir(dir.path());
        std::fs::write(
            store.settings_path(),
            r#"{"settings":{"keepHistory":true},"accountProfiles":{"x":1}}"#,
        )
        .expect("seed");

        let resp: AccountInfoResponse =
            serde_json::from_str(r#"{"code":0,"data":{"account":"138","userId":"u9","nickname":"小明"}}"#)
                .expect("parse");
        let session = AccountSession::from_response(&resp, Some("pci=TOKEN_PCI"))
            .with_method("phone");
        session.persist(&store, 1_700_000_000_000).expect("persist");

        let root = store.load_raw_json();
        assert_eq!(root["login"]["loggedIn"], true);
        assert_eq!(root["login"]["method"], "phone");
        assert_eq!(root["login"]["account"], "138");
        assert_eq!(root["login"]["nickname"], "小明");
        assert_eq!(root["login"]["pci"], "TOKEN_PCI");
        assert_eq!(root["login"]["loggedInAt"], 1_700_000_000_000_i64);
        // 其它键保留
        assert_eq!(root["settings"]["keepHistory"], true);
        assert_eq!(root["accountProfiles"]["x"], 1);

        // 落盘后可被 auth::LoginState 读到
        let state = LoginState::load(&store);
        assert!(state.is_logged_in());
        assert_eq!(state.display_name(), "小明");
    }

    #[test]
    fn session_without_cookie_has_no_credentials() {
        let resp: AccountInfoResponse =
            serde_json::from_str(r#"{"code":0,"data":{"account":"a"}}"#).expect("parse");
        let session = AccountSession::from_response(&resp, None);
        assert!(!session.has_credentials());
        assert!(session.cookie_header().is_none());
    }

    #[test]
    fn session_token_is_persisted_at_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = SettingsStore::with_dir(dir.path());
        let resp: AccountInfoResponse =
            serde_json::from_str(r#"{"code":0,"data":{"account":"a"}}"#).expect("parse");
        let session = AccountSession::from_response(&resp, Some("accountSessionToken=TOK"));
        session.persist(&store, 1).expect("persist");
        let root = store.load_raw_json();
        assert_eq!(root["accountSessionToken"], "TOK");
    }

    #[test]
    fn truncate_keeps_short_text() {
        assert_eq!(truncate("abc", 10), "abc");
        assert_eq!(truncate("abcdef", 3), "abc…");
    }
}
