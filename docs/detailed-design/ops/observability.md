# 可观测性：日志、追踪、指标、告警

> 版本 v0.1 · 2026-10-29。SLO 定义见 `nfr/slo-capacity-limits.md` §1；runbook 见 `ops/deployment.md` §13。
> [搬: `crates/infra/observability/src/{class.rs,scrub.rs,types.rs,propagation.rs,init.rs}`、`crates/backend/src/monitoring/{http_metrics,db_metrics,redis_metrics,mq_metrics,file_metrics,alert_rules}.rs`、`crates/backend/config/prometheus/*.rules.yml`、`deploy/observability/`] [参: `docs/agent-base/detailed-design/ops/observability.md`、`adr/0014-observability-and-logging-policy.md`]。

## 1. 日志策略

- 结构化 JSON，一行一条；生产 stdout → Collector → Loki；本地另写滚动文件 `target/logs/`。
- **同一 scrubber 适用于所有环境**，没有"开发模式明文"代码路径。
- DEBUG：核心函数入参 / 出参经 scrubber 记录；生产默认关闭，可按 `trace_id` 或 `tenant_hash` 临时开启 ≤ 30 分钟 默认值（运营工单 + 审计）。
- INFO：业务关键事件（状态转换、发布、撤销、审批）的脱敏摘要。
- WARN / ERROR：错误码、`error_key`、内部原因（不含 PII / 密钥）。

### 1.1 必填字段（每请求）

| 字段 | 类 | 来源 |
|---|---|---|
| `ts` | A | RFC 3339 UTC 微秒 |
| `level` | A | |
| `service` | A | 固定 `mp-server` |
| `role` | A | `MP_ROLE` |
| `module` | A | `mp-dist`、`mp-auth` 等 |
| `trace_id` / `span_id` | A | W3C |
| `request_id` | A | `X-Request-Id`（UUID v7） |
| `surface` | A | `public \| dev \| tenant \| admin \| dist \| oauth \| open \| worker` |
| `tenant_hash` | B | HMAC(env key, tenant_id) 前 16 hex；system tenant 记 `system` |
| `principal_kind` | A | `developer \| tenant_staff \| operator \| end_user \| host_app \| client \| worker \| anonymous` |
| `principal_hash` | B | 用户 / host_key / client_id 的哈希 |
| `app_id` | A | `mp_app_…`（非个人资源 ref，原值允许） |
| `op` | A | catalog 方法 ID（`dist.manifest.get`）或内部操作名（`outbox.search.flush`） |
| `outcome` | A | `ok \| denied \| conflict \| error` |
| `code` | A | 错误码整数 |
| `latency_ms` | A | |

### 1.2 字段分类（`class.rs` A/B/C/D）

| 类 | 处理 | mp-platform 字段举例 |
|---|---|---|
| A 原值 | 允许（字符串仍过模式扫描） | 状态、错误码、`version_code`、`ratio`、`slot`、`app_id`、`version_ref`、`release_ref`、`scope`、`client_id`、`host_ref`、计数、时长 |
| B 哈希 | HMAC-SHA256 截 16 hex，字段名加 `_hash` | `tenant_id`、`user_id`、`openid`、`unionid`、`device_hash`（再哈希）、`host_user_id`、`email`、`phone_e164`、IP（截 /24 后哈希） |
| C 摘要 | `{len, h}` | `release_notes`、`description`、`reason`、`checklist`、webhook `payload`、`details.violations`、搜索 `q` |
| D 丢弃 | `[REDACTED]` | `password`、`totp`、`app_secret`、`client_secret`、`host_secret`、`sign`、`X-Host-Sign`、`code`、`code_verifier`、`consent_ref`、`access_token`、`refresh_token`、`id_token`、`authorization`、`webhook_secret`、签名 URL query `s` |

未登记字段默认 C；名字像密钥的未登记字段为 D（`SECRET_NAME` 正则 [搬]）。字段表 `contracts/log-fields.json` 由 `catalog.json` 生成，CI 校验覆盖全部 DTO 字段。

### 1.3 `Secret<T>` 与类型层

- 凭据类结构体字段一律包 `Secret<T>`（`Debug`/`Display` 输出 `[REDACTED]`）；正文类 `Sensitive<T>`；个人标识 `PersonRef`（`hash:<16hex>`）[搬: `types.rs`]。
- DTO 派生 `Debug` 时凭据字段必须是 `Secret<String>`；clippy 自定义 lint（或 `sensitive_logging_contract_test.rs` 模式 [搬]）扫描 `Debug` 派生中出现 `secret|token|password` 字段名且非 `Secret<…>` 即失败。
- 模式层：A 类字符串扫描手机号、邮箱、身份证、卡号（Luhn）、JWT、`Bearer`、`mpat_`/`mprt_`/`mpac_`/`hk_` 前缀；命中替换 `[PATTERN]` 并计数 `mp_obs_scrubber_pattern_hits_total`（告警）。

