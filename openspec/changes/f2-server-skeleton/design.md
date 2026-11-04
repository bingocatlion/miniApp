# Design

## Context

- 动机与范围见 `proposal.md`；行为契约见 `specs/platform/{http-surface,tenant-isolation,schema-migrations,reliable-processing}/spec.md`。
- 权威来源：`_conventions/{api-conventions,error-codes,ids-time-config}.md`、`db/schema.md`、`db/rls-exempt.json`、`api/catalog.md`、`services/mp-server.md`（装配、中间件、TenantTx、worker、健康、关停）、`migration/backend-copy-plan.md`（逐文件处置、改名、`--set core|im`、P0 验收）、`ops/cicd-and-migrations.md` §6（迁移规则）、`testing/strategy.md` §1–§3、§11 P0、`security/authn-authz.md` §3–§5（Casbin 模型与判定顺序）。
- 参考代码（只读）：`agent-code-platform/crates/backend`（`main.rs` 884 行、`middleware/{auth,tenant,casbin,i18n,observability,rate_limit}.rs`、`errors/mod.rs`、`repository/diesel_impl/tenant_tx.rs`、`monitoring/`、`config/mod.rs`、`scripts/run-cargo-test-strict.sh`）、`crates/infra/{migrations,observability}`、`tools/ab-migrate`、`db/{roles.sql,rls.sql}`、`scripts/migrate/{test-env.sh,run-tests.sh}`。
- 现状差异：参考 `rate_limit.rs` 输出 `X-RateLimit-*` 头，契约要求 `RateLimit-*`；参考 `TenantTx` 有 `run_for_app`（IM 专用）无 `run_system`；参考 `rls.sql` 只扫 `ab_*` schema；参考 `TenantContext` 以 `is_system_admin` 判定跨租户，`X-Tenant-Id` 未限定运营面。
- 依赖 f1：workspace 骨架、测试运行器、CI 作业、`mp-contract`（`MethodSpec` / `mount`）、`docs/contracts/error-codes.json`。f3 负责 aud JWT 签发与校验细节、Casbin 策略种子与 `0001b_casbin_domain_uuid`、宿主签名与清单令牌验证器；f4 负责存储 / 缓存 / MQ / 搜索 / 分析 / 审计适配器的契约测试与分析双后端；f5 负责 `im` 运行态。

## Goals / Non-Goals

**Goals:**
- 第 3 周：复制、删减、门控、改名完成，五种编译组合通过，上游非 IM 测试全绿（BE2 主导移植）。
- 第 6 周（G2）：默认 feature 严格模式全绿；RLS 未设租户必拒；`db/migrations` 0000–0014 全量 DDL 在空库 up 且 `mp-migrate check` 通过。
- 第 10 周：可靠处理框架（幂等、租约、outbox、async_job、分区、TTL、限流、停机）有 L1/L2 测试并可被 MVP 直接使用。

**Non-Goals:**
- 业务 handler（MVP1 起）、IM 运行态（f5）、身份底层件与分发访问控制（f3）、适配器新增能力（f4）。
- 具体 worker 的业务处理器（`search_indexer`、`webhook_deliverer` 等）——本 change 只交付框架和 `partition_maintainer`、`ttl_cleaner`、`async_job_runner` 三个平台 worker。
- 生产 Helm / K8s Job（MVP4）；`platform_settings` 热更新与 kill switch（MVP2）。

## Decisions

### 1. 两阶段迁移：先用上游链移植测试，G2 前切到 `db/migrations`
第 2–4 周沿用 `crates/mp-server/migrations`（上游 diesel 链，分 `migrations/` core 与 `migrations-im/`，`mp-migrate up --set core|core,im`，`backend-copy-plan.md` §5），保证 BE2 移植的测试有可用库；第 4–6 周按 `db/schema.md` 写 `db/migrations/0000–0014` 与 `0100+_ab_im_*`，第 6 周把测试夹具与 `DatabaseManager` 切到新集，旧链目录只读保留到 F 结束后删除。
- 理由：proposal 要求 F 内一次建全 DDL，而复制首周就要跑测试；两阶段避免“DDL 未写完测试全红”。
- 备选：第 2 周直接写全量 DDL。否决：DDL 15 个文件 + 角色 / RLS 需 2–3 周，会把 BE2 的移植窗口（第 1–3 周）全部阻塞。

### 2. 条件迁移用两个嵌入集合
`mp-migrations` 用 `embed_migrations!` 分别嵌入 `db/migrations/core` 与 `db/migrations/im`，`#[cfg(feature = "im")]` 决定 `up` 是否合并 im 集；`migrations.lock.json` 记录两组。pending 计算只看已编译进来的集合，因此默认构建不会因 im 迁移未执行而退出码 3。`check` 的 RLS 扫描 schema 列表 = 全部 `mp_*` + 已存在时的 `ab_im` + `public` 中沿用表。

