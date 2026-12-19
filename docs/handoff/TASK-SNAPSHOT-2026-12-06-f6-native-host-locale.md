# F6 7.2 原生宿主请求语言

Swift 和 Kotlin 的 `MpSdkBuilder.setLocale` 配置平台分发与 Auth 请求的 `Accept-Language` 以及 `prepareLaunch` 生成的清单 `lang`。默认启动继续使用 `en-US`。显式传入 Rust `LaunchOptions` 时可覆盖单次启动语言。错误格式在创建实例之前被拒绝，支持修正后重试。 [原生设计与示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的宿主请求语言) [回归记录](../bugfix/BugFix-20261206-native-host-locale.md)

本机签名 HTTP 合同核对设备登记使用 `ja-JP`，单次启动使用其显式语言。本机 PostgreSQL 17、Redis 7 和分发服务签发真实启动票据，返回带 `lang=ja-JP` 的清单链接。内核设备会话与基础服务套件共 54 项通过，WASM 宿主编译通过。 [签名合同](../../sdk/core/tests/platform_device_session.rs) [实库回归](../../crates/mp-server/tests/support/native_account_files.rs)

无 IM 和标准 FFI 配置分别通过 96 项和 170 项测试。Swift 实际链接原生库，通过非法配置拒绝、修正后构建和构建后冻结检查。Android Kotlin 示例通过 Release 编译。

F6 当前完成 58/73。7.2 继续跟踪 Store 配额与存储后端、日志和其余宿主端口。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
