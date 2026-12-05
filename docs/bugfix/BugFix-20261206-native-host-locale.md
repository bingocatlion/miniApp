# 原生宿主启动语言

Swift 和 Kotlin 的启动方法此前始终使用默认启动选项。`MpSdkBuilder.setLocale` 将语言标签交给 Rust 内核。启用该配置后，实例的分发与 Auth 请求应用 `Accept-Language`，`prepareLaunch` 将同一语言写入清单链接。Rust 调用方显式传入 `LaunchOptions` 时，该次检查继续使用传入的语言。 [原生接口](../detailed-design/sdk/bindings.md#swift-和-kotlin-的宿主请求语言)

内核在创建实例之前拒绝格式错误的标签。宿主可修正同一构造器后重试。已有实例按存储根隔离，同一个根上构造器的语言需要匹配才能复用。无 IM 与标准绑定包含相同的语言入口。 [绑定回归](../../sdk/bindings-ffi/tests/host_foundation_test.rs)

本机 HTTP 合同核对了设备登记默认请求头及启动请求的单次覆盖。原生 FFI 联调通过本地分发服务签发启动票据，核对清单 `lang`。 [签名请求回归](../../sdk/core/tests/platform_device_session.rs) [实库回归](../../crates/mp-server/tests/support/native_account_files.rs)
