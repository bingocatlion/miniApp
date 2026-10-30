# SLO、容量、限制与保留期

> 版本 v0.1 · 2026-10-29。本文所有数值除标注"契约"外均为**默认值**，运营后台可改，改动写审计（`01-review` §4）。限制的契约来源：`_conventions/api-conventions.md` §3/§5、`db/schema.md` §3/§14、`api/catalog.md`、架构 D/Z 节。
> [参: `docs/agent-base/detailed-design/nfr/slo-capacity.md`（SLO 目录结构、错误预算策略、容量公式写法、压测阈值表）、`adr/0002-deployment-topology-regions-rpo-rto.md`]。

## 1. SLO（30 天滚动窗口）

可用性 = 良好请求 / 有效请求；5xx 与 1003 计坏；4xx 计好；延迟按服务端直方图。上游（开发者服务器、宿主）耗时不计入。

| SLO | 面 / 端点 | 可用性 默认值 | p50 默认值 | p95 默认值 | recording rule |
|---|---|---|---|---|---|
| SLO-DIST-01 | `dist.manifest.get` | 99.95% | 20ms | 80ms | `mp:sli_availability:ratio_rate5m{slo="manifest"}` |
| SLO-DIST-02 | `dist.apps.list`、`dist.search` | 99.9% | 50ms | 200ms | `{slo="dist_list"}` |
| SLO-DIST-03 | `dist.events.batch` | 99.9% | 30ms | 150ms | `{slo="events"}` |
| SLO-DIST-05 | `dist.launch.check` | 99.95% | 20ms | 80ms | `{slo="launch_check"}`（启动路径，与清单同级） |
| SLO-DIST-04 | 包下载（CDN） | 99.9%（CDN 供应商 SLA） | — | — | CDN 日志 |
| SLO-AUTH-01 | `oauth.token`、`oauth.authorize` | 99.95% | 40ms | 150ms | `{slo="oauth"}` |
| SLO-AUTH-02 | `oauth.introspect`、`userinfo`、`/v1/open/*` 读 | 99.9% | 20ms | 100ms | `{slo="open_read"}` |
| SLO-AUTH-03 | 撤销可见性 | 99.9% 的撤销 ≤ 5s 生效 | — | — | 合成探针 |
| SLO-CON-01 | 控制台 `/api/v1/{dev,tenant,admin}` 读 | 99.9% | 60ms | 300ms | `{slo="console_read"}` |
| SLO-CON-02 | 控制台写（不含上传） | 99.9% | 100ms | 500ms | `{slo="console_write"}` |
| SLO-PKG-01 | 包上传到 `dev`/`invalid` | 99% 在 2 分钟内完成校验 | 20s | 90s | `mp_package_validation_duration_seconds` |
| SLO-REL-01 | 发布 / 回滚生效（新清单可见） | 99% ≤ 60s | 5s | 30s | 合成探针 |
| SLO-WH-01 | Webhook 首次投递 | 99% ≤ 30s（开发者端点健康时） | 2s | 10s | `mp_webhook_delivery_duration_seconds` |
| SLO-SRCH-01 | 搜索索引滞后 | 99% ≤ 60s | — | — | `mp_search_index_lag_seconds` |
| SLO-ANA-01 | 分析 flush 滞后 | 99% ≤ 15 分钟 | — | — | `mp_analytics_flush_lag_seconds` |
| SLO-REV-01 | 审核 SLA（人工） | 租户审核 48h、平台复核 24h（与 `services/mp-review.md` §7 一致）达标 ≥ 95% | — | — | `mp_review_age_seconds` |

## 2. 错误预算策略

| 项 | 规则 |
|---|---|
| 预算 | 99.95% → 21.6 分钟 / 30 天；99.9% → 43.2 分钟；99% → 7.2 小时（算术） |
| 告警 | 1h 与 5m 燃烧率 ≥ 14.4 → SEV2；6h ≥ 6 → SEV3；3 天 ≥ 1 → 工单（`ops/observability.md` §6） |
| 冻结 | 某 SLO 预算耗尽 → 该面冻结非修复发布，直到剩余 > 25%；豁免需后端负责人 + 运维双签 |
| 依赖归因 | CDN、开发者服务器、宿主原因不计入；PG / Redis / S3 故障计入 |

