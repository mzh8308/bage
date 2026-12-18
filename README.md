# 网易叭哥说 · Rust 重构工作区

网易叭哥说 Windows 桌面端（v1.3.2 / Tauri 2 + WebView2）的纯 Rust 重构：
主程序为 **GPUI 原生桌面应用（`bageshuo-gpui`）**，核心协议/音频/存储逻辑在 **`bageshuo-rs`**。

> 安全声明：仓库**不含任何真实密钥、Token、账号凭据**。凭据字段（`accountSessionToken`、
> `login.pci/pc` 等）在调研资料中已脱敏；运行时从本机用户配置读取，不入仓库、不落日志。
> 实时语音签名凭据与官方客户端一致内置于程序（开箱即用），可在运行时用环境变量
> `BAGESHUO_SECRET` / `BAGESHUO_KEY_ID` 覆盖以切换测试环境。
> 登录态来自用户本机配置的 `login` 段（`login.cookies` 会话 Cookie），不入仓库、不落日志。

## 目录结构

```
bageshuo-rewrite/
├── bageshuo-gpui/               # GPUI 原生桌面主程序（成品）
│   ├── src/                     # main / state / views / runtime / tray / overlay
│   ├── assets/                  # 图标与字体素材
│   └── installer/               # Windows NSIS 安装脚本 + 绿色版说明（CI 打包）
├── bageshuo-rs/                 # 纯 Rust 核心库 + CLI：配置 / SQLite / 票据 / WS / 音频 / 听写链路
│   └── src/
├── bageshuo-native/             # wry 原生 WebView2 壳（加载原版前端，仅作对照）
├── rune-poc/                    # Rune 自绘复刻验证（历史页，像素级）
├── rune-green/                  # Rune 复刻绿色版（历史归档，旧 exe 已移除）
├── reference/                   # 原版调研资料（文档 / 素材 / 数据形状 / 截图）
├── docs/
│   └── GPUI-REWRITE-PLAN.md     # GPUI 重构任务规划
└── .github/workflows/ci.yml     # fmt → Windows 测试/Clippy → GPUI 构建与安装包
```

## 当前进展

- **`bageshuo-gpui`（主程序）**：GPUI 0.2 原生界面，已完成首页 / 历史 / 词典 / 使用情况 / 设置 / 账户 /
  权限 / 快捷键录制等页面；听写、翻译、问答链路（全局热键 → 音频采集 → WebSocket → 润色/翻译 →
  自动粘贴 → 落历史）已接通；系统托盘、录音浮层、设置持久化（与原版 `bageshuo-settings-v2.json`
  兼容）均已实现。
- **`bageshuo-rs`（核心库）**：100+ 项单元/集成测试覆盖配置清洗、SQLite 存储与备份、历史解析、
  票据签名、WebSocket 协议、音频分帧/重采样/抗混叠、热键组合解析、听写链路后处理等。
- **CI**：`fmt`（三套 crate）→ Windows 上 `bageshuo-rs` test + clippy（`-D warnings`）与
  `bageshuo-gpui` test + clippy → release 构建、绿色版 zip 与 NSIS 安装包上传，打 tag 自动发布 Release。

## 构建与测试

统一在 GitHub Actions 上编译（`.github/workflows/ci.yml`）：

```bash
# 本地可运行的核心库检查
cd bageshuo-rs
cargo test --all-targets
cargo clippy --all-targets -- -D warnings
```

实时转写端到端联调（默认忽略，需本机真实登录 Cookie）：

```bash
BAGESHUO_COOKIE='DICT_UT=...; DICT_SESS=...; DICT_LOGIN=...' \
BAGESHUO_TEST_PCM=/path/to/speech.pcm \
  cargo test --test e2e_realtime -- --ignored --nocapture --test-threads=1
```

运行配置（Windows）：

- 配置与历史库位于 `%APPDATA%\com.bageshuo\`（与原版数据结构兼容）。
- API 地址与 Token 解析优先级：环境变量 `BAGESHUO_BASE_URL` / `BAGESHUO_TOKEN` >
  设置里的 `realtimeServerBaseUrl` / `accountSessionToken` > 默认地址。

## 打包与发布

- Windows 安装包由 CI 基于 `bageshuo-gpui/installer/bageshuo.nsi` 生成
  `bageshuo-setup-x64.exe`，绿色版生成 `bageshuo-windows-x64-portable.zip`，随 tag 发布到 GitHub Releases。
- 仓库不再保存旧构建产物（`.exe`），历史版本请从 Releases 下载。