### 3. `rls.sql` 三类策略 + 豁免文件驱动
- 类 A：遍历 `mp_*`、`ab_im`、`public` 中 `tenant_id uuid NOT NULL` 的表与分区父表，建 `p_tenant_isolation`（`USING`/`WITH CHECK` 均为 `tenant_id = nullif(current_setting('ab.tenant_id', true), '')::uuid`，参考 `db/rls.sql`）、`p_worker_all`（`mp_<d>_worker`）、`p_ops_read`（`mp_ops_readonly`）。
- 类 B：父表 EXISTS 策略逐表手写（`schema.md` §12 列出的 `developer_member`、`miniapp_i18n`、`openid_mapping`、`refresh_token`、`scan_report`，以及 `rls-exempt.json` `parent_policy` 的 5 张）。
- 类 C：`exempt` 13 张不建策略。
- `mp-migrate check` 读取 `db/rls-exempt.json`，对“不在 A、B、C 任一类”的表报错。GUC 名保持 `ab.tenant_id`（契约，`backend-copy-plan.md` §7 禁止改名）。
- 备选：`FORCE ROW LEVEL SECURITY`。否决：R10 已裁定不用，迁移属主需回填。

### 4. TenantTx 与 Instrumentation
`TenantTx::run` 沿用参考实现（`set_config('ab.tenant_id', $1, true)`）；新增 `run_system(scope)`：`set_config` 为 system tenant UUID，再 `SET LOCAL ROLE mp_ops_readonly | mp_<d>_worker`。写白名单在两处兜底：服务层 `SystemScope` 只暴露白名单表的写仓储；测试 Instrumentation 对系统事务中的 `INSERT/UPDATE/DELETE` 目标表做白名单断言。`assert_tenant_predicate!` 基于 diesel `Instrumentation` 捕获 SQL，用 `pg_query` 解析 WHERE 子句中对 `tenant_id` 的引用或注释 `/* system */`；在 `cfg(test)` 与 `--features tenant-audit`（staging 可开）下启用，生产关闭。
- 备选：正则匹配 `tenant_id`。否决：误判子查询与列名，`pg_query` 已是 expand-only 检查的依赖。

### 5. 中间件装配按面拆 scope，Casbin 用方法 ID
`surfaces/{console,public,dist,oauth,open,health}.rs` 各自构建 `web::scope` 并按 `services/mp-server.md` §5 的执行顺序 `wrap`（actix 逆序）。Casbin 以 scope 级 `CasbinGuard` 实现，`obj` 取路由注册时由 `mp-contract::mount` 写入请求扩展的方法 ID（不再用 URL 匹配），`dom` 取 `TenantContext.tenant_id` 字符串，平台角色策略域 `*`。`default_service` 统一返回 404 / 1002 信封。（实现说明，任务 5.9：actix 的 scope 级 `wrap` 在路由匹配之前执行，拿不到方法 ID，因此 Casbin 以 handler 装饰器 `surfaces::console::Guarded` 实现——仍是链中最后一环，`obj` 取静态方法 ID，`mount` 同时把 `MountedMethod` 写入请求扩展；system tenant 运营者经 `X-Tenant-Id` 指向租户时 `TenantContext` 切换，Casbin `dom` 仍为 `*`。控制台 scope 内先认证，未带凭据访问面内未挂载路径得到 1102，带有效凭据得到 1002。）（任务 5.10：dist / oauth / open 的凭据也因“按方法不同”且 scope 中间件先于路由匹配，实现为 handler 装饰器 `surfaces::credentials::WithCredential`——先做存在性检查，缺失返回该凭据的码（HostSignature 3401、ManifestToken 3404、OAuthClientAuth 3418、DeviceSession / OAuthBearer 1102），再调用注入的 `CredentialVerifier`；开放 API scope 由 `RequireScope` 装饰器判定（3419）；`/oauth2`、`/.well-known` scope 用 `OAuthErrorFields` 改写错误体加 `error` / `error_description`。）dist / oauth / open 的凭据中间件（HostSignature、ManifestToken、OAuthClientAuth、DeviceSession、OAuthBearer、Scope）本 change 只定义 trait 槽位与测试替身，真实验证器由 f3 / MVP3 注入。

### 6. X-Tenant-Id 与租户状态
`TenantIsolationMiddleware` 改为：仅在 admin scope 内读取 `X-Tenant-Id`，且仅当身份 `tenant_id` 为 system tenant 时生效，其他情况忽略不报错（与参考实现的 `is_system_admin` 兼容）。租户状态读取 `tenants.state`，以 30 秒进程内缓存 + 写入时 Redis 失效广播（Redis 不可用时只靠 TTL）。

