# iOS Iroh 依赖兼容

启用 `host,im,p2p-iroh` 后，锁定的 `netdev 0.42.0` 在 iOS 编译时找不到 `libc::in6_ifreq`。修正这处调用后，锁定的 `netwatch 0.16.0` 又因 iOS 缺少 Darwin 路由常量而失败。`libc` 从 0.2.190 开始按 Apple SDK 的头文件区分公开 API。当前工作区的 `parking_lot_core` 需要 `libc 0.2.191`。 [libc 发布记录](https://github.com/rust-lang/libc/releases)

兼容源码保留 `netdev 0.42.0` 和 `netwatch 0.16.0` 的版本及许可证。`netdev` 在 macOS 采集 IPv6 地址标志，其他 Apple 平台复用上游的默认标志。`netwatch` 回移 0.20.2 的 Darwin 路由消息常量，继续用原来的消息解析和通知路径。Cargo 锁定文件只更新这两个源码来源。IM 独立源码包投影会去掉 SDK 专用补丁，网关与兼容宿主的锁定依赖仍可解析。 [netdev 源码](https://docs.rs/crate/netdev/0.48.1/source/) · [netwatch 源码](https://docs.rs/crate/netwatch/0.20.2/source/)

在 Xcode 27.2 下重新构建 `aarch64-apple-ios-sim`，并核对静态库中的 P2P 方法符号。模拟器和物理设备运行验收由 F7 12.2 跟踪。 [构建回执](../gates/evidence/f7-local-ios-iroh-dependencies/receipt.json)
