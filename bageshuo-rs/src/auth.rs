//! 登录态（配置根对象的 `login` 段）读写与账户辅助。
//!
//! 原版登录完成后会把账号信息与凭据（`pci`/`pc`/`tp`、`accountSessionToken`）
//! 写入 `bageshuo-settings-v2.json`。本模块只建模、展示非凭据字段；
//! 写入/清除时保留其它未知字段与凭据，且绝不把凭据打印到日志。

use serde_json::{Map, Value};

use crate::config::SettingsStore;
use crate::error::{BsError, Result};

/// 原版登录页（H5）。
pub const LOGIN_PAGE_URL: &str = "https://bug.youdao.com/login/index.html#/";
/// 有道账号登录入口。
pub const LOGIN_ENTRY_URL: &str = "https://dict.youdao.com/login/acc/login";

/// 登录态（仅非凭据字段）。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LoginState {
    pub logged_in: bool,
    pub method: String,
    pub account: String,
    pub user_id: String,
    pub nickname: String,
    pub avatar: String,
    pub logged_in_at: i64,
}

impl LoginState {
    /// 从 `login` 段解析（忽略凭据字段）。
    pub fn from_value(root: &Value) -> Self {
        let Some(login) = root.get("login").filter(|v| v.is_object()) else {
            return Self::default();
        };
        serde_json::from_value(login.clone()).unwrap_or_default()
    }

    /// 从配置读取登录态。
    pub fn load(store: &SettingsStore) -> Self {
        Self::from_value(&store.load_raw_json())
    }

    /// 是否已登录。
    pub fn is_logged_in(&self) -> bool {
        self.logged_in || !self.account.trim().is_empty()
    }

    /// 展示名：昵称优先，其次账号（11 位手机号自动脱敏为 `130******12`），再兜底本地用户。
    pub fn display_name(&self) -> String {
        for name in [&self.nickname, &self.account] {
            let name = name.trim();
            if !name.is_empty() {
                return mask_phone(name);
            }
        }
        "本地用户".to_string()
    }

    /// 头像占位字（展示名首字符大写）。
    pub fn initial(&self) -> String {
        self.display_name()
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "本".to_string())
    }

    /// 写回配置（合并进现有 `login` 对象，保留 `pci`/`pc`/`tp` 等未建模字段）。
    pub fn save(&self, store: &SettingsStore) -> Result<()> {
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
        login_obj.insert("loggedIn".into(), Value::Bool(self.logged_in));
        login_obj.insert("method".into(), Value::String(self.method.clone()));
        login_obj.insert("account".into(), Value::String(self.account.clone()));
        login_obj.insert("userId".into(), Value::String(self.user_id.clone()));
        login_obj.insert("nickname".into(), Value::String(self.nickname.clone()));
        login_obj.insert("avatar".into(), Value::String(self.avatar.clone()));
        login_obj.insert("loggedInAt".into(), Value::from(self.logged_in_at));
        store.save_raw_json(&root)
    }

    /// 退出登录：移除 `login` 与 `accountSessionToken`，保留其余配置。
    pub fn clear(store: &SettingsStore) -> Result<()> {
        let mut root = store.load_raw_json();
        if let Some(obj) = root.as_object_mut() {
            obj.remove("login");
            obj.remove("accountSessionToken");
        }
        store.save_raw_json(&root)
    }
}

/// 11 位纯数字手机号脱敏为 `138******12`（对齐原版侧栏展示）。
pub fn mask_phone(raw: &str) -> String {
    let bytes = raw.as_bytes();
    if bytes.len() == 11 && bytes.iter().all(|b| b.is_ascii_digit()) {
        format!("{}******{}", &raw[..3], &raw[9..])
    } else {
        raw.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_and_clear_preserve_other_keys() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = SettingsStore::with_dir(dir.path());
        let raw = r#"{
            "settings": {"keepHistory": true},
            "login": {
                "loggedIn": true, "method": "phone", "account": "13800000000",
                "userId": "u1", "nickname": "小明", "avatar": "",
                "pci": "SECRET", "pc": "SECRET2", "loggedInAt": 1700000000000
            },
            "accountSessionToken": "SECRET_TOKEN",
            "history": {"cursor": 3}
        }"#;
        std::fs::write(store.settings_path(), raw).expect("seed");

        let state = LoginState::load(&store);
        assert!(state.is_logged_in());
        assert_eq!(state.display_name(), "小明");
        assert_eq!(state.initial(), "小");
        assert_eq!(state.logged_in_at, 1700000000000);
        let debug = format!("{state:?}");
        assert!(!debug.contains("SECRET"));

        // save 合并而非覆盖凭据
        let mut updated = state.clone();
        updated.nickname = "小红".into();
        updated.save(&store).expect("save");
        let root = store.load_raw_json();
        assert_eq!(root["login"]["nickname"], "小红");
        assert_eq!(root["login"]["pci"], "SECRET");
        assert_eq!(root["accountSessionToken"], "SECRET_TOKEN");
        assert_eq!(root["settings"]["keepHistory"], true);

        // clear 移除登录相关键，其余保留
        LoginState::clear(&store).expect("clear");
        let root = store.load_raw_json();
        assert!(root.get("login").is_none());
        assert!(root.get("accountSessionToken").is_none());
        assert_eq!(root["settings"]["keepHistory"], true);
        assert_eq!(root["history"]["cursor"], 3);
        assert!(!LoginState::load(&store).is_logged_in());
    }
}
