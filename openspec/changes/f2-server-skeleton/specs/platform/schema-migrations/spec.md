# Spec Delta

## Purpose

规定数据库迁移的目录、执行顺序、哈希锁、expand-only 约束、RLS 覆盖校验与 `im` 条件迁移，保证任何环境的 schema 可复现、可审计，且新表不会绕过租户隔离。

## ADDED Requirements

### Requirement: 全量迁移目录
迁移集 MUST 按 `db/schema.md` §0 包含 `0000_mp_platform` 至 `0014_mp_file` 十五个核心迁移，在空库上执行 `mp-migrate up` SHALL 一次建出 `db/schema.md` 定义的全部 schema、表、索引、序列、函数与分区父表。

#### Scenario: 空库全量建库
- **WHEN** 在空 PostgreSQL 17 数据库上执行 `mp-migrate up`
- **THEN** 命令成功，`mp_platform`、`mp_saas`、`mp_identity`、`mp_developer`、`mp_miniapp`、`mp_review`、`mp_release`、`mp_dist`、`mp_auth`、`mp_search`、`mp_analytics`、`mp_audit`、`mp_notify`、`mp_file` 十四个 schema 均存在，`mp-migrate status` 显示 pending=0

#### Scenario: 从上一快照升级
- **WHEN** 在上一发布的 schema 快照上执行 `mp-migrate up`
- **THEN** 只执行新增迁移并成功

### Requirement: 固定执行顺序且角色与 RLS 脚本幂等
每次迁移 MUST 按 `mp-migrate up` → `db/roles.sql` → `db/rls.sql` 的顺序执行；`roles.sql` 与 `rls.sql` SHALL 幂等，连续执行两次的结果与执行一次相同且不报错。

#### Scenario: 重复执行角色与策略脚本
- **WHEN** 迁移后连续两次以 `ON_ERROR_STOP=1` 执行 `roles.sql` 与 `rls.sql`
- **THEN** 两次均成功，`pg_policies` 与角色授权在两次之后完全相同

### Requirement: 迁移哈希锁
`db/migrations.lock.json` MUST 记录每个迁移 `up.sql` 的 sha256；`mp-migrate up` 与 `check` SHALL 在已锁文件内容变化（`Changed`）、存在未锁文件（`Unlocked`）或锁内文件缺失（`Missing`）时拒绝执行并以非零码退出，输出文件名与错误类别。

#### Scenario: 修改已锁迁移
- **WHEN** 修改已锁的 `0003_mp_identity/up.sql` 中一个字符后执行 `mp-migrate up`
- **THEN** 命令失败，输出 `Changed: 0003_mp_identity/up.sql`，数据库无变化

#### Scenario: 新迁移未写锁
- **WHEN** 新增 `0015_x/up.sql` 未执行写锁脚本即运行 `mp-migrate check`
- **THEN** 命令失败，输出 `Unlocked: 0015_x/up.sql`

### Requirement: expand-only 变更
同一发布内的迁移 MUST 只包含扩展型语句：`CREATE`、`ADD COLUMN`（可空或带默认）、`CREATE INDEX CONCURRENTLY`、`CHECK … NOT VALID` 与后续 `VALIDATE`；`DROP`、`RENAME`、`ALTER … TYPE`、无默认的 `SET NOT NULL` SHALL 被 CI 检查拒绝，除非该迁移文件以 `-- contract` 标记且单独成迁移。

#### Scenario: 普通迁移含 DROP COLUMN
- **WHEN** 未标 `-- contract` 的新迁移含 `ALTER TABLE … DROP COLUMN`
- **THEN** `migrations` 作业失败并指出文件与语句

#### Scenario: 标记的 contract 迁移
- **WHEN** 单独的迁移文件首行为 `-- contract` 且只含 `DROP COLUMN`
- **THEN** expand-only 检查放行该文件

