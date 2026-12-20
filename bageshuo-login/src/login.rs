//! 按需 WebView2 登录窗口（Windows）。
//!
//! 没有登录态时才创建：用 `tao` 建一个独立窗口，`wry` 在其中承载 WebView2，
//! 加载官方登录页 [`LOGIN_WINDOW_URL`]。注入与官方一致的 JS 桥
//! （`YoudaoWebJavascriptBridge` / `window.ydk`），登录页自身完成 `/login/acc/rp`
//! 与 `/login/acc/login` 后写下 `DICT_*` cookie。
//!
//! 原生侧轮询 WebView cookie，检测到新的 `DICT_UT` / `DICT_SESS` 后关闭窗口，
//! 用 Cookie 调 `query/accountinfo` 换取资料并落盘到配置（`login.cookies` 等）。
//! 整个过程跑在后台线程，不阻塞宿主的主线程；结果排进队列，由宿主用
//! [`poll_result`] 取走。

#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use bageshuo_rs::config::SettingsStore;
use serde_json::Value;

/// 官方登录页（与 `bageshuo_rs::auth::LOGIN_PAGE_URL` 一致）。
pub const LOGIN_WINDOW_URL: &str = bageshuo_rs::auth::LOGIN_PAGE_URL;

/// 登录窗口的最终结果。
#[derive(Debug, Clone)]
pub enum LoginResult {
    Success {
        account: String,
        message: String,
    },
    Failed(String),
    Cancelled,
}

static OPEN: AtomicBool = AtomicBool::new(false);
static RESULTS: Mutex<VecDeque<LoginResult>> = Mutex::new(VecDeque::new());

/// 登录窗口是否正开着。
pub fn login_open() -> bool {
    OPEN.load(Ordering::SeqCst)
}

/// 宿主定时调用：取走一个已完成的登录结果。
pub fn poll_result() -> Option<LoginResult> {
    RESULTS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .pop_front()
}

fn push_result(result: LoginResult) {
    RESULTS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .push_back(result);
}

/// 在后台线程打开登录窗口；立即返回，不阻塞调用方。已开着就不重复开。
pub fn start_login(store: SettingsStore, device_id: String) -> Result<(), String> {
    if OPEN.swap(true, Ordering::SeqCst) {
        return Err("登录窗口已经打开".to_string());
    }
    let spawned = std::thread::Builder::new()
        .name("bageshuo-login".into())
        .spawn(move || {
            let result = run_login_flow(&store, &device_id);
            push_result(result);
            OPEN.store(false, Ordering::SeqCst);
        });
    if let Err(err) = spawned {
        OPEN.store(false, Ordering::SeqCst);
        return Err(format!("无法启动登录线程：{err}"));
    }
    Ok(())
}

fn run_login_flow(store: &SettingsStore, device_id: &str) -> LoginResult {
    #[cfg(windows)]
    {
        run_windows_login(store, device_id)
    }
    #[cfg(not(windows))]
    {
        let _ = (store, device_id);
        LoginResult::Failed("当前平台不支持内置登录窗口".to_string())
    }
}

