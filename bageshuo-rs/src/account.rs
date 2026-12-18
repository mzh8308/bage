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

/// 会话准备接口：返回 `{pci, pc}`（Observed，登录页 `/rp`）。
pub const RP_PATH: &str = "/login/acc/rp";
/// 会话建立接口：带 `cf=7&pci=...` 返回 `DICT-PC` token 并 `Set-Cookie`
/// `DICT_SESS` / `DICT_LOGIN` / `DICT_UT`（Observed，登录页 `/login`）。
pub const LOGIN_PATH: &str = "/login/acc/login";
/// 登录页使用的客户端类型（Observed：`client=windows`）。
pub const LOGIN_CLIENT: &str = "windows";
/// 登录页使用的应用版本（Observed：`appVer=1.3.2`）。
pub const LOGIN_APP_VERSION: &str = "1.3.2";
/// 手机号登录的 `tp`（Observed：邮箱登录用 `urscookie`，手机号用 `urs-phone-web`）。
pub const TP_PHONE: &str = "urs-phone-web";
/// 邮箱登录的 `tp`（Observed）。
pub const TP_EMAIL: &str = "urscookie";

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
            // 账号接口把手机号放在 `data.third_part_info[].username`（Observed）。
            if let Some(Value::Array(items)) = obj.get("third_part_info") {
                if let Some(Value::String(name)) = items
                    .iter()
                    .filter_map(|item| item.get("username"))
                    .find(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()))
                {
                    if profile.account.trim().is_empty() {
                        profile.account = name.clone();
                    }
                }
            }
            take_str(
                obj,
                &mut profile.account,
                &["account", "userName", "username", "email"],
            );
            take_str(
                obj,
                &mut profile.user_id,
                &["userId", "userid", "uid", "id"],
            );
            take_str(
                obj,
                &mut profile.nickname,
                &["nickname", "nickName", "name"],
            );
            take_str(
                obj,
                &mut profile.avatar,
                &["avatar", "avatarUrl", "photo", "image"],
            );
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

/// 登录页 `/login/acc/rp` 与 `/login/acc/login` 需要的设备信息（Observed）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoginDevice {
    pub mid: String,
    pub model: String,
    pub screen: String,
    pub vendor: String,
    pub network: String,
    pub device_name: String,
    pub hostname: String,
    pub imei: String,
    pub os_version: String,
    pub abtest: String,
    pub version: String,
    pub in_id: String,
}

impl LoginDevice {
    /// 官方 Windows 登录页取值（Observed）。
    pub fn windows(device_id: &str, os_version: &str, screen: &str) -> Self {
        let device_id = device_id.trim().to_string();
        Self {
            mid: os_version.trim().to_string(),
            model: "Win32".into(),
            screen: screen.trim().to_string(),
            vendor: "website".into(),
            network: "wifi".into(),
            device_name: "网易叭哥说".into(),
            hostname: "网易叭哥说".into(),
            imei: device_id.clone(),
            os_version: os_version.trim().to_string(),
            abtest: String::new(),
            version: LOGIN_APP_VERSION.into(),
            in_id: device_id,
        }
    }

    /// 组装 `/rp` 与 `/login` 的查询参数（Observed：顺序无关，服务端按 query 取）。
    pub fn query_pairs(&self, tp: &str, client: &str, app_ver: &str) -> Vec<(String, String)> {
        let keyfrom = format!("bageshuo.{}.{}", app_ver, client);
        vec![
            ("app".into(), PARAM_APP.into()),
            ("product".into(), PARAM_PRODUCT.into()),
            ("tp".into(), tp.into()),
            ("client".into(), client.into()),
            ("appVer".into(), app_ver.into()),
            ("keyfrom".into(), keyfrom),
            ("mid".into(), self.mid.clone()),
            ("model".into(), self.model.clone()),
            ("screen".into(), self.screen.clone()),
            ("vendor".into(), self.vendor.clone()),
            ("network".into(), self.network.clone()),
            ("deviceName".into(), self.device_name.clone()),
            ("hostname".into(), self.hostname.clone()),
            ("imei".into(), self.imei.clone()),
            ("osVersion".into(), self.os_version.clone()),
            ("abtest".into(), self.abtest.clone()),
            ("version".into(), self.version.clone()),
            ("in".into(), self.in_id.clone()),
        ]
    }
}