## 3. 容量模型

### 3.1 负载画像（GA 后 12 个月，单区域，默认值）

| 量 | 值 |
|---|---|
| 租户 | 200 |
| 宿主 App | 400 |
| 开发者组织 / 席位 | 3,000 / 15,000 |
| 小程序（已上架） | 20,000 |
| 版本上传 / 天 | 2,000 |
| 终端 DAU（所有宿主合计） | 5,000,000 |
| 每 DAU 每日小程序启动 L | 6 |
| 已授权用户 × 小程序 consent 行 | 30,000,000 |

### 3.2 公式

| 量 | 公式 | 代入 |
|---|---|---|
| 清单平均 QPS | `DAU × L / 86400` | 5e6 × 6 / 86400 ≈ **347** |
| `launch.check` 平均 / 峰值 QPS | 每次启动一次，同清单 | ≈ 347 / **1,040** |
| 每宿主清单峰值 | 峰值 / 宿主数 400（头部宿主可占 30%） | 平均 ≈ 2.6 rps（156 rpm）；头部宿主 ≈ 312 rps（18,700 rpm），故每宿主清单限流默认 ≥ 20000 rpm（`api-conventions.md` §5） |
| 清单峰值 QPS | 平均 × 峰均比 3 | ≈ **1,040**（压测目标 1k rps） |
| 清单 PG 查询 QPS | 峰值 × (1 − 缓存命中 0.9) | ≈ 104 |
| token 端点 QPS | 每 DAU 每日 2 次刷新 × DAU / 86400 × 3 | ≈ 350 峰值 |
| SDK 事件 / 天 | DAU × L × 4 事件 | 1.2e8 / 天；批 ≤ 500 → 批请求峰值 ≈ 15 rps |
| 包存储增长 | 上传 / 天 × 平均包 6 MB × 365 | 2,000 × 6 MB × 365 ≈ **4.4 TB / 年**（版本化 × 1.2 → 5.3 TB） |
| 用户文件 | 按套餐 `file_quota_gb` 汇总，假设 20% 使用率 | 估 10 TB / 年 |
| `access_token` 行 | 活跃族 × 每日签发（15 分钟 TTL + 7 天保留） | 约 2e8 行 / 周（按日分区 默认值，或改 Redis 存储，P5 压测后定） |
| 审计行 | 写操作 / 天 ≈ 5e5 | 1.8e8 / 年 → 月分区 |
| 分析行 | 1.2e8 / 天 | ClickHouse 必需；DuckDB 仅单机 ≤ 1e6 / 天 |

### 3.3 规格（起步，默认值）

| 组件 | 规格 |
|---|---|
| mp-server `api` | 3 × (2 vCPU / 2 GiB)；每实例清单 ≥ 500 rps（缓存命中） |
| `auth` | 2 × (2 vCPU / 2 GiB) |
| `worker` | 2 × (2 vCPU / 2 GiB) |
| PG | 8 vCPU / 32 GiB / 1 TB（P6 前可 4 / 16 / 500 GB） |
| Redis | 3 节点 Sentinel 4 GiB |
| Typesense | 3 × (2 vCPU / 4 GiB) |
| ClickHouse | 2 × (8 vCPU / 32 GiB / 2 TB) |

扩容触发：CPU > 60%（HPA）；PG 连接池等待 p95 > 100ms；`access_token` 表 > 5e8 行。

## 4. 限制表（统一）

