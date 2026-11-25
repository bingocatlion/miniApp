# Design

## Context

动机见 `proposal.md`。现状与约束：

- 存储、缓存、消息总线、审计、搜索的 trait 与实现随 f2 的 `crates/backend` 整体复制进入 `mp-server`（`migration/backend-copy-plan.md` 第 105–110 行：`storage/*`、`cache/*`、`mq/*`、`audit/*`、`search/*` 均为 keep；`analytics/{mod,traits,models}.rs` 为 modify，DuckDB / ClickHouse 实现已被 agent-base S2 删除）。本 change 不重写这些代码，只统一配置、补契约测试并新增缺失部分。
- 参考源（只读）：`agent-code-platform/crates/backend/src/{storage/traits.rs, cache/config.rs(RedisMode), mq/{traits.rs,basu_impl.rs,nats_impl.rs}, audit/{traits.rs,db_audit.rs,file_audit.rs,quickwit.rs}, search/{traits.rs,filter_safety.rs,typesense_impl.rs,meilisearch_impl.rs,multilingual/}, analytics/{traits.rs,mod.rs}}` 与已有测试 `storage_integration_test`、`storage_parity_contract_test`、`cache_integration_test`、`mq_integration_test`、`search_filter_safety_contract_test`、`admin_analytics_contract_test`。
- 权威契约：`_conventions/ids-time-config.md` §3–§4（`*_BACKEND` 与 feature）、`db/schema.md` §11、§13（outbox、`upload_session`、分区）、`db/state-machines.md` §9、`services/mp-search.md`、`services/mp-analytics.md`、`services/mp-server.md` §8、§9、§11、§14.1、§14.4、`services/mp-dist.md` §6（CDN 签名）、`nfr/slo-capacity-limits.md` §4–§6、`security/authn-authz.md` §6、§8、`testing/strategy.md` §3（CT-20、CT-23、CT-24、CT-25、CT-34）、§8（SA-01 – SA-07）、`ops/deployment.md`（compose profile、ClickHouse 29009）。
- 依赖 f2：worker 租约框架（任务 10.x）、outbox 写入接口（11.1）、`partition_maintainer` 含审计归档（11.4）、限流 Redis 降级（12.5）、`roles.sql` / `rls.sql`（6.9–6.10）、全量 DDL（6.3–6.6）、上游适配器测试移植（4.3）与健康端点（5.14）。f3 在第 9–10 周需要本 change 的 `CdnSigner`。

## Goals / Non-Goals

**Goals:**

- 每个适配器：一个 feature、一个 `*_BACKEND` 运行期开关、一组跨实现共用的契约测试，G4 时全部绿。
- 新增部分：通用分片上传会话、CDN 单对象与前缀签名、搜索 outbox / 索引 / 重建 / 兜底、分析 outbox / flusher / DuckDB / ClickHouse。
- F 退出标准第 1 条：`--all-features` 编译通过（含 `analytics-*`，解除 `testing/strategy.md` 允许 analytics 失败的临时豁免）。

**Non-Goals:**

- 搜索与看板的业务接口（`dist.search`、`dev/tenant.search`、`*.analytics.query`、`tenant.dashboard.get`）与 `daily_snapshot` worker（MVP2）；本 change 只交付它们依赖的库与 worker。
- `admin.search.indexes.*`、`admin.analytics.backend.*` 控制台接口与分析后端切换 / 双写 / 回填流程（MVP2 / MVP4）；重建只提供 CLI `mp-server index rebuild`。
- `open.files.*`、`dev.files.*`、包上传接口（MVP1 / MVP3）；本 change 只交付它们复用的 `UploadSessionService` 与配额计量函数。
- 审计查询与导出接口（`*.audit.list/export`，MVP2）。

## Decisions

### D-1 统一配置：`AdapterConfig` + 启动期 feature 校验

`AppConfig` 下新增 `adapters.{storage,cache,mq,search,analytics,audit}` 段，每段 `backend` 字段从 `*_BACKEND` 读取。启动序列在构建 `AppState` 前调用 `adapters::validate(&cfg)`：值非法或 `cfg!(feature = …)` 不满足时返回包含配置键与缺失 feature 名的错误并退出（`mp-server.md` §3 第 9–11 步）。备选"运行期懒加载并在首次使用时报错"会让配置错误在流量到来时才暴露，放弃。

选择 Redis 缓存时复用 `RedisMode` 解析部署模式，`REDIS_URL` 为必填种子地址。客户端在启动阶段校验静态配置。就绪探针按选定模式连接并 PING，断线报告 `degraded`，其他必需检查通过时维持 HTTP 200。`CACHE_BACKEND=none` 的探针报告 `disabled`。

