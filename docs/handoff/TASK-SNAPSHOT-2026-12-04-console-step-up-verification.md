# 控制台二次认证验证

OpenSpec `mvp1-console-write-backend` 3.2 在真实 `POST /api/v1/{dev,tenant,admin}/auth/mfa:verify` 资源上增加已登记会话的验证。请求使用 Bearer、`challenge_id` 和 `totp`。成功响应返回原会话的 `access_token` 与 `expires_in`，客户端复用原 `X-Request-Id` 提交敏感操作。

PostgreSQL 在账号和会话锁内消费挑战、更新全账号最近 TOTP 步并提交审计。Redis 随后保存匹配管理面、身份租户、账号和会话的证明，TTL 为 300 秒。失败次数上限为五次，恢复码不能通过该分支。验证完成后 Redis 写入超时返回 503/1003，客户端可申请下一挑战并使用后续 TOTP 步。

本地 PostgreSQL 17 和 Redis 合同测试覆盖同会话验证、跨会话挑战与证明复制、挑战和证明过期、已用挑战及 TOTP 步重放、五次失败后锁定、恢复码、Redis 无响应、撤销，以及原请求 ID 进入幂等事务并重放相同成功信封。测试经过实际 MFA HTTP 资源，敏感写入通过使用生产检查与事务的夹具路由验证。运营审批使用这些能力的验收在阶段 4。

RED 在有效 TOTP 时收到 HTTP 401/1104，GREEN 三项 MFA 合同测试通过。0089 在独立 PostgreSQL 上通过 up/down/up。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test console_mfa_enroll_postgres_contract_test -- --test-threads=1
```

[身份服务设计](../detailed-design/services/mp-identity.md) · [OpenSpec 任务](../../openspec/changes/mvp1-console-write-backend/tasks.md)