### 7. 幂等：唯一键阻塞实现“只执行一次”
幂等中间件在请求进入 handler 前查询 `idempotency_key`：命中且哈希相同 → 直接重放；命中且哈希不同 → 3900。未命中则把 `IdempotencyCtx` 放入扩展，handler 的唯一 `TenantTx::run` 在提交前 `INSERT idempotency_key(…, status_code, response)`。并发同键时第二个事务的 INSERT 在主键上等待第一个提交，随后得到唯一冲突 → 回滚自身业务写入并读取已存记录重放。只在事务提交时保存，故失败响应不被缓存。`request_hash = sha256(method ‖ path ‖ canonical_json(body 去掉 request_id))`；multipart 取除文件外表单字段 + 文件 sha256。公开面匿名请求：`tenant_id` = system tenant，`principal = "anon:" + HMAC(ip)`。
- 备选：先插“进行中”占位行。否决：表中 `status_code`、`response` 为 NOT NULL（schema 权威），且占位行需要额外的超时清理。

### 8. Worker 框架与 async_job 恢复
按 `services/mp-server.md` §8 的五步算法实现 `run_with_lease`；栅栏 SQL 由框架在 `WorkerCtx::tx()` 中自动执行，具体 worker 拿不到裸连接。`async_job_runner` 取得租约（新 `fencing`）时先执行 `UPDATE async_job SET state='pending' WHERE state='running'`——因为租约保证单持有者，任何残留 `running` 都属于旧持有者；单任务执行在短事务中置 `running` 并 `attempts+1`，执行结果在另一短事务写回，均带栅栏。
- 备选：给 `async_job` 加 `locked_by/locked_until`。否决：需要改 schema（ADR），而租约已提供互斥。

### 9. 通用 outbox 中继
`OutboxWriter` trait 只接受 `&mut TenantTxConn`（编译期保证同事务）。中继 worker 泛型于 `OutboxSource`（读取 due rows、确认成功、记录失败）与 `OutboxSink`（投递），四张表映射：`search_outbox`（`processed_at`、`attempts`、`next_attempt_at`）、`analytics_outbox`（`flushed_at`、`attempts`、`next_attempt_at`）、`webhook_delivery`（`state`、`attempts`、`next_attempt_at`）、`mail_queue`（`state`、`attempts`、`next_attempt_at`）。迁移为前两表补齐持久化重试字段，并建 partial due 索引。失败仍保留 pending 状态，`attempts += 1`，按 1s、2s、4s…30s 退避；没有终止次数，保持至少一次投递。每轮刷新 `mp_outbox_pending{domain}`。本 change 只用测试 Sink 验证框架；真实 Sink 由 f4 / MVP 提供。

### 10. 分区维护与审计归档
`partition_maintainer` 每日创建 `access_token` / `device_session` 未来 7 天的分区并删除保留期外分区；每轮为审计、分析、Webhook、发布事件创建当前月加未来 2 个月分区。`release_event` 依 NFR 永久保留。Analytics 分区仅在所有行均已 flush 且超过 7 天后删除；审计分区按所有租户套餐中的最大 `audit_retention_days` 判断到期。

平台 worker 只获准执行 `mp_platform_worker` 上的窄 `SECURITY DEFINER` 接口，不获表所有权或直接 DDL 权限。审计归档接口以稳定对象 key 请求注入式 encoder/uploader；reader 通过 fenced、5000 行上限的 SQL 函数分页读取。归档成功后同一 fenced 事务登记回执并删除分区；归档失败不写回执、不删除分区。对象编码与上传 adapter 由应用组合层注入。

### 11. 限流：一个中间件三个维度
保留 `HttpRateLimiter` 的 Redis / 内存双后端（参考 `middleware/rate_limit.rs`），改头名为 `RateLimit-*`，新增 `KeyStrategy::{Ip, Tenant, Credential(kind)}`；租户阈值从 `tenant_plan.rate_limit_rpm` 读取（随 `TenantContext` 缓存）。凭据维度（清单令牌、宿主、设备、OAuth 客户端）的默认值放配置表，由 f3 / MVP3 在各自路由上选择维度。Redis 不可用时内存窗口阈值 = 全局 / `MP_INSTANCE_COUNT`（新配置键，默认 1）。按 `_conventions/api-conventions.md` §5 取值（与 `nfr/slo-capacity-limits.md` §4 不一致处以 conventions 为准，见 Risks）。

