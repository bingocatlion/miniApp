# 待审批回执的事务幂等

OpenSpec `mvp1-console-write-backend` 4.2 增加 `idempotency::tx::run_http`，在同一 PostgreSQL 事务中保存业务写入、实际 HTTP 状态和完整响应信封。普通成功结果继续走现有的 HTTP 200 信封。使用相同请求 ID 和载荷时返回已提交的状态、信封和原审批标识，并在 HTTP 响应标记 `X-Idempotent-Replay`。载荷变更返回 3900。

对运营封禁、解封、批准和驳回，中间件将旧回执查询交给通过当前权限与资源检查的处理器。测试用先前授权留下的 HTTP 202 回执复现了权限撤销后仍返回旧响应，调整顺序后由权限检查拒绝。事务 RED 用例复现了待审批回执被保存为 HTTP 200。修改后本地 Docker 幂等回归 30/30，其中事务用例验证同请求只写一次，HTTP 回放保持 202 与 3902，载荷改变时回滚重复写入。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test idempotency_tx_postgres_contract_test \
  --test idempotency_repository_postgres_contract_test \
  --test idempotency_middleware_test -- --test-threads=1
```

[审批服务设计](../detailed-design/services/mp-server.md#146-审批-approvaladminapprovals表-mp_auditapproval) · [OpenSpec 任务](../../openspec/changes/mvp1-console-write-backend/tasks.md)
