# 网易叭哥说 · Rust 重构工作区

网易叭哥说 Windows 桌面端（v1.3.2 / Tauri 2 + WebView2）**Rust 重构**的现有全部成果归档，
用于跨机器转移与继续开发。所有代码、文档、素材均为本次重构工作产物或脱敏调研资料。

> 安全声明：仓库**不含任何真实密钥、Token、账号凭据**。凭据字段（`accountSessionToken`、
> `login.pci/pc` 等）在调研资料中已脱敏；运行时从本机用户配置读取，不入仓库、不落日志。
>
> 原版前端构建产物（`reference/original-app/frontend/`、`bageshuo-native/www/`）内含第三方
> 签名凭据，已**移出仓库并从历史清除**，仅在本地保留用于比对；因此 `bageshuo-native`
> 无法在干净检出上构建。实时语音签名所需的 secret 由运行时环境变量 `BAGESHUO_SECRET`
> 注入（`BAGESHUO_KEY_ID` 可选，默认 `typeless_pc_main`）。

## 目录结构

```
bageshuo-rewrite/
├── bageshuo-rs/                 # 纯 Rust 重构骨架（iced UI + 数据层 + 协议）
│   ├── src/                     # config / store / protocol(ticket,ws) / ipc / app / audio / main
│   ├── tests/                   # 集成测试（41 项全部通过）
│   ├── docs/                    # EXECUTION-PLAN 等
│   └── packaging/               # deb / Windows NSIS / verify 脚本 + 构建产物
├── bageshuo-native/             # wry 原生 WebView 壳（100% 原版 UI）
│   ├── src/                     # wry + tao + 内置 HTTP 内嵌原版前端
│   ├── www/                     # 原版前端（图片/脚本）+ mock 注入
│   └── packaging/               # NSIS 安装脚本 + setup.exe
├── rune-poc/                    # Rune 自绘复刻验证（历史页，像素级）
│   ├── rune-history-replica.rs  # 复刻源码（Rune element 树）
│   ├── replica.png / original.png / final-overlay.png / final-side-by-side.png
│   └── README.md                # 复刻与校准报告
├── rune-green/                  # Rune 复刻绿色版
│   └── bageshuo-rune/           # bageshuo-rune.exe（Windows 免安装）+ 使用说明.txt
├── reference/
│   ├── original-app/            # 原版调研资料（未含安装器）
│   │   ├── docs/                # 01-调研报告 / 02-重构蓝图 / 03-证据 / 04-交接清单
│   │   ├── assets/              # 原版 UI 图片素材
│   │   └── data-shape/          # SQLite schema + 脱敏 settings 形状
│   └── screenshots/             # 原版各页面截图（复刻校准基准）
├── docs/
│   └── GPUI-REWRITE-PLAN.md     # 下一阶段 GPUI 完整重构任务规划
└── .gitignore                   # 排除 target/ 编译产物等
```

## 当前进展

| 方案 | 状态 | 内存（Windows，参考） | UI 还原度 |
|---|---|---|---|
| 原版（Tauri 2 + WebView2） | 基线，15 进程 | ~860 MB 工作集 / ~604 MB 专用 | 100% |
| `bageshuo-native`（wry 壳） | 可编译，已产出 setup.exe | ~587 MB | 100%（加载原版前端） |
| `bageshuo-rs`（iced 骨架） | 41 测试通过，已产出 deb/setup.exe | ~17 MB（tiny-skia） | 低（自绘骨架） |
| `rune-poc`（Rune 复刻） | 历史页 8 轮像素校准完成 | 估 ~80–120 MB | 历史页 ~95%+（色差 0.8/255） |
| **GPUI 全量重构** | **规划完成（见 docs/GPUI-REWRITE-PLAN.md），待开工** | 目标 ~10–40 MB（DX11 原生） | 目标逐页对齐原版 |

已定决策（顾客确认）：
- 登录方案：**系统浏览器回环 OAuth**（`dict.youdao.com` 登录 → 本地回环回调拿 token），主程序纯 GPUI 无 WebView。
- 联调账号：客户可提供；协议细节已由 1.3.2 前端产物静态还原（**无需抓包**），凭据到位后直接跑端到端。

## 构建与复现

> 编译与测试统一在 GitHub Actions 上执行（`.github/workflows/ci.yml`）：
> `fmt`（ubuntu，仅格式检查）→ `test`（windows，`cargo test` + `clippy`）→ `build`（windows，release + 构件上传）。

### bageshuo-rs
```bash
cd bageshuo-rs
cargo test                 # 单元 + 集成测试
cargo build --release
bash packaging/build-deb.sh        # Linux
bash packaging/build-windows.sh    # 需 mingw-w64 + x86_64-pc-windows-gnu
```

实时转写端到端联调（默认忽略，需自有凭据）：
```bash
BAGESHUO_SECRET=<签名 secret> BAGESHUO_TOKEN=<账号 token> \
  cargo test --test e2e_realtime -- --ignored --nocapture
```

### bageshuo-native
```bash
cd bageshuo-native
cargo build --release            # 需本地存在 www/（已移出仓库）
cargo build --release --target x86_64-pc-windows-gnu
```

### rune-poc
复刻代码依赖 Rune 框架（`anomalyco/rune`，commit `2c7f2465bc9e99670e0e2f924cee549b89154662`）：
```bash
git clone https://github.com/anomalyco/rune.git
cd rune && git checkout 2c7f2465bc9e99670e0e2f924cee549b89154662
cp ../bageshuo-rewrite/rune-poc/rune-history-replica.rs examples/hello/src/main.rs
cargo run -p hello -- --snap out.png --scale 1
```

## 说明（仓库未包含的内容）

- `target/` 编译产物：体积数 GB，已由 `.gitignore` 排除，`cargo build` 可重新生成。
- 原版安装器 `bageshuo.exe`（约 42 MB）：第三方二进制，未入库；调研所需的
  `docs/`、`assets/`、`data-shape/` 均已保留在 `reference/original-app/`。
- `reference/original-app/frontend/` 与 `bageshuo-native/www/`：原版前端构建产物，
  因内含第三方签名凭据已移出仓库并从历史清除，仅本地保留。
- 过程性中间截图（`rune-history-replica-v2..v7.png`）与重复打包 zip 未归档。