| 类别 | 限制 | 值 | 超限 | 来源 |
|---|---|---|---|---|
| 包 | 主包 / 总包 | 基础 4/20 MB · 标准 8/40 MB · 企业 可配 | 3101 | 套餐（契约字段） |
| 包 | 文件数 | ≤ 5000 | 3100 | Z 节 |
| 包 | 单文件（warn） | 2 MB | scan warn | 本文 |
| 包 | 压缩比 / 解压总量 | 单条目 ≤ 100；总解压 ≤ `max_total_pkg_mb` × 4 | 3100 | 本文 |
| 包 | 单请求上传 | 包 ≤ min(`max_total_pkg_mb`, 20 MB)；超套餐 3101，超 20 MB 改走分片会话（1601 `use_upload_session`）；请求体（含 multipart 开销）≤ 21 MB | 3101 / 1601 | catalog §3、`services/mp-miniapp.md` §6 |
| 包 | 系统硬上限（分片会话） | 100 MB | 1601 | 本文 |
| 包 | 校验超时 | 120s / 任务，重试 3 次 | `invalid` | `services/mp-miniapp.md` §7 |
| 小程序 | 每租户数 | 基础 20 · 标准 200 · 企业 不限 | 1304 | 套餐 |
| 小程序 | 同时在审版本 | 1 | 3103 | SM §1 |
| 组织 | 组织 / 席位 | 5/20 · 50/200 · 不限 | 1304 | 套餐 |
| 宿主 | 宿主 App | 1 · 5 · 不限 | 1304 | 套餐 |
| 宿主 | Host Key / (宿主, 环境) | 1 active + 1 rotating | 1304 | `services/mp-identity.md` §8 |
| 文件 | 每小程序配额 / 单文件 | 1 GB/50 MB · 10 GB/200 MB · 可配 | 3700 / 3701 | 套餐 |
| 文件 | 分片大小 | 8 MB（5 MB–64 MB） | 1001 | 本文 |
| 文件 | 上传会话 TTL | 24h | `expired` | SM §9 |
| 存储 | 租户对象存储 | 10 · 100 GB · 可配 | 1304 | 套餐 |
| i18n | 语言数 | 1 · 3 · 不限 | 1304 | 套餐 |
| 限流 | 每 IP（公开、授权中心） | 120 / 60s | 1005 | 契约 API §5 |
| 限流 | 每租户控制台 / 开放 API | 600 · 3000 · 可配 rpm | 1005 | 契约 |
| 限流 | 每宿主搜索 / 已上架列表 | 3000 rpm | 1005 | `api-conventions.md` §5 |
| 限流 | 清单（R26 令牌） | 每令牌 60 rpm；每 IP 1200 rpm；每宿主 ≥ 20000 rpm（默认值，可配；`api-conventions.md` §5） | 1005 | `services/mp-dist.md` §4.1 |
| 限流 | `launch.check` | 每设备 30 rpm | 1005 | `api-conventions.md` §5 |
| 限流 | 公开面租户申请 | 每 IP 5 次/天 | 1005 | `services/mp-saas.md` §7 |
| 限流 | 每 OAuth 客户端 token | 300 rpm | 1005 | 契约 |
| 限流 | 登录失败 | 5 次验证码；10 次锁 15 分钟 | 1100 | 契约 |
| 限流 | SDK 桥调用 | 200 / s / 小程序 | 1005 | 本文 |
| TTL | 授权码 | 60s | 3411 | 契约 DB CHECK |
| TTL | `mpat_` / `mprt_` | 15 分钟 / 30d 滑动、90d 上限 | 1101 / 3415 | 契约 V 节 |
| TTL | client token | 1h | 1101 | Y 节 |
| TTL | 控制台 access | dev/tenant 1h · ops 30 分钟 | 1101 | Y 节 |
| TTL | 控制台 refresh | dev 7 天 · tenant 空闲 2h / 绝对 12h · ops 空闲 30 分钟 / 绝对 8h | 1101 | `security/authn-authz.md` §7 |
| TTL | 设备会话 `mpdv_` | 24h（静默重建） | 3414 | `services/mp-auth.md` §9 |
| TTL | 清单令牌 `mpmt_` | 30 天，提前 7 天轮换，新旧并存 7 天 | 3404 | 契约 R26 |
| TTL | 启动票据 `mplt_` | 24h；`launch.check` 离线缓存 24h（`allowed=false` 不过期） | — | 契约 R27/R28 |
| TTL | 宿主会话 `host_user_token` | 默认 7 天，≤ 30 天 | — | `services/mp-dist.md` §9 |
| TTL | CDN 签名 URL | 10 分钟 | 403（CDN） | Z 节 |
| TTL | 签名时间窗 | ±300s | 3401 | 契约 |
| TTL | 幂等键 | 24h | — | 契约 |
| TTL | 游标 | 24h | 1004 | 契约 |
| TTL | 邀请 | 7 天 | `expired` | catalog |
| TTL | 审批 | 24h | `expired` | SM §8 |
| TTL | 审核 claim | 2h 自动释放 | — | SM §2 |
| TTL | 发布快照缓存 | 进程内 10s + Redis 300s，发布时主动失效 | — | `services/mp-release.md` §11 |
| 分页 | 控制台 `page_size` | 1–200，默认 20；total > 10 万估算 | 1001 | 契约 |
| 分页 | 分发 / 开放 `limit` | 1–100，默认 20 | 1001 | 契约 |
| 事件 | `dist.events.batch` | ≤ 500 条 / 批；≤ 1 MB 默认值 | 1001 | 契约 |
| Webhook | 重试 | 1m/5m/30m/2h/12h/24h 共 6 次 | `failed` | 契约 |
| Webhook | 自动禁用 | 连续 50 次失败 | `disabled` | 契约 |
| Webhook | 超时 / 载荷 | 10s / 256 KB 默认值 | retry | 本文 |
| Webhook | 订阅端点 | 每环境 1 个 URL | — | DB `oauth_client` |
| 搜索 | 文档大小 | ≤ 64 KB / 文档；描述截断 2,000 字符 | 截断 | 本文 |
| 搜索 | 查询 `q` | 1–64 字符 | 1001 | `services/mp-search.md` §7 |
| IM | 消息 / 月 | — · 100 万 · 可配 | 3802 | 套餐 |
| 媒体 | 任务 / 月 | 1 万 · 50 万 · 可配 | 1304 | 套餐 |
| 设备 | 每用户设备 | 10（`tenant_plan.max_devices_per_user`） | 1206 | 契约 schema §3 |
| 会话 | 控制台并发会话 | dev 10 · tenant 5 · ops 2 | 最旧会话下线 | 本文 |