## 2. 追踪

| 项 | 规则 |
|---|---|
| 协议 | W3C `traceparent` / `tracestate` [搬: `propagation.rs`] |
| 入站 | 控制台 SDK、mp-sdk 生成 `traceparent`；dimina GET 清单无法带头 → 服务端新建 root span，`request_id` 关联 |
| 内部 | actix span → diesel 查询 span（`db.statement` 仅模板，不含参数）→ Redis / S3 / Typesense / ClickHouse 客户端 span |
| 异步 | outbox 行保存 `trace_id`（`payload._trace`），worker 处理时用 span link 关联 |
| 出站 | Webhook 请求带 `traceparent`，开发者可关联 |
| 采样 | prod 头部 10% 默认值；Collector 尾部保留全部错误、`outcome=denied` 中的签名失败、延迟 > 对应 SLO p99 |
| 导出 | feature `otel` → OTLP 4317 → Tempo |

## 3. 指标目录

本表是指标名的唯一登记处。服务文档中与本表同义的指标必须用本表名称，额外列出的模块指标须按同一命名规则补登。应用指标用 `mp_<area>_<name>_<unit>`，迁移自 `backend_*` 的指标同步更新告警规则。外部 exporter 指标使用各自的命名空间。标签禁止高基数个人标识。`tenant` 标签在租户数 ≤ 1000 时默认启用，超过改为 `tenant_tier`。

| 指标 | 类型 | 标签 | 说明 |
|---|---|---|---|
| `mp_http_requests_total` | counter | `surface, route, method, status, code` | [搬: `backend_http_requests_total`] |
| `mp_http_request_duration_seconds` | histogram | `surface, route, method` | 桶 5ms…10s |
| `mp_http_inflight` | gauge | `surface` | HPA |
| `mp_http_rate_limit_hits_total` | counter | `surface, scope(ip\|tenant\|host_key\|client)` | [搬] |
| `mp_db_pool_connections` | gauge | `domain, role, state(idle\|active)` | 每域池 |
| `mp_db_pool_wait_seconds` | histogram | `domain` | 取连接等待 |
| `pg_wal_receiver_streaming` | gauge | `replication_role`（采集目标） | PostgreSQL exporter 从 `pg_stat_wal_receiver` 读取 WAL 接收状态，streaming 为 1，其余为 0 |
| `mp_db_operation_duration_seconds` | histogram | `domain, op` | [搬: `backend_db_operation_duration_seconds`] |
| `mp_db_rls_unset_rejections_total` | counter | `domain` | 服务 PostgreSQL 连接池观察到的缺失租户上下文写入拒绝。每个域从 0 开始，`public` 归入 `platform`，`ab_im` 归入 `im`。 |
| `mp_outbox_pending` | gauge | `domain(search\|analytics\|notify\|mail)` | 未处理行数，包含等待退避到期的行 |
| `mp_outbox_lag_seconds` | gauge | `domain` | `now - min(created_at) WHERE processed_at IS NULL` |
| `mp_outbox_failures_total` | counter | `domain, reason` | |
| `mp_manifest_requests_total` | counter | `outcome(stable\|candidate\|not_in_rollout\|delisted\|suspended\|token_invalid), platform` | 清单 QPS |
| `mp_manifest_token_failures_total` | counter | `reason(invalid\|expired\|revoked)` | 清单令牌（R26） |
| `mp_launch_check_total` | counter | `allowed, reason` | 启动检查（R27） |
| `mp_launch_check_duration_seconds` | histogram | — | SLO-DIST-05 |
| `mp_manifest_duration_seconds` | histogram | `cache(hit\|miss)` | |
| `mp_manifest_bucket_total` | counter | `slot` | 分桶分布；与 `ratio` 比对 |
| `mp_manifest_cache_hit_ratio` | gauge | — | Redis 清单缓存 |
| `mp_host_signature_failures_total` | counter | `reason(skew\|mismatch\|replay\|key_revoked\|key_unknown)` | |
| `mp_host_sig_replay_check_skipped_total` | counter | — | Redis 不可用时跳过重放检查 |
| `mp_worker_lease_held` | gauge | `name` | 租约持有 |
| `mp_worker_tick_errors_total` | counter | `name` | |
| `mp_audit_mirror_failures_total` | counter | `backend` | 每条审计记录的失败投递次数 |
| `mp_audit_archive_failures_total` | counter | | 审计月分区归档失败并保留分区的尝试次数 |
| `mp_mq_send_failures_total` | counter | `backend(basu\|nats)` | 单条或批量发送最终失败的次数，每次调用最多计一次 |
| `mp_package_validation_oldest_seconds` | gauge | — | 最早仍处于 validating 的包年龄 |
| `mp_readiness_degraded` | gauge | — | 最近一次就绪探测返回 degraded 时为 1 |
| `mp_package_validation_duration_seconds` | histogram | `result(pass\|warn\|fail)` | |
| `mp_package_scan_findings_total` | counter | `rule, severity` | |
| `mp_review_pending` | gauge | `stage` | 队列深度 |
| `mp_review_age_seconds` | histogram | `stage, decision` | 提交到裁决 |
| `mp_review_sla_breaches_total` | counter | `stage` | `due_at` 过期 |
| `mp_release_events_total` | counter | `kind(create\|rollout\|full\|rollback\|delist\|relist\|force_offline\|restore)` | |
| `mp_oauth_tokens_issued_total` | counter | `grant_type, kind` | |
| `mp_oauth_token_failures_total` | counter | `grant_type, error(invalid_grant\|invalid_client\|invalid_scope\|reuse\|server_error)` | 授权码、刷新、客户端凭据与其他请求分别使用固定 grant 标签；依赖不可用计为 `server_error` |
| `mp_oauth_token_duration_seconds` | histogram | `grant_type` | |
| `mp_oauth_refresh_reuse_total` | counter | — | 安全信号 |
| `mp_oauth_consent_total` | counter | `decision` | |
| `mp_webhook_deliveries_total` | counter | `event, outcome(delivered\|retry\|failed\|disabled)` | |
| `mp_webhook_delivery_duration_seconds` | histogram | `event` | |
| `mp_im_push_credential_invalid_total` | counter | `provider(apns\|fcm\|harmony)` | IM 首次投递与重试收到供应商明确拒绝凭据的次数 |
| `mp_search_index_lag_seconds` | gauge | `index_kind` | outbox → 引擎 |
| `mp_search_queries_total` | counter | `surface, engine, fallback(true\|false)` | 搜索路径完成时计一次；配置关闭归为 `engine=none` |
| `mp_analytics_flush_lag_seconds` | gauge | `backend(duckdb\|clickhouse)` | 未确认 outbox 行的最大年龄，含退避中的行，清空后为 0 |
| `mp_analytics_events_ingested_total` | counter | `type` | SDK 事件 |
| `mp_sdk_event_batches_total` | counter | `outcome` | `dist.events.batch` |
| `mp_sdk_version_requests_total` | counter | `sdk_minor, platform` | 兼容窗口 |
| `mp_quota_exceeded_total` | counter | `quota` | 1304 |
| `mp_approval_pending` | gauge | `action` | |
| `mp_obs_scrubber_pattern_hits_total` | counter | — | 应恒为 0 |
| `mp_redis_*`、`mp_file_*`、`mp_mq_*` | — | — | [搬: `redis_metrics.rs`、`file_metrics.rs`、`mq_metrics.rs`] 改前缀 |

