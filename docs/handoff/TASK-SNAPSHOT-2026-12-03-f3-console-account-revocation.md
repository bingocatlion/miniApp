# F3 控制台账号禁用与会话撤销

迁移 `0076` 将控制台会话撤销纳入 `public.users` 的禁用和软删除事务。账号恢复后可以重新登录，原访问与刷新令牌继续返回 1102。迁移补齐已禁用或已软删除账号的存量会话，迁移回滚保留已撤销状态。 [数据库设计](../detailed-design/db/schema.md) [身份服务设计](../detailed-design/services/mp-identity.md)

本地 Docker PostgreSQL 17 与 Redis 的 6 项控制台合同通过。新增回归让受限角色执行账号变更，验证事务回滚时会话继续有效、账号恢复时旧凭据继续失效、其他租户可继续刷新。单独运行实际升级和回滚 SQL，验证存量撤销及时间戳保留。 [问题记录](../bugfix/BugFix-20261203-console-account-revocation.md)

F3 当前为 **54/78**。2.5 仍需接入正式服务进程并通过本地运行时验收。 [OpenSpec 任务](../../openspec/changes/f3-identity-base/tasks.md)
