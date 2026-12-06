# BugFixIndex

每个 `fix:` 提交都必须在本表追加一行（`pr-check` 作业校验）。详情写在 `docs/bugfix/BugFix-YYYYMMDD-<slug>.md`，本表只做索引。

| 日期 | 编号 | 标题 | 影响模块 | 根因一句话 | 回归测试 | 详情 |
|---|---|---|---|---|---|---|
| 2026-10-31 | BF-20261031-01 | test-env 迁移不在事务内执行，`SET LOCAL` 失效 | scripts/migrate/test-env.sh | `psql` 逐条自动提交，与 diesel 每迁移一个事务的语义不一致 | `gen-diesel-schema.sh` 全链迁移（core + im） | [详情](docs/bugfix/BugFix-20261031-test-env-migration-transaction.md) |
| 2026-11-02 | BF-20261102-01 | mp-migrations 连接在 `connect_timeout` 下 panic | crates/infra/migrations | diesel-async 默认运行时未启用计时器 | `serving_role_gate_test` | [详情](docs/bugfix/BugFix-20261102-migrations-connect-timeout-panic.md) |
| 2026-11-02 | BF-20261102-02 | 幂等记录写入需要 UPDATE 权限，非 platform 域写入失败 | crates/mp-server/src/idempotency | `ON CONFLICT DO UPDATE` 要求 UPDATE 权限，app 角色只有 SELECT、INSERT；测试以超级用户运行未暴露 | `insert_and_conflict_work_as_the_app_roles` | [详情](docs/bugfix/BugFix-20261102-idempotency-insert-needs-update-privilege.md) |
| 2026-11-02 | BF-20261102-03 | 并行单元测试中 tracing 捕获偶发收不到事件 | crates/mp-server/src/messaging（测试） | callsite interest 缓存进程全局，并行测试先注册 callsite 时本测试的 subscriber 未计入 | `secret_chat_events_stay_low_cardinality`（全量 lib 连续 10 次） | [详情](docs/bugfix/BugFix-20261102-tracing-capture-interest-race.md) |
| 2026-11-02 | BF-20261102-04 | 串行建库断言把并行 worker 计为第二个迁移 | crates/mp-server/tests（夹具契约） | `pg_stat_activity` 未按 `backend_type` 过滤，parallel worker 被计为会话 | `fresh_databases_are_created_and_migrated_one_at_a_time_per_process` | [详情](docs/bugfix/BugFix-20261102-harness-sampler-parallel-workers.md) |
| 2026-11-02 | BF-20261102-05 | Harmony 主机测试：Apple clang ASan 启动卡死；llvm-nm 使 pipefail 脚本失败 | sdk/bindings-harmony/scripts | Apple clang 17 的 ASan 运行时 `get_dyld_hdr` 死循环；`llvm-nm` 遇无符号成员非零退出 | `test-host.sh --asan`（14 + 5 无报告）、`build-ohos.sh` 符号检查 | [详情](docs/bugfix/BugFix-20261102-ohos-host-asan-and-llvm-nm.md) |
| 2026-11-04 | BF-20261104-01 | AWS S3 测试依赖解析组合无法编译 | Cargo.lock / mp-server test targets | 独立升级 AWS SDK 与 Smithy 兼容范围后，event-stream deferred signer 的 `send` 无法推导泛型类型 | `cargo test -p mp-server --lib --no-run --locked` | [详情](docs/bugfix/BugFix-20261104-aws-smithy-lock-compatibility.md) |
| 2026-11-04 | BF-20261104-02 | 根级限流 429 缺少 OAuth RFC 错误字段 | crates/mp-server/src/middleware/rate_limit.rs | 根级 limiter 提前短路，OAuth scope 的错误体转换中间件未执行 | `should_apply_ip_quota_to_oauth_center` | [详情](docs/bugfix/BugFix-20261104-rate-limit-oauth-error-envelope.md) |
| 2026-11-04 | BF-20261104-03 | 根级 IP 配额提前压低控制台租户套餐额度 | crates/mp-server/src/middleware/rate_limit.rs | 根级 120/IP limiter 在身份解析前覆盖全部业务面，导致 600 RPM 租户在第 121 次先被拒绝 | `should_limit_basic_tenant_at_600_rpm_without_affecting_others` | [详情](docs/bugfix/BugFix-20261104-console-tenant-rate-limit.md) |
| 2026-11-05 | BF-20261105-01 | Redis 限流故障时 fail-open 且不拆分实例额度 | crates/mp-server/src/middleware/rate_limit.rs | Redis 请求期错误被当成允许，启动降级也沿用全局额度 | `redis_rate_limit_fallback_test` | [详情](docs/bugfix/BugFix-20261105-rate-limit-redis-fallback.md) |
| 2026-11-05 | BF-20261105-02 | 审计后端初始化失败仍继续启动 | crates/mp-server/src/main.rs | 审计初始化错误被吞成 None，后续请求在无审计能力的实例继续服务 | `startup_sequence_test` | [详情](docs/bugfix/BugFix-20261105-startup-required-dependencies.md) |
| 2026-11-24 | BF-20261124-01 | Scylla 独立构建误选 IM 租户映射合同 | mp-server / Rust CI | 仓储仅在 IM 编译，测试目标只声明 Scylla，CI glob 也未检查 Cargo 要求的 feature | `contract-targets.test.mjs` 与 Scylla adapter 组合编译 | [详情](docs/bugfix/BugFix-20261124-scylla-im-test-feature-gate.md) |
| 2026-11-24 | BF-20261124-02 | 迁移验收忽略错误的已配置发布引用 | scripts/migrate/reversibility.sh / Rust CI | Git 归档失败和未配置发布引用都走跳过分支，使升级验收可能假绿 | 原生 PG17 无效引用退出码 2，历史引用升级后 2095 行指纹一致 | [详情](docs/bugfix/BugFix-20261124-migration-snapshot-ref.md) |
| 2026-11-24 | BF-20261124-03 | 默认测试与覆盖率作业的服务夹具不一致 | Rust CI | 覆盖率作业缺少 PostgreSQL、Redis 和 MinIO，默认作业单独配置 MinIO 入口 | `rust-ci-fixtures.test.mjs`、`diff-coverage.test.mjs` | [详情](docs/bugfix/BugFix-20261124-rust-ci-test-fixtures.md) |
| 2026-11-24 | BF-20261124-04 | 清单访问日志遗漏小程序引用 | mp-server 日志 | catalog 参数为 appId，日志只读取旧路由的 app_id | `manifest_log_hmacs_verified_identity_and_preserves_app_ref_and_trace` | [详情](docs/bugfix/BugFix-20261124-manifest-access-app-ref.md) |
| 2026-11-24 | BF-20261124-05 | 迁移测试夹具固定在初始 15 条核心迁移 | mp-migrations 合同测试 | 可靠处理和限流追加迁移后仍用固定总数，单条待迁移夹具也回退到旧版本 | PG17 核心和 IM 迁移合同，核对锁清单中的完整版本顺序 | [详情](docs/bugfix/BugFix-20261124-migration-contract-inventory.md) |
| 2026-11-24 | BF-20261124-06 | IM 回退夹具误回退较新的核心迁移 | mp-migrations IM 合同测试 | 两组共用版本表，通过最高时间戳挑选回退对象会选到核心 0020 | `should_run_core_then_im_and_keep_core_tables_out_of_ab_im` | [详情](docs/bugfix/BugFix-20261124-im-rollback-selection.md) |
| 2026-11-24 | BF-20261124-07 | 无默认 feature 构建仍引用 worker 指标 | mp-server 监控 | 指标采集调用缺少 worker 模块的 `diesel-backend` 条件 | `cargo check -p mp-server --no-default-features`、`metrics_catalog_test` | [详情](docs/bugfix/BugFix-20261124-worker-metrics-feature-gate.md) |
| 2026-11-24 | BF-20261124-08 | IM 对话仓储慢查询日志测试偶发失败 | mp-server IM 测试 | 夹具的延迟依赖调用线程先于释放连接线程被调度，日志捕获也依赖 tracing 缓存状态 | `postgres_dialog_repository_real_diesel_path_emits_slow_query_log` | [详情](docs/bugfix/BugFix-20261124-dialog-slow-query-fixture.md) |
| 2026-11-24 | BF-20261124-09 | IM 带适配器合同漏测及夹具串扰 | mp-server IM 测试与 Rust CI | Cargo 未声明适配器 feature，HTTP 夹具缺会话仓储，重试 worker 共用其他用例的待处理队列 | `run-im-contracts.mjs native`、目标门控与计数单测 | [详情](docs/bugfix/BugFix-20261124-im-runtime-contract-fixtures.md) |
| 2026-11-24 | BF-20261124-10 | ClickHouse 默认压缩与 Rust 客户端不兼容 | mp-server ClickHouse 分析存储 | 服务端默认使用 ZSTD 压缩块，锁定客户端的响应解码器支持 LZ4 | `analytics_clickhouse_schema_test` | [详情](docs/bugfix/BugFix-20261124-clickhouse-http-compression.md) |
| 2026-11-24 | BF-20261124-11 | 分析 outbox 跨事务重传重复入库 | PostgreSQL 分析 outbox | 原分区唯一索引含 `created_at`，跨事务的同一业务键可以同时存在 | CT-24、0021 迁移合同 | [详情](docs/bugfix/BugFix-20261124-analytics-outbox-dedup.md) |
| 2026-11-24 | BF-20261124-12 | 全 feature 严格 Clippy 暴露适配器告警 | mp-server / Rust CI | CI 原先只对默认 feature 执行 Clippy，多个可选模块的告警未进入门禁 | `cargo clippy --locked -p mp-server --all-features -- -D warnings` | [详情](docs/bugfix/BugFix-20261124-all-features-clippy.md) |
| 2026-11-24 | BF-20261124-13 | DuckDB 静态编译与 SDK 的 SHA-2 锁定冲突 | Cargo.lock / mp-server 分析 | `libduckdb-sys` 1.20000.1 的 `bundled` 要求稳定 `sha2` 0.11，`iroh-base` 精确固定同系列的候选版本 | 双分析 feature 契约、已有 DuckDB 2.0 文件读回 | [详情](docs/bugfix/BugFix-20261124-duckdb-bundled-resolution.md) |
| 2026-11-24 | BF-20261124-14 | 建搜索索引时丢失 facet 和语言设置 | mp-server 搜索适配器 | Typesense 将仅过滤的列标为不可索引，Meilisearch 未提交字段设置任务 | 两引擎原生 L1 建索引与设置读回 | [详情](docs/bugfix/BugFix-20261124-search-schema-adapters.md) |
| 2026-11-24 | BF-20261124-15 | 搜索配置无效时仍初始化服务依赖 | mp-server 启动 | 适配器校验仅处理分析后端，搜索就绪检查固定显示 disabled | `startup_search_backend_test`、`health_ready_test` | [详情](docs/bugfix/BugFix-20261124-search-startup-selection.md) |
| 2026-11-24 | BF-20261124-16 | 搜索投影重放及引擎断线误判 | mp-server 搜索适配器 | Typesense 批写复用 create 语义，Meilisearch 批任务缺少落地确认，读取统一映射为文档缺失 | `search_engine_contract_test` | [详情](docs/bugfix/BugFix-20261124-search-document-batches.md) |
| 2026-11-24 | BF-20261124-17 | Typesense 建索引重放阻塞别名发布 | mp-server 搜索适配器 | 已存在的集合返回 409，旧适配器将其映射成服务端错误 | worker 断线恢复及物理索引已存在契约 | [详情](docs/bugfix/BugFix-20261124-typesense-index-replay.md) |
| 2026-11-25 | BF-20261125-01 | 混合搜索分支未共享租户条件 | mp-server 搜索适配器 | 关键词与向量请求各自携带字符串过滤条件，适配器合并结果前未统一范围 | SA-02、混合查询范围单测 | [详情](docs/bugfix/BugFix-20261125-search-tenant-filter.md) |
| 2026-11-25 | BF-20261125-02 | 日文短查询未选中已索引的日文字段 | mp-server 搜索语言检测 | whatlang 把无假名的“天気”识别为中文，适配器也未使用检测字段 | 双引擎本地化查询契约 | [详情](docs/bugfix/BugFix-20261125-search-japanese-field-selection.md) |
| 2026-11-25 | BF-20261125-03 | Typesense 关键词查询的后续页重复第一页 | mp-server 搜索适配器 | 原生请求将页码固定为 1 | `should_page_distribution_search_on_the_verified_tenant_alias` | [详情](docs/bugfix/BugFix-20261125-typesense-keyword-pagination.md) |
| 2026-11-25 | BF-20261125-04 | 搜索适配器未确认物理索引删除结果 | mp-server 搜索适配器 | Typesense 将集合缺失映射成 500，Meilisearch 在异步删除完成前返回成功 | 双引擎物理索引删除契约 | [详情](docs/bugfix/BugFix-20261125-search-index-deletion-receipt.md) |
| 2026-11-25 | BF-20261125-05 | 重建别名回执丢失后的发布恢复 | mp-server 搜索 worker | 切换响应错误不能证明远端有没有执行切换 | 原生 Typesense 切换和回滚回执丢失契约 | [详情](docs/bugfix/BugFix-20261125-search-alias-uncertain-receipt.md) |
| 2026-11-25 | BF-20261125-06 | 存储选择缺少对应 Cargo feature 时没有在启动阶段被拒绝 | mp-server 配置与启动 | 启动校验只覆盖搜索和分析，存储工厂对缺少 S3 支持的构建有本地降级分支 | `should_fail_startup_when_backend_feature_missing` | [详情](docs/bugfix/BugFix-20261125-storage-startup-feature-gate.md) |
| 2026-11-25 | BF-20261125-07 | 对象存储断开时仍报告 ready | mp-server S3 存储与就绪检查 | 两种 S3 实现用 `is_ok()` 把连接及授权错误合并成对象缺失 | `should_return_503_when_minio_is_unreachable` | [详情](docs/bugfix/BugFix-20261125-minio-readiness-not-found.md) |
| 2026-11-25 | BF-20261125-08 | 审计不可追加时仍报告 ready | mp-server 审计初始化与就绪检查 | 数据库只查读取，文件只查元数据，Quickwit 初始化不检查集群健康 | `audit_readiness_postgres_contract_test`、`health_ready_test` | [详情](docs/bugfix/BugFix-20261125-audit-readiness-append-permission.md) |
| 2026-11-25 | BF-20261125-09 | 新审计分区继承直接读写授权 | PostgreSQL 审计权限 | schema 的表默认授权让运行时新增的审计分区绕开父表的权限和 RLS | `audit_repository_postgres_contract_test` | [详情](docs/bugfix/BugFix-20261125-audit-partition-access.md) |
| 2026-11-25 | BF-20261125-10 | 审计持久化包含凭据明文 | mp-server 审计写入 | 审计写入器直接持久化或序列化详情，没有走日志脱敏规则 | CT-27 哨兵、数据库读回、Quickwit NDJSON 契约 | [详情](docs/bugfix/BugFix-20261125-audit-credential-redaction.md) |
| 2026-11-25 | BF-20261125-11 | 可选审计镜像影响数据库权威写入 | mp-server 审计配置 | 选择镜像会沿用旧禁用开关，或把镜像当成服务的唯一审计后端 | `audit_runtime_postgres_contract_test` | [详情](docs/bugfix/BugFix-20261125-audit-mirror-authority.md) |
| 2026-11-25 | BF-20261125-12 | 审计月归档可能漏行或漏掉迟到追加 | mp-server 审计归档 | 分页只按 ID 且删除前未校验源分区行数 | CT-20 复合键跨页、迟到追加和 MinIO 故障恢复 | [详情](docs/bugfix/BugFix-20261125-audit-archive-completeness.md) |
| 2026-11-25 | BF-20261125-13 | S3 缺失对象返回通用错误 | mp-server 文件存储 | GET 依赖 SDK 的显示文本，HEAD 直接包装错误 | 三后端 `storage_contract_test` 缺失对象与幂等删除用例 | [详情](docs/bugfix/BugFix-20261125-s3-missing-object-error.md) |
| 2026-11-25 | BF-20261125-14 | 范围下载出现下溢或错误的结束位置 | mp-server 文件存储 | 本地先做无符号减法，S3 返回的范围沿用请求边界 | 三后端 `storage_contract_test` 流式读写与范围边界用例 | [详情](docs/bugfix/BugFix-20261125-storage-range-bounds.md) |
| 2026-11-25 | BF-20261125-15 | S3 分片上传结束后返回通用错误 | mp-server 文件存储 | 未转换 SDK 的 NoSuchUpload | 三后端 `storage_contract_test` 分片完成、取消及重试用例 | [详情](docs/bugfix/BugFix-20261125-s3-multipart-lifecycle.md) |
| 2026-11-25 | BF-20261125-16 | 签名存储传输在真实服务返回 404 | mp-server 路由 | 旧 /api/v1 scope 在精确传输入口之前注册 | 真 API 进程签名 PUT/GET 与共享存储契约 | [详情](docs/bugfix/BugFix-20261125-storage-transfer-route-order.md) |
| 2026-11-25 | BF-20261125-17 | Web 前缀校验拒绝 UTF-8 资源名 | mp-server CDN | 对浏览器资源路径沿用了 ASCII 对象键规则 | `should_accept_browser_encoded_web_assets_under_signed_prefix` | [详情](docs/bugfix/BugFix-20261125-cdn-prefix-utf8-assets.md) |
| 2026-11-25 | BF-20261125-18 | 本地后端重启后无法续传分片 | mp-server 文件存储 | 上传状态只存在有 30 分钟 TTL 的进程内缓存，磁盘分片缺少会话归属 | `should_resume_a_multipart_upload_after_reopening_local_storage` | [详情](docs/bugfix/BugFix-20261125-local-multipart-recovery.md) |
| 2026-11-25 | BF-20261125-19 | 分片列表被截断或合并采用过期回执 | mp-server 文件存储 | 两种 S3 模式只读首页，本地合并使用当前分片但未复核 ETag | 两页 S3 协议契约、本地重传契约 | [详情](docs/bugfix/BugFix-20261125-multipart-completion-receipts.md) |
| 2026-11-25 | BF-20261125-20 | 已选 Redis 缓存在就绪接口仍显示禁用 | mp-server 启动与就绪 | 启动只验证 feature，未使用 Redis 连接配置，也未注册探针 | Redis 启动配置与真实进程就绪契约 | [详情](docs/bugfix/BugFix-20261125-redis-readiness-wiring.md) |
| 2026-11-25 | BF-20261125-21 | 搜索墓碑未使用部署配置的 Redis 前缀 | 搜索投递与重建 | 两个 worker 直接将逻辑键发送给 Redis | 双引擎真实搜索投递及重建契约 | [详情](docs/bugfix/BugFix-20261125-search-cache-keyspace.md) |
| 2026-11-25 | BF-20261125-22 | Redis 限流窗口耗尽时回落到进程内限流 | HTTP 与协议网关 | Redis 脚本将有序集合成员误当作时间戳 | `redis_rate_limit_contract_test` | [详情](docs/bugfix/BugFix-20261125-redis-rate-window-score.md) |
| 2026-11-25 | BF-20261125-23 | 平台总线选择后缺少就绪状态 | mp-server 启动与就绪 | 只校验选择与 feature，未将总线接入服务和探针 | NATS 与 Basu 真实进程启动、断连和恢复契约 | [详情](docs/bugfix/BugFix-20261125-mq-readiness-wiring.md) |
| 2026-11-25 | BF-20261125-24 | 总线同组重复投递且统一客户端无法管理主题 | mp-server 消息总线 | Basu 与 Core NATS 将有组订阅当作普通订阅，统一客户端通过固定返回空值的辅助方法查找已有能力 | `mq_contract_test` 的 Basu、Core NATS 和 JetStream 组契约及主题往返 | [详情](docs/bugfix/BugFix-20261125-mq-consumer-groups.md) |
| 2026-11-25 | BF-20261125-25 | JetStream 收到拒绝后没有重投递 | mp-server 消息总线 | 接收句柄只有确认回调，拒绝无法到达 broker | `mq_contract_test` 的 JetStream pull 与 push 重投递检查 | [详情](docs/bugfix/BugFix-20261125-jetstream-negative-ack.md) |
| 2026-11-25 | BF-20261125-26 | Core NATS 断线发送返回成功且失败未导出 | mp-server 消息总线 | SDK 可在重连时接受本地命令，统一入口缺少最终失败计数，抖动可越过退避上限 | `mq_retry_contract_test` 与 jitter 边界单测 | [详情](docs/bugfix/BugFix-20261125-mq-retry-exhaustion.md) |
| 2026-11-25 | BF-20261125-27 | 测试夹具按名字清理时可能误删同名容器 | `scripts/migrate/test-env.sh` | 清理命令没有落实文档约定的所有权标签检查 | 双引擎夹具命令契约验证同名无标签容器被保留和子命令退出码 | [详情](docs/bugfix/BugFix-20261125-search-fixture-cleanup.md) |
| 2026-11-25 | BF-20261125-28 | 精简构建的搜索就绪契约继承了 S3 选择 | `search_engine_contract_test` | 夹具沿用了仓库默认存储，导致缺少 S3 特性时先被存储校验拦截 | 两种真实搜索引擎的就绪契约，含精简构建 | [详情](docs/bugfix/BugFix-20261125-search-contract-readiness.md) |
| 2026-11-25 | BF-20261125-29 | 搜索 worker 启动配置未影响队列或旧索引退役 | 搜索配置、索引投递及重建 | 样例与环境变量缺少映射，批量、阈值与退役时间在运行路径中写死 | `config_load_test`、真实 PG17 索引投递和别名切换契约 | [详情](docs/bugfix/BugFix-20261125-search-worker-settings.md) |
| 2026-11-25 | BF-20261125-30 | 分析 outbox 的批大小与保留期未进入运行时 | 分析配置、flusher 与分区维护 | 装配与 SQL 使用固定值，整月回收允许删除截止边界上的记录 | `config_load_test`、PG17 分析投递与分区契约 | [详情](docs/bugfix/BugFix-20261125-analytics-outbox-policy.md) |
| 2026-11-25 | BF-20261125-31 | Redis 命名空间忽略 TOML 和 APP 覆盖 | Redis 配置、搜索和限流 | 各调用方直接读取进程环境，绕过启动配置层 | `config_load_test`、真实 API 与 Redis 物理键契约 | [详情](docs/bugfix/BugFix-20261125-redis-namespace-configuration.md) |
| 2026-11-25 | BF-20261125-32 | 清单路由使用通用 IP 配额且缺少凭据限流 | mp-server 分发 API | 根级中间件先按通用 IP 窗口计数，正式清单未挂接令牌及宿主窗口 | 真实 API 第 61 次清单请求、双实例 Redis 计数、来源与宿主聚合契约 | [详情](docs/bugfix/BugFix-20261125-manifest-rate-limit-routing.md) |
| 2026-11-25 | BF-20261125-33 | 重放健康用例意外走 Redis 断连分支 | 分发验签测试夹具 | 解构临时夹具时丢弃代理，代理析构关闭监听 | 真实 Redis 并发重放、标记 TTL 与显式断连契约 | [详情](docs/bugfix/BugFix-20261125-host-replay-fixture-lifetime.md) |
| 2026-11-25 | BF-20261125-34 | 连接池并发事件发布了旧指标快照 | PG17 连接池可观测性 | 释放生命周期锁后再发布，三个计数分别更新 | 并发事件单测与真实 PG17 生命周期契约 | [详情](docs/bugfix/BugFix-20261125-db-pool-snapshot-order.md) |
| 2026-11-25 | BF-20261125-35 | wire2 协议测试缺少同源测试夹具 | mp-im-protocol | 迁入 crate 时测试继续读取上游文档目录，夹具未迁入 | wire2 方法、字段与报文向量契约 | [详情](docs/bugfix/BugFix-20261125-wire2-test-fixtures.md) |
| 2026-11-25 | BF-20261125-36 | IM 协议包的历史测试和示例无法完整运行 | mp-im-protocol | crate 名和 manifest 路径仍指向迁移前位置，示例测试调用了被 Tokio 宏包装的入口 | 协议包库、集成和示例测试共 520 项 | [详情](docs/bugfix/BugFix-20261125-im-protocol-test-migration.md) |
| 2026-11-25 | BF-20261125-37 | P2P ICE 配置有效期溢出 | mp-server P2P call | 环境变量接受正整数秒数，转换毫秒及计算时间戳时未检查溢出 | `p2p_call_rpc_suppresses_turn_credentials_and_falls_back_on_expiry_overflow` | [详情](docs/bugfix/BugFix-20261125-p2p-ice-expiry-overflow.md) |
| 2026-11-25 | BF-20261125-38 | IM 新设备号派生偏离 ADR-0001 | mp-server IM 设备登记 | D5 沿用无密钥 SHA-256，ADR-0001 指定使用租户密钥 HMAC | `should_derive_same_device_id_when_same_device_key` 的 HMAC 向量、旧绑定和并发登记 | [详情](docs/bugfix/BugFix-20261125-im-device-tenant-hmac.md) |
| 2026-11-25 | BF-20261125-39 | 并发派生 OpenID 偶发返回唯一冲突 | mp-server 终端用户映射 | 插入只处理用户与目标的组合索引冲突，同一值的并发写入也会触发全局唯一索引 | PG17 并发首次映射及预置标识冲突契约 | [详情](docs/bugfix/BugFix-20261125-subject-mapping-concurrency.md) |
| 2026-11-25 | BF-20261125-40 | 宿主映射用户的历史设备会话缺少宿主关联仍能查询 | mp-auth 设备会话 | 缺少宿主会话引用时按原生设备规则处理 | PG17 历史记录拒绝与签发契约 | [详情](docs/bugfix/BugFix-20261125-device-session-host-link.md) |
| 2026-11-25 | BF-20261125-41 | 宿主验签仓储契约沿用旧角色范围 | mp-auth 设备挑战 | 设备挑战已有受限点查授权，CT-07 仍断言认证角色不能点查 | 受限 PG17 验证认证点查与密钥表直读拒绝 | [详情](docs/bugfix/BugFix-20261125-host-signing-role-contract.md) |
| 2026-11-25 | BF-20261125-42 | 租户恢复后清单仍返回 3301 | mp-dist 清单 | 暂停期间加载的缓存快照覆盖了已恢复的实时租户状态 | 实际清单路由冷读后恢复用例 | [详情](docs/bugfix/BugFix-20261125-manifest-tenant-resume.md) |
| 2026-11-26 | BF-20261126-01 | 对等端记录转换使用客户端时间导致溢出 | IM 对等端注册 | 转换时在客户端时间戳上递增，服务端稍后覆写 | 受限 PG17 对等端 RPC 契约使用极值客户端时间 | [详情](docs/bugfix/BugFix-20261126-p2p-peer-server-timestamp.md) |
| 2026-11-26 | BF-20261126-02 | 对等端请求能选择连接以外的 app | IM 对等端发现 | 方法优先读取客户端指定 app | 方法注册回归覆盖跨 app 列表、查询与注销 | [详情](docs/bugfix/BugFix-20261126-p2p-peer-app-scope.md) |
| 2026-11-26 | BF-20261126-03 | 信令存储的有效期受客户端时间影响 | IM 离线信令 | 使用客户端创建时间和服务端到期时间 | 通话信令 RPC 回归覆盖服务端时间与 60 秒边界 | [详情](docs/bugfix/BugFix-20261126-p2p-call-signal-time.md) |
| 2026-11-26 | BF-20261126-04 | 平台通话 RPC 能指定其他 app | IM 通话信令 | 请求 app 覆盖网关确认的连接 app | 通话 RPC 证明跨 app 请求不写入目标邮箱 | [详情](docs/bugfix/BugFix-20261126-p2p-call-app-scope.md) |
| 2026-11-26 | BF-20261126-05 | 平台邮箱写入使用请求身份 | IM 邮箱 RPC | app 和发送设备未与网关上下文比对 | RPC 验证跨 app 与发送设备不匹配拒绝 | [详情](docs/bugfix/BugFix-20261126-p2p-mailbox-context.md) |
| 2026-11-26 | BF-20261126-06 | 邮箱写入可绕过账号配额 | IM 邮箱仓储 | 配额未进入批量写事务，客户端可低报密文字节 | 受限 PG17 并发写入、内存整批回滚和 RPC 实际字节回归 | [详情](docs/bugfix/BugFix-20261126-p2p-mailbox-quota.md) |
| 2026-11-26 | BF-20261126-07 | 邮箱过期清理缺少后台任务且 RPC 可提前删除 | IM 邮箱清理 | worker 清单缺少清理任务，平台调用可传未来时间 | worker 角色、PG17 跨租户分批清理与 RPC 到期边界回归 | [详情](docs/bugfix/BugFix-20261126-p2p-mailbox-cleanup.md) |
| 2026-11-26 | BF-20261126-08 | P2P 迁移门禁误判证书签发策略标志 | Rust CI | 按 `p2p_` 前缀扫描时将 `p2p_disabled` 识别为存储对象 | 真实迁移树与含同文件建表的门禁夹具 | [详情](docs/bugfix/BugFix-20261126-p2p-migration-policy-flag.md) |
| 2026-11-26 | BF-20261126-09 | 已吊销设备仍能经邮箱 RPC 写入 | IM 邮箱授权 | 写入只核对连接标识，未读取当前设备状态 | 受限 PG17 活跃、并发吊销、吊销后和跨租户写入 | [详情](docs/bugfix/BugFix-20261126-p2p-mailbox-sender-revocation.md) |
| 2026-11-26 | BF-20261126-10 | 吊销设备的旧对等端在到期前仍可发现 | IM 对等端撤销 | 注册校验当前密钥，已存记录缺少吊销清理任务 | 受限 PG17 worker 实际租约与宿主隔离 | [详情](docs/bugfix/BugFix-20261126-p2p-revoked-peer-cleanup.md) |
| 2026-11-26 | BF-20261126-11 | 删除吊销设备对等端时在线客户端收不到事件 | IM 失效推送 | 清理事务没有留下可供在线节点读取的事件 | PG17 事务消息、Wire2 帧与同设备跨 app 回归 | [详情](docs/bugfix/BugFix-20261126-p2p-peer-revocation-delivery.md) |
| 2026-11-26 | BF-20261126-12 | 吊销后旧证书可命中有效状态缓存并注册 | IM 对等端注册 | 初始设备绑定查询接受已吊销密钥 | 受限 PG17 同一证书先成功后吊销，缓存窗口内再注册被拒 | [详情](docs/bugfix/BugFix-20261126-p2p-revoked-cached-proof.md) |
| 2026-11-26 | BF-20261126-13 | P2P 仓储 SQL 缺少显式租户谓词 | IM 对等端和邮箱 | 查询只绑定 app，租户边界由事务范围与 RLS 实施 | 受限 PG17 捕获并审计实际查询 | [详情](docs/bugfix/BugFix-20261126-p2p-tenant-predicates.md) |
| 2026-11-26 | BF-20261126-14 | 受限 IM 登录无法启动通话状态仓储 | IM 通话状态 | 仓储初始化运行 DDL，读写未建立租户事务 | 受限 PG17 仓储 CRUD、SQL 审计及清理边界 | [详情](docs/bugfix/BugFix-20261126-p2p-call-state-schema.md) |
| 2026-11-26 | BF-20261126-15 | 并发邮箱确认重复报告已删除 | IM 邮箱确认 | RPC 先查询再删除，响应使用查询快照 | PG17 行锁同步两条真实确认 RPC | [详情](docs/bugfix/BugFix-20261126-p2p-mailbox-ack-receipts.md) |
| 2026-11-26 | BF-20261126-16 | 多设备邀请遇到邮箱满时只写入部分目标 | IM 离线通话邀请 | 每个目标独立提交邮箱写入 | 同账号配额满、首个目标回滚与成功批次回归 | [详情](docs/bugfix/BugFix-20261126-p2p-call-offer-batch.md) |
| 2026-11-26 | BF-20261126-17 | 正数宿主 app 的过期通话状态缺少默认清理 | IM 通话状态 | IM 节点默认只查看本地和负数 app，平台 worker 未登记任务 | 受限角色通过 PG17 租约删除两个正数 app 的 1,001 条过期记录 | [详情](docs/bugfix/BugFix-20261126-p2p-call-state-expiry.md) |
| 2026-11-26 | BF-20261126-18 | 心跳调度与节点健康检查的时钟不一致 | IM 集群 | 心跳计时器与注册表读不同的时钟，健康检查使用严格大于 | 虚拟时钟断言 30 秒心跳、90 秒可疑及 150 秒接管 | [详情](docs/bugfix/BugFix-20261126-cluster-heartbeat-boundaries.md) |
| 2026-11-26 | BF-20261126-19 | InitConnection 设备资料写入被 RLS 拒绝 | IM 设备资料 | PostgreSQL 仓储未打开租户事务，SQL 依赖隐式 search_path | 受限 PG17、跨租户查询、并发版本回执 | [详情](docs/bugfix/BugFix-20261126-im-device-profile-rls.md) |
| 2026-11-26 | BF-20261126-20 | 信封 v2 三个方法缺少网关目录条目 | IM RPC 目录 | 新方法在注册器手写了策略，构建只读取历史清单 | 820001–820003 的编译目录、认证、写操作标记、501 响应 | [详情](docs/bugfix/BugFix-20261126-im-envelope-gateway-catalog.md) |
| 2026-11-26 | BF-20261126-21 | 同一 Redis 上不同部署串读 IM 节点与分片 | IM 集群 | 集群注册表默认使用全局物理键 `mp:cluster` | 独立进程验证共享、隔离及显式旧前缀 | [详情](docs/bugfix/BugFix-20261126-im-redis-cluster-namespace.md) |
| 2026-11-26 | BF-20261126-22 | IM 集群旧快照覆盖心跳、入群和退群 | IM 集群 | 健康检查和分片分配按快照删除并重建共享节点哈希 | Redis 双连接按指定顺序交错执行并校验节点及分片 | [详情](docs/bugfix/BugFix-20261126-im-redis-cluster-concurrency.md) |
| 2026-11-26 | BF-20261126-23 | SDK 信封同步响应夹具因新增字段编译失败 | Rust SDK、WASM | 测试使用生成类型的完整字面量 | 原生 SDK 同步测试和 WASM 构建 | [详情](docs/bugfix/BugFix-20261126-im-envelope-sdk-response-fixtures.md) |
| 2026-11-26 | BF-20261126-24 | 同连接的差量请求重叠进入存储 | IM 差量同步 | 两条分发路径缺少共享的连接状态 | PG17 持锁验证 409、同设备连接隔离及释放后重试 | [详情](docs/bugfix/BugFix-20261126-im-envelope-difference-overlap.md) |
| 2026-11-26 | BF-20261126-25 | 已有基线的授权再次同步后仍记录旧活跃时间 | IM 同步会话 | 活跃时间只在建立基线时写入 | Noise 与 PG17 验证按授权刷新、每小时写入上限及失败分支 | [详情](docs/bugfix/BugFix-20261126-im-sync-activity.md) |
| 2026-11-26 | BF-20261126-26 | v2 连接在首次同步前收到实时推送 | IM 同步与投递 | 出站推送仅检查角色 | Noise 推送及 PG17 锁交错验证闸门顺序 | [详情](docs/bugfix/BugFix-20261126-im-sync-push-gate.md) |
| 2026-11-26 | BF-20261126-27 | v2 媒体连接在认证时被固定为主连接 | wire2 WebSocket RPC | 绑定提前选定角色，流式分发缺少角色检查 | 实际 WebSocket 验证媒体与主连接首次选择、流拒绝和旧连接兼容 | [详情](docs/bugfix/BugFix-20261126-im-wire2-role-selection.md) |
| 2026-11-26 | BF-20261126-28 | v2 恢复令牌丢失原连接的角色与闸门 | wire2 WebSocket 恢复 | 恢复条目只保存身份和推送帧 | 同节点恢复重建角色和闸门，独立计算新连接已投递位置 | [详情](docs/bugfix/BugFix-20261126-im-wire2-resume-gate.md) |
| 2026-11-26 | BF-20261126-29 | v2 授权在首次同步前没有活跃记录 | IM 同步会话 | WebSocket 认证及首次主连接分类缺少同步会话写入 | 受限 PG17 与真实 WebSocket 验证补齐会话、媒体隔离、两个主连接入口和按授权刷新 | [详情](docs/bugfix/BugFix-20261126-im-wire2-auth-activity.md) |
| 2026-11-26 | BF-20261126-30 | 持续在线的 v2 主连接没有定时刷新活跃记录 | IM 同步会话 | 协议服务缺少节点内的在线授权扫描 | 协议启停、Noise 登记、跨租户 502 条授权、每日阈值和停机验证 | [详情](docs/bugfix/BugFix-20261126-im-online-sync-refresh.md) |
| 2026-11-26 | BF-20261126-31 | v2 恢复令牌在另一协议节点不可用 | Wire2 跨节点恢复 | 断开状态只保存在签发节点内存 | 双节点 WebSocket、单次兑换、推送重放、设备绑定及受限 PG17 | [详情](docs/bugfix/BugFix-20261126-im-cross-node-resume.md) |
| 2026-11-26 | BF-20261126-32 | v2 首次同步漏掉 DeviceReady 持久任务 | IM 同步会话 | 基线写入缺少同事务的任务入队 | PG17 写入失败回滚、同授权并发重试和 Wire2 响应后释放 | [详情](docs/bugfix/BugFix-20261126-im-device-ready-transaction.md) |
| 2026-11-26 | BF-20261126-33 | 已释放的 DeviceReady 无生产消费者 | IM 首次同步与平台 worker | 启动列表缺少此任务类型的领取器及钩子路由 | PG17 真实租约、同授权重试幂等、另一授权独立及其他任务隔离 | [详情](docs/bugfix/BugFix-20261126-im-device-ready-worker.md) |
| 2026-11-26 | BF-20261126-34 | 首次同步前的明文私聊无法读取 | IM 历史与宿主授权 | 私聊缺少双方限定的查询，原宿主授权依赖受限角色无权读取的租户列表 | 真实明文发送、`ab_im_app` 历史读取、租户和对端隔离及分页 | [详情](docs/bugfix/BugFix-20261126-im-private-history.md) |
| 2026-11-26 | BF-20261126-35 | 实时推送桥漏用宿主范围 | IM WebSocket 投递 | 账号广播和指定设备投递使用了未按宿主筛选的协议入口 | 同账号同设备的多宿主 Noise 连接、指定设备及旧默认宿主、Wire2 消息 ID | [详情](docs/bugfix/BugFix-20261126-im-websocket-push-app-scope.md) |
| 2026-11-26 | BF-20261126-36 | 受限角色的会话列表看不到已发送私聊 | IM 会话快照与消息读取 | 会话和顶部消息查询在未设置租户的连接上执行，旧消息回退沿用默认宿主 | 非默认宿主的受限角色发送、列表顶部消息、指定文件夹和无快照的旧数据 | [详情](docs/bugfix/BugFix-20261126-im-dialog-list-tenant-scope.md) |
| 2026-11-26 | BF-20261126-37 | 差量提交后迟到的明文欢迎推送触发重复补拉 | SDK 消息同步 | 检查包序列前没有过滤已覆盖的消息，零序列容器沿用普通序列检查 | SQLite 验证请求携带已存 SEQ、迟到重放、混合包和单独推进 SEQ | [详情](docs/bugfix/BugFix-20261126-sdk-welcome-pts-replay.md) |
| 2026-11-26 | BF-20261126-38 | SDK 无法读取超过 32 位的账号同步位置 | SDK 更新存储与恢复 | SQLite 读取和 SDK 恢复模型使用 i32，直接扩大 bincode 字段会破坏旧缓存读取 | 原生 SQLite 重启、redb 旧记录升级、WASM SQLite 快照迁移 | [详情](docs/bugfix/BugFix-20261126-sdk-account-sync-width.md) |
| 2026-11-26 | BF-20261126-39 | 游标写入失败后差量消息已入库 | SDK 差量同步 | 消息、会话和账号游标分开提交 | 原生与 WASM SQLite 故障注入，验证回滚、重开和同页重试 | [详情](docs/bugfix/BugFix-20261126-sdk-difference-atomic-commit.md) |
| 2026-11-26 | BF-20261126-40 | redb 差量读取会话失败后残留新消息 | SDK 差量同步 | 默认存储的各操作使用独立事务 | 真实 redb 损坏会话读失败、回滚、同页重试及重开 | [详情](docs/bugfix/BugFix-20261126-sdk-redb-difference-atomic-commit.md) |
| 2026-11-26 | BF-20261126-41 | 实时推送写游标失败后仍留下消息 | SDK 推送应用 | 推送消息与游标分开保存，且先发出通知 | SQLite、redb、WASM SQLite 的故障回滚与重试 | [详情](docs/bugfix/BugFix-20261126-sdk-live-update-atomic-commit.md) |
| 2026-11-26 | BF-20261126-42 | 在途差量响应覆盖已提交的推送游标 | SDK 差量与实时推送 | 差量按发出时的游标查询，提交时没有检查同一账号的新位置 | 暂停测试 RPC 并用 SQLite 验证晚到数据页、TooLong 和新位置重试 | [详情](docs/bugfix/BugFix-20261126-sdk-late-difference-cursor.md) |
| 2026-11-26 | BF-20261126-43 | SDK 协商 v2 后仍发送旧差量游标 | SDK Wire2 同步 | 同步管理器没有读取已认证连接的能力，响应只读取旧字段 | 本地 WebSocket Noise 握手、完整 `from_state`、原子提交及拒绝页回归 | [详情](docs/bugfix/BugFix-20261126-sdk-wire2-envelope-cursor.md) |
| 2026-11-26 | BF-20261126-44 | Wire2 账号同步误用同宿主另一设备的游标 | SDK Wire2 同步和存储 | v2 游标曾复用应用级记录，重连时缺少账号和设备范围 | 双设备 Noise 握手、重开恢复、428 重试、SQLite 整页回滚、redb 和 WASM 快照 | [详情](docs/bugfix/BugFix-20261126-sdk-wire2-device-cursor.md) |
| 2026-11-26 | BF-20261126-45 | Wire2 唤醒未触发 SDK 账号补拉 | SDK Wire2 接收与差量 | 协议唤醒缺少 SDK 订阅，差量在途时抑制了后续唤醒 | 真实 WebSocket Noise 加密唤醒和 SQLite、暂停 RPC 后从提交游标续拉 | [详情](docs/bugfix/BugFix-20261126-sdk-wire2-wakeup-catch-up.md) |
| 2026-11-26 | BF-20261126-46 | SDK 接收 Wire2 v2 私聊 PUSH 后未写入本地消息 | SDK Wire2 PUSH 和 SQLite | 账号信封进入旧消息分发，缺少 64 位应用器及设备游标事务 | 真实 Noise 收包、超过 2^53 的编号、游标故障回滚及补拉 | [详情](docs/bugfix/BugFix-20261126-sdk-wire2-plain-push.md) |
| 2026-11-26 | BF-20261126-47 | Wire2 v2 明文私聊批量发送返回 501 | IM 网关、发送与 PTS | 网关目录有方法号，服务端缺少持久事务处理器 | Noise、受限 PG17、批次回放、宿主隔离、双方 PTS 及故障回滚 | [详情](docs/bugfix/BugFix-20261126-im-v2-plain-dm-send.md) |
| 2026-11-26 | BF-20261126-48 | SDK 拒绝含 v2 文本私聊信封的差量页 | SDK Wire2 补拉 | 普通差量校验只接受 `new_messages` 投影 | Noise、SQLite、64 位信封位置、混合分片、重放及回滚 | [详情](docs/bugfix/BugFix-20261126-sdk-wire2-canonical-difference.md) |
| 2026-11-26 | BF-20261126-49 | 受限 IM 角色无法保存设备在线状态 | Wire2 连接和设备资料 | 登录路径运行建表语句，旧账号查询也缺少宿主租户上下文 | 真实 Noise、受限 PG17、宿主账号上线与重连 | [详情](docs/bugfix/BugFix-20261126-im-device-presence-rls.md) |
| 2026-11-26 | BF-20261126-50 | 生产 Wire2 握手缺少宿主 v2 能力投放 | IM 网关和会话认证 | 默认协商未读取宿主配置，凭据验证缺少协商应用绑定 | Noise、PG17、新旧客户端及会话恢复 | [详情](docs/bugfix/BugFix-20261126-wire2-envelope-host-rollout.md) |
| 2026-11-26 | BF-20261126-51 | SDK 拒绝带合并 SEQ 条目的 v2 差量 | SDK Wire2 同步和存储 | 差量校验要求 SEQ 原地不动，缺少本地状态条目写入 | Noise、SQLite、redb、WASM 快照升级及回滚 | [详情](docs/bugfix/BugFix-20261126-sdk-envelope-seq-difference.md) |
| 2026-11-26 | BF-20261126-52 | Wire2 状态推送未入库且能投递到旧连接 | SDK Wire2 和网关推送 | 双端分流条件只识别 `UpdateMessage` | Noise 新旧连接、连续与缺口 SEQ、混合包回滚 | [详情](docs/bugfix/BugFix-20261126-sdk-wire2-state-push.md) |
| 2026-11-26 | BF-20261126-53 | Wire2 规范私聊置顶缺少 SEQ | IM 私聊与状态队列 | 置顶只写旧对话仓储 | PG17 事务回滚、Wire2 实时推送与差量恢复 | [详情](docs/bugfix/BugFix-20261126-im-envelope-dialog-pin.md) |
| 2026-11-26 | BF-20261126-54 | 已提交 Wire2 置顶未显示在会话列表 | SDK 会话与状态投影 | 分页和回调只使用旧会话字段 | Noise、SQLite 与 redb 验证置顶排序、范围隔离、差量取消和回调 | [详情](docs/bugfix/BugFix-20261126-sdk-wire2-dialog-pin-view.md) |
| 2026-11-26 | BF-20261126-55 | Wire2 重排成功后规范私聊顺序仍为空 | IM 批量置顶和状态队列 | 重排处理器只更新旧对话表 | PG17 交换与回滚、Wire2 实时和差量列表 | [详情](docs/bugfix/BugFix-20261126-im-envelope-reorder-pins.md) |
| 2026-11-26 | BF-20261126-56 | SDK 拦截 Wire2 清空全部置顶 | Rust 与 WASM SDK 重排入口 | 封装一律拒绝空顺序 | SDK 请求契约和 PG17 实际清空置顶 | [详情](docs/bugfix/BugFix-20261126-sdk-wire2-clear-pins.md) |
| 2026-11-26 | BF-20261126-57 | Wire2 新设备会话列表缺少已有规范私聊 | IM 会话快照 | `getDialogs` 只读旧会话表 | PG17、真实新设备、同毫秒分页及 64 位顶层消息 | [详情](docs/bugfix/BugFix-20261126-im-envelope-dialog-snapshot.md) |
| 2026-11-26 | BF-20261126-58 | Wire2 指定私聊刷新没有规范会话 | IM 会话快照 | `getPeerDialogs` 只返回旧投影 | PG17、真实 Wire2、指定对端、重复项、请求上限与旧欢迎消息 | [详情](docs/bugfix/BugFix-20261126-im-envelope-peer-dialogs.md) |
| 2026-11-26 | BF-20261126-59 | 启用指标后 Wire2 会话仓储走默认实现 | IM 仓储包装 | 指标包装器缺少 v2 方法转发 | 生产仓储工厂、受限 PG17、置顶 SEQ、重排及会话快照 | [详情](docs/bugfix/BugFix-20261126-im-envelope-peer-dialogs.md) |
| 2026-11-26 | BF-20261126-60 | Wire2 新设备补拉后本地仍缺少已有会话 | SDK 首次同步 | 基线早于客户端读取，既有会话不在差量中 | 真实 Wire2、SQLite 和 redb 重开、并发 PTS 重试及 WASM 快照升级 | [详情](docs/bugfix/BugFix-20261126-sdk-wire2-dialog-bootstrap.md) |
| 2026-11-26 | BF-20261126-61 | Wire2 首屏完成后续页等待下一轮补拉 | SDK 实时阶段 | 缺少独立后台续页驱动 | 真实 Wire2、首屏放行、并行 PUSH、503 重试与断线恢复 | [详情](docs/bugfix/BugFix-20261126-sdk-wire2-dialog-continuation.md) |
| 2026-11-26 | BF-20261126-62 | Wire2 规范私聊历史请求要求旧 peer | IM 历史读取 | 处理器只支持旧消息编号 | 受限 PG17、完整 64 位历史位置、同步闸门及会话成员校验 | [详情](docs/bugfix/BugFix-20261126-im-envelope-history.md) |
| 2026-11-26 | BF-20261126-63 | Wire2 私聊历史无法复用已读区间 | SDK 历史缓存 | 规范历史只提供 RPC 返回，SDK 无已确认覆盖和持久化入口 | 真实 Wire2 翻页、SQLite 与 redb 重开、范围缺口和事务回滚、WASM 版本 5 升级 | [详情](docs/bugfix/BugFix-20261126-sdk-wire2-history-cache.md) |
| 2026-11-26 | BF-20261126-64 | Web SDK 缺少 Wire2 规范历史接口 | WASM IM 绑定 | Web 启动缺少信封能力选项，旧历史入口使用旧消息位置 | Chrome 首次同步、缓存复用、宿主开关及完整 64 位字符串 | [详情](docs/bugfix/BugFix-20261126-wasm-wire2-history.md) |
| 2026-11-26 | BF-20261126-65 | Wire2 临时断线后无法读取已覆盖历史 | IM SDK 与 Web 绑定 | 本地查询依赖在线握手状态，Web 启动缺少 RPC 宿主绑定 | 真实 WebSocket 断线、登出回执、重新认证及 Chrome 读缓存 | [详情](docs/bugfix/BugFix-20261126-sdk-wire2-offline-history.md) |
| 2026-11-26 | BF-20261126-66 | Wire2 位置失效后仍保留旧历史范围 | IM SDK 规范私聊缓存 | 普通差量解析拒绝服务端的重建响应，缺少持久化恢复检查点 | Wire2 PTS 过期与 SEQ 回退、SQLite 和 redb 作用域、WASM 检查点、在途页代次 | [详情](docs/bugfix/BugFix-20261126-sdk-wire2-history-reset.md) |
| 2026-11-26 | BF-20261126-67 | Wire2 临时断线后会话列表为空 | IM SDK 本地会话 | 会话入口按在线协商状态查询，错过仍有效的缓存授权 | 真实 Noise 断线、置顶和高位位置、重建时拒绝、显式关闭 | [详情](docs/bugfix/BugFix-20261126-sdk-wire2-offline-dialogs.md) |
| 2026-11-26 | BF-20261126-68 | Web 多实例会话查询读到另一宿主缓存 | WASM 本地会话 API | 三个入口读取最后配置的全局 SDK API | Chrome 两个宿主、三种查询、未配置与关闭状态 | [详情](docs/bugfix/BugFix-20261126-wasm-dialog-instance-scope.md) |
| 2026-11-26 | BF-20261126-69 | 禁止转发的明文文本阻塞 Wire2 差量 | IM SDK 明文投影 | 文本投影拒绝 `noforwards` | Wire2 差量和实际 PG17 实时投递、64 位 PTS、历史保留标记 | [详情](docs/bugfix/BugFix-20261126-sdk-wire2-protected-text.md) |
| 2026-11-26 | BF-20261126-70 | Wire2 私聊静态位置被拒绝 | IM 信封发送和 SDK 投影 | 明文内容分支只支持文本 | 实际 PG17 和 Noise 在线交付、位置历史、重传和坏坐标校验 | [详情](docs/bugfix/BugFix-20261126-im-envelope-location.md) |
| 2026-11-26 | BF-20261126-71 | Wire2 历史与会话快照缺少回复注解 | IM 私聊快照 | 规范消息表及投影没有回复计数和注解位置 | PG17 迁移升级回滚、旧行默认和真实网关读取 | [详情](docs/bugfix/BugFix-20261126-im-envelope-reply-annotations.md) |
| 2026-11-26 | BF-20261126-72 | Wire2 规范回复使 SDK 拒绝差量 | IM SDK 回复与历史注解 | 明文投影拒绝回复关系，也缺少同批注解合并 | 实际 Noise 差量、历史与回复到达顺序、未缓存原消息时的迟到请求 | [详情](docs/bugfix/BugFix-20261126-sdk-wire2-reply-merge.md) |
| 2026-11-26 | BF-20261126-73 | Wire2 PLAIN 私聊回复被网关拒绝 | IM 规范发送 | 明文预检拒绝非空关系 | 真实 PG17 在线投递、目标补齐、幂等、缺失目标和 PTS 回滚 | [详情](docs/bugfix/BugFix-20261126-im-envelope-reply-send.md) |
| 2026-11-27 | BF-20261127-01 | Wire2 规范发送缺少 Rust 账号入口 | IM SDK 账号调用 | 公开 API 仅覆盖已有发送方法，规范发送需手动编码 | 真实 PG17、公开方法、能力协商、批次边界 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-account-send.md) |
| 2026-11-27 | BF-20261127-02 | Web 规范历史缺少回复计数 | WASM 历史投影 | 绑定未读取已合并的 `reply_count` | Chrome 网络结果、缓存、断线与 TypeScript | [详情](docs/bugfix/BugFix-20261127-wasm-wire2-reply-count.md) |
| 2026-11-27 | BF-20261127-03 | Wire2 已读回执缺少规范会话位置 | IM 协议与网关 | 已读 RPC 只识别旧版对端和消息 ID | 描述符、双向旧版编码兼容、真实网关混合坐标拒绝 | [详情](docs/bugfix/BugFix-20261127-im-envelope-read-history-wire.md) |
| 2026-11-27 | BF-20261127-04 | Wire2 已读回执的账号 PTS 只有 32 位 | IM 协议、网关与 SDK | 收件、已发和 RPC 回执沿用 32 位 PTS | 原字段号编码、64 位边界、旧同步拒绝越界位置 | [详情](docs/bugfix/BugFix-20261127-im-envelope-read-history-pts.md) |
| 2026-11-27 | BF-20261127-05 | Wire2 SDK 拒绝包含已读回执的差量 | IM SDK 同步与会话 | PTS 应用只接受消息，遗漏规范已读更新 | 真实 Noise 实时、差量顺序和游标写入回滚 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-read-receipts.md) |
| 2026-11-27 | BF-20261127-06 | Wire2 规范私聊已读入口未写入双方回执 | IM 网关、仓储与 SDK 接收器 | 规范请求停在 501，SDK 分流只识别消息和状态帧 | 受限 PG17 原子写入、实时与离线恢复、旧连接隔离 | [详情](docs/bugfix/BugFix-20261127-im-wire2-read-transaction.md) |
| 2026-11-27 | BF-20261127-07 | Rust 账号缺少规范私聊已读入口 | IM SDK 账号调用 | 上层需要手工编码已读请求和回执 | 真实 PG17 账号 API、首次同步闸门和非正位置校验 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-read-account.md) |
| 2026-11-27 | BF-20261127-08 | Web 缺少规范私聊已读入口 | WASM 账号 API | Web 仅有旧式群聊和频道已读接口 | Chrome 64 位请求回执、实例隔离与断线、两份 TypeScript 声明 | [详情](docs/bugfix/BugFix-20261127-wasm-wire2-mark-read.md) |
| 2026-11-27 | BF-20261127-09 | Web 会话坐标和分页类型与实际接口不一致 | WASM 会话投影 | 所有 64 位值按 BigInt 输出，分页元数据误走同一路径 | Chrome 高位已读往返、分页继续、两份 TypeScript 入口 | [详情](docs/bugfix/BugFix-20261127-wasm-dialog-positions.md) |
| 2026-11-27 | BF-20261127-10 | Web 会话更新回调缺少精确已读位置 | WASM 回调 | JSON 解析会舍入超出安全整数范围的位置 | Chrome 两条监听路径、双向高位已读、两份 TypeScript 声明 | [详情](docs/bugfix/BugFix-20261127-wasm-dialog-position-events.md) |
| 2026-11-27 | BF-20261127-11 | Wire2 设备 QTS 更新导致整页差量被拒 | SDK 设备收件箱与差量 | 旧应用器要求 QTS 不变，未区分本地应用和服务端确认 | Noise 稀疏与分片、重开、原子回滚、WASM 快照升级 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-inbox-cursors.md) |
| 2026-11-27 | BF-20261127-12 | 完成 Wire2 差量后大批设备条目仍未确认 | SDK 设备收件箱 | 首次差量缺少按已落库覆盖位置发送确认的入口 | Noise 末片与 503、PG17 确认及设备隔离、三种本地存储单调性 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-inbox-ack.md) |
| 2026-11-27 | BF-20261127-13 | Wire2 低流量设备差量一直等待凑满确认批次 | SDK 实时接收循环 | 首轮差量末片只检查条数 | Noise 定时确认与 503 重试，PG17 默认间隔 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-timed-inbox-ack.md) |
| 2026-11-27 | BF-20261127-14 | Wire2 确认超出已投递位置后无法恢复 | SDK 设备收件箱 | 旧确认器直接记录 400 并丢弃待确认批次 | Noise 真实错误编码、确认钳位与同连接停发，PG17 网关门禁 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-inbox-delivery-guard.md) |
| 2026-11-27 | BF-20261127-15 | Wire2 设备更新能进入账号广播且推送后确认缺少投递位置 | 协议推送入口 | QTS 结构未进入按设备的投递校验 | Noise 宿主、旧连接和发送失败隔离，真实网关确认 | [详情](docs/bugfix/BugFix-20261127-wire2-device-inbox-push.md) |
| 2026-11-27 | BF-20261127-16 | SDK 收到连续 Wire2 QTS 推送仍触发差量 | SDK 实时更新 | 接收路由和原子批次只理解 PTS 与 SEQ | Noise 阈值、重复、混合回滚与网关自动确认 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-live-inbox.md) |
| 2026-11-27 | BF-20261127-17 | Wire2 设备 QTS 跳号会回退整轮账号差量 | SDK 实时收件箱 | 设备缺口沿用账号差量入口 | Noise 设备分页、混合消息先落库和 PG17 空洞覆盖 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-live-inbox-gap.md) |
| 2026-11-27 | BF-20261127-18 | 等待期内补齐 Wire2 前置条目后仍发起取件 | SDK 实时收件箱 | 等待器只记录待补最高位置 | Noise 乱序去重、取件取消和缓冲超限，真实网关 64 位回放 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-live-inbox-buffer.md) |
| 2026-11-27 | BF-20261127-19 | Wire2 取件回包前实时 QTS 提前推进 | SDK 实时收件箱 | 取件期间仍走实时 QTS 应用 | Noise 挂起取件、持续应用 PTS、末页后回放和确认 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-inbox-inflight.md) |
| 2026-11-27 | BF-20261127-20 | Wire2 取件 503 后设备缺口停止恢复 | SDK 实时收件箱 | 临时故障处理只记日志 | Noise 两次 503、退避、原位置重试和单次确认 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-inbox-read-retry.md) |
| 2026-11-27 | BF-20261127-21 | Wire2 取件位置超前时缺少权威设备队列头 | Wire2 服务端同步 | 设备仓储将范围错误降为字符串 | PG17 请求与服务端十进制位置、认证设备投递上限 | [详情](docs/bugfix/BugFix-20261127-wire2-inbox-position-ahead.md) |
| 2026-11-27 | BF-20261127-22 | Wire2 账号差量报告 QTS 超前后 SDK 无法续拉 | SDK 设备游标 | 差量只处理 PTS、SEQ 的复位 | Noise 同范围原子复位与回滚、Redb 和 WASM 重开 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-inbox-reset.md) |
| 2026-11-27 | BF-20261127-23 | Wire2 实时取件在设备队列头回退后停止 | SDK 实时收件箱 | 取件缺少对已验证低位的处理 | Noise 取件复位、同包 PTS、原请求边界 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-live-inbox-reset.md) |
| 2026-11-27 | BF-20261127-24 | Wire2 确认修复取件报告 QTS 超前时位置仍停在旧值 | SDK 设备确认 | 确认修复没有复用设备复位事务 | Noise 两种守卫连续返回、保留 PTS 和单次设备复位 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-ack-repair-reset.md) |
| 2026-11-27 | BF-20261127-25 | 应用未收到 Wire2 确认范围错误 | SDK 更新事件 | 确认守卫仅写运行日志 | Noise 验证单次非致命事件以及确认修复 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-ack-delivery-event.md) |
| 2026-11-27 | BF-20261127-26 | Wire2 账号差量第二次收到设备超前后可继续重试 | SDK 同步状态 | 只记录已复位位置，未记录链路停同步 | Noise 验证一次致命事件、原位置保留和第三次请求抑制 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-qts-halt.md) |
| 2026-11-27 | BF-20261127-27 | Wire2 设备重取返回第二次超前时未停止同步 | SDK 设备取件 | 复位后的第二个响应绕开位置守卫 | Noise 验证实时与确认修复两个入口及停后推送丢弃 | [详情](docs/bugfix/BugFix-20261127-sdk-wire2-inbox-retry-halt.md) |
| 2026-11-27 | BF-20261127-28 | IM 节点配置了 Redis 仍默认使用进程内注册表 | IM 集群 | 后端默认值与 F5 D7 不一致 | Redis 7.4 双进程验证默认注册、部署前缀及显式内存模式 | [详情](docs/bugfix/BugFix-20261127-im-default-redis-registry.md) |
| 2026-11-27 | BF-20261127-29 | IM 跨节点的已提交消息无法实时抵达 | IM 推送 | 协议节点的投递桥只接到进程内连接 | Redis 7.4 双节点验证正常事件入口、账号筛选、去重及退订 | [详情](docs/bugfix/BugFix-20261127-im-redis-peer-push.md) |
| 2026-11-27 | BF-20261127-30 | 受限 IM 角色查不到已映射宿主的旧版会话 | IM 会话仓储 | 旧入口未设置事务租户 | PG17 与 Diesel Instrumentation 验证会话读取和写入谓词 | [详情](docs/bugfix/BugFix-20261127-im-dialog-tenant-scope.md) |
| 2026-11-27 | BF-20261127-31 | 受限 IM 角色按协议消息 ID 查询为空 | IM 消息仓储 | 旧入口未设置事务租户 | PG17 合同覆盖 ID、元数据、双向历史与另一租户同 ID | [详情](docs/bugfix/BugFix-20261127-im-message-tenant-scope.md) |
| 2026-11-27 | BF-20261127-32 | 客户端消息对象接受保留加密模式 | IM 协议校验 | `MessageObject` 校验未检查客户端 `encryption_mode` | 协议模式边界与 PG17 明文网关批次拒绝 | [详情](docs/bugfix/BugFix-20261127-im-client-message-encryption-mode.md) |
| 2026-11-27 | BF-20261127-33 | 宿主推送凭据入口缺失及必填字段未校验 | IM 租户控制台 | 写入和删除尚未接线，初始实现仅检查对象形状 | PG17 HTTP、KMS 解封、遮盖日志、事务审计和迁移往返 | [详情](docs/bugfix/BugFix-20261127-im-host-push-credentials.md) |
| 2026-11-27 | BF-20261127-34 | IM 应用角色缺少宿主凭据读取入口 | IM 推送凭据 | 旧通道只加载进程级凭据 | PG17 宿主映射、跨租户、暂停状态和迁移往返 | [详情](docs/bugfix/BugFix-20261127-im-host-push-credential-lookup.md) |
| 2026-11-27 | BF-20261127-35 | 供应商未按宿主凭据版本切换，宿主外推携带旧预览字段 | IM 推送提供者 | 初始化仅从环境读取，旧载荷未按宿主过滤 | PG17 版本切换、载荷、Redis 推送桥和重试回归 | [详情](docs/bugfix/BugFix-20261127-im-host-push-provider-cache.md) |
| 2026-11-27 | BF-20261127-36 | Harmony NEXT 缺少推送提供者及设备令牌类型 | IM Harmony 推送 | 缺少 Push Kit v3 签名与响应映射 | HTTP 回放、可推进时钟、PG17 凭据解封及通道回归 | [详情](docs/bugfix/BugFix-20261127-im-harmony-push-v3.md) |
| 2026-11-27 | BF-20261127-37 | 同账号在线设备抑制离线设备提醒 | IM 单实例推送 | 事件消费者只读取账号级实时投递结果 | 定向、广播两种混合在线场景和既有推送回归 | [详情](docs/bugfix/BugFix-20261127-im-mixed-device-push.md) |
| 2026-11-27 | BF-20261127-38 | 推送凭据拒绝混入通道故障，FCM 404 可能清理有效令牌 | IM 通道反馈和指标 | 缺少独立凭据结果，FCM 只按 HTTP 状态判断令牌 | 三通道 HTTP 回放、首次投递与重试指标合同 | [详情](docs/bugfix/BugFix-20261127-im-push-credential-rejection.md) |
| 2026-11-27 | BF-20261127-39 | 暂时推送失败只在内存重发 | IM 推送重试 | 消费者未将首次故障写入重试队列 | PG17 角色隔离、独立连接、时间边界和终态重放 | [详情](docs/bugfix/BugFix-20261127-im-durable-push-retry.md) |
| 2026-11-27 | BF-20261127-40 | 受限服务登录无法启动推送重试 | IM PostgreSQL 装配 | 初始化运行 DDL，轮询沿用应用角色 | PG17 受限登录、搜索路径、事务角色恢复与撤权 | [详情](docs/bugfix/BugFix-20261127-im-push-retry-worker-role.md) |
| 2026-11-27 | BF-20261127-41 | 宿主凭据拒绝缺少站内信写入 | IM 与通知收件箱 | 缺少宿主范围的收件箱写入函数 | PG17 角色隔离、管理员筛选、版本去重和迁移往返 | [详情](docs/bugfix/BugFix-20261127-im-credential-alert-inbox.md) |
| 2026-11-27 | BF-20261127-42 | 已分类的凭据拒绝未触发站内信 | IM 发送及重试 | 供应商结果与已选凭据范围未传给收件箱 | 真实 PG17 首次投递、换版重试、历史映射和写入撤权 | [详情](docs/bugfix/BugFix-20261127-im-credential-alert-dispatch.md) |
| 2026-11-27 | BF-20261127-43 | 宿主管理员无法读取推送凭据拒绝通知 | 租户控制台站内信 | 收件箱契约路由缺少实现 | 真实 PG17 通知读取、分页、标记已读与租户、账号、控制台面隔离 | [详情](docs/bugfix/BugFix-20261127-im-credential-alert-console.md) |
| 2026-11-27 | BF-20261127-44 | Redis 集群给另一节点的在线设备发送离线外推 | IM 多节点推送 | 离线判断只看到发起节点的投递结果 | 真实 Redis 双节点混合设备与登记节点缺少响应合同 | [详情](docs/bugfix/BugFix-20261127-im-redis-push-presence.md) |
| 2026-11-27 | BF-20261127-45 | 明文 V2 私聊提交后没有离线外推 | IM 推送及原生设备令牌 | V2 更新未进入外推策略，广播缺少已验证的设备范围 | Wire2 和 PG17 首推、加密端点隔离、持久重试与迁移往返 | [详情](docs/bugfix/BugFix-20261127-im-plain-dm-push-route.md) |
| 2026-11-27 | BF-20261127-46 | IM 设备重新在线后仍收到外推重试 | IM 推送重试 | worker 未复用实时在线视图 | Redis 双节点 503 后重连与可推进时钟退避合同 | [详情](docs/bugfix/BugFix-20261127-im-retry-device-presence.md) |
| 2026-11-27 | BF-20261127-47 | NATS 多节点重复投递 IM 消息和离线推送 | IM 集群推送 | NATS 与 Redis 对同一事件重复广播且供应商调用未去重 | NATS 与 Redis 广播、共享组、独立组、重投和缺失在线视图合同 | [详情](docs/bugfix/BugFix-20261127-im-nats-push-delivery.md) |
| 2026-11-27 | BF-20261127-48 | 普通私聊通知无法通过不透明引用打开会话 | IM Wire2 会话和 SDK | 既有查询只能使用协议 peer 坐标 | 受限 PG17 收件人新连接、实际供应商载荷、账号宿主租户隔离及字段号合同 | [详情](docs/bugfix/BugFix-20261127-im-push-dialog-lookup.md) |
| 2026-11-27 | BF-20261127-49 | 同设备登记新令牌后旧绑定仍可推送 | IM 设备令牌仓储 | 仓储按令牌哈希单独更新 | 受限 PG17 原子换绑、并发、版本和回滚合同 | [详情](docs/bugfix/BugFix-20261127-im-device-token-rotation.md) |
| 2026-11-27 | BF-20261127-50 | 设备令牌 RPC 缺少有界授权与受限角色解绑 | IM Wire2 设备令牌 | 占位处理器、刷新会话查询及旧仓储缺少租户事务 | 受限 PG17 真实 Wire2 登记、匿名拒绝、换绑、解绑与吊销合同 | [详情](docs/bugfix/BugFix-20261127-im-device-token-wire-authorization.md) |
| 2026-11-27 | BF-20261127-51 | SDK 标准令牌登记被拒且 Wire2 登出回执丢失 | IM SDK、Wire2 登出 | 客户端要求通道密钥，传输在关闭时跳过缓冲帧，UK 登出回执为空 | 标准通道编码、SDK 账号隔离、关闭缓冲及受限 PG17 的实际 SDK 登出 | [详情](docs/bugfix/BugFix-20261127-im-sdk-push-logout.md) |
| 2026-11-27 | BF-20261127-52 | IM 全适配器合同夹具发生队列串扰和连接错误 | ScyllaDB、NATS 验收 | Scylla 租约共用队列，地址翻译缺少回环映射，双节点夹具依赖未编译后端的隐式回退 | 真实 Scylla 队列租约与同步合同、NATS 双节点及 24 个 IM 合同目标 | [详情](docs/bugfix/BugFix-20261127-im-scylla-contract-fixtures.md) |
| 2026-11-27 | BF-20261127-53 | Scylla Updates 工厂在异步启动时触发嵌套运行时 panic | ScyllaDB Updates | 工厂同步进入临时 Tokio runtime，driver 后台任务也依赖该 runtime 的生命周期 | 真实 Scylla 单线程环境初始化、运行后回读与重新打开 | [详情](docs/bugfix/BugFix-20261127-im-scylla-updates-driver-runtime.md) |
| 2026-11-27 | BF-20261127-54 | Scylla 令牌重新登记后接受旧解绑版本 | ScyllaDB 设备令牌 | 最终解绑删除端点行，重新登记把版本重置为 1 | 真库同令牌重新登记、历史失效事件恢复、旧版本解绑拒绝 | [详情](docs/bugfix/BugFix-20261127-im-scylla-endpoint-retirement-version.md) |
| 2026-11-27 | BF-20261127-55 | Scylla 同设备换令牌时拒绝登记 | ScyllaDB 设备令牌 | 物理分区无法在同一条件批次跨令牌更新 | 真库旧账号清理、并发换绑、重登版本和投递引用合同 | [详情](docs/bugfix/BugFix-20261127-im-scylla-device-token-rotation.md) |
| 2026-11-27 | BF-20261127-56 | Scylla 换绑中断后旧密钥引用阻止退役 | ScyllaDB 设备令牌 | 失效事件缺少旧密钥版本且引用清理缺少版本保护 | 真库槽位恢复、旧索引兼容及新引用保留 | [详情](docs/bugfix/BugFix-20261127-im-scylla-key-reference-repair.md) |
| 2026-11-27 | BF-20261127-57 | Scylla Wire2 设备令牌缺少原生授权装配 | IM Wire2 与 ScyllaDB | 设备会话缺少按租户和应用限定的设备查询 | 真实 WebSocket、Noise XK、双账号换绑和吊销拒绝 | [详情](docs/bugfix/BugFix-20261127-im-scylla-device-token-wire2.md) |
| 2026-11-27 | BF-20261127-58 | 原生宿主无法调用设备令牌登记与退出解绑 | IM SDK 原生绑定 | Rust 内核缺少持续 Wire2 会话的宿主入口 | 真库原生和 Dart 宿主换绑退出、Swift 与 Kotlin 编译 | [详情](docs/bugfix/BugFix-20261127-im-native-host-push-token.md) |
| 2026-11-27 | BF-20261127-59 | 同设备多账号登记被拒，退出依赖旧令牌记录 | IM 设备令牌与原生 SDK | 宿主缺少同设备账号证明，账号本地版本随跨账号换绑过期 | 真库 Wire2 多账号登记、换绑和逐账号退出 | [详情](docs/bugfix/BugFix-20261127-im-multi-account-host-push-token.md) |
| 2026-11-27 | BF-20261127-60 | 并发换绑恢复已退出账号的旧令牌关系 | IM 设备令牌与 Wire2 | 等待仓储写入期间的活跃账号快照过期 | PostgreSQL 槽锁与 ScyllaDB 密钥封装边界的受控并发合同 | [详情](docs/bugfix/BugFix-20261127-im-device-token-owner-recheck.md) |
| 2026-11-27 | BF-20261127-61 | 解绑与撤销授权之间完成换绑，退出回执后仍有关联 | IM 宿主退出 | 解绑后到撤销授权前仍可从活跃集合恢复该账号 | 真实 Wire2 两个监听器及受限 PostgreSQL 授权行锁合同 | [详情](docs/bugfix/BugFix-20261127-im-device-token-post-revocation.md) |
| 2026-11-27 | BF-20261127-62 | 授权撤销后中断导致退出账号留有推送绑定 | IM 会话 outbox | 原派发器直接确认退出事件 | 真库中断恢复、退避重试和重新登录保留 | [详情](docs/bugfix/BugFix-20261127-im-device-token-logout-recovery.md) |
| 2026-11-27 | BF-20261127-63 | 登记进程中断后端点事件确认了旧账号集合 | IM 端点 outbox | 事件派发前缺少对端点当前所有者的复核 | 两种真库的登记恢复、角色边界和共享总线退避 | [详情](docs/bugfix/BugFix-20261127-im-device-token-registration-recovery.md) |
| 2026-11-27 | BF-20261127-64 | Web SDK 缺少设备令牌登记与退出 | IM WASM 绑定 | 浏览器运行时未暴露宿主推送 API | Chrome、真实 Wire2 v2、受限 PostgreSQL 双账号全流程 | [详情](docs/bugfix/BugFix-20261127-im-wasm-push-token-lifecycle.md) |
| 2026-11-27 | BF-20261127-65 | 公开设备令牌 RPC 返回 501，PostgreSQL 网关会话错表 | IM Wire2、原生仓储及 Vault | 正式注册器仍将两个方法交给回退处理器，未限定 schema 的会话 SQL 可能操作重复表 | 两种真库正式网关、原生 SDK 和 Chrome WASM、Vault 故障与身份 outbox 合同 | [详情](docs/bugfix/BugFix-20261127-im-public-device-token-rpcs.md) |
| 2026-11-27 | BF-20261127-66 | IM 首次用户映射和平台资料查询缺失 | IM 平台身份 | 旧设计引用与现有核心迁移不一致的资料表 | PG17 十并发、协议资料实时读取、角色和迁移往返 | [详情](docs/bugfix/BugFix-20261127-im-platform-user-mapping.md) |
| 2026-11-27 | BF-20261127-67 | OAuth 缺少 IM 设备凭据签发路由 | IM 平台授权 | 生成契约已有方法，OAuth 注册器缺少处理器 | 真库 HTTP、Auth 进程、KMS 签名与 0126 迁移往返 | [详情](docs/bugfix/BugFix-20261127-im-device-credential-issuance.md) |
| 2026-11-27 | BF-20261127-68 | Wire2 缺少平台设备凭据识别及授权校验 | IM 平台授权 | 平台 HMAC 设备号和握手静态公钥由不同密钥派生 | Ed25519 签名证明、真实 Noise 握手及 PG17 0127 迁移往返 | [详情](docs/bugfix/BugFix-20261127-im-platform-wire2-device-proof.md) |
| 2026-11-27 | BF-20261127-69 | 租户暂停时 IM 换凭据返回设备令牌吊销 | IM 平台授权 | 平台设备验证器拒绝所有非活跃租户，IM 缺少暂停识别 | 受限 PostgreSQL 五种拒绝、零标识分配及 0128 迁移往返 | [详情](docs/bugfix/BugFix-20261127-im-credential-tenant-suspension.md) |
| 2026-11-27 | BF-20261127-70 | 小程序用户令牌无法换取 IM 凭据 | IM OAuth 和 Wire2 | 签发路由缺少访问令牌与设备会话配对 | 实际 Auth 进程、受限 PG17、证书及 Noise 首连和恢复 | [详情](docs/bugfix/BugFix-20261127-im-oauth-user-credentials.md) |
| 2026-11-28 | BF-20261128-01 | 启用平台认证后旧 Wire2 会话仍可用 | IM 网关授权 | 认证器逐令牌选择旧服务，已过期凭据拒绝后连接仍开放 | 两节点 Noise 切换、过期关闭与存储故障重试 | [详情](docs/bugfix/BugFix-20261128-im-wire2-platform-authority-cutover.md) |
| 2026-11-28 | BF-20261128-02 | IM 网关仍注册旧账号入口 | IM 协议注册 | 旧 handler 仍挂载，待认证检查先返回 1 | RPC 清单、Noise 调用的 12 错误与 PG17 账号零写入 | [详情](docs/bugfix/BugFix-20261128-im-retired-auth-rpcs.md) |
| 2026-11-28 | BF-20261128-03 | 本地 IM Compose profile 缺少 NATS | IM 部署手册 | 已文档化的 profile 没有服务定义 | Compose 实际启动、迁移、重复开通和 Auth HTTP 200 | [详情](docs/bugfix/BugFix-20261128-im-local-compose-profile.md) |
| 2026-11-28 | BF-20261128-04 | 撤销宿主会话后 Wire2 在线连接仍可用 | IM 平台授权 | 在线连接缺少撤销通知和定时复核 | PG17、Redis、真实 Noise 的即时断连和兜底扫描 | [详情](docs/bugfix/BugFix-20261128-im-platform-online-revocation.md) |
| 2026-11-28 | BF-20261128-05 | 受限 IM 进程启动和 WSS 就绪失败 | IM 启动与部署 | 遗留 DDL、Updates 存储初始化状态和 TLS 提供者选择 | PG17 迁移及真实进程启动合同 | [详情](docs/bugfix/BugFix-20261128-im-migrated-gateway-startup.md) |
| 2026-11-28 | BF-20261128-06 | 离线信令可绕过证书复核且 SDK 无法解码 | IM P2P 通话 | 调用路径缺少证书查询，邮箱缺少协议信令封装 | 受限 PG17 双设备证书和 SDK 兼容性合同 | [详情](docs/bugfix/BugFix-20261128-p2p-call-certificates.md) |
| 2026-11-28 | BF-20261128-07 | 在线通话邀请只入邮箱且拒绝缺少通知 | IM P2P 通话 | 通话服务未接入已认证 Wire2 连接 | 两个 OAuth 凭据与真实 Noise 会话验证在线和离线分支 | [详情](docs/bugfix/BugFix-20261128-p2p-call-local-relay.md) |
| 2026-11-28 | BF-20261128-08 | 跨网关在线的设备仍走离线邮箱 | IM P2P 通话 | 通话路由仅查询本节点连接 | 双网关 Redis、OAuth、Noise 合同 | [详情](docs/bugfix/BugFix-20261128-p2p-call-cluster-relay.md) |
| 2026-11-28 | BF-20261128-09 | 离线设备收不到通话拒绝或挂断终态 | IM P2P 通话 | 终态只写状态表并尝试在线推送，SDK 缺少邮箱终态处理 | PG17、真实 Wire2 重连、SDK 入库与确认删除 | [详情](docs/bugfix/BugFix-20261128-p2p-offline-terminal.md) |
| 2026-11-28 | BF-20261128-10 | 设备更换公钥后旧证书继续保留发现记录 | IM P2P 证书 | 清理依据设备行状态，邮箱仅核对设备会话 | 受限 PG17 worker 与同宿主 Wire2 连接 | [详情](docs/bugfix/BugFix-20261128-p2p-certificate-revocation.md) |
| 2026-11-28 | BF-20261128-11 | 默认构建引用 IM 类型导致编译失败 | 宿主服务 feature 门控 | 登出协调器与 IM schema 探针缺少 feature 约束 | 严格 Clippy、默认种子和登出测试 | [详情](docs/bugfix/BugFix-20261128-im-logout-feature-gate.md) |
| 2026-11-28 | BF-20261128-12 | 原生 SDK 遇到网关 WebSocket 心跳时断开 | IM WebSocket | 传输控制帧被当作非法 Wire2 应用帧 | TCP 夹具验证 Pong 回执和后续二进制读取 | [详情](docs/bugfix/BugFix-20261128-im-websocket-keepalive.md) |
| 2026-11-28 | BF-20261128-13 | 原生 SDK 无法连接平台签发的 WSS 地址 | IM WebSocket TLS | TLS feature 仅覆盖 HTTP 客户端 | TLS 首包、真实 WSS 首连和续期 | [详情](docs/bugfix/BugFix-20261128-im-platform-wss.md) |
| 2026-11-28 | BF-20261128-14 | 无默认 feature 构建缺少宿主签名库 | mp-server 宿主签名 | 公共签名模块已共享内核，依赖仍由数据库 feature 激活 | 最小构建及共享签名向量 | [详情](docs/bugfix/BugFix-20261128-host-signature-feature-dependency.md) |
| 2026-11-28 | BF-20261128-15 | 清单令牌轮换暂时失败导致启动中断 | Rust SDK 分发凭据 | 轮换入口直接返回依赖错误，未检查旧令牌的有效期 | 签名 HTTP 的 1003 回退与 3400 拒绝 | [详情](docs/bugfix/BugFix-20261128-manifest-rotation-fallback.md) |
| 2026-11-28 | BF-20261128-16 | 应用 OAuth 轮换后 Wire2 原连接拒绝续期 | IM Wire2、Rust SDK | 重认证把访问令牌记录视为不可更换的通道身份 | 受限 PG17、真实 WSS 同通道更新及跨客户端拒绝 | [详情](docs/bugfix/BugFix-20261128-im-app-wire2-oauth-rotation.md) |
| 2026-11-28 | BF-20261128-17 | 应用 IM 上线后一直停在 Syncing | Rust SDK 应用会话 | 连接创建时缺少同步器和首次差量调度 | WSS 双账号互发、重连五条离线消息和持久化游标 | [详情](docs/bugfix/BugFix-20261128-im-app-difference.md) |
| 2026-11-28 | BF-20261128-18 | Web Wire2 客户端无法在断线期间持久化发送 | IM WASM 绑定 | 发件箱仅支持原生存储，Web 缺少公开入口与 IndexedDB 事务 | Chrome 整页刷新、真实 Wire2 和 PG17 幂等合同 | [详情](docs/bugfix/BugFix-20261128-im-browser-outbox.md) |
| 2026-11-28 | BF-20261128-19 | 原生宿主 ImClient 无法离线提交聊天消息 | Swift、Kotlin、Dart IM 绑定 | 宿主句柄未装配应用发件箱 | 真实 Auth WSS、Dart FFI、PG17 跨句柄恢复三条 | [详情](docs/bugfix/BugFix-20261128-im-native-host-outbox.md) |
| 2026-11-28 | BF-20261128-20 | 应用宿主收不到 IM 连接和同步就绪变化 | Rust SDK 应用会话 | 只有就绪快照和宿主账号订阅，应用票据未观察 Wire2 和差量提交 | WSS 重连补齐、签名 HTTP 独立票据及到期 | [详情](docs/bugfix/BugFix-20261128-im-readiness-events.md) |
| 2026-11-28 | BF-20261128-21 | Wire2 首个会话快照偶发落后一条 PUSH | Rust SDK 会话同步 | 排队中的 PTS 和 SEQ 尚不可见，快照响应先提交 | WAKEUP 真实 WebSocket 回归和 SQLite 重开 | [详情](docs/bugfix/BugFix-20261128-im-dialog-snapshot-race.md) |
| 2026-11-28 | BF-20261128-22 | 平台 Wire2 设备令牌登记返回 3001 | IM 平台授权与端点 | 设备令牌 RPC 只查询旧会话表及初始授权引用 | 真实 WSS 在连接内续期后登记及按设备注销 | [详情](docs/bugfix/BugFix-20261128-im-platform-device-token-authority.md) |
| 2026-11-28 | BF-20261128-23 | 平台应用断线后缺少宿主推送清理入口 | Rust SDK 与 IM 设备令牌 | 应用门面未连接令牌 RPC，退出依赖已有通道 | 真实 WSS 断线退出、双账号隔离和重新签署设备挑战 | [详情](docs/bugfix/BugFix-20261128-im-platform-host-logout.md) |
| 2026-11-28 | BF-20261128-24 | 原生平台 ImClient 退出返回 503 | IM 原生绑定 | 平台 OAuth 连接退出调用传统网关授权服务 | 真实 WSS 原生句柄登记、退出及端点归属检查 | [详情](docs/bugfix/BugFix-20261128-im-native-platform-logout.md) |
| 2026-11-28 | BF-20261128-25 | Dart 无法使用平台凭据打开 IM | Dart 绑定与平台授权 | 手写 C ABI 只接受预签发 Wire2 凭据 | 实际 Dart、真实 WSS、首次及续期签名和设备解绑 | [详情](docs/bugfix/BugFix-20261128-im-dart-platform-constructor.md) |
| 2026-11-28 | BF-20261128-26 | 平台设备端点登记后后台确认失败 | IM 平台授权与端点 outbox | 平台网关后台仍用传统刷新会话核对归属 | 真实 WSS、受限 PG17 活跃确认及宿主撤销后清理 | [详情](docs/bugfix/BugFix-20261128-im-platform-push-recovery-authority.md) |
| 2026-11-28 | BF-20261128-27 | 选择 ScyllaDB 时平台 Wire2 无法取得 PostgreSQL 授权池 | IM 启动与身份存储 | 平台授权误绑定到端点仓储的连接池 | 双后端构建、真实 PG17 查询与单连接池复用 | [详情](docs/bugfix/BugFix-20261128-im-scylla-platform-authority-pool.md) |
| 2026-11-28 | BF-20261128-28 | Dart 平台 IM 入口缺少加密模式参数 | Dart SDK 与平台 IM | 宿主无法在打开会话前显式选择加密模式 | 公开入口返回 9012，实际 Dart 与 WSS 验证 PLAIN | [详情](docs/bugfix/BugFix-20261128-im-dart-platform-encryption.md) |
| 2026-11-28 | BF-20261128-29 | UniFFI 和浏览器 IM 缺少加密模式门禁 | SDK 宿主绑定 | 会话入口未公开模式，普通错误映射也缺少结构化错误码 | Chrome、生成的原生绑定和真实 Wire2 验证 9012 与 PLAIN | [详情](docs/bugfix/BugFix-20261128-im-host-encryption.md) |
| 2026-11-28 | BF-20261128-30 | 首次重试超过退避上限，浏览器握手停滞时无法重试 | IM 传输 | 初始退避直接用于等待，WASM 传输未应用单次连接超时 | 虚拟时钟、回环 WebSocket 503 恢复、Chrome 握手超时和取消 | [详情](docs/bugfix/BugFix-20261128-im-transport-retry.md) |
| 2026-11-28 | BF-20261128-31 | 握手失败后显式断开仍显示失败状态 | IM 传输 | 只有持有底层套接字时才清理公开状态 | 回环传输回退、远端断线恢复及 Chrome 超时后断开 | [详情](docs/bugfix/BugFix-20261128-im-transport-disconnect-state.md) |
| 2026-11-28 | BF-20261128-32 | Wire2 WebSocket 升级失败后报告连接成功 | IM 传输 | Wire2 WSS 入口采用通用传输的 TCP 回退 | 回环 HTTP 503、默认载体真实交付与 Chrome 平台选择 | [详情](docs/bugfix/BugFix-20261128-im-wire2-websocket-bearer.md) |
| 2026-11-28 | BF-20261128-33 | 首次凭据被拒后仍可读取认证会话 | Wire2 SDK | 会话查询只检查 Noise 握手时写入的设备号和会话号 | 真实回环 Noise 首连拒绝、授权及同通道续期 | [详情](docs/bugfix/BugFix-20261128-im-rejected-auth-session.md) |
| 2026-11-28 | BF-20261128-34 | 显式关闭传输后仍返回活动认证会话 | Wire2 SDK | 运行时关闭套接字并取消读循环时未推进协议状态 | 回环 Wire2 三次认证、显式关闭及已缓冲 SESSION | [详情](docs/bugfix/BugFix-20261128-im-device-disconnect-identity.md) |
| 2026-11-28 | BF-20261128-35 | Web SDK 缺少平台设备凭据入口与自动续期接线 | IM WASM | 浏览器入口只接收宿主已取得的 Wire2 授权 | Chrome 签名边界、真实 Auth、WSS 续期与 PG17 恢复快照 | [详情](docs/bugfix/BugFix-20261128-im-wasm-platform-credentials.md) |
| 2026-11-28 | BF-20261128-36 | 网关排空后 Wire2 恢复位置被重置 | Wire2 SDK | 处理 GOAWAY 时先丢弃旧通道，重连无法读取其 PUSH 位置 | 真实 Noise 记录、累计 ACK、GOAWAY 后的 msg3 和恢复令牌轮换 | [详情](docs/bugfix/BugFix-20261128-im-resume-push-position.md) |
| 2026-11-28 | BF-20261128-37 | 同一 AppSession 断线后丢失 Wire2 恢复状态 | Rust SDK、Wire2 | 关闭旧运行时清除令牌，重连续期按新凭据寿命计算 | 真实 WSS 断链、PG17 令牌兑换及临近到期续期 | [详情](docs/bugfix/BugFix-20261128-im-app-wire2-resume.md) |
| 2026-11-28 | BF-20261128-38 | WSS worker 关闭时丢失 Wire2 恢复快照 | IM 网关关闭 | Actix 回调在 worker 运行时退出后调用 `tokio::spawn` | 真实 WSS 强制停止、协议运行时收尾及 PG17 恢复快照 | [详情](docs/bugfix/BugFix-20261128-im-gateway-shutdown-resume.md) |
| 2026-11-28 | BF-20261128-39 | macOS Web 宿主链接缺少 `ring` 符号 | WebAssembly 构建 | Apple `ar` / `ranlib` 生成的归档未保留 WASM 对象 | LLVM 归档及 `wasm-pack` Chrome 合同 | [详情](docs/bugfix/BugFix-20261128-wasm-host-browser.md) |
| 2026-11-28 | BF-20261128-40 | 经符号链接运行桥目录校验时静默退出 | SDK 桥事件生成 | Node 模块 URL 用真实路径，命令行参数保留符号链接 | 两个 CLI 的符号链接回归和生成文件漂移检测 | [详情](docs/bugfix/BugFix-20261128-bridge-fixture-cli-symlink.md) |
| 2026-11-28 | BF-20261128-41 | 桥事件跳过编译 feature 和票据能力检查 | Rust 和 Web 宿主桥 | 主路由只区分 MPUpdate，其他模块一律返回未实现 | 77 个待实现事件、三种 Cargo 组合和真实 Chrome | [详情](docs/bugfix/BugFix-20261128-bridge-event-gates.md) |
| 2026-11-28 | BF-20261128-42 | 启动票据缺少已选中的应用版本 | 宿主桥与分发启动检查 | 服务端只返回入口和策略，SDK 无法按票据查询版本 | PG17 稳定版和候选版、同应用多票据和真实 Chrome | [详情](docs/bugfix/BugFix-20261128-bridge-launch-release.md) |
| 2026-11-28 | BF-20261128-43 | 桥文件请求缺少虚拟路径校验 | Rust 和 Web 宿主桥 | 票据能力校验后直接派发到占位处理器 | 已签名启动合同和实跑 Chrome 的 1103 拒绝 | [详情](docs/bugfix/BugFix-20261128-bridge-virtual-path.md) |
| 2026-11-28 | BF-20261128-44 | Dimina Web 中公共 SDK 握手找不到 appId | Web 宿主与小程序 JS SDK | Web 同步账号接口不提供 appId | Chrome worker 加载公共构建并调用桥 | [详情](docs/bugfix/BugFix-20261128-public-miniapp-web-account-id.md) |
| 2026-11-28 | BF-20261128-45 | 一次桥调用被登记为常驻回调 | 小程序 JS SDK | Dimina 的 extBridge 默认使用常驻模式 | 回调标记、JSON 和结构化克隆、真实 Chrome | [详情](docs/bugfix/BugFix-20261128-bridge-disposable-callbacks.md) |
| 2026-11-28 | BF-20261128-46 | wx 兼容构建重复生成错误类型 | 小程序 JS SDK 构建 | 兼容入口把调用适配器和 MpError 一并内联 | QuickJS 和 Chrome 验证共享握手、类型与字段 | [详情](docs/bugfix/BugFix-20261128-wx-compat-shared-sdk.md) |
| 2026-11-28 | BF-20261128-47 | Web 宿主演示初始化未通过凭据格式校验 | Web 宿主演示 | 临时宿主 ID 误用 Base64URL | Chrome 真实分发、渲染及关闭 | [详情](docs/bugfix/BugFix-20261128-web-demo-host-key.md) |
| 2026-11-28 | BF-20261128-48 | 已授权的启动在分发断开后直接失败 | Rust SDK 与 Web 宿主 | 在线路径未读取持久决策，Web 每次重拉清单 | Rust 重启、时间边界、IndexedDB 与 Chrome 断开分发 | [详情](docs/bugfix/BugFix-20261128-offline-launch-cache.md) |
| 2026-11-28 | BF-20261128-49 | 宿主启动拒绝缺少稳定错误类型与本地化键 | Rust SDK 与 Web 宿主 | 原生只有决策表，Web 抛出通用 Error | 签名启动、桥路由隔离、真实 Chrome 保留或清除清单 | [详情](docs/bugfix/BugFix-20261128-host-launch-refusal.md) |
| 2026-11-28 | BF-20261128-50 | 缓存写入失败时别名下架丢失卸载目标 | Rust SDK 票据表 | 拒绝只从持久缓存返回规范应用 ID | 签名合同模拟写入失败并确认两个活跃票据失效 | [详情](docs/bugfix/BugFix-20261128-launch-alias-revocation.md) |
| 2026-11-28 | BF-20261128-51 | 慢订阅丢失账号转换且没有恢复信号 | Rust `MPUpdate` 订阅 | 最新快照同时覆盖进度和账号转换 | 256 条合同、单次 9015、原回调重建与随机取消 | [详情](docs/bugfix/BugFix-20261128-readiness-subscription-overflow.md) |
| 2026-11-28 | BF-20261128-52 | IM 连接订阅无法收到凭据拒绝 | Rust 与 Web `MPIM` 桥 | 未注册连接监听和资格拒绝事件 | 真实签名 HTTP、同应用双票据隔离和 Dimina worker BR-10 | [详情](docs/bugfix/BugFix-20261128-im-bridge-credential-denial.md) |
| 2026-11-28 | BF-20261128-53 | 小程序无法监听账号与授权变化 | Rust 与 Web `MPAuth` 桥 | 启动票据缺少授权订阅和 scope 变更通知 | 签名绑定、凭据兑换、过期、撤销、换账号队列及真实 Chrome | [详情](docs/bugfix/BugFix-20261128-auth-bridge-changes.md) |
| 2026-11-28 | BF-20261128-54 | 文件上传队列接收超过 50 个未完成任务 | Rust FileManager 与传输队列 | 只限制运行并发，入队缺少未完成配额 | 并发 9017、SQLite 重开、跨应用、写入故障和分片回归 | [详情](docs/bugfix/BugFix-20261128-upload-queue-limit.md) |
| 2026-11-28 | BF-20261128-55 | 满队列里的缓存上传无法续传 | 原生 FileManager | 恢复先占新名额且换了分片会话索引 | 满额重开、缓存校验、旧观察线程隔离和仅补缺失分片 | [详情](docs/bugfix/BugFix-20261128-cached-upload-reuse-slot.md) |
| 2026-11-28 | BF-20261128-56 | Web 上传重开后仍可接收第 51 条 | WASM FileManager | 直接传输任务缺少应用归属和未完成限额 | Chrome IndexedDB 重开、取消释放、重试和跨应用调度 | [详情](docs/bugfix/BugFix-20261128-web-upload-queue-limit.md) |
| 2026-11-28 | BF-20261128-57 | Web 高层上传可绕过满额队列 | WASM 文件资源任务 | 高层资源单独执行且未预留上传名额 | Chrome 混合队列、取消释放、恢复检查及 IndexedDB 回归 | [详情](docs/bugfix/BugFix-20261128-web-resource-upload-queue.md) |
| 2026-11-28 | BF-20261128-58 | 两个 Web 页面同时拿到最后一个上传名额 | WASM IndexedDB 上传队列 | 页面只按自己的内存快照判断额度 | Chrome 双页面、混合入队、跨页重试及 9017 | [详情](docs/bugfix/BugFix-20261128-web-upload-atomic-admission.md) |
| 2026-11-28 | BF-20261128-59 | Web 直接上传中断后会重传完整文件 | WASM 文件队列 | HTTP 上传缺少持久分片会话和 ETag | Chrome 关闭页面、复用会话、仅补未确认分片及完成回执核对 | [详情](docs/bugfix/BugFix-20261128-web-multipart-resume.md) |
| 2026-11-28 | BF-20261128-60 | Web 高层上传重开后丢失缓存源和进度 | WASM 文件资源队列 | 请求只存缓存 ID，主资源和封面没有各自的检查点 | Chrome 缓存文件、原始字节、已有封面及提取封面续传 | [详情](docs/bugfix/BugFix-20261128-web-resource-multipart-resume.md) |
| 2026-11-28 | BF-20261128-61 | Web 分片无法在 S3 URL 过期后续传 | WASM 文件队列 | 直连 S3 配置仍走代理上传 | Chrome 重开、403、过期时间、请求凭据及 ETag 合同 | [详情](docs/bugfix/BugFix-20261128-web-presigned-part-refresh.md) |
| 2026-11-28 | BF-20261128-62 | 原生 Wire2 无法完成文件队列门禁 | Wire2、PostgreSQL 授权策略 | 旧握手夹具未配置设备绑定，策略读路径尝试运行时 DDL | 受限角色读取迁移策略、真实 Wire2 文件 RPC 与 HTTP 队列 | [详情](docs/bugfix/BugFix-20261128-wire2-file-queue-backend.md) |
| 2026-11-28 | BF-20261128-63 | WASM SDK 库测试编译失败 | SDK 存储布局测试 | 原生目录用例编入浏览器测试目标 | Chrome 库测试与原生目录用例复跑 | [详情](docs/bugfix/BugFix-20261128-sdk-wasm-storage-layout-tests.md) |
| 2026-11-28 | BF-20261128-64 | SDK 批次无法写入真实分发服务 | 分发路由、PG17、分析 outbox | 分发路由缺失，受限角色也无法首次初始化租户密钥 | SA-07 签名回执、隔离、重传、事务回滚和限流 | [详情](docs/bugfix/BugFix-20261128-dist-events-ingestion.md) |
| 2026-11-28 | BF-20261128-65 | 本地 ScyllaDB 初始化遗漏版本化 CQL | Compose `scylla-init` | 挂载已迁走的目录，空文件列表返回成功 | Compose 配置、迁移顺序、缺文件和失败退出码 | [详情](docs/bugfix/BugFix-20261128-scylla-compose-migrations.md) |
| 2026-11-28 | BF-20261128-66 | 日志字段表落后于 OAuth 契约 | 契约生成、日志脱敏 | 主契约生成命令没有输出日志字段表 | 同一契约 hash、PKCE 验证器脱敏、账号字段 HMAC | [详情](docs/bugfix/BugFix-20261128-log-fields-catalog-drift.md) |
| 2026-11-29 | BF-20261129-01 | 取消文件配置刷新后连接仍被占用 | 原生 SDK 文件配置 | 同步 HTTP 放进阻塞线程后无法随调用方取消 | 回环连接关闭、配置与错误保留、重定向 | [详情](docs/bugfix/BugFix-20261129-file-config-request-cancellation.md) |
| 2026-11-29 | BF-20261129-02 | 分片取消后仍占连接且解密重试可能返回密文 | 原生 SDK 文件下载 | 同步 HTTP 无法取消，缓存长度同时用作续传偏移及完成判断 | 回环取消、登记偏移、范围校验、同文件并发与解密重试 | [详情](docs/bugfix/BugFix-20261129-async-file-range-resume.md) |
| 2026-11-29 | BF-20261129-03 | 整文件取消后仍占连接并遗留活动记录 | 原生 SDK 文件传输 | 同步传输继续等待，进度包装器依赖手动清理 | 回环取消、上传续传、预签名 PUT 和 ETag 确认 | [详情](docs/bugfix/BugFix-20261129-async-file-http-migration.md) |
| 2026-11-29 | BF-20261129-04 | SQLite 写锁阻塞执行器且传输索引可能遗漏记录 | SDK SQLite 存储与传输队列 | 异步方法内执行阻塞 SQL，索引读改写之间有多个等待点 | 单线程真实写锁、四类并发写入和重开 SQLite | [详情](docs/bugfix/BugFix-20261129-sqlite-async-transfer-index.md) |
| 2026-11-29 | BF-20261129-05 | 原生缓存读取阻塞执行器且删除失败后丢失元数据 | `file_manager::FileManager` | 同步文件操作占用异步线程，清理忽略磁盘错误 | 单线程管道、删除故障、分片续传和清洁目录初始化 | [详情](docs/bugfix/BugFix-20261129-native-file-cache-workers.md) |
| 2026-11-29 | BF-20261129-06 | 高层文件缓存索引等待 SQLite 锁时阻塞执行器 | `file::FileManager` | 索引查询和本地缓存操作在异步线程直接执行 | 真实 SQLite 独占锁、磁盘缓存对账和临时明文测试 | [详情](docs/bugfix/BugFix-20261129-file-cache-index-workers.md) |
| 2026-11-29 | BF-20261129-07 | 下载到本地路径在首个完整分片后提前完成 | `file::FileManager` 下载队列 | 当前偏移被当作文件总长，磁盘操作阻塞执行器 | 多分片、旧检查点、异常范围、暂停及 `.part` 目标 | [详情](docs/bugfix/BugFix-20261129-native-path-download-resume.md) |
| 2026-11-29 | BF-20261129-08 | IM SQLite 游标写入等待数据库锁时阻塞执行器 | `RusqliteUpdatesStorage` | 异步接口直接执行同步 SQL | 单线程真实写锁、64 位游标和 Wire2 批量回滚 | [详情](docs/bugfix/BugFix-20261129-im-sqlite-workers.md) |
| 2026-11-29 | BF-20261129-09 | IM SQLite 批量事务等待外部写锁时阻塞执行器 | Wire2 历史页和会话快照 | 批次借用调用方数据，事务在调用线程执行 | 单线程写锁、取消后零变更及 Wire2 快照与历史合同 | [详情](docs/bugfix/BugFix-20261129-im-sqlite-batch-workers.md) |
| 2026-11-29 | BF-20261129-10 | 差分与实时推送等待 SQLite 写锁时阻塞执行器 | SDK 账户更新 | 账户批次借用调用方数据，内存游标依赖调用方恢复 | 真实写锁、提交后取消、下一次差分与推送从持久 PTS 继续 | [详情](docs/bugfix/BugFix-20261129-im-account-commit-workers.md) |
| 2026-11-29 | BF-20261129-11 | Wire2 收件箱与缓存恢复事务等待 SQLite 写锁时阻塞执行器 | Wire2 游标与缓存恢复 | 恢复批次使用借用事务，内存恢复状态由等待方发布 | 真实写锁、取消后重建基线、QTS 与确认位点 | [详情](docs/bugfix/BugFix-20261129-wire2-recovery-workers.md) |
| 2026-11-29 | BF-20261129-12 | 原生图片裁剪等待缓存文件时阻塞执行器 | `file::FileManager` PNG 与 JPEG | 异步入口直接读取文件并执行编解码 | Unix 管道、裁剪尺寸、缓存记录和 PNG/JPEG 回归 | [详情](docs/bugfix/BugFix-20261129-native-image-workers.md) |
| 2026-11-29 | BF-20261129-13 | 原生 WebM 缓存清单读取及解码阻塞执行器 | WebM 首帧、PNG 和 RGBA 序列 | 异步入口直接读磁盘及调用 FFmpeg | Unix 管道、清单回读、动态 FFmpeg 真解码 | [详情](docs/bugfix/BugFix-20261129-native-webm-cache-workers.md) |
| 2026-11-29 | BF-20261129-14 | 视频探测及缩略图占用异步执行器，取消期间可能覆盖目标 | 原生媒体预览任务 | 异步入口直调 FFmpeg，缩略图先删除旧目标 | 真实 VP9 管道、PNG/JPEG、取消状态与原目标保留 | [详情](docs/bugfix/BugFix-20261129-native-video-preview-workers.md) |
| 2026-11-29 | BF-20261129-15 | 原生视频编辑等待输入时阻塞执行器并提前移除目标 | FFmpeg 编辑任务 | 异步入口直调编码器，重封装直接打开最终路径 | 真实 VP9 管道、两种容器、编码进度、取消和临时文件清理 | [详情](docs/bugfix/BugFix-20261129-native-video-editor-workers.md) |
| 2026-11-29 | BF-20261129-16 | 原生视频上传准备等待封面时阻塞执行器 | 视频上传预处理 | 异步路径直接调用 FFmpeg 读取和写入封面 | 真实 VP9 和 WebM 重封装、PNG/JPEG、封面缓存及协议上传顺序 | [详情](docs/bugfix/BugFix-20261129-native-video-upload-workers.md) |
| 2026-11-29 | BF-20261129-17 | 原生媒体合成等待输入时阻塞执行器，失败可能移除原目标 | FFmpeg 合成任务 | 异步入口执行编解码，合成阶段直接写最终路径 | 真实 VP9 管道、H.264/AAC 导出、取消与 SQLite 写入失败 | [详情](docs/bugfix/BugFix-20261129-native-media-composition-workers.md) |
| 2026-11-29 | BF-20261129-18 | 浏览器计算大文件摘要时无让出，传输订阅暂停和取消时 panic | WASM 文件传输和 IndexedDB 缓存 | 同步整文件计算摘要，监听中断要求 Tokio runtime | Chrome 事件循环、摘要一致性、订阅隔离和缓存重开 | [详情](docs/bugfix/BugFix-20261129-browser-file-transfer-cooperation.md) |
| 2026-11-29 | BF-20261129-19 | SQLite WASM 缓存读写大文件时占用事件循环 | WASM SQLite 文件缓存及下载队列 | 以单个 BLOB 行读写全部文件数据 | Chrome 分块读写、旧缓存读取、取消及并发替换 | [详情](docs/bugfix/BugFix-20261129-browser-sqlite-file-cache-chunks.md) |
| 2026-11-29 | BF-20261129-20 | 兼容 SQLite 异步写入等待外部锁时占用执行器 | 兼容存储及可选 IM 协议 SQLite | 打开数据库和执行 SQL 使用调用线程 | 两套真实写锁、非 Tokio 调用及存储套件 | [详情](docs/bugfix/BugFix-20261129-native-legacy-sqlite-workers.md) |
| 2026-11-29 | BF-20261129-21 | 借用 IM SQLite 批次等待写锁时占用执行器 | `UpdatesStorage::try_commit_batch` | SQLite 事务和 SQL 在借用回调的执行线程运行 | 真实写锁、跨连接隔离、取消回滚及连接复用 | [详情](docs/bugfix/BugFix-20261129-borrowed-sqlite-batch-worker.md) |
| 2026-11-29 | BF-20261129-22 | 重开 SDK 后上传任务缺少原始数据，无法续传 | `FileTransferQueue` 与持久任务存储 | 任务快照没有配套的原始请求字节 | SQLite 重开恢复、尾块失败、暂存回收及成功清理 | [详情](docs/bugfix/BugFix-20261129-durable-upload-queue-payloads.md) |
| 2026-11-29 | BF-20261129-23 | SDK 关闭后上传仍在运行，磁盘缓存被清除 | SDK 文件队列和资源任务 | 关闭入口只清理缓存，未停止调度或等待分片检查点 | 实际分片 PUT、SQLite 重开续传及 5 秒截止时间 | [详情](docs/bugfix/BugFix-20261129-sdk-upload-shutdown.md) |
| 2026-11-29 | BF-20261129-24 | Foundation 缺少显式关闭入口 | `MpSdk` 实例、运行时与宿主请求 | 自建运行时仅在实例析构时释放 | 运行时隔离、同根重建、真实签名 HTTP 取消 | [详情](docs/bugfix/BugFix-20261129-foundation-instance-shutdown.md) |
| 2026-11-29 | BF-20261129-25 | 并发文件传输各自建线程，QTS 确认可 panic 或保留传输 | SDK 文件队列与 IM 更新确认 | 每个作业启动同步执行器，QTS 定时任务独立于确认器 | 并发上传共用线程、异步 RPC 和释放时取消 | [详情](docs/bugfix/BugFix-20261129-sdk-async-local-workers.md) |
| 2026-11-29 | BF-20261129-26 | 原生 Wire2 客户端与 Dart 回调依赖同一个进程级执行器 | Foundation、UniFFI 和 Dart IM | 原生 IM 使用全局 Tokio 运行时 | 运行时 ID、关闭隔离、宿主借用及 Dart 完成回执 | [详情](docs/bugfix/BugFix-20261129-native-im-runtime-isolation.md) |
| 2026-11-29 | BF-20261129-27 | 旧版 SDK、认证和文件对象共用进程级运行时 | 原生旧版绑定 | 实例方法和子对象直接引用全局执行器 | SDK 实例隔离、子对象继承执行器及关闭后其它实例可用 | [详情](docs/bugfix/BugFix-20261129-legacy-sdk-runtime-ownership.md) |
| 2026-11-29 | BF-20261129-28 | 消息及 P2P 未隔离运行时，宿主 Tokio 内调用本地消息兼容入口会 panic | UniFFI 原生绑定 | 自由函数和长期对象共用全局运行时 | 实例归属、P2P 关闭隔离及宿主任务调用 | [详情](docs/bugfix/BugFix-20261129-message-p2p-runtime-ownership.md) |
| 2026-11-29 | BF-20261129-29 | 在宿主异步执行器上创建认证对象会 panic | UniFFI 认证与原生宿主 | 认证入口同步驱动 Tokio | 异步凭据恢复、状态查询、回环登录及绑定生成 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-auth.md) |
| 2026-11-29 | BF-20261129-30 | 宿主异步任务无法管理本地文件和分片 | UniFFI `FileClient` | 本地状态方法同步驱动 Tokio，暂停状态有独立生命周期 | 分片进度、暂停与恢复、元数据复制和删除 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-file-state.md) |
| 2026-11-29 | BF-20261129-31 | UniFFI 文件传输在宿主异步任务中启动时 panic | 普通上传、完整下载和 Range 下载 | 外部调用同步进入 Tokio，底层 RPC future 需线程绑定 | 回环登录、协议上传、完整下载和 Range 参数 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-file-rpc.md) |
| 2026-11-29 | BF-20261129-32 | 宿主异步任务无法提交暂存分片或等待文件校验 | UniFFI 分片提交和文件 SHA-256 | 拼接、网络与摘要在同步入口执行 | 乱序输入按分片序号上传、摘要匹配及错误回归 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-file-completion.md) |
| 2026-11-29 | BF-20261129-33 | 宿主异步任务无法入队及控制文件传输 | UniFFI `FileManager` | 队列入口同步进入 Tokio | 入队、筛选、控制和取消等待后的命令完成 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-transfer-queue.md) |
| 2026-11-29 | BF-20261129-34 | 宿主异步任务无法管理文件资源任务 | UniFFI 文件资源绑定 | 资源命令接口同步进入 Tokio | 入队、请求快照、查询和 SDK 关闭 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-file-resources.md) |
| 2026-11-29 | BF-20261129-35 | 宿主异步任务无法管理文件发送记录 | UniFFI 文件发送记录和传输配置 | 本地存储及队列状态入口同步进入 Tokio | 新增、更新、筛选、删除及错误回归 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-file-send-records.md) |
| 2026-11-29 | BF-20261129-36 | 本地路径和缓存上传在宿主 Tokio 任务中 panic | UniFFI `FileManager` 上传 | 文件入口同步进入 Tokio | 临时文件导入、RPC 上传及缓存句柄复用 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-path-uploads.md) |
| 2026-11-29 | BF-20261129-37 | 在宿主任务中准备本地文件会 panic | UniFFI 文件缓存与移动资源 facade | 导入同步进入 Tokio，移动 facade 同步读取本地文件 | 从字节和路径写入真实文件及 Swift/Kotlin 示例 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-local-file-prepare.md) |
| 2026-11-29 | BF-20261129-38 | 异步宿主无法导入并上传字节或取得可用文件句柄 | UniFFI 文件资源操作 | 两条路径同步进入 Tokio | 上传回执、缓存字节、句柄释放及 Swift/Kotlin 示例 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-usable-file.md) |
| 2026-11-29 | BF-20261129-39 | 宿主异步任务无法读取媒体或提交视频准备 | UniFFI 高层媒体入口 | 媒体接口同步进入 Tokio | 媒体缓存读取、视频参数拒绝及移动示例编译 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-media-access.md) |
| 2026-11-29 | BF-20261129-40 | 宿主异步任务调用高层下载时 panic | UniFFI 下载入口 | 兼容下载同步进入 Tokio | 落盘、进度、缓存、分片日志清理、批量顺序与错误统计 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-compat-download.md) |
| 2026-11-29 | BF-20261129-41 | 宿主异步任务调用高层上传时 panic | UniFFI 上传入口 | 兼容上传同步进入 Tokio | 上传进度、元数据、批量顺序、缺失会话错误与操作统计 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-compat-upload.md) |
| 2026-11-29 | BF-20261129-42 | 宿主异步任务查询文件缓存时 panic，清理后可能提前读取旧用量 | UniFFI 文件缓存 | 缓存查询同步进入 Tokio，清理工作异步提交后立即返回 | 实际缓存路径、索引搜索、策略清理、重新下载和用量 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-file-cache.md) |
| 2026-11-29 | BF-20261129-43 | 宿主异步任务调用媒体合成时 panic | UniFFI 媒体任务 | 同步绑定嵌套 Tokio | 原生合成、进度、任务查询、撤销和宿主停止等待 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-media-tasks.md) |
| 2026-11-29 | BF-20261129-44 | 异步宿主导入媒体或解码 WebM 时 panic | UniFFI 媒体解码 | 媒体方法同步进入运行时 | 缓存导入、探测、错误映射及 FFmpeg 解码 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-media-decoding.md) |
| 2026-11-29 | BF-20261129-45 | 异步宿主无法初始化文件管理器 | UniFFI 文件构造 | 同步构造等待缓存索引初始化 | 独立工厂、运行时继承、SDK A 退出后 SDK B 继续运行 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-file-create.md) |
| 2026-11-29 | BF-20261129-46 | 异步宿主注册平台媒体处理器时 panic | UniFFI 媒体注册 | 同步入口嵌套 Tokio | 注册后立即合成、清除后立即拒绝及生成绑定编译 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-media-registration.md) |
| 2026-11-29 | BF-20261129-47 | 异步宿主启动 SDK 时 panic，前台恢复可能打断硬暂停 | UniFFI SDK 生命周期 | 同步等待 Tokio，硬暂停和恢复缺少共同操作锁 | 启动、前后台转换、放弃等待、两实例隔离及移动端编译 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-sdk-lifecycle.md) |
| 2026-11-29 | BF-20261129-48 | 异步宿主读取功能开关或备份时 panic | UniFFI SDK 数据管理 | 配置和统计同步进入 Tokio，备份 I/O 阻塞调用线程 | 导出恢复、订阅与开关、统计及只清理 SDK 数据 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-sdk-data.md) |
| 2026-11-29 | BF-20261129-49 | 异步 SDK 宿主调用 KV 或队列时 panic | UniFFI SDK 请求与 KV | 生命周期检查及后续请求同步进入 Tokio | 暂停拒绝、恢复读写、待处理队列、原生属性和协议任务完成 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-sdk-requests.md) |
| 2026-11-29 | BF-20261129-50 | 异步宿主调用 IM 推送登记时 panic | UniFFI Wire2 IM | 从宿主执行器同步进入 SDK Tokio 运行时 | 外部执行器调用、结构化错误和 9012、Swift 静态库调用 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-im-host.md) |
| 2026-11-29 | BF-20261129-51 | 异步宿主启动 LAN 发现时 panic | UniFFI P2P 发现 | LAN 发包与事件轮询同步进入 SDK Tokio 运行时 | 异步启停、设备列表、并发事件提取、停止幂等 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-p2p-discovery.md) |
| 2026-11-29 | BF-20261129-52 | 异步宿主启动 P2P 聊天时 panic | UniFFI P2P 聊天 | 聊天传输同步进入 SDK Tokio 运行时 | 并发启停顺序、登记、发送回执、收件箱并发提取 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-p2p-chat.md) |
| 2026-11-29 | BF-20261129-53 | 异步宿主读取旧版 IM 连接状态时 panic | UniFFI 旧版消息连接 | 进入实例 Tokio 同步等待核心状态锁 | 外部执行器让出、认证拒绝、监听登记及异步断开 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-legacy-connection.md) |
| 2026-11-29 | BF-20261129-54 | 异步宿主创建旧版 IM 客户端时 panic | UniFFI 旧版消息创建 | 构造器同步进入认证实例 Tokio | 原生异步创建、存储目录、文件路径拒绝和错误详情 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-legacy-create.md) |
| 2026-11-29 | BF-20261129-55 | 异步宿主读取旧版消息诊断时 panic | UniFFI 旧版消息更新 | 诊断与更新读取同步进入认证实例 Tokio | 宿主协程、会话分页、JSON 与原生一致、未初始化错误 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-legacy-updates.md) |
| 2026-11-29 | BF-20261129-56 | 异步宿主配置旧版消息协议时 panic | UniFFI 旧版消息协议 | 协议装配同步进入认证实例 Tokio | 异步配置、账号及传输一致发布、无效令牌、监听迁移和摘除 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-legacy-protocol.md) |
| 2026-11-29 | BF-20261129-57 | 异步宿主发送旧版直聊消息时 panic | UniFFI 旧版消息收发 | 长度检查和消息处理同步进入认证实例 Tokio | 认证拒绝、持久化出站队列、回复和文件元数据、历史恢复 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-legacy-message-flow.md) |
| 2026-11-29 | BF-20261129-58 | 异步宿主修改旧版消息设置时 panic | UniFFI 旧版消息状态 | 内存状态锁经实例 Tokio 同步等待 | 并发会话成员变更、保留期清理、反应、状态隔离 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-legacy-local-state.md) |
| 2026-11-29 | BF-20261129-59 | 异步宿主使用旧版原始 RPC 时 panic | UniFFI 旧版消息 RPC | 读取已配置会话时同步进入实例 Tokio | 外部执行器、Protobuf 解码、参数验证、未初始化及连接错误 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-legacy-rpc.md) |
| 2026-11-29 | BF-20261129-60 | 非 Tokio 异步宿主调用旧版群聊时 panic | UniFFI 旧版兼容接口 | 兼容会话嵌套进入 futures 执行器 | 本地请求 ID、跨执行器错误详情、全部消息同步等待清零 | [详情](docs/bugfix/BugFix-20261129-uniffi-async-legacy-compat.md) |
| 2026-11-29 | BF-20261129-61 | 认证测试嵌套进入 futures 执行器时 panic | UniFFI 属性测试 | 测试用例通过同步等候调用异步 API | 认证状态、文件校验和、随机生成及反例缩减 | [详情](docs/bugfix/BugFix-20261129-async-ffi-properties.md) |
| 2026-11-29 | BF-20261129-62 | Dart 原始 Wire2 连接和推送操作同步等待 | Dart IM 生命周期 | C ABI 在 isolate 线程等待协议 Future | 异步连接、登记和退出、错误回传、C 回调资源所有权 | [详情](docs/bugfix/BugFix-20261129-dart-async-wire2.md) |
| 2026-11-29 | BF-20261129-63 | Dart 认证等待阻塞 isolate 的 HTTP 事件 | Dart 认证 C ABI | 同步等待包在 Dart Future 内 | 实例回调、会话顺序、已经受理的调用与资源释放 | [详情](docs/bugfix/BugFix-20261129-dart-async-auth.md) |
| 2026-11-29 | BF-20261129-64 | Dart SDK 生命周期在调用线程等待磁盘及后台任务 | Dart SDK C ABI | 生命周期入口同步等内核操作 | 按序完成回调、即时就绪读取和幂等关闭 | [详情](docs/bugfix/BugFix-20261129-dart-async-sdk-lifecycle.md) |
| 2026-11-29 | BF-20261129-65 | Dart SDK KV 阻塞调用线程 | Dart SDK 持久存储 C ABI | C 入口同步等待 KV 和待处理请求 | 二进制完成回调、SQLite 持久化、关闭时按序完成 | [详情](docs/bugfix/BugFix-20261129-dart-async-sdk-kv.md) |
| 2026-11-29 | BF-20261129-66 | Dart SDK 协议同步占用调用 isolate | Dart SDK 协议 C ABI | 同步等待 WebSocket、磁盘及诊断操作 | 实例完成回调、网络和配置错误详情、P2P feature 边界 | [详情](docs/bugfix/BugFix-20261129-dart-async-sdk-protocol.md) |
| 2026-11-29 | BF-20261129-67 | Dart SDK 更新监听切换先关闭旧回调 | Dart SDK 更新 C ABI | Dart 关闭回调早于原生解除注册 | 异步注册、原生解除后释放、暂停期间清理 | [详情](docs/bugfix/BugFix-20261129-dart-async-sdk-listener.md) |
| 2026-11-29 | BF-20261129-68 | Dart 直接文件传输同步等待网络 | Dart FileClient C ABI | 上传、下载和取消在调用线程等待 | 传输完成回调、二进制拷贝与在途资源保留 | [详情](docs/bugfix/BugFix-20261129-dart-async-file-client.md) |
| 2026-11-29 | BF-20261129-69 | Dart 文件管理器构造同步等待缓存初始化 | Dart FileManager C ABI | 构造过程等待内核并消耗 FileClient 句柄 | 异步句柄回调、首次使用等待、初始化期间释放 | [详情](docs/bugfix/BugFix-20261129-dart-async-file-manager-open.md) |
| 2026-11-29 | BF-20261129-70 | Dart 文件管理器等待传输及入队 | Dart FileManager C ABI | 旧 C 入口同步等网络或队列存储 | 完成回调、任务快照与在途资源保留 | [详情](docs/bugfix/BugFix-20261129-dart-async-file-manager-transfers.md) |
| 2026-11-29 | BF-20261129-71 | Dart 文件队列同步等待，清理缓存提前返回 | Dart FileManager 控制 C ABI | 队列读取和变更同步等待，缓存清理没有完成通知 | 实例回调、原生句柄保留、队列和缓存回归 | [详情](docs/bugfix/BugFix-20261129-dart-async-file-manager-controls.md) |
| 2026-11-29 | BF-20261129-72 | Dart 文件缓存与租约同步等待 | Dart FileManager 缓存 C ABI | 原生入口在调用线程等待缓存和资源操作 | 异步缓存、输出类型及资源租约回归 | [详情](docs/bugfix/BugFix-20261129-dart-async-file-manager-cache.md) |
| 2026-11-29 | BF-20261129-73 | Dart 记录文件发送时同步等待本地存储 | Dart FileManager 发送记录 C ABI | C 入口同步等待数据库操作 | 完成回调、可选字段、过滤与删除计数 | [详情](docs/bugfix/BugFix-20261129-dart-async-file-manager-records.md) |
| 2026-11-29 | BF-20261129-74 | Dart 媒体任务和封面操作同步等待 | Dart FileManager 媒体 C ABI | C 入口等待资源准备、编码与持久任务 | 原生回调、任务快照和错误详情 | [详情](docs/bugfix/BugFix-20261129-dart-async-file-manager-media.md) |
| 2026-11-29 | BF-20261129-75 | Dart 旧版消息构造与监听同步等待 | Dart MessagingClient C ABI | 原生构造等待存储，旧事件回调提前关闭 | 异步句柄、诊断和监听器回调所有权 | [详情](docs/bugfix/BugFix-20261129-dart-async-legacy-messaging-open.md) |
| 2026-11-29 | BF-20261129-76 | Dart 旧版消息协议切换与同步阻塞 | Dart MessagingClient 协议 C ABI | 连接和同步等待网络，断开过早返回 | 实例回调、串行协议切换和错误状态 | [详情](docs/bugfix/BugFix-20261129-dart-async-legacy-messaging-protocol.md) |
| 2026-11-29 | BF-20261129-77 | Dart protobuf 及频道举报等待远端响应 | Dart MessagingClient RPC C ABI | C 入口同步等待协议任务 | 二进制完成回调、消息列表拷贝与类型化错误详情 | [详情](docs/bugfix/BugFix-20261129-dart-async-legacy-messaging-raw.md) |
| 2026-11-29 | BF-20261129-78 | Dart 消息操作同步等待 | Dart MessagingClient 数据 C ABI | C 入口等待出站队列或查询 | 实例完成回调与输入快照 | [详情](docs/bugfix/BugFix-20261129-dart-async-legacy-messaging-data.md) |
| 2026-11-29 | BF-20261129-79 | SDK 静态检查仍命中测试同步等待 | 核心与 WASM 原生属性用例 | 生成每个输入后创建运行时并同步等待 | 异步宿主执行用例，独立线程生成并缩减输入 | [详情](docs/bugfix/BugFix-20261129-sdk-static-async-properties.md) |
| 2026-11-29 | BF-20261129-80 | 设备要求重新认证时桥仍响应其他模块 | SDK 会话就绪与宿主桥 | 调用未检查账户就绪，授权流收不到重新认证状态 | 调用与订阅共享门控，签发成功后恢复 | [详情](docs/bugfix/BugFix-20261129-sdk-bridge-reauth-readiness.md) |
| 2026-11-29 | BF-20261129-81 | 绑定应用无法打开隔离 KV | SDK 应用存储 | KV 只有显式存储或数字 appId 入口 | 按实例、规范应用和票据打开持久化门面 | [详情](docs/bugfix/BugFix-20261129-sdk-bound-store.md) |
| 2026-11-29 | BF-20261129-82 | 原生绑定应用缺少证书端点登记 | SDK P2P 与 Wire2 | 缺少当前通道、平台证书和端点签名的装配 | 按票据和设备绑定组合凭据并登记 | [详情](docs/bugfix/BugFix-20261129-sdk-certified-peer-registration.md) |
| 2026-11-29 | BF-20261129-83 | WASM 宿主与可选 P2P 邮箱组合无法编译 | SDK 浏览器线程与邮箱 | 邮箱句柄直接进入实例注册表的共享类型 | 浏览器邮箱句柄保留创建线程亲和性 | [详情](docs/bugfix/BugFix-20261129-sdk-wasm-mailbox-affinity.md) |
| 2026-11-29 | BF-20261129-84 | 平台 Iroh 直连缺少设备验证 | SDK P2P 传输 | 传输层缺少平台证书与应用层持钥证明 | 交换证书并为当前连接生成双向挑战签名 | [详情](docs/bugfix/BugFix-20261129-sdk-iroh-device-handshake.md) |
| 2026-11-29 | BF-20261129-85 | 应用 P2P 直连需要可信签发公钥 | SDK P2P 身份 | 已登记设备和 Auth 公钥未接入原生直连身份 | 从配置的 Auth origin 获取 JWKS 并校验当前设备证书 | [详情](docs/bugfix/BugFix-20261129-sdk-p2p-issuer-identity.md) |
| 2026-11-29 | BF-20261129-86 | Iroh 停止发送流可能被当作成功 | SDK P2P 传输 | 未检查 QUIC 的停止错误码 | 区分完整流回执和对端停止，并复用已认证连接 | [详情](docs/bugfix/BugFix-20261129-sdk-p2p-stream-receipt.md) |
| 2026-11-29 | BF-20261129-87 | UniFFI 无法从 Cargo 输出目录生成绑定 | SDK UniFFI 工具 | UDL 模式读取全工作区元数据并要求文件在 crate 中 | UDL 模式只读取接口和配置，使用临时 crate 布局解析外部文件 | [详情](docs/bugfix/BugFix-20261129-sdk-uniffi-filtered-udl.md) |
| 2026-11-29 | BF-20261129-88 | 小程序受信请求返回接口未实现 | SDK 宿主桥 | 已有 HTTP 内核缺少异步桥路由 | 复用当前票据域名校验及 HTTP 内核，网络失败直接返回 9001 | [详情](docs/bugfix/BugFix-20261129-sdk-trusted-request-bridge.md) |
| 2026-11-29 | BF-20261129-89 | 宿主无法提交刷新后的映射令牌 | SDK 设备会话 | 更新凭据只能走重新绑定 | 串行签署挑战并校验账号，保留同账号绑定，退出后拒绝续期 | [详情](docs/bugfix/BugFix-20261129-sdk-host-token-rotation.md) |
| 2026-11-29 | BF-20261129-90 | 原生账号退出后服务端设备凭据仍有效 | SDK 与 Auth | 缺少原生账号登出端点及 SDK 远程接线 | 原子解绑设备并撤销该设备的会话和 OAuth 凭据族 | [详情](docs/bugfix/BugFix-20261129-native-device-logout.md) |
| 2026-11-29 | BF-20261129-91 | 原生宿主关闭 IM 时无法构建 | SDK UniFFI | 旧集成客户端与 Wire2 配置无条件进入绑定 | 按 IM feature 编译实现与导出，验证依赖树和实际宿主启停 | [详情](docs/bugfix/BugFix-20261129-sdk-native-host-without-im.md) |
| 2026-11-29 | BF-20261129-92 | 原生绑定应用缺少 IM 入口 | SDK UniFFI | 宿主导出缺少当前应用的 Wire2 会话 | 复用绑定账号的会话与发件箱，验证双向发送、重放和退出 | [详情](docs/bugfix/BugFix-20261129-native-bound-im-client.md) |
| 2026-11-29 | BF-20261129-93 | 原生宿主无法读取 Wire2 私聊历史 | SDK UniFFI | 生成绑定缺少历史读接口 | 复用规范私聊校验，导出有界分页、64 位位置和消息记录 | [详情](docs/bugfix/BugFix-20261129-native-im-history.md) |
| 2026-11-29 | BF-20261129-94 | 原生宿主无法订阅应用私聊消息 | SDK UniFFI | 核心更新监听未接入宿主绑定 | 按应用票据分发已提交消息，覆盖重连、回调积压和撤销 | [详情](docs/bugfix/BugFix-20261129-native-im-message-subscription.md) |
| 2026-11-29 | BF-20261129-95 | Android AAR 缺少平台 IM 入口 | Kotlin 与 Android 打包 | Android 构建未启用宿主及生成器读取未过滤的 UDL | 按本次 Android 构建生成绑定并验证 ARM64 导出、suspend 和发布坐标 | [详情](docs/bugfix/BugFix-20261129-android-platform-im-aar.md) |
| 2026-11-29 | BF-20261129-96 | 默认 Android 测试 APK 引用可选 P2P 模型 | Android 绑定与安全存储 | 同一测试源集依赖 P2P 导出，缺少 Keystore 实现 | 分离可选测试源集并用模拟器验证加密存储和原生 SDK 启停 | [详情](docs/bugfix/BugFix-20261129-android-keystore.md) |
| 2026-11-29 | BF-20261129-97 | Android 实库探针无法用桌面 Ed25519 提供器签名 | Android IM 测试 APK | 模拟器缺少桌面使用的 Ed25519 KeyFactory | Android 测试 APK 使用独立签名回调，双宿主复用同一套收发和重连断言 | [详情](docs/bugfix/BugFix-20261129-android-wire2-im-contract.md) |
| 2026-11-29 | BF-20261129-98 | Android CI 缺少三 ABI AAR 验收 | SDK 发布流水线 | 旧作业只编译核心 Rust 库 | 打包并校验 AAR 的 ELF、JNI 导出、Kotlin 类和 Maven 版本 | [详情](docs/bugfix/BugFix-20261129-android-release-aar-gate.md) |
| 2026-11-29 | BF-20261129-99 | 平台 OAuth 推送令牌缺少双库合同 | Wire2 与端点仓储 | 旧 Scylla 合同使用协议侧登录会话 | 在同一平台授权夹具验证端点换绑、重试与退出隔离 | [详情](docs/bugfix/BugFix-20261129-platform-push-lifecycle.md) |
| 2026-11-29 | BF-20261129-100 | 动画推进丢帧与缓存超限 | SDK animation | 逐帧浮点减法累积误差，最旧资源被引用时停止清理 | 整段时间计算帧位置，按顺序清理空闲资源 | [详情](docs/bugfix/BugFix-20261129-animation-clock-and-cache.md) |
| 2026-11-29 | BF-20261129-101 | IM 编译关闭时部分路径返回 1002 | Open API 回退路由 | 仅覆盖已登记的发送路径 | 按 IM 子 scope 回退并登记通知方法 | [详情](docs/bugfix/BugFix-20261129-open-im-disabled-fallback.md) |
| 2026-11-29 | BF-20261129-102 | 推送桥交接异步任务时栈溢出 | IM 推送与 Wire2 恢复 | 线程交接搬移已构造的异步任务 | 在执行线程构造任务，真实 WSS 回归五条离线消息补齐 | [详情](docs/bugfix/BugFix-20261129-im-push-bridge-stack.md) |
| 2026-11-29 | BF-20261129-103 | G3 验收回执混入协议日志 | IM 验收脚本 | 协议默认日志与 JSON 共用标准输出 | G3 和 G4 将日志写入标准错误，逐个解析完整回执 | [详情](docs/bugfix/BugFix-20261129-im-gate-stdout.md) |
| 2026-11-29 | BF-20261129-104 | Wire2 认证后设备重复登记、断开后出口残留 | IM 在线索引 | 同一连接切换设备号及断开时未同步设备索引 | 检查同设备连接接续、万连接设备峰值和断开后清零 | [详情](docs/bugfix/BugFix-20261129-im-device-registry-rebind.md) |
| 2026-11-29 | BF-20261129-105 | IM 两副本共享注册表只有一个节点 | IM 集群部署 | 两副本使用同一个默认节点号，后启动覆盖先启动 | 分片配置、Pod UID 派生和真实双进程 Redis 注册合同 | [详情](docs/bugfix/BugFix-20261129-im-replica-identity.md) |
| 2026-11-29 | BF-20261129-106 | 授权策略和过期 worker 在运行时执行 DDL | PostgreSQL IM 授权策略 | 仓储反复安装基线表、索引和核心会话触发器 | 受限登录双副本领取、事件确认和到期会话逐批补齐 | [详情](docs/bugfix/BugFix-20261129-im-authorization-policy-runtime-ddl.md) |
| 2026-11-29 | BF-20261129-107 | 拆分后宿主 `--lib` 测试找不到协议时钟和出站连接类型 | IM WebSocket 测试 | PostgreSQL 活动测试通过父模块隐式引用实现依赖 | 从所属模块显式导入，重新编译完整宿主测试目标 | [详情](docs/bugfix/BugFix-20261129-im-wire2-test-clock-import.md) |
| 2026-11-30 | BF-20261130-01 | 独立 IM 网关未关闭已撤销的在线会话 | IM WebSocket / OAuth 撤销 | 在线授权复查只在兼容网关运行 | 独立 Auth 和双 WSS 网关验证 Redis 通知与 PostgreSQL 定时复查均触发加密终态和 1008 关闭 | [详情](docs/bugfix/BugFix-20261130-standalone-im-online-revocation.md) |
| 2026-11-30 | BF-20261130-02 | 独立 IM 网关缺少会话首屏和私聊历史 | Wire2 v2 会话读取 | 独立网关尚未注册两个方法，规范读取留在兼容仓储 | 真实双网关恢复后读取会话和前向历史页，兼容 SDK 实库回归 | [详情](docs/bugfix/BugFix-20261130-standalone-im-conversation-reads.md) |
| 2026-11-30 | BF-20261130-03 | 独立 IM 缺少私聊已读与跨节点回执 | Wire2 v2 / Redis | 已读 RPC 和事务由兼容入口提供，独立转发只接收消息更新 | 真实双网关验证发方回执、重复读零 PTS 和重连后未读数 | [详情](docs/bugfix/BugFix-20261130-standalone-im-read-receipts.md) |
| 2026-11-30 | BF-20261130-04 | 独立 IM 无法按对端或通知引用打开会话 | Wire2 会话查询 | 独立网关未注册指定会话 RPC | 独立 Auth 和双 WSS 网关验证引用、对端去重、非法选择器和参与者隔离 | [详情](docs/bugfix/BugFix-20261130-standalone-im-peer-dialogs.md) |
| 2026-11-30 | BF-20261130-05 | 独立 IM 缺少设备推送令牌登记和解绑 | Wire2 / Vault / PostgreSQL | 两条 RPC 及密钥封装只由兼容网关装配 | 独立 Auth 和双 WSS 网关验证密文登记、CAS、跨账号隔离与跨网关退出 | [详情](docs/bugfix/BugFix-20261130-standalone-im-device-tokens.md) |
| 2026-11-30 | BF-20261130-06 | 独立 IM 的端点变更事件停在待确认 | IM 设备端点 outbox | 独立网关未启动归属复核和派发 | 受限 PG17 双网关确认、授权撤销清理及租户隔离合同 | [详情](docs/bugfix/BugFix-20261130-standalone-im-endpoint-outbox.md) |
| 2026-11-30 | BF-20261130-07 | 独立 IM 网关不回复 Redis 设备在线查询 | IM Redis 在线视图 | 独立 Redis 订阅只解析消息投递事件 | 独立双 WSS 网关回包、宿主隔离及 Redis 分区恢复 | [详情](docs/bugfix/BugFix-20261130-standalone-im-device-presence.md) |
| 2026-11-30 | BF-20261130-08 | 独立 IM 网关未评估已提交私聊的离线端点 | Wire2 / 宿主外推 | 提交后只装配实时转发 | 独立双网关、受限 PG17、宿主凭据选择和首发失败合同 | [详情](docs/bugfix/BugFix-20261130-standalone-im-first-offline-push.md) |
| 2026-11-30 | BF-20261130-09 | 独立 IM 网关重启后没有继续离线推送重试 | 私聊重试 / PostgreSQL | 独立进程只记录首次失败，未启动重试消费者 | 双 WSS 网关验证租约接管、设备上线、端点换绑和租户隔离 | [详情](docs/bugfix/BugFix-20261130-standalone-im-offline-retry.md) |
| 2026-11-30 | BF-20261130-10 | IM 预发进程无法使用非本地 KMS | IM / Vault Transit | 平台包装、证书签名和独立网关仅支持本地文件 | TLS Vault 验证跨角色密文读写、只解密权限和设备证书版本固定 | [详情](docs/bugfix/BugFix-20261130-im-vault-transit-kms.md) |
| 2026-11-30 | BF-20261130-11 | 独立 IM 网关未登记 P2P 对等端方法 | Wire2 / P2P 证书 | 对等端 PostgreSQL 仓储和证书授权留在兼容入口 | 双网关实测跨节点发现、解绑、伪造签名及跨宿主拒绝 | [详情](docs/bugfix/BugFix-20261130-standalone-im-p2p-peer-registry.md) |
| 2026-11-30 | BF-20261130-12 | 独立 IM 网关缺少 P2P 离线邮箱 | Wire2 / PostgreSQL | 邮箱仓储和过期清理只装配在兼容入口 | 双 WSS 实测跨节点密文、设备重连、重复确认及宿主范围清理 | [详情](docs/bugfix/BugFix-20261130-standalone-im-p2p-mailbox.md) |
| 2026-11-30 | BF-20261130-13 | 独立 IM 网关缺少 P2P 通话信令 | Wire2 / Redis / PostgreSQL | 通话状态仓储与回执转发只装配在兼容入口 | 双网关验证邀请、应答、ICE、离线邀请和挂断恢复 | [详情](docs/bugfix/BugFix-20261130-standalone-im-p2p-call-signaling.md) |
| 2026-11-30 | BF-20261130-14 | 独立 IM 网关漏发 P2P 吊销通知 | Wire2 / PostgreSQL | 证书扫描和事件订阅只装配在兼容入口 | 双网关验证换钥、旧证明拒绝、按宿主清理和在线通知 | [详情](docs/bugfix/BugFix-20261130-standalone-im-p2p-peer-revocation.md) |
| 2026-11-30 | BF-20261130-15 | IM 启动取消或服务停止报错后留下集群登记 | IM 集群生命周期 | 节点登记缺少负责回滚和失败清理的共享句柄 | 取消启动、停止报错、重复停止和真实 Redis 双副本注销 | [详情](docs/bugfix/BugFix-20261130-im-runtime-lifecycle.md) |
| 2026-11-30 | BF-20261130-16 | 上线校验仍要求旧 IM 计费变量 | IM 兼容网关 / 部署校验 | 上游计费检查、用量计数和建表逻辑仍在编译及上线链路中 | 无旧变量的配置通过，回归消息事务、文件 RPC 与受限数据库就绪 | [详情](docs/bugfix/BugFix-20261130-retired-im-billing.md) |
| 2026-11-30 | BF-20261130-17 | 兼容 IM 仍暴露旧匹配和助手入口 | Wire2 / HTTP / 仓储 | 上游功能仍注册，PostgreSQL 仓储依赖未建表的编译占位 | 两种网关确认退役状态，HTTP 404，旧 Scylla 快照数据保持可读写 | [详情](docs/bugfix/BugFix-20261130-retired-im-matchmaking.md) |
| 2026-11-30 | BF-20261130-18 | 兼容 IM 仍受理退役的预密钥和秘密聊天 RPC | Wire2 / IM | 兼容网关继续注册两个旧加密处理器 | 两种网关拒绝旧方法并验证 SDK 私聊补差与证书 P2P | [详情](docs/bugfix/BugFix-20261130-retired-im-legacy-encryption.md) |
| 2026-11-30 | BF-20261130-19 | 离线外推终态追踪丢失父上下文 | IM 外推 / OpenTelemetry | Tokio 后台派发未继承入队 span 与订阅器 | 等待失败记录写入后验证入队与终态 span 的 trace ID 一致 | [详情](docs/bugfix/BugFix-20261130-retired-im-legacy-encryption.md#外推追踪回归) |
| 2026-11-30 | BF-20261130-20 | 兼容 IM 仍注册旧机器人、贴纸和 GIF 方法 | Wire2 / IM | 六个旧模块和通用消息路由仍安装旧处理器 | 真实待认证连接确认退役错误，私聊、会话欢迎消息与通用反应继续通过 | [详情](docs/bugfix/BugFix-20261130-retired-im-animation-and-bots.md) |
| 2026-11-30 | BF-20261130-21 | 兼容 IM 暴露旧 Feed 和联系人占位入口 | Wire2 / HTTP / 仓储 | 旧路由仍安装，媒体事务后仍写 Feed 关联 | 验证退役状态、媒体前置拒绝和快照历史数据保留 | [详情](docs/bugfix/BugFix-20261130-retired-im-feed-contact-stubs.md) |
| 2026-11-30 | BF-20261130-22 | 控制台仍展示已退役 IM 功能 | 菜单同步 / 租户导航 | 种子及已保存菜单仍指向退役入口 | 验证新种子、全局及租户导航过滤与旧记录可查 | [详情](docs/bugfix/BugFix-20261130-retired-im-console-menus.md) |
| 2026-11-30 | BF-20261130-23 | IM RPC 验收仍引用迁移前证据 | Wire2 / RPC 清单 / 可观测性 | 旧方法覆盖不全，验收引用上游路径，TTL 夹具创建旧表 | 恢复平台证据合同，复验退役编号、会话事务及告警 | [详情](docs/bugfix/BugFix-20261130-im-platform-rpc-evidence.md) |
| 2026-11-30 | BF-20261130-24 | 兼容 IM 仍暴露旧频道和论坛入口 | Wire2 / HTTP / 租户导航 | 旧 registrar、通用注册和兜底仍安装对应方法 | 检查完整退役编号、HTTP 404、已有菜单过滤与保留的消息链路 | [详情](docs/bugfix/BugFix-20261130-retired-im-channel-forum-routes.md) |
| 2026-11-30 | BF-20261130-25 | 兼容 IM 仍加载退役社交仓储，Scylla 快照重写丢失旧扩展字段 | IM 仓储 / Scylla 共享快照 | 已退役对象仍使用窄类型反序列化 | 旧快照扩展字段、新快照滚动兼容及 PostgreSQL 历史行回归 | [详情](docs/bugfix/BugFix-20261130-retired-im-social-storage.md) |
| 2026-11-30 | BF-20261130-26 | 释放排序和离线投递组件后后台任务仍运行 | IM 投递与租户 RPC | 释放 JoinHandle 让周期任务继续持有旧状态 | 迁入共享 crate，回归停止、离线恢复与宿主范围 | [详情](docs/bugfix/BugFix-20261130-im-routing-worker-ownership.md) |
| 2026-11-30 | BF-20261130-27 | 释放兼容路由后队列清理仍占用旧状态 | IM 消息路由 | 周期任务独立于路由对象继续运行 | 共享路由拥有清理任务，验收到期回收、角色去重及频道范围 | [详情](docs/bugfix/BugFix-20261130-im-message-router-ownership.md) |
| 2026-11-30 | BF-20261130-28 | 首条兼容角色通知搁置，失败重试丢包 | IM 排序与投递 | 首条等待后续输入，重试在标记尝试后错误检查退避 | 即时去重投递、退避到期后复用原应用和更新位置 | [详情](docs/bugfix/BugFix-20261130-im-role-notification-retry.md) |
| 2026-11-30 | BF-20261130-29 | 兼容通知在接收端恢复后仍等待显式重投 | IM 路由 / Wire2 同步门禁 | 正常运行缺少到期队列处理任务 | 仅对原应用可推送连接重试凭据绑定的原更新包 | [详情](docs/bugfix/BugFix-20261130-im-notification-ready-retry.md) |
| 2026-11-30 | BF-20261130-30 | 设备 ACK 重试遗漏已确认队列项 | 兼容 Wire2 / Updates | 游标提交后清理失败，重复确认跳过删除 | 重试清理旧记录，保留游标之后的记录，重复重试幂等 | [详情](docs/bugfix/BugFix-20261130-im-delivery-ack-cleanup-retry.md) |
| 2026-11-30 | BF-20261130-31 | 清理任务状态写入失败仍执行删除 | Updates 保留清理 | 协调器忽略 `Running` 写入错误 | 跳过该任务，保持同批任务推进，下一轮处理仍为待处理的任务 | [详情](docs/bugfix/BugFix-20261130-im-cleanup-start-state.md) |
| 2026-11-30 | BF-20261130-32 | 清理任务被重复领取，失败重试无法推进 | Updates 保留清理 / PostgreSQL / 内存 | 无条件写入状态，重试复用已存在任务的插入接口 | 两协调器只执行一次，重复入队保留状态，重试次数写入并限制 | [详情](docs/bugfix/BugFix-20261130-im-cleanup-attempts.md) |
| 2026-11-30 | BF-20261130-33 | ScyllaDB 清理状态切换跨分区搬行 | Updates 清理 / ScyllaDB | 旧表用状态作为分区键 | 回填到按任务 ID 定位的行，领取与重试用轻量事务 | [详情](docs/bugfix/BugFix-20261130-im-scylla-cleanup-row.md) |
| 2026-11-30 | BF-20261130-34 | 受限账号无法使用 PostgreSQL 死信仓储 | Updates / PostgreSQL | 运行期建表，写入缺少租户事务 | 读取迁移表，校验租户绑定、事务内 worker 角色和撤销 | [详情](docs/bugfix/BugFix-20261130-im-dead-letter-postgres.md) |
| 2026-11-30 | BF-20261130-35 | 两个 worker 重复重放同一条死信 | Updates / 死信重放 | 状态更新只按记录 ID 写入 | 双连接条件领取、期限接管和旧结果拒绝 | [详情](docs/bugfix/BugFix-20261130-im-dead-letter-replay-claim.md) |
| 2026-11-30 | BF-20261130-36 | 独立 IM 镜像构建缺少 RLS 豁免清单 | 独立镜像 / 迁移 | Docker 构建上下文遗漏编译时嵌入的 JSON | 将文件纳入构建上下文和 CI 触发路径 | [详情](docs/bugfix/BugFix-20261130-im-image-rls-context.md) |
| 2026-11-30 | BF-20261130-37 | Redis 配置中心漏收同进程变更，释放后仍订阅 | IM Updates / Redis | 来源标识碰撞，监听线程持有强发送端 | 单次本地通知、其他中心收到变更、释放后 watcher 和 Redis 订阅关闭 | [详情](docs/bugfix/BugFix-20261130-im-redis-config-subscriptions.md) |
| 2026-11-30 | BF-20261130-38 | Updates 死信 ID 会在不同副本间冲突 | IM Updates / 死信 | 秒级时间和每进程序号组合成主键 | 新死信用 UUID，历史 ID 保持可查 | [详情](docs/bugfix/BugFix-20261130-im-dead-letter-id-scope.md) |
| 2026-11-30 | BF-20261130-39 | 设备 SEQ 缺少生产者时事件丢失 | IM Updates / 设备队列 | 在校验生产者前领取事件，重试返回重复成功 | 依赖校验前置，死信重投保留原 ID 并只发布一次 | [详情](docs/bugfix/BugFix-20261130-im-device-seq-missing-producer.md) |
| 2026-11-30 | BF-20261130-40 | QTS 已确认但清理任务在重试中遗漏 | IM Updates / QTS 清理 | 仅在水位前进时入队，RPC 忽略存储错误 | 同水位重试补齐任务，已清理位置无需重排 | [详情](docs/bugfix/BugFix-20261130-im-qts-cleanup-retry.md) |
| 2026-11-30 | BF-20261130-41 | 设备 SEQ 缺少明确目标时会广播 | IM WebSocket / Redis / 外推 | 设备事件沿用普通广播规则 | 拒绝空目标、广播值及队列设备冲突，仅向合法设备投递 | [详情](docs/bugfix/BugFix-20261130-im-device-seq-push-target.md) |
| 2026-11-30 | BF-20261130-42 | Redis 同伴停机遗留本机投递 | IM Redis 转发 / 生命周期 | 取消订阅无法停止已启动的同步发送 | 停止 Redis 收发并等待已开始投递，再清理连接 | [详情](docs/bugfix/BugFix-20261130-im-redis-peer-shutdown.md) |
| 2026-11-30 | BF-20261130-43 | 协议服务停机后旧轮询任务仍可运行 | IM Updates / 生命周期 | 周期任务丢弃句柄，共用可重置的运行标记 | 启停串行，每轮任务先停止轮询再等待当前批次 | [详情](docs/bugfix/BugFix-20261130-im-periodic-worker-shutdown.md) |
| 2026-11-30 | BF-20261130-44 | 首次外推可接收范围不匹配的设备目标 | IM Updates / 外推 | 派发器只复核已知租户 | 按应用、账号和设备复核解析结果，再查询在线状态及领取发送 | [详情](docs/bugfix/BugFix-20261130-im-external-push-dispatch-scope.md) |
| 2026-11-30 | BF-20261130-45 | 重试可向同版本端点的错误设备发送 | IM 外推重试 | 旧 worker 只复核端点版本和已知租户 | 复核原应用、账号、设备、租户和供应商后再发送 | [详情](docs/bugfix/BugFix-20261130-im-push-retry-target-scope.md) |
| 2026-11-30 | BF-20261130-46 | 网关停机早于外推重试写回 | IM 外推重试 / 生命周期 | 宿主只发送停止信号，重试批次继续运行 | 在领取前检查停机并等当前任务写回后断开投递 | [详情](docs/bugfix/BugFix-20261130-im-push-retry-shutdown.md) |
| 2026-11-30 | BF-20261130-47 | Updates 后台维护未纳入网关停机等待 | IM 死信重放 / 清理 | 宿主释放停止发送端后继续关闭，批次内继续领取 | 共享任务句柄负责停止领取及等待写回 | [详情](docs/bugfix/BugFix-20261130-im-maintenance-shutdown.md) |
| 2026-11-30 | BF-20261130-48 | IM 在线撤销回执有时错过当前轮询 | OAuth worker / PostgreSQL 通知 | 空闲套接字读取时已提交通知可能仍在传输 | 专用监听连接先完成往返，复核已完成作业后发布 | [详情](docs/bugfix/BugFix-20261130-im-revocation-listener-sync.md) |
| 2026-11-30 | BF-20261130-49 | 兼容网关关闭时设备端点失效事件仍在派发 | IM 推送端点 / outbox | 网关发出停止信号后继续关闭，未等待当前批次 | 共享任务停止轮询，并在关停前等待派发与租约写回 | [详情](docs/bugfix/BugFix-20261130-im-endpoint-outbox-shutdown.md) |
| 2026-11-30 | BF-20261130-50 | P2P 吊销事务乱序提交时兼容网关漏发 | IM P2P / Wire2 | 网关只读取大于已发送 ID 的事件，较小 ID 可能稍后提交 | 共用近期事件回扫和按应用去重 | [详情](docs/bugfix/BugFix-20261130-p2p-revocation-commit-order.md) |
| 2026-11-30 | BF-20261130-51 | 独立网关缺少在线同步维护 | IM 信封 v2 / Wire2 恢复 | 每小时活动刷新和过期恢复清理仅由兼容网关启动 | 两种网关接入 `mp-im` 共用任务 | [详情](docs/bugfix/BugFix-20261130-im-online-envelope-maintenance.md) |
| 2026-11-30 | BF-20261130-52 | P2P 通话清理等待其他事务持有的行锁 | IM 网关 / PostgreSQL | 宿主清理无单批上限，遇到并发写入会阻塞 | 两种网关和平台 worker 共用有上限的跳锁清理 | [详情](docs/bugfix/BugFix-20261130-p2p-call-expiry-batches.md) |
| 2026-11-30 | BF-20261130-53 | 独立网关业务 RPC 缺少频控与审计 | Wire2 / 独立 IM 网关 | 业务处理器直接接入一元 RPC 服务 | 两种入口使用共享注册表、窗口和审计实现 | [详情](docs/bugfix/BugFix-20261130-standalone-im-rpc-policy.md) |
| 2026-11-30 | BF-20261130-54 | 独立网关压测缺少服务端观测且 Auth 提前限流 | IM 压测 / 独立进程 | 原观测在兼容入口，回环 Auth 夹具使用默认窗口 | 按需采集设备和入队日志，压测夹具按设备数配置 Auth 窗口 | [详情](docs/bugfix/BugFix-20261130-standalone-im-load-telemetry.md) |
| 2026-11-30 | BF-20261130-55 | G3 可能验证 Auth 指向的旧入口 | IM 部署 / Auth | 使用凭据前未比对部署声明的 WSS 地址 | 握手前校验双方凭据的目标地址，成功回执记录入口 | [详情](docs/bugfix/BugFix-20261130-g3-expected-im-endpoint.md) |
| 2026-11-30 | BF-20261130-56 | 独立 IM 接入方无法复用首同步消费逻辑 | IM 首次同步 / worker | 事件校验、幂等键及钩子调度由平台队列适配器实现 | 迁入 `mp-im`，平台继续提供任务租约和重试 | [详情](docs/bugfix/BugFix-20261130-im-device-ready-shared.md) |
| 2026-11-30 | BF-20261130-57 | Redis 恢复后原 IM 网关未重新登记 | IM 共享集群注册 / 心跳 | 启动失败时固定使用内存注册表，断开后保留旧连接 | 原注册表用心跳恢复共享登记并保留现有分片归属 | [详情](docs/bugfix/BugFix-20261130-im-redis-registry-recovery.md) |
| 2026-11-30 | BF-20261130-58 | 兼容内存 Updates 共享不同宿主的账号位置和队列 | IM 账号 PTS/SEQ | 账号状态与 PTS 队列只用账号 ID | 分配、写入、消费及补差使用应用与账号组合 | [详情](docs/bugfix/BugFix-20261130-im-legacy-account-scope.md) |
| 2026-11-30 | BF-20261130-59 | 兼容内存频道更新落入默认宿主 | IM 频道 PTS / 补差 | 直写和消费者调用默认应用队列，远端事件未推进频道位置 | 按事件的应用与频道写入队列并单调推进 PTS | [详情](docs/bugfix/BugFix-20261130-im-legacy-channel-scope.md) |
| 2026-11-30 | BF-20261130-60 | 兼容消费者记录远端更新后 QTS 仍为零 | IM 设备 QTS / 补差 | 远端事件只进入本机队列 | 同一应用、账号和设备的队列写入后单调推进本机 QTS | [详情](docs/bugfix/BugFix-20261130-im-legacy-qts-watermark.md) |
| 2026-11-30 | BF-20261130-61 | 关闭分发后清单路径跳过通用限流 | HTTP / 小程序分发 | 通用中间件仍将未挂载路径交给清单限流入口 | 清单和启动配额随分发 feature 装配，共享事件限流继续工作 | [详情](docs/bugfix/BugFix-20261130-disabled-manifest-rate-limit.md) |
| 2026-11-30 | BF-20261130-62 | 复用迁移构建缓存时读取已移除的源码路径 | IM 源码迁移 / Cargo 构建 | 构建脚本将编译时的工作区路径嵌入可执行文件 | 执行时读取当前 `CARGO_MANIFEST_DIR` 以定位迁移文件 | [详情](docs/bugfix/BugFix-20261130-migrations-build-relocation.md) |
| 2026-11-30 | BF-20261130-63 | 两种 IM 网关联合构建时 Redis 参数不匹配 | IM 宿主 / Cargo features | Cargo 合并共享库 feature，调用者仍按自身 feature 传参 | 兼容宿主通过固定的本地限流和 PostgreSQL 扫描入口接入 | [详情](docs/bugfix/BugFix-20261130-im-host-feature-unification.md) |
| 2026-12-01 | BF-20261201-01 | 独立 IM 网关拒绝 `initConnection` | Wire2 / 设备资料 | 独立进程缺少 RPC 注册及设备资料仓储 | 注册共享引导处理器和 DH 查询，复用受限 PostgreSQL 仓储 | [详情](docs/bugfix/BugFix-20261201-standalone-im-init-connection.md) |
| 2026-12-01 | BF-20261201-02 | 独立 IM 网关无法回源平台资料 | Wire2 / `users.getFullUser` | 独立进程缺少资料 RPC 注册 | 共用受限昵称查询和协议编码，验证实时更新及宿主隔离 | [详情](docs/bugfix/BugFix-20261201-standalone-im-user-profile.md) |
| 2026-12-01 | BF-20261201-03 | 独立 IM 网关缺少私聊输入状态 | Wire2 / `messages.setTyping` | 独立进程缺少实时 RPC 和 Redis 投递 | 按宿主校验对端，独立队列投递零 SEQ 输入状态 | [详情](docs/bugfix/BugFix-20261201-standalone-im-typing.md) |
| 2026-12-01 | BF-20261201-04 | 源码包 G4 夹具扩大共享 WSS 测试的栈占用 | IM / SDK 集成测试 | G4 进程编排的异步状态内联进共享夹具 | 将 G4 专用 future 放到堆上，在默认栈下复测 P2P 注册与 G4 | [详情](docs/bugfix/BugFix-20261201-im-g4-fixture-stack.md) |
| 2026-12-01 | BF-20261201-05 | 兼容网关恢复后缺少同步会话行 | Wire2 / 信封 v2 | 首次活动写入失败后，兼容入口在跨节点恢复时跳过补写 | 两种入口按已验证授权共用幂等补写和首同步回执释放 | [详情](docs/bugfix/BugFix-20261201-im-resume-sync-activity.md) |
| 2026-12-01 | BF-20261201-06 | Updates 在 broker 流结束后收不到事件 | IM Updates / MQ | 缓存关闭的订阅，持续轮询旧流 | 返回已有批次并在下轮按原消费组重新订阅 | [详情](docs/bugfix/BugFix-20261201-im-mq-subscription-end.md) |
| 2026-12-01 | BF-20261201-07 | 独立 IM 网关停机遗失首次外推结果 | IM 离线推送 / 生命周期 | HTTP 停止后直接取消派发任务 | 关闭输入队列，在关停期限内等待已接收任务写回 | [详情](docs/bugfix/BugFix-20261201-standalone-im-offline-push-drain.md) |
| 2026-12-01 | BF-20261201-08 | IM 源码包的 ScyllaDB 构建缺少 CQL | IM 源码导出 | 迁移目录漏出导出清单 | 随包携带迁移并检验移动后的可选 feature 组合 | [详情](docs/bugfix/BugFix-20261201-im-source-bundle-scylla-cql.md) |
| 2026-12-01 | BF-20261201-09 | ScyllaDB 空库无法启动兼容 IM 宿主 | ScyllaDB 迁移 / Casbin | 版本化 CQL 缺少启动时读取的策略表 | 空 keyspace 迁移后读取策略表，启动包内宿主并验证 WSS 升级 | [详情](docs/bugfix/BugFix-20261201-im-scylla-casbin-migration.md) |
| 2026-12-01 | BF-20261201-10 | ScyllaDB 兼容宿主的 V2 会话初始化失败 | Wire2 / PostgreSQL 授权池 | 网关按主仓储选择会话快照和信封处理器 | 双 SDK 换凭据、在线收发和离线补齐 | [详情](docs/bugfix/BugFix-20261201-im-scylla-envelope-authority.md) |
| 2026-12-01 | BF-20261201-11 | ScyllaDB 兼容宿主无法使用平台 P2P | Wire2 / P2P 持久化 | 已启用平台凭据的网关仍注册内存 P2P 适配器 | 双 SDK 证书注册、离线通话入库、重连拉取及确认 | [详情](docs/bugfix/BugFix-20261201-im-scylla-p2p-authority.md) |
| 2026-12-01 | BF-20261201-12 | ScyllaDB 兼容宿主无法读取规范私聊 | Wire2 / 历史与会话 | V2 历史、会话和已读方法仍访问原生仓储 | 双 SDK 历史分页、通知引用跳转及已读水位 | [详情](docs/bugfix/BugFix-20261201-im-scylla-envelope-reads.md) |
| 2026-12-01 | BF-20261201-13 | ScyllaDB 的源码包联调误用进程内网关 | IM 源码包 / 双 SDK | 包内网关模式只判断 PostgreSQL 用例 | 联调要求包内兼容进程、签名发现和 `packaged-scylla` 回执 | [详情](docs/bugfix/BugFix-20261201-im-scylla-source-runtime.md) |
| 2026-12-01 | BF-20261201-14 | IM 专用宿主仍挂载清单令牌轮换 | IM 迁移 / 小程序分发 | 轮换接口随 `diesel-backend` 注册 | 路由和签名轮换仓储随 `miniapp-distribution` 装配，设备注册沿用原响应 | [详情](docs/bugfix/BugFix-20261201-im-manifest-rotation-boundary.md) |
| 2026-12-01 | BF-20261201-15 | IM 专用宿主仍接收小程序 SDK 事件 | IM 迁移 / 分发分析 | 事件路由、写入服务和专用配额随 `diesel-backend` 装配 | `miniapp-distribution` 控制入口，事件校验迁入 `mp-miniapp` | [详情](docs/bugfix/BugFix-20261201-im-distribution-events-boundary.md) |
| 2026-12-01 | BF-20261201-16 | 并发设备投递批次的序号重叠 | IM L1 队列 | 逐条领号后按首号推算整段 | 共享投递器及缓存租约按批原子预留，四种计数后端支持该契约 | [详情](docs/bugfix/BugFix-20261201-im-delivery-seq-ranges.md) |
| 2026-12-01 | BF-20261201-17 | 设备批次回执可能清理未发送的更新 | IM L1 投递与回执 | 推送只携带首条，回执却指向批次末尾 | 从设备队列重建完整待发范围，修复内存及 ScyllaDB 分页 | [详情](docs/bugfix/BugFix-20261201-im-delivery-batch-ack.md) |
| 2026-12-01 | BF-20261201-18 | 确认后一批会清理尚未发送的前一批 | IM Wire2 回执 | transport ID 只记录末尾位置并触发累计删除 | 持久化帧范围，限定精确删除并保留待重放记录 | [详情](docs/bugfix/BugFix-20261201-im-delivery-ack-ranges.md) |
| 2026-12-01 | BF-20261201-19 | 客户端立即确认时找不到 Wire2 回执 | IM Wire2 套接字 | 发送后才提交 transport ID | 帧编码后先登记回执，仓储失败时保留队列 | [详情](docs/bugfix/BugFix-20261201-im-delivery-ack-registration.md) |
| 2026-12-01 | BF-20261201-20 | 双宿主 G4 回执无法证明连接到指定环境 | IM 验收 / SDK 凭据 | G4 跟随 Auth 返回的 WSS 地址 | 两端在接入前校验预期地址，成功回执记录 WSS | [详情](docs/bugfix/BugFix-20261201-g4-expected-im-endpoint.md) |
| 2026-12-01 | BF-20261201-21 | 独立网关失去数据库权限后仍报告就绪 | IM 网关 / PostgreSQL | 运行探针未复查 worker 角色和 PTS 计数器权限 | 启动和就绪共用授权检查，实库验证丢失与恢复 | [详情](docs/bugfix/BugFix-20261201-im-gateway-database-readiness.md) |
| 2026-12-01 | BF-20261201-22 | 独立网关关闭监听前未发布排空状态 | IM 网关 / 部署 | SIGTERM 直接触发 HTTP 关停 | 就绪与新升级返回 503，已有连接保留处理时间 | [详情](docs/bugfix/BugFix-20261201-im-gateway-shutdown-readiness.md) |
| 2026-12-01 | BF-20261201-23 | PostgreSQL 端点登记结果与回读时间不同 | IM 设备令牌 / PostgreSQL | Linux 时钟带纳秒，数据库存储精度为微秒 | 登记及重新加密先统一时间精度，完整对象回读一致 | [详情](docs/bugfix/BugFix-20261201-im-endpoint-timestamp-precision.md) |
| 2026-12-01 | BF-20261201-24 | 同一租户的策略版本被不同 UUID 写法拆分 | IM Updates / 授权策略 | 消费者按 UUID 原始文本索引版本 | 共享消费者按解析后的 UUID 和应用、账号记录最高版本 | [详情](docs/bugfix/BugFix-20261201-im-policy-uuid-scope.md) |
| 2026-12-01 | BF-20261201-25 | 缓存失效后迟到的旧策略可写回 | IM Updates / 授权策略缓存 | 移除缓存值时丢失已失效的版本 | 按作用域保留最新版本，拒绝旧数据库结果 | [详情](docs/bugfix/BugFix-20261201-im-policy-cache-late-fill.md) |
| 2026-12-01 | BF-20261201-26 | IM 无 Redis 的构建矩阵无法编译设备合同 | F5 CI / 平台设备夹具 | 包内与双进程网关夹具无条件链接 Redis | 按 `redis-cache` 编译进程夹具，显式请求缺少依赖时失败 | [详情](docs/bugfix/BugFix-20261201-im-g2-redis-fixture-boundary.md) |
| 2026-12-01 | BF-20261201-27 | G2 实库合同缺角色、共享队列串扰与源码路径过期 | F5 CI / 设备令牌 / 协议存储 | 合同依赖基准库和共享 keyspace，静态检查指向旧宿主文件 | 每个用例迁移隔离数据库，检查共享观测实现与宿主转发 | [详情](docs/bugfix/BugFix-20261201-im-g2-native-contract-fixtures.md) |
| 2026-12-01 | BF-20261201-28 | 兼容 IM 输入状态按全量设备记录预选目标 | IM Updates / Wire2 | 设备记录缺少应用及在线范围 | 接收节点按应用、账号和正常连接投递，排除发起设备 | [详情](docs/bugfix/BugFix-20261201-im-typing-account-scope.md) |
| 2026-12-01 | BF-20261201-29 | 并行消息测试漏捕 `message.route` span | IM 发送观测测试 | 发送用例共用进程级 tracing callsite 缓存 | 独立进程执行原断言，默认并行 299 项连续通过 10 次 | [详情](docs/bugfix/BugFix-20261201-im-send-tracing-isolation.md) |
| 2026-12-01 | BF-20261201-30 | 频道已读从默认应用分配 PTS | IM 频道已读与差量 | 计数器和入队使用不同应用 | 共享频道处理器统一分区，验证两个 PTS 和差量回放 | [详情](docs/bugfix/BugFix-20261201-im-channel-read-history-scope.md) |
| 2026-12-01 | BF-20261201-31 | 账号内容已读回执使用默认应用 PTS | IM 内容已读和账号差量 | 分配位置时省略连接应用 | 共享处理器统一元数据写入、分配和发布范围 | [详情](docs/bugfix/BugFix-20261201-im-content-read-app-scope.md) |
| 2026-12-01 | BF-20261201-32 | 兼容按 ID 查询漏掉窗口外消息 | IM `messages.getMessages` | 最近查询有数量上限，PostgreSQL 账号查询使用默认应用 | 复用应用索引补查缺失 ID，验证成员范围及 PG17.12 RLS | [详情](docs/bugfix/BugFix-20261201-im-indexed-get-messages.md) |
| 2026-12-01 | BF-20261201-33 | Wire2 宿主清单错误在启动后期才暴露 | IM 启动配置 | 两个入口分开解析，兼容入口用 expect | 共用清单校验，返回清单配置错误及脱敏原因 | [详情](docs/bugfix/BugFix-20261201-im-host-allowlist-startup.md) |
| 2026-12-01 | BF-20261201-34 | IM 核心改动漏触发专用 G2 | F5 CI / 协议与宿主 | 路径过滤逐文件维护，缺少共享库和宿主目录 | 扩展触发目录，运行协议、Redis、RPC 和启动配置合同 | [详情](docs/bugfix/BugFix-20261201-im-g2-trigger-coverage.md) |
| 2026-12-01 | BF-20261201-35 | 兼容文本发送规则只能随宿主复用 | IM 发送 / 迁移 | 请求校验、目标、更新及回执均由兼容宿主持有 | 规则迁入 `mp-im`，兼容宿主注入仓储和提交后接线 | [详情](docs/bugfix/BugFix-20261201-im-legacy-text-send-boundary.md) |
| 2026-12-01 | BF-20261201-36 | 专用 G2 漏查三种 IM 迁移依赖图 | IM 迁移 / CI | 独立网关断言留在停用流程，组合构建和 SDK OAuth 未核验 | 专用门禁检查五种真实生产依赖图及禁止依赖夹具 | [详情](docs/bugfix/BugFix-20261201-im-portable-dependency-gate.md) |
| 2026-12-01 | BF-20261201-37 | 媒体、相册和转发各自在兼容宿主装配回执 | IM 发送 / 迁移 | 对端解析、更新选择及事务结果处理重复 | 共享校验和回执，宿主注入原消息事务及会话更新 | [详情](docs/bugfix/BugFix-20261201-im-legacy-batch-send-boundary.md) |
| 2026-12-01 | BF-20261201-38 | 截图通知协议逻辑留在兼容宿主 | IM 服务消息 / 迁移 | 请求校验、编码和重试回执由宿主实现 | 迁入共享基座并增加数据库幂等回归 | [详情](docs/bugfix/BugFix-20261201-im-legacy-screenshot-send-boundary.md) |
| 2026-12-01 | BF-20261201-39 | 旧加密附件引用处理器留在兼容宿主 | IM 文件协议 / 迁移 | 校验、数值 ID 映射和回执绑定宿主 | 迁入共享处理器，固定旧回执字段并检查三种选择器 | [详情](docs/bugfix/BugFix-20261201-im-legacy-encrypted-file-boundary.md) |
| 2026-12-01 | BF-20261201-40 | 上传时重复解析文件 ID 元数据 | IM 文件协议 / 迁移 | 宿主分别解析标识格式与字段 | 共享投影解析一次，覆盖旧标识和三个二进制版本 | [详情](docs/bugfix/BugFix-20261201-im-file-id-wire-metadata.md) |
| 2026-12-01 | BF-20261201-41 | 上传与下载 RPC 绑定到兼容宿主 | IM 文件协议 / 迁移 | Wire2 请求回执与平台文件服务在同一处理器实现 | 共享上传下载处理器，宿主提供账号和对象存储 | [详情](docs/bugfix/BugFix-20261201-im-file-transfer-boundary.md) |
| 2026-12-01 | BF-20261201-42 | 分片上传四个 RPC 依赖兼容宿主才能注册 | IM 文件协议 / 迁移 | 协议处理与存储会话在同一实现 | 共享分片处理器接收宿主适配器，验证完整生命周期 | [详情](docs/bugfix/BugFix-20261201-im-file-multipart-boundary.md) |
| 2026-12-01 | BF-20261201-43 | 文件访问 RPC 和注册清单由兼容宿主独占 | IM 文件协议 / 迁移 | 文件配置、查重、预签名和确认与平台服务一起注册 | 共享处理器和方法清单，保留鉴权、审计及无数据库回退 | [详情](docs/bugfix/BugFix-20261201-im-file-gateway-boundary.md) |
| 2026-12-01 | BF-20261201-44 | 旧版上传会话共享客户端文件号且完成失败后丢失回执 | IM 文件协议 / 迁移 | 单一客户端文件号全局索引，存储完成前移除会话 | 按租户、应用和账号定位，同一会话串行，完成成功后清理 | [详情](docs/bugfix/BugFix-20261201-im-legacy-upload-scope.md) |
| 2026-12-01 | BF-20261201-45 | Wire2 登出和授权 TTL 的协议逻辑绑定兼容宿主 | IM 账号会话 / 迁移 | 授权坐标、回执编码和持久化由平台处理器一并实现 | 共享 RPC 校验和回执，宿主注入原撤销事务和策略服务 | [详情](docs/bugfix/BugFix-20261201-im-account-session-rpc-boundary.md) |
| 2026-12-01 | BF-20261201-46 | 双存储兼容读路径依赖平台网关实现 | IM 会话历史 / 迁移 | 连接协商和读取选择器在宿主内判定 | 共享层选择对应处理器，宿主注入实际仓储 | [详情](docs/bugfix/BugFix-20261201-im-dual-store-read-router.md) |
| 2026-12-01 | BF-20261201-47 | 兼容账号广播可送达其他应用的同号账号 | IM 广播 / 租户隔离 | 差量使用默认应用，在线投递只按账号筛选 | 应用范围同时约束计数、记账与在线投递 | [详情](docs/bugfix/BugFix-20261201-im-notice-broadcast-scope.md) |
| 2026-12-01 | BF-20261201-48 | 兼容网关可在授权批次写回前返回停机成功 | IM 宿主生命周期 | 后台派发只接收停机广播，未保有可等待句柄 | 共享运行态保有原任务并等待已开始的批次结束 | [详情](docs/bugfix/BugFix-20261201-im-dispatcher-shutdown-drain.md) |
| 2026-12-01 | BF-20261201-49 | 网关重启后 P2P 清理和吊销投递未恢复 | IM 宿主生命周期 | RPC 注册时启动循环，取消停机时取走任务句柄 | 每轮启动登记任务，由共享运行态等待原句柄 | [详情](docs/bugfix/BugFix-20261201-im-p2p-worker-lifecycle.md) |
| 2026-12-01 | BF-20261201-50 | 网关进入停机后仍订阅在线授权事件 | IM 在线授权 | Redis 监听没有收到授权复查的停机广播 | 共用停机信号并等待两种任务退出 | [详情](docs/bugfix/BugFix-20261201-im-online-revocation-shutdown.md) |
| 2026-12-01 | BF-20261201-51 | 兼容搜索索引可接收范围外消息 | IM 搜索隔离 | 搜索实例未绑定应用和账号，重建提前清空索引 | 绑定认证范围，构建成功后原子替换索引 | [详情](docs/bugfix/BugFix-20261201-im-search-scope.md) |
| 2026-12-01 | BF-20261201-52 | 兼容 Updates 把持久设备记录算作在线设备 | IM 在线投递 | 仅按账号扫描无应用和连接状态的设备记录 | 复用本机 Wire2 在线连接目录，按应用和账号筛选并去重 | [详情](docs/bugfix/BugFix-20261201-im-updates-online-device-scope.md) |
| 2026-12-01 | BF-20261201-53 | 释放兼容优化器后监控任务仍持有状态 | IM 宿主生命周期 | 周期任务没有跟随优化器管理 | 共享 `PeriodicTask` 负责最后一个实例释放后的退出 | [详情](docs/bugfix/BugFix-20261201-im-performance-monitor-lifecycle.md) |
| 2026-12-01 | BF-20261201-54 | 旧式频道地址绕过明确应用的频道校验 | IM 路由授权 | HTTP 与授权服务只识别冒号前缀 | 共享频道范围校验识别两个前缀，明确应用的请求要求完整频道地址 | [详情](docs/bugfix/BugFix-20261201-im-channel-authorization-scope.md) |
| 2026-12-01 | BF-20261201-55 | 兼容权限的资源和动作可能被匹配为同一策略 | IM 兼容权限 | 字符串策略键用冒号连接各字段 | 共享集成器按账号、资源和动作比较，诊断沿用原字符串格式 | [详情](docs/bugfix/BugFix-20261201-im-compatibility-policy-key.md) |
| 2026-12-01 | BF-20261201-56 | PostgreSQL 待处理清理队列指标一直为零 | IM Updates 保留清理 | 无上限读取把 `usize::MAX` 转成负的 SQL LIMIT | 指标通过仓储计数，实时调度按任务 ID 幂等提交 | [详情](docs/bugfix/BugFix-20261201-im-cleanup-queue-count.md) |
| 2026-12-01 | BF-20261201-57 | Updates 写入前已经确认 broker 消息 | IM Updates / JetStream | 解码器确认有效帧时业务处理尚未开始 | 有效帧按实际处理结果确认，批内保留原回执对应关系 | [详情](docs/bugfix/BugFix-20261201-im-mq-settlement.md) |
| 2026-12-01 | BF-20261201-58 | PostgreSQL 固定 Updates 日志失败仍占用水位和事件 ID | IM Updates / PostgreSQL | 去重领取、水位与日志分别提交 | 原生 PostgreSQL 将三项写入合并到同一适用范围的事务，失败后重投原 ID | [详情](docs/bugfix/BugFix-20261201-im-postgres-fixed-update-replay.md) |
| 2026-12-01 | BF-20261201-59 | PostgreSQL 受限角色读不到已提交的账号和设备差量 | IM Updates / PostgreSQL | 日志查询缺少事务内租户设置 | 两种 PostgreSQL 适配器共用应用租户事务，拒绝改写连接已固定的租户 | [详情](docs/bugfix/BugFix-20261201-im-postgres-updates-read-scope.md) |
| 2026-12-01 | BF-20261201-60 | 频道补差读取前缺少成员授权 | IM Updates / 频道 | 旧 RPC 仅确认连接是否有账号 | 先检查当前应用的频道和成员，再在租户事务内读取频道 PTS 日志 | [详情](docs/bugfix/BugFix-20261201-im-channel-difference-membership.md) |
| 2026-12-01 | BF-20261201-61 | PostgreSQL 同步 Updates 落库失败仍推进水位 | IM Updates / PostgreSQL | 位置和日志通过独立调用提交，直接追加缺少应用租户设置 | 原生计数下通过同一事务写入位置和日志，两种适配器的直接追加绑定应用租户 | [详情](docs/bugfix/BugFix-20261201-im-postgres-sync-updates-transaction.md) |
| 2026-12-01 | BF-20261201-62 | 设备 SEQ 批次失败后残留队列记录和已用位置 | IM / PostgreSQL 设备队列 | 去重、区间和每条队列分别提交，队列查询缺少应用租户设置 | 原生写入一次提交整批，分区操作同时核对租户与应用 | [详情](docs/bugfix/BugFix-20261201-im-postgres-device-seq-transaction.md) |
| 2026-12-01 | BF-20261201-63 | 重放器把已有设备队列误认为失败批次已完成 | IM / PostgreSQL 设备队列 | 检查设备是否存在任意队列记录或确认水位 | 按源事件 ID 复用原生批次事务，未装配时保持重试 | [详情](docs/bugfix/BugFix-20261201-im-postgres-device-seq-dead-letter-replay.md) |
| 2026-12-01 | BF-20261201-64 | 已提交的设备批次丢失在线通知 | IM / PostgreSQL 设备队列 | 事件去重与队列已提交，但缺少待发布区间及总线确认 | 随事务保存区间，同一通知由共享工作器确认后清除 | [详情](docs/bugfix/BugFix-20261201-im-postgres-device-seq-notification.md) |
| 2026-12-01 | BF-20261201-65 | 关闭等待中断后跳过最后一次资源清理 | IM / 协议生命周期 | 宿主清理之前已标记停止 | 共享生命周期等周期任务和宿主清理结束后才允许重启 | [详情](docs/bugfix/BugFix-20261201-im-protocol-shutdown-cycle.md) |
| 2026-12-01 | BF-20261201-66 | 兼容批量撤回的通知未按会话拆分 | IM / 账号补差 | 通过近期页和会话快照找接收人，复用完整请求 ID | 依据已删除的存储记录按账号及会话分发，并按各自数量推进 PTS | [详情](docs/bugfix/BugFix-20261201-im-legacy-delete-fanout-scope.md) |
| 2026-12-01 | BF-20261201-67 | 私聊回复混入其他会话并遗漏入站消息 | IM / `messages.getReplies` | 单向按收件人加载最近消息 | 按应用、私聊双方和父消息筛选，PostgreSQL 在分页前执行完整条件 | [详情](docs/bugfix/BugFix-20261201-im-private-replies-scope.md) |
| 2026-12-01 | BF-20261201-68 | 私聊讨论的消息和回执位置超出当前会话 | IM / `messages.getDiscussionMessage` | 单向按收件人读取，回执依赖同一错误结果 | 双向读取应用内的父消息与回复，按筛选后的页计算回执 | [详情](docs/bugfix/BugFix-20261201-im-private-discussion-scope.md) |
| 2026-12-01 | BF-20261201-69 | 私聊近期位置与未读提及混入其他会话 | IM / 兼容历史查询 | 按单个收件人加载近期记录 | 先取当前应用的双方记录，再应用共享分类与分页 | [详情](docs/bugfix/BugFix-20261201-im-private-filtered-history.md) |
| 2026-12-01 | BF-20261201-70 | 私聊浏览和回复计数包含其他会话 | IM / `messages.getMessagesViews` | 按单个收件人加载候选并汇总回复 | 以双方的授权近期记录读取三类计数，保留请求顺序与重复项 | [详情](docs/bugfix/BugFix-20261201-im-private-view-counts.md) |
| 2026-12-01 | BF-20261201-71 | 完整群资料沿用未指定应用的成员和群查询 | IM / `messages.getFullChat` | 授权与分页未绑定连接应用，PostgreSQL 显式应用查询缺少租户事务 | 三类读取复用应用范围和租户事务，群资料回执迁入 `mp-im` | [详情](docs/bugfix/BugFix-20261201-im-full-chat-app-scope.md) |
| 2026-12-02 | BF-20261202-01 | 群消息发送和撤回使用其他应用的群成员 | IM / 兼容群消息 | 成员授权和接收者分页缺少生效应用 | 用写入消息和 Updates 的同一应用授权并选择接收者 | [详情](docs/bugfix/BugFix-20261202-im-group-fanout-app-scope.md) |
| 2026-12-02 | BF-20261202-02 | 兼容转发缺少来源群和目标群的成员检查 | IM / `messages.forwardMessages` | 解析两个对端后直接构造写入计划 | 在连接应用中授权每个涉及的群，拒绝后无消息、PTS 和 outbox | [详情](docs/bugfix/BugFix-20261202-im-group-forward-app-scope.md) |
| 2026-12-02 | BF-20261202-03 | 兼容手动未读标记跨应用串读 | IM / 会话标记 | 账号共用隐私规则列表，群和频道授权缺少应用范围 | 按应用及账号授权并独立写入单条标记，保留默认应用历史标记 | [详情](docs/bugfix/BugFix-20261202-im-dialog-unread-app-scope.md) |
| 2026-12-02 | BF-20261202-04 | 兼容置顶列表附带错误会话的顶部消息 | IM / `messages.getPinnedDialogs` | 顶部消息只按单一收件人取最近记录，群和频道资料按裸 ID 读取 | 按当前应用授权，再用双方和精确顶部位置从会话取消息 | [详情](docs/bugfix/BugFix-20261202-im-pinned-dialog-scope.md) |
| 2026-12-02 | BF-20261202-05 | 兼容置顶写入缺少群和频道授权 | IM / 兼容置顶 | 写入前未校验成员，按对端更新可能触及其他所有者 | 先校验全部请求对端并按目标快照写入，PG 重排事务回滚 | [详情](docs/bugfix/BugFix-20261202-im-pin-write-scope.md) |
| 2026-12-02 | BF-20261202-06 | 批量文件夹请求失败后留下先前修改 | IM / `folders.editPeerFolders` | 逐项解析并立即写入，群和频道缺少应用内授权 | 整批预检，限定快照批量提交，再发布 Updates | [详情](docs/bugfix/BugFix-20261202-im-folder-batch-scope.md) |
| 2026-12-02 | BF-20261202-07 | 兼容会话列表计入不可见的群 | IM / `messages.getDialogs` | 依据共享快照总数并提前截断页 | 按应用内成员资格筛选，使用同一可见集合计数和分页，再加载页内消息 | [详情](docs/bugfix/BugFix-20261202-im-dialog-list-scope.md) |
| 2026-12-02 | BF-20261202-08 | 指定私聊的顶部消息取到了第三方记录 | IM / `messages.getPeerDialogs` | 旧连接按收件人取最近消息 | 两种连接按当前应用和双方筛选后再选顶部，兼容旧编号和空会话 | [详情](docs/bugfix/BugFix-20261202-im-peer-dialog-head-scope.md) |
| 2026-12-02 | BF-20261202-09 | 收藏会话选择器按裸 ID 匹配同号群和频道 | IM / 收藏会话 | 父对端只过滤同类分支，列表游标忽略应用和活动顺序 | 验证当前应用及类型，以可见列表顺序定位游标，显式读取保留请求顺序 | [详情](docs/bugfix/BugFix-20261202-im-saved-dialog-scope.md) |
| 2026-12-02 | BF-20261202-10 | 复用 Cargo 目标目录时迁移清单引用已移动的源码 | IM 源码迁移 / Cargo 缓存 | 生成清单和输入监听保存绝对目录 | 编译时按当前清单目录解析迁移和 RLS 文件，监听使用相对路径 | [详情](docs/bugfix/BugFix-20261202-migration-embedding-cache.md) |
| 2026-12-02 | BF-20261202-11 | 双宿主 SDK 在源码包验收中打开 IM 返回 1002 | IM 源码包 / G4 夹具 | 测试宿主缺少 `miniapp-sdk-oauth` | 测试构建特性、导出路由边界及本机双 SDK 进程合同 | [详情](docs/bugfix/BugFix-20261202-im-g4-fixture-sdk-oauth.md) |
| 2026-12-02 | BF-20261202-12 | 按 ID 查询仍可读已退出群或频道中的发送记录 | IM 兼容消息查询 | 近期发送记录和应用索引未统一成员检查 | 近期与索引回归、受限 PostgreSQL 角色下的成员撤销及同号异应用记录 | [详情](docs/bugfix/BugFix-20261202-im-message-lookup-membership.md) |
| 2026-12-02 | BF-20261202-13 | 非默认应用的兼容查消息漏掉旧私聊 | IM 兼容消息查询 / PostgreSQL | 最近账号查询按默认应用，旧消息仅在元数据存 ID | 应用 401 的旧 ID、异租户同 ID、无关私聊及租户谓词 | [详情](docs/bugfix/BugFix-20261202-im-legacy-account-message-lookup.md) |
| 2026-12-02 | BF-20261202-14 | ScyllaDB 近期窗口可被其他应用记录挤占 | IM 兼容消息查询 / ScyllaDB | 按全局账号截断后才筛选应用 | 跨应用限额、自发消息去重和仅元数据 ID 的 CQL 合同 | [详情](docs/bugfix/BugFix-20261202-im-scylla-recent-account-window.md) |
| 2026-12-02 | BF-20261202-15 | 选择 NATS 端点派发后独立网关丢失离线初推 | IM 独立网关 / 离线推送 | 首次推送和重试任务共用本地端点结算开关 | 本机双网关、真实 PostgreSQL/Redis 及首次推送停机合约 | [详情](docs/bugfix/BugFix-20261202-standalone-im-offline-broker.md) |
| 2026-12-02 | BF-20261202-16 | 兼容资料查询跨出已授权宿主范围 | Wire2 / `users.getFullUser` | 平台资料未命中后继续查找旧账号映射 | 由已验证的平台绑定选定资料路径，覆盖 404 和旧账号兼容 | [详情](docs/bugfix/BugFix-20261202-im-platform-profile-fallback.md) |
| 2026-12-02 | BF-20261202-17 | 平台会话可进入旧账号操作 | Wire2 / 资料修改、用户名、软删除 | 兼容处理器只区分登录与未登录 | 在旧账号目录访问前核对分发身份，保持旧账号回执 | [详情](docs/bugfix/BugFix-20261202-im-legacy-account-boundary.md) |
| 2026-12-02 | BF-20261202-18 | 兼容相片入口缺少身份与记录所有权校验 | Wire2 / `photos.*` | 平台会话沿用旧目录，联系人相片写入直接选择目标账号 | 平台调用返回 501，非本人的公开头像修改返回 403 | [详情](docs/bugfix/BugFix-20261202-im-legacy-avatar-boundary.md) |
| 2026-12-02 | BF-20261202-19 | 平台会话收到旧临时密码兼容回包 | Wire2 / `account.getTmpPassword` | 旧处理器仅判断请求已经认证 | 在生成兼容回包前根据会话绑定返回 501 | [详情](docs/bugfix/BugFix-20261202-im-legacy-tmp-password-scope.md) |
| 2026-12-02 | BF-20261202-20 | 回退目录测试要求重新注册已退役论坛方法 | IM / 兼容 RPC 回退清单 | 测试按 unsupported 状态计数，遗漏 Wire2 退役表 | 回退目录完整性测试按共享退役表确定应注册方法 | [详情](docs/bugfix/BugFix-20261202-im-retired-fallback-inventory.md) |
| 2026-12-02 | BF-20261202-21 | 小程序独立宿主缺少反向依赖门禁 | 平台构建 / IM 源码导出 | 原门禁只核对平台包存在，导出保留种子 ZIP 依赖 | 真实双向依赖图、模拟边拒绝、本机分发与锁定导出 | [详情](docs/bugfix/BugFix-20261202-miniapp-im-build-boundary.md) |
| 2026-12-02 | BF-20261202-22 | Web 应用会话重连漏掉离线 IM 消息 | SDK WASM / 差量同步 | 重连创建内存存储，首次差量重置游标 | Chrome 同票据重连补齐五条，验证回调与历史位置 | [详情](docs/bugfix/BugFix-20261202-wasm-app-im-reconnect.md) |
| 2026-12-02 | BF-20261202-23 | 浏览器桥目录在启用受信请求后验证失败 | Web 宿主桥 / 验收 | 成功样本指定了未许可的域名，夹具缺少授权和 HTTPS 服务 | Chrome 真 worker 核对 Bearer、3416、授权 scope 及按构建与票据判定的桥行为 | [详情](docs/bugfix/BugFix-20261202-browser-bridge-catalog-request.md) |
| 2026-12-02 | BF-20261202-25 | Android NDK 不完整导致 Harmony 构建提前退出 | SDK 工具链 | 共享环境脚本在严格模式下把找不到可选编译器当成命令失败 | Bash 与 zsh 验证，OHOS 双 ABI 链接和宿主测试通过 | [详情](docs/bugfix/BugFix-20261202-ohos-optional-android-toolchain.md) |
| 2026-12-02 | BF-20261202-F7-01 | Android 宿主仪器测试启动或安装未就绪 | F7 / Android demo | Runner 未打包，冷启动未等 Activity，旧 AVD 分区不足 | Gradle 设备 XML 2 项通过和真实双宿主 IM | [详情](docs/bugfix/BugFix-20261202-f7-android-demo-test-start.md) |
| 2026-12-02 | BF-20261202-F7-02 | Android 壳无法编译 Dimina 2.4 元数据 | F7 / Android SDK | Dimina AAR 由 Kotlin 2.4 编译，Android SDK 仍用 1.9 | 独立 Java 适配模块、Debug 与 Release 测试、Release AAR | [详情](docs/bugfix/BugFix-20261202-f7-android-dimina-metadata.md) |
| 2026-12-02 | BF-20261202-F7-03 | 原生桥拒绝丢失错误详情 | F7 / UniFFI | 旧的平面错误只保留通用文本 | Rust、实际 Swift FFI 与 Android 回调验证规范错误 | [详情](docs/bugfix/BugFix-20261202-f7-native-bridge-error-details.md) |
| 2026-12-02 | BF-20261202-F7-04 | Android 原生宿主桥初始化失败或超时 | F7 / JNI 与 Kotlin 协程 | JNI 包名不符，Java 恢复路径缺少调度器 | API 34 ARM64 双 Dimina 容器实际执行 BD-03 | [详情](docs/bugfix/BugFix-20261202-f7-android-native-bridge-start.md) |
| 2026-12-02 | BF-20261202-F7-ANDROID-01 | Android 重开 Dimina 容器时恢复旧入口 | F7 / Android SDK | Android 最近任务持有已关闭容器的 Intent | API 34 ARM64 同一小程序重开、新票据、拒绝与卸载 | [详情](docs/bugfix/BugFix-20261202-f7-android-launch-task-history.md) |
| 2026-12-02 | BF-20261202-HARMONY-01 | Harmony NAPI 把异步设备签名响应当成无效参数 | F7 / Harmony 设备签名 | Port 回调只识别同步字符串，Promise 被拒绝为 1001 | 实际 Node NAPI 与 Rust 验签，拒绝、超时、关闭和双 ABI 链接 | [详情](docs/bugfix/BugFix-20261202-harmony-async-device-sign.md) |
| 2026-12-02 | BF-20261202-F7-ANDROID-02 | Android 无离线启动授权时丢失 9001 | F7 / UniFFI 与 Android SDK | 平面错误丢弃 Rust 核心的数字平台码 | 原生 Rust、Swift UniFFI 与 Android JVM 核对 9001 和非平台错误 | [详情](docs/bugfix/BugFix-20261202-f7-android-launch-offline-code.md) |
| 2026-12-02 | BF-20261202-F7-IOS-01 | iOS 冷启动拒绝分发清单 | 分发服务 / DiminaKit | 清单的空入口不满足 iOS 解析条件 | PostgreSQL 稳定与候选入口、Android 兼容及真服务端回归 | [详情](docs/bugfix/BugFix-20261202-f7-ios-manifest-path.md) |
| 2026-12-02 | BF-20261202-HARMONY-02 | Harmony 安全存储替换中断时旧值丢失 | F7 / Harmony SecureStorage | 删除和新增分为两次系统调用 | API 12 夹具验证故障写入返回 9020、保留旧值和重试成功 | [详情](docs/bugfix/BugFix-20261202-harmony-asset-replacement.md) |
| 2026-12-02 | BF-20261202-F7-ANDROID-03 | Dimina DEBUG 日志写出完整启动票据 | F7 / Android 宿主打包 | QuickJSEngine 直接打印 `firstRender.query` | API 34 BR-08、日志计数与 APK DEX 核验 | [详情](docs/bugfix/BugFix-20261202-f7-android-dimina-launch-log.md) |
| 2026-12-02 | BF-20261202-HARMONY-03 | Harmony 扩展派发沿用注册时的旧 App ID | F7 / Harmony Dimina 桥 | 处理器捕获初始 App ID | Dimina 1.8.0 派发连真实 NAPI/Rust 核对 1302、嵌套转换与订阅 | [详情](docs/bugfix/BugFix-20261202-harmony-ext-app-scope.md) |
| 2026-12-02 | BF-20261202-HARMONY-04 | Harmony 冷启动拒绝分发清单 | 分发服务 / Harmony Dimina | 已登记 Harmony 设备收到空入口 | PostgreSQL 清单合同核对发布入口、Android 兼容及令牌边界 | [详情](docs/bugfix/BugFix-20261202-f7-harmony-manifest-path.md) |
| 2026-12-02 | BF-20261202-F7-ANDROID-04 | Android 下架拒绝未写入离线启动缓存 | F7 / SDK 启动缓存 | Android Rust 标准文件锁返回 Unsupported | API 34 ARM64、签名分发与 PG17 的 E-HOST-02 | [详情](docs/bugfix/BugFix-20261202-f7-android-launch-cache-lock.md) |
| 2026-12-02 | BF-20261202-HARMONY-05 | Harmony 启用 IM 后登出编译失败 | F7 / Rust 执行器 | Wire2 推送清理的异步 RPC 只能在线程固定的执行器上运行 | IM 与无 IM 分别构建，两个实际 Harmony NAPI 宿主在真 WSS 验证退出 | [详情](docs/bugfix/BugFix-20261202-harmony-im-local-runtime.md) |
| 2026-12-02 | BF-20261202-IOS-02 | iOS Iroh 特性切片无法编译 | F7 / Darwin 依赖 | 旧 netdev、netwatch 依赖当前 libc 在 iOS 未导出的类型和常量 | ARM64 模拟器切片编译与符号，独立 IM 导出依赖图 | [详情](docs/bugfix/BugFix-20261202-ios-iroh-darwin-dependencies.md) |
| 2026-12-02 | BF-20261202-FFI-01 | Native UDL 格式错误的特性标记可泄漏声明 | F6 / UniFFI | 解析失败时当作普通注释 | 15 项过滤测试、64 种组合及 Swift 和 Kotlin 生成 | [详情](docs/bugfix/BugFix-20261202-sdk-udl-feature-markers.md) |
| 2026-12-02 | BF-20261202-FFI-02 | 原生 SDK 打包产物包含管理面路径 | F6 / 原生绑定 | 宿主和共享契约调用通用路由前缀函数 | 编译对象对照和压缩包装回归 | [详情](docs/bugfix/BugFix-20261202-native-sdk-management-paths.md) |
| 2026-12-02 | BF-20261202-DART-01 | Dart 打包找不到 Cargo 输出目录中的动态库 | F6 / Dart 发布包 | 复制与验证固定读取 `sdk/target` | 默认、绝对、相对路径及缺失目录的 CLI 回归 | [详情](docs/bugfix/BugFix-20261202-native-sdk-management-paths.md#dart-release-打包) |
| 2026-12-02 | BF-20261202-DART-02 | macOS Dart Release 动态库无法加载 | F6 / Dart 发布包 | Rust 后置裁剪破坏 Mach-O 字符串表对齐 | 捕获裁剪前后的真实库，使用 Apple 链接器裁剪并验证 Dart 加载 | [详情](docs/bugfix/BugFix-20261202-native-sdk-management-paths.md#dart-release-打包) |
| 2026-12-02 | BF-20261202-OAUTH-01 | OAuth 拒绝响应要求授权码且同意引用可明文记录 | F7 / OAuth 契约 | DTO 与服务设计不一致，日志将同意引用识别为普通引用 | 批准和拒绝往返、目录生成及日志脱敏回归 | [详情](docs/bugfix/BugFix-20261202-oauth-consent-contract.md) |
| 2026-12-02 | BF-20261202-OAUTH-02 | 设备挑战核验与删除之间可能读到更新值 | Auth / Redis | 核验旧值后无条件取走当前值 | 原子匹配删除与实际 Redis 并发验证 | [详情](docs/bugfix/BugFix-20261202-oauth-bound-cache-consumption.md) |
| 2026-12-02 | BF-20261202-OAUTH-03 | 设备会话没有 Host Key 签发环境 | Auth / OAuth sandbox | 已验签环境仅保留在签发请求上下文 | PG17 签发 SQL、存量兼容、RLS 与迁移往返 | [详情](docs/bugfix/BugFix-20261202-device-session-host-key-environment.md) |
| 2026-12-02 | BF-20261202-OAUTH-04 | OAuth 授权入口拒绝已登记的开发者客户端 | Auth / OAuth | 授权处理只认派生 SDK 子客户端 | PG17 客户端、环境、redirect、scope、同意需求和签发记录验证 | [详情](docs/bugfix/BugFix-20261202-developer-oauth-authorize.md) |
| 2026-12-02 | BF-20261202-OAUTH-05 | 开发者同意记录无法提交拒绝或批准 | Auth / OAuth | 已生成绑定记录，同意决策路由及签发事务缺失 | 验证设备匹配、一次性消费、部分批准、当前回调和分析事件 | [详情](docs/bugfix/BugFix-20261202-developer-oauth-consent.md) |
| 2026-12-02 | BF-20261202-OAUTH-06 | 首次开发者授权没有进入 webhook 队列 | Auth / Notify | 同意 upsert 缺少首次插入结果和订阅投递 | 验证按环境入队、OpenID 配对、重复批准和事务回滚 | [详情](docs/bugfix/BugFix-20261202-developer-authorization-webhook.md) |
| 2026-12-02 | BF-20261202-OAUTH-07 | 开发者 PKCE 兑换被当成设备表单 | Auth / OAuth | 同一路径仅注册设备凭据处理器 | 验证 Basic、POST、issuer 隔离、精确回调、PKCE 与重放撤销 | [详情](docs/bugfix/BugFix-20261202-developer-oauth-code-exchange.md) |
| 2026-12-02 | BF-20261202-OAUTH-08 | 开发者首代刷新令牌无法轮换 | Auth / OAuth | 机密客户端只处理授权码且缺少当前刷新范围 | 验证范围缩小、重用撤销、存量回填与迁移往返 | [详情](docs/bugfix/BugFix-20261202-developer-oauth-refresh.md) |
| 2026-12-02 | BF-20261202-OAUTH-09 | 含 OpenID 的开发者授权码无法兑换 | Auth / OIDC | 未签发 RS256 身份令牌且授权码没有认证时间 | 验证真实 JWKS、授权及刷新声明、签名失败重试和 Vault 参数 | [详情](docs/bugfix/BugFix-20261202-developer-oidc-id-token.md) |
| 2026-12-02 | BF-20261202-OAUTH-10 | Web 小程序授权走占位桥 | F7 / Web OAuth | 桥未调用开发者授权或宿主同意 UI | Chrome Worker 使用真实 Auth 核对 9003、3412、授权码及兑换 | [详情](docs/bugfix/BugFix-20261202-web-developer-authorize.md) |
| 2026-12-02 | BF-20261202-WEB-03 | WebKit 计时刻度使 BR-06 无法区分亚毫秒耗时 | F7 / Web 桥测试 | 普通页面的时钟按 1 ms 量化 | 跨源隔离实测约 0.02 ms，双引擎各四项 1,000 次性能采样 | [回执](docs/gates/evidence/f7-local-web-bridge-1000/receipt.json) |
| 2026-12-02 | BF-20261202-IOS-03 | Swift P2P 切片链接时选错 SDK | F6 / xcframework 打包 | Cargo 继承调用环境的 SDKROOT 或采用命令行工具默认值 | 四目标 SDKROOT 回归和实际 iOS Simulator Framework 链接 | [详情](docs/bugfix/BugFix-20261202-xcframework-sysroot.md) |
| 2026-12-02 | BF-20261202-F7-ANDROID-05 | Android 宿主 P2P 监听返回网络错误 | F7 / Android Iroh | 宿主未初始化 Android JVM 和应用 Context，Iroh 查 DNS 时触发原生 panic | API 34 实际宿主 RED/GREEN，真实证书直连、失效事件及邮箱重放 | [详情](docs/bugfix/BugFix-20261202-f7-android-p2p-runtime-context.md) |
| 2026-12-02 | BF-20261202-F7-DEMO-01 | 宿主演示无法统一从文件读取分发地址 | F7 / 四端 demo | Web CLI 要求单独提供地址，Swift 与 Harmony 只识别旧字段 | 三端配置 RED/GREEN、Chrome 宿主用例和 94 个演示文件泄漏扫描 | [详情](docs/bugfix/BugFix-20261202-f7-demo-local-profile.md) |
| 2026-12-02 | BF-20261202-F7-JS-01 | 并发 watch 丢首帧或结束事件 | F7 / 小程序 JS 桥 | 回执前事件共享一个缓冲区，满载时静默丢包 | 并发容量、结束、单订阅重建红绿回归和 Chrome 真 worker | [详情](docs/bugfix/BugFix-20261202-f7-early-watch-packets.md) |
| 2026-12-02 | BF-20261202-F3-IM-01 | 单独修改设备证书样本未触发 IM CI | F3 / F5 | 独立门禁的路径过滤缺少样本、验签器与 PostgreSQL 合同 | 路径红绿回归和四种公开证书样本通过回执 | [任务快照](docs/handoff/TASK-SNAPSHOT-2026-12-02-f3-p2p-certificate-fixtures.md) |
| 2026-12-02 | BF-20261202-IM-CI-01 | 兼容网关 RPC 清单在回退注册器抽取后失败 | F5 / RPC 验收 | 清单合同仍在宿主适配器中查找共享目录条目和回退判定 | 检查共享目录及宿主注册次序，保留两项原验收门禁 | [详情](docs/bugfix/BugFix-20261202-im-rpc-fallback-inventory.md) |
| 2026-12-02 | BF-20261202-WASM-CONSOLE-01 | 开发者 WASM 包包含其他控制台路由前缀 | F6 / WASM | 请求管线用通用路由前缀匹配，带入所有分支 | 三产物 strings 扫描与 Chrome 实际请求隔离 | [任务快照](docs/handoff/TASK-SNAPSHOT-2026-12-02-f6-console-wasm.md) |
| 2026-12-02 | BF-20261202-IM-CI-02 | PostgreSQL 作业无法启动 Web 授权合同 | F5 / F7 CI | 干净运行器缺少浏览器依赖和实际宿主制品 | 专用准备步骤和完整授权合同 | [任务快照](docs/handoff/TASK-SNAPSHOT-2026-12-02-f7-web-auth-ci.md) |
| 2026-12-02 | BF-20261202-F6-AUTH-01 | 设备绑定被撤销后宿主收不到令牌刷新通知 | F6 / SDK 凭据 | 映射宿主缓存及刷新回调未接入绑定和续期 | 签名 HTTP 验证单飞通知、同账号换新和原票据有效 | [任务快照](docs/handoff/TASK-SNAPSHOT-2026-12-02-f6-mapped-host-token.md) |
| 2026-12-03 | BF-20261203-F6-AUTH-01 | 原生账号锁定解除后登录失败计数无法累积 | F6 / Auth | 公共 PostgreSQL 触发器用数据库时钟覆盖 `updated_at` | 锁定结束后再次达到 OTP 阈值 | [详情](docs/bugfix/BugFix-20261203-native-login-failure-time.md) |
| 2026-12-03 | BF-20261203-F6-AUTH-02 | 原生设备续期为匿名后仍保留旧应用权限 | F6 / SDK | 设备回执不再含用户，应用绑定和票据仍有效 | 回环合同核对旧句柄、票据失效和匿名发码 | [详情](docs/bugfix/BugFix-20261203-sdk-native-anonymous-device.md) |
| 2026-12-03 | BF-20261203-F6-AUTH-03 | 原生验证码发码持续使用已撤销设备凭据 | F6 / SDK | 发码接口返回 3414 后仍保留该回执 | 显式重试前完成新挑战，使用新凭据发码 | [详情](docs/bugfix/BugFix-20261203-sdk-native-anonymous-device.md#匿名凭据被撤销后的发码重试) |
| 2026-12-03 | BF-20261203-F6-AUTH-04 | 原生账号绑定丢失登录与票据判定 | F6 / UniFFI | 通用绑定把所有平台错误折叠为 ApiError | Swift 与 Kotlin 真实 Auth 验证 1302、9011、原票据继续绑定和注销 | [详情](docs/bugfix/BugFix-20261203-ffi-native-binding-codes.md) |
| 2026-12-03 | BF-20261203-F6-AUTH-05 | 原生宿主首次登录后无法申请 IM 授权 | F6 / UniFFI 与 iOS | 原生构建器缺少受信授权回调，首次打开 IM 返回 3413 | iOS XCUITest 完成 9003 拒绝、重试同意、真实 Wire2 双向私聊与退出 | [详情](docs/bugfix/BugFix-20261203-ffi-native-im-consent.md) |
| 2026-12-03 | BF-20261203-F6-AUTH-06 | Android 原生登录后无法继续首次 IM 授权 | F6 / Android | 演示宿主未安装授权回调并调用静默连接 | API 34 ARM64 复现缺少授权框，实库复验拒绝、取消、同意、双向私聊和退出 | [详情](docs/bugfix/BugFix-20261203-android-native-im-consent.md) |
| 2026-12-03 | BF-20261203-F6-AUTH-07 | Harmony 宿主无法使用平台原生账号 | F6 / C ABI 与 N-API | 实际平台内核只暴露映射账号绑定 | Node 加载真实 N-API，实投验证码注册、口令认证、授权及 Wire2 双向私聊 | [详情](docs/bugfix/BugFix-20261203-harmony-native-account.md) |
| 2026-12-03 | BF-20261203-F6-AUTH-08 | Dart 缺少原生账号入口，Wire2 提前报告历史就绪 | F6 / Dart C ABI 与 IM 同步 | 旧库只接收现成凭据，首轮差量与会话基线提交存在时间差 | Dart 实库、本地 Auth、验证码登录、首轮就绪后历史读取及双向私聊 | [详情](docs/bugfix/BugFix-20261203-dart-native-account.md) |
| 2026-12-03 | BF-20261203-F6-AUTH-09 | Harmony 和 Dart 缺少映射账号缓存与续期回调 | F6 / 共享 C ABI | 映射提供者尚未跨到宿主事件循环 | 两端实库验证 9011、3414、同账号保留和换账号吊销 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-mapped-harmony-dart.md) |
| 2026-12-03 | BF-20261203-F6-AUTH-10 | SDK 重启后无法恢复应用 OAuth 刷新令牌 | F6 / 应用凭据 | 刷新令牌只保存在进程内 | 签名回环合同验证重启恢复、兑换前退役、失败重试和解绑清理 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-app-refresh-storage.md) |
| 2026-12-03 | BF-20261203-F6-AUTH-11 | Harmony 和 Dart 的账号绑定未读取应用凭据库 | F6 / 共享 C ABI | 平台存储端口尚未接入真实 SDK | 实际 N-API 和 Dart VM 验证有效票据读取及解绑和退出清理 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-credential-ports.md) |
| 2026-12-03 | BF-20261203-F6-AUTH-12 | Swift 和 Kotlin 宿主无法安装应用刷新库 | F6 / UniFFI 宿主 | 绑定缺少凭据存储端口，iOS 模拟器还需可用的 Keychain 访问组 | 生成接口和退出回调合同，Android Keystore 与 iOS Keychain 模拟器读写和删除 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-mobile-credential-storage.md) |
| 2026-12-03 | BF-20261203-F7-BRIDGE-01 | 文件、媒体和 P2P 的订阅控制返回 9012 | F7 / 宿主桥 | 事件目录把订阅控制和未交付业务一同禁用 | 签名票据生命周期与 Chrome Dimina worker 的文件、媒体终止包 | [详情](docs/bugfix/BugFix-20261203-f7-extension-watch-lifecycle.md) |
| 2026-12-03 | BF-20261203-F7-BRIDGE-02 | Android 的 Dimina worker 收不到订阅包 | F7 / Android 宿主桥 | 全局 ext 回调缺少 Activity 和可信 appId | API 34 ARM64 的真实 worker 首帧、重复取消、重开和终止 | [详情](docs/bugfix/BugFix-20261203-f7-android-bridge-subscriptions.md) |
| 2026-12-03 | BF-20261203-F7-BRIDGE-03 | Android Dimina 宿主无法交付开发者授权取消 | F7 / Android 宿主授权 | 初始化无法传入已有的可信同意端口 | 真实 Dimina worker 与本机 Auth 核对 S256、拒绝提交及 9003 | [详情](docs/bugfix/BugFix-20261203-f7-android-catalog-consent.md) |
| 2026-12-03 | BF-20261203-F7-BRIDGE-04 | iOS 的 Dimina worker 无法接收订阅事件 | F7 / iOS 宿主桥 | 全局事件回调不含票据及容器身份 | Release XCTest 核对双订阅、重开和旧路由失效 | [详情](docs/bugfix/BugFix-20261203-f7-ios-bridge-stream-route.md) |
| 2026-12-03 | BF-20261203-F7-BRIDGE-05 | iOS 已准入小程序缺少组合宿主的账号与授权入口 | F7 / iOS 宿主桥 | 启动会话保留票据但未提供绑定接口，组合初始化未接入受信授权回调 | Release XCTest 以实际小程序核对全量桥目录、签名账号和 9003 | [详情](docs/bugfix/BugFix-20261203-f7-ios-bridge-catalog.md) |
| 2026-12-03 | BF-20261203-F6-FFI-01 | Apple 绑定生成会使用未过滤或其他构建的接口 | F6 / UniFFI 与 Apple 打包 | Swift 生成读取原始 UDL 或按文件时间选择产物 | 分离 IM 声明、按 Cargo 构建回执取接口，验证切片接口漂移会中止 | [详情](docs/bugfix/BugFix-20261203-uniffi-im-udl-split.md) |
| 2026-12-03 | BF-20261203-F6-FFI-02 | 平台 IM 绑定仍导出上游集成客户端构造入口 | F6 / UniFFI 原生 SDK | 一组 IM 特性同时公开平台会话与旧客户端 | 切分兼容特性，并验证 Swift、Kotlin 和 Android 原生导出 | [详情](docs/bugfix/BugFix-20261203-uniffi-platform-client-entry.md) |
| 2026-12-03 | BF-20261203-F6-FFI-03 | 仅 IM 的原生绑定仍导出群聊和频道命令 | F6 / UniFFI | 生产声明缺少 `im-group` 边界 | 核对 Swift、Kotlin 的 50 个方法及原发行接口的字节一致性 | [详情](docs/bugfix/BugFix-20261203-uniffi-im-group.md) |
| 2026-12-03 | BF-20261203-F6-FFI-04 | 普通原生绑定公开了预留的 E2EE 操作 | F6 / UniFFI | 加密运行时、密钥与文件声明缺少 `e2ee` 门控 | BD-01 五类反向检查、保留 9012 和只读诊断 | [详情](docs/bugfix/BugFix-20261203-uniffi-reserved-e2ee.md) |
| 2026-12-03 | BF-20261203-F6-FFI-05 | 应用授权列表把管理面前缀带入 Android 原生库 | F6 / SDK 成品门禁 | 使用通用 `Surface::prefix()` 时工件包含所有 API 面前缀 | 使用开放面固定前缀和合约路径，重跑 AAR 管理面扫描 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-native-authorization-list.md#原生成品扫描) |
| 2026-12-03 | BF-20261203-F6-AUTH-13 | 用户无法撤销应用的 OAuth 授权 | F6 / Auth | 合约已声明 DELETE，Auth 未挂载实现 | 本机 PG 验证真实 SDK 令牌和同事务回滚、凭据撤销、续签拒绝 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-r1-revocation.md) |
| 2026-12-03 | BF-20261203-F6-AUTH-14 | 原生 SDK 缺少主动撤销和本地令牌清理 | F6 / SDK | 应用 Auth 门面未调用 R1，凭据缓存与服务端撤销缺少协调 | 本机验证 Swift/Kotlin 撤销落库、并发刷新清理及安全存储故障恢复 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-native-r1-revocation.md) |
| 2026-12-03 | BF-20261203-F5-IM-01 | R1 未及时通知在线网关，关闭后仍保留恢复票据 | F5 / Auth 与 Wire2 | 完成触发器和 worker 漏掉 R1，普通断线清理依赖已清空的连接身份 | 同一双连接合同覆盖通知、定时复查、加密终态、旧握手和恢复拒绝 | [详情](docs/bugfix/BugFix-20261203-im-consent-revocation-notification.md) |
| 2026-12-03 | BF-20261203-F3-AUTH-01 | 受限数据库登录访问租户授权接口得到 404 | F3 / 租户控制台 | 旧 Casbin scope 覆盖租户前缀，目录读取缺少 RLS 租户上下文 | 完整路由和受限 PG17 验证授权列表、撤销、回滚及跨租户拒绝 | [详情](docs/bugfix/BugFix-20261203-tenant-console-route-and-directory.md) |
| 2026-12-03 | BF-20261203-F3-AUTH-02 | 控制台短签名密钥未被启动拒绝 | F3 / 配置 | 三面密钥尚未进入配置加载和校验 | 16 项配置合同通过，实际进程读到短密钥后退出 | [详情](docs/bugfix/BugFix-20261203-console-jwt-config.md) |
| 2026-12-03 | BF-20261203-F3-AUTH-03 | 未完成 MFA 的控制台凭据可访问菜单 | F3 / 控制台鉴权 | 会话目录没有向中间件传递 MFA 访问状态 | 真实签名运营凭据验证 1103 与精确白名单，PG17 验证角色升级和登记状态变更 | [详情](docs/bugfix/BugFix-20261203-console-mfa-request-guard.md) |
| 2026-12-03 | BF-20261203-F3-AUTH-04 | Redis 合同作业命令含多余参数 | F3 / 持续集成 | 测试参数的多行改动将加号留在了命令中 | 本地解析 YAML 并执行新增的控制台合同 | [详情](docs/bugfix/BugFix-20261203-console-cache-contract-workflow.md) |
| 2026-12-03 | BF-20261203-F3-AUTH-05 | 控制台账号恢复时旧会话重新有效 | F3 / 控制台会话 | 禁用时只检查账号状态，未记录持久化会话撤销 | 受限 PG17 合同覆盖禁用、软删除、恢复和事务回滚 | [详情](docs/bugfix/BugFix-20261203-console-account-revocation.md) |
| 2026-12-03 | BF-20261203-F3-AUTH-06 | 正式 API 进程在登录前返回 1102 | F3 / 控制台进程装配 | 公开凭据路由未注册，鉴权使用拒绝所有令牌的占位验证器 | 本地实际进程连 PostgreSQL、Redis 和 KMS 验证登录、刷新、MFA 与撤销 | [详情](docs/bugfix/BugFix-20261203-console-runtime-auth.md) |
| 2026-12-03 | BF-20261203-F3-AUTH-07 | 控制台认证成功后缺少权威审计 | F3 / 控制台认证 | 控制台会话事务未接平台审计写入器 | 本地真实进程核对 AUTH 事件、凭据脱敏和刷新回滚 | [详情](docs/bugfix/BugFix-20261203-console-auth-audit.md) |
| 2026-12-03 | BF-20261203-F3-AUTH-08 | 受限身份角色查不到已存在的用户 | F3 / 用户仓储 | 旧读写未设置租户事务上下文 | 受限 PG17 核对精确账号解析、租户隔离、并发改名和全局分页 | [详情](docs/bugfix/BugFix-20261203-user-repository-tenant-scope.md) |
| 2026-12-03 | BF-20261203-F3-AUTH-09 | 受限身份角色查不到旧刷新会话 | F3 / 刷新会话仓储 | SQL 有租户条件，事务缺少 RLS 上下文 | 受限 PG17 验证精确会话、哈希冲突、旧账号归属和分页 | [详情](docs/bugfix/BugFix-20261203-refresh-repository-tenant-scope.md) |
| 2026-12-03 | BF-20261203-F3-AUTH-10 | 受限身份角色撤销会话时没有写入投递意图 | F3 / 会话 outbox | 撤销事务未设置租户上下文 | 受限 PG17 验证事务、两条投递意图、worker 认领和租约回执 | [详情](docs/bugfix/BugFix-20261203-auth-session-outbox-tenant-scope.md) |
| 2026-12-03 | BF-20261203-F3-AUTH-11 | Casbin 迁移后兼容权限入口会拒绝原有权限 | F3 / 权限域 | 权限检查仍按租户域名查询，兼容启动会生成文本域 | 本地 PG17 验证权限域转换、原值回滚和 UUID 权限检查 | [详情](docs/bugfix/BugFix-20261203-casbin-tenant-domain-cutover.md) |
| 2026-12-03 | BF-20261203-F3-AUTH-12 | Casbin 控制台方法缺少实际种子 | F3 / 权限种子 | 启动仅填充旧路径策略和旧数字主体，方法 ID 无对应策略 | 本地验证三面授权、跨租户拒绝及新租户策略同事务提交 | [详情](docs/bugfix/BugFix-20261203-casbin-console-catalog.md) |
| 2026-12-03 | BF-20261203-F3-AUTH-13 | 控制台用户信息和权限菜单返回 404 | F3 / 控制台导航 | 认证作用域未挂载资料及菜单方法，兼容菜单按 URL 判断权限 | 本地验证三面读取、审核员菜单过滤和开发者组织角色 | [详情](docs/bugfix/BugFix-20261203-console-navigation.md) |
| 2026-12-03 | BF-20261203-F3-AUTH-14 | 策略变更后其他 API 实例保留旧权限 | F3 / 跨实例策略 | 实例只在启动时加载规则，行数和最大 ID 无法识别原地更新 | 本地双实例验证 Redis 广播和断线轮询 | [详情](docs/bugfix/BugFix-20261203-casbin-reload.md) |
| 2026-12-03 | BF-20261203-F8-01 | 匿名登录页访问旧菜单与外部图标服务 | F8 / 开发者控制台 | 模板在动态模式拉取常量路由，主题和语言图标由运行时按需下载 | 使用本地生成的路由和构建期图标，复验登录、首页跳转与 404 | [详情](docs/bugfix/BugFix-20261203-developer-shell-bootstrap.md) |
| 2026-12-03 | BF-20261203-F8-02 | 列表父路由无法保留自己的页面 | F8 / 控制台路由 | Elegant Router 同时将父目录判作叶子视图和布局路由 | 三面菜单契约测试检查父路径、参数详情和类型检查 | [详情](docs/bugfix/BugFix-20261203-console-menu-index-views.md) |
| 2026-12-03 | BF-20261203-F8-03 | Node 直接导入构建后的 Console SDK 失败 | F8 / 控制台 SDK | ESM 产物的本地模块路径缺少扩展名 | 在无构建产物的检出中编译并直接导入两个现有入口 | [详情](docs/bugfix/BugFix-20261203-console-sdk-esm-imports.md) |
| 2026-12-03 | BF-20261203-F8-04 | 权限过滤详情页后列表无法进入 | F8 / 控制台动态菜单 | 移除子路由后，Elegant Router 缺少列表对应的视图 | 用三端实际路由转换验证独立列表仍可进入 | [详情](docs/bugfix/BugFix-20261203-console-menu-filtered-children.md) |
| 2026-12-03 | BF-20261203-F8-05 | 控制台退出未撤销服务端会话 | F8 / 控制台认证 | 退出入口只重置本地状态，SDK 路径接入时还需处理代理和迟到刷新 | 回归三端退出、过期令牌重放与新会话隔离 | [详情](docs/bugfix/BugFix-20261203-console-logout.md) |
| 2026-12-03 | BF-20261203-F8-06 | 密码表单拦截开发者邮箱及有效密码 | F8 / 控制台认证 | 表单沿用模板自有账号和密码正则 | 用本地浏览器验证原始凭据提交、身份资料及动态侧栏 | [详情](docs/bugfix/BugFix-20261203-console-login-validation.md) |
| 2026-12-03 | BF-20261203-F8-07 | SDK 调用 MFA 登记返回 1001 | F8 / 控制台 MFA | MFA 载荷校验把 SDK 的 `request_id` 当作业务字段 | 在独立 PostgreSQL 和 Redis 中运行带请求 ID 的登记、确认与挑战验证 | [详情](docs/bugfix/BugFix-20261203-console-mfa-request-metadata.md) |
| 2026-12-03 | BF-20261203-F8-08 | 新会话退出复用旧会话的请求 | F8 / 控制台认证 | 三端 store 按实例合并退出，替换会话仍会命中旧的进行中请求 | 测试新会话独立撤销及迟到资料响应隔离 | [详情](docs/bugfix/BugFix-20261203-console-auth-session-isolation.md) |
| 2026-12-03 | BF-20261203-F8-09 | 测试权限开关进入生产构建，且界面更新可覆盖权限隐藏 | F8 / 控制台按钮权限 | 构建缺少开关断言，指令只在授权数据更新时重新应用隐藏 | 三端负向构建及权限指令样式回归 | [详情](docs/bugfix/BugFix-20261203-console-permission-gates.md) |
| 2026-12-04 | BF-20261204-F8-OPS-01 | 租户切换后旧请求在新租户重试 | F8 / 运营控制台 SDK | 每次重试读取可变租户 | 限流后切换租户，验证旧请求保留原租户且新请求使用新租户 | [详情](docs/bugfix/BugFix-20261204-ops-tenant-retry-scope.md) |
| 2026-12-04 | BF-20261204-F8-VERSION-01 | 非法版本响应触发控制台过旧提示 | F8 / 控制台版本检查 | 任意非空字符串均进入版本比较 | 保留有效版本差异断言，验证畸形响应时可以登录且没有横幅 | [详情](docs/bugfix/BugFix-20261204-console-version-response.md) |
| 2026-12-04 | BF-20261204-F8-DOCS-01 | 文档构建插件写入被官网构建器忽略 | F8 / 官网文档站 | 工作区 Vite 覆盖改变了 VitePress 的直接依赖 | 独立解析兼容的 Vite，复验构建和浏览器静态资源 | [详情](docs/bugfix/BugFix-20261204-vitepress-docs-bundler.md) |
| 2026-12-04 | BF-20261204-F8-WASM-01 | 开发者 WASM 发布构建超过 gzip 体积预算 | F8 / 控制台 SDK | wasm-bindgen 输出直接打包 | 运行 Binaryen 优化，复验三面路由隔离、体积及 Chrome 实际加载 | [详情](docs/bugfix/BugFix-20261204-console-wasm-release-size.md) |
| 2026-12-04 | BF-20261204-F8-WASM-02 | 传输解析延迟会话请求，逐方法扩展 WASM 绑定超出预算 | F8 / 控制台 SDK | TS 请求多等待一个微任务，逐方法复制浏览器传输 | 已知传输立即分派，首次加载期间校验会话，Rust 通过生成的路由表共享传输。复验会话替换、路由隔离和 gzip | [详情](docs/bugfix/BugFix-20261204-console-wasm-lazy-dispatch.md) |
| 2026-12-04 | BF-20261204-F8-WASM-03 | 迟到的 1101 会再次轮换刷新令牌 | F8 / 控制台 SDK | 已完成刷新后清空飞行状态，旧请求回包缺少对应轮换记录 | 记录请求发送凭据及已完成刷新，复验每面 20 个请求只刷新一次和换账号隔离 | [详情](docs/bugfix/BugFix-20261204-console-late-refresh.md) |
| 2026-12-04 | BF-20261204-F8-WASM-04 | 控制台 WASM 超限未阻断 CI | F8 / 控制台发布 | Debug 构建仅扫描路由并打印压缩体积 | 验证发布构建的预算，失败时归档报告并停止复制产物 | [详情](docs/bugfix/BugFix-20261204-console-wasm-ci-budget.md) |
| 2026-12-04 | BF-20261204-F8-LIVE-01 | 租户浏览器验收遇到未绑定页面或回退到 TS | F8 / 本地真实登录 | 租户品牌要求已登记域名，WASM 对该域名要求 HTTPS | 用同域名的回环 HTTPS 入口验证品牌、中文 MFA 表单与真实 WASM 登录 | [详情](docs/bugfix/BugFix-20261204-console-live-tenant-origin.md) |
| 2026-12-04 | BF-20261204-F8-LIVE-02 | 开发者 Viewer 仍看到组织编辑按钮 | F8 / 组织权限 | 全局开发者按钮码未按目标组织角色收窄 | 用真实种子账号复验 Owner 与 Viewer 的按钮显隐，单测覆盖账号在多个组织的权限 | [详情](docs/bugfix/BugFix-20261204-developer-organization-permissions.md) |
| 2026-12-04 | BF-20261204-F8-A11Y-01 | 三面控制台登录页和首页存在无障碍问题 | F8 / 控制台布局与登录 | NProgress 使用无效角色，图标按钮只在悬浮时显示名称，小标题直接使用强调色 | 三面编译产物与真实 F3 会话，使用 Axe 扫描登录页和首页 | [详情](docs/bugfix/BugFix-20261204-console-accessibility.md) |
| 2026-12-04 | BF-20261204-F8-CI-01 | 前端类型与权限门禁拒绝当前工作树 | F8 / CI | 根检查加载前端专用模块，SDK 测试缺少 Promise 类型声明，测试夹具填写了虚构权限码 | 独立根源码类型检查、SDK 全量测试及越界权限探针 | [详情](docs/bugfix/BugFix-20261204-console-contract-ci.md) |
| 2026-12-04 | BF-20261204-F5-CI-01 | 独立 IM 宿主的 OAuth feature 测试误报 | F5 / 便携构建 CI | 源码断言固定两个挂载，并行路由清单读取了进程内的模拟挂载 | Cargo 依赖边界、feature 负例、便携路由合同及 12 次并行复验 | [详情](docs/bugfix/BugFix-20261204-portable-im-oauth-ci.md) |
| 2026-12-04 | BF-20261204-F8-EXPORT-01 | 控制台 SDK 子路径及 NodeNext 消费失败 | F8 / SDK 发布包 | 缺少分面导出，生成声明省略 ESM 扩展名 | 对发布包运行六入口导入、分面打包分析和外部 NodeNext 类型检查 | [详情](docs/bugfix/BugFix-20261204-console-sdk-esm-exports.md) |
| 2026-12-04 | BF-20261204-F8-LOGIN-01 | 邮箱验证页的过渡拦住登录操作 | F8 / 开发者控制台 | 验证模块在 Vue Transition 下渲染多个根节点 | 使用单一根容器，在真实 Chrome 中点击返回登录并完成认证 | [详情](docs/bugfix/BugFix-20261204-developer-verify-email-transition.md) |
| 2026-12-04 | BF-20261204-F3-MFA-01 | MFA 合同测试读取菜单时返回 503 | F3 / 控制台 MFA 测试 | 同路径的正式路由先注册，遮住夹具路由 | 保留真实鉴权链，将替代菜单路由提前，复验登记和停用流程 | [详情](docs/bugfix/BugFix-20261204-console-mfa-menu-fixture.md) |
| 2026-12-04 | BF-20261204-DIST-RUNTIME-01 | 三项分发合同的 API 启动失败 | 分发 / 测试夹具 | 受限启动账号缺少策略引导所需的 `mp_identity_app` 成员资格 | 复跑签名清单、别名启动及原生账号合同 | [详情](docs/bugfix/BugFix-20261204-distribution-api-fixture-role.md) |
| 2026-12-04 | BF-20261204-F3-HOST-KEY-01 | 宿主和密钥变更缺少审计，文件审计未遮盖 `sign_key` | F3 / 宿主身份 | 生命周期写入未调用审计，签名密钥字段未归入敏感分类 | 回归覆盖事务回滚、重试幂等及密钥明文缺失 | [详情](docs/bugfix/BugFix-20261204-host-key-audit-redaction.md) |
| 2026-12-04 | BF-20261204-F3-DIST-CONFIG-01 | 分发令牌、启动票据和设备额度忽略部署配置 | F3 / 分发 | 注册、轮换、票据和限流各自使用硬编码值 | 以正式 API 进程和受限 PostgreSQL 写入核验覆盖值，复验旧函数权限及迁移往返 | [详情](docs/bugfix/BugFix-20261204-distribution-runtime-config.md) |
| 2026-12-04 | BF-20261204-F3-CLOCK-01 | 宿主会话、密钥轮换和设备挑战绕过服务时钟 | F3 / 身份有效期 | 应用、PostgreSQL 与 Redis 分别以自己的时间处理有效期 | 推进同一逻辑时钟核对签发、宽限、撤销和挑战到期 | [详情](docs/bugfix/BugFix-20261204-f3-credential-clock.md) |
| 2026-12-04 | BF-20261204-F3-MANIFEST-CACHE-01 | 清单未写入 Redis 正缓存，轮换后旧键未清除 | F3 / 清单鉴权 | 读取和轮换路径未接入共享缓存 | 双进程读取实时绑定，并复验轮换提交、回滚与精确删键 | [详情](docs/bugfix/BugFix-20261204-manifest-binding-cache.md) |
| 2026-12-04 | BF-20261204-F3-MANIFEST-REVOCATION-01 | 设备换钥及宿主封禁后残留旧清单绑定缓存 | F3 / 撤销链 | 原撤销函数只写数据库，调用方拿不到受影响的摘要 | 同事务返回摘要，提交后按键清除，回滚保留缓存 | [详情](docs/bugfix/BugFix-20261204-manifest-revocation-cache-keys.md) |
| 2026-12-04 | BF-20261204-F3-DEVICE-CACHE-01 | 有效设备会话缺少正缓存及换钥缓存失效 | F3 / 设备鉴权 | 设备会话验证只接入了数据库 | 缓存绑定由数据库实时确认，测试换钥提交、回滚和迟到缓存写入 | [详情](docs/bugfix/BugFix-20261204-device-session-positive-hints.md) |
| 2026-12-04 | BF-20261204-F3-DEVICE-REVOCATION-01 | 登出、宿主用户撤销及封禁任务后残留设备会话缓存 | F3 / 撤销链 | 事务处理未将受影响的会话键传到提交后流程 | PostgreSQL 返回精确摘要，回归覆盖提交、回滚及跨范围缓存 | [详情](docs/bugfix/BugFix-20261204-device-session-revocations.md) |
| 2026-12-04 | BF-20261204-F3-BINDING-R2-CACHE-01 | 原生账号绑定及 R2 后残留设备会话缓存 | F3 / 设备鉴权 | 账号事务丢弃被撤销会话的摘要 | 注册、登录及 R2 在提交后精确删键，回归核对回滚与其他设备 | [详情](docs/bugfix/BugFix-20261204-native-binding-r2-session-cache.md) |
| 2026-12-04 | BF-20261204-F3-ACCESS-R1-CACHE-01 | UserInfo 缺少访问令牌正缓存，R1 后残留旧键 | F3 / OAuth 鉴权 | 读路径只查数据库，撤销事务未传递摘要 | 实时确认正缓存，用户与租户入口提交后删键 | [详情](docs/bugfix/BugFix-20261204-access-token-cache-r1.md) |
| 2026-12-04 | BF-20261204-F3-ACCESS-WORKER-R2-01 | R7、R8 每批撤销及 R2 后残留访问令牌缓存 | F3 / 撤销链 | 更新语句只返回会话或批次数量 | 返回实际访问令牌摘要，验证每批提交、终批补扫、回滚和作用域隔离 | [详情](docs/bugfix/BugFix-20261204-access-token-worker-r2-cache.md) |
| 2026-12-04 | BF-20261204-F3-ACCESS-DEVICE-HOST-01 | 设备换钥、原生登出和宿主用户撤销后残留访问令牌缓存 | F3 / 撤销链 | 访问令牌更新没有把摘要传给提交后流程 | 真实 HTTP 路由验证按刷新族删键、事务回滚和范围外保留 | [详情](docs/bugfix/BugFix-20261204-access-token-device-host-cache.md) |
| 2026-12-04 | BF-20261204-F3-ACCESS-GRANT-REPLAY-01 | OAuth 授权码重放及刷新令牌重用后残留访问令牌缓存 | F3 / OAuth 令牌 | 重放拒绝仅返回错误分类，未传递事务中撤销的访问令牌摘要 | SDK 与机密客户端 HTTP 合同覆盖按原授权码或刷新族删键、回滚后保留缓存 | [详情](docs/bugfix/BugFix-20261204-access-token-grant-replay-cache.md) |
| 2026-12-04 | BF-20261204-F3-DEVICE-REVOKE-CACHE-01 | 显式设备吊销后残留三类凭据缓存 | F3 / 撤销链 | 数据库入口只返回状态变化，调用方缺少精确缓存键 | 双 HTTP 实例验证提交后删键、迟到会话缓存拒绝、回滚与 Redis 完成通知 | [详情](docs/bugfix/BugFix-20261204-device-revoke-cache.md) |
| 2026-12-04 | BF-20261204-F3-CASBIN-REVISION-CHECK-01 | 本地迁移就绪检查拒绝 Casbin 全局修订号表 | F3 / 数据库就绪检查 | 0083 的全局单行计数表缺少 RLS 分类登记 | 空库迁移后受限登录通过检查，修订号可读且直接更新被拒 | [详情](docs/bugfix/BugFix-20261204-casbin-revision-readiness.md) |
| 2026-12-04 | BF-20261204-F3-CONSOLE-SESSION-FIXTURE-01 | 改密和登出测试的会话探针返回 503 | F3 / 控制台测试 | 正式资料路由先于夹具探针注册，测试进程缺少导航依赖 | 保留鉴权栈，复验事务回滚、会话撤销和缓存标记 | [详情](docs/bugfix/BugFix-20261204-console-session-fixture.md) |
| 2026-12-04 | BF-20261204-F3-REDIS-CONNECTION-01 | 单节点分发缓存随请求新建 Redis 连接 | F3 / Redis 缓存 | 每次获取缓存句柄都重新拨号，负载下产生大量短连接 | 32 个并发句柄使用同一连接，关闭后同一客户端恢复，Redis 单元测试通过 31 项 | [详情](docs/bugfix/BugFix-20261204-standalone-cache-connection-reuse.md) |
| 2026-12-04 | BF-20261204-F3-BENCHMARK-SNAPSHOTS-01 | 分发基准的同行 API 重读热发布快照 | F3 / 分发基准 | 清单和启动检查在基准中仍使用仅带进程缓存的快照读取器 | 三台 API 对 200 份热清单复验，同行回源从 200 次降至 0 | [详情](docs/bugfix/BugFix-20261204-dist-benchmark-shared-snapshots.md) |
| 2026-12-04 | BF-20261204-F3-CONTAINER-SEED-01 | 分发基准镜像缺少样例种子配置 | F3 / 压测夹具 | 镜像拷入 ZIP 时遗漏种子命令读取的同目录 config.json | 禁用容器外部网络，核心迁移后核对种子回执及稳定发布记录 | [详情](docs/bugfix/BugFix-20261204-dist-container-seed-config.md) |
| 2026-12-04 | BF-20261204-F1-OPENAPI-01 | OpenAPI 缺鉴权声明且共用表单分支交叠 | F1 / 契约生成 | 生成器遗漏各面的凭据要求，且仅拼接两个共用请求体 | Redocly 零错误，逐条核对 283 个方法与 API 面组合及 `.sdk` 分支 | [详情](docs/bugfix/BugFix-20261204-openapi-security.md) |
| 2026-12-04 | BF-20261204-F1-PR-GATES-01 | PR 证据段、分支名及 ADR 检查与契约不一致 | F1 / CI | 空白证据段吞入下一标题，分支规则少两种前缀，ADR 检查未区分新增与编辑 | LF、CRLF、Git PR 三点差异及本地工作流命令 | [详情](docs/bugfix/BugFix-20261204-f1-pr-gates.md) |
| 2026-12-04 | BF-20261204-F3-DIST-DIAGNOSTICS-01 | 混合负载传输失败缺少分段定位信息 | F3 / 分发基准 | k6 只保留全程故障计数，无法关联请求类型、失败时间和资源压力 | 回环连接拒绝按三类场景计数，实库采样核对窗口总量及资源记录 | [详情](docs/bugfix/BugFix-20261204-dist-diagnostic-windows.md) |
| 2026-12-04 | BF-20261204-F3-VU-ALLOCATION-01 | 清单压测无法单独调节虚拟用户预分配 | F3 / 压测 | 固定比例用于所有场景，汇总缺少虚拟用户配置 | k6 inspect 比对 500 ms 与 800 ms 配置的清单虚拟用户和三路速率 | [详情](docs/bugfix/BugFix-20261204-dist-diagnostic-windows.md#清单虚拟用户的预分配) |
| 2026-12-04 | BF-20261204-F6-SDK-RELEASE-PREFLIGHT-01 | SDK 发布缺少跨平台版本预检，Swift 工具链夹具过期 | F6 / SDK CI | 版本分散在各平台，Cargo 夹具缺少当前打包脚本读取的工作区信息 | 版本漂移回归、四目标 SDKROOT 断言、SwiftPM 本地精确版本解析 | [详情](docs/bugfix/BugFix-20261204-sdk-release-preflight.md) |
| 2026-12-04 | BF-20261204-F3-DIST-MEMORY-STAT-01 | 分发压测内存总量无法区分匿名页、文件页和 tmpfs | F3 / 压测诊断 | cgroup 采样缺少 `memory.stat` 的组成计数 | 模拟 cgroup 组成回归、独立 Docker 实际采样 | [详情](docs/bugfix/BugFix-20261204-dist-diagnostic-windows.md#容器内存构成) |
| 2026-12-04 | BF-20261204-F6-SDK-VERSION-HEADER-01 | SDK 查询资料和撤销授权缺少版本头 | F6 / 平台 SDK HTTP | 版本头由签名 POST 调用方添加，GET 和 DELETE 路径没有继承 | 原生回环三方法与 IM 凭据交换、Chrome 和 WebKit 请求抓取 | [详情](docs/bugfix/BugFix-20261204-sdk-platform-version-header.md) |
| 2026-12-04 | BF-20261204-F3-DIST-PROCESS-MEMORY-01 | 分发长测无法关联 API 和 k6 的常驻内存 | F3 / 压测诊断 | 容器总量把不同工作进程的匿名页合并 | Linux 进程状态夹具、Docker 实际进程采样 | [详情](docs/bugfix/BugFix-20261204-dist-diagnostic-windows.md#进程内存归属) |
| 2026-12-04 | BF-20261204-F6-SDK-MATRIX-01 | Cargo 依赖图读取失败时隔离检查误报通过 | F6 / SDK feature 矩阵 | SC-04 用同一分支处理无匹配与 Cargo 失败 | 失败及越界探针、真实依赖图和显式 Web 宿主组合 | [详情](docs/bugfix/BugFix-20261204-sdk-feature-matrix.md) |
| 2026-12-04 | BF-20261204-F6-JITPACK-01 | Android AAR 与 POM 缺少 JitPack 安装入口 | F6 / SDK 发布 | CI 产物尚未组装成可按标签安装的 Maven 发布单元 | 标签与摘要回归、三 ABI 拒绝回归、离线 Gradle 消费和 JNA AAR 解析 | [详情](docs/bugfix/BugFix-20261204-android-jitpack-stage.md) |
| 2026-12-04 | BF-20261204-WIRE2-BRAND-01 | 品牌门禁误拒 Wire2 金样并漏查 SDK 的 Vben | F1 / F6 质量门禁 | 允许清单缺少兼容夹具和依赖锁文件，SDK 脚本漏掉一项规定品牌 | 979 条现存误报归零，新增夹具及 SDK 源码负向探针通过 | [详情](docs/bugfix/BugFix-20261204-wire2-brand-gate.md) |
| 2026-12-04 | BF-20261204-F2-OBS-MOUNTS-01 | 本地 Prometheus 未装载平台告警，监控栈仍挂载旧目录 | F2 / CT-30 | 迁移后的路径与 Compose 不一致，平台规则文件未列入加载清单 | Compose 真实解析、`promtool` 规则测试、本机 API 核对 22 个告警 ID | [详情](docs/bugfix/BugFix-20261204-observability-alert-mounts.md) |
| 2026-12-04 | BF-20261204-F3-LAUNCH-TX-01 | 启动票据签发多开一层同租户事务 | F3 / 启动性能 | 授权事务内的票据插入再次调用租户事务包装 | 实库事务深度 RED/GREEN、并发吊销和注入插入失败 | [详情](docs/bugfix/BugFix-20261204-launch-ticket-transaction.md) |
| 2026-12-05 | BF-20261205-F1-SOURCE-GATES-01 | SDK 检查及前端矩阵容许已交付源码缺失 | F1 / CI | SDK shell 保留骨架回退，前端仅按剩余清单生成矩阵 | 执行工作流实际 shell，复现缺失步骤成功并验证修复后失败 | [详情](docs/bugfix/BugFix-20261205-f1-source-gates.md) |
| 2026-12-05 | BF-20261205-F3-HTTP-BLOCKING-LIMIT-01 | HTTP 阻塞任务线程上限无法随部署配置 | F3 / 服务装配 | 服务器直接采用 Actix 的默认阻塞池 | 复现零值被忽略，覆盖环境覆盖、文件配置和缺省行为 | [详情](docs/bugfix/BugFix-20261205-http-worker-blocking-limit.md) |
| 2026-12-05 | BF-20261205-F7-HAR-VERSION-01 | Harmony HAR 工程清单固定为旧版本 | F7 / Harmony 工程装配 | 两个 HAR 模块和 NAPI 类型清单各自固定版本 | 非 0.1.0 夹具、版本不一致拒绝及双 ABI 实物装配 | [详情](docs/bugfix/BugFix-20261205-harmony-har-version.md) |
| 2026-12-05 | BF-20261205-F3-WAL-METHOD-01 | 分发压测无法显式对照 WAL 同步方式 | F3 / 压测诊断 | 隔离 PostgreSQL 沿用镜像默认同步方式，回执没有配置 | 外部实例拒绝回归、Docker PostgreSQL SQL 回读 | [详情](docs/bugfix/BugFix-20261205-dist-wal-method.md) |
| 2026-12-05 | BF-20261205-F6-HOST-WASM-SIZE-01 | 默认 Web 宿主未纳入发布 WASM 体积门禁 | F6 / SDK CI | 旧脚本只扫描固定目录，找不到产物时仍报告成功 | 超限、缺文件及预算内回归，实际浏览器包计量 | [详情](docs/bugfix/BugFix-20261205-host-wasm-size.md) |
| 2026-12-05 | BF-20261205-F3-DIST-TIMING-01 | 受休眠影响的压测时段仍可进入阶段汇总 | F3 / 压测诊断 | 运行器只判断 k6 返回码，忽略实际耗时 | k6 退出 0 的异常耗时重放、正常收尾和原始文件保留 | [详情](docs/bugfix/BugFix-20261205-dist-wal-method.md#宿主休眠造成的计时偏差) |
| 2026-12-05 | BF-20261205-F6-NATIVE-CI-MANAGEMENT-01 | 原生 SDK 作业在运行普通测试前退出 | F6 / SDK CI | 原生测试命令选用了只给 WASM 控制台构建的管理 feature | 执行实际工作流 shell，复验原生默认和动画测试的命令及缺少源码时的退出状态 | [详情](docs/bugfix/BugFix-20261205-sdk-native-ci-management.md) |
| 2026-12-05 | BF-20261205-F2-MANIFEST-ALERT-01 | 清单令牌拒绝告警缺少指标输入 | F2 / CT-30 | 清单凭据拒绝返回业务错误后未写入告警计数 | `/metrics` 验证三种固定原因，Prometheus 规则复验基线和持续峰值 | [详情](docs/bugfix/BugFix-20261205-manifest-token-alert-counter.md) |
| 2026-12-05 | BF-20261205-F3-DIST-API-EXIT-01 | 分发压测在 API 退出后仍继续计时 | F3 / 压测诊断 | 运行器只等待 k6，漏查 API 子进程的退出状态 | 回归覆盖 k6 正常退出与中途终止，隔离 Docker 验证故障后停止并保留采样 | [详情](docs/bugfix/BugFix-20261205-dist-api-process-exit.md) |
| 2026-12-05 | BF-20261205-F3-DIST-CHECKPOINT-SAMPLES-01 | 分发压测缺少 PostgreSQL 检查点采样 | F3 / 压测诊断 | WAL 采样没有同时记录检查点触发和写盘量 | PostgreSQL 17 手动检查点验证计数增长，正常冷测回执保留采样及设置 | [详情](docs/bugfix/BugFix-20261205-dist-checkpoint-samples.md) |
| 2026-12-05 | BF-20261205-F2-OAUTH-ALERT-01 | OAuth 令牌失败与刷新重用告警缺少输入 | F2 / CT-30 | 两个令牌处理器返回业务结果时未记录告警计数 | 实际路由与指标端点合同、PostgreSQL 刷新合同及 Prometheus 规则用例 | [详情](docs/bugfix/BugFix-20261205-oauth-token-alert-counters.md) |
| 2026-12-05 | BF-20261205-F2-ANALYTICS-LAG-01 | 分析积压告警缺少按后端的年龄样本 | F2 / CT-30 | flusher 只写通用 outbox 观测 | PostgreSQL 与 ClickHouse 断线、恢复和租约释放，以及 Prometheus 阈值用例 | [详情](docs/bugfix/BugFix-20261205-analytics-flush-lag-alert.md) |
| 2026-12-05 | BF-20261205-F4-ADAPTER-IDENTITY-01 | 本地适配器 API 探针在 Casbin 启动时退出 | F4 / analytics-parity | 受限测试登录缺少启动目录查询需要的身份角色成员关系 | 真实 Docker API 就绪与恢复合同、双分析后端共有 22 项通过 | [详情](docs/bugfix/BugFix-20261205-adapter-probe-identity-role.md) |
| 2026-12-05 | BF-20261205-F2-SEARCH-ALERT-01 | 搜索回退缺少计数且主动关闭会触发故障告警 | F2 / CT-30 | 搜索层缺少执行结果记录，规则未区分配置关闭 | 双引擎与 PG17 合同、无引擎编译和 Prometheus 阈值验证 | [详情](docs/bugfix/BugFix-20261205-search-fallback-alert.md) |
| 2026-12-05 | BF-20261205-SEARCH-QUERY-01 | 类型化 GET 分页参数被解析为字符串 | 搜索契约与控制台 SDK | 旧 GET 提取器手拆查询，分页解码仅处理数组 | Actix URL 解码、Rust DTO 往返、TypeScript 与 WASM 分页回归 | [详情](docs/bugfix/BugFix-20261205-search-query-dto.md) |
| 2026-12-05 | BF-20261205-SEARCH-RUNTIME-01 | 控制台搜索被关闭路由截获 | MVP2 / 搜索服务 | 引擎关闭时，`3500` 占位路由先于控制台查询处理器注册 | 真实 API 登录后查询 PostgreSQL，验证两租户和开发者组织范围 | [阶段验收](docs/gates/evidence/mvp2-console-search-20261205/README.md) |
| 2026-12-05 | BF-20261205-DIST-SEARCH-SORT-01 | 分发搜索分页采用了引擎默认排序 | MVP2 / 搜索适配器 | 原生请求未传排序字段，等相关度候选的页位置随引擎变化 | 两种引擎真实请求验证过滤后空页、宿主解绑状态变更及下一页顺序 | [详情](docs/bugfix/BugFix-20261205-dist-search-sort.md) |
| 2026-12-05 | BF-20261205-DIST-HYBRID-PAGE-01 | Meilisearch 混合查询的小页丢失后续语义命中 | MVP2 / 搜索适配器 | 每页一条时原生接口先报告一个关键词命中，增大偏移才出现语义候选 | 两种引擎真实签名查询核对两页结果及宿主过滤 | [详情](docs/bugfix/BugFix-20261205-dist-hybrid-pagination.md) |
| 2026-12-05 | BF-20261205-CATALOG-NULLABLE-TYPE-01 | API 兼容检查误报未变化的可空字段 | 契约生成与兼容检查 | 单独解析的 JSON Schema 类型数组按对象引用比较 | 分别解析的目录、类型顺序变换和真实类型变更测试 | [详情](docs/bugfix/BugFix-20261205-catalog-nullable-type.md) |
| 2026-12-05 | BF-20261205-SWIFT-HOST-IM-01 | Swift 演示私聊合同等待 SDK 综合回执 | F6 / F7 双宿主联调 | 两个 Swift 探针共用运行时名称，夹具由该名称启用 OAuth 与 Store 断言 | 本机 Auth、Wire2、PG17 双账号在线互发、断线补齐七条位置核对 | [详情](docs/bugfix/BugFix-20261205-swift-host-im-contract.md) |
| 2026-12-05 | BF-20261205-SDK-OAUTH-ERROR-01 | SDK 将标准 OAuth 拒绝误判为网络故障 | F6 / SDK HTTP 与 IM 凭据 | 旧解码要求错误体包含数字码 | SC-07 全码契约、标准 OAuth 错误名与 IM 凭据回环 | [详情](docs/bugfix/BugFix-20261205-sdk-oauth-error-mapping.md) |
| 2026-12-05 | BF-20261205-NATIVE-IM-ERROR-01 | 原生 IM 凭据错误丢失平台记录 | F6 / Swift、Kotlin 绑定 | SDK 错误进入 UniFFI 前被转换成通用错误分类 | 回环 `slow_down` 与 UniFFI 记录读回，启动分类 `1206` | [详情](docs/bugfix/BugFix-20261205-native-im-platform-error-details.md) |
| 2026-12-05 | BF-20261205-SDK-LOCAL-ERROR-01 | SDK 本地码与运行时错误状态不完整 | F6 / SDK 错误、Store、媒体、IM | 手工本地词典缺码，写入代次与媒体任务丢失分类，IM 回调只识别旧变体 | 全量本地码与三语词条、Store 代次、媒体任务回读及 IM 拒绝事件 | [详情](docs/bugfix/BugFix-20261205-sdk-local-error-catalog.md) |
| 2026-12-05 | BF-20261205-SDK-ERROR-RECORD-01 | C ABI 与 WASM 丢失服务端错误记录 | F6 / SDK 绑定 | 跨语言转换逐层重建错误响应并丢弃服务端字段 | 审批拒绝、设备登记拒绝与旧 JS Error 包装器 | [详情](docs/bugfix/BugFix-20261205-sdk-error-record-boundaries.md) |
| 2026-12-05 | BF-20261205-SDK-NATIVE-ERROR-01 | 通用 UniFFI 错误丢失平台请求记录 | F6 / Swift、Kotlin 绑定 | 扁平错误只下传分类和字符串 | UniFFI 往返及 Swift、Kotlin 本机设备登记拒绝 | [详情](docs/bugfix/BugFix-20261205-sdk-generic-native-error.md) |
| 2026-12-05 | BF-20261205-OPEN-FILE-REPLAY-01 | 文件上传完成时凭据过期无法重放 | F6 / SDK Open 文件传输 | 应用令牌回调退出后才解析 1101 拒绝 | 本机 HTTP 验证刷新凭据、原请求 ID 和 ETag 回执重放 | [详情](docs/bugfix/BugFix-20261205-open-file-token-replay.md) |
| 2026-12-05 | BF-20261205-UPLOAD-REAPER-ROLE-01 | 文件回收进程测试无法启动 | mp-server / 回收进程夹具 | 受限登录缺少 Casbin 启动所需身份应用角色 | PostgreSQL 真实进程启动、HTTP 就绪与过期分片回收 | [详情](docs/bugfix/BugFix-20261205-upload-reaper-fixture-role.md) |
| 2026-12-05 | BF-20261205-OPEN-FILE-RENEWAL-01 | Open 预签名续签新建上传会话 | F6 / Open 文件传输 | 请求 DTO 缺少会话引用，处理器只支持创建 | PostgreSQL、Open HTTP 和签名 PUT 合同验证原会话续签、分片尺寸和状态限制 | [详情](docs/bugfix/BugFix-20261205-open-file-session-renewal.md) |
| 2026-12-05 | BF-20261205-DART-PLATFORM-PACKAGE-01 | Dart 共享平台库无法随宿主打包 | F6 / Dart | 构建和包归档只识别旧路径，Xcode 的符号工具无法读取当前 Rust bitcode | 打包命令验收、真实 Dart 包加载、iOS 静态符号门禁及 CocoaPods 链接 | [详情](docs/bugfix/BugFix-20261205-dart-platform-package.md) |
| 2026-12-05 | BF-20261205-ANDROID-SUSPEND-GATE-01 | Android 发布检查可漏掉同步 Kotlin 接口 | F6 / Kotlin 发布 | JNI 符号和 Kotlin 类名不足以确认接口会挂起 | 同步 `bindApp` 负向回归、两种接口挂起声明和三 ABI 制品校验 | [详情](docs/bugfix/BugFix-20261205-android-suspend-gate.md) |
| 2026-12-05 | BF-20261205-OPEN-STORE-SYNC-01 | 已登记的 Open Store 同步接口未提供路由 | F6 / Open API | 仅有契约登记和存储表 | PostgreSQL 实库复现 404，验收版本写入、冲突、墓碑、幂等和应用用户隔离 | [详情](docs/bugfix/BugFix-20261205-open-store-sync.md) |
| 2026-12-05 | BF-20261205-SDK-STORE-SYNC-01 | Store 无法恢复未确认的云同步批次 | F6 / SDK Store | 本地值与待推送版本尚无持久化检查点 | SQLite 回环重放、冲突与账号隔离，Chrome IndexedDB 重开绑定 | [详情](docs/bugfix/BugFix-20261205-sdk-store-sync.md) |
| 2026-12-05 | BF-20261205-SDK-STORE-LIVE-01 | 双设备验收无法经签发域请求 Open Store | F6 / 原生账号夹具 | 本地签发域代理仅转发 OAuth | 真实发码、分发授权、两个 SDK 实例同步及 PostgreSQL 墓碑回读 | [详情](docs/bugfix/BugFix-20261205-sdk-store-sync.md) |
| 2026-12-05 | BF-20261205-NATIVE-OPEN-FILE-01 | 绑定应用的上传方法缺少 Swift 与 Kotlin 接口 | F6 / 原生文件上传 | 绑定只导出了由旧认证客户端构造的文件接口 | 生成合同先复现缺失接口，再核对挂起方法和任务队列 | [详情](docs/bugfix/BugFix-20261205-native-open-file-bindings.md) |
| 2026-12-05 | BF-20261205-NATIVE-IM-WIRE2-FACTORY-01 | 原生独立 IM 初始化需要旧 HTTP 认证对象 | F6 / 原生 IM | 构造器将 Wire2 实例执行器绑定到旧认证对象 | 标准与兼容 UDL、导入前拒绝发送、切换 Wire2 授权及 Android 构造符号门禁 | [详情](docs/bugfix/BugFix-20261205-native-im-wire2-factory.md) |
| 2026-12-05 | BF-20261205-OPEN-FILE-READ-01 | 已发布的应用文件缺少 Open 元数据和下载路由 | F6 / Open API 文件读取 | 契约已登记，HTTP 只挂载了上传方法 | PostgreSQL 实库复现 404，核对签名 GET、应用与账号隔离及授权撤销 | [详情](docs/bugfix/BugFix-20261205-open-file-read.md) |
| 2026-12-05 | BF-20261205-NATIVE-OPEN-FILE-READ-01 | 原生应用会话缺少已发布文件的读取入口 | F6 / 原生文件下载 | 内核和 UniFFI 只提供应用授权上传 | 回环 HTTP 核对凭据隔离、字节数、重定向和解绑中断，验证 Swift 与 Kotlin 生成声明 | [详情](docs/bugfix/BugFix-20261205-native-open-file-download.md) |
| 2026-12-05 | BF-20261205-FOUNDATION-SHUTDOWN-CALLERS-01 | 自有执行器关闭前丢失结果 | F6 / SDK 实例生命周期 | 上传排空任务在相同执行器上触发停机，随后才转发关闭结果 | 从自有和注入执行器关闭、并发等待、取消一个等待者、SQLite 重开恢复 | [详情](docs/bugfix/BugFix-20261205-foundation-shutdown-callers.md) |
| 2026-12-05 | BF-20261205-NATIVE-FILE-LOCAL-01 | 原生本地媒体缓存依赖旧 HTTP 认证 | F6 / 原生文件绑定 | 本地文件管理器仅有从旧文件客户端创建的入口 | 标准与兼容生成、缓存重开、远程调用拒绝及 Android 发布门禁 | [详情](docs/bugfix/BugFix-20261205-native-local-file-manager.md) |
| 2026-12-05 | BF-20261205-NATIVE-TRUSTED-REQUEST-01 | 原生应用会话缺少强类型受信请求入口 | F6 / RequestClient | 内核的受信传输未导出 Swift 和 Kotlin 接口 | 回环 HTTPS、实际平台授权、重复头与二进制字节回读及拒绝策略 | [详情](docs/bugfix/BugFix-20261205-native-trusted-request.md) |
| 2026-12-05 | BF-20261205-NATIVE-TRACK-01 | 原生应用会话缺少持久事件上报入口 | F6 / TrackClient | Swift 和 Kotlin 未导出队列客户端，Updates 独立配置缺少模块校验方法 | 绑定生成、Updates 单特性编译、实际 PostgreSQL 入库及 SDK 重启补发 | [详情](docs/bugfix/BugFix-20261205-native-track.md) |
| 2026-12-05 | BF-20261205-NATIVE-VPATH-01 | 原生应用会话缺少 Dimina 沙箱路径解析端口 | F6 / VirtualPathResolver | 桥只做虚拟路径字面校验，原生宿主未接入真实文件映射 | Swift/Kotlin 生成合同、真实启动票据、文件归属和反向映射 | [详情](docs/bugfix/BugFix-20261205-native-virtual-files.md) |
| 2026-12-05 | BF-20261205-NATIVE-IMAGE-01 | 原生应用会话缺少沙箱图片处理入口 | F6 / MediaClient | 图片编码只在宿主文件缓存公开，应用票据与 Dimina 路径未接通 | Swift/Kotlin 生成合同、本机票据、三种真实编解码、沙箱输出回滚 | [详情](docs/bugfix/BugFix-20261205-native-image-compression.md) |
| 2026-12-05 | BF-20261205-NATIVE-MEDIA-BRIDGE-01 | 小程序图片压缩桥接返回未实现 | F6 / F7 / MPMedia | 已有原生编码器未接入桥，事件缺少独立平台门控 | 本机签名票据、真实 WebP、文件错误码和 Chrome WASM 门控 | [详情](docs/bugfix/BugFix-20261205-native-media-bridge.md) |
| 2026-12-05 | BF-20261205-NATIVE-VIDEO-TASK-01 | 应用视频压缩任务缺少票据归属和编码器注入 | F6 / MediaClient | 旧编码器仅接宿主文件流程，异步应用任务未接上 | 原生绑定、真实签名会话、取消与迟到输出清理、AVFoundation 重编码 | [详情](docs/bugfix/BugFix-20261205-native-video-tasks.md) |
| 2026-12-05 | BF-20261205-NATIVE-VIDEO-BRIDGE-01 | 小程序视频任务返回未实现，媒体订阅缺少任务状态 | F6 / MPMedia | 只接入宿主视频压缩，媒体流仅监听票据结束 | 真实签名票据、多任务订阅隔离、结构化失败与取消、Chrome WASM 门控 | [详情](docs/bugfix/BugFix-20261205-native-video-bridge.md) |
| 2026-12-05 | BF-20261205-NATIVE-VIDEO-TRANSCODE-01 | 显式转码缺少入口和输出轨道校验 | F6 / MPMedia | 原生压缩未根据转码请求校验音视频格式 | 签名会话拒绝错轨及取消、本地 AVFoundation 和 Android 实际输出回读 | [详情](docs/bugfix/BugFix-20261205-native-video-transcode.md) |
| 2026-12-05 | BF-20261205-ANDROID-VIDEO-TRANSCODE-01 | Android 无法输出 HEVC 或转换非 AAC 音轨 | F6 / Android 转码 | 显式转码复用固定 AVC 编码及音轨复制路径 | 模拟器实际回读 HEVC、AVC、AAC 输出及导出取消 | [详情](docs/bugfix/BugFix-20261205-android-video-transcode.md) |
| 2026-12-05 | BF-20261205-NATIVE-VIDEO-COMPOSITION-01 | 小程序的视频合成入口返回 9012 | F6 / MPMedia | 合成处理器未接入应用票据和授权文件 | 本机签名票据、已发布文件下载、素材路径拒绝、输出校验与清理 | [详情](docs/bugfix/BugFix-20261205-native-video-composition.md) |
| 2026-12-05 | BF-20261205-IOS-VIDEO-COMPOSITION-01 | iOS 合成忽略时间线裁切和画布 | F6 / AVFoundation | 原生处理器沿用普通压缩流程 | 实际读取输出帧、音轨、尺寸、时长、旋转及超时清理 | [详情](docs/bugfix/BugFix-20261205-ios-video-composition.md) |
| 2026-12-05 | BF-20261205-ANDROID-VIDEO-COMPOSITION-01 | Android 合成沿用输入编码且裁切短于指定时长 | F6 / Media3 | 默认调用普通压缩，封装器按最后一帧自动估算结束时刻 | API 34 实际读取 250 ms、横竖画布与 H.264／AAC 轨道 | [详情](docs/bugfix/BugFix-20261205-android-video-composition.md) |
| 2026-12-05 | BF-20261205-ANDROID-COMPOSITION-AUDIO-01 | Android 拒绝外部音轨，JS 未转发混音选项 | F6 / Media3 和小程序 | 合成仅接收源音轨，JS 丢弃新音频设置 | API 34 回读 AAC 波形，验证偏移、裁切、淡入淡出、混音和清理 | [详情](docs/bugfix/BugFix-20261205-android-composition-audio.md) |
| 2026-12-06 | BF-20261206-IOS-COMPOSITION-IMAGE-01 | iOS 应用合成拒绝图片轨 | F6 / AVFoundation | 默认渲染器只接受视频和音频，初版 QuartzCore 图层在 iOS 模拟器的 IOSurface 分配中崩溃 | 解码带透明图片和关键帧的 MP4，核对像素、旋转、帧率和层级 | [详情](docs/bugfix/BugFix-20261206-ios-image-composition.md) |
| 2026-12-06 | BF-20261206-ANDROID-COMPOSITION-IMAGE-01 | Android 应用合成拒绝图片轨 | F6 / Media3 | 默认应用合成器只接受视频和音频，未安装图片纹理处理 | API 34 实际回读竖屏 MP4，验证透明度、时间、跨渲染批次层级和关键帧 | [详情](docs/bugfix/BugFix-20261206-android-image-composition.md) |
| 2026-12-06 | BF-20261206-ANDROID-COMPOSITION-CLOCK-01 | Android 应用合成裁切缺尾帧并拒绝指定帧率 | F6 / Android Media3 与小程序 | 解码顺序与显示顺序不同，默认封装时间基对部分帧率逐帧舍入，JS 丢弃 `fps` | 250 毫秒 HEVC 尾帧回读、固定帧率样本时间、图片轨与音频合成 | [详情](docs/bugfix/BugFix-20261206-android-composition-clock.md) |
| 2026-12-06 | BF-20261206-ANDROID-COMPOSITION-TGS-01 | Android 应用合成拒绝 TGS 动态图层 | F6 / Android Media3 | 宿主渲染器仅接收静态图像 | API 34 回读 TGS 源偏移、透明像素、循环、单次播放结束和坏文件清理 | [详情](docs/bugfix/BugFix-20261206-android-tgs-composition.md) |
| 2026-12-06 | BF-20261206-IOS-COMPOSITION-TGS-01 | iOS 应用合成拒绝 TGS 动态图层 | F6 / AVFoundation | 宿主渲染器仅接收静态图像，离屏 Lottie 图层需要显式布局 | 回读 TGS 源偏移、透明像素、循环、关键帧、单次播放结束和坏文件清理 | [详情](docs/bugfix/BugFix-20261206-ios-tgs-composition.md) |
| 2026-12-06 | BF-20261206-WEBM-COMPOSITION-ALPHA-01 | WebM RGBA 图层丢失透明度 | F6 / FFmpeg | 默认 VP8／VP9 解码器只读取颜色数据，解码后的颜色还会被重复去预乘 | 回读 VP8／VP9 两帧的透明区、半透明 Alpha 和 RGB | [详情](docs/bugfix/BugFix-20261206-webm-composition-alpha.md) |
| 2026-12-06 | BF-20261206-IOS-WEBM-COMPOSITION-01 | iOS 默认应用合成拒绝 WebM 图层 | F6 / Rust 与 AVFoundation | 宿主缺少能读取 VP8／VP9 的颜色及 Alpha 的通用素材入口 | 授权文件记录、PNG 帧与时间戳、导出 MP4 像素回读 | [详情](docs/bugfix/BugFix-20261206-ios-webm-composition.md) |
| 2026-12-06 | BF-20261206-ANDROID-WEBM-COMPOSITION-01 | Android 默认应用合成拒绝 WebM 图层 | F6 / Rust 与 Media3 | 宿主未声明并消费 SDK 准备的 WebM 帧和时钟 | API 34 回读非等间隔帧、半透明度、循环与裁切，并验证路径边界 | [详情](docs/bugfix/BugFix-20261206-android-webm-composition.md) |
| 2026-12-06 | BF-20261206-NATIVE-ANIMATION-ENTRY-01 | 原生应用缺少绑定动画入口 | F6 / UniFFI | 动画管理器只有宿主构造入口，独立动画构建遗漏共享原生编码模块 | Swift 和 Kotlin 特性开关、本地签名应用的权限与关闭票据回归 | [详情](docs/bugfix/BugFix-20261206-native-animation-entry.md) |
| 2026-12-06 | BF-20261206-SDK-APNG-01 | 动画管理器拒绝 APNG | F6 / Rust 与 SDK 绑定 | APNG 被当作 Lottie JSON 解析，原播放器只按恒定帧率推进 | APNG 真实像素、非等间隔帧、缓存边界及独立 WASM 动画运行 | [详情](docs/bugfix/BugFix-20261206-sdk-apng.md) |
| 2026-12-06 | BF-20261206-TYPED-NATIVE-READINESS-01 | Swift 和 Kotlin 缺少强类型就绪快照 | F6 / UniFFI | 原生仅导出宿主 JSON，应用就绪向量未生成接口 | 无 IM 与标准绑定生成、宿主生命周期及实库双应用票据隔离 | [详情](docs/bugfix/BugFix-20261206-typed-native-readiness.md) |
| 2026-12-06 | BF-20261206-APP-FILE-CLIENT-01 | Swift 和 Kotlin 缺少 `AppSession.file()` | F6 / UniFFI | 应用传输方法已实现，尚未汇集到按启动票据创建的文件接口 | 实库直传、队列、签名下载与票据关闭，标准和兼容接口生成 | [详情](docs/bugfix/BugFix-20261206-app-file-client.md) |
| 2026-12-06 | BF-20261206-NATIVE-MODULE-SELECTION-01 | 原生宿主无法选择启用的模块 | F6 / UniFFI 与桥接 | 构造器未接入内核 `ModuleSet`，桥注册读取编译时模块清单 | 无 IM、标准与 P2P 绑定及真实文件票据合同 | [详情](docs/bugfix/BugFix-20261206-native-module-selection.md) |
| 2026-12-06 | BF-20261206-NATIVE-HOST-LOCALE-01 | 原生宿主无法配置启动语言 | F6 / UniFFI 与平台 HTTP | 原生启动入口总是使用默认启动选项，实例没有语言配置 | 平台签名请求头、单次覆盖、真实清单语言及构建重试 | [详情](docs/bugfix/BugFix-20261206-native-host-locale.md) |
| 2026-12-06 | BF-20261206-STORE-QUOTA-01 | 应用 Store 写入与云同步未校验本地配额 | F6 / Store、SQLite、IndexedDB | 写入事务没有统计当前应用的逻辑用量 | 默认上限、并发竞争、过期回收、拉取页原子重试及原生实库 | [详情](docs/bugfix/BugFix-20261206-store-quota.md) |
| 2026-12-06 | BF-20261206-IM-ERROR-CONTEXT-01 | IM 参数校验、撤回与应答解析丢失 Rust 调试原因 | F6 / IM 与 SDK 错误 | 合并错误记录后 `Debug` 仅显示公共目录字段 | 六项原有断言与助理应答脱敏回归 | [详情](docs/bugfix/BugFix-20261206-im-error-context.md) |
| 2026-12-06 | BF-20261206-NATIVE-STORE-BACKEND-01 | 原生宿主无法选择应用 Store 后端 | F6 / 原生绑定与 Store | Store 构造固定打开应用目录中的 SQLite 文件 | 后端冻结、内存重绑及清理、恢复磁盘数据、真实分发票据 | [详情](docs/bugfix/BugFix-20261206-native-store-backend.md) |
| 2026-12-06 | BF-20261206-NATIVE-LOG-SINK-01 | 原生宿主无法按实例接收脱敏 SDK 日志 | F6 / UniFFI 与 Rust | 原有订阅器按进程初始化，宿主构造器无日志端口 | 两实例分发、签名请求日志、文件路径保护及 Swift Kotlin 验证 | [详情](docs/bugfix/BugFix-20261206-native-log-sink.md) |
| 2026-12-06 | BF-20261206-NATIVE-SECURE-STORAGE-01 | Swift、Kotlin 缺少按键安全存储入口，旧 Keychain 适配器使用过期错误签名 | F6 / UniFFI、Keychain、Keystore | 原生回调只接收命名空间，Swift 构造器仍传入字符串错误 | 旧槽位兼容、返回 9020、重开读取、关闭保留及退出按键清理 | [详情](docs/bugfix/BugFix-20261206-native-secure-storage.md) |
| 2026-12-06 | BF-20261206-WEB-IM-SURFACE-01 | 标准 Web IM 构建导出旧客户端与认证接口 | F6 / WASM 与 npm 包 | 历史客户端由 `im` 一并启用，包入口指向手写声明 | 浏览器导出、npm ESM 与 CommonJS、TypeScript、标准 IM 与显式兼容构建 | [详情](docs/bugfix/BugFix-20261206-web-im-surface.md) |
| 2026-12-06 | BF-20261206-F7-IOS-DEMO-SOURCES-01 | iOS 宿主演示构建缺少 Keychain 与媒体实现 | F7 / iOS 演示 | 演示包只编译生成绑定，旧 Xcode 工程保留已移除文件 | 实际 Xcode 构建、Android 与 iOS 双界面 Wire2 收发和 PG 日志校验 | [详情](docs/bugfix/BugFix-20261206-f7-ios-demo-shared-platform-sources.md) |
| 2026-12-06 | BF-20261206-ANDROID-SDK-COLD-01 | Android 演示首次构建 SDK 阻塞主线程 | F6 / Android 宿主 | 原生绑定加载和构建配置同步运行在主 Looper | 冷启动主线程红绿对照、20 轮签名绑定及 SQLite 写后读、原 IM 界面回归 | [详情](docs/bugfix/BugFix-20261206-android-sdk-cold-start-thread.md) |
| 2026-12-06 | BF-20261206-CONSOLE-WASM-RUST-SIZE-01 | 开发者 WASM 超出发布体积预算 | F6 / 控制台 WASM | 默认 Rust Release 配置生成的完整目录制品在 Binaryen 优化后仍超限 | 默认构建门禁失败，体积配置下三面达标，Chrome 目录及路由隔离合同通过 | [详情](docs/bugfix/BugFix-20261206-console-wasm-rust-size-profile.md) |
| 2026-12-06 | BF-20261206-F6-COMPREHENSIVE-01 | 综合测试入口误拒绝本机 PostgreSQL | F6 / 综合合同 | 非特殊 URL 协议中的 IPv4 被解析为域名 | 回环 IPv4、IPv6、localhost 通过；外部地址和主机重定向被拒绝 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f6-comprehensive-sdk.md) |
| 2026-12-06 | BF-20261206-ANDROID-APK-SURFACE-01 | Android SDK 发布门禁漏扫安装 APK | F6 / Android 发布 | SDK 工作流只扫描了 AAR，staging 夹具未跟进 Kotlin suspend 合同 | APK 路径扫描、三 ABI 字节一致性、缺失或不同 ABI 拒绝发布 | [详情](docs/bugfix/BugFix-20261206-android-apk-surface-gate.md) |
| 2026-12-06 | BF-20261206-OPEN-MIGRATION-LOCK-01 | Open Store 与 Open File 新迁移阻断启动 | core 0100、0101 / 迁移器 | 四份正向和回退 SQL 未写入迁移锁 | 锁清单、嵌入文件合同、基于迁移器的独立网关建库 | [详情](docs/bugfix/BugFix-20261206-open-store-file-migration-lock.md) |
| 2026-12-06 | BF-20261206-SDK-ARTIFACT-SIZE-01 | SDK PR 缺少原生体积检查与六项汇总 | F6 / SDK CI | 原生测量只提供本机脚本，CI 单独保留各项 WASM 报告 | 阻断上限边界、制品配置与源码版本、失败报告留存 | [详情](docs/bugfix/BugFix-20261206-sdk-artifact-size-gate.md) |
| 2026-12-06 | BF-20261206-SDK-LOG-REDACTION-01 | SDK 日志未命中脱敏规则仍重复分配 | F6 / SDK 日志 | 正则借用结果被反复复制，号码归一另外生成中间字符串 | 分配红绿对照、Unicode 与混合脱敏、ARM64 包及实际签名 Store 合同 | [详情](docs/bugfix/BugFix-20261206-sdk-log-redaction-allocations.md) |
| 2026-12-06 | BF-20261206-F7-ANDROID-P2P-ACTIVITY-01 | 同一模拟器上的 P2P 双界面验收等待监听超时 | F7 / Android 验收夹具 | 两个应用同时调度前台 Activity，其中一个等待系统恢复窗口 | 监听回执控制启动顺序，双账号发现与界面收件合同 | [详情](docs/bugfix/BugFix-20261206-f7-android-p2p-activity-order.md) |
| 2026-12-06 | BF-20261206-F7-IOS-P2P-CONTROLS-01 | iOS P2P 粘贴长密文后键盘遮挡发送，界面探针误读端点和展开行 | F7 / iOS P2P 演示 | 多行输入缺少关闭键盘操作，SwiftUI 会组合标签并向展开内容传播父标识 | 实际粘贴 1 KiB 密文、关闭键盘发送、核对监听和展开行 | [详情](docs/bugfix/BugFix-20261206-f7-ios-p2p-controls.md) |
| 2026-12-06 | BF-20261206-F7-HARMONY-P2P-PEER-01 | Harmony 旧连接释放失败时，P2P 显示目标与实际发送目标不一致 | F7 / Harmony P2P 演示 | 已在释放旧句柄之前替换实际连接 | 注入释放失败后，核对界面目标与实际发送目标一致 | [详情](docs/bugfix/BugFix-20261206-f7-harmony-p2p-peer-switch.md) |
| 2026-12-06 | BF-20261206-MOBILE-IM-GATEWAY-01 | Android 与 iOS 双端界面合同缺少独立网关路径 | F6 / 原生 IM 验收 | 跨端测试固定使用内嵌 Wire2，测试进程手动消费消息 | 独立 Auth、独立网关、两个模拟器、断线回补、数据库位置与网关入队日志 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f6-standalone-mobile-im.md) |
| 2026-12-06 | BF-20261206-NATIVE-IM-PUSH-DIALOG-01 | 原生宿主缺少普通私聊通知解析接口 | F6 / UniFFI | Wire2 普通私聊通知查询尚未接入应用绑定的 IM 句柄 | 本机双账号重连、未知与错误种类引用、退出后句柄拒绝以及 Swift/Kotlin 生成接口 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f6-native-im-push-dialog.md) |
| 2026-12-06 | BF-20261206-IOS-IM-PUSH-TAP-01 | iOS 演示无法从系统通知打开普通私聊 | F7 / iOS 通知 | 原演示缺少系统通知桥接，异步代理回调在后台线程触发 UIKit 场景恢复断言 | 在主线程完成系统回调，模拟器点击通知后核对五条离线历史和网关连接状态 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f7-ios-im-notification.md) |
| 2026-12-06 | BF-20261206-ANDROID-IM-PUSH-TAP-01 | Android 演示缺少后台通知进入私聊的路径 | F7 / Android 通知 | 原演示未接入通知权限和启动参数，应用退到后台后连接仍可保持在线 | 应用级生命周期断连，点击通知后核对自动重连、五条离线历史及网关在线状态 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f7-android-im-notification.md) |
| 2026-12-06 | BF-20261206-HARMONY-IM-PUSH-SDK-01 | Harmony 未暴露应用绑定通知接口 | F6 / Harmony N-API | 共享 C ABI 的请求分支和 ArkTS 包装缺少登记和解析 | 真实 N-API 双账号与 PostgreSQL 核对有效引用、令牌轮换、登出注销及失效句柄 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f7-harmony-im-push-sdk.md) |
| 2026-12-06 | BF-20261206-HARMONY-IM-PUSH-ROUTE-01 | Harmony 演示无法从通知进入私聊 | F7 / Harmony 宿主演示 | Ability 未转交通知路由，控制器缺少断连后恢复会话的入口 | 使用本机 N-API 和真实网关核对后台断连、通知路由、五条离线历史以及持久化位置 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f7-harmony-im-notification.md) |
| 2026-12-06 | BF-20261206-IM-PORTABLE-OPEN-01 | 关闭小程序 OAuth 后便携 IM 无法编译 | F5 / IM G2 | Diesel 的 JWKS 装配引用了仅在平台 OAuth 下声明的服务面标记 | 便携路由、兼容宿主认证与迁移依赖边界复验 | [详情](docs/bugfix/BugFix-20261206-im-portable-open-bootstrap.md) |
| 2026-12-06 | BF-20261206-SDK-NATIVE-CI-BOOT-01 | SDK 静态与 Android、iOS 作业启动失败 | F6 / SDK CI | Dart 计数随 Bash 退出，Android 未初始化命令行工具，iOS 仍选停用的运行器 | Linux Dart 红绿复验，Android 安装顺序与 iOS 运行器回归 | [详情](docs/bugfix/BugFix-20261206-sdk-native-ci-bootstrap.md) |
| 2026-12-06 | BF-20261206-HARMONY-DELIST-FIXTURE-01 | Harmony 冷启动断网夹具误返回 HTTP 502 | F7 / 分发验收 | 重开 SDK 会先登记设备，夹具只对启动检查断开连接 | 分别切断已登记实例的启动检查和重开实例的设备登记，三次返回持久化的 9018 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f7-harmony-delisted.md) |
| 2026-12-06 | BF-20261206-SDK-BRAND-CI-01 | SDK CI 未执行品牌扫描 | F6 / SDK CI | 共享扫描只挂在停用的 Rust 工作流 | 工作流接入红绿对照、六项扫描器合同和实际源码扫描 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f6-sdk-brand-ci.md) |
| 2026-12-06 | BF-20261206-SDK-CORE-CLIPPY-01 | SDK CI 缺少默认宿主严格 Clippy | F6 / SDK CI | 工作流只跑原生测试，默认库的 lint 诊断未进入门禁 | Rust 1.96 严格检查、遥测原因边界和工作流接入回归 | [详情](docs/bugfix/BugFix-20261206-sdk-core-strict-clippy.md) |
| 2026-12-06 | BF-20261206-SDK-IM-CLIPPY-01 | IM 配置无法通过 SDK 严格 Clippy | F6 / SDK CI | 群聊 CDN 令牌用单次返回的循环选候选值，IM 构建另有存储和传输告警 | IM 组合严格检查、原生库测试及 WASM 编译 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f6-sdk-im-strict-clippy.md) |
| 2026-12-06 | BF-20261206-SDK-COMPILE-MATRIX-01 | SDK 四目标编译缺少独立的 CI 结果 | F6 / SDK CI | 可选跳过与过宽的反查错误匹配会掩盖缺少目标或 SDK 包 | 必跑矩阵合同、缺少依赖负例和四目标编译 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f6-sdk-compile-matrix.md) |
| 2026-12-06 | BF-20261206-SDK-ANIMATION-SIZE-01 | SDK 体积汇总缺少动画增量校验 | F6 / SDK CI | 只检查各平台总量，未构建同配置的动画对照库 | 双库导出核验、区间边界及缺失或不一致的构建元数据 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f6-android-animation-size-delta.md) |
| 2026-12-06 | BF-20261206-SDK-ANDROID-OUTLINING-01 | ARM64 体积构建的短函数异常展开开销偏高 | F6 / SDK CI | 增加重复指令提取消减代码段的同时生成更多异常展开条目 | 四组同源对照、实际 ELF 和两份签名 APK 的 SQLite 合同 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f6-android-arm64-outlining.md) |
| 2026-12-06 | BF-20261206-SDK-ANDROID-IM-AAR-SIZE-01 | 标准 IM AAR 的 ARM64 库体积偏高 | F6 / Android SDK | 打包入口未应用 ARM64 体积配置 | ARM64 参数隔离、签名 APK 与 AAR 库一致及真实双宿主断线补齐 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f6-android-im-aar-size.md) |
| 2026-12-06 | BF-20261206-F5-ENVELOPE-GATE-01 | 专用 IM CI 缺少消息信封实库同步 | F5 / IM G2 | 信封关闭时的 RPC 合同已接入，收件箱、同步及独立 Wire2 实库用例缺少执行步骤与触发路径 | 配置红绿回归、真实 PostgreSQL 与 Redis 上的跨节点恢复和收件箱合同 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f5-im-envelope-gate.md) |
| 2026-12-06 | BF-20261206-F7-P2P-CROSS-SIM-01 | Swift P2P 探针无法使用当前宿主配置和命令行凭据存储 | F7 / 原生 P2P 验收 | 配置新增字段，命令行探针缺少应用 Keychain 权限，跨模拟器 UDP 子进程需隔离标准输入 | Swift 探针编译、跨模拟器双向证书直连、Android 重启后邮箱重复拉取及确认删除 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f7-android-ios-p2p.md) |
| 2026-12-06 | BF-20261206-F6-P2P-ISSUER-01 | P2P 证书换钥拒绝返回协议层诊断 | F6 / 应用会话 | 证书校验返回时缺少宿主错误转换 | 真实签发与 Wire2 验证公钥可用、撤下拒绝、恢复通过，专用 IM G2 新增回归 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f6-p2p-issuer.md) |
| 2026-12-06 | BF-20261206-F7-WEB-BR06-CI-01 | Web 桥 BR-06 只在手动运行时测量 | F7 / IM G2 | 专用工作流准备了浏览器夹具，但未启用性能合同 | 实际 Chrome 和 WebKit 各四条路径千次采样，加入超预算对照与必需执行回执 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f7-web-br06-ci.md) |
| 2026-12-06 | BF-20261206-F6-NATIVE-TASK-SIZE-01 | 绑定执行器为大量异步调用生成重复任务代码 | F6 / 原生绑定 | Tokio 调度器按每个具体 future 和工厂实例化 | ARM64 实测减少 402,752 字节，两份签名 APK 各通过 20 轮绑定和 SQLite 合同 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f6-android-async-erasure.md) |
| 2026-12-06 | BF-20261206-F6-UNIFFI-FUTURE-SIZE-01 | ARM64 Android 异步绑定体积偏高 | F6 / UniFFI | 每个生成的异步封装各自实例化轮询和取消流程 | 库实测减少 318,376 字节，验证返回值、取消提醒、两份签名 APK 及绑定兼容性 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f6-android-uniffi-erasure.md) |
| 2026-12-06 | BF-20261206-F5-OFFLINE-ENQUEUE-BASELINE-01 | IM 基线缺少离线派发和持久重试入队数据 | F5 / 独立网关 | 原测量只覆盖 WebSocket 出站队列 | 独立网关对照及候选回执，100 条重试提交和独立 worker 读回 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f5-offline-enqueue.md) |
| 2026-12-06 | BF-20261206-F6-ANDROID-IM-FEATURE-DELTAS-01 | SDK 体积门禁缺少 IM 和 P2P 增量 | F6 / SDK CI | 汇总只接收动画制品 | 同源五份 Android 制品、四项偏差及缺少先决报告回归 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f6-android-im-feature-deltas.md) |
| 2026-12-06 | BF-20261206-F6-IM-REFLECTION-SIZE-01 | IM SDK 反射描述符占用体积偏高 | F6 / 原生与 WASM | 历史消息反射把源码位置和注释嵌入发布库 | 逐项核对协议定义，Chrome 附件历史回归和 Android 签名 AAR 合同，ARM64 库减少 1,388,544 字节 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f6-reflection-descriptor.md) |
| 2026-12-06 | BF-20261206-F6-ANDROID-UPLOAD-SIZE-01 | 文件上传重复生成异步传输代码 | F6 / SDK 文件上传 | 同一上传流程为每种进度回调类型生成独立状态机 | 双制品同配置体积对照、上传与续传回归、签名 APK 本机联调 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f6-android-upload-size.md) |
| 2026-12-06 | BF-20261206-F5-STANDALONE-PUSH-METRICS-01 | 独立 IM 网关缺少推送凭据拒绝指标 | F5 / IM 网关 | 供应商结果只通过终态记录和通知处理，独立 HTTP 服务没有采集路由 | 进程采集 404 → 200、供应商归类、双网关联调与停机排空 | [详情](docs/handoff/TASK-SNAPSHOT-2026-12-06-f5-standalone-push-metrics.md) |
