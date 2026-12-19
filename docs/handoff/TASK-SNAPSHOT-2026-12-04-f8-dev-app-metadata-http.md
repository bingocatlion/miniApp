# F8 开发者小程序元数据 HTTP 验收

2026-12-04 完成 `mvp1-console-write-backend` 1.3。标准开发者登录和 TOTP 登记签发的会话经过实际控制台路由链调用 `PATCH /api/v1/dev/apps/{app}`。请求由回环监听的 `mp-server serve` 处理，使用本地 Docker PG17、Redis 和本地文件存储。运行登录继承 `mp_identity_app`、`mp_miniapp_app` 与 `mp_audit_readonly`，未使用数据库超级用户执行 HTTP 业务写入。

## 真实 HTTP 回执

| 验收项 | 实测结果 |
| --- | --- |
| 有权限的元数据更新 | HTTP 200 和业务码 0，应用修订从 4 推进至 5。读回一条含前后修订的审计、一条搜索 upsert 和一条与响应一致的幂等回执。 |
| 相同请求 ID 和内容 | HTTP 200，正文与首次提交相同，带 `X-Idempotent-Replay: true`。 |
| 同请求 ID 改内容 | HTTP 409、3900。 |
| 新请求 ID 提交过期修订 | HTTP 409、3901，`details.current_revision=5`。 |
| 组织移除开发者后重试 | HTTP 404、3000，无重放标记、资源数据和修订详情。 |
| 图标更新时搜索 outbox 插入失败 | 实际 PostgreSQL 约束拒绝插入，HTTP 503、1003。修订仍为 5，图标未附加，审计和搜索队列各保持一条，失败请求没有幂等记录。 |
| 解除故障后用原请求 ID 并发重试 | 两个请求均返回 HTTP 200 和修订 6，其中一个为重放。实际读取 PNG 并回显公开文件 ID。最终审计与搜索队列各两条，重试键只有一条幂等回执。 |

RED 用例在同一生产路由链上实际返回 HTTP 404、1002。挂载后通过 12 项真实控制台 HTTP 合同、5 项元数据数据库合同、13 项幂等中间件合同、7 项幂等写入合同及 1 项搜索 outbox 合同，共 38 项。各套件及其断言可以通过下列命令复验。

```sh
cargo test --locked -p mp-server --features redis-cache \
  --test console_runtime_postgres_contract_test \
  --test dev_app_metadata_postgres_contract_test \
  --test idempotency_middleware_test \
  --test idempotency_tx_postgres_contract_test \
  --test search_outbox_postgres_contract_test -- --test-threads=2
```

复验时使用本地隔离实例的 `TEST_DATABASE_URL` 和 `MP_TEST_REDIS_URL`。测试使用正式存储后端向临时目录写入 PNG，服务通过文件路径读取实际编码字节。

这份回执覆盖 F8 11.4 中 CS-08 的开发者 HTTP 写入口。任务 5.1 和 5.2 继续跟踪 TS/WASM 双引擎验收，以及租户审核、运营审批链路。 [真实 HTTP 验收代码](../../crates/mp-server/tests/console_runtime_postgres_contract_test.rs) · [F8 矩阵](TASK-SNAPSHOT-2026-12-04-f8-console-live-engine-matrix.md)
