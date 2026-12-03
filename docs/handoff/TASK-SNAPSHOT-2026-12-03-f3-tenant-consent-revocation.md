# F3 租户控制台授权查询与撤销

租户控制台已注册授权列表和撤销接口。租户管理员可用公开的 `mp_usr_` 引用分页查询用户的现行授权，再用列表项的 ID 撤销指定应用。授权记录、令牌失效、R1 完成任务、审计和已订阅的 webhook 一起提交。同一授权重复请求只返回成功回执。 [接口与调用示例](../detailed-design/services/mp-auth.md#14a-控制台侧接口本模块属主)

完整路由注册修复了旧 Casbin 前缀遮挡。受限数据库目录在带租户上下文的事务中读取，以满足 `public.tenants` 的 RLS。 [问题记录](../bugfix/BugFix-20261203-tenant-console-route-and-directory.md)

## 本机验收

本地 Docker PostgreSQL 17.12 的 OAuth 合同 16 项、控制台链路 4 项、租户隔离 3 项全部通过。新增用例覆盖默认及升序分页、跨租户和错误角色拒绝、审计失败后授权仍可用、成功后 UserInfo 返回 3414、请求幂等重放，以及数据库中的审计、撤销任务和 webhook 各一行。

开启 `redis-cache` 后，以本地 PostgreSQL、Redis、Chrome 和既有 Dimina/WASM 宿主夹具复验。OAuth 合同 22 项、控制台链路 4 项、租户隔离 3 项全部通过，无跳过。OpenSpec 严格校验、SDK 生成物一致性和迁移锁通过。详细设计全量扫描仍报基线中的两个 C ABI 回调名和目录不匹配。

## 剩余工作

F3 仍为 **47/78**。本阶段验证了控制台权限和事务，令牌验证器由测试注入。主进程的正式控制台令牌验证、会话检查及策略种子还需完成 F3 2.x、3.3 后进行端到端验收。 [OpenSpec 任务](../../openspec/changes/f3-identity-base/tasks.md)
