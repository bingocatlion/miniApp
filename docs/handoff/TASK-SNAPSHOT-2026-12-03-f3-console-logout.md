# F3 控制台登出与会话撤销验收

三面控制台登出撤销 Bearer 凭据所代表的当前会话，访问令牌和刷新令牌立即失效。同一账号的其他会话继续有效。会话目录按租户、面和会话 ID 缓存 60 秒的撤销标记，Redis 不可用或标记缺失时查询 PostgreSQL。 [身份服务设计](../detailed-design/services/mp-identity.md)

本地 PostgreSQL 17 与 Redis 合同验证了受限会话登出、数据库写入回滚、没有 PostgreSQL 时读取已知撤销标记、缓存失效后的数据库回退，以及旧 MFA 令牌被拒时同一会话的新令牌仍然有效。本阶段沿用现有会话表。Redis 合同作业的测试参数已修正。 [回归记录](../bugfix/BugFix-20261203-console-cache-contract-workflow.md)

控制台与租户隔离共 17 项本地合同通过。

F3 仍为 **54/78**。F3 2.5 的改密、账号禁用联动和生产进程装配仍待完成。 [OpenSpec 任务](../../openspec/changes/f3-identity-base/tasks.md)
