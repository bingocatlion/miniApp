# mp-analytics 统计分析：事件、outbox、DuckDB / ClickHouse

> 权威级别：服务端模块设计（第 4 级）。表 `db/schema.md` §11（`mp_analytics.analytics_outbox`、`backend_state`、`daily_snapshot`）；接口 `api/catalog.md` `dev.analytics.query`、`tenant.analytics.query/export`、`admin.analytics.query`、`admin.analytics.backend.*`；错误码 3600/3601；决策 D4（实现先从 UakWeb 取回，取不到按 trait 重写，共用契约测试）。架构 §Q、§N。来源：[搬: `crates/backend/src/analytics/{traits.rs,models.rs,mod.rs}`]（`AnalyticsWriter`:13、`AnalyticsReader`:23、`AnalyticsEvent`、`AnalyticsBackend::from_str`:34、`AnalyticsManager`:45），实现 [参: UakWeb `duckdb_impl.rs` / `clickhouse_impl.rs`（待取回）]，outbox 化 [新]。

## 1. 原则

事件在业务事务内写入 PostgreSQL `analytics_outbox`，再由单租约 worker 批量投递到分析库。后端可以替换，已投递的 outbox 默认保留七天供重放。

## 2. 模块树

```text
mp-analytics/src/
  traits.rs        [搬+扩] AnalyticsWriter / AnalyticsReader（§4）
  models.rs        [搬+扩] AnalyticsEvent 新变体、查询结果类型
  outbox.rs        [新] AnalyticsOutboxWriter（同事务写入）
  flusher.rs       [新] analytics_flusher worker（§5）
  duckdb_impl.rs   [参/新] feature analytics-duckdb（§6）
  clickhouse_impl.rs [参/新] feature analytics-clickhouse（§7）
  noop.rs          [搬: discard_events 语义]
  snapshot.rs      [新] daily_snapshot worker（§9）
  switch.rs        [新] 后端切换 / 双写 / 回填（§10）
  query.rs         [新] DashboardQueryService（§8）
  tests/contract.rs [新] analytics_contract_test（两实现共用）
```

## 3. 事件目录

全部事件带 `tenant_id`、`ts`（事件发生时间，UTC 毫秒）。`device_hash` 为 hex(32B)，不存宿主用户 id、不存 openid（隐私，§11）。

| event | 字段 | 来源 | dedup_key |
|---|---|---|---|
| `MiniAppLaunch` | host_app_id, app_id, version_code, device_hash, scene, locale, sdk, dimina, os | `dist.events` type=launch | `hex(sha256(host_app_id ‖ device_hash ‖ (event_id 或 type‖app_id‖ts)))`，算法以 `mp-dist.md` §8 为准 |
| `UpdateCheck` | host_app_id, app_id, version_code(当前), device_hash | type=update_check | 同上 |
| `UpdateDownloaded` | + target version_code, duration_ms | type=update_downloaded | 同上 |
| `UpdateApplied` | + target version_code | type=update_applied | 同上 |
| `UpdateFailed` | + reason（`network\|sha_mismatch\|unzip\|disk\|other`） | type=update_failed | 同上 |
| `ReviewSubmitted` / `ReviewDecided` | app_id, version_id, stage, decision, duration_secs | `mp-review` | `review:{id}:{state}` |
| `ReleaseCreated` / `ReleaseRollout` / `ReleaseRolledBack` / `ListingChanged` | app_id, version_code, ratio, listing | `mp-release` | `release_event:{id}` |
| `VersionUploaded` / `VersionValidated` | app_id, size, result | `mp-miniapp` | `version:{id}:{state}` |
| `ConsentGranted` / `TokenIssued{grant}` | app_id, scopes_count | `mp-auth` | 无（计数型） |
| `ConsoleLogin` | aud, uid_hash | `mp-identity` | 无 |
| `ImMessageSent` | app_id, kind(support\|notify) | `mp-im` | 无 |
| `TenantCreated` / `OrgCreated` / `MemberJoined` | … | `mp-saas` / `mp-developer` | `{kind}:{id}` |
| 保留 `UserActivity` / `UserRegistration` / `UserLogin` | [搬: `models.rs:11`] | 兼容 | — |

