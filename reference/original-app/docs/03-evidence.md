# 03 · 证据台账

日期：2026-12-16 · 对象：网易叭哥说 1.3.2（`D:\APP\网易叭哥说\`）
标注规则：`Observed` = 本机真实命令输出；`Inferred` = 基于观测的推断；`Assumed` = 假设，附验证动作。

## 1. 载体与完整性

| 项 | 值 | 状态 |
|---|---|---|
| `bageshuo.exe` sha256 | `2df0ff57faca5002a984193c3f656e7787ac400963939da82175218eb49f5321` | Observed |
| `hotkey-listener.exe` sha256 | `e49bee063b3f1d5c4141d58814b35293cbc480c1c8c33adf8bf87b5b9c8bf34a` | Observed |
| `clipboard-broker.exe` sha256 | `1c97e30d29af4b639b94f5b776c73343049be854991217820fb6a8c5cdd9d483` | Observed |
| PE 架构 | PE32+ x86-64, 6 sections；`.text` 23.6 MB、`.rdata` 17.2 MB | Observed |
| 数字签名 | Valid，Signer CN=`NetEase Youdao Information Technology (Beijing) Co.,Ltd.` | Observed |
| 版本 | 1.3.2（ProductName 网易叭哥说） | Observed |

## 2. 框架指纹（二进制字符串统计，Observed）

| 关键词 | 计数 / 值 |
|---|---|
| `tauri-2.11.5` | 存在 |
| `wry-0.55.1`、`wry-2.11.4` | 存在 |
| `reqwest-0.12.28`、`reqwest-0.13.4` | 存在 |
| `tokio-1.53.1` | 存在 |
| `bageshuo_lib::*` | 62 个唯一模块路径 |
| `rusqlite` / `sqlite` | 30 / 121 次 |
| `cpal` / `wasapi` | 31 / 5 次 |
| `windows-core` | 4 次 |
| `hmac` / `sha2` | 23 / 24 次 |
| `tauri_plugin_*` | autostart、clipboard_manager、dialog、opener、updater |
| `minisign` | 6 次（updater 验签） |
| `sentry` | 14 次 |

## 3. 进程与内存实测（Observed）

### 3.1 bageshuo 树，窗口打开态（2026-12-16 22:34:21，6 秒采样）

- 15 进程：bageshuo.exe×1、hotkey-listener.exe×1、msedgewebview2×(browser 1 + renderer 7 + gpu 1 + utility 3 + crashpad 1)
- WorkingSet 合计 859.7 MB；Commit 合计 603.6 MB
- 空闲 CPU 合计 ≈ 18% 单核（6 秒窗口）
- renderer 的 `--renderer-client-id` = 5,6,7,8,9,10,11（7 个）
- 所有 webview2 进程 `--user-data-dir=C:\Users\xiaoc\AppData\Local\com.bageshuo\EBWebView`

### 3.2 关闭主窗后（22:45 左右）

- 日志：`[renderer][window-controls] phase=close-request payload={"documentFocused":true,"label":"main","source":"pointer-up"}` → `phase=close-request-completed`
- 7 个 `Tauri Window` 全部 `IsWindowVisible=False`，只剩托盘类 `com.bageshuo-sic` 可见
- 进程数仍 15，WS 958.3 MB / Commit 630.9 MB（未释放）

### 3.3 三口径同测（22:49 左右，同一时刻）

| 进程 | WS（含共享） | PrivateWS（任务管理器列） | Commit |
|---|---:|---:|---:|
| msedgewebview2 #20 (20720) | 116.9 MB | 48.2 MB | 77.8 MB |
| msedgewebview2 #17 (28064) | 120.9 MB | 46.8 MB | 73.4 MB |
| msedgewebview2 #14 gpu (16500) | 100.1 MB | 44.9 MB | 156.0 MB |
| msedgewebview2 #12 browser (20464) | 145.1 MB | 23.9 MB | 51.2 MB |
| bageshuo.exe (23888) | 57.2 MB | 12.0 MB | 29.7 MB |
| msedgewebview2 #23 (27964) | 55.1 MB | 5.7 MB | 36.8 MB |
| msedgewebview2 #18 (11160) | 66.3 MB | 4.8 MB | 50.3 MB |
| msedgewebview2 #15 (16616) | 43.6 MB | 4.4 MB | 13.5 MB |
| msedgewebview2 #22 (14924) | 64.5 MB | 4.4 MB | 53.6 MB |
| msedgewebview2 #19 (28636) | 53.5 MB | 4.3 MB | 36.4 MB |
| msedgewebview2 #21 (20088) | 53.8 MB | 3.7 MB | 35.6 MB |
| msedgewebview2 #16 (10000) | 21.5 MB | 2.2 MB | 8.8 MB |
| msedgewebview2 #24 (196) | 27.8 MB | 2.0 MB | 8.4 MB |
| hotkey-listener (20892) | 18.1 MB | 1.6 MB | 3.3 MB |
| msedgewebview2 #13 crashpad (8792) | 13.1 MB | 0.4 MB | 3.1 MB |
| **合计 15 进程** | **957.3 MB** | **209.4 MB** | **637.7 MB** |

### 3.4 空闲 CPU 归因（5–6 秒采样，单核%）

- gpu-process (16500)：12–20%
- renderer-client-id=8 (20720)：3.1–6.4%
- bageshuo.exe：0.8–2.1%
- browser：0.5–0.8%
- 其余：0

### 3.5 窗口清单（EnumWindows，Observed）

| 标题 | 类 | 可见 | 尺寸（关闭到托盘时） |
|---|---|---|---|
| 网易叭哥说录音 | Tauri Window | False | 377×246 |
| 网易叭哥说伙伴 | Tauri Window | False | 360×540 |
| 选择翻译语种 | Tauri Window | False | 463×498 |
| 网易叭哥说热词 | Tauri Window | False | 377×246 |
| 网易叭哥说提示 | Tauri Window | False | 380×140 |
| 网易叭哥说 | Tauri Window | False | 893×608 |
| 网易叭哥说设置 | Tauri Window | False | 676×442 |
| com.bageshuo-siw | com.bageshuo-sic | True | 13×13（托盘） |

## 4. 前端资源解包（Observed）

- 方法：Node `zlib.brotliDecompressSync`，在 `bageshuo.exe` 中定位 `assets/<name>.js|css` 字符串，从紧邻偏移做 brotli 解压。
- 结果：`assets/` 下 20 个 JS/CSS 全部解出（`scripts/extract_tauri_assets.js`）。
- 主 bundle：`assets/index-Cpn7q-wO.js` 解压后约 529 KB；`assets/App-BAwCVb1O.js` 约 451 KB。
- 前端框架：React（`react-dom`、`createRoot`、`useSyncExternalStore`、`jsx-runtime` 均出现）。

## 5. SQLite 与配置（Observed）

- 历史库表：`history`（account, id, sort_time, mode, characters, duration_ms, utterance_id, audio_file, item）、`cloud_history_state`（partition_key, schema_version, payload）。
- 行数：history 97、cloud_history_state 1；样本 `mode` 全为 `dictate`。
- `bageshuo-settings-v2.json` 顶层 16 键；`settings` 下 32 键（清单见 `02-rust-rewrite-blueprint.md` §3.2）。
- 凭据字段（`accountSessionToken`、`login.pci/pc` 等）**不摘录**；重构时也不应写进日志/仓库。

## 6. 网络端点（Observed，二进制字符串）

- `https://dict-typeless.youdao.com` + `/api/v1/realtime/tickets`、`/api/v1/speech-sessions/`、`/api/v1/personalization/...`、`/api/v1/hot-words`、`/api/v1/usage/...`、`/api/v1/history/{changes,sync-switch}`、`/api/v1/translation/target-languages`
- `wss://dict-typeless.youdao.com/ws/v1/realtime`（dev/test 环境对应域名；本地调试 `ws://127.0.0.1:16521/ws/v1/realtime`）
- `https://codown.youdao.com/bageshuo/latest-windows.json`、`https://desktop-gray-manager.youdao.com/app/update`
- `https://dict.youdao.com/login/acc/login`、`https://bug.youdao.com/login/index.html#/`
- `https://dict.youdao.com/monitor/api-monitor`、`https://guard.youdao.com/...`

## 7. 未验证 / 待还原

| 项 | 状态 | 验证动作 |
|---|---|---|
| `get_realtime_ticket` 签名规范化串 | Inferred（HMAC-SHA256 推断） | 反汇编 `bageshuo.exe` 中 `get_realtime_ticket_signing_context` 相关函数；或用自有账号对照抓包 |
| WS 帧编码（JSON / 二进制） | Assumed | 本地 16521 调试端口抓包确认 |
| 自动粘贴按键序列 | Inferred | 对照 `clipboard-broker` 日志 `keyDownSent/keyUpSent/pasteShortcut` |
| 纯 Rust 重写后的内存数字 | Assumed（目标值） | 原型完成后用 `scripts/collect_baseline.ps1` 同口径复测 |
| `--disable-gpu` 对照实验 | NOT RUN | 设置 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--disable-gpu` 后重启 app 复测，测完清除；注意该操作关闭当前工具有影响需用户确认 |
| 全机 313 进程明细 | Observed（快照 CSV 在 `evidence/resource-snapshot-raw.csv`） | 直接查看 |
