# F6 7.2 Store 云同步服务端验收

Open API 已提供 `POST /v1/open/store:push` 和 `GET /v1/open/store?since=`。服务端使用有效 OAuth 用户凭据确定租户、应用和用户，并检查 `store.sync`。请求中的键带 `base_version`。写入返回已提交版本与冲突，增量读取返回删除墓碑和下一页版本。 [接口契约](../detailed-design/api/catalog.md#15-open-store-增量同步) [服务端设计](../detailed-design/services/mp-server.md#142-kv-同步-storeopenstoresyncpushpull可选能力p5)

隔离 PostgreSQL 17 和受限服务角色先复现写入返回 404，随后验证提交、重放、请求 ID 冲突、混合批次、同键并发、跨作用域拒绝、墓碑、百条分页及值大小限制。停用 scope 后，同一请求 ID 也须通过授权。迁移回滚并重放后记录和墓碑仍可读取，新版本从已有版本之上继续分配。既有 Open 文件预签名及发布实库回归通过。契约生成器、59 项 Node 合同测试及 284 项 Rust 路由合同测试通过。 [实库复验](../../crates/mp-server/tests/open_store_postgres_contract_test.rs)

F6 7.2 继续跟踪 SDK 的持久化推送队列、拉取游标与冲突处理，Swift/Kotlin 的 `StoreClient.sync()`，以及旧 `AuthManager` 调用迁移。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