`NormalizedAnalyticsEvent::from_outbox_payload` 按事件名解析表中的限定字段，使用 outbox 行提供的租户、时间与 ID。审核、发布、安装包、授权、登录、IM、租户和组织事件也使用同一批写入口。摘要要求 32 字节十六进制，`TenantCreated.plan` 使用内部套餐 UUID。启动元数据仅保留受限语言标签、SDK 和 Dimina 的数字版本及已知 OS。归一化丢弃其余输入字段，解析错误只返回固定消息，供 flusher 识别无效行。

## 4. trait 扩展

```rust
#[async_trait] pub trait AnalyticsWriter: Send + Sync {          // [搬: traits.rs:13]
    async fn write(&self, event: &AnalyticsEvent) -> Result<(), AnalyticsError>;
    async fn write_batch(&self, events: &[AnalyticsEvent]) -> Result<(), AnalyticsError>;
    /// 从已排序的 outbox 行派生首尾 ID，并按实际 ID 去重。
    async fn write_batch_idempotent(&self, events: &[NormalizedAnalyticsEvent]) -> Result<(), AnalyticsError>;
    async fn health(&self) -> Result<(), AnalyticsError>;
}
#[async_trait] pub trait AnalyticsReader: Send + Sync {          // [搬: traits.rs:23] 原 4 个方法保留
    async fn query_dau(&self, tenant_id: Uuid, platform_id: Option<&str>, date: NaiveDate) -> Result<u64, AnalyticsError>;
    async fn query_mau(&self, tenant_id: Uuid, platform_id: Option<&str>, year: i32, month: u32) -> Result<u64, AnalyticsError>;
    async fn query_dau_trend(&self, tenant_id: Uuid, platform_id: Option<&str>, start: NaiveDate, end: NaiveDate) -> Result<Vec<DailyActiveStats>, AnalyticsError>;
    async fn query_registration_stats(&self, tenant_id: Uuid, platform_id: Option<&str>, start: NaiveDate, end: NaiveDate) -> Result<Vec<RegistrationStats>, AnalyticsError>;
    // [新]
    async fn query_launches(&self, q: &MetricQuery) -> Result<Vec<SeriesPoint>, AnalyticsError>;
    async fn query_update_funnel(&self, q: &MetricQuery) -> Result<UpdateFunnel, AnalyticsError>;
    async fn query_version_distribution(&self, q: &MetricQuery) -> Result<Vec<VersionShare>, AnalyticsError>;
    async fn query_retention(&self, q: &MetricQuery, days: &[u16] /* 1,7,30 */) -> Result<Vec<RetentionCohort>, AnalyticsError>;
    async fn query_active_devices(&self, q: &MetricQuery, grain: Grain /* Day|Month */) -> Result<Vec<SeriesPoint>, AnalyticsError>;
}
pub struct MetricQuery { pub scope: MetricScope, pub app_ids: Option<Vec<String>>,
    pub host_app_id: Option<Uuid>, pub from: NaiveDate, pub to: NaiveDate, pub group_by: GroupBy /* Day|HostApp|Version */ }
```

`platform_id` 在本平台语义为 `host_app_id`。

归一化业务事件与已有 `AnalyticsEvent` 用户事件分开建模，保留后者的 `user_id()` 调用。旧查询签名保留，由已有支持这些查询的适配器提供。DuckDB 的异步实现将同步 SQL 交给阻塞线程池。`NoopAnalytics` 接收写入，查询返回配置不可用。

```rust
use mp_server::analytics::{AnalyticsWriter, NormalizedAnalyticsEvent};

let event = NormalizedAnalyticsEvent::from_outbox_payload(
    outbox_id, tenant_id, event_time, retention_days, "VersionValidated",
    serde_json::json!({"app_id": app_id, "result": "pass"}),
)?;
writer.write_batch_idempotent(&[event]).await?; // writer 是 &dyn AnalyticsWriter
```

## 5. Outbox worker `analytics_flusher`

