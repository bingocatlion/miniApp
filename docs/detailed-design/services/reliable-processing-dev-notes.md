# 可靠处理研发记录

## 2026-11-04：f2 任务 11.1 完成

### 事务边界

`TenantTx::run` 在一个 PostgreSQL 事务中设置事务级 `ab.tenant_id`，并向闭包传入 `&mut PgConnection`。outbox 写入必须使用这个事务连接，不能另取连接或另开事务，否则业务回滚时会留下孤立投递记录。

设计要求通过 `TenantTxConn` 能力封装限制写入入口，并支持四张平台 outbox 表：搜索、分析、Webhook 和邮件。后续实现还应确保租户 ID 与当前事务租户一致。

### 实现与验证

新增 `TenantTx::run_outbox`，只在 tenant setting 设置后创建 `TenantTxConn`。`OutboxWriter` 四个方法均接收该 capability，不接收 caller-supplied tenant ID；PostgreSQL writer 将搜索、分析、Webhook、邮件意图写入同一事务。

首次测试构建遇到锁定依赖 `aws-runtime` E0282。对照只读上游 Cargo.lock 后，恢复兼容 AWS / Smithy 版本组合，记录见 `BugFixIndex.md` BF-20261104-01。临时 PostgreSQL RED 触发未实现桩；GREEN 后目标契约通过，全量 `cargo test -p mp-server` 通过，clippy `-D warnings` 通过，OpenSpec strict validation 通过。

测试环境由 `scripts/migrate/test-env.sh` 创建并清理专属容器。`cargo test -p mp-server` 中已有慢速启动门测试和一条文档测试标记 ignored，本任务没有修改或放宽它们。

## 2026-11-04：f2 任务 11.2 完成

当前 `search_outbox` 有 `attempts`，但没有持久化的 `next_attempt_at`；`analytics_outbox` 只有 `flushed_at`，没有 `attempts` 或 `next_attempt_at`。仅用进程内退避会在 worker 重启后丢失延迟状态，不能提供可靠、可恢复的重试节奏。

用户确认新增持久化重试字段。迁移 `2026-11-04-000015_0015_outbox_retry_schedule` 为 search 增加 `next_attempt_at`，为 analytics 增加 `attempts` 与 `next_attempt_at`；Webhook 与 mail 已有这些字段。四种 source 使用统一 1s→30s 指数退避，并在每轮刷新 pending gauge。

中继通过 `OutboxSource` / `OutboxSink` 适配四类表，投递成功后确认；失败时写回 attempts 与下次运行时间。确认前崩溃会导致重复投递，因此语义为至少一次。sink 错误日志不输出错误正文，避免凭据或载荷泄露。

PostgreSQL 集成测试覆盖四表映射、重试持久化、暂缓期间不重复投递、成功确认和积压指标。`outbox_relay_test` 3 项、监控端点目标测试、`mp-server` 全量测试均通过；clippy、格式检查、diff 检查和 OpenSpec strict validation 均通过。

## 2026-11-04：f2 任务 11.3 完成

`AsyncJobWriter::enqueue` 只接受 `TenantTxConn`，从事务能力取得租户 ID 并返回生成的 `job_id`。它与业务写入在同一事务中提交或回滚。

`AsyncJobRunner` 持有 worker 租约，使用 fenced worker 事务回收旧主遗留的 `running` 行，并通过 `FOR UPDATE SKIP LOCKED` 认领有界批次。处理器在数据库事务外运行；完成后记录 `done` 与可选 `result_ref`，失败前两次回到 `pending`，第三次置 `failed`。handler 错误正文不写日志。handler 应按 job ID 保证外部副作用幂等。

RED 阶段 PostgreSQL 集成测试在 `todo!()` 桩上运行失败。GREEN 后，`async_job_runner_test` 的完成、三次失败、换主恢复三个场景均通过；`cargo test -p mp-server` 全量通过（330 个库测试、333 个二进制测试及集成套件；仓库既有慢测试与文档测试仍标记 ignored），clippy `-D warnings`、fmt 与 diff 检查通过。

