# F7 Harmony 演示宿主

私聊控制器负责获取和关闭确切启动票据，管理账号绑定、消息订阅、发件箱状态、历史及重新连接。会话关闭后清空界面快照并拒绝迟到消息。对应实际源码已用严格 TypeScript 和四项本机生命周期用例验证。

两个真实 NAPI 宿主复用本地 Auth、隔离 PG17 和 Wire2 WSS，实际通过控制器在线互发两条，断开后补齐五条，历史序号一致，退出后清除消息和当前票据。 [控制器回执](../gates/evidence/f7-local-harmony-demo-controller-b4819ed0/receipt.json)

ArkUI 演示已接通文件选择、Ed25519 签名适配、发布启动和导航返回时的票据清理。私聊界面复用已验证的控制器，支持选择对端、发送、收件、历史、断开、恢复和退出。工程装配脚本分别提供无 Dimina 依赖的 SDK HAR、容器适配 HAR 和演示入口。

用 Dimina 1.8.0 实际源码与 arm64-v8a、x86_64 SDK ELF 复验装配。控制器及配置共七项测试通过。本机只有 OpenHarmony native SDK 和 HDC，仍需 DevEco 的 ArkTS/Hvigor、OHPM 和可用设备验收。3.4 指定的 x86_64 容器构建还受上游 ARM 编译参数限制。 [工程装配回执](../gates/evidence/f7-local-harmony-demo-source-b27a7a7b/receipt.json)
