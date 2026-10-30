# Proposal

## Why

后续每个 MVP 都会用到对象存储、缓存、消息总线、搜索、分析、审计。这些可插拔后端在上游已有 trait 与实现，但分析的 DuckDB / ClickHouse 实现在 agent-base S2 已被删除。基座阶段必须把全部适配器恢复、统一并过契约测试，业务开发时才不用再碰基础设施。

## What Changes

- 对象存储：复用 `storage/` 的本地 / 代理 S3 / 直连 S3 三种后端，分片上传会话（`mp_file.upload_session`），CDN 签名 URL。
- 缓存：复用 `cache/` 的 Redis 单节点 / 哨兵 / 集群，键前缀 `mp:{tenant_id}:`。
- 消息总线：复用 `mq/` 的进程内 Basu 与可选 NATS。
- 搜索：复用 `SearchEngineAdapter`、Typesense / Meilisearch 实现、`filter_safety`、多语言检测；每租户索引、search_outbox worker、重建水位；PG `pg_trgm` 兜底。
- 分析：保留 `AnalyticsWriter` / `AnalyticsReader`，取回或按 trait 重写 DuckDB 与 ClickHouse 实现（D4）；`analytics_outbox` worker；两实现共用同一组契约断言。
- 审计：复用 `audit/` 的数据库 / 文件 / Quickwit 后端，`audit_log` 按月分区。
- 每个适配器的 feature 与 `*_BACKEND` 运行期选择按 `_conventions/ids-time-config.md` §4。

泳道与工期：BE2 负责存储、CDN 签名、上传会话、缓存、MQ、审计（第 11–13 周，f3 完成后）；BE1 负责搜索与分析双后端（第 11–13 周）；G4 闸口第 14 周两人共同复核。存储、缓存、MQ、审计的代码随 f2 的 backend 整体复制进入仓库，本 change 负责统一配置、补契约测试与新增部分（分片上传会话、CDN 签名、搜索 outbox、分析双后端）。闸口 G4（全部适配器过契约测试）。

不在范围：搜索与看板的业务查询与页面（MVP2）、ClickHouse 正式切换流程（MVP4）。

## Capabilities

### New Capabilities
- `platform/object-storage`：对象存储后端选择、分片上传会话、签名 URL 与配额计量。
- `platform/cache`：缓存后端模式、键命名与降级行为。
- `platform/message-bus`：进程内与 NATS 总线的投递语义。
- `platform/search-index`：索引划分、outbox 写入、重建、过滤安全与兜底查询。
- `platform/analytics-store`：分析事件写入、双后端一致的读取接口与保留期。
- `platform/audit-log`：审计记录的字段、不可变性、后端选择与保留。

### Modified Capabilities

（无）

## Impact

- 代码：`crates/mp-infra`、`mp-search`、`mp-analytics`、`mp-audit`。
- 部署：本地 compose 增加 `search`、`analytics` profile；ClickHouse 端口 29009。
- 对应 F 退出标准第 1–2 条。依赖 f2。
