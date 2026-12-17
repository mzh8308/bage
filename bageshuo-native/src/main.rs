//! 网易叭哥说 · Rust 原生 WebView 壳
//! 用 wry（Tauri 底层同款）加载 100% 原版前端，单进程、低内存。
//! 前端资源内嵌由内置轻量 HTTP 服务提供；Tauri IPC 由注入的 mock 适配。

// Windows 下使用 GUI 子系统，避免弹出控制台黑窗（与原生桌面应用一致）
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;

use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    window::WindowBuilder,
};
use wry::WebViewBuilder;

/// 内嵌的原版前端入口 HTML（已内联验证通过的 mock 适配脚本）
const INDEX_HTML: &str = include_str!("../www/index.html");

/// 静态资源：编译期打包进二进制（Windows 上无需附带前端目录）
fn bundled_asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    // 入口 HTML 单独处理（其内联了 mock，无需再注入）
    match path {
        "/" | "/index.html" => return Some(("text/html; charset=utf-8", INDEX_HTML.as_bytes())),
        _ => {}
    }
    include_dir(path)
}

/// include_dir! 风格：用静态映射表把 www/ 下资源编进二进制
fn include_dir(path: &str) -> Option<(&'static str, &'static [u8])> {
    let p = path.trim_start_matches('/').to_string();
    macro_rules! asset {
        ($mime:expr, $rel:expr) => {
            if p == $rel {
                return Some(($mime, include_bytes!(concat!("../www/", $rel)).as_slice()));
            }
        };
    }
    // JS
    asset!("text/javascript; charset=utf-8", "assets/index-Cpn7q-wO.js");
    asset!("text/javascript; charset=utf-8", "assets/App-BAwCVb1O.js");
    asset!(
        "text/javascript; charset=utf-8",
        "assets/hotkeys-GpFqW6M2.js"
    );
    asset!(
        "text/javascript; charset=utf-8",
        "assets/useTargetLanguageOptions-DAzzb1qY.js"
    );
    asset!(
        "text/javascript; charset=utf-8",
        "assets/desktopPet-CRL0s8lw.js"
    );
    asset!("text/javascript; charset=utf-8", "assets/x-C5URMZNh.js");
    asset!("text/javascript; charset=utf-8", "assets/theme-UJX8QzJf.js");
    asset!(
        "text/javascript; charset=utf-8",
        "assets/HotWordToast-DDBSvw-b.js"
    );
    asset!(
        "text/javascript; charset=utf-8",
        "assets/SettingsWindow-UkIUQeM1.js"
    );
    asset!(
        "text/javascript; charset=utf-8",
        "assets/desktopPetAppearances-BSsQZKdS.js"
    );
    asset!(
        "text/javascript; charset=utf-8",
        "assets/IslandNoticeWindow-D2PdPZlx.js"
    );
    asset!(
        "text/javascript; charset=utf-8",
        "assets/LanguagePickerWindow-COOQnRT6.js"
    );
    asset!(
        "text/javascript; charset=utf-8",
        "assets/lottie_light-BqBDdf3t.js"
    );
    asset!(
        "text/javascript; charset=utf-8",
        "assets/DesktopPetWindow-BaX_ZCKz.js"
    );
    asset!(
        "text/javascript; charset=utf-8",
        "assets/useTargetLanguageOptions-DAzzb1qY.js"
    );
    // CSS
    asset!("text/css; charset=utf-8", "assets/index-Bbx0C2fF.css");
    asset!("text/css; charset=utf-8", "assets/App-BRyTUWxO.css");
    asset!(
        "text/css; charset=utf-8",
        "assets/useTargetLanguageOptions-DD03V0DX.css"
    );
    asset!(
        "text/css; charset=utf-8",
        "assets/SettingsWindow-By5GCcPV.css"
    );
    asset!(
        "text/css; charset=utf-8",
        "assets/IslandNoticeWindow-eZ6Kzn9a.css"
    );
    asset!(
        "text/css; charset=utf-8",
        "assets/DesktopPetWindow-vQXaJpfC.css"
    );
    // 图片 / SVG
    asset!("image/png", "assets/netease-bage-say-icon-DP0A-D2V.png");
    asset!("image/png", "assets/netease-bage-say-wordmark-CG77spNk.png");
    asset!("image/png", "assets/bage-coming-soon-1cPflhEI.png");
    asset!("image/png", "assets/bage-gingerbread-idle-LiQLPpbd.png");
    asset!("image/png", "assets/bage-jester-idle-DLasywEr.png");
    asset!("image/png", "assets/bage-pink-cape-idle-tFoWPpqQ.png");
    asset!("image/png", "assets/bage-pixel-idle-0pXCoo7b.png");
    asset!("image/png", "assets/bage-pixel-standing-dIwftt-U.png");
    asset!("image/png", "assets/bage-robot-idle-CmcS1tw9.png");
    asset!("image/png", "assets/bage-snowman-idle-Dz8XLZxR.png");
    asset!("image/png", "assets/wallpaper-ByuItDP0.png");
    asset!("image/png", "assets/mobile-download-harmonyos-Dvb-p4rG.png");
    asset!("image/svg+xml", "assets/companion-CSsZGDXP.svg");
    asset!("image/svg+xml", "assets/hotword-txt-BFc4LuKu.svg");
    None
}

