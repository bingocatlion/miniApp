# F6 原生 IM 群聊与频道接口门控

`host,im` 的 Swift 和 Kotlin 绑定保留 `AppSession.im()` 私聊入口。构建 `host,im-group` 时增加 50 个显式群聊和频道方法。Android 和 Apple 标准发行脚本及 `legacy-client` 兼容包启用 `im-group`，发行、P2P 和旧客户端兼容配置的 UDL 与改动前逐字节一致。

本机复现了 `direct UDL exposes send_feed_media`。修复后，21 项过滤测试覆盖 128 种组合，Cargo 检查和 Swift、Kotlin 生成通过三种配置。带群聊和 P2P 的 FFI 通过 161 项单测和 4 项集成测试。 [回归记录](../bugfix/BugFix-20261203-uniffi-im-group.md)

F6 为 47/73。7.1 仍跟踪加密声明门控。此阶段验证 UniFFI 公开接口，复用现有 Rust IM 内核及其编译配置。
