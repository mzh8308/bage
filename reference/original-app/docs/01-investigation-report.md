# 01 · 调研报告：网易叭哥说桌面端性能与架构画像

调研日期：2026-12-16
被测对象：`D:\APP\网易叭哥说\`（版本 1.3.2，数字签名有效，签名主体为网易有道）
样本哈希（sha256）：`bageshuo.exe` = `2df0ff57faca5002a984193c3f656e7787ac400963939da82175218eb49f5321`

---

## 1. 架构画像（Observed）

| 项 | 观测结果 |
|---|---|
| 壳框架 | **Tauri 2.11.5**（二进制内 `tauri-2.11.5`、`wry-0.55.1`、`tauri-runtime-wry`、`tao`） |
| 前端 | React + Vite 打包，资源以 **brotli 压缩**嵌入 exe（`__TAURI_BUNDLE`、`assets/*.js`、`assets/*.css`） |
| 主程序 | `bageshuo.exe` 42.3 MB，Rust 模块前缀 `bageshuo_lib::*`（62 个模块：clipboard_broker、native_audio、windows_overlay、account::cookies、cloud_history、desktop_pet、window_lifecycle、tray、updates、history_store 等） |
| 辅助进程 | `hotkey-listener.exe`（2.5 MB，低级键盘钩子 `SetWindowsHookEx`，C++ 编译产物）、`clipboard-broker.exe`（0.5 MB，剪贴板中转） |
| 网络栈 | `reqwest 0.12.28`、`tokio 1.53.1`、`rustls`、loads `hmac`/`sha2`（ticket 签名，推断） |
| 存储 | `rusqlite`（SQLite）——历史库 `bageshuo-history.sqlite3`；JSON 配置 `bageshuo-settings-v2.json` |
| 音频 | `cpal` + WASAPI（日志：`backend=wasapi inputRate=48000 channels=4 → outputRate=16000`） |
| 插件 | `tauri-plugin-autostart`、`clipboard-manager`、`dialog`、`opener`、`updater` |
| 崩溃上报 | `sentry-native`（`sentry.dll`）+ `crashpad_handler.exe` |
| 窗口类名 | `Tauri Window`；托盘窗口类 `com.bageshuo-sic` |

### 窗口清单（Observed，`EnumWindows` 实测）

| 窗口标题 | 宽度×高度 | 默认状态 | 对应前端 label（推断） |
|---|---:|---|---|
| 网易叭哥说 | 893×608 | HIDDEN（关闭只是隐藏到托盘） | `main` |
| 网易叭哥说录音 | 377×246 | HIDDEN | `recorder` |
| 网易叭哥说伙伴 | 360×540 | HIDDEN | `desktop-pet` |
| 选择翻译语种 | 463×498 | HIDDEN | `language-picker` |
| 网易叭哥说热词 | 377×246 | HIDDEN | `hot-word-toast` |
| 网易叭哥说提示 | 380×140 | HIDDEN | `island-notice` |
| 网易叭哥说设置 | 676×442 | HIDDEN | `settings` |

前端 bundle 中出现的全部窗口 label：`main`、`recorder`、`settings`、`desktop-pet`、`hot-word-toast`、`island-notice`、`language-picker`、`account-login`，以及模式标签 `Ask` / `Dictation` / `Translate`（Observed）。

---

## 2. 性能实测

> 口径说明（重要）：
> - `WorkingSet64`（下文简称 **WS**）= 工作集，**含与其他进程共享的物理页**，同一份共享 DLL 会被每个进程重复计入 → 合计值会远高于实际占用；
> - `WorkingSetPrivate`（**任务管理器“内存”列**）= 专用工作集，只算进程独占且驻留的部分 → 用户肉眼看到的数字；
> - `PrivateMemorySize64`（Commit / 提交大小）= 申请的虚拟内存，不等于驻留物理内存。

### 2.1 bageshuo 进程树基线（2026-12-16 22:34:21 采样，包括全部窗口隐藏时的常态）

| 类型 | 进程数 | WS 合计 | Private WS（任务管理器口径） | Commit | 空闲 CPU（单核%） |
|---|---:|---:|---:|---:|---:|
| msedgewebview2 renderer | 7 | ~473 MB | ~118 MB | ~305 MB | 其中 1 个 ≈ 3–6% |
| msedgewebview2 gpu-process | 1 | 75–102 MB | 44.9 MB | 156 MB | **12–20%** |
| msedgewebview2 browser | 1 | 139 MB | 23.9 MB | 51 MB | 0.5–0.8% |
| msedgewebview2 utility | 3 | 91 MB | ~8.6 MB | ~30 MB | 0 |
| crashpad-handler | 1 | 13 MB | 0.4 MB | 3 MB | 0 |
| bageshuo.exe | 1 | 52 MB | 12.0 MB | 29.7 MB | 0.8–2.1% |
| hotkey-listener.exe | 1 | 17 MB | 1.6 MB | 3.3 MB | 0 |
| **合计** | **15** | **约 860–958 MB** | **209.4 MB** | **637.7 MB** | **约 15–25% 单核** |

关键点（Observed）：

1. 7 个 renderer + GPU + browser 全部在进程启动后约 1 秒内（22:14:41–42）一次性创建，此时 7 个窗口全是 HIDDEN（在托盘）。
2. 点击主窗关闭（日志 `phase=close-request label=main`）后 **只是 hide 到托盘**：15 个进程一个不少，专用 WS 基本不变（209 MB 量级），GPU 仍空转。
3. GPU 进程在无任何用户操作时稳定占用 12–20% 单核；`renderer-client-id=8` 某个隐藏窗口也持续占 3–6%（Inferred：desktop pet 或录音浮窗动画）。
4. `--autoplay-policy=no-user-gesture-required --video-capture-use-gpu-memory-buffer --device-scale-factor=2 --num-raster-threads=4` 出现在所有 renderer 命令行中。未发现 `additionalBrowserArgs` 自定义参数（推断：WebView2 使用默认合成/动画策略）。
5. 磁盘不是问题：安装目录 45 MB；`%LOCALAPPDATA%\com.bageshuo` 78 MB（WebView2 数据目录）；`%APPDATA%\com.bageshuo` 15 MB；历史库本体 733 KB。

### 2.2 全机进程快照（2026-12-16 22:47，4 秒 CPU 采样，313 进程）

| 应用 / 分组 | 进程 | WS (MB) | Private (MB) | CPU（单核%） |
|---|---:|---:|---:|---:|
| ZCode（当时会话工具） | 23 | 2830.8 | 3318.3 | 148.6 |
| svchost（系统服务） | 91 | 1653.5 | 848.2 | 0 |
| Memory Compression | 1 | 1355.0 | 4.0 | 0 |
| 微信（Weixin + WeChatAppEx） | 15 | 1122.4 | 1817.7 | 0 |
| **网易叭哥说（bageshuo 全套）** | **15** | **918.2** | **622.9（该列为 Commit）** | **24.8** |
| 其他 WebView2（SearchHost/Clash） | 12 | 695.1 | 474.3 | 0 |
| NVIDIA 相关 | 8 | 386.8 | 279.0 | 0 |
| Windows Defender | 1 | 349.7 | 466.6 | 0 |
| explorer | 1 | 285.1 | 283.1 | 0 |
| Clash Verge + verge-mihomo | 2 | 176.9 | 166.2 | 0 |

物理内存 16,076 MB，已用 10,088 MB（62.8%）。全机 WS 合计 13,332 MB > 已用物理内存，原因就是 WS 重复计入共享页。

### 2.3 为什么任务管理器里看起来没这么多

| 口径 | 数值（bageshuo 15 进程） | 出现位置 |
|---|---:|---|
| WS（含共享） | 957.3 MB | 我们的早期报表；任务管理器“详细信息”的工作集 |
| **Private WS（专用工作集）** | **209.4 MB** | **任务管理器“进程”页“内存”列** |
| Commit（Private Bytes） | 637.7 MB | 资源监视器“提交大小” |

任务管理器默认把 14 个 bageshuo/msedgewebview2 子进程折叠在“网易叭哥说”应用条目下，只展开后才看到每个子进程，且“内存”列只显示专用 WS。另外 GPU 进程 WS 100 MB 但专用仅 44.9 MB，是因为共享显存/映射被 WS 口径重复计算。

**后续任何验收都请以任务管理器口径（专用 WS）+ CPU + 进程数三项对照，不要用含共享的 WS 承诺收益。**

---

## 3. 根因判断

| 编号 | 假设 | 状态 | 依据 |
|---|---|---|---|
| H1 | 启动即创建全部 7 个 WebView，隐藏 ≠ 销毁 | **Observed** | 7 个 renderer 在 22:14:41 创建；关闭主窗后全存活 |
| H2 | 隐藏窗口/动画持续占用 GPU 合成 | **Inferred**（待对照） | GPU 进程空闲 12–20% 单核；renderer 8 空闲 3–6%；7 个窗口均带 GPU 合成 |
| H3 | 关窗 = 隐藏到托盘，WebView 不回收 | **Observed** | `close-request label=main` 后 15 进程全在、专用 WS 不变 |
| H4 | 历史数据/WAL 不是内存大头 | **Observed** | sqlite 733 KB、WAL 4 MB；EBWebView 磁盘 78 MB |
| H5 | 存在无需改前端的参数级优化空间 | **Assumed**（待 A/B） | 尚未实测 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--disable-gpu` 对照 |

---

## 4. 优化方向（若仍走 Tauri 改造，非纯 Rust 重写）

| 方案 | 预期（任务管理器口径） | 风险 | 建议 |
|---|---|---|---|
| A. WebView2 参数治理（`--disable-gpu`、后台节流） | 可能消掉 GPU 进程 44.9 MB 与 12–20% CPU，但软件渲染可能把负载转给 renderer | 中，必须先 A/B 对照 | 配合做，不单独承诺 |
| B. 窗口懒创建 + 关即销毁 + 浮层合并 | 专用 WS 209 → 110–130 MB，进程 15 → 8–9，GPU 空转大概率消除 | 需改窗口生命周期与前端弹窗路由 | **推荐主力** |
| C. 纯 Rust 原生重写 | 单进程、几十 MB 级、空闲 CPU 个位数 | 工期长，协议签名待还原 | **用户已选方向**，见 `02-rust-rewrite-blueprint.md` |
| D. 小项（desktop pet 默认关、热词提示禁预创建） | 小 | 低 | 顺带 |

---

## 5. 结论

- 可优化空间真实存在，且最大头是 **WebView2 的多 renderer 常驻 + GPU 空转**。
- 原程序主体本来就是 Rust；纯 Rust 重写不需要猜需求，只需按已还原的 IPC/窗口/协议清单逐项实现并回归。
- 纯 Rust 是彻底解决「15 进程、GPU 空转、窗口常驻」的唯一一步到位方案，但协议签名是唯一硬骨头（见蓝图第 5 节）。