`adapters::validate` 返回已校验的总线配置，进程用它创建共享的 `PlatformBus`。默认 Basu 编译进所有服务，`MQ_BACKEND=nats` 需要 `mq-nats`，并从 `NATS_URL` 读取地址。NATS 实例使用 Core NATS。连接在首次需要总线时建立，连接失败可以重试，当前进程不因此退出。`checks.mq` 报告连接状态，NATS 不可达时返回 `degraded` 并维持 HTTP 200。

`mp-infra` 的缓存入口用 `CacheKeyspace` 将逻辑键的第一个 `mp:` 替换为部署前缀。`CacheConnection` 检验键和 TTL 后才发送缓存写入。写入使用同一条 Redis 命令携带值和过期时间，避免分两条命令时留下永久键。

HTTP 与协议网关的 Redis 限流共享 `RedisSlidingWindow`。它按部署前缀解析逻辑键，在一个 Redis 脚本里校验窗口、记录准入与设置过期时间。超额时根据最早请求的分数返回重试间隔。

通用 Redis 客户端、拓扑选择、连接池和断路器位于 `mp_infra::redis_runtime`。服务通过 `RedisMetricSink` 将命令结果、连接尝试和断路器状态汇入现有指标注册表。缓存键和 TTL 由 `mp_infra::cache` 的业务入口校验。

已有 IM 序列号、投递队列、配置与集群注册的数据访问通过 `mp_infra::redis_state` 的具名操作发送。它们继续读取原地址和数据格式。序号与配置版本支持持久保存，投递队列保留显式续期和持久化操作。缓存新增数据仍通过缓存入口的前缀和 TTL 校验。CI 从 Cargo 元数据检查常规、可选、测试和构建依赖，包括按平台声明及重命名的依赖，确保 Redis SDK 由 `mp-infra` 单独声明。

租户数据通过 `TenantCache::for_tenant(&context)` 访问。访问器从中间件已解析的上下文取得租户 UUID，并以独立的业务域和资源 ID 构造 `mp:{tenant}:{domain}:{resource_id}`。两个参数各占一段，完整键在发送命令前被拒绝。实际前缀与写入过期时间继续由 `CacheConnection` 管理。

发布快照读取在 Redis 读失败时回落 PostgreSQL。Redis 写失败时返回已读到的 PostgreSQL 快照。连接失败按正在执行的操作计入 `mp_cache_errors_total{op}`，标签固定为 `get`、`set`、`delete` 和 `publish`。缓存未命中及关闭 Redis 时不增加错误计数。

条件写入与续期要求显式正数 TTL。缓存计数器每次成功递增都刷新 TTL，使用单键脚本完成。客户端在发送前把 TTL 转为可表示的毫秒截止时间。Redis 负责 64 位整数运算，从键读回的十进制值用于响应，避免 Lua 数值舍入。

`CacheClient::from_topology(config, keys)` 复用统一 Redis 运行时选择 Standalone、Sentinel 主节点或 Cluster。Cluster 的键操作由驱动按槽位路由。普通发布订阅在可用种子建立订阅，由 Redis 转发到其他主节点。同一缓存契约使用三个真实拓扑，Cluster 覆盖三个主节点并校验全部测试键的 TTL。

### D-2 契约测试：按 trait 写一次、按后端工厂实例化

每个 trait 一个 `tests/contract/<adapter>.rs` 测试体，函数签名 `async fn run_<adapter>_contract(factory: impl AdapterFactory)`，由 `rstest` `#[case]` 为每个已编译后端各实例化一次；外部依赖（MinIO、Redis 三模式、NATS、Typesense、Meilisearch、ClickHouse）用 f2 的 `test-env.sh run --` 随机端口容器。复用上游 `storage_parity_contract_test` 的模式。备选"每后端各写一套测试"正是上游漂移的来源，放弃。

预签名契约直接请求返回的 URL，并比对对象、分片和合并结果。直连 S3 由对象存储校验。配置公开来源和独立签名密钥后，本地与代理 S3 通过 `api` / `all` 进程的 `/api/v1/storage/transfer` 传输。应用签名绑定 HTTP 方法、文件桶、对象键、分片会话、有效期和签发来源。代理 S3 的存储流量仍由 mp-server 发起。

### D-3 分片上传会话按用途参数化

`UploadSessionService` 通过 `StorageBackend` 管理对象，通过 `upload_session` 仓储管理会话。用途（`package` / `user_file` / `sticker` / `export`）决定上限与对象键模板。业务侧（MVP1 包上传、MVP3 `open.files.*`）在完成回调内写 `files` 行和事件。已完成会话重放首次结果。`upload_session_reaper` 复用 f2 的 worker 框架。

