# 原生宿主及应用就绪快照

生成测试曾因 Swift 没有 `AppSession.readiness()` 返回的强类型向量而失败。UniFFI 现在直接复用 Rust 的 `ReadinessVector` 及六个状态枚举。宿主快照和应用快照各自读取原有内核入口。Dimina 使用的 JSON 接口从同一宿主向量序列化，并附带桥模块清单。 [绑定生成回归](../../sdk/bindings-ffi/tests/host_foundation_test.rs) [使用示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的就绪快照)

本机 PostgreSQL 17 与 Redis 7 验证两个同账号应用分别读到 `store` 和 `file` 能力。关闭文件应用的启动票据后，其快照返回 `1302`，另一个应用继续读取 Store 就绪状态。无 IM 和标准原生构建均通过生成回归。 [票据隔离合同](../../crates/mp-server/tests/support/native_account_virtual_files.rs)
