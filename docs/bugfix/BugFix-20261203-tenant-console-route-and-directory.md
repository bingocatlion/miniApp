# 租户控制台路由和目录查询

将租户授权接口放入完整的 Actix 应用后，旧 Casbin 的 `/api/v1` scope 会在其他控制台 scope 前匹配。旧接口现按各自的完整路径注册。原有权限资源接口继续由旧鉴权处理。

路由可达后，受限数据库登录返回 HTTP 404、业务码 1300。目录在建立租户上下文前直接读取 `public.tenants`，RLS 隐藏了目标行。目录现以已验证凭据解析出的租户开启 `TenantTx`，查询继续使用明确的 `id = $1` 条件。缺失租户继续返回 1300，事务结束后连接上的租户上下文随事务清除。

回归测试 `should_list_and_revoke_tenant_user_authorizations_with_atomic_audit` 组装旧控制面、租户控制台和 OAuth 路由。它以受限 PostgreSQL 登录查询有效租户，再验收列表、同租户授权撤销、跨租户拒绝和旧权限接口的鉴权行为。
