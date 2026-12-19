# F7 12.2 Harmony 宿主 P2P

Harmony P2P 主机阶段基于 `edf497f4` 完成。本机原生回归在新增绑定前复现了演示缺少 `app.p2p()`。 [RED 回执](../gates/evidence/f7-local-harmony-p2p-edf497f4/red-receipt.json)

新增的单一 `p2p-iroh` 原生切片复用现有 AppSession 授权、Wire2 运行态和 SDK 线程。ArkTS API 提供认证监听、在线发现、设备变化、认证连接、密文发送与接收、邮箱拉取和确认。邮箱确认使用同一会话保存的最新原始批次。目录和邮箱的 64 位标识以十进制字符串穿过 JavaScript。演示已接入标准 Base64 密文输入，分别呈现直连收据和离线邮箱回执。

已运行严格 TypeScript、11 项 Harmony 演示 Node 测试、16 项 C++ dispatcher 测试、NAPI C++ 语法检查、C 头文件与 OpenSpec 校验。共享 Rust 实现借用缓存的实际 Iroh 核心做 `rustc --emit=metadata -D warnings` 检查，临时输出 727,709 字节后清理。OHOS 两个 Rust 目标均完成离线依赖解析，原 `im` 切片依赖图保持无 Iroh。

开启 `p2p-iroh` 的 macOS SDK 已通过真实 NAPI 双端回环。分别从 SDK 和演示会话执行同一份 1 KiB 直连、设备发现、离线邮箱重放与确认合同，耗时 4.97 秒和 4.59 秒。两份探针只允许回环连接。 [主机运行回执](../gates/evidence/f7-local-harmony-p2p-edf497f4/receipt.json)

普通 IM 切片通过 11 项账号与授权回归，P2P 返回 9012，原有私聊真实回环仍通过两条互发和五条补齐。

在 `ead5442e` 上使用 OpenHarmony 原生 SDK 5.0.1.111 离线构建 `p2p-iroh`。ARM64 与 x86_64 均通过 Rust Release 和 NAPI 链接，每份静态库包含 20 个必需 C ABI 符号和 190 个 Iroh endpoint 相关定义。使用两份 ELF 和 Dimina 1.8.0 通过四模块 DevEco 工程源码装配。 [双架构回执](../gates/evidence/f7-local-harmony-p2p-ohos-ead5442e/receipt.json)

本机只有 OHOS 原生 SDK 与 HDC。ArkTS SDK、DevEco/Hvigor、OHPM 及可用 Harmony 设备仍待提供，HAR、HAP 和双设备界面验收继续跟踪。
