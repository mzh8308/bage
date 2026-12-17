# Changelog

## 0.1.0 (初始骨架版)

- 落地 P0 协议模块：`get_realtime_ticket` 的 HMAC-SHA256 签名骨架（secret 运行时注入、Debug 遮蔽）、`ws/v1/realtime` 帧编解码与阶段机事件（未知事件容错）。
- 落地 P1 骨架：iced 单进程窗口、配置层（32 项设置、serde 容错、原子写入）、存储层（原 schema、参数化 SQL、写入前备份）、106 IPC 规格清单、应用状态机、48k→16k 音频重采样。
- 防御性编程：生产路径不 panic、输入校验、凭据零落盘、降级启动。
- 测试：39 单元测试 + 2 集成测试全部通过。
- 打包：Linux `.deb` 安装包脚本、Windows 交叉编译脚本与 NSIS 安装包脚本。

> 注：真实转写仍需自有合法凭据与抓包校准（签名规范化串 / WS 帧格式在原包中为 Inferred/Assumed）。
