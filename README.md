# Hex（网易叭哥说内核版）

把 [anomalyco/hex](https://github.com/anomalyco/hex) 的界面（Rune / wgpu，原生 Rust）原样保留，
内核换成**网易叭哥说的云端实时语音**：不在本地跑任何语音模型，不下载模型，打开即用、登录即说。
日常中文语音输入：听写、自动粘贴、历史记录、替换词、网易云端词汇表/热词、实时文字、中文字形/中英间距，
以及翻译与划词问答（`Ctrl+Alt+T` / `Ctrl+Alt+A`）。
原版 Hex 的界面功能尽量保留（输出页、实验室、新功能、助手卡等）；只隐藏依赖本地模型或未适配的部分（语音模型选择、GPU/CPU 引擎、会议、Annotate）。

仓库里**不保存 Hex 源码**：每次 CI 按固定上游 commit 拉取，叠加 `hex-shell/overlay/` 与
`hex-shell/patches/*.patch` 后编译。上游升级 = 改一个 commit 号 + 验补丁。

> 安全声明：仓库不含任何密钥、Token、账号凭据。网易登录态只存在本机
> `%APPDATA%\com.bageshuo\bageshuo-settings-v2.json` 的 `login.cookies` 里，不入仓库、不落日志。
> 实时语音签名凭据与官方客户端一致内置于 `bageshuo-rs`，可用环境变量 `BAGESHUO_SECRET` /
> `BAGESHUO_KEY_ID` 覆盖。

## 目录结构

```
.
├── hex-shell/                       # Hex 壳（网易版）的全部改造
│   ├── overlay/                     # 整文件覆盖到上游源码上的文件
│   │   ├── Cargo.lock               # 锁定的依赖图（--locked 构建）
│   │   └── src/transcription/engine/netease.rs   # 网易实时语音引擎（WebSocket 流式）
│   ├── patches/                     # 依次 git apply 到上游的补丁
│   │   ├── 0001-netease-engine.patch        # 引擎接入：转写走网易，堵死本地模型加载
│   │   ├── 0002-netease-ui.patch            # 界面：网易账号行、按网易能力裁剪
│   │   ├── 0003-netease-updates-live.patch  # 应用内更新指向本仓清单；实时文字
│   │   ├── 0004-netease-live-text-toggle.patch  # 实时文字恢复为开关
│   │   ├── 0005-netease-restore-stock-features.patch  # 恢复原版功能（输出页、实验室、新功能、语言/中文字形接网易、词汇表行、助手卡、页脚；只隐藏本地模型/会议/Annotate）
│   │   ├── 0006-netease-hot-words.patch     # 词汇表弹窗接入网易云端热词（加载 / 添加 / 改名 / 删除）
│   │   └── 0007-netease-translate-ask.patch # 翻译与划词问答：翻译目标语言行、Ctrl+Alt+T / Ctrl+Alt+A
│   ├── hex.iss                      # Inno Setup 6 安装包脚本（装到 %APPDATA%\hex，与更新器布局一致）
│   ├── upstream-ref.txt             # 上游 anomalyco/hex 的 pin（commit SHA）
│   ├── netease-baseline.json        # 网易官方更新日志 / 安装包的基线（每日核对）
│   ├── netease_check.py             # 对比网易更新源与基线
│   ├── netease-daily.ps1            # 本机每日拉取网易更新源（GitHub runner 连不上 youdao）
│   └── install-netease.ps1          # 安装到可应用内更新的布局（versions\<ver>\ + 回执）
├── bageshuo-rs/                     # 网易叭哥说核心库：配置 / SQLite / 票据签名 / WS 协议 / 会话
├── bageshuo-login/                  # WebView2 登录窗口（tao + wry），取登录页 Cookie
├── bageshuo-gpui/                   # 网易叭哥说 GPUI 原生桌面版（独立成品，见下文）
├── bageshuo-native/                 # wry 原生 WebView2 壳（对照用）
├── rune-poc/  rune-green/           # 早期 Rune 复刻验证（历史归档）
├── reference/                       # 原版调研资料（文档 / 素材 / 数据形状）
├── docs/                            # GPUI 版规划
└── .github/workflows/
    ├── hex-shell.yml                # 构建 Hex 网易版 + 发布 Release 与更新清单
    ├── hex-shell-sync.yml           # 每日：上游 Hex 同步 + 网易更新源核对
    └── ci.yml                       # bageshuo-rs / bageshuo-gpui 的 fmt、test、clippy、打包
```

## 构建（全部走 GitHub Actions）

不需要本地 Rust 工具链。

- **Hex 网易版**：`.github/workflows/hex-shell.yml`，push 到 `main` 或手动 `workflow_dispatch`
  （可填 `hex_ref` 指定上游 commit/tag）。
  流程：检出 `anomalyco/hex@<upstream-ref.txt>` → 铺 `hex-shell/overlay/` → 依次
  `git apply hex-shell/patches/*.patch` → `cargo build --release --locked`（约 25 分钟）。
- 产物：Actions artifact `hex-windows-x86_64`（`hex.exe` + `hex.com` + `HexSetup-<版本>-windows-x64.exe`），同时自动发布
  - Release `net-<版本>`（prerelease，日常构建）或 `v<版本>`（正式版）：`hex.exe`、`hex.com`（控制台入口）、
    `HexSetup-<版本>-windows-x64.exe`（Inno Setup 安装包）；
  - 滚动 Release `stable-manifest`：`stable.json`（应用内更新清单，`windows-x64` / `windows-x64-cli` /
    `windows-x64-setup` 三个 target）。
- 版本号：默认 `<上游 crate 版本>-net.<run_number>`，每次构建唯一（如 `3.9.1-net.33`）；
  手动 `workflow_dispatch` 时填 `release_version`（如 `1.0.0`）发正式版（非 prerelease、tag `v1.0.0`）。
  更新器只比较 `sha256`，版本号是展示文本。
- **改依赖时**：先去掉 `--locked` 跑一次，把产出的 `Cargo.lock` 回填到
  `hex-shell/overlay/Cargo.lock` 再提交。
- 上游升版本（如 3.9.0 → 3.9.1）会改 `Cargo.toml`/`Cargo.lock` 里的版本号，需同步改
  `hex-shell/overlay/Cargo.lock` 里 `name = "hex"` 的 `version`。

### 补丁怎么改

`hex-shell/overlay/src/transcription/engine/netease.rs` 是整文件覆盖，直接改。
`patches/*.patch` 是统一 diff（LF）：在临时副本
`上游 + overlay + 全部补丁` 上改，`git diff` 导出，并保证 `git apply --check
--ignore-whitespace` 能在干净的上游检出上依次通过（`hex-shell-sync.yml` 每天会验证）。

## 安装与应用内更新

**安装包（推荐）**：从本仓最新 `v*` / `net-*` Release 下载 `HexSetup-<版本>-windows-x64.exe` 运行。
按当前用户安装（无需管理员）：装到 `%APPDATA%\hex\versions\<版本>\hex.exe`（旁边是 `hex.com`，
并把 `%APPDATA%\hex\bin` 加入用户 PATH，终端里可直接 `hex status`），写 `current-version`、
`install.json`（`method: direct`）、开始菜单 `Hex.lnk`，在“应用和功能”里注册卸载项。

**脚本方式**（与安装包布局相同）：

```powershell
# 从本仓最新 net-* Release 下载并安装（或 -Exe <hex.exe 路径> 装本地文件）
powershell -NoProfile -ExecutionPolicy Bypass -File hex-shell\install-netease.ps1 -Release
```

安装后 Hex 左下角的 **检查更新** 会读本仓的 `stable.json`，下载并校验 sha256（有 `hex.com` 时一并更新），
装进 `versions\<新版本>`，按钮变成 **重启以更新**，点击即自动换版。

**安装包怎么编**：`hex-shell.yml` 在构建完 `hex.exe` 与 `cargo build --release --locked -p hex-console`
后用 Inno Setup 6.7.1 执行 `ISCC hex-shell/hex.iss`（定义 `AppVersion` / `Executable` / `Console` /
`Notices` / `Icon` / `OutputDir`）。`hex.iss` 和上游 `packaging/windows/hex.iss` 布局一致：同一 AppId
（更新器据此更新“应用和功能”的版本号）、卸载器放在 `%APPDATA%\hex\uninstall`（在 `versions\` 之外，
更新不会清掉）、卸载时保留设置与历史。

## 网易叭哥说更新源（每日）

- 官方更新日志：<https://bug.youdao.com/#/changelog>（数据源
  `https://iau-json-store.youdao.com/api/v1/runtime/projects/bageshuo/items?key=changelog`）
- 安装包更新源：`https://codown.youdao.com/bageshuo/latest-windows.json`

`hex-shell-sync.yml` 每天（北京时间 03:00）拉取并与 `hex-shell/netease-baseline.json` 对比，
有变化就提交并在 job summary 写明。GitHub 的海外 runner 连不上 youdao，所以本机用
`hex-shell/netease-daily.ps1`（计划任务「Hex NetEase daily check」，每天 09:00）兜底。

## 上游同步

`hex-shell/upstream-ref.txt` 是上游 `anomalyco/hex` 的 pin。`hex-shell-sync.yml` 每天取
上游 `dev` 最新提交：与本仓 pin 相同则跳过；有更新则下载源码、铺 overlay、`git apply --check`
全部补丁——干净就更新 pin 并触发一次构建，冲突就红、不更新 pin 等人工改补丁。

## 运行与调试环境变量

| 变量 | 作用 |
|---|---|
| `HEX_ENGINE=local` | 切回上游原版：本地语音模型（逃生通道） |
| `HEX_APPLICATION_SUPPORT_DIR=<dir>` | 独立数据目录（设置、历史、日志、模型都隔离；测试用） |
| `HEX_AUDIO_FIXTURE=<wav>` | 用 WAV 文件按实时节奏代替麦克风（无麦克风端到端测试） |
| `BAGESHUO_COOKIE` / `BAGESHUO_BASE_URL` / `BAGESHUO_TOKEN` | 覆盖网易登录态 / 网关地址 / 账号 Token |
| `BAGESHUO_SECRET` / `BAGESHUO_KEY_ID` | 覆盖票据签名凭据（测试环境） |

## 数据位置

- Hex 设置/历史/日志：`%APPDATA%\hex`（日志在 `%LOCALAPPDATA%\hex\logs`，可用 `hex logs` 查看）
- 网易登录态与配置：`%APPDATA%\com.bageshuo\bageshuo-settings-v2.json`（`login.cookies`）
- 本地 API：`%APPDATA%\hex\local-api.json`（`/health`、`/dictations`、`/transcriptions` 等，供脚本驱动）

## 网易叭哥说 GPUI 原生版（`bageshuo-gpui` + `bageshuo-rs`）

与 Hex 壳并存的独立成品：GPUI 0.2 原生界面（首页 / 历史 / 词典 / 使用情况 / 设置 / 账户 / 权限 /
快捷键录制），听写、翻译、问答链路（全局热键 → 音频采集 → WebSocket → 润色/翻译 → 自动粘贴 →
落历史）已接通，配置与 `bageshuo-settings-v2.json` 兼容。`ci.yml` 负责其 fmt / test / clippy /
release 构建与 NSIS 安装包（`bageshuo-setup-x64.exe`、绿色版 zip），打 tag 发布 Release。