## 4. 仪表盘（Grafana，JSON 入库 `deploy/observability/config/grafana/dashboards/mp-*.json`）

| ID | 名称 | 内容 |
|---|---|---|
| G1 | 平台总览 | 各 SLO 当前值、30 天剩余预算、燃烧率、活跃告警 |
| G2 | 分发 | 清单 QPS（按 outcome / platform）、p50/p95、缓存命中、分桶分布 vs ratio、签名失败原因 |
| G3 | 授权中心 | 签发 / 失败按 grant、refresh 重用、consent 转化、JWKS 版本 |
| G4 | 审核与发布 | 队列深度、SLA、裁决耗时、发布 / 回滚事件流 |
| G5 | outbox 与集成 | 各域 pending / lag、webhook 成功率、搜索索引滞后、分析 flush 滞后 |
| G6 | 依赖 | PG（连接池、复制延迟、慢查询、锁）、Redis、S3、Typesense、ClickHouse |
| G7 | 租户视角 | 按 `tenant_tier` 的请求、配额超限、限流命中 |
| G8 | SDK | 版本分布、事件摄入、`SdkTooOld` 次数 |

迁移 [搬: `grafana_dashboard_drilldown_contract_test.rs`] 的契约测试：每个面板查询中的指标名必须存在于本目录。

## 5. 健康端点

| 端点 | 检查 | 用途 |
|---|---|---|
| `GET /api/v1/health/live` | 进程存活 | liveness |
| `GET /api/v1/health/ready` | 阻塞项：PG（`SELECT 1` ≤ 1s）、无待执行迁移、审计后端、对象存储探测；非阻塞（失败只报 `degraded`）：Redis、搜索、分析；`im`（feature 开且角色含 im 时为阻塞项）。与 `services/mp-server.md` §9 一致 | readiness |
| `GET /metrics` | Prometheus | 内网 |
| `GET /api/v1/version` | `{build, contract_release_id, min_sdk_version}` | 发布核对 |

