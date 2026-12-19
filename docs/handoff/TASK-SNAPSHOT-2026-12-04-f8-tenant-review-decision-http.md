# F8 租户审核裁决 HTTP 验收

2026-12-04 完成 OpenSpec `mvp1-console-write-backend` 2.3。受权审核员通过真实租户域名登录，使用生产控制台路由向 `POST /api/v1/tenant/reviews/{id}:decide` 提交裁决。回环监听的 `mp-server serve` 使用本地 Docker PostgreSQL 17.12 和 Redis 7.4.12，业务数据库登录为受限角色。

| 验收项 | 实际结果 |
| --- | --- |
| 同修订、不同请求 ID 的两个并发 HTTP 裁决 | 一笔 200、0，另一笔 409、3901，`current_revision=5` |
| 已提交请求重复发送 | 响应正文与第一次完全相同，带 `X-Idempotent-Replay: true` |
| 审核单的领取关系变化后再次重复发送 | 409、3204，无重放标记和修订详情 |
| 数据库最终状态 | 一个已批准的审核单、一笔版本推进、一条对应审计和一份可重放响应，竞争失败的请求没有幂等回执 |

RED 在真实租户登录后收到 404、1002，确认裁决路由尚未挂载。GREEN 通过 13 项真实控制台 HTTP 合同、4 项审核数据库合同、13 项幂等中间件合同及 7 项幂等数据库合同，共 37 项。首次并行复跑的两个既有 MFA 登记用例超过客户端 4 秒超时，保持原断言和超时配置串行复跑全部通过。

```sh
cargo test --locked -p mp-server --features redis-cache \
  --test console_runtime_postgres_contract_test \
  --test tenant_review_decision_postgres_contract_test \
  --test idempotency_middleware_test \
  --test idempotency_tx_postgres_contract_test -- --test-threads=1
```

复验通过 `TEST_DATABASE_URL` 和 `MP_TEST_REDIS_URL` 连接隔离的本地测试服务。这份回执覆盖 F8 CS-08 的租户审核 HTTP 写入口，完整 TS 和 WASM 矩阵由 5.1 与 5.2 验收。 [HTTP 合同](../../crates/mp-server/tests/console_runtime_postgres_contract_test.rs) · [事务回执](TASK-SNAPSHOT-2026-12-04-tenant-review-decision-transaction.md)