### Requirement: RLS 覆盖校验
`mp-migrate check` MUST 校验每张业务表满足其一：含 `tenant_id uuid NOT NULL` 且有 `p_tenant_isolation` 策略；有父表 EXISTS 策略；登记在 `db/rls-exempt.json` 的 `exempt` 或 `parent_policy` 中。任何不满足的表 SHALL 使检查失败并列出表名。

#### Scenario: 新表未隔离
- **WHEN** 新迁移创建无 `tenant_id`、无策略、未登记豁免的 `mp_saas.foo`
- **THEN** `mp-migrate check` 失败并输出 `mp_saas.foo`

#### Scenario: 豁免表通过
- **WHEN** 检查 `mp_platform.platform_settings`（登记在 `exempt`）
- **THEN** 该表不产生失败项

#### Scenario: 待执行迁移
- **WHEN** 存在 1 个未执行的已锁迁移时运行 `mp-migrate check`
- **THEN** 检查失败并报告 pending=1

### Requirement: im 条件迁移
`0100` 起的 `ab_im` 迁移 MUST 只在构建启用 cargo feature `im` 时被嵌入并执行；未启用时 `mp-migrate up` SHALL 不创建 `ab_im` schema，且不把这些迁移计为 pending。锁文件 MUST 统一记录核心与 im 两组迁移的哈希。

#### Scenario: 默认构建
- **WHEN** 用不含 `im` 的 `mp-migrate` 在空库执行 `up`
- **THEN** 数据库中不存在 `ab_im` schema，`status` 显示 pending=0

#### Scenario: 启用 im 构建
- **WHEN** 用含 `im` 的 `mp-migrate` 在上一步的库上执行 `up`
- **THEN** 只追加执行 `0100+` 迁移并成功，`ab_im` 表纳入 RLS 校验

### Requirement: 启动时拒绝未迁移的库
`mp-server` 启动 MUST 检查待执行迁移数；大于 0 时 SHALL 以退出码 3 结束且不监听任何端口。

#### Scenario: 缺迁移启动
- **WHEN** 数据库缺少 1 个已锁迁移时启动 `mp-server serve`
- **THEN** 进程以退出码 3 结束，端口 8080 未被监听

### Requirement: 本地引导命令只作用于本机
`mp-migrate bootstrap-local` 与 `reset-local` MUST 只接受回环地址（`127.0.0.1`、`::1`、`localhost`）的管理连接，指向其他主机时 SHALL 拒绝执行。

#### Scenario: 指向远端主机
- **WHEN** 执行 `mp-migrate reset-local --admin-url postgres://postgres@10.0.0.5:5432/postgres`
- **THEN** 命令失败且未连接该主机

### Requirement: 分区父表与首批分区
迁移 MUST 为 `access_token`、`device_session` 建按日 `RANGE (created_at)` 分区父表与首批 8 个日分区，为 `audit_log`、`analytics_outbox`、`webhook_delivery`、`release_event` 建按月分区父表与首批 3 个月分区；后续分区 SHALL 由分区维护 worker 预建，迁移不负责。

#### Scenario: 首批分区存在
- **WHEN** 空库执行 `mp-migrate up` 后查询 `pg_inherits`
- **THEN** `mp_auth.access_token` 有 8 个日分区，`mp_audit.audit_log` 有 3 个月分区

### Requirement: 迁移可逆性验证
每个未标 `irreversible` 的迁移 MUST 提供 `down.sql`，CI SHALL 验证 `up → down → up` 成功；生产环境 MUST NOT 执行 `down.sql`，以前滚修复。每个迁移 SHALL 附契约测试覆盖空库 up、上一快照 up、RLS 生效与 down 可逆。

#### Scenario: 全链回退
- **WHEN** CI 在空库执行全部 `up`、全部 `down`、再全部 `up`
- **THEN** 三步均成功，最终 schema 与第一次 `up` 后一致

#### Scenario: 不可逆迁移
- **WHEN** 锁文件中某迁移标记 `irreversible`
- **THEN** 回退验证跳过该迁移的 `down`，且在报告中列出
