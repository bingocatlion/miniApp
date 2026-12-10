# F6 12.1 Android 独立 IM 网关验收

旧 Android 探针单独使用 `--standalone-gateway` 会在安装前要求配对 iOS。新的选项可直接运行 Android 双账号用例。用例复用跨端合同的独立 Auth 与网关进程，并在完成后核对独立网关日志。原 Android＋iOS 选项仍调用既有用例。 [复验命令](../detailed-design/sdk/bindings.md#android-私聊实库合同)

API 34 ARM64 模拟器使用包含 Wire2 回压修复的签名 APK。两个 SDK 实例分别换取凭据并通过实际 WSS 连接独立网关。在线双向收发 2 条，接收端断线后补齐 5 条。历史页与 Docker PostgreSQL 中的会话位置 1–7 一致，独立网关日志记录 9 次投递入队。 [结构化回执](../gates/evidence/f6-android-standalone-im-20261210/receipt.json)

同一 APK 和测试二进制还通过默认进程内网关的双账号合同。本轮使用 Docker 隔离数据库和 Redis，保留原模拟器数据。F6 保持 67/73。任务 12.1 的四端分发依赖继续由 F7 11.1 跟踪。 [任务清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
