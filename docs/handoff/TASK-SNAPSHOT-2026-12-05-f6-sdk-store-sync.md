# F6 7.2 SDK Store 云同步阶段

SDK 原生 Store 与浏览器内核已根据应用账号持久化云同步状态。Swift 和 Kotlin 可调用 `AppSession.store().sync()`。本地写入先入队，提交回执丢失后可以在重开绑定时重放。增量读取按服务端版本推进并应用删除墓碑，冲突时保留败方值并重试。启动票据须批准 `store.sync`。旧的仅限本地 Store 保留在原命名空间。 [SDK 设计](../detailed-design/sdk/mp-sdk-core.md) [原生调用示例](../detailed-design/sdk/bindings.md)

| 本机验收 | 结果 |
| --- | --- |
| Rust API、SQLite 与回环 HTTP | `platform_device_session` 46 项通过，覆盖丢包后以相同请求 ID 和请求体重发、版本冲突、拉取删除及账号隔离 |
| Rust 内核单测 | 220 项通过，2 项依赖外部旧文件服务的既有用例维持忽略 |
| 浏览器内核 | Chrome 中两项 `wasm_app_store` 通过，使用实际 IndexedDB 和测试 Fetch 响应 |
| Swift | 重新生成 Swift 和 C 头文件，链接当次 Rust 静态库，确认异步接口类型并往返核对 `SyncReport` 三个字段 |
| Kotlin | 重新生成挂起接口，Android Gradle 离线 `:compileReleaseKotlin` 通过 |
| 双设备实库同步 | 两个原生 SDK 实例经真实 Auth、分发和 Open API 绑定同一账号，核对二进制传输、冲突副本、最终值传播和 PostgreSQL 删除墓碑 |

双设备用例使用独立设备密钥和 SQLite 目录，服务依赖运行在本地隔离 Docker。丢包后按原请求 ID 重放的场景由独立的 SDK 回环合同覆盖。 [服务端回执](TASK-SNAPSHOT-2026-12-05-f6-open-store-sync.md) [实库用例](../../crates/mp-server/tests/support/native_account_store.rs) [SDK 复验记录](../bugfix/BugFix-20261205-sdk-store-sync.md)

本机运行清单令牌和 Open Store 两套 PostgreSQL 合同，共 19 项通过。另有 5 项既有跨语言宿主用例保持忽略，可使用各自的设备或浏览器夹具单独执行。

```bash
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server \
  --no-default-features --features miniapp-distribution,miniapp-sdk-oauth,redis-cache \
  --test manifest_token_repository_postgres_contract_test \
  --test open_store_postgres_contract_test -- --test-threads=2
```

OpenSpec F6 当前为 57/73。7.2 的旧 `AuthManager` 调用迁移仍待完成。 [任务清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
