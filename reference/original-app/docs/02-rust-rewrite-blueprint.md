# 02 · 纯 Rust 重构蓝图

目标：用 Rust 原生实现替代 Tauri + WebView2 壳，做成单进程桌面应用，并保持账号、历史数据、实时转写协议兼容。

> 数据来源：`bageshuo.exe` 内嵌 Tauri 前端（brotli 解压后 20 个 JS/CSS）+ 二进制字符串；全部为 **Observed**，除标注 Inferred 者。

---

## 1. 现状与目标形态对比

| 层 | 现状（v1.3.2） | 纯 Rust 目标 | 说明 |
|---|---|---|---|
| 主进程 | `bageshuo.exe`（Tauri 2.11.5 + wry 0.55.1 + tao），含 62 个 `bageshuo_lib::*` 模块 | 单个 Rust 进程 | 全部逻辑内聚，无线程间 WebView IPC |
| UI | WebView2（Edge Chromium）+ React/Vite 前端，7 个常驻窗口 → 7 renderer + GPU + browser（15 进程，专用 WS 209 MB） | `iced`（推荐）或 `egui/eframe`，原生绘制 | 无 Chromium，无 GPU 空转；窗口按需创建 |
| 托盘 | tauri tray（类 `com.bageshuo-sic`） | `tray-icon` + `muda` | 原生托盘 |
| 全局热键 | `hotkey-listener.exe` 独立进程（`SetWindowsHookEx` 低级钩子，拦截 RightAlt/RightAlt+Shift/RightAlt+Space） | `windows` crate 低级钩子（保留独立进程也可作为过渡） | 中文输入法兼容是重点回归项 |
| 剪贴板/自动粘贴 | `clipboard-broker.exe` 独立进程（`OpenClipboard` + 模拟 Ctrl+V） | `arboard` + `SendInput`，并入主进程 | 省 1 个进程 |
| 音频 | `cpal` + WASAPI：48 kHz / 4ch → 16 kHz mono | **继续用 `cpal`** | 直接复用 |
| 网络 | `reqwest 0.12.28` + `tokio 1.53.1` + WebSocket + `rustls`、`hmac`、`sha2` | `reqwest` + `tokio-tungstenite`（或沿用 reqwest 的 ws feature）+ `hmac`/`sha2` | ticket 签名需还原 |
| 存储 | `rusqlite`（SQLite，历史库）+ `bageshuo-settings-v2.json` | **继续 `rusqlite`，沿用同一 schema 与路径** | 老数据可直接读 |
| 崩溃上报 | sentry-native + crashpad_handler | 可选：去掉或保留 `sentry` crate | 去掉少一个常驻进程 |
| 更新 | tauri-plugin-updater（minisign 验签） | 自写 `reqwest` 拉更新清单 + 可选 minisign 验签 | 端点见 §4 |

---

## 2. 已还原的 IPC 命令面（106 个，Observed）

来源：解压后的 `assets/*.js` 中 `invoke("...")` 的第一参数；纯 Rust 实现时作为**功能规格清单**逐项覆盖。106 个名称去重后全集可由 `scripts/extract_tauri_assets.js` 复跑验证。

### 2.1 录音 / 语音会话 / 实时流（31）

`append_local_recording` · `begin_local_recording` · `begin_recording_network_retry` · `cancel_dictation` · `cancel_native_audio_capture` · `complete_realtime_dictation` · `discard_local_recording` · `finalize_history_audio` · `finish_dictation` · `get_realtime_ticket` · `get_realtime_ticket_signing_context` · `get_recorder_mode` · `list_audio_input_devices` · `main_renderer_ready` · `notify_input_stopped` · `prepare_native_audio_capture` · `record_realtime_failure` · `recorder_ready` · `recover_local_recording` · `set_active_mode` · `set_recorder_cursor_passthrough` · `set_recorder_duration_warning_visible` · `set_recorder_shortcut_tip_visible` · `start_audio_input_preview` · `start_native_audio_capture` · `stop_audio_input_preview` · `stop_dictation` · `stop_native_audio_capture` · `toggle_dictation` · `update_local_recording` · `update_transcript`

