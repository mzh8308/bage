# GPUI 完整重构 · 任务规划

目标：从「Rune 单页 UI 复刻 / iced 骨架」升级为 **GPUI 完整可运行版本**——
真正可用的桌面应用（登录、数据读写、核心链路），而不是空壳。

## 已确认决策

- **UI 框架**：GPUI（Zed 团队开源，Apache-2.0，Windows 走 DX11 + DirectWrite 原生渲染）。
  相比 Rune 全平台 wgpu，内存基线低一个量级（同框架原生渲染空窗 ~10MB vs wgpu ~100MB），
  预期 Windows 内存 **~10–40 MB**，是当前方案里最优。
- **登录方案**：**系统浏览器回环 OAuth**——点击登录打开系统默认浏览器 →
  `https://dict.youdao.com/login/acc/login` → 本地回环回调拿 token。
  主程序纯 GPUI，无 WebView，常态内存最低。（备选：按需 WebView2 仅登录；导入原版登录态）
- **联调账号**：客户可提供网易有道账号，用于抓包校准 HMAC 签名后跑通真实转写。

## 诚实边界

- 可完全做实：UI 复刻（全部页面）、数据层真读写、登录流程框架、热键/托盘/录音浮层。
- 需凭据联调：真实登录端到端（需账号）、真实转写（HMAC 签名规范化串 + 合法凭据；
  交接资料中为 Inferred/脱敏状态，需要用户账号抓包校准后才能激活）。
- 原版登录是网易有道 OAuth，不是账号密码 API；不做假登录表单。

## 任务清单

| # | 任务 | 内容 | 验收 |
|---|---|---|---|
| 1 | GPUI 工程搭建 | clone/依赖 gpui + gpui_platform（锁精确版本），建 `bageshuo-gpui` 工程，配 Windows 交叉编译，跑通 hello | 能编译出 Windows GUI exe，能开窗 |
| 2 | 历史页移植 + 像素校准 | 把已验证的 Rune 历史页（1000×700，侧栏 203，内容区 658）移植为 GPUI：侧边栏/导航/logo/SVG图标/分段控件/横幅/列表，headless 截图与原版对比 | 色差与边界对齐（参照 rune-poc 结果） |
| 3 | 全页面复刻 | 首页 / 历史 / 词汇 / 设置 / 账户，逐页 headless 截图与原版 `reference/screenshots/*.png` 对比 | 各页结构与配色对齐 |
| 4 | 数据层接入（真读写） | 复用 `bageshuo-rs` 的 config.rs / store.rs：设置 JSON 32 项 + SQLite 历史真实读写；兼容 `%APPDATA%\com.bageshuo\` 路径 | 历史表真实数据可读、设置可改可存 |
| 5 | 原生登录流程 | 登录页 UI 复刻 + 系统浏览器回环 OAuth（`dict.youdao.com/login/acc/login`）+ 登录态持久化（`login` 键结构） | 浏览器登录后回跳、状态落盘（需账号联调） |
| 6 | 核心链路 | 全局热键（RightAlt 系）+ 托盘（tray-icon/muda）+ 录音浮层（recorder 窗口）+ cpal 采集 + 自动粘贴；WS 转写协议 | 热键可触发录音；转写需凭据激活 |
| 7 | 打包交付 | 交叉编译 Windows exe / NSIS；绿色版；实测内存对比原版（~860MB）与 wry（~587MB） | 绿色版可双击运行，内存实测记录 |

## 关键参考

- 原版调研交接资料：`reference/original-app/docs/`
  - `02-rust-rewrite-blueprint.md`（106 IPC 命令、32 项设置、端点、数据模型、分期计划）
  - `03-evidence.md`（证据与凭据脱敏说明）
- 原版截图基准：`reference/screenshots/`
- 已校准的 Rune 复刻源码：`rune-poc/rune-history-replica.rs`
- 已实现的数据层：`bageshuo-rs/src/{config.rs,store.rs,protocol/*}`

## 已知风险

- GPUI 为 pre-1.0（0.3.x），API 可能破坏性变更，需精确锁版本、必要时打依赖补丁。
- 官方文档较薄，需要按源码/示例上手。
- 中文 IME 输入与文本渲染在 Windows 需验证（DirectWrite 后端）。