/// `/rp` 的结果（Observed）。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct SessionPrep {
    #[serde(default)]
    pub pci: String,
    #[serde(default)]
    pub pc: String,
}

/// `/login` 的结果（Observed：`DICT-PC` 为访问令牌，同时 `Set-Cookie` 写入会话）。
#[derive(Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct EstablishedLogin {
    #[serde(rename = "DICT-PC", default)]
    pub access_token: String,
    #[serde(default)]
    pub userid: String,
    #[serde(default)]
    pub username: String,
    #[serde(default, rename = "needBind")]
    pub need_bind: String,
    #[serde(default)]
    pub from: String,
    /// 合并后的会话 Cookie 头（`k=v; k=v`）。
    #[serde(skip)]
    pub cookies: String,
}

impl std::fmt::Debug for EstablishedLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EstablishedLogin")
            .field(
                "access_token",
                &(!self.access_token.is_empty()).then_some("<redacted>"),
            )
            .field("userid", &self.userid)
            .field("username", &self.username)
            .field(
                "cookies",
                &(!self.cookies.is_empty()).then_some("<redacted>"),
            )
            .finish()
    }
}

/// 一次完整登录（`/rp` → `/login` → `/query/accountinfo`）的结果。
#[derive(Debug, Clone)]
pub struct LoginOutcome {
    pub login: EstablishedLogin,
    pub session: AccountSession,
    pub account_info: Option<AccountInfoResponse>,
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

    /// 会话准备：`GET /login/acc/rp` → `{pci, pc}`（Observed）。
    ///
    /// `jar` 用于累积 `Set-Cookie`；首次调用传空切片。
    pub async fn prepare_session(
        &self,
        device: &LoginDevice,
        tp: &str,
        jar: &mut Vec<(String, String)>,
    ) -> Result<SessionPrep> {
        let url = format!("{}{}", self.base_url, RP_PATH);
        let params = device.query_pairs(tp, LOGIN_CLIENT, LOGIN_APP_VERSION);
        let mut req = self
            .http
            .get(&url)
            .query(&params)
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(cookie) = jar_header(jar) {
            req = req.header(reqwest::header::COOKIE, cookie);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| BsError::Protocol(format!("登录准备请求失败: {e}")))?;
        let status = resp.status();
        merge_set_cookies(jar, resp.headers());
        let body = resp
            .text()
            .await
            .map_err(|e| BsError::Protocol(format!("登录准备响应读取失败: {e}")))?;
        if !status.is_success() {
            return Err(BsError::Protocol(format!(
                "登录准备接口返回 {status}: {}",
                truncate(&body, 200)
            )));
        }
        let prep: SessionPrep = serde_json::from_str(&body)
            .map_err(|e| BsError::Protocol(format!("登录准备响应解析失败: {e}")))?;
        if prep.pci.trim().is_empty() || prep.pc.trim().is_empty() {
            return Err(BsError::Protocol("登录准备响应缺少 pci/pc".into()));
        }
        Ok(prep)
    }

