# F6 原生绑定特性过滤验收

F6 7.1 已完成，进度为 **48/73**。基本 IM、群聊和频道、P2P、动画及预留 E2EE 均有生产 UDL 反向用例。BD-01 过滤测试 23 项通过，128 种组合均未公开管理接口。

Swift、Kotlin 和 C 头均移除 14 个预留操作名称。开启 `e2ee` 的构建按 D15 明确拒绝。只读诊断继续可用，Swift 实际原生入口确认在要求签名前返回 9012。macOS ARM64 和 Android ARM64 的原生符号均通过核对。

- 原生 FFI 167 项通过。
- SwiftPM 36 项通过，4 项跳过。
- Android Gradle 57 项通过，1 项跳过。ARM64 发布 AAR 和仪器测试 APK 构建通过，设备运行由设备矩阵跟踪。 [完整验收](../bugfix/BugFix-20261203-uniffi-reserved-e2ee.md)