仓储使用现有 `mp_file.upload_session`，与其他 PostgreSQL 仓储放在 `mp-server` 的 Diesel 实现中。创建、读取与终态迁移接收显式租户，通过 `TenantTx` 设置事务内租户并在 SQL 中绑定租户字段。终态迁移以单条 SQL 从 `open` 原子更新，便于上层处理重试和竞争。分片与内容校验由存储服务完成。

创建服务接收调用方按用途和已授权套餐确定的字节上限。包同时受 100,000,000 字节硬上限约束。校验分片尺寸和对象键作用域后初始化存储、签发每片 PUT 链接，再持久化包含桶和对象键的开放会话。签名或入库失败时尝试中止此次底层上传。客户端连接中断后，已经启动的创建操作仍可完成持久化或执行清理。

完成先在租户事务中写入核对后的分片回执，并预留目的对象。分片编号使用 `parts_done`，回执和首次响应使用 `meta` 的保留键。存储合并开始前提交回执，以便数据库回滚后合法重试识别同一对象。完成和取消锁住同一会话行。最终大小和可选 SHA-256 校验成功后，在同一事务中执行业务回调、落库首次响应并设置 `completed`。取消已有合并回执的开放会话时，会清理该会话预留的对象。

`upload_session_reaper` 以文件 worker 身份跨租户选择最多 1,000 条 `expires_at < cutoff` 的开放会话。逐条重新检查租约、状态和时间，并以跳过锁定行的方式与完成和取消协调。清理复用取消的存储逻辑。成功后提交 `expired`。失败行保留开放状态，当前批次继续处理其他候选，通用 worker 退避后重试。

小程序文件通过 `UploadSessionService::complete_file` 完成。文件大小取自已校验的合并对象，配额上限来自调用方已授权的套餐。`FileQuota::reserve` 按租户和应用初始化计量行并原子更新计数。计量与文件发布在同一保存点中执行。收到 3700 后先回滚保存点，再删除合并对象并提交 `aborted`。清理失败时开放会话保留合并回执，供重试和回收器使用。删除方用同一事务中实际删除的文件大小调用 `FileQuota::release`，计数异常时回滚删除。

### D-4 CDN 签名密钥环与可共享的校验向量

`CdnSigner` 持有 `KeyRing{current, previous: Option<(key, retire_at)>}`，签名只用 `current`，`verify` 两把都试（供测试与边缘函数参考实现）。仓库提交 `docs/contracts/fixtures/cdn-sign-vectors.json`，边缘函数（运维）按同一向量自测。`exp` 向上取整到 60s 边界以提升 CDN 命中（`mp-dist.md` §6）。

### D-5 搜索：上游 trait 增补别名操作

上游 `SearchEngineAdapter` 新增 `swap_alias(alias, target)` 和 `get_alias(alias)`。Typesense 使用原生 collection alias。Meilisearch 为每个别名保存指向当前代的元数据索引，使用 `swapIndexes` 原子发布指针，并保留两代文档索引的物理名。文档 `generation` 字段用于防旧覆盖，重建墓碑存 Redis `mp:search:tomb:{index}:{doc_id}`（24h）。Redis 不可用时重建拒绝启动并告警（墓碑不可靠会导致已删除文档回灌）。

搜索两个 worker 始终使用同一个 `CacheKeyspace`，按运行环境转换 Redis 地址。最大代号按十进制字符串比较，读旧值和带 TTL 写新值在单条 Redis 脚本中完成。已有部署可通过显式设置 `REDIS_KEY_PREFIX=mp:` 保留升级期间的墓碑可见性。

### D-6 过滤构造器包裹上游 `filter_safety`

`FilterBuilder::server(tenant)` 强制首条租户条件，字段为枚举、值正则校验，`build()` 最后再调用上游 `filter_safety::validate`（双重防线）。业务代码无法构造原始过滤字符串（`SearchRequest.filters` 字段改为 `pub(crate)`，只能经构造器设置）。

### D-7 分析实现：先取回、限期重写

按 D4：第 11 周前 2 天尝试从 UakWeb 原仓库取回 `duckdb_impl.rs` / `clickhouse_impl.rs`；取不到或与当前 trait 差异过大则按 `mp-analytics.md` §4、§6、§7 重写。无论来源，以 `analytics_backend_parity_contract_test`（SA-05）作为验收。trait 新增 `write_batch_idempotent` 与五个查询方法；`platform_id` 语义为 `host_app_id`。

### D-8 ClickHouse DDL 单节点 / 集群双模板

生产 DDL 为 `ReplicatedMergeTree ON CLUSTER`；CI 与本地单节点用 `MergeTree` 同列同排序同 TTL。DDL 以模板渲染 `{engine}`、`{on_cluster}`，由 `CLICKHOUSE_CLUSTER` 是否为空决定，二者共享同一份列定义，避免语义漂移。