/// 启动内置静态服务器，返回绑定端口
fn serve(addr: &str) -> std::io::Result<u16> {
    let listener = TcpListener::bind(addr)?;
    let port = listener.local_addr()?.port();
    let listener = Arc::new(listener);
    thread::spawn(move || {
        for stream in listener.incoming() {
            match stream {
                Ok(mut s) => {
                    let _ = handle_req(&mut s);
                }
                Err(_) => continue,
            }
        }
    });
    Ok(port)
}

fn handle_req(stream: &mut std::net::TcpStream) -> std::io::Result<()> {
    let mut buf = [0u8; 4096];
    let n = stream.read(&mut buf)?;
    let req = String::from_utf8_lossy(&buf[..n]);
    let path = req
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .split('?')
        .next()
        .unwrap_or("/");
    let decoded = percent_decode(path);
    match bundled_asset(&decoded) {
        Some((mime, bytes)) => {
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                mime,
                bytes.len()
            );
            stream.write_all(header.as_bytes())?;
            stream.write_all(bytes)?;
        }
        None => {
            let body = "404 Not Found";
            let header = format!(
                "HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(header.as_bytes())?;
            stream.write_all(body.as_bytes())?;
        }
    }
    stream.flush()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hexval(bytes[i + 1]), hexval(bytes[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hexval(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn main() -> wry::Result<()> {
    // 防御性预检：Linux 无显示环境优雅退出（Windows 用系统 WebView2 无需此检）
    #[cfg(not(target_os = "windows"))]
    {
        let has_display =
            std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some();
        if !has_display {
            eprintln!("bageshuo-native：未检测到图形显示环境，请在桌面会话或 xvfb-run 中运行。");
            return Ok(());
        }
    }

    // 启动内置服务器（绑定 localhost 随机端口，避免端口冲突）
    let port = match serve("127.0.0.1:0") {
        Ok(p) => p,
        Err(e) => {
            eprintln!("bageshuo-native：内置服务启动失败：{}", e);
            return Ok(());
        }
    };
    let url = format!("http://127.0.0.1:{}/index.html?usagePreview=1", port);

    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("网易叭哥说")
        .with_inner_size(tao::dpi::LogicalSize::new(960, 680))
        .build(&event_loop)
        .expect("窗口创建失败");

    // mock 已内联在 index.html 中（单来源，避免二次 defineProperty 抛错）
    let builder = WebViewBuilder::new().with_url(&url);

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let _webview = builder.build(&window)?;
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window.default_vbox().expect("GTK vbox 获取失败");
        builder.build_gtk(vbox)?
    };

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control_flow = ControlFlow::Exit;
        }
    });
}