### 2.2 历史 / 云同步 / 用量 / 词汇（25）

`account` · `cleanup_history_audio` · `clear_history` · `delete_cloud_history_items` · `delete_history` · `delete_history_batch` · `export_history_document` · `get_cloud_history_candidates` · `get_cloud_history_snapshot` · `get_history_item` · `get_homepage_activity` · `get_local_history_characters` · `get_local_history_usage` · `get_usage_overview` · `has_local_history` · `history` · `home` · `list_history` · `list_history_ids` · `list_history_page` · `resolve_failed_history_retry` · `retry_failed_history` · `save_history_audio` · `save_share_image` · `vocabulary`

### 2.3 设置 / 账号 / 权限 / 窗口 / 诊断 / 更新 / 退出（50）

`acknowledge_app_exit` · `begin_api_monitor_observation` · `check_for_update` · `clear_login_state` · `close_ask_result` · `close_language_picker` · `get_app_launch_popup` · `get_ask_result` · `get_channel_diagnostics` · `get_login_state` · `get_permission_state` · `get_sentry_user_id` · `get_settings` · `get_target_languages` · `get_telemetry_system_info` · `handle_diagnostic_logs` · `install_update` · `is_legacy_installation` · `mark_app_launch_popup_shown` · `open_app_launch_popup_link` · `open_homepage_activity_link` · `open_language_picker` · `open_login_window` · `open_permission_settings` · `open_privacy_policy` · `open_settings_window` · `open_terms_of_service` · `present_update_notice` · `report_api_monitor_observation` · `report_login_event` · `report_permission_required` · `request_permission` · `restart_app` · `save_account_avatar` · `save_account_nickname` · `select_target_language` · `send_telemetry_event` · `set_dictation_context` · `set_feature_enabled` · `set_history_retention` · `set_hot_word_toast_visible` · `set_hotkey_capture_mode` · `set_hotkeys` · `set_login_state` · `set_onboarding_active` · `set_settings` · `submit_feedback` · `sync_permission_state` · `write_clipboard` · `write_diagnostic_log`

### 2.5 保留的文件名 / 窗口标签

- **窗口 label**：`main`、`recorder`、`settings`、`desktop-pet`、`hot-word-toast`、`island-notice`、`language-picker`、`account-login`；模式：`Ask` / `Dictation` / `Translate`。
- **配置/数据文件**：`%APPDATA%\com.bageshuo\bageshuo-settings-v2.json`、`%APPDATA%\com.bageshuo\bageshuo-history.sqlite3`（+ `-wal`/`-shm`）、`%APPDATA%\com.bageshuo\bageshuo-store.json`、`%LOCALAPPDATA%\com.bageshuo\`（日志、WebView2 数据可弃）。

---

## 3. 数据模型（Observed）

### 3.1 SQLite `bageshuo-history.sqlite3`

```sql
CREATE TABLE history (
  account TEXT NOT NULL, id TEXT NOT NULL, sort_time INTEGER NOT NULL,
  mode TEXT NOT NULL, characters INTEGER NOT NULL, duration_ms INTEGER,
  utterance_id TEXT, audio_file TEXT, item TEXT NOT NULL,
  PRIMARY KEY (account, id)
) WITHOUT ROWID;