    /// 会话建立：`GET /login/acc/login?cf=7&pci=...`（Observed）。
    ///
    /// 成功时返回 `DICT-PC` token，并把 `DICT_SESS` / `DICT_LOGIN` / `DICT_UT`
    /// 等 `Set-Cookie` 合并进 `jar`。
    pub async fn establish_session(
        &self,
        device: &LoginDevice,
        tp: &str,
        pci: &str,
        jar: &mut Vec<(String, String)>,
    ) -> Result<EstablishedLogin> {
        let url = format!("{}{}", self.base_url, LOGIN_PATH);
        let mut params = device.query_pairs(tp, LOGIN_CLIENT, LOGIN_APP_VERSION);
        params.push(("cf".into(), "7".into()));
        params.push(("pci".into(), pci.to_string()));
        let mut req = self
            .http
            .get(&url)
            .query(&params)
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(cookie) = jar_header(jar) {
            req = req.header(reqwest::header::COOKIE, cookie);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| BsError::Protocol(format!("登录会话请求失败: {e}")))?;
        let status = resp.status();
        merge_set_cookies(jar, resp.headers());
        let body = resp
            .text()
            .await
            .map_err(|e| BsError::Protocol(format!("登录会话响应读取失败: {e}")))?;
        if !status.is_success() {
            return Err(BsError::Protocol(format!(
                "登录会话接口返回 {status}: {}",
                truncate(&body, 200)
            )));
        }
        let mut login: EstablishedLogin = serde_json::from_str(&body)
            .map_err(|e| BsError::Protocol(format!("登录会话响应解析失败: {e}")))?;
        if login.access_token.trim().is_empty() {
            return Err(BsError::Protocol(format!(
                "登录会话响应缺少 DICT-PC: {}",
                truncate(&body, 200)
            )));
        }
        login.cookies = jar_header(jar).unwrap_or_default();
        Ok(login)
    }

    /// 完整登录链路：`/rp` → `/login` → `/query/accountinfo` → 落盘会话。
    ///
    /// 供协议测试、无 WebView 环境或手动换票使用；GPUI 正常登录窗口由页面完成
    /// 前两步，原生侧拿到 `loginInfo` 后直接用 Cookie 调账号信息接口。
    pub async fn login_session(&self, device: &LoginDevice, tp: &str) -> Result<LoginOutcome> {
        let mut jar: Vec<(String, String)> = Vec::new();
        let prep = self.prepare_session(device, tp, &mut jar).await?;
        let login = self
            .establish_session(device, tp, &prep.pci, &mut jar)
            .await?;
        let cookie_header = login.cookies.clone();
        let account_info = self.fetch_account_info(Some(&cookie_header)).await.ok();
        let session = AccountSession::from_login(&login, account_info.as_ref(), &cookie_header);
        Ok(LoginOutcome {
            login,
            session,
            account_info,
        })
    }

