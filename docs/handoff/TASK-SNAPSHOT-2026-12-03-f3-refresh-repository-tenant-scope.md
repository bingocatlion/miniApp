# F3 刷新会话仓储租户隔离

旧刷新会话的完整授权域、设备查询及租户列表都在该租户事务内执行。兼容哈希、前缀和账号入口使用迁移 `0078` 的只读归属解析。全局分页通过运营只读角色执行。 [事务设计](../detailed-design/services/mp-server.md)

受限 PG17 角色通过了全部刷新仓储方法的租户谓词检查。实际验证覆盖跨租户哈希冲突、前缀歧义、历史数字账号 ID 重复，以及按已知核心账号归属撤销。刷新仓储和 PostgreSQL 生命周期测试共 9 项通过。 [问题记录](../bugfix/BugFix-20261203-refresh-repository-tenant-scope.md)

F3 当前 **56/78**。2.10 剩会话 outbox。 [租户隔离清单](../migration/tenant-predicate-backlog.md)
