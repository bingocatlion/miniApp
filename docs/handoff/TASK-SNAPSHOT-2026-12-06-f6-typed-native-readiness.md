# F6 7.2 原生强类型就绪快照

Swift 与 Kotlin 可通过 `MpSdk.readiness()` 和 `AppSession.readiness()` 读取内核的六轴 `ReadinessVector`。应用快照显示当前启动票据批准的能力。宿主 JSON 接口由同一个就绪向量序列化，包含 Dimina 需要的桥模块清单。 [绑定说明与示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的就绪快照) [问题记录](../bugfix/BugFix-20261206-typed-native-readiness.md)

无 IM 与标准 FFI 构建分别通过 93 和 166 项测试。生成的 Swift 和 Kotlin/JVM 各在 macOS 加载同次构建的原生 SDK，读取 `Ready`、`Unbound`、`Offline` 及关闭后的 `Stopped`。 [生成与生命周期回归](../../sdk/bindings-ffi/tests/host_foundation_test.rs)

本机 PostgreSQL 17、Redis 7 和实际 Auth 验证同一账号的两个应用分别得到 `store` 与 `file` 能力。关闭文件应用票据后，其快照返回 `1302`，Store 应用的快照仍可读取。F6 保持 58/73，7.2 的应用文件门面等契约继续跟踪。 [票据隔离合同](../../crates/mp-server/tests/support/native_account_virtual_files.rs) [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