1. 租约名 `analytics_flusher`（全局唯一持有者；DuckDB 单写者规则由此保证）。
2. `SELECT id, created_at, tenant_id, event, ts, payload FROM analytics_outbox WHERE flushed_at IS NULL AND next_attempt_at <= now ORDER BY id, created_at LIMIT 1000 FOR UPDATE SKIP LOCKED`。
3. 归一化为 `NormalizedAnalyticsEvent`。失败行标 `flushed_at=now` 并增加 `backend_state['poison_count']`，同批的有效记录继续处理。
4. 本阶段由进程配置选择 `none`、`duckdb` 或 `clickhouse`。运行期热切换和双写由 §10 的后端切换流程接入。
5. 幂等批写由后端记录 `last_flush_id`（DuckDB 表 `_meta`、ClickHouse 表 `mp_flush_log`）。对于低于或等于水位的部分，按已写入的 outbox ID 跳过重放。PostgreSQL 事务可能在较大的 ID 已处理后才提交较小的 ID，后续批次仍需写入这些迟到事件。
6. 成功 → 按本次实际写入后端的 outbox ID 标记 `flushed_at=now` 并推进 `backend_state['last_flush_id']`。失败 → 不标记、退避（1s→60s），`AnalyticsUnavailable` 仅影响查询，不影响写入路径（业务写 outbox 照常）。
7. `none` 后端直接标记 flushed。已投递行按配置保留，供回填使用，默认七天。
8. 清理：`flushed_at < now − 7d` 的已处理行可按月分区移除（schema §13）。flusher 在批次未满时执行有界行级清理，并移除超过保留窗口且已无关联记录的去重键。

flusher 在带租约栅栏的 PostgreSQL 事务内锁定行，并对外部批写设置 10 秒限时。后端失败时，有效行按各自 `attempts` 安排 1 秒至 60 秒退避，同批坏消息仍可被确认。用 `(id, created_at)` 精确更新主键，允许跳过其他事务锁定的行。套餐通过仅授权给 `mp_analytics_worker` 的 `retention_plans(uuid[])` 获取，适配器使用 `NonZeroU16` 表示保留天数。

主进程向 `worker` 和 `all` 角色登记 `AnalyticsFlusher::configured`。它与 `checks.analytics` 共用按需打开的运行时后端。初次连接失败时，后续尝试可重新初始化。DuckDB 每个 UTC 日调用一次套餐保留维护，失效时重试。DuckDB 维护使用独立的租约事务，已确认的 PostgreSQL 批次会继续保留确认状态。

`PostgresOutboxWriter::write_analytics` 在业务 `TenantTx` 内写 outbox。0021 的 `BEFORE INSERT` 触发器在 `(tenant_id, dedup_key)` 上执行 `ON CONFLICT DO NOTHING`，键为空的计数事件照常写入。触发器对已有 outbox 历史逐键补登记，无需迁移时扫描整表。业务回滚同时撤销事件与键登记。键清理由 10.5 跟随 outbox 保留期执行。

```rust
use mp_server::outbox::{NewAnalyticsOutbox, OutboxWriter, PostgresOutboxWriter};
use mp_server::repository::diesel_impl::TenantTx;

TenantTx::run_outbox(&mut connection, tenant_id, |tx| {
    PostgresOutboxWriter.write_analytics(tx, NewAnalyticsOutbox {
        event: "UpdateCheck".into(),
        ts: chrono::Utc::now(),
        payload: serde_json::json!({
            "app_id": app_id,
            "host_app_id": host_app_id,
            "version_code": 7,
            "device_hash": normalized_device_hash,
        }),
        dedup_key: Some(normalized_event_key),
    })
})?;
```

## 6. DuckDB 后端