### 12. 错误码与 i18n 单源
`ErrorCode` 枚举手写（便于 match），但由测试与 `docs/contracts/error-codes.json` 逐项比对码、HTTP、`error_key`、`retryable`；`I18n::new` 启动时比对三份 toml key 集合与 `error-codes.json` 的 key，缺失即启动失败。信封字段 `msg → message`，加 `error_key`、`details`、`request_id`（`backend-copy-plan.md` §2.5）。

### 12. Redis 在 F 起为必选部署依赖，但运行期可降级
plan 要求“Redis 从 F 起必选”：CI `test-default` 与部署镜像均启用 `redis-cache` 并提供 Redis 7；但 cargo 默认 feature 仍按 `ids-time-config.md` §4（`redis-cache` 默认关），运行期 Redis 不可用时按 `services/mp-server.md` §9 与 `nfr` §5 降级而非拒绝启动。

## Risks / Trade-offs

- [已由 ADR-0002 解决：分区表主键] `db/schema.md` 中 `access_token`、`device_session` 以 `token_hash` 为主键、`audit_log` / `webhook_delivery` / `release_event` / `analytics_outbox` 以 `id` 为主键或有全局唯一索引（`event_id UNIQUE`、`ux_analytics_dedup`），而 §13 要求按 `created_at` 分区；PostgreSQL 要求分区表的主键 / 唯一约束包含分区键，按原文 DDL 无法建表 → 任务 6.1 先以 ADR 裁定（拟：主键改为 `(token_hash, created_at)` 等复合键，全局唯一性改由去重表或业务校验承担），DDL 任务在 ADR 接受后开始。
- [已由 ADR-0002 解决：RLS 覆盖] `tenants`（无 `tenant_id`）、`mp_identity.host_app_key`（经 `host_app_id`）、`mp_developer.member_invite`（经 `org_id`）既无租户列，又不在 `schema.md` §12 父表策略列表与 `rls-exempt.json` 中，`mp-migrate check` 会失败 → 同一 ADR 补登记（拟：`tenants` 用 `id = current_setting` 策略，另两张入 `parent_policy`）。
- [已由 ADR-0002 解决：沿用表] 保留代码依赖的 `auth_session_outbox`、`admin_logs`、`documents`、`tenant_app_mappings`、旧 `audit_logs` 不在 `schema.md` §0 的 0001 列表中 → 同一 ADR 决定逐表“并入 0001 并登记 RLS”或“改代码改用 mp_ 表后删除”。
- [已修正 nfr：限流默认值] `launch.check` 每设备 30 rpm（conventions）vs 120 rpm（nfr）；分发搜索每宿主 3000 rpm（conventions）vs 300 rpm（nfr）→ 按 README 权威顺序采用 conventions 值，配置可调，并在 ADR 中请求修正 nfr。
- [复制体量大、IM 隐式依赖多] → 严格按 `backend-copy-plan.md` §9 的“预期坑”处理（`bootstrap_im` 提取、`MediaHook`、`im_factory.rs`），编译矩阵每天跑；`nm` 检查默认二进制无 `messaging` 符号。
- [Instrumentation 误报阻塞移植] → 第 5 周起先对新表强制，上游表逐个仓储开启；未开启清单写入 `docs/migration/tenant-predicate-backlog.md` 并在 G2 清零。
- [幂等等待主键锁拉长尾延迟] → 只影响同键并发（客户端重试风暴），事务内持锁时间 = 业务事务时间；监控 `mp_idempotency_replay_total` 与 p99。
- [async_job 恢复依赖单持有者] → 若将来 `async_job_runner` 改为多实例并发，需要 ADR 加 `locked_by` 列；框架禁止同名 worker 无租约运行。

## Migration Plan

1. 第 1–3 周：BE2 盘点并搭测试环境 → BE1 复制、删减、门控、改名 → BE2 移植非 IM 测试至严格模式全绿（上游迁移链）。
2. 第 3–5 周：错误码、信封、i18n、分页、七个面与中间件链；ADR（分区主键 / RLS 覆盖 / 沿用表）在第 4 周内获批。
3. 第 4–6 周：`mp-migrate`、`db/migrations` 全量 DDL、`roles.sql`、`rls.sql`、check、expand-only；切换测试夹具到新集；四层隔离测试；G2。
4. 第 7–10 周：幂等、worker 租约、outbox、async_job、分区、TTL、限流、配置、观测、停机。
5. 回滚：各阶段在 `feature/` 分支合入；数据库只前滚。切换迁移集若失败，测试夹具可回退到上游链（只读保留至 F 结束），不影响已合并的中间件代码。

## Open Questions

- 上游迁移链目录在 F 结束后删除还是归档到 `legacy/`——不影响本 change 的规格与任务，F 退出后的首个 MVP 决定。