    /// 用 WebView 登录完成后的 Cookie 头直接换取账号资料并构造会话。
    ///
    /// 登录页自身已完成 `/login/acc/rp` 与 `/login/acc/login` 并写下
    /// `DICT_SESS` / `DICT_UT` / `DICT_LOGIN` cookie（Observed），因此这里不再重复
    /// 走换票步骤，只用 Cookie 调 `query/accountinfo` 验证并取资料。
    pub async fn session_from_cookies(
        &self,
        cookie_header: &str,
        method: &str,
    ) -> Result<AccountSession> {
        let cookie = cookie_header.trim();
        if cookie.is_empty() {
            return Err(BsError::Auth("登录 Cookie 为空".into()));
        }
        let info = self.fetch_account_info(Some(cookie)).await?;
        if !info.is_signed_in() {
            return Err(BsError::Auth(format!(
                "账号未登录（{} {}）",
                info.code, info.msg
            )));
        }
        let profile = AccountProfile::from_response(&info.data);
        if profile.is_empty() && cookie_value(cookie, "DICT_UT").is_none() {
            return Err(BsError::Auth("账号信息为空且缺少会话 Cookie".into()));
        }
        let session = AccountSession::from_response(&info, Some(cookie)).with_method(method);
        Ok(session)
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
    /// 会话 Cookie 头（`DICT_SESS` / `DICT_UT` / `DICT_LOGIN` 等）。
    cookies: String,
}

impl std::fmt::Debug for AccountSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountSession")
            .field("profile", &self.profile)
            .field("method", &self.method)
            .field(
                "credential_keys",
                &self.credentials.keys().collect::<Vec<_>>(),
            )
            .field(
                "session_token",
                &self.session_token.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "cookies",
                &(!self.cookies.is_empty()).then_some("<redacted>"),
            )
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
            cookies: cookie_header
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .unwrap_or_default()
                .to_string(),
        }
    }

    /// 由登录结果构造会话（Observed：`DICT-PC` 作为 `accountSessionToken`）。
    pub fn from_login(
        login: &EstablishedLogin,
        info: Option<&AccountInfoResponse>,
        cookie_header: &str,
    ) -> Self {
        let profile = info
            .map(|r| AccountProfile::from_response(&r.data))
            .unwrap_or_default();
        let mut session = Self::from_response(
            &AccountInfoResponse {
                code: 0,
                msg: String::new(),
                data: info.map(|r| r.data.clone()).unwrap_or(Value::Null),
            },
            Some(cookie_header),
        );
        let mut profile = profile;
        if profile.account.trim().is_empty() {
            profile.account = login.username.clone();
        }
        if profile.user_id.trim().is_empty() {
            profile.user_id = login.userid.clone();
        }
        session.profile = profile;
        session.session_token = Some(login.access_token.clone()).filter(|s| !s.is_empty());
        session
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

    /// 拼出后续 API 请求要用的 cookie 头（优先原始 Cookie 头）。
    pub fn cookie_header(&self) -> Option<String> {
        if !self.cookies.trim().is_empty() {
            return Some(self.cookies.clone());
        }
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
        login_obj.insert(
            "account".into(),
            Value::String(self.profile.account.clone()),
        );
        login_obj.insert("userId".into(), Value::String(self.profile.user_id.clone()));
        login_obj.insert(
            "nickname".into(),
            Value::String(self.profile.nickname.clone()),
        );
        login_obj.insert("avatar".into(), Value::String(self.profile.avatar.clone()));
        login_obj.insert("loggedInAt".into(), Value::from(now_ms));
        // 凭据原样写入（不打印）。
        for (key, value) in &self.credentials {
            login_obj.insert(key.clone(), value.clone());
        }
        if !self.cookies.trim().is_empty() {
            login_obj.insert("cookies".into(), Value::String(self.cookies.clone()));
        }
        if let Some(token) = &self.session_token {
            obj.insert("accountSessionToken".into(), Value::String(token.clone()));
        }
        store.save_raw_json(&root)
    }

    /// 从配置读取已保存的会话 Cookie 头（`login.cookies`）。
    pub fn load_cookies(store: &SettingsStore) -> Option<String> {
        let raw = store.load_raw_json();
        raw.get("login")
            .and_then(|login| login.get("cookies"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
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

/// 把 Cookie 罐拼成请求头（`k=v; k=v`）。
pub fn jar_header(jar: &[(String, String)]) -> Option<String> {
    if jar.is_empty() {
        return None;
    }
    Some(
        jar.iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; "),
    )
}

/// 把响应中的 `Set-Cookie` 合并进 Cookie 罐（同名覆盖，忽略属性）。
pub fn merge_set_cookies(jar: &mut Vec<(String, String)>, headers: &reqwest::header::HeaderMap) {
    for raw in headers.get_all(reqwest::header::SET_COOKIE) {
        let Ok(text) = raw.to_str() else { continue };
        let Some(first) = text.split(';').next() else {
            continue;
        };
        let Some((name, value)) = first.split_once('=') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let value = value.trim().to_string();
        if let Some(existing) = jar.iter_mut().find(|(k, _)| k == name) {
            existing.1 = value;
        } else {
            jar.push((name.to_string(), value));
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

        let resp: AccountInfoResponse = serde_json::from_str(
            r#"{"code":0,"data":{"account":"138","userId":"u9","nickname":"小明"}}"#,
        )
        .expect("parse");
        let session =
            AccountSession::from_response(&resp, Some("pci=TOKEN_PCI")).with_method("phone");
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