CREATE TABLE cloud_history_state(
  partition_key TEXT PRIMARY KEY, schema_version INTEGER NOT NULL, payload TEXT NOT NULL
) WITHOUT ROWID;
```

- `item` 是 JSON 文本：字段含 `id`、`traceId`、`cloudOrigin{environment,baseUrl}`、`sessionId`、文本、模式等；实测样本 mode 为 `dictate`，account 形如 `legacy:account-<hash>`。
- 实测：历史表 97 行、`cloud_history_state` 1 行（payload 约 436 字节）。
- Rust 侧实现：直接用 `rusqlite` 打开同一路径，`PRAGMA journal_mode=WAL`；只读写 `history` / `cloud_history_state`，迁移期先只读校验。

### 3.2 JSON 配置 `bageshuo-settings-v2.json` 顶层键

`acquisition`、`installChannel`、`deviceId`、`sentryDailyAliveDays`、`settings`、`login`、`accountSessionToken`、`history`、`accountProfiles`、`recorderShortcutTipShown`、`launchPopupDisplays`、`typingHintLastShownAtMs`、`desktopPetNoticeActivity`、`fnUsageOverride`、`legacyInstallation`、`legacyAutostartCleanupComplete`

`settings` 内键（共 32 个）：

`theme`、`uiLanguage`、`polishHotkey`、`translateHotkey`、`askHotkey`、`polishHotkeys`、`translateHotkeys`、`askHotkeys`、`asrLang`、`bookedWords`、`targetLanguage`、`autoPaste`、`smartPolish`、`removeTrailingPeriod`、`keepHistory`、`historyRetentionDays`、`showDictationResult`、`showTranslationResult`、`showLiveTranscript`、`desktopPetEnabled`、`desktopPetSize`、`desktopPetAppearance`、`launchAtStartup`、`hideMainWindowOnStartup`、`microphoneDeviceId`、`interactionSounds`、`muteOtherAudioDuringInput`、`whisperMode`、`showInDock`、`testModeEnabled`、`realtimeServerBaseUrl`、`realtimeWebsocketUrl`

`login` 内键：`loggedIn`、`method`、`account`、`userId`、`nickname`、`avatar`、`pci`、`pc`、`tp`、`loggedInAt`。
（凭据类值不入文档，只在运行时读取；重构时同样不要打印/落日志。）

---

## 4. 网络面（Observed）

| 用途 | 端点 |
|---|---|
| 主 API base | `https://dict-typeless.youdao.com` |
| 实时语音 WS | `wss://dict-typeless.youdao.com/ws/v1/realtime`（另见 test/dev 环境与 `ws://127.0.0.1:16521/ws/v1/realtime` 调试端口） |
| 实时票据 | `/api/v1/realtime/tickets`（+ `get_realtime_ticket_signing_context` 返回签名上下文） |
| 语音会话 | `/api/v1/speech-sessions/`、`/api/v1/speech-sessions/{id}/`、`/api/v1/speech-sessions/{id}/recover` |
| 个性化 | `/api/v1/personalization`、`/api/v1/personalization/corrections/{id}/`、`/api/v1/personalization/generations/{id}/correction` |
| 热词 | `/api/v1/hot-words`、`/api/v1/hot-words/{id}/`、`/api/v1/multi-hot-words` |
| 历史同步 | `/api/v1/history/changes`、`/api/v1/history/sync-switch`、`/api/v1/history/delete` |
| 用量 | `/api/v1/usage/overview`、`/api/v1/usage/speech-statistics`、`/api/v1/usage/weekly` |
| 翻译语种 | `/api/v1/translation/target-languages` |
| 登录 | `https://dict.youdao.com/login/acc/login`；登录页 `https://bug.youdao.com/login/index.html#/` |
| 反馈 | `https://dict.youdao.com/...`（feedback/add，见二进制 `../feedback/add`） |
| 更新 | `https://codown.youdao.com/bageshuo/latest-windows.json`、`https://desktop-gray-manager.youdao.com/app/update` |
| 监控/埋点 | `https://dict.youdao.com/monitor/api-monitor`、`https://guard.youdao.com/`（Sentry DSN） |

### 签名（Observed，2026-12-17 由 1.3.2 前端产物还原）

- 二进制含 `get_realtime_ticket_signing_context`、`VITE_TYPLESS_SERVER_KEY_ID`、`VITE_TYPLESS_SERVER_SECRET_KEY` 与 `hmac`/`sha2` crate（后者用于其它场景）。
- **Observed**：签名不是 HMAC，而是 **MD5**。前端函数 `Yp(o, r)`：
  1. 删除参数中的空字符串值；
  2. 键名 `Object.keys().sort()` 字典序；
  3. 追加键名 `key`，值为 secret；
  4. 拼成 `k=v&k=v&...&key=<secret>`，取 MD5 小写 hex 作为 `sign`；
  5. `pointParam` = 排序后的键名（含 `key`）逗号串。
