# 运营审批列表验收

OpenSpec `mvp1-console-write-backend` 4.1 挂载 `GET /api/v1/admin/approvals`。PlatformAdmin、PlatformSecurity、PlatformAuditor 通过 ADR-0006 对应的目录授权。读取使用 PostgreSQL 只读运营角色。已核验的 `X-Tenant-Id` 将读取限制在该租户，省略该头时查询全平台。分页使用 `created_at` 和 `id` 保持同一时刻创建的审批顺序稳定。

对外字段包含审批 UUID、动作、目标引用、申请人、原因、状态和时间。原因从载荷中读取字符串字段，其他执行数据保留在服务端。错误仍使用控制台原有信封。

实际 API 的 RED 用例在授权运营凭据下收到 HTTP 404/1002。挂载后，本地 Docker 正式 API 合同 15/15。新增用例验证三种读取角色、PlatformReviewer 拒绝、开发者令牌跨面拒绝、显式租户隔离、全平台读取、分页和内部载荷隔离。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test console_runtime_postgres_contract_test -- --test-threads=1
```

[审批服务设计](../detailed-design/services/mp-server.md#146-审批-approvaladminapprovals表-mp_auditapproval) · [OpenSpec 任务](../../openspec/changes/mvp1-console-write-backend/tasks.md)