- 适用：单实例 / 租户自托管 / 小规模（架构 §P31 风险：DuckDB 单写者）。`ANALYTICS_BACKEND=duckdb` 且检测到 `MP_ROLE` 部署实例数 > 1 时（通过 `worker_lease` 历史 holder 数）启动告警但不阻止。
- 文件布局为 `{ANALYTICS_DUCKDB_DIR}/events.duckdb`。v1 使用单文件，`tenant_id` 为索引首列。写入侧持有数据库连接，读取侧用 `Connection::try_clone` 在同一实例上取得独立连接，并用 `BEGIN TRANSACTION READ ONLY` 约束每次读取。DuckDB 要求同一文件的连接共享打开配置，事务级只读让数据库拒绝读取路径中的写入。API 与 worker 需要同进程运行（`MP_ROLE=all`）。[DuckDB 连接配置](https://duckdb.org/docs/current/clients/java/connecting) · [DuckDB 只读事务](https://github.com/duckdb/duckdb/pull/12202)
- DDL：
  ```sql
  CREATE TABLE IF NOT EXISTS events (
    tenant_id UUID NOT NULL, ts TIMESTAMP NOT NULL, event VARCHAR NOT NULL, host_app_id UUID, app_id VARCHAR,
    version_code BIGINT, target_version_code BIGINT, device_hash VARCHAR, scene INTEGER, locale VARCHAR,
    reason VARCHAR, payload JSON, outbox_id BIGINT NOT NULL);
  CREATE TABLE IF NOT EXISTS _meta (k VARCHAR PRIMARY KEY, v VARCHAR);   -- last_flush_id
  CREATE TABLE IF NOT EXISTS _tenant_retention (tenant_id UUID PRIMARY KEY, cutoff_ms BIGINT NOT NULL,
    last_run_day INTEGER NOT NULL);
  CREATE INDEX IF NOT EXISTS ix_events_tenant_ts ON events(tenant_id, ts);
  CREATE UNIQUE INDEX IF NOT EXISTS ix_events_outbox_id ON events(outbox_id);
  ```
- 写入：每批最多 1000 条按 outbox ID 严格升序排列的归一化事件，允许序号有间隔。Appender 批量追加记录，在同一事务中更新 `_meta.last_flush_id`。与水位交叠的批次通过唯一索引识别已写入 ID。
- 保留：`maintain_retention(now, plans)` 按 UTC 日对传入租户分别执行过期删除，按套餐 `analytics_retention_days` 分组。删除与该租户的清理界线一起提交。恰好位于界线的事件保留。界线持续前移，已越过界线的数据在重放或套餐升级后仍会被丢弃。未传入套餐的租户本次不参与清理。
- 检查点：首次维护和距上次成功满 7 个 UTC 日执行 `CHECKPOINT`。检查点失败时保留已提交的清理，下一次维护重试检查点。见 [DuckDB CHECKPOINT](https://duckdb.org/docs/2.0/sql/statements/checkpoint)。
- Parquet 导出：每日 02:00 `COPY (SELECT * FROM events WHERE ts::DATE = yesterday) TO 's3://mp-exports/archive/analytics/date=YYYY-MM-DD/part.parquet' (FORMAT PARQUET)`（`archive/` 前缀保留 13 个月，`ops/deployment.md` §7）（httpfs 扩展，凭据来自存储配置）；用于备份与迁移 ClickHouse（§10）。

`mp_server::analytics::DuckDbAnalyticsStore` 随 `analytics-duckdb` 编译。Rust 绑定的 `json` feature 将 DuckDB 2.0 和 JSON 扩展静态链接。`open(directory)` 初始化 `events`、`_meta` 和索引，`health()` 通过只读事务检查两个表。初始化的 DDL 在同一事务中提交。

```rust
use mp_server::analytics::{AnalyticsOutboxEvent, DuckDbAnalyticsStore, MiniAppAnalyticsKind};

let store = DuckDbAnalyticsStore::open(std::path::Path::new("data/analytics"))?;
store.health()?;
store.write_batch_idempotent(&[AnalyticsOutboxEvent {
    outbox_id: 1,
    tenant_id: uuid::Uuid::from_u128(1),
    timestamp: chrono::Utc::now(),
    host_app_id: uuid::Uuid::from_u128(2),
    app_id: uuid::Uuid::from_u128(3),
    version_code: 7,
    device_hash: [0xAB; 32], // 示例值，实际由事件归一化层提供。
    retention_days: 7.try_into()?,
    kind: MiniAppAnalyticsKind::Launch { scene: Some(1001) },
}])?;
let plans = std::collections::BTreeMap::from([(uuid::Uuid::from_u128(1), 7.try_into()?)]);
store.maintain_retention(chrono::Utc::now(), &plans)?;
```

## 7. ClickHouse 后端

```sql
CREATE TABLE mp_events ON CLUSTER '{cluster}' (
  ts DateTime64(3, 'UTC'), tenant_id UUID, host_app_id UUID, app_id LowCardinality(String),
  event LowCardinality(String), version_code UInt64, target_version_code UInt64, device_hash FixedString(64),
  scene UInt16, locale LowCardinality(String), reason LowCardinality(String), payload String CODEC(ZSTD(3)),
  outbox_id UInt64, retention_days UInt16)
ENGINE = ReplicatedMergeTree
PARTITION BY (toYYYYMM(ts))
ORDER BY (tenant_id, app_id, event, ts)
TTL toDateTime(ts) + toIntervalDay(retention_days);

CREATE MATERIALIZED VIEW mp_dau_mv ON CLUSTER '{cluster}' ENGINE = ReplicatedAggregatingMergeTree
PARTITION BY toYYYYMM(day) ORDER BY (tenant_id, app_id, host_app_id, day) AS
SELECT tenant_id, app_id, host_app_id, toDate(ts) AS day, uniqExactState(device_hash) AS devices
FROM mp_events WHERE event = 'MiniAppLaunch' GROUP BY tenant_id, app_id, host_app_id, day;

CREATE MATERIALIZED VIEW mp_launch_mv ON CLUSTER '{cluster}' ENGINE = ReplicatedSummingMergeTree
PARTITION BY toYYYYMM(day) ORDER BY (tenant_id, app_id, host_app_id, version_code, day) AS
SELECT tenant_id, app_id, host_app_id, version_code, toDate(ts) AS day, count() AS launches
FROM mp_events WHERE event = 'MiniAppLaunch' GROUP BY tenant_id, app_id, host_app_id, version_code, day;

CREATE TABLE mp_flush_log ON CLUSTER '{cluster}' (flushed_at DateTime, last_id UInt64)
ENGINE = ReplicatedReplacingMergeTree ORDER BY tuple();
```

- `ClickHouseAnalyticsStore::open(client, cluster)` 在已建数据库中初始化四个对象。单节点与集群共用列定义、分区和排序。DAU 物化视图使用精确去重，与 DuckDB 的 distinct 计数对齐。
- 当前 Rust 驱动使用 LZ4 压缩块。`ClickHouseAnalyticsStore` 显式请求 LZ4，`health()` 读取实际响应。
- 分区决策：架构 §Q 草图为 `PARTITION BY (tenant_id, toYYYYMM(ts))`；本设计改为仅按月分区、`tenant_id` 进排序键首位，避免租户数 × 月数导致分区爆炸（ClickHouse 建议分区数 < 1000）。租户删除用 `ALTER TABLE … DELETE WHERE tenant_id=`（轻量删除）。
- TTL 按套餐：分区只按月（R25），写入时携带 `retention_days = plan.analytics_retention_days`（列级 TTL 表达式引用该列），套餐变更只影响新数据。
- 只读导出用户（企业版）：`CREATE ROW POLICY tenant_rp ON mp_events FOR SELECT USING tenant_id = {tenant} TO ro_{tenant}`。
- 写入：`write_batch_idempotent(&events)` 读取 `mp_flush_log` 与该批租户、月份和已落库的 ID。只将缺失 ID 用 RowBinary 同步批量写入，再推进水位。服务端 token 包含待写首尾 ID 和排序 ID 序列的 SHA-256，避免同边界、不同内部 ID 的批次共用 token。初始化为单节点开启 1024 个块的去重窗口。运行期每个实例内串行写入，跨进程仍由 `analytics_flusher` 租约保证只有一个写者。连接使用同一节点；高可用节点切换及物化视图部分失败恢复留在集群运行验收。见 [ClickHouse 重试去重](https://clickhouse.com/docs/concepts/features/operations/insert/deduplicating-inserts-on-retries)。

```rust
use mp_server::analytics::ClickHouseAnalyticsStore;

let client = clickhouse::Client::default()
    .with_url("http://127.0.0.1:28123")
    .with_database("mp_analytics");
let store = ClickHouseAnalyticsStore::open(client, None).await?;
store.health().await?;
// events 使用上节的 AnalyticsOutboxEvent，并携带写入时的租户保留期。
store.write_batch_idempotent(&events).await?;
```

## 8. 查询 API

`GET …/analytics/{metric}?from&to&group_by`：metric ∈ `dau, mau, launches, update_funnel, version_distribution, retention`。

| 看板 | 隔离 | 窗口限制 |
|---|---|---|
| 开发者 `dev.analytics.query` | `tenant_id = ctx`，`app_ids = [本 app]`（`require_app_role(Viewer)`） | `to − from ≤ plan.analytics_retention_days`，单次 ≤ 90 天 |
| 租户 `tenant.analytics.query` | `tenant_id = ctx`，可选 `app_id`、`host_app_id` | 同上 |
| 运营 `admin.analytics.query?tenant=` | 可空（全平台）或指定租户 | ≤ 365 天 |

响应形状：`dau/mau/launches` → `{series:[{key:"2026-10-01"|host_ref|version_name, value}]}`；`update_funnel` → `{check, downloaded, applied, failed, failure_reasons:[{reason,count}]}`；`version_distribution` → `{items:[{version_code, version_name, devices, share}]}`；`retention` → `{cohorts:[{day, size, d1, d7, d30}]}`。查询结果 Redis 缓存 5 分钟（键含参数 hash）。`tenant.analytics.export`：`async_job(kind='analytics_export')`（`mp-server.md` §14.5）生成 CSV 到 `mp-exports/tmp/`，完成后站内通知 + 签名 URL（24h）。

存储读取入口使用 `MetricQuery`。服务层授权后选择 `MetricScope::Tenant` 或 `MetricScope::Operations`，运营查询可指定租户。`from` 和 `to` 是包含首尾的 UTC 日期，按照表中的日期差上限验证。显式传入空应用集合时返回空结果。聚合查询读取最多 1001 个分组，遇到第 1001 个分组返回 `InvalidParams`。

- DAU / MAU 按租户与设备散列精确去重。日期分组按日或月返回有数据的周期。宿主 / 版本分组在整个请求窗口内分别计数。
- 启动次数和更新漏斗按事件计数。`version_distribution` 以窗口内各租户、应用、设备的最后一次启动归属版本。同毫秒按 outbox ID 取较大的记录。`share` 为 0 到 1 的分数。
- 留存队列按过滤后可见历史的首次启动日计算，日内重复访问只算一次。队列首日需落在请求窗口内。未观察到对应日期或未请求该天数时返回 `null`。观察到日期且无回访时返回 `0`。
- 存储层返回内部宿主 UUID 与版本号。HTTP 端点负责取元数据并解析对外引用与展示名。

ClickHouse 启动次数和活跃设备查询合并当天的物化视图与符合保留期的历史明细。旧的视图行可能在明细过期后继续存在。查询通过数据库 UTC 日期分界排除这些视图行，对历史数据按事件的 `retention_days` 判断读可见性。运营面每个租户先合并设备去重状态，再合计结果。按版本分组的活跃设备、更新漏斗、最后启动版本与留存均读取明细。见 [ClickHouse 聚合物化视图](https://clickhouse.com/blog/using-materialized-views-in-clickhouse)。

```rust
use mp_server::analytics::{Grain, GroupBy, MetricQuery, MetricScope};

let query = MetricQuery {
    scope: MetricScope::Tenant { tenant_id, retention_days: 30.try_into()? },
    app_ids: Some(vec![app_id.to_string()]),
    host_app_id: None,
    from, to,
    group_by: GroupBy::Day,
};
let dau = duckdb_store.query_active_devices(&query, Grain::Day)?;
let retention = duckdb_store.query_retention(&query, &[1, 7, 30])?;
```

`tenant.dashboard.get`（TenantAuditor+，本模块属主）→ `{apps_total, apps_listed, reviews_pending, host_apps, dau_yesterday, launches_7d}`：前四项 PG 实时 COUNT，后两项读 `daily_snapshot`（不依赖分析后端）；Redis 缓存 60s。

## 9. `daily_snapshot` 降级源

worker（每日 01:00 UTC，租约）：对每个租户、每个 (miniapp, host_app) 计算昨日 `{dau, launches, new_devices, update_applied, update_failed}` 写 `daily_snapshot`（upsert）；同时生成 `launch_30d` 供搜索（`mp-search.md` §5）。查询服务在后端不可用（`health` 失败或 `ANALYTICS_BACKEND=none`）时，`dau/launches` 改读 `daily_snapshot`（只有昨日及以前）并在响应 `data.degraded=true`；`retention`、`update_funnel` 明细不可降级 → `AnalyticsUnavailable`（3601）。

## 10. 后端切换 / 双写 / 回填

`admin.analytics.backend.switch{to}`（PlatformOps，第二审批）：

1. 预检：目标后端 `health` 通过、DDL 已建。
2. `backend_state.secondary = to`、`dual_write_until = now + 7d`：flusher 开始双写（新事件）。
3. 回填 `admin.analytics.backend.backfill{from_date, to_date}`：DuckDB → ClickHouse 走 Parquet：先导出缺失日期（§6），再 `INSERT INTO mp_events SELECT … FROM s3('…/archive/analytics/date=*/part.parquet', 'Parquet')`；按日幂等（先 `ALTER TABLE DELETE WHERE toDate(ts)=d` 再插入）；进度写 `backend_state.backfill`。
4. 校验：抽样 7 天 `dau` 与 `launches` 两端差异 < 0.5%。
5. 切换：`active_backend = to`；`secondary` 保留至 `dual_write_until` 后清空；api 实例按 `backend_state` 热切换 Reader（每 30s 读取）。
6. 回退：在 `dual_write_until` 前可一键切回原后端（无数据丢失）。

## 11. 隐私

- 只存 `device_hash`（HMAC，租户密钥，`mp-dist.md` §3），不存原始设备 id、宿主用户 id、IP、openid；`ConsoleLogin` 只存 `uid_hash`。
- 用户删除不需要处理分析库（无可关联标识）；租户删除执行 `DELETE WHERE tenant_id`。
- 导出 CSV 不含 `device_hash` 明细，只含聚合。

## 12. 配置

`ANALYTICS_BACKEND`、`ANALYTICS_DUCKDB_DIR`（`data/analytics`）、`CLICKHOUSE_URL/USER/PASSWORD/DATABASE/CLUSTER`、`ANALYTICS_FLUSH_BATCH`（1000）、`ANALYTICS_OUTBOX_RETENTION_DAYS`（7）、`ANALYTICS_QUERY_CACHE_SECS`（300）、`ANALYTICS_PARQUET_EXPORT`（true）。

`ANALYTICS_FLUSH_BATCH` 对应 `[analytics].flush_batch`，控制每次领取的行数，范围为 1 到 1,000。`ANALYTICS_OUTBOX_RETENTION_DAYS` 对应 `[analytics].outbox_retention_days`。逐行清理和整月分区清理从同一配置计算截止时间，保留未投递、迟到投递和正处于截止边界的记录。已投递的 outbox 至少保留 7 天。DuckDB 与 ClickHouse 事件的租户保留策略仍由套餐决定。

`mp-server serve` 加载分层配置后，通过 `config::adapters::validate` 检查分析后端选择。非法值、缺少 Cargo feature 或 DuckDB 角色约束不满足均在连接数据库或绑定监听端口前退出，退出码为 2。None 和已有的 `disabled` 别名可在所有角色使用。CLI 离线命令保留原行为。

DuckDB 文件位于 `ANALYTICS_DUCKDB_DIR/events.duckdb`。ClickHouse 读取 `CLICKHOUSE_URL`、`CLICKHOUSE_DATABASE`、`CLICKHOUSE_USER`、`CLICKHOUSE_PASSWORD` 和可选 `CLICKHOUSE_CLUSTER`。密码使用 `Secret<String>`。探针在后端不可用时报告 `degraded`，其余服务就绪条件仍决定 HTTP 状态。

## 13. 指标

`mp_analytics_outbox_pending`、`mp_analytics_flush_lag_seconds`、`mp_analytics_flush_batch_size`、`mp_analytics_flush_errors_total{backend}`、`mp_analytics_query_latency_seconds{metric,backend}`、`mp_analytics_degraded_total`。

持租约的 flusher 从事务提交后的 PostgreSQL outbox 快照导出 `mp_analytics_flush_lag_seconds{backend}`。年龄从最早未确认行的创建时间计算，包含处于退避的行。成功清空积压后输出 0，交出租约时移除本进程的样本。关闭分析后端时只保留通用出箱指标。

## 14. 测试点

| 层 | 用例 |
|---|---|
| L1 | `analytics_contract_test`：同一 fixture 事件集在 DuckDB 与 ClickHouse 上 `dau/mau/launches/funnel/version_distribution/retention` 结果相等 |
| L1 | 幂等：同一 outbox 区间写两次，结果不变 |
| L2 | flusher 崩溃（写后标记前）重启后无重复；两个 worker 实例只有一个 flush |
| L2 | 后端停机：业务写入不受影响；查询 dau 降级 `data.degraded=true`；恢复后积压追平 |
| L2 | 切换：双写 7 天 + 回填 + 校验 + 切换 + 回退 |
| L2 | 开发者查询他人 app → `PermissionDenied`；窗口超套餐 → `InvalidParams` |