计量口径：配额以 `mp_saas.quota_usage(tenant_id, quota, period)` 为准，在业务事务内 `UPDATE … SET used = used + n WHERE used + n <= limit` 原子扣减；月度配额 `period` 为月初日期；累计型（存储类）配额 `period` 为哨兵日期 `1970-01-01`（主键列不可为 NULL，`services/mp-saas.md` §4）；超限返回 1304 且 `details.quota{name,limit,used}`。套餐降级不删数据，只阻止新增。

## 5. 降级策略

| 依赖故障 | 行为 | 用户可见 |
|---|---|---|
| 搜索引擎不可用 | 控制台搜索回退 PG `pg_trgm`（只搜 name/alias，`limit` ≤ 20，`fallback=true` 计数）；`dist.search` **不**回退（保护 PG），返回 3501；outbox 继续积压，恢复后补 | 控制台精度下降；终端搜索暂不可用 |
| 分析后端不可用 | `dau`/`launches` 读 `mp_analytics.daily_snapshot`（昨日及以前），响应 `data.degraded=true`；`retention`、`update_funnel` 返回 3601；`analytics_outbox` 积压 | 当日数据缺失 |
| Redis 不可用 | 限流回退进程内固定窗口（每实例阈值 = 全局 / 实例数）；清单与 `launch.check` 绕过 Redis 直查 PG（只读副本）；幂等预检退化为 PG 唯一键；Casbin 失效改为 30s 指纹轮询（`services/mp-identity.md` §5）；Host 签名重放检查跳过并计数；MFA step-up 一律要求重新验证 | 延迟上升 |
| S3 不可用 | 清单继续返回最后已知 release（数据在 PG，`packageUrl` 签名不依赖 S3 可用）；`launch.check` 不受影响；新上传返回 1003；发布门禁 `package_integrity` 失败 → 3300 | 下载失败由 dimina `onUpdateFailed` 保留旧包 |
| CDN 不可用 | `packageUrl` 切换到源站签名 URL（运营开关 `kill.cdn`） | 下载变慢 |
| PG 主故障 | 自动切换；切换期写 1003（R2 重试）；清单读走副本 | 短暂写失败 |
| KMS 不可用 | `id_token` 签发失败 → 3411 之外的 1003；`mpat_` 签发不依赖 KMS 继续 | OIDC 登录失败 |
| Webhook 接收方不可用 | 退避重试，不影响主流程 | 开发者延迟收到 |
| 审核人力不足 | 审核超时只标记 `expired` 并升级，不自动通过 | — |

