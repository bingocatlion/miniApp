# F7 iOS Iroh 构建

2026-12-02 在 iOS 模拟器构建中依次复现 `netdev` 和 `netwatch` 的 Apple API 导入错误。回移上游兼容处理后，含 `p2p-iroh` 的 ARM64 静态库通过锁定构建及 P2P 符号检查。单独导出的 IM 兼容宿主和独立网关均通过锁定依赖图验证。

iOS 模拟器的应用链接和实际双设备收发继续由 F7 12.2 验收。 [构建回执](../gates/evidence/f7-local-ios-iroh-dependencies/receipt.json)