- 参与签名的字段：`product`、`appVersion`、`client`、`mid`、`vendor`、`screen`、`model`、`imei`、`network`、`keyfrom`、`keyid`、`mysticTime`（毫秒时间戳）、`yduuid`、`abtest`。
- 字段名 `keyid` / `mysticTime` / `sign` / `pointParams` 亦出现在 `bageshuo.exe` 字符串表。
- **重要**：签名 secret 原版编在前端产物里（该产物含凭据，已移出仓库、仅本地保留）；重构版改为运行时从 `BAGESHUO_SECRET` 注入，不回退默认值。

---

## 5. 关键协议流程（Observed 阶段名 + Inferred 实现）

从运行日志与前端命令可见的实时转写阶段机：

```
热键按下 (hotkey-listener: RightAlt)
 → toggle_dictation / begin_realtime_dictation
 → prepare_native_audio_capture (cpal/WASAPI 48k 4ch)
 → start_native_audio_capture → 重采样 16k mono，每 160ms 发帧 (1280B/帧)
 → get_realtime_ticket → 连接 wss /ws/v1/realtime
 → 发音频帧 → transcript-first-partial → transcript-final
 → utterance-end-sent → generation-completed
 → complete_realtime_dictation → finalize_history_audio (写入 sqlite + audio)
 → 自动粘贴 (clipboard-broker: 写剪贴板 + SendInput Ctrl+V + 恢复)
```

历史恢复：`recover_local_recording`、`begin_recording_network_retry`、`retry_failed_history`、`resolve_failed_history_retry`。
本地回退：`testModeEnabled` / `realtimeServerBaseUrl` / `realtimeWebsocketUrl` 可指向调试端点（现有配置项，已存在）。

---

## 6. Rust 工程骨架（建议）

```text
bageshuo-rs/
  Cargo.toml
  src/
    main.rs            # 入口：单实例、托盘、事件循环
    app.rs             # 状态机（AppState / Mode: Ask|Dictation|Translate）
    config.rs          # 读写 bageshuo-settings-v2.json（serde）
    store.rs           # rusqlite：history / cloud_history_state（沿用 schema）
    audio/
      mod.rs           # cpal 枚举设备、采集
      capture.rs       # 48k4ch → 16k mono 重采样，帧 1280B / 160ms
    hotkey.rs          # windows crate 低级键盘钩子（RightAlt 系热键）
    clipboard.rs       # arboard 读写 + SendInput 自动粘贴 + 剪贴板快照恢复
    api/
      client.rs        # reqwest，base url 配置
      ticket.rs        # get_realtime_ticket 签名（待还原后实现）
      ws.rs            # wss /ws/v1/realtime 收发协议
      history.rs       # /api/v1/history/* 同步
      usage.rs         # /api/v1/usage/*
    ui/
      main_window.rs   # iced：主页/历史/设置/热词
      recorder_overlay.rs  # 录音浮层（原 label=recorder）
      settings.rs
      language_picker.rs
      toast.rs         # hot-word-toast / island-notice
      pet.rs           # desktop-pet（默认关闭）
    tray.rs            # tray-icon + muda 菜单
    telemetry.rs       # 可选：sentry
```

`Cargo.toml` 依赖建议（均为成熟 crate）：

```toml
[dependencies]
tokio = { version = "1", features = ["rt-multi-thread", "macros", "sync", "time", "net"] }
reqwest = { version = "0.12", features = ["json", "rustls-tls"] }
tokio-tungstenite = { version = "0.24", features = ["rustls-tls-native-roots"] }
cpal = "0.15"
rusqlite = { version = "0.32", features = ["bundled"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
hmac = "0.12"
sha2 = "0.10"
hex = "0.4"
arboard = "3"
windows = { version = "0.58", features = ["Win32_UI_Input_KeyboardAndMouse", "Win32_UI_WindowsAndMessaging", "Win32_System_DataExchange", "Win32_System_Threading"] }
tray-icon = "0.19"
muda = "0.15"
iced = "0.13"           # 或 eframe = "0.29"
uuid = { version = "1", features = ["v4"] }
chrono = { version = "0.4", features = ["serde"] }
```

