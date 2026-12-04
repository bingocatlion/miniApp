# 租户封禁与解封的审批申请

OpenSpec `mvp1-console-write-backend` 4.3 挂载封禁与解封的申请端点。按 ADR-0006 校验运营权限及近期 TOTP。请求路径确定目标，显式 `X-Tenant-Id` 必须与目标一致。申请包含非空原因，可携带 `expected_revision` 校验客户端看到的版本。PostgreSQL 加锁读取实际状态和修订，登记有效期 24 小时的待审批记录与申请人最高适用角色。

审批、运营收件箱和邮件投递意图、审计、HTTP 202 和 3902 回执在同一事务提交。同请求 ID 在同目标重放原回执，在不同目标有各自的作用域。申请提交后的租户保留原状态和修订，R7 撤销任务仍由执行阶段产生。

RED 在真实运营会话中获取到 HTTP 404/1002。实现后，本地正式 API 回归 16/16。覆盖封禁和解封申请、同目标并发重放、跨目标隔离、修订冲突及租户状态读回。测试在邮件队列写入处注入故障，审批、审计、收件箱和幂等回执全部回滚；撤销运营角色后，先前的回执不再可读。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test console_runtime_postgres_contract_test -- --test-threads=1
```

[审批服务设计](../detailed-design/services/mp-server.md#146-审批-approvaladminapprovals表-mp_auditapproval) · [OpenSpec 任务](../../openspec/changes/mvp1-console-write-backend/tasks.md)
