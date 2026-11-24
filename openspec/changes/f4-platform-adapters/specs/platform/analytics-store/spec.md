# Spec Delta

## Purpose

定义分析事件经 PostgreSQL outbox 写入、由单租约 worker 幂等落入 DuckDB 或 ClickHouse 的行为，以及两种后端在同一读取接口下给出一致结果、按套餐保留与隐私约束，使分析库可替换、可重放。

## ADDED Requirements

### Requirement: 分析后端选择
系统 SHALL 按 `ANALYTICS_BACKEND ∈ {none, duckdb, clickhouse}` 选择后端，默认 `none`；`duckdb`、`clickhouse` 分别需要 feature `analytics-duckdb`、`analytics-clickhouse`，未编译或值非法时 MUST 启动失败；后端不可达不阻塞就绪（`checks.analytics="degraded"`）。

#### Scenario: 全 feature 编译
- **WHEN** 执行 `cargo check -p mp-server --all-features`
- **THEN** 编译通过（DuckDB 与 ClickHouse 实现均存在）

### Requirement: DuckDB 部署约束
`ANALYTICS_BACKEND=duckdb` SHALL 只在单实例 `MP_ROLE=all` 下运行：写连接只由持有 `analytics_flusher` 租约的 worker 持有，查询使用同进程只读连接；检测到 `MP_ROLE ≠ all` 时 MUST 启动失败，检测到多个租约持有者历史时只告警不阻止。

#### Scenario: api 角色配置 DuckDB
- **WHEN** `MP_ROLE=api` 且 `ANALYTICS_BACKEND=duckdb` 启动
- **THEN** 启动失败并说明 DuckDB 要求 `MP_ROLE=all`

### Requirement: 事件经 outbox 写入
分析事件 SHALL 在业务事务内写 `mp_analytics.analytics_outbox(tenant_id, event, ts, payload, dedup_key)`；同一租户内 `dedup_key` 非空且已存在时 MUST 静默忽略（`ON CONFLICT DO NOTHING`），不报错；业务回滚时不留下事件和去重键。

#### Scenario: 客户端重传
- **WHEN** 同一 `dedup_key` 的事件被写入两次
- **THEN** `analytics_outbox` 只有一行，两次调用均成功

### Requirement: flusher 批处理
`analytics_flusher` SHALL 在全局唯一租约下按 id 顺序每批最多取 1000 条未 flush 行；反序列化失败的行标记 flushed 并计入 `backend_state.poison_count` 而不阻塞批次；`ANALYTICS_BACKEND=none` 时直接标记 flushed；后端写入失败时不标记并按 1–60 秒退避，不影响业务写入。

#### Scenario: 后端停机
- **WHEN** ClickHouse 停机期间业务持续写入 5000 条事件
- **THEN** 业务写入全部成功，outbox 积压 5000 条；后端恢复后积压在追平后为 0

#### Scenario: 毒消息
- **WHEN** 一批 1000 条中有 1 条 payload 无法反序列化
- **THEN** 其余 999 条写入后端，毒消息被标记 flushed，`poison_count` 增加 1

### Requirement: 按 outbox 区间幂等写入
后端写入 SHALL 按批次的 outbox ID 幂等。每个后端各自持久记录 `last_flush_id`（DuckDB `_meta`，ClickHouse `mp_flush_log`）。对已持久化的 ID MUST 跳过，低于水位但尚未持久化的 ID MUST 允许写入。ClickHouse 的 `insert_deduplication_token` 由待写的首尾 ID 和排序后的 ID 列表摘要构成。

#### Scenario: 写后标记前崩溃
- **WHEN** flusher 写入后端成功但在标记 outbox 前崩溃，重启后重放同一批
- **THEN** 后端事件数不变，outbox 被标记 flushed

#### Scenario: 较小序号延迟提交
- **WHEN** 大 ID 的 outbox 行已落库，较小 ID 的 PostgreSQL 事务随后提交
- **THEN** 较小 ID 的事件成功落库一次，水位保持单调

### Requirement: 两后端读取结果一致
`AnalyticsReader` 的 `dau`、`mau`、`launches`、`update_funnel`、`version_distribution`、`retention` 六个指标 SHALL 对同一事件集在 DuckDB 与 ClickHouse 上逐行相等；两实现 MUST 共用同一组契约测试与 fixture。

#### Scenario: 契约 fixture
- **WHEN** 把仓库 fixture 事件集（含跨日、跨宿主、跨版本、重复设备）分别写入两个后端并查询六个指标
- **THEN** 两后端结果逐行相等

### Requirement: 按租户隔离的查询
每个读取调用 SHALL 携带租户条件（仅运营面可为全平台）并在后端查询中以 `tenant_id` 过滤；查询窗口 `to − from` 超过上限时返回 `InvalidParams`（1001）。

#### Scenario: 租户隔离
- **WHEN** 租户 A、B 各有事件，以租户 A 查询 `launches`
- **THEN** 结果只包含租户 A 的事件

### Requirement: 存储布局与保留期
ClickHouse 事件表 SHALL 按月分区（`toYYYYMM(ts)`）、排序键以 `tenant_id` 开头，并以写入时携带的 `retention_days`（取套餐 `analytics_retention_days`）列级 TTL 过期；DuckDB 每日按各租户保留期删除过期事件；outbox 已 flush 行保留 7 天。

#### Scenario: 7 天保留套餐
- **WHEN** 基础套餐（`analytics_retention_days=7`）租户的事件写入 8 天后执行保留清理
- **THEN** 两后端查询该事件均不可见

### Requirement: 分析数据不含可识别个人标识
写入分析后端的事件 SHALL 只含 `device_hash`（租户密钥 HMAC）与 `uid_hash`，MUST NOT 含原始设备 id、宿主用户 id、openid、IP、手机号或邮箱。

#### Scenario: 哨兵扫描
- **WHEN** 以含哨兵串 `MP_SENTINEL_` 的宿主用户 id 与设备 id 走完事件写入链路后扫描两后端全表
- **THEN** 任何列都不出现哨兵串
