# 网易叭哥说 · Rust 原生 WebView 版

把 **100% 原版界面**装进 **Rust 原生窗口**。

## 这是什么

原版「网易叭哥说」是 Tauri 2 应用(Rust + WebView2 + React 前端)。本项目用 **wry**(Tauri 底层同款 WebView 库)重建原生壳,直接加载**从原程序解包出的原始 React 前端**——HTML/CSS/JS/图片全部是网易原版文件,未做重画或模仿。

因此你看到的界面与原生原版**逐像素一致**,但外壳是纯 Rust 单进程、无 Electron 冗余进程、无控制台黑窗。

## 架构

```
┌─────────────────────────────────┐
│  Rust 原生进程 (wry + tao)       │
│  ├─ 内置轻量 HTTP 服务(127.0.0.1)│  ← 服务内嵌的原版前端资源
│  ├─ 原生窗口 "网易叭哥说"         │
│  └─ WebView (Win: WebView2 / Linux: WebKitGTK)
│       └─ 原版 React 前端 + mock IPC 适配
└─────────────────────────────────┘
```

- **前端资源**:编译期用 `include_bytes!` 内嵌进二进制,运行时由内置 HTTP 服务提供,无需外部文件。
- **IPC 适配**:注入 mock `__TAURI_INTERNALS__`,让原版前端脱离原生宿主也能渲染出已登录主界面(浏览器阶段已验证)。

## 已验证

| 项目 | 结果 |
|---|---|
| Linux release 编译 | 通过 |
| Windows 交叉编译 | 通过,PE32+ **GUI 子系统**(无黑框) |
| 原生窗口渲染 | Xvfb 下截屏确认:主界面完整显示(侧边栏/logo/口述翻译卡片/历史) |
| 稳定性 | 进程持续存活,窗口标题正确 |
| 无显示环境 | 优雅退出,不 panic |

## 内存实测(Linux + Xvfb,空闲稳定态)

| 进程 | RSS |
|---|---|
| bageshuo-native(Rust 壳) | ~149 MB |
| WebKitWebProcess(渲染) | ~375 MB |
| WebKitNetworkProcess | ~63 MB |
| **合计** | **~587 MB / 3 进程** |

对比原版实测基线(15 进程,工作集 ~860 MB / 专用 ~604 MB):**进程数从 15 降到 3,但总内存仍在同一量级**。原因:内存大头是 WebView 渲染内核(WebKitGTK/WebView2),而非 Rust 壳。这是"用原版前端"必然的代价。

> Windows 版用系统自带 WebView2(基于 Chromium),通常比 Linux WebKitGTK 更省内存,预计主进程更小、渲染进程 200-400 MB 量级。真机数字需在你的 Windows 上实测。

## 界面还原度

- **界面:100%**。用的就是原程序解包的原始前端文件。
- **功能:界面可点可切**(首页/历史/使用情况/词典/设置)。登录、录音、语音转写、翻译等依赖网易私有后端与原生 IPC,演示中为 mock 占位。

## 运行

**Windows**:双击 `bageshuo-native.exe`,或运行 NSIS 安装包(会创建桌面快捷方式)。

**Linux(测试)**:`xvfb-run -a ./bageshuo-native`

## 真实功能闭环

要接上真实功能,需把 mock IPC 换成真实实现(配置/历史用 `rusqlite`,签名见 `bageshuo-rs` 的 `protocol/`,录音用 `cpal`),并用自有合法凭据校准 WS 帧格式。这部分见 `bageshuo-rs/docs/EXECUTION-PLAN.md`。
