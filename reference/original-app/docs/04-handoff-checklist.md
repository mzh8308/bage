# 04 · 交接检查清单

给接手做纯 Rust 重写的同学/云端 Agent 的最小上下文与开工步骤。

## 必读顺序

1. `docs/01-investigation-report.md` —— 为什么重构、痛点在哪（任务管理器口径）。
2. `docs/02-rust-rewrite-blueprint.md` —— 106 个 IPC 命令、窗口清单、数据 schema、网络端点、crate 选型、分期。
3. `docs/03-evidence.md` —— 证据和未验证项。
4. `evidence/` —— 实测快照（baseline JSON、资源 CSV）。

## 开工前检查

- [ ] `rustup default stable`（原机当前无默认 toolchain，需先安装/配置）
- [ ] 能编译空 `iced` 工程
- [ ] 确认 `bageshuo-settings-v2.json` 与 `bageshuo-history.sqlite3` 的读取路径和权限（本机 `%APPDATA%\com.bageshuo\`）
- [ ] 明确登录方案（系统浏览器 + 回环回调 vs 按需创建单 WebView 仅登录）
- [ ] 明确不将硬编码密钥写入新程序（key 从用户配置/自有应用凭据读取）

## 阶段清单（可逐项勾）

- [ ] P0：还原 `get_realtime_ticket` 签名与 `ws/v1/realtime` 协议，写出 `ticket.rs` / `ws.rs`，用私有凭据跑通一次转写
- [ ] P1：`iced` 主窗 + 托盘 + 全局热键 + `cpal` 录音 + `rusqlite` 读 97 条历史 + JSON 设置读写；`cargo run` 单进程
- [ ] P2：热键 → 录音浮窗 → 实时转写 → 自动粘贴 → 写历史，阶段机与原版一致
- [ ] P3：32 项设置、热词 toast、语言选择、历史/用量/云同步、权限、更新检查逐项打勾
- [ ] P4：release 打包 + 迁移兼容 + 指标验收：**单进程（或 ≤2）、专用 WS ≤ 80 MB、空闲 CPU < 3% 单核**

## 验收命令（与原实测同口径）

```powershell
# 任务管理器口径内存 + 进程数（bageshuo 树）
powershell -NoProfile -ExecutionPolicy Bypass -File "scripts/collect_baseline.ps1" -SampleSeconds 6
# 全机按应用分组快照
powershell -NoProfile -ExecutionPolicy Bypass -File "scripts/snapshot_resources.ps1"
python "scripts/summarize_snapshot.py"     # 或 summarize_snapshot_v2（按 temp CSV）
```

## 已知坑

1. `WorkingSet64` 含共享页，看起来 900+ MB；**验收请用 PrivateWS**（任务管理器“内存”列）和 Commit 一起报。
2. 原程序关闭主窗 = 隐藏到托盘，不回收 WebView2（15 进程全在）——别把这当成关闭。
3. 隐藏的 desktop pet 窗口默认 `desktopPetEnabled=false`，但窗口仍被创建且 renderer 常驻，是重点懒加载对象。
4. 键盘低级钩子（RightAlt 系列）在中文输入法下容易与 IME 冲突，必须单独回归。
5. 自动粘贴涉及「记录前台窗口 → 写剪贴板 → SendInput Ctrl+V → 恢复剪贴板快照」，要处理目标窗口失焦/剪贴板被外部改写（原日志字段 `ambiguousReadAfterPaste`、`foreignDeniedCount`）。
6. 二进制里出现的 `VITE_TYPLESS_SERVER_SECRET_KEY` 等属于凭据，**不要抄进代码/文档/新可执行文件**；线上调用用你自己的合法凭据或配置项。
7. 重写后请保留原数据文件名不变；首次运行先备份 sqlite 再写。
8. 原程序有数字签名（网易有道），重写程序不能复用其签名；分发走你自己的签证书。

## 参考：原调研期间生成并已清理的临时产物

- 解压前端资源（`%TEMP%\bageshuo-assets`）与历史库只读副本：已清理，可用 `scripts/extract_tauri_assets.js` 重生成；
- 本包保留 `evidence/` 的 baseline JSON 与资源快照 CSV。