/// 把 wry Cookie 列表拼成请求头：只保留 `.youdao.com` 域相关 cookie，按名字去重。
pub fn cookie_header_from_pairs(pairs: &[(String, String, String)]) -> String {
    let mut picked: Vec<(String, String)> = Vec::new();
    for (name, value, domain) in pairs {
        let domain = domain.trim_start_matches('.').to_ascii_lowercase();
        if !domain.ends_with("youdao.com") {
            continue;
        }
        // 只取能在 API 域（dict.youdao.com / dict-typeless.youdao.com）生效的域。
        if domain != "youdao.com"
            && domain != "dict.youdao.com"
            && domain != "dict-typeless.youdao.com"
        {
            continue;
        }
        if name.trim().is_empty() || value.trim().is_empty() {
            continue;
        }
        if picked.iter().any(|(n, _)| n == name) {
            continue;
        }
        picked.push((name.clone(), value.clone()));
    }
    picked
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// 从 Cookie 头里取某个 cookie 的值。
pub fn cookie_value(header: &str, name: &str) -> Option<String> {
    header.split(';').find_map(|part| {
        let (k, v) = part.trim().split_once('=')?;
        (k.trim() == name).then(|| v.trim().to_string())
    })
}

/// 构造注入登录页的 JS 桥（与官方 1.3.2 `getClientInfo` 字段对齐）。
pub fn build_bridge_script(device_id: &str, screen: &str) -> String {
    let imei = device_id.replace('"', "");
    let screen = screen.replace('"', "");
    format!(
        r#"(function(){{
  try {{
    var info = {{
      code: 1000,
      errMsg: "getClientInfo:ok",
      abtest: "",
      hostname: "\u7f51\u6613\u53ed\u54e5\u8bf4",
      imei: "{imei}",
      mid: "10.0.19045",
      model: "Win32",
      osVersion: "10.0.19045",
      screen: "{screen}",
      vendor: "website",
      distributionChannel: "official",
      version: "1.3.2",
      appVer: "1.3.2",
      in: "{imei}",
      isGuestMode: false
    }};
    function notify(evt) {{
      try {{ if (window.ipc && window.ipc.postMessage) window.ipc.postMessage(JSON.stringify(evt)); }} catch (e) {{}}
    }}
    // 不提供 extend/_invoke：登录页检测到它们会改写 getClientInfo 走 _invoke，
    // 这里直接保留可用的原生实现。
    var ydk = {{
      config: function(){{}},
      isMac: function(){{ return false; }},
      rlog: function(){{}},
      toast: function(){{}},
      onTriggerWebEvent: function(evt){{ notify(evt); }},
      getClientInfo: function(opts){{
        try {{ if (opts && typeof opts.success === 'function') opts.success(info); }} catch (e) {{}}
      }}
    }};
    window.ydk = ydk;
    var bridge = {{
      callHandler: function(name, params, cb){{
        if (name === 'getClientInfo') {{
          var target = typeof params === 'function' ? params : (params && params.success);
          if (typeof target === 'function') target(info);
          else if (typeof cb === 'function') cb(info);
          return;
        }}
        if (name === 'onTriggerWebEvent') {{ notify(params); }}
      }}
    }};
    window.YoudaoWebJavascriptBridge = bridge;
    window.YoudaoWebViewJavascriptBridge = bridge;
  }} catch (e) {{}}
}})();"#
    )
}

/// 官方版 `login.loggedInAt` 的写法：RFC3339、纳秒精度、数字时区偏移
/// （形如 `2026-11-10T05:14:52.384376400+00:00`）。
fn format_logged_in_at(ms: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
        .unwrap_or(chrono::DateTime::<chrono::Utc>::UNIX_EPOCH)
        .to_rfc3339_opts(chrono::SecondsFormat::Nanos, false)
}

/// 把 `login.loggedInAt` 改写成官方版的写法。
///
/// 落盘会话的 `persist` 把它写成毫秒整数，而官方版 1.3.2 读这个字段时要求
/// 字符串：读到整数会在启动时报 `invalid type: integer`，整个应用打不开。
/// 配置是几个版本共用的，所以写完立刻对齐；本来就是字符串时结果不变。
fn align_logged_in_at(store: &SettingsStore, now_ms: i64) {
    let mut root = store.load_raw_json();
    let Some(login) = root.get_mut("login").and_then(Value::as_object_mut) else {
        return;
    };
    login.insert(
        "loggedInAt".into(),
        Value::String(format_logged_in_at(now_ms)),
    );
    let _ = store.save_raw_json(&root);
}

/// 清理登录窗口的 WebView2 数据目录（退出登录或关闭登录窗口后调用）。
pub fn clear_login_data(store: &SettingsStore) {
    let dir = store.data_dir().join("webview2-login");
    remove_dir_with_retry(&dir);
}

/// Windows 下 WebView2 子进程退出释放文件句柄有几百毫秒延迟，
/// 用短退避重试确保临时缓存目录被彻底删除。
fn remove_dir_with_retry(dir: &std::path::Path) {
    if !dir.exists() {
        return;
    }
    for attempt in 0..16 {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) if attempt < 15 => {
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            Err(_) => return,
        }
    }
}

