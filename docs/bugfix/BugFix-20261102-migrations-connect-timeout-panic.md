# mp-migrations 连接在 `connect_timeout` 下 panic（计时器未启用）

- 日期：2026-11-02
- 影响模块：`crates/infra/migrations`（`runner::Conn`，服务启动迁移闸口、`mp-migrate`）
- 发现于：f2 任务 7.6（启动连接角色断言的测试）

## 现象

连接串带 libpq 参数 `connect_timeout`（测试夹具默认加 `connect_timeout=10`，生产 `DATABASE_URL` 也可能带）时，
建立连接即 panic：

```
A Tokio 1.x context was found, but timers are disabled. Call `enable_time` on the runtime builder to enable timers.
```

## 根因

`runner::Conn` 是 diesel-async 的 `AsyncConnectionWrapper<AsyncPgConnection>`，默认的 `Tokio` 运行时只调用
`enable_io()`；tokio-postgres 处理 `connect_timeout` 时需要计时器。

## 修复

新增 `runner::TimedRuntime`：当前线程的 tokio 运行时，调用 `enable_all()`，并实现 diesel-async 的 `BlockOn`。
`Conn` 改为 `AsyncConnectionWrapper<AsyncPgConnection, TimedRuntime>`。

## 防回归

- `serving_role_gate_test` 使用带 `connect_timeout` 的夹具 URL 连接。
- `startup_migration_gate_test -- --include-ignored` 也走同一连接路径。
