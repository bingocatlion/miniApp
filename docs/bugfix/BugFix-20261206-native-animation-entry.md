# 原生应用动画入口和独立构建

启用 `animation` 时，UniFFI 已生成可供受信宿主独立创建的 `AnimationManager`，应用的 `MediaClient` 缺少对应入口。生成合同在 Swift 上复现了此缺口。`MediaClient.animation()` 现在同时要求 `host` 和 `animation` 构建特性，返回的管理器在访问时验证同一个应用绑定和启动票据。 [绑定生成合同](../../sdk/bindings-ffi/tests/host_foundation_test.rs) [调用示例](../detailed-design/sdk/bindings.md)

应用启动分别声明 `media` 和 `animation`。缺少动画权限返回 `3004`，关闭票据后持有的管理器返回 `1302`。实库回归用两个已发布应用区分这两种权限配置。 [原生授权合同](../../crates/mp-server/tests/support/native_account_virtual_files.rs)

单独编译原生 `animation` 曾因缓存媒体仍调用 JPEG/PNG 编码模块而失败。两个调用方均在原生目标使用共享编码器，模块现在按目标平台编译。WebP 仍由 `media` 特性启用。 [共享编码模块](../../sdk/core/src/media/mod.rs)
