# F6 7.2 SDK Store 云同步阶段

SDK 原生 Store 与浏览器内核已根据应用账号持久化云同步状态。Swift 和 Kotlin 可调用 `AppSession.store().sync()`。本地写入先入队，提交回执丢失后可以在重开绑定时重放。增量读取按服务端版本推进并应用删除墓碑，冲突时保留败方值并重试。启动票据须批准 `store.sync`。旧的仅限本地 Store 保留在原命名空间。 [SDK 设计](../detailed-design/sdk/mp-sdk-core.md) [原生调用示例](../detailed-design/sdk/bindings.md)

| 本机验收 | 结果 |
| --- | --- |
| Rust API、SQLite 与回环 HTTP | `platform_device_session` 46 项通过，覆盖丢包后以相同请求 ID 和请求体重发、版本冲突、拉取删除及账号隔离 |
| Rust 内核单测 | 220 项通过，2 项依赖外部旧文件服务的既有用例维持忽略 |
| 浏览器内核 | Chrome 中两项 `wasm_app_store` 通过，使用实际 IndexedDB 和测试 Fetch 响应 |
| Swift | 重新生成 Swift 和 C 头文件，链接当次 Rust 静态库，确认异步接口类型并往返核对 `SyncReport` 三个字段 |
| Kotlin | 重新生成挂起接口，Android Gradle 离线 `:compileReleaseKotlin` 通过 |

Open API 服务端已在前一阶段以隔离 PostgreSQL 验收。本阶段在 SDK 侧使用回环 HTTP 与浏览器 Fetch 夹具。双设备经同一真实服务的同步验收尚未运行。 [服务端回执](TASK-SNAPSHOT-2026-12-05-f6-open-store-sync.md) [SDK 复验记录](../bugfix/BugFix-20261205-sdk-store-sync.md)

OpenSpec F6 当前为 57/73。7.2 的旧 `AuthManager` 调用迁移仍待完成。 [任务清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
