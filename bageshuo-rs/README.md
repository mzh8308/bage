# bageshuo-rs

网易叭哥说桌面端（v1.3.2，Tauri 2 + WebView2）的**纯 Rust 重构骨架**。

> 本仓库是根据交接调研包（`bageshuo-rust-handoff`）落地的第一版可编译骨架：
> 覆盖 P0 协议模块（票据签名 + WS 帧）+ P1 骨架（iced UI + 数据层），并以防御性编程贯穿始终。
> 真实转写仍需**自有合法凭据**与抓包还原（见 `docs/EXECUTION-PLAN.md`）。

## 安全声明

- 本仓库**不含任何真实密钥、Token、账号凭据**。
- `SigningContext` 的 secret 在运行时注入，且 `Debug` 输出主动遮蔽。
- 配置结构不建模 PCI/PC/accountSessionToken 等敏感字段。

## 模块

| 模块 | 说明 |
|---|---|
| `src/config.rs` | 32 项设置读写，serde 容错默认值，原子写入（临时文件 + fsync + rename） |
| `src/store.rs` | rusqlite 读写 history / cloud_history_state（沿用原 schema），参数化 SQL，写入前自动备份 |
| `src/protocol/ticket.rs` | get_realtime_ticket 的 HMAC-SHA256 签名骨架（Inferred，待抓包校准） |
| `src/protocol/ws.rs` | ws/v1/realtime 帧编解码，阶段机事件，未知事件容错 |
| `src/ipc.rs` | 106 个原 IPC 命令的功能规格清单 |
| `src/app.rs` | 应用状态机（Ask / Dictation / Translate + 录音阶段机） |
| `src/audio/mod.rs` | 48kHz/4ch → 16kHz/mono 降混与整数倍降采样 |
| `src/main.rs` | iced 单进程窗口入口 |

## 构建与测试

```bash
# 测试（单元 + 集成）
cargo test

# 发布构建
cargo build --release

# 生成安装包（Linux 环境，deb 包）
bash packaging/build-deb.sh

# 交叉编译 Windows（需 windows target + mingw-w64）
bash packaging/build-windows.sh
```

## 防御性编程清单

1. 生产路径不 panic：全部返回 `Result<_, BsError>`，`unwrap/expect` 仅在测试中。
2. 输入校验：配置越界钳制、空 id/account 拒绝、音频长度对齐校验、WS 帧大小校验。
3. 参数化 SQL，杜绝注入。
4. 凭据零落盘：`SigningContext` Debug 遮蔽 secret；配置结构不含敏感字段。
5. 容错解析：serde default + 忽略未知字段；WS 未知事件归入 `Unknown`。
6. 原子写入：配置写入采用临时文件 + fsync + rename。
7. 状态机合法迁移：非法跳转返回 false，失败态可从任意阶段进入。
8. 降级启动：配置读取失败不影响启动，UI 提示并回退默认值。

## 实测内存占用

采用 `iced` 的 `tiny-skia` 轻量渲染后端（关闭默认 wgpu），单进程空闲驻留：

| 口径 | 数值 |
|---|---|
| RSS（驻留集） | 约 17 MB |
| PSS（按比例分摊共享页） | 约 13 MB |
| 线程数 | 10 |
| 进程数 | 1 |

> 对照原程序（交接包基线）：15 进程、专用 WS 209.4 MB、空闲 CPU 15–25% 单核。
> 本骨架已满足蓝图 P4 目标「专用 WS ≤ 80 MB、进程 1–2」。真实音频链路/全功能接入后会有小幅上升。

## 待办（需真实环境）

- P0：抓包校准签名规范化串 / WS 帧格式（16521 调试端口）
- P2：cpal 真实音频采集链路接入状态机
- P3：32 项设置页 / 登录 / 云同步 / 更新检查全功能
- P4：Windows MSI/NSIS 安装包 + 签名 + 指标验收

详见 `docs/EXECUTION-PLAN.md`。