## 2026-11-04：f2 任务 11.4 完成

`PartitionMaintainer` 使用注入式 UTC 时钟规划日/月窗口。daily 分区创建今天至未来第 6 天，保留 8 天；monthly 创建当月及未来 2 个月。`release_event` 依 NFR 永久保留；audit 按 `tenant_plan` 最大保留天数判断，analytics 还要求本月所有记录完成 flush 并超过 7 天，webhook 按 30 天保留。

worker 只通过授予 `mp_platform_worker` 的窄 SECURITY DEFINER routines 创建/删除分区。其它应用角色与 PUBLIC 没有执行权，平台 worker 无直接 DDL 或跨域表读权。审计归档使用可注入 `AuditPartitionArchiver` 和 fenced 分页 reader；稳定 `.parquet` key 由注入 adapter 编码并上传。归档失败不登记回执、不删除分区；成功后登记回执并删除分区，回执作为长期证据保留。

`partition_maintainer_test` 覆盖跨月窗口、数据库日/月分区滚动、worker 权限白名单、归档失败保留、成功分页读取与归档后删除。目标集成测试 3 项、全量 `cargo test -p mp-server`、clippy `-D warnings`、fmt、diff、迁移锁与 OpenSpec strict validation 均通过。当前 `main.rs` 尚未组装 worker 实例；归档 encoder/uploader 由运行环境注入后才可启用生产清理。


## 2026-11-04：f2 任务 11.5 完成

`IdempotencyKeyCleaner` 每次 tick 在一个 fenced `WorkerCtx::tx_blocking` 事务中，按 `expires_at` 顺序使用 `FOR UPDATE SKIP LOCKED` 删除最多 1000 条到期幂等键。满批返回 1000，由公共 worker loop 立即启动下一 tick；每次 tick 独立提交，因此批间释放事务锁。worker 已加入 `main.rs` 可运行清单并每小时轮询。

`db/roles.sql` 仅给 `mp_platform_worker` 增加 `mp_platform.idempotency_key` 的 DELETE 权限；业务 app 继续无 DELETE 权限。其它表的 TTL 由各属主模块注册，不在本平台 worker 越权清理。

PostgreSQL 合约测试先在 `todo!()` 桩处失败，再成功验证 5000 条过期键分 5 批清理，每批返回 1000，未来到期键不受影响。每批的独立事务由每次 tick 各自调用 `tx_blocking` 保证。


## 2026-11-04：f2 任务 12.1 完成

`HttpRateLimiter` 的成功和 429 响应统一使用 `RateLimit-Limit`、`RateLimit-Remaining`、`RateLimit-Reset`；超限仍带 `Retry-After`，并改用标准 `ErrorResponse` 返回 HTTP 429、`code=1005`。新增 `KeyStrategy::{Ip, Tenant, Credential(kind)}`；租户上下文缺失或指定凭据身份未注入时回退到 IP。凭据 key 只接收非敏感稳定标识，不能使用 bearer token 或签名密钥。

`rate_limit_headers_test` 的 RED 阶段因旧 `X-RateLimit-*` 头缺失标准头而失败；GREEN 后覆盖正常请求额度头和 429 错误信封、额度头与 `Retry-After`。后续 12.2–12.5 再接入各 API 面阈值、租户套餐读取、凭据解析与 Redis 故障降级。


## 2026-11-04：f2 任务 12.2 完成

根级 `HttpRateLimiter` 默认使用 `KeyStrategy::Ip` 与 120 次 / 60 秒配置，覆盖公开面及 OAuth authorization-center scope。新增 PG-free Actix surface 合约测试，分别验证两个 scope 同 IP 的第 121 次请求返回 429 / 1005 与 `Retry-After`。

OAuth 429 曾因根级 limiter 先于 OAuth scope 运行而缺少 RFC 6749 body 字段。新增路径识别并补 `error=slow_down` / `error_description`；根因和回归测试记录在 `BugFixIndex.md` BF-20261104-02。

## 2026-11-04：f2 任务 12.3 完成

