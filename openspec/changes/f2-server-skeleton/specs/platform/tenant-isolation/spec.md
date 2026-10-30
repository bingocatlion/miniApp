# Spec Delta

## Purpose

以请求层、事务层（TenantTx）、PostgreSQL 行级安全（RLS）与 Casbin 域四层共同保证租户之间数据与权限互不可见，并定义 system tenant 的跨租户只读与受限写入行为。

## ADDED Requirements

### Requirement: 请求层租户来自身份
服务端 MUST 只从已验证身份（控制台 JWT、宿主 App、OAuth token）推出当前租户并写入请求上下文；请求体、query 或路径中的租户标识 SHALL NOT 改变当前租户。

#### Scenario: 请求体伪造租户
- **WHEN** 租户 A 的用户在请求体中带 `tenant_id=<B>` 调用已挂载的租户面接口
- **THEN** 处理仍以租户 A 为上下文，租户 B 的数据不被读取或写入

### Requirement: 租户状态拦截
请求层 MUST 在业务处理前检查当前租户状态：`pending` 返回 1303，`suspended` 返回 1301（分发面改为 3301），`tombstoned` 返回 1300；被拦截的请求 SHALL NOT 执行任何业务写入。

#### Scenario: 租户被封禁
- **WHEN** 租户状态为 `suspended`，其成员调用 `/api/v1/tenant` 下任一已挂载接口
- **THEN** 响应 HTTP 403 `code=1301`

#### Scenario: 封禁租户的分发请求
- **WHEN** 租户状态为 `suspended`，其宿主以有效签名请求 `/v1/dist` 下已挂载接口
- **THEN** 响应 `code=3301`

#### Scenario: 待激活租户
- **WHEN** 租户状态为 `pending`
- **THEN** 其控制台请求返回 HTTP 403 `code=1303`

### Requirement: 运营面租户切换仅限 system tenant
`X-Tenant-Id` 头 MUST 只在运营面 `/api/v1/admin` 生效，且只有身份属于 system tenant（`00000000-0000-0000-0000-000000000000`）的运营人员可用它切换租户上下文；其他面或非 system tenant 身份携带该头时 SHALL 忽略该头并继续以身份租户处理，不报错。

#### Scenario: 运营切换租户
- **WHEN** system tenant 运营人员带 `X-Tenant-Id: <A>` 请求已挂载的 `admin.apps.list`
- **THEN** 处理以租户 A 为上下文

#### Scenario: 租户面携带切换头
- **WHEN** 租户 B 的成员带 `X-Tenant-Id: <A>` 请求 `/api/v1/tenant/...`
- **THEN** 该头被忽略，处理以租户 B 为上下文

### Requirement: 事务层设置租户会话变量
每个业务请求的数据库访问 MUST 在一个事务中进行，事务开始时以事务局部方式设置 `ab.tenant_id` 为当前租户；事务提交或回滚后该设置 SHALL 失效，连接归还连接池后不得泄漏到下一个事务。

#### Scenario: 连接复用不串租户
- **WHEN** 同一池连接先执行租户 A 的事务，再在不设置租户的情况下执行查询
- **THEN** 第二次查询 `current_setting('ab.tenant_id', true)` 为空，读取租户表返回 0 行

### Requirement: RLS 失败关闭
所有含 `tenant_id uuid NOT NULL` 的表 MUST 启用 RLS 策略 `p_tenant_isolation`（`tenant_id = current_setting('ab.tenant_id')`）；无 `tenant_id` 的子表 SHALL 通过父表 EXISTS 策略隔离。未设置租户时读取 MUST 返回 0 行、写入 MUST 被拒绝；设置租户 B 时 MUST 看不到租户 A 的行。

#### Scenario: 未设租户读取
- **WHEN** 应用角色在未设置 `ab.tenant_id` 的事务中查询 `mp_miniapp.miniapp`
- **THEN** 返回 0 行

#### Scenario: 未设租户写入
- **WHEN** 应用角色在未设置 `ab.tenant_id` 的事务中插入 `mp_platform.async_job`
- **THEN** 插入被 RLS 拒绝

