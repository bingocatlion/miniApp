# F7 iOS 发布启动与事件入库

2026-12-02 iOS 27.2 Release XCUITest 使用真实 Swift SDK、DiminaKit、本机分发和隔离 PostgreSQL 17.12。下载包与发布摘要一致，小程序收到启动票据，握手返回桥版本 1，发布元数据返回版本 1000。`MPUpdate.track` 和 `flush` 上报一条事件，收件箱与分析 outbox 各新增一条。

旧版 Rust 静态库的对照测试在刷新确认处失败，新版通过 1 项。 [iOS 回执](../gates/evidence/f7-local-ios-published-telemetry/receipt.json) · [复验命令](../../examples/host-demo/ios/README.md)

复用同一 iOS Release 宿主和 SDK，验证 Android API 34 已通过的共用发布 ZIP。SHA-256 为 `2fc299ef466d111546f441d962cf392395912db595e0d37a45777052702aa8f2`。iOS XCUITest 通过 1 项，耗时 29.203 秒，真实签名批次接收 1 条且两张表各新增 1 条。Harmony NEXT 验收继续跟踪。 [Android 回执](../gates/evidence/f7-local-android-published-telemetry-0bccd8b6/receipt.json)
