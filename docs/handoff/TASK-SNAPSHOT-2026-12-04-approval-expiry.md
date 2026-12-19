# 审批到期清理

OpenSpec `mvp1-console-write-backend` 4.4 到期清理项已实现。后台 `approval_expiry` 使用 Audit worker 角色和 PostgreSQL 租约，每批处理最多 1,000 条到期的待审批记录。清理跳过锁定行，在同一事务提交 `expired` 状态和对应审计。租户状态、未到期审批及已裁决审批保留原有结果。

RED 在真实数据库中得到 0 条处理记录，预期为 1,000。实现后，清理与调度回归 12/12。受限 Audit worker 跨两个租户更新 1,001 条记录，验证到期边界、锁释放后续跑、过期租约拒绝和逐条审计。真实运营列表合同复用后台清理器，并由 PlatformAuditor 通过带租户范围的 HTTP 请求读到 `expired`。

4.4 继续跟踪两人裁决、裁决时的有效期复核和批准与驳回的并发竞争。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test ttl_cleaner_postgres_contract_test --test worker_scheduling_test -- --test-threads=1
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test console_runtime_postgres_contract_test should_list_scoped_approvals_with_only_public_fields -- --exact
```

[审批服务设计](../detailed-design/services/mp-server.md#146-审批-approvaladminapprovals表-mp_auditapproval) · [OpenSpec 任务](../../openspec/changes/mvp1-console-write-backend/tasks.md)