### D-9 DuckDB 硬约束在启动期执行

`ANALYTICS_BACKEND=duckdb` 且 `MP_ROLE ≠ all` 直接启动失败（`mp-server.md` §4 "必须用单实例 all"）；多实例历史持有者只告警。DuckDB 以 `bundled` feature 编译，CI 缓存其构建产物以控制时长。

### D-10 审计不可变由数据库权限保证

`mp_audit_app` 角色对 `audit_log` 只授 `INSERT, SELECT`（在 f2 的 `roles.sql` 中落实），不加触发器（不改冻结 schema）；CT-20 契约测试断言 UPDATE / DELETE 权限错误。`AuditWriter::write_in` 复用 `TenantTxConn`，从业务事务取得连接和租户，并在追加前校验按类必填字段。脱敏层复用 f2 搬入的 `crates/infra/observability` scrubber 并补充令牌前缀规则。审计复用 f2 任务 11.4 的 `partition_maintainer`，接入 Parquet 和私有归档存储。CT-20 验证当月及未来三个月分区、完整归档、存储断线与导出后的迟到写入。归档回执和分区删除在同一个受限事务中执行。

镜像队列复用 `mp_platform.async_job`。迁移 0026 提供受限入队函数，校验调用事务的租户与已追加的审计行，任务只记录目标和源行坐标。业务角色保留现有异步任务表权限，审计回滚会同时撤销镜像任务。通用 runner 跳过 `audit.mirror`，由审计镜像 worker 消费。

运行时管理器在 PostgreSQL 追加审计并执行阻塞就绪探针。`AUDIT_BACKEND` 默认选择 `db`，`file` 和 `quickwit` 额外启用对应镜像。事务入口与兼容日志入口均根据管理器的配置入队，由独立租约 worker 退避重试。

## Risks / Trade-offs

- [UakWeb 分析实现取不回或不兼容] → 第 11 周第 2 天为取舍点，直接重写；SA-05 契约测试先写（红），两实现都以它为准。
- [DuckDB 捆绑编译显著拉长 CI] → 仅在 `analytics-duckdb` 组合 job 编译；`sccache` 缓存；默认 feature 不含。
- [ClickHouse、Typesense、Meilisearch、NATS 容器同时运行超出 CI 资源] → 契约测试按适配器拆成独立 job，各自起所需容器。
- [Meilisearch 无原生别名，`swapIndexes` 语义差异] → 契约测试包含别名切换期间查询不中断的用例，两引擎同一断言。
- [缓存包装层强制 `mp:` 前缀与 TTL 可能打断上游直接调用 Redis 的代码] → 第 9 周先 grep 全部 `redis::cmd` 直接调用点，迁到包装层；保留编译期 lint（禁止在 `mp-infra` 之外依赖 `redis` crate）。
- [CDN 边缘函数由运维实现，可能与签名算法不一致] → 共享向量文件 + 边缘函数 CI 自测。

## Migration Plan

1. 本 change 不新增表或列；依赖 f2 已建的 `mp_file.upload_session`、`file_quota_usage`、`mp_search.*`、`mp_analytics.*`、`mp_audit.audit_log` 与 `ix_miniapp_name_trgm`。
2. 新增配置键：`REDIS_KEY_PREFIX`（f2 已定义，本 change 实现替换逻辑）、`SEARCH_INDEX_PREFIX`、`SEARCH_INDEXER_BATCH`、`SEARCH_MAX_ATTEMPTS`、`SEARCH_OLD_INDEX_RETENTION_HOURS`、`ANALYTICS_DUCKDB_DIR`、`CLICKHOUSE_URL/USER/PASSWORD/DATABASE/CLUSTER`、`ANALYTICS_FLUSH_BATCH`、`ANALYTICS_OUTBOX_RETENTION_DAYS`、`MANIFEST_CDN_BASE`、`CDN_SIGN_KEY_REF`，写入 `config/default.toml` 与 `ops/deployment.md` 对应样例。
3. 本地 compose 增加 `search`（Typesense）、`analytics`（ClickHouse 28123 / 29009）profile；`im` profile 的 NATS 由 f5 使用，本 change 只在契约测试中启动。
4. 回滚：各适配器默认值（`local` / `basu` / `none` / `none` / `db`）即旧行为；把 `*_BACKEND` 改回默认并重启即可，outbox 数据保留 7 天可重放。

## Open Questions

- ClickHouse 托管还是自建（`01-review-and-readiness.md` §5，运维决定）不影响本 change：DDL 双模板已覆盖两种部署。
- Typesense 与 Meilisearch 的容器版本固定值在第 11 周按上游 `search_integration_test` 当前使用的版本锁定。
