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