控制台 scope 的顺序为认证 → 租户解析 → 租户限流。`TenantInfo` 随目录缓存返回 `rate_limit_rpm`；系统操作员自身使用 600 默认值，带 `X-Tenant-Id` 访问目标租户时按目标套餐限额。租户 key 使用 UUID，不能跨租户串额度。根级 IP limiter 对控制台路径放行，否则默认 120/IP 会先于 600 RPM 套餐门槛触发；公开与 OAuth IP 配额不变，回归见 BF-20261104-03。

套餐读取通过 `mp_platform.tenant_rate_limit_rpm(uuid)` SECURITY DEFINER 函数完成。它只返回单个 RPM 值，app role 无 `tenant_plan` 表 SELECT 权限；套餐读复用 `CachedTenantDirectory` 的 30 秒缓存。计划的 RPM 字段直接生效：基础默认 600、标准配置 3000、自定义按表内值执行。

RED：叠加根级 limiter 的 surface 测试在第 121 次得到 429，证明根级 IP 门槛遮蔽租户配额。GREEN：控制台集成验证到第 600 次成功、第 601 次 429，第二租户 2 RPM 独立；PostgreSQL 合约验证 app role 可执行最小函数、基础默认 600、自定义 3000 且不能读取套餐表。

测试阶段第一次检查 `has_table_privilege` 时在 `SET ROLE mp_identity_app` 后解析限定表名，因没有 `mp_saas` schema USAGE 而失败；将权限检查移至拥有者连接、再以 app role 调用限额函数后，合约通过。应用权限保持不变。


## 2026-11-05：f2 任务 12.4 完成

新增 `CredentialRateLimitRule` 默认策略表：清单令牌 60/分钟、清单 IP 1200/分钟、宿主 20000/分钟、搜索宿主 3000/分钟、`launch.check` 每设备 30/分钟、OAuth token 客户端 300/分钟。凭据认证适配器将验证后的非敏感稳定 subject 映射为限流身份；OAuth bearer 继续使用租户套餐限流，不复用 OAuth 客户端凭据额度。不得把 token 或签名密钥用作 key。

RED：契约测试先用 `todo!()` 策略桩运行，清单令牌限额请求触发未实现 panic；GREEN：第 61 次请求返回 429 / 1005，六条默认策略逐一核对，身份映射单测覆盖 manifest、host、OAuth client、device 与 bearer。业务路由在 f3 / MVP3 按路由选策略，本任务只提供策略与认证身份桥接。


## 2026-11-05：f2 任务 12.5 完成

共享限流后端结果显式区分允许、拒绝和不可用。Redis 初始化失败或请求期故障时，自动切换到进程内固定窗口；额度为全局额度除以 `MP_INSTANCE_COUNT` 并向下取整。Redis 恢复后后端自动恢复共享模式。成功与拒绝响应头均显示降级后的有效额度。

RED：三实例、120 次全局额度的 Redis 不可用契约测试在第 41 次仍返回 200。GREEN：启动连接失败和请求期共享后端不可用两种路径，均在 40 次通过后于第 41 次返回 429 / 1005，`RateLimit-Limit` 为 40。


## 2026-11-05：f2 任务 13.1 完成

新增统一的 required / optional 启动依赖策略。已启用审计后端初始化失败会返回启动错误；FileService 存储初始化失败同样停止启动。Redis HTTP 限流后端连接不可用时，记录不含连接详情的告警并保留进程内固定窗口，不阻止启动。显式关闭审计仍区分于已启用后端故障。

RED：`startup_sequence_test` 在 required / optional 桩处运行，三种场景均触发未实现 panic。GREEN：审计和存储失败都返回启动错误；Redis 不可用返回降级分支。Redis 分配额度和第 41 次 1005 由 `redis_rate_limit_fallback_test` 覆盖。

### 2026-11-24 · 13.2 请求日志

请求 ID 在入口生成。访问日志中间件在响应返回后读取已验证的身份和业务码，短路响应的操作名按静态 catalog 匹配。响应码扩展避免解析或缓存响应体。控制台和文件共享 JSON 分类脱敏层。部署通过 `MP_LOG_HMAC_KEY` 向同一环境的实例注入共享密钥。