> 版本号以 crates.io 当前最新稳定为准；首次 `cargo build` 前需先 `rustup default stable`（本机当前未配置默认 toolchain）。

---

## 7. 分期计划与验收标准

| 阶段 | 内容 | 验收（任务管理器口径） |
|---|---|---|
| P0 · 协议还原 | 反汇编/抓包还原 `get_realtime_ticket` 签名 + `ws/v1/realtime` 帧格式；写 `ticket.rs` + `ws.rs` 可独立跑通一次实时转写 | 用自有账号/合法凭据成功拿到 partial/final 文本；记录请求样本（脱敏） |
| P1 · 骨架可编译 | `iced` 主窗 + 托盘 + 全局热键 + cpal 采集 + rusqlite 读历史 + 设置 JSON 读写 | `cargo run` 单进程；能显示历史 97 条；能录音 5 秒存临时文件 |
| P2 · 录音主链路 | 热键 → 录音浮窗 → 实时转写 → 自动粘贴 → 写历史（完整阶段机） | 与原程序同一段语音转写文本一致（人工比对）；历史表新增一行 |
| P3 · 功能补齐 | 设置页全部 32 项、语言选择、热词 toast、账号登录（网页登录回跳或内嵌轻量登录页）、历史/用量/云同步、更新检查、权限 | 106 个命令清单逐项打勾；无回归项清单写进 PR |
| P4 · 打包发布 | `cargo build --release` + MSI/NSIS；迁移 `bageshuo-settings-v2.json` 与 sqlite 兼容读取 | 安装后单进程；**专用 WS ≤ 80 MB、进程数 1–2、空闲 CPU < 3% 单核**；历史记录可见 |

### 迁移/兼容注意

1. **同一数据路径**：`%APPDATA%\com.bageshuo\` 下文件名保持，避免老用户数据丢失；首次启动先备份 `bageshuo-history.sqlite3` 再写入。
2. **账号登录**：原登录依赖 WebView 内嵌的网易账号页并保存 cookie（`urs-phone-web`）。纯 Rust 可选：
   - a) 用系统默认浏览器打开登录页 + 本地回环 OAuth 回调拿 ticket；
   - b) 保留一个按需创建的**隐藏 WebView2 仅做登录**（需要 `webview2-com`/`wry`，但只创建一个按需窗口，不影响常态内存）。
3. **自动粘贴**：原程序用独立 clipboard-broker 进程避免干扰前台焦点；并入主进程时需处理「恢复剪贴板快照」「目标窗口失焦」边界（日志中已有 `ambiguousReadAfterPaste`、`foreignDeniedCount` 等状态）。
4. **desktop-pet**：默认 `desktopPetEnabled=false`（配置实测），重写中默认关闭，按需创建。
5. **关闭行为**：原版点 X 只隐藏到托盘；重写建议提供「关闭到托盘 / 直接退出」两个设置，并在托盘菜单明确标出。

---

## 8. 已知不确定项

| 项 | 状态 | 下一步 |
|---|---|---|
| ticket 签名规范化串、字段名 | **Observed**（MD5 + 字典序 `k=v` + `&key=`；字段 `keyid/mysticTime/sign/pointParam`） | 已实现于 `bageshuo-rs/src/protocol/ticket.rs`，待端到端联调 |
| WS 帧格式 | **Observed**（控制帧文本 JSON `{v:1,type,requestId,utteranceId,payload}`；音频为二进制 PCM16 帧；事件 `{type,payload}`） | 已实现于 `bageshuo-rs/src/protocol/ws.rs`，待端到端联调 |
| 票据请求体形状 | Inferred | 前端走 IPC，组包在 Rust 侧；联调时对照服务端校验 |
| 自动粘贴精确按键序列 | Inferred（日志 `keyDownSent=2,keyUpSent=2,pasteShortcut=ctrl_v`） | 实测对照 |
| 更新 minisign 公钥逻辑 | Observed 存在 minisign 6 次 | 若不保留自动更新可先跳过 |
| 登录复用 cookie 的格式 | Assumed | 从 WebView2 `Default/Cookies` 研究（仅本机、自有账号） |