/// 用 WebView 登录完成后的 Cookie 头换取账号资料并持久化会话。
pub fn complete_login_with_cookie(store: &SettingsStore, cookie_header: &str) -> LoginResult {
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => return LoginResult::Failed(format!("登录运行时启动失败：{err}")),
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    let result = rt.block_on(async {
        let client = bageshuo_rs::account::AccountClient::new(None).map_err(|e| e.to_string())?;
        let session = client
            .session_from_cookies(cookie_header, "phone")
            .await
            .map_err(|e| e.to_string())?;
        session
            .persist(store, now_ms)
            .map_err(|e| e.to_string())?;
        align_logged_in_at(store, now_ms);
        let state = session.to_login_state(now_ms);
        Ok::<(String,), String>((state.display_name(),))
    });
    match result {
        Ok((name,)) => LoginResult::Success {
            account: name.clone(),
            message: format!("登录成功：{name}"),
        },
        Err(err) => LoginResult::Failed(err),
    }
}

#[cfg(windows)]
fn run_windows_login(store: &SettingsStore, device_id: &str) -> LoginResult {
    use std::time::{Duration, Instant};

    use tao::dpi::LogicalSize;
    use tao::event::{Event, StartCause, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoop, EventLoopBuilder};
    use tao::platform::run_return::EventLoopExtRunReturn;
    use tao::platform::windows::{EventLoopBuilderExtWindows, WindowBuilderExtWindows};
    use tao::window::WindowBuilder;
    use wry::{WebContext, WebViewBuilder};

    // 登录窗口运行在后台线程：Windows 下必须显式声明 any_thread。
    let mut event_loop: EventLoop<()> = EventLoopBuilder::new().with_any_thread(true).build();
    let window = match WindowBuilder::new()
        // tao 默认的窗口类名 "Window Class" 和 winit 的一样，而 Hex 的界面框架 Rune
        // 用的就是 winit。同名类第二次注册会静默失败，建出来的窗口归 winit 的窗口
        // 过程管，它把 tao 传的创建参数当成自己的结构体解引用，第一条消息进程就崩。
        .with_window_classname("BageshuoLoginWindow")
        .with_title("登录有道账号")
        .with_inner_size(LogicalSize::new(480.0, 580.0))
        .with_min_inner_size(LogicalSize::new(420.0, 500.0))
        .build(&event_loop)
    {
        Ok(w) => w,
        Err(err) => return LoginResult::Failed(format!("无法创建登录窗口：{err}")),
    };

    let (_, screen) = crate::device::detect_platform();
    let script = build_bridge_script(device_id, &screen);

    let data_dir = store.data_dir().join("webview2-login");
    remove_dir_with_retry(&data_dir);
    let _ = std::fs::create_dir_all(&data_dir);
    let mut web_context = WebContext::new(Some(data_dir.clone()));

    let ipc_signal = std::sync::Arc::new(AtomicBool::new(false));
    let ipc_signal_for_handler = ipc_signal.clone();

    let webview = match WebViewBuilder::new_with_web_context(&mut web_context)
        .with_url(LOGIN_WINDOW_URL)
        .with_initialization_script(&script)
        .with_ipc_handler(move |request| {
            let body = request.body();
            if body.contains("loginInfo") {
                ipc_signal_for_handler.store(true, Ordering::SeqCst);
            }
        })
        .with_devtools(cfg!(debug_assertions))
        .build(&window)
    {
        Ok(wv) => wv,
        Err(err) => {
            return LoginResult::Failed(format!(
                "无法创建 WebView2 登录组件（请确认已安装 Microsoft Edge WebView2 Runtime）：{err}"
            ))
        }
    };

    let read_cookies = |webview: &wry::WebView| -> String {
        let pairs: Vec<(String, String, String)> = webview
            .cookies()
            .map(|list| {
                list.into_iter()
                    .map(|c| {
                        (
                            c.name().to_string(),
                            c.value().to_string(),
                            c.domain().unwrap_or("").to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        cookie_header_from_pairs(&pairs)
    };

    let baseline = read_cookies(&webview);
    let baseline_ut = cookie_value(&baseline, "DICT_UT");
    let baseline_sess = cookie_value(&baseline, "DICT_SESS");

    let finished_cookie: std::rc::Rc<std::cell::RefCell<Option<String>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let finished_for_loop = finished_cookie.clone();
    let mut next_check = Instant::now() + Duration::from_millis(600);

    event_loop.run_return(move |event, _, control_flow| {
        *control_flow = ControlFlow::WaitUntil(next_check);
        match event {
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) | Event::MainEventsCleared => {
                if Instant::now() < next_check || finished_for_loop.borrow().is_some() {
                    return;
                }
                next_check = Instant::now() + Duration::from_millis(600);
                *control_flow = ControlFlow::WaitUntil(next_check);
                let header = read_cookies(&webview);
                let ut = cookie_value(&header, "DICT_UT");
                let sess = cookie_value(&header, "DICT_SESS");
                let has_session = ut.is_some() && sess.is_some();
                let changed = ut.as_deref() != baseline_ut.as_deref()
                    || sess.as_deref() != baseline_sess.as_deref();
                let signalled = ipc_signal.load(Ordering::SeqCst);
                if has_session && (changed || signalled) {
                    *finished_for_loop.borrow_mut() = Some(header);
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });

    let cookie = finished_cookie.borrow_mut().take();
    drop(webview);
    drop(web_context);
    drop(window);
    drop(event_loop);
    let cleanup_dir = data_dir;
    let _ = std::thread::Builder::new()
        .name("bageshuo-webview-cleanup".into())
        .spawn(move || remove_dir_with_retry(&cleanup_dir));
    match cookie {
        Some(cookie) => complete_login_with_cookie(store, &cookie),
        None => LoginResult::Cancelled,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_header_keeps_youdao_api_domain_only() {
        let pairs = vec![
            (
                "DICT_UT".to_string(),
                "u1".to_string(),
                ".youdao.com".to_string(),
            ),
            (
                "DICT_SESS".to_string(),
                "s1".to_string(),
                ".youdao.com".to_string(),
            ),
            (
                "DICT_LOGIN".to_string(),
                "l1".to_string(),
                ".youdao.com".to_string(),
            ),
            (
                "UTID".to_string(),
                "p1".to_string(),
                "passport.youdao.com".to_string(),
            ),
            (
                "OTHER".to_string(),
                "x".to_string(),
                "example.com".to_string(),
            ),
            (
                "DICT_UT".to_string(),
                "dup".to_string(),
                "dict.youdao.com".to_string(),
            ),
        ];
        let header = cookie_header_from_pairs(&pairs);
        assert!(header.contains("DICT_UT=u1"));
        assert!(header.contains("DICT_SESS=s1"));
        assert!(header.contains("DICT_LOGIN=l1"));
        assert!(!header.contains("UTID"));
        assert!(!header.contains("OTHER"));
        assert!(!header.contains("dup"));
        assert_eq!(cookie_value(&header, "DICT_SESS").as_deref(), Some("s1"));
    }

    #[test]
    fn bridge_script_contains_official_fields() {
        let script = build_bridge_script("5d41d9c2ca51d193", "1920x1080");
        assert!(script.contains("YoudaoWebJavascriptBridge"));
        assert!(script.contains("YoudaoWebViewJavascriptBridge"));
        assert!(script.contains("getClientInfo"));
        assert!(script.contains("5d41d9c2ca51d193"));
        assert!(script.contains("1920x1080"));
        assert!(script.contains("1.3.2"));
    }

    #[test]
    fn cookie_value_parses_header() {
        let header = "DICT_UT=abc; DICT_SESS=def";
        assert_eq!(cookie_value(header, "DICT_UT").as_deref(), Some("abc"));
        assert_eq!(cookie_value(header, "DICT_SESS").as_deref(), Some("def"));
        assert!(cookie_value(header, "MISSING").is_none());
    }

    #[test]
    fn logged_in_at_is_written_the_way_the_official_app_reads_it() {
        assert_eq!(
            format_logged_in_at(1_700_000_000_000),
            "2023-11-14T22:13:20.000000000+00:00"
        );
    }

    #[test]
    fn aligning_logged_in_at_rewrites_only_that_key() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = SettingsStore::with_dir(dir.path());
        let mut root = store.load_raw_json();
        root["login"] = serde_json::json!({ "loggedIn": true, "loggedInAt": 1_700_000_000_000_i64 });
        root["accountSessionToken"] = serde_json::json!("SECRET_TOKEN");
        store.save_raw_json(&root).expect("seed");

        align_logged_in_at(&store, 1_700_000_000_000);

        let saved = store.load_raw_json();
        assert_eq!(
            saved["login"]["loggedInAt"],
            "2023-11-14T22:13:20.000000000+00:00"
        );
        assert_eq!(saved["login"]["loggedIn"], true);
        assert_eq!(saved["accountSessionToken"], "SECRET_TOKEN");
    }
}