#### Scenario: 子表经父表隔离
- **WHEN** 设置租户 B 后查询 `mp_developer.developer_member`
- **THEN** 只返回所属 `developer_org.tenant_id = B` 的行

### Requirement: 每条查询带租户谓词
仓储层的每条 SQL MUST 显式包含 `tenant_id` 谓词或带显式 `system` 标记；测试环境中的 diesel Instrumentation SHALL 检查每条执行的语句，发现缺失时使测试失败。RLS 只作为第二道防线。

#### Scenario: 遗漏租户谓词
- **WHEN** 某仓储方法执行 `SELECT … FROM mp_miniapp.miniapp WHERE id = $1`（无 `tenant_id` 条件、无 `system` 标记）
- **THEN** 该仓储的契约测试失败并输出该 SQL

#### Scenario: 显式系统查询
- **WHEN** 以 system 标记执行跨租户只读统计
- **THEN** Instrumentation 不报错

### Requirement: system tenant 跨租户只读与受限写入
系统级操作 MUST 以 `ab.tenant_id = 00000000-0000-0000-0000-000000000000` 并切换到 `mp_ops_readonly` 或 `mp_<domain>_worker` 角色执行；此模式下写入 SHALL 只允许 `tenants`、`tenant_plan`、`approval`、`audit_log` 四张表，写其他表 MUST 失败。

#### Scenario: 系统模式写白名单表
- **WHEN** 系统模式更新 `tenants.state`
- **THEN** 写入成功

#### Scenario: 系统模式写非白名单表
- **WHEN** 系统模式插入 `mp_miniapp.miniapp`
- **THEN** 写入失败并返回错误，事务回滚

#### Scenario: 运营只读跨租户
- **WHEN** 以 `mp_ops_readonly` 系统模式查询 `mp_audit.audit_log`
- **THEN** 可读到所有租户的行

### Requirement: 应用永不以表属主连接
服务进程的数据库连接角色 MUST NOT 是表属主（`mp_migrator`）或超级用户，因为属主绕过 RLS 且不使用 `FORCE ROW LEVEL SECURITY`；`mp-migrate check` SHALL 在连接角色为属主时失败，服务启动时 SHALL 拒绝以属主角色运行。

#### Scenario: 以迁移角色启动服务
- **WHEN** `DATABASE_URL` 的登录角色继承 `mp_migrator`
- **THEN** 服务启动失败并输出“connection role must not own tables”

#### Scenario: 迁移角色可回填
- **WHEN** `mp_migrator` 在未设租户的会话中执行回填 UPDATE
- **THEN** 更新成功（属主不受 RLS 约束）

### Requirement: Casbin 域隔离
Casbin 判定 MUST 使用 `enforce(sub, dom, obj, act)`，其中 `dom` 为当前租户 UUID 字符串（平台角色策略的域为 `*`），`obj` 为 catalog 方法 ID，`act` 固定为 `call`；用户在租户 A 域的角色 SHALL NOT 授予其在租户 B 域的任何方法，拒绝时返回 HTTP 403 `code=1103`。

#### Scenario: 跨域角色无效
- **WHEN** 用户在租户 A 域为 `tenant_admin`，以租户 B 上下文调用 `tenant.settings.update`
- **THEN** 响应 HTTP 403 `code=1103`

#### Scenario: 平台角色通配域
- **WHEN** `platform_ops` 角色（域 `*`）调用 `admin.system.health`
- **THEN** Casbin 判定通过

### Requirement: worker 与运营角色策略
RLS 启用的表 MUST 同时具备 `p_worker_all`（对 `mp_<domain>_worker`，读写全部租户）与 `p_ops_read`（对 `mp_ops_readonly`，只读全部租户）策略；应用角色 `mp_<domain>_app` SHALL 只受 `p_tenant_isolation` 约束。

#### Scenario: worker 跨租户清理
- **WHEN** `mp_platform_worker` 在未设租户时删除过期 `idempotency_key`
- **THEN** 所有租户的过期行被删除

#### Scenario: 应用角色无跨租户策略
- **WHEN** `mp_platform_app` 在设置租户 A 时删除 `idempotency_key`
- **THEN** 只影响租户 A 的行
