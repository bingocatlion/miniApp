# F3 核心用户仓储租户隔离

迁移 `0077` 为旧账号入口提供精确归属解析。全局 ID 和唯一用户名先取得账号与租户 ID，再在该租户的事务内执行带 `tenant_id` 谓词的读写。跨租户列表使用运营只读角色。全局用户名重名时返回无匹配，已知租户的同名账号仍可各自查找。 [事务设计](../detailed-design/services/mp-server.md)

本地 Docker PostgreSQL 17 受限角色合同覆盖创建、各类读取和存在性检查、更新、重命名、软删除及全局分页。`assert_tenant_predicate!` 捕获实际 SQL，验证不同租户请求复用连接后仍恢复原 RLS 状态。 [问题记录](../bugfix/BugFix-20261203-user-repository-tenant-scope.md)

两个租户并发重命名为同一个全局用户名时，只有一个请求成功。用户仓储、租户和文件谓词、PostgreSQL 生命周期共 12 项回归通过，迁移锁和 OpenSpec 严格校验通过。

F3 当前 **56/78**。2.10 已完成核心用户仓储，刷新会话仓储和会话 outbox 继续跟踪。 [租户隔离清单](../migration/tenant-predicate-backlog.md)
