# 05 · 纯 Rust 重构：可执行落地计划

> 本文是对交接包 `docs/01–04` 的落地化拆解，给出依赖顺序、风险点、验收口径与本次已交付的骨架范围。
> 目标产品：网易叭哥说 Windows 桌面端 1.3.2（Tauri 2 + WebView2）。

## 0. 一句话结论

原程序本体已是 Rust（Tauri 2.11.5 + wry），占用高的根因是 **7 个 WebView2 renderer + GPU 进程常驻**，不是主进程臃肿。纯 Rust 重写可行且推荐：换 `iced` 原生 UI，保留 `cpal`/`rusqlite`/`reqwest`，目标单进程、专用 WS ≤ 80 MB、空闲 CPU < 3% 单核。

## 1. 依赖顺序（关键路径）

```text
[环境] rustup stable + GUI/音频系统库
   │
   ▼
P0 协议还原 ──┬── ticket.rs（HMAC-SHA256 签名，Inferred 待抓包校准）
   │          └── ws.rs（ws/v1/realtime 帧，Assumed JSON 待抓包校准）
   │                       │
   │                       ▼（需自有合法凭据 + 16521 调试端口抓包）
   ▼
P1 可编译骨架 ── iced 主窗 + 托盘 + 全局热键 + cpal 采集 + rusqlite 读历史 + 设置 JSON
   │
   ▼
P2 录音主链路 ── 热键→录音浮窗→实时转写→自动粘贴→写历史（完整阶段机）
   │
   ▼
P3 功能补齐 ── 32 项设置 / 语言 / 热词 toast / 登录 / 历史同步 / 更新 / 权限（106 命令逐项打勾）
   │
   ▼
P4 打包发布 ── release + MSI/NSIS + 数据迁移兼容 + 指标验收
```

**为什么 P0 与 P1 可并行**：P1 的骨架不依赖真实凭据；P0 的协议模块可先写骨架，用单元测试覆盖签名/编解码的正确性，抓包到位后再替换映射。

## 2. 分期任务与验收

| 阶段 | 交付 | 依赖 | 验收口径（任务管理器口径） |
|---|---|---|---|
| P0 | `ticket.rs` / `ws.rs` + 脱敏请求样本 | 自有账号、抓包授权 | 合法凭据成功拿到 partial/final 文本；请求样本脱敏留档 |
| P1 | 可编译工程 + 数据层 + UI 骨架 | 系统库齐全 | `cargo run` 单进程；显示历史 97 条；录 5 秒存临时文件 |
| P2 | 完整阶段机 | P0 + P1 | 同一段语音转写文本与原版一致（人工比对）；历史表 +1 行 |
| P3 | 106 命令全覆盖 | P2 | 逐项打勾；无回归项清单进入 PR |
| P4 | MSI/NSIS 安装包 | P3 | 单进程；专用 WS ≤ 80 MB、进程 1–2、空闲 CPU < 3% 单核 |

## 3. 风险登记册（按优先级）

| # | 风险 | 等级 | 缓解 |
|---|---|---|---|
| R1 | 票据签名规范化串/头名为 Inferred，可能与服务端不符 | 高 | 单点替换 `canonical_string`；抓 16521 端口流量对照；不写死密钥 |
| R2 | WS 帧格式 Assumed（JSON），实为二进制/protobuf 的可能 | 高 | 抓包确认；`ServerEvent` 用 `#[serde(other)]` 容错未知阶段 |
| R3 | 中文输入法下 RightAlt 低级钩子冲突 | 高 | 独立回归；保留可切换的捕获模式设置 |
| R4 | 自动粘贴焦点/剪贴板竞态 | 中 | 剪贴板快照恢复；处理 `ambiguousReadAfterPaste`/`foreignDeniedCount` |
| R5 | 老用户数据迁移丢失 | 中 | 首次写入前自动 `.bak`；沿用文件名与 schema；只读校验先行 |
| R6 | WebView 登录态 cookie 复用 | 中 | 系统浏览器 + 回环回调，或按需创建单个隐藏 WebView2 |
| R7 | 重写程序无原数字签名 | 低 | 使用自有签证书分发 |

## 4. 防御性编程规范（本次骨架已落实）

1. **不 panic**：生产路径全部返回 `Result<_, BsError>`，`unwrap/expect` 仅限测试。
2. **输入校验**：配置越界值钳制；空 id/account 拒绝；音频长度对齐校验；WS 帧大小校验。
3. **参数化 SQL**：所有查询用 `rusqlite::params!`，杜绝注入。
4. **凭据零落盘**：配置结构不建模 token/pci/pc；`SigningContext` 自定义 `Debug` 遮蔽 secret。
5. **容错解析**：配置字段 `serde(default)` + 忽略未知字段；WS 未知事件归入 `Unknown`。
6. **原子写入**：配置「临时文件 + fsync + rename」，避免半写损坏。
7. **状态机合法迁移**：非法阶段跳转返回 false，失败态可从任意阶段进入。
8. **降级启动**：配置读取失败不影响启动，UI 提示并回退默认值。

## 5. 本次交付范围（已实现并自测）

| 模块 | 文件 | 状态 |
|---|---|---|
| 统一错误/Result | `src/error.rs` | ✅ 完成 |
| 配置层（32 项 + 原子读写 + 清洗） | `src/config.rs` | ✅ 完成，含单测 |
| 存储层（原 schema + 参数化 + 备份） | `src/store.rs` | ✅ 完成，含单测 |
| P0 票据签名（HMAC-SHA256 + 遮蔽） | `src/protocol/ticket.rs` | ✅ 骨架完成，含单测 |
| P0 WS 编解码（阶段机 + 容错） | `src/protocol/ws.rs` | ✅ 骨架完成，含单测 |
| 106 IPC 规格清单 | `src/ipc.rs` | ✅ 完成，含单测 |
| 应用状态机 | `src/app.rs` | ✅ 完成，含单测 |
| 音频重采样（48k4ch→16k mono） | `src/audio/mod.rs` | ✅ 完成，含单测 |
| iced UI + 托盘入口骨架 | `src/main.rs` | ✅ 完成 |
| 端到端集成测试 | `tests/integration.rs` | ✅ 完成 |

**仍需真实环境完成**：P0 抓包校准、P2 真实音频链路、P3 全功能、P4 平台安装包（MSI/NSIS）。

## 6. 验收命令

```bash
cd bageshuo-rs
cargo test                 # 单元 + 集成测试
cargo build --release      # 发布构建
```
