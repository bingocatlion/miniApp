# 租户谓词 backlog（f2 任务 7.5）

记录尚未满足四层隔离要求的仓储方法。要求如下：
- 查询都在 `TenantTx::run` 中执行，并带 `tenant_id` 谓词；跨租户查询改用 `TenantTx::run_system`。
- 合规由 `assert_tenant_predicate!` 证明。
- 表级 RLS 已由 `tenant_rls_shared_cases!` 在 5 张 public 表上验证：`tenants`、`users`、`files`、`auth_refresh_sessions`、`auth_session_outbox`。

依据：用户决定（2026-11-02，方案 C“拆分责任”）。
- f2 负责数据库层防线，并完成 `tenant`、`file` 仓储的改造。
- 登录与会话的三个核心仓储已由 f3 任务 2.10 验证。
- G2（f2 任务 8.2）只要求 f2 负责的条目为零；本表剩余条目在 f3 的闸口清零。

## f2 负责（已清零）

| 仓储 | 状态 | 证明 |
|---|---|---|
| `DieselTenantRepository`（`public.tenants`） | 已合规 | `repository_tenant_predicate_test::tenant_repository_methods_carry_tenant_predicates` |
| `DieselFileRepository`（`public.files`） | 已合规 | `repository_tenant_predicate_test::file_repository_methods_carry_tenant_predicates` |
| `DieselMenuRepository`（`routers`）、`DieselCasbinRepository`（`casbin_rule`） | 豁免 | `rls-exempt.json` `exempt` |

## f3 负责（已清零）

## f3 验收记录

| 仓储 | PostgreSQL 租户谓词合同 | 跨租户范围 |
|---|---|---|
| `DieselUserRepository` | `user_repository_postgres_contract_test::user_repository_methods_carry_tenant_predicates` | 旧账号定位使用只读身份事务，全局列表使用运营只读事务 |
| `DieselAuthRefreshSessionRepository` | `auth_refresh_session_repository_postgres_contract_test::refresh_repository_methods_carry_tenant_predicates` | 兼容哈希和前缀先解析归属，全局列表使用运营只读事务 |
| `DieselAuthRefreshSessionRepository` 的 `AuthSessionOutboxRepository` 实现 | `auth_session_outbox_postgres_contract_test::auth_session_outbox_methods_carry_tenant_predicates` | 事件定位使用只读身份事务，批量认领使用平台 worker 事务 |

[事务设计](../detailed-design/services/mp-server.md#7-租户事务规则tenanttx)

## 不在本表范围

- `ab_im` 仓储（feature `im`）沿用上游的 `app_id` 谓词与 `TenantTx::run_for_app`，由 F5 跟踪。[D10 与依赖说明](../../openspec/changes/f5-im-p2p-runtime/design.md#d10-上游独立账号入口的处理)