RED 分别复现访问日志缺失和配置 Debug 输出明文模拟凭据。GREEN 通过 `log_leak_test` 和 `sensitive_logging_contract_test`。GitHub Actions 账单限制待解除，远端验收保留。

### 2026-11-24 · 13.3 请求与 worker 指标

`/metrics` 导出 `mp_http_requests_total`，与访问日志共用信封错误码。路由标签取 Actix 注册模板，未匹配请求归入 `/other`。worker 租约、tick 错误和 outbox 积压沿用各组件采集的实际数据。

RED 缺少 `mp_http_requests_total`。GREEN 指标合同验证四个家族及其实时样本。已有监控端点 4 例和访问日志 1 例均通过。

### 2026-11-24 · 13.4 优雅停机

Actix 自动信号处理关闭，由进程统一处理 SIGINT/SIGTERM。就绪 handler 与停机协调器共享状态，停机信号可打断正在等待的探测。摘流窗口后同时取消所有 worker，30 秒总预算中预留 5 秒清理句柄和租约。最后调用 Actix 的 graceful stop，最多等待 15 秒。

RED 停机协调桩无法撤销就绪。GREEN 使用真实 HTTP 监听和 PG17，验证停机时 readiness 503、三秒在途请求正常完成、租约实际删除。健康检查、租约、worker 调度共 19 例回归通过。

### 2026-11-24 · 14.1 接入示例

`docs/server/README.md` 的 Rust 代码块由 mp-server 库文档直接包含。五个示例通过 `cargo test --doc -p mp-server`。CI 验证与覆盖率仍由 14.1 门禁跟踪。

### 2026-11-24 · 13.5 告警定义与服务指标

规则包含设计表的 21 个告警。Prometheus 测试覆盖快速燃烧率、清单 5xx、PG 副本和 outbox 阈值。RED 阶段复现规则缺失、脱敏计数器缺失、outbox 退避期间缺少年龄、HTTP 延迟和就绪状态缺失，以及 PostgreSQL checkout 直方图缺失。

HTTP 延迟按服务面、注册路由、HTTP 方法聚合。就绪指标使用实际探测结果。outbox 的计数和最早时间从同一条 SQL 读取，用 worker 时钟计算年龄，包括退避期未处理行。连接池指标使用 r2d2 checkout 事件的实测时长。脱敏告警读取共享 scrubber 的实际模式命中计数。

`scripts/ci/check-platform-alert-inputs.mjs` 从规则提取应用指标并核对真实抓取结果。13.5 等待尚未接入的域业务信号和完整的 exporter 验收。

### 2026-11-24 · 13.5 缺失租户上下文告警

两类 RLS 策略在 `WITH CHECK` 发现租户上下文缺失时返回 SQLSTATE `42501`，以固定 hint 和目标 schema 标出原因。数据库连接池只计数该标记，按固定域导出从 0 开始的计数器。读取仍由 `USING` 过滤。SQL 审计在捕获期间转发完成事件，退出时恢复连接上的观察器。

RED 在实际 PG17 拒绝写入后抓取 `/metrics`，发现计数器缺失。GREEN 覆盖 A/B 两类策略、多域、租户错配、正常租户和 worker 写入，以及 SQL 审计前后的计数。使用历史迁移基线在 PG17 验证 core + IM 的角色和策略重复执行，回退重建后 schema 指纹一致。已有环境通过 `mp-migrate up` 重新应用角色和策略。

### 2026-11-24 · 3.5 编译组合与 Scylla CI

编译组合按 OpenSpec 的五组跑 `--all-targets`，保留分析、搜索等独立组合。Scylla CI 按当前 features 从 Cargo metadata 选测试目标。依赖 ab_im 的租户映射在同时启用 IM 与 Scylla 时运行，纯 Scylla 组仍运行表结构和仓储相关合同。目标选择 RED 后通过 3 例，CI 仍待仓库恢复执行。
