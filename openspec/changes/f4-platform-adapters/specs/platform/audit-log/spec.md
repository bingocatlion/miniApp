# Spec Delta

## Purpose

定义审计记录的必填字段、与业务同事务写入、只追加不可改、后端选择与异步镜像、按月分区保留与归档，使所有安全与状态变更可追溯且不泄露密钥明文。

## ADDED Requirements

### Requirement: 审计为硬依赖
审计管理器 SHALL 在启动时初始化，初始化失败 MUST 使启动失败（不降级为无审计）；就绪检查 `checks.audit` 调用审计健康检查，失败时 `/ready` 返回 503。

#### Scenario: 审计初始化失败
- **WHEN** 审计数据库角色缺少写权限时启动
- **THEN** 进程以非零码退出

### Requirement: 与业务同事务写入
审计行 SHALL 与触发它的业务写入在同一数据库事务内写入 `mp_audit.audit_log`；业务事务回滚时 MUST 不留下审计行，审计写入失败时业务事务一并失败。

#### Scenario: 业务回滚
- **WHEN** 角色授予操作写审计后因约束冲突回滚
- **THEN** `audit_log` 中无该操作的行

### Requirement: 必填字段按动作类
审计行 SHALL 含 `tenant_id`、`surface`、`actor_kind`、`actor_id`、`action`、`resource_ref`、`created_at`；AUTH 类另含 `ip`、`ua` 与结果码；ADMIN 类含 `before`、`after`、`request_id`；STATE 类在 `before` / `after` 中含 `from`、`to` 与 `reason`；缺少所属类别必填字段时写入 MUST 被拒绝。

#### Scenario: STATE 类缺 reason
- **WHEN** 以 STATE 类动作写入 `after` 中不含 `reason` 的审计
- **THEN** 写入被拒绝并返回编程错误，业务事务失败

### Requirement: 密钥与口令不入审计
SECRET 类审计 SHALL 只记录密钥 id 与掩码；任何审计行的 `before`、`after` MUST NOT 包含口令、`secret`、token 明文或私钥；写入前由脱敏层按字段名与令牌前缀（`mpat_`、`mprt_`、`mpdv_`、`mpcr_`、`mpmt_`、`mplt_`、`mphu_`、`mps_`、`whsec_`）替换为 `[REDACTED]`。

#### Scenario: after 中混入 token
- **WHEN** 业务代码把含 `mprt_abc…` 的对象作为 `after` 写入审计
- **THEN** 落库值中该字段为 `[REDACTED]`

### Requirement: 只追加不可改
`audit_log` SHALL 只允许插入：应用角色对其 UPDATE 或 DELETE MUST 被数据库拒绝；只有分区维护以整分区 drop 的方式删除过期数据。

#### Scenario: 应用角色更新
- **WHEN** 以 `mp_audit_app` 角色执行 `UPDATE mp_audit.audit_log SET action='x'`
- **THEN** 数据库返回权限错误

### Requirement: 后端选择与异步镜像
`AUDIT_BACKEND ∈ {db, file, quickwit}`（默认 `db`）SHALL 只决定额外的异步镜像目标，数据库行始终是权威；镜像失败 MUST NOT 影响业务请求，失败计数 `mp_audit_mirror_failures_total{backend}` 并重试。

#### Scenario: Quickwit 不可用
- **WHEN** `AUDIT_BACKEND=quickwit` 且 Quickwit 不可达时执行一次需审计的操作
- **THEN** 操作成功，数据库中有审计行，镜像失败计数增加

### Requirement: 租户隔离读取
`audit_log` SHALL 受 RLS 约束：租户上下文只能读到本租户行，未设置租户时返回 0 行；跨租户读取只允许 system 上下文的只读或 worker 角色。

#### Scenario: 未设租户
- **WHEN** 以应用角色在未设置 `ab.tenant_id` 时查询 `audit_log`
- **THEN** 返回 0 行

### Requirement: 按月分区、保留与归档
`audit_log` SHALL 按 `created_at` 月分区，`partition_maintainer` 每月预建未来 3 个月分区；超过套餐 `audit_retention_days`（默认 365）的整月分区在 drop 前 MUST 先导出 Parquet 到 `mp-exports/archive/audit/`，导出失败则不 drop。

#### Scenario: 预建分区
- **WHEN** 10 月 1 日 `partition_maintainer` 运行
- **THEN** 存在 10、11、12、次年 1 月的 `audit_log` 分区

#### Scenario: 导出失败不删除
- **WHEN** 对象存储不可用时到达某月分区的保留期
- **THEN** 该分区不被 drop，告警计数增加
