# 租户谓词 backlog（f2 任务 7.5）

记录尚未满足四层隔离要求的仓储方法。要求如下：
- 查询都在 `TenantTx::run` 中执行，并带 `tenant_id` 谓词；跨租户查询改用 `TenantTx::run_system`。
- 合规由 `assert_tenant_predicate!` 证明。
- 表级 RLS 已由 `tenant_rls_shared_cases!` 在 5 张 public 表上验证：`tenants`、`users`、`files`、`auth_refresh_sessions`、`auth_session_outbox`。

依据：用户决定（2026-11-02，方案 C“拆分责任”）。
- f2 负责数据库层防线，并完成 `tenant`、`file` 仓储的改造。
- 下表三个仓储由 f3 在重写登录与会话时清零：f3 任务 2.2、2.4、2.10。
- G2（f2 任务 8.2）只要求 f2 负责的条目为零；本表剩余条目在 f3 的闸口清零。

## f2 负责（已清零）

| 仓储 | 状态 | 证明 |
|---|---|---|
| `DieselTenantRepository`（`public.tenants`） | 已合规 | `repository_tenant_predicate_test::tenant_repository_methods_carry_tenant_predicates` |
| `DieselFileRepository`（`public.files`） | 已合规 | `repository_tenant_predicate_test::file_repository_methods_carry_tenant_predicates` |
| `DieselMenuRepository`（`routers`）、`DieselCasbinRepository`（`casbin_rule`） | 豁免 | `rls-exempt.json` `exempt` |

## f3 负责（待清零）

| 仓储 | 方法 | 问题 | f3 任务 |
|---|---|---|---|
| `DieselUserRepository`（`public.users`） | `find_by_id`、`update`、`update_username`、`soft_delete`、`list`（无租户过滤时） | 只按 `id` 定位，无 `tenant_id` 谓词、未进入 `TenantTx` | 2.2、2.10 |
| `DieselUserRepository` | `find_by_username_global` | 跨租户查找，应改为 `run_system` | 2.2、2.10 |
| `DieselUserRepository` | `find_by_username`、`find_by_email`、`create`、`username_exists`、`email_exists` | 已带 `tenant_id` 条件，但未进入 `TenantTx`（应用角色下 RLS 读不到） | 2.10 |
| `DieselAuthRefreshSessionRepository`（`public.auth_refresh_sessions`） | `touch`、`revoke_by_hash`、`get_by_token_prefix`、`revoke_for_user` | 按令牌哈希、前缀或用户定位，无租户；f3 改为 `mpcr_` 不透明串时重写 | 2.4、2.10 |
| `DieselAuthRefreshSessionRepository` | `upsert`、`find_active_by_scope`、`validate_active`、`revoke_current_session`、`list` | scope 带 `tenant_id`，但未进入 `TenantTx` | 2.4、2.10 |
| `DieselAuthSessionOutboxRepository`（`public.auth_session_outbox`） | `claim_due` | 跨租户 worker 认领，应改为 `run_system(Worker)` | 2.10 |
| `DieselAuthSessionOutboxRepository` | `revoke_current_session_with_outbox`、`list_by_authorization_session`、`mark_delivered`、`mark_delivery_failed` | 按 `app_id` / 事件定位，未进入 `TenantTx` | 2.10 |

## 不在本表范围

- `ab_im` 仓储（feature `im`）沿用上游的 `app_id` 谓词与 `TenantTx::run_for_app`，由 F5 跟踪。[D10 与依赖说明](../../openspec/changes/f5-im-p2p-runtime/design.md#d10-上游独立账号入口的处理)