`ready` 响应：`{status: ok|degraded|down, checks:{db, migrations, audit, storage, redis, search?, analytics?, im?}}`。

## 6. 告警规则（阈值均为默认值）

规则文件 `config/prometheus/alerts.mp.rules.yml`、`slo.rules.yml`，由 `alert_rules.rs` [搬] `include_str!` 并有契约测试断言覆盖下表。告警文本只含指标、标签、runbook 链接。

| ID | 表达式（概要） | for | 级别 | Runbook |
|---|---|---|---|---|
| A-SLO-BURN-FAST | 任一 SLO 1h 燃烧率 ≥ 14.4 且 5m ≥ 14.4 | 2m | SEV2 page | RB-01 |
| A-SLO-BURN-SLOW | 6h 燃烧率 ≥ 6 | 15m | SEV3 | RB-01 |
| A-MANIFEST-5XX | 清单 5xx 比例 > 1% | 5m | SEV2 | RB-02 |
| A-MANIFEST-LATENCY | 清单或 `launch.check` p95 > 150ms | 10m | SEV3 | RB-02 |
| A-MANIFEST-TOKEN | `mp_manifest_token_failures_total` 速率 > 基线 ×5 且 > 10/s | 10m | SEV3 | RB-02 |
| A-HOST-SIG | `mp_host_signature_failures_total` 速率 > 基线 ×5 且 > 10/s | 10m | SEV3 | RB-02 |
| A-OUTBOX-LAG | `mp_outbox_lag_seconds{domain="notify"}` > 300 或 search > 120 或 analytics > 900 | 10m | SEV3 | RB-03 |
| A-AUDIT-ARCHIVE | `mp_audit_archive_failures_total` 在 10 分钟内增长 | 0 | SEV3 | RB-03 |
| A-PG-REPL | 复制延迟 > 10s、同步副本 WAL 接收中断或同步副本不可达 | 2m | SEV2 | RB-04 |
| A-PG-POOL | `mp_db_pool_wait_seconds` p95 > 100ms | 10m | SEV3 | RB-04 |
| A-OAUTH-FAIL | token 失败率（排除 invalid_grant 正常过期）> 5% | 10m | SEV2 | RB-05 |
| A-OAUTH-REUSE | `mp_oauth_refresh_reuse_total` 速率 > 1/min | 15m | SEV3 安全 | RB-05 |
| A-WEBHOOK-FAIL | 全局 webhook 成功率 < 95% | 30m | SEV3 | RB-06 |
| A-VALIDATE-STUCK | `validating` 版本最老 > 10 分钟 | 5m | SEV3 | RB-07 |
| A-REVIEW-SLA | `mp_review_sla_breaches_total` 增长 | 0 | SEV4 工单 | RB-08 |
| A-SCRUBBER-HIT | `mp_obs_scrubber_pattern_hits_total` 增长 | 0 | SEV2 安全 | RB-09 |
| A-RLS-UNSET | `mp_db_rls_unset_rejections_total` 增长 | 0 | SEV2 | RB-09 |
| A-SEARCH-DOWN | 已配置外部引擎的查询中，`fallback="true"` 占比 > 50% | 10m | SEV3 | RB-10 |
| A-ANALYTICS-LAG | `mp_analytics_flush_lag_seconds` > 3600 | 15m | SEV3 | RB-10 |
| A-ACME-FAIL | 证书剩余 < 14 天 | 1h | SEV3 | RB-11 |
| A-CLOCK-SKEW | 节点时钟偏差 > 2s | 5m | SEV3 | RB-12 |
| A-READY-DEGRADED | `ready` 返回 degraded 的实例占比 > 50% | 10m | SEV3 | RB-10 |

P0 最小集：A-SLO-BURN-FAST、A-PG-REPL、A-OUTBOX-LAG、A-SCRUBBER-HIT、A-RLS-UNSET；P3 加清单类；P5 加 OAuth / Webhook 类。

## 7. SLO 与错误预算衔接

- SLI 由 `slo.rules.yml` 的 recording rules 产生：`mp:sli_availability:ratio_rate5m{slo="manifest"}` 等；可用性 = 非 5xx 且非 1003 / 有效请求（4xx 客户端错误计为良好）。
- 预算窗口 30 天滚动；多窗口燃烧率告警见 §6；预算耗尽 → 冻结非修复发布（`ops/cicd-and-migrations.md` §5）。
- 每个 SLO 在 `nfr/slo-capacity-limits.md` §1 登记 recording rule 名，`nfr-check` 校验两处一致。

## 8. 保留

| 数据 | 保留（默认值） |
|---|---|
| 日志（Loki） | 30 天热、90 天冷（对象存储） |
| trace（Tempo） | 14 天 |
| 指标（Prometheus） | 15 天本地；长期 13 个月降采样（可选 Thanos / Mimir） |
| 审计 | DB，365 天（不属可观测保留） |
