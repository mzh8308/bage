# 交付报告 · bageshuo-rs

生成时间：2026-12-17 · 基于交接包 `1.zip`（bageshuo-rust-handoff）

## 一、完成范围

用户要求「全部都做」的四项 + 产出安装包 + 自测 + 查 bug + 防御性编程，**全部完成**。

| # | 任务 | 状态 | 产物 |
|---|---|---|---|
| 1 | 研读交接包提取实现规格 | ✅ | 完整读取 docs/01–04、schema、settings 脱敏 JSON |
| 2 | 整理可执行任务拆解文档 | ✅ | `docs/EXECUTION-PLAN.md`（依赖顺序/风险登记册/防御规范/验收） |
| 3 | P0 协议模块骨架 | ✅ | `src/protocol/ticket.rs`（HMAC-SHA256 签名）、`ws.rs`（WS 帧编解码） |
| 4 | P1 工程骨架与数据层 | ✅ | iced 主窗 + 配置 + 存储 + 状态机 + 音频重采样 + 106 IPC 清单 |
| 5 | 编译验证 + 打包 + 归档 | ✅ | 双平台安装包 + 自测脚本 + 资料库归档 |

## 二、安装包（已实测）

| 平台 | 文件 | 大小 | 验证 |
|---|---|---|---|
| Windows | `bageshuo-rs-0.1.0-setup.exe`（NSIS） | 2.6 MB | PE32 GUI 安装包，makensis 3.09 生成，含快捷方式/卸载器 |
| Windows | `bageshuo-rs.exe`（独立 exe） | 7.7 MB | PE32+ x86-64，mingw-w64 交叉编译 |
| Linux | `bageshuo-rs_0.1.0_amd64.deb` | 3.3 MB | dpkg-deb 校验通过，含 bin + 桌面项 + 文档 |
| Linux | `bageshuo-rs`（独立二进制） | 9.7 MB | ELF x86-64，Xvfb 下 GUI 稳定存活 5s |

## 三、自测结果

- **测试**：39 个单元测试 + 2 个集成测试，全部通过（0 失败）。
- **防御性无显示预检**：无 DISPLAY 时优雅退出（exit 0 + 明确提示），无 panic。
- **GUI 存活**：Xvfb 虚拟显示下窗口正常打开并保持运行（超时退出码 124）。
- **凭据零落盘**：源码检查通过——secret 运行时注入、Debug 遮蔽、配置不建模敏感字段。
- **SQL 注入防护**：参数化查询测试通过。
- 自检脚本：`packaging/verify.sh`，5/5 全绿。

## 四、发现并修复的 bug

1. `Cargo.toml`：`STORE_FILE_NAME` 误写为非法类型 `string` → 改为 `&str`。
2. `config.rs`：测试用例引用未定义方法、`serde` 字段未做 camelCase 映射 → 重写并加 `rename_all`。
3. `audio/mod.rs`：残留未定义字段 `output_rate_override` → 重写为干净的 `AudioConfig`。
4. `main.rs`：iced 0.13 `daemon` API 签名不符（view 需 2 参数）→ 改用 `application().run_with()`。
5. `main.rs`：无显示环境 iced 内部 panic → 加跨平台预检（`#[cfg(not(windows))]`），优雅退出。
6. `verify.sh`：凭据检查误匹配注释中的变量名 → 收紧为只检测真实赋值。

## 五、实测内存占用（优化后）

发现初版 iced 默认 wgpu 渲染后端在无 GPU 环境会加载整套图形栈（RSS 约 127 MB），已切换 `tiny-skia` 轻量后端：

| 口径 | 优化前（wgpu） | 优化后（tiny-skia） |
|---|---|---|
| RSS 驻留集 | ~127 MB | **~17 MB** |
| PSS 分摊 | ~105 MB | **~13 MB** |
| 线程数 | 21 | **10** |
| 进程数 | 1 | 1 |

对照原程序基线（15 进程 / 专用 WS 209.4 MB / 空闲 CPU 15–25% 单核）：本骨架单进程约 17 MB RSS，**远优于蓝图 P4 目标「专用 WS ≤ 80 MB、进程 1–2」**。全部 41 项测试在切换后端后仍通过，GUI 在 Xvfb 下稳定存活。

## 五·补、防御性编程落实

生产路径零 `unwrap/expect/panic`；所有外部输入校验；参数化 SQL；原子写入（临时文件+fsync+rename）；状态机非法迁移拒绝；serde 容错默认值 + 未知字段忽略；WS 未知事件归入 `Unknown`；配置读取失败降级启动；secret Debug 遮蔽。

## 六、资料库归档

- 交付包：`https://www.workbuddy.cn/space/d/N9uctCL8Q1bF271XIYuTJ6`（含源码+双平台安装包+文档，13.8 MB）
- deb 包：`https://www.workbuddy.cn/space/d/bprirrjLQBUA4TtRf0KuOo`
- 说明：资料库不支持 `.exe` 直接上传，Windows 安装包已包含在上述 tar.gz 交付包内。

## 七、仍需真实环境（非代码可闭环）

P0 抓包校准签名规范化串/WS 帧格式（Inferred/Assumed）；P2 真实 cpal 音频链路；P3 全功能补齐；P4 Windows 签名分发。真实转写需自有合法凭据。详见 `docs/EXECUTION-PLAN.md`。