## 6. 保留与删除计划

| 数据 | 保留 默认值 | 执行 |
|---|---|---|
| `authorization_code`、`login_code`、`mfa_challenge` | 过期后 1 天 | worker 每 10 分钟，批 1000 |
| `access_token` | 过期后 7 天 | worker 每小时 |
| `refresh_token` / `refresh_family` | 族 revoked 或 absolute 过期后 30 天 | worker 每日 |
| `idempotency_key` | 24h | worker 每小时 |
| `analytics_outbox` | flush 后 7 天 | 月分区 drop |
| `sdk_event_inbox` | processed 后 3 天 | worker 每日 |
| `search_outbox` | processed 后 3 天 | worker 每日 |
| `webhook_delivery` | 30 天（分区上界早于 now − 30d 整分区 drop） | `partition_maintainer` |
| `release_event` | 永久（量小） | — |
| `audit_log` | `audit_retention_days`（365） | 月分区 drop 前导出 `mp-exports/archive/audit/`（归档 13 个月） |
| `manifest_token` / `launch_ticket` | 过期后 1 天 | `ttl_cleaner` |
| `access_token` / `device_session` 分区 | 日分区保留 8 天 | `partition_maintainer` |
| `inbox_item` | 90 天 | `ttl_cleaner` |
| 分析明细 | 套餐 `analytics_retention_days`（7 / 90 / 可配） | ClickHouse TTL |
| `daily_snapshot` | 2 年 | worker 每月 |
| 终端用户删除 | 立即清 PII；`openid` 90 天 | `privacy.delete_user` |
| 小程序 tombstone | 30 天后删包与文件 | worker |
| 租户 tombstone | 90 天后全域删除 | 双人审批 |
| 校验失败（`invalid`）版本包 | 7 天后删除包（`services/mp-miniapp.md` §7） | worker |
| 审核拒绝 / 已下线版本包 | 180 天后删除包（保留元数据） | worker |
| 日志 / trace | 30 天热 + 90 天冷 / 14 天 | 平台 |
| 备份 | 35 天 + 月度 13 个月 | 对象锁 |

## 7. 成本驱动

| 驱动 | 主要变量 | 控制手段 |
|---|---|---|
| CDN 流量 | 包大小 × 更新次数 × DAU | 套餐包上限；分包；`versionCode` 未变不下载 |
| 对象存储 | 包版本数、用户文件 | 失效版本 180 天清理；文件配额 |
| ClickHouse | 事件量 × 保留天数 | 套餐保留；聚合表；采样（企业版可关） |
| PG | `access_token` 写放大、审计 | 分区、短保留；必要时 token 迁 Redis |
| Typesense 内存 | 文档数 × 语言数 | 每租户索引、字段裁剪 |
| 审核人力 | 版本数 × 抽审比例 | `platform_sample_ratio` 20% |
| 出站 Webhook | 事件数 × 重试 | 6 次上限、自动禁用 |
