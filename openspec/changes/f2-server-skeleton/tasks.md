# Tasks

## 1. 测试盘点与测试环境（第 1 周，BE2）

- [x] 1.1 按 `migration/backend-copy-plan.md` §6 盘点上游 `crates/backend/tests/*`，产出 `docs/migration/test-inventory.md`（keep / gate im / gate scylla / delete / required-features 五类及文件数）；验证：`node scripts/migrate/test-inventory-check.mjs` 断言清单覆盖上游 tests 目录全部文件且无重复归类
- [x] 1.2 在 f1 测试运行器上配置 mp 专用的 PG17 + Redis 7 + MinIO 环境变量与数据库名 `mp_platform`（`scripts/migrate/test-env.sh run -- <cmd>`）；验证：`scripts/migrate/test-env.sh run -- psql -c 'select version()'` 输出 PostgreSQL 17（依赖：f1 任务 2.4）

## 2. 复制、删减与 feature 门控（第 2 周，BE2）
- [x] 2.1 复制 `crates/backend → crates/mp-server`、`crates/im-protocol → crates/mp-im-protocol`、`crates/infra`、`tools/ab-migrate → tools/mp-migrate`、`db/`、`deploy/`，加入 workspace members；验证：`cargo metadata` 列出 `mp-server`、`mp-im-protocol`、`mp-migrations`、`mp-migrate`（依赖：f1 任务 1.1）
- [x] 2.2 删除 `backend-copy-plan.md` §2 的全部 delete 项（assistant / contacts / billing、社交仓储与测试、`sdk_backend_integration_test`、dev-dep `uakweb-sdk-core`）；`p2p/**` 按 ADR-0001 保留并归入 `im`，`messaging/**` 内社交 handler 按 §2.6 留到 f5 删除，迁移按 §5 不删链只分组；messaging 编译依赖的 delete 项改为整文件 `im` 门控暂留，暂留记录见 `git show 4f5c04f8:docs/migration/im-legacy-keep.md`（退役由 [F5 任务 1.4](../f5-im-p2p-runtime/tasks.md) 验收）；验证：`git ls-files crates/mp-server/src crates/mp-server/tests | rg -v '^crates/mp-server/src/messaging/' | rg 'assistant|contacts|billing|matchmaking'` 的输出在 F2 验收时只含暂留文件
- [x] 2.3 按 §3 改写 `crates/mp-server/Cargo.toml` features 与可选依赖（新增 `im`、`analytics-duckdb`、`analytics-clickhouse`，删 `p2p`，`[[test]] im_* required-features`）；验证：`cargo metadata --format-version 1 | jq '.packages[]|select(.name=="mp-server").features|keys'` 与 §3 列表一致
- [x] 2.4 按 §2 与 §4 给 `lib.rs`、`main.rs`、`api/mod.rs`、`services/mod.rs` 加 `cfg(feature="im")`，提取 `bootstrap_im(...) -> Option<ImRuntime>`；验证：`cargo check -p mp-server --no-default-features --features diesel-backend` 通过
- [x] 2.5 处理隐式依赖：`services/file.rs` 引入默认 no-op 的 `MediaHook`，IM 仓储工厂移到整文件门控的 `repository/im_factory.rs`，`auth.rs` 改用 `auth_session_outbox` 事件；验证：`cargo check -p mp-server` 与 `cargo check -p mp-server --features im` 均通过
- [x] 2.6 上游迁移分组：`migrations/`（core）与 `migrations-im/`，删除 `p2p_*` 两个迁移，`mp-migrate up` 增加 `--set core|core,im`；验证：`rg -l 'p2p_' crates/mp-server/migrations crates/mp-server/migrations-im` 输出为空，`mp-migrate up --set core` 与 `--set core,im` 在空库依次成功

## 3. 改名与编译矩阵（第 2–3 周，BE2）
- [x] 3.1 按 §7 执行 `ab_ → mp_`、`AB_ → MP_` 改名（保留 `ab_im` schema 名与 GUC `ab.tenant_id`），人工复查字符串字面量；验证：`rg -n '\bab_' crates/mp-server/src | rg -v 'ab_im|ab\.tenant_id'` 输出为空
- [ ] 3.2 清除品牌词并接入 f1 `brand-check`；验证：`brand-check` 作业在 PR 上绿（依赖：f1 任务 2.10）
- [x] 3.3 配置文件按 §1 删 `[messaging]`、`[updates]`、`[p2p]`、`[billing]`，新增 `MP_ROLE`、`SEARCH_ENGINE`、`ANALYTICS_BACKEND`、`HOST_SIGN_WINDOW_SECS`、`WORKER_*`、`SHUTDOWN_*`、`MP_INSTANCE_COUNT`；`AppConfig::load()` 提前到启动第一步；验证：单测 `should_load_layers_in_order_when_env_overrides` 断言 default → RUN_MODE → local → `APP__` 覆盖顺序
- [x] 3.4 实现 `roles.rs`：`MP_ROLE` 逗号多值解析与角色 → HTTP 面 / worker 映射（`services/mp-server.md` §4）；验证：`should_parse_api_and_auth_when_role_is_comma_list`、`should_fail_startup_when_role_unknown` 通过
- [ ] 3.5 跑通五种编译组合（默认、`--no-default-features --features diesel-backend`、`--features im`、`--features scylla-backend,redis-cache,mq-nats,search-typesense,otel`、`--all-features`），`--all-features` 中 analytics 失败时登记到 f4；验证：f1 `test-features`、`test-no-default` 作业在 `crates/mp-server` 上运行且除已登记项外全绿（依赖：f1 任务 2.6）
- [x] 3.6 默认构建不含 IM 符号；验证：`cargo build -p mp-server && nm target/debug/mp-server | grep -c messaging` 输出 0

## 4. 上游非 IM 测试移植（第 1–3 周，BE2）

- [x] 4.1 移植仓储契约测试：tenant / user / menu / file / document / tenant_app_mapping / auth_refresh_session / auth_session_outbox（含 failure 与 native architecture）；验证：`cargo test -p mp-server --test tenant_repository_postgres_contract_test --test user_repository_postgres_contract_test --test menu_repository_postgres_contract_test --test file_repository_postgres_contract_test` 等全绿（CT-01、CT-02、CT-03、CT-25）
- [x] 4.2 移植 `casbin_integration_test`（`policy.csv` 已清空 IM 策略，用测试夹具策略）；验证：CT-04 通过（种子策略由 f3 提供后复跑）
- [x] 4.3 移植 cache / mq / storage / file 系列测试（`cache_integration_test`、`mq_integration_test`、`storage_integration_test`、`file_storage_integration_test`、`file_api_abort_regression_test`、`file_id_structure_test`、`file_media_metadata_contract_test`、`db_connection_test`、`diesel_like_escape_contract_test`、`pg_test_db_harness_contract_test`、`production_repository_backend_contract_test`、`app_id_scope_static_contract_test`）；验证：上述测试在 `test-env.sh` 下全绿
- [x] 4.4 移植观测测试（`monitoring_endpoint_test`、`sensitive_logging_contract_test`、`observability_alert_fixture_contract_test`、`grafana_dashboard_drilldown_contract_test`、`business_alert_live_script_contract_test`、`redis_observability_runtime_test`、`minimal_property_tests`，`otel_*` 在 `otel` feature 下）；验证：CT-27 通过（CT-30 的告警规则文件与契约测试见任务 13.5）
- [x] 4.5 移植 feature 测试：`search_*` 与 `embedding_provider_test`（`search-typesense`）、`auth_session_outbox_nats_*`（`mq-nats`）、`*_scylla_*` 非 IM 部分与 `storage_parity_contract_test`（`scylla-backend`）；验证：对应 `cargo test -p mp-server --features …` 全绿，CT-26 通过
- [ ] 4.6 严格模式全量：`scripts/test/run-cargo-test-strict.sh` 在默认 feature 下退出码 0，无 `Skipping`、无未登记 `#[ignore]`；验证：CI `test-default` 作业绿并附严格脚本输出
- [x] 4.7 `cargo clippy -p mp-server --all-targets -- -D warnings` 清零（默认与 `--features im` 两种构建；上游存量约 132 处），只做机械修正，不改行为；验证：两种构建的 clippy 退出码 0，第 4 组测试仍全绿

## 5. 错误码、信封、i18n、分页与七个面（第 3–5 周，BE1）
- [x] 5.1 `ErrorCode` 枚举补齐 `error-codes.md` 全部码（含 1004–1006、1104–1105、1206、1303–1304、1603、3000–3902、3404、3419），实现 `http_status()`、`i18n_key()`、`retryable()`；验证：`error_code_dictionary_contract_test` 与 `docs/contracts/error-codes.json` 逐项相等且无 9000–9199（依赖：f1 任务 4.6）
- [x] 5.2 信封：`ErrorResponse{code,error_key,message,details,request_id}`、`SuccessResponse`、`PagedResponse`，`code=1000` 内部原因只记日志；验证：golden 测试 `envelope_golden_test` 覆盖成功、分页、错误三种 JSON，1000 响应体不含内部错误文本
- [x] 5.3 三份 `locales/*.toml` 删 IM 词条、补全部 `error_key`；启动时 key 集合比对失败即退出；验证：`should_fail_startup_when_ja_jp_missing_key` 与三语 key 集合相等测试通过
- [x] 5.4 语言协商（`?lang` → `users.locale` → `Accept-Language` → 租户默认 → `zh-CN`，只取支持列表）与 `Content-Language`；验证：`locale_negotiation_test` 表驱动 6 例通过
- [x] 5.5 分页提取器：页码分页（page ≥ 1、page_size 1–200、sort 白名单、`estimated`）与游标分页（base64url `(sort_key,id)`、limit 1–100、24h 过期 1004）；验证：`pagination_extractor_test` 覆盖越界 1001、非白名单排序 1001、过期 / 篡改游标 1004
- [x] 5.6 修订冲突助手：`expected_revision` 不匹配 → 3901 + `details.current_revision`，不写入；验证：`should_return_3901_with_current_revision_when_expected_revision_stale` 通过
- [x] 5.7 `surfaces/` 装配七个面与 `AppState`（`services/mp-server.md` §6），`default_service` 返回 404 / 1002 信封；验证：`should_return_1002_when_route_not_mounted` 对未知路径与 catalog 中未挂载方法各一例通过（依赖：f1 任务 4.2）
- [x] 5.8 `RequestId` 中间件（UUID v7 校验、非 v7 重新生成、响应头与错误体回写）；验证：`request_id_middleware_test` 3 例通过
- [x] 5.9 控制台链按执行顺序装配，`Auth` 按前缀校验 aud（验证器 trait 由 f3 实现，本组用测试替身），`CasbinGuard` 的 `obj` 取 `mount` 写入的方法 ID、`dom` 取租户 UUID 或 `*`；验证：`console_chain_order_test` 断言未认证 1102 且 Casbin 计数不变、无权限 1103 且无幂等记录、aud 交叉 1102
- [x] 5.10 公开 / 分发 / 授权中心 / 开放 API 链与凭据中间件 trait 槽位（HostSignature、ManifestToken、OAuthClientAuth、DeviceSession、OAuthBearer、Scope），OAuth 错误体加 RFC 6749 字段；新增 `mp-server routes --json` 输出已挂载方法 ID；验证：`surface_chains_test` 断言分发缺签名 3401、开放 API 缺 scope 3419、`/oauth2` 错误含 `error`，`mp-server routes --json` 被 f1 覆盖率报告读取
- [x] 5.11 安全头与 CORS：`Cache-Control: no-store`（`/.well-known/*` 为 `max-age=300`）、控制台与公开面白名单 CORS、分发与开放 API 无 CORS 但接受 `Origin: null`；验证：`security_headers_test` 4 例通过
- [x] 5.12 SDK 版本门 1006 与 `GET /api/v1/version`（嵌入 `catalog.json` 的 `contract_release_id`）；验证：`should_return_426_1006_when_sdk_older_than_min` 与版本接口比对 `catalog.json` 的测试通过
- [x] 5.13 feature 关闭的专用码：搜索 3500、分析 3600、IM 3800 的“已挂载但关闭”响应包装；验证：`feature_disabled_codes_test` 在默认构建下对受 `im` 门控的路由返回 3800，`SEARCH_ENGINE=none` 返回 3500
- [x] 5.14 健康端点：`/live`、`/ready`（db、migrations、audit、storage 阻塞；redis、search、analytics 为 degraded）、`/metrics`；验证：`health_ready_test` 覆盖 Redis 停止仍 200、DB 停止 503

## 6. mp-migrate 与全量 DDL（第 4–6 周，BE1）
- [x] 6.1 按已接受的 ADR-0001、ADR-0002（`docs/adr/`）落实 DDL 约束：分区表主键与唯一约束含 `created_at`、`tenants` / `host_app_key` / `member_invite` 的 RLS 策略、`auth_session_outbox` 并入 0001、`admin_logs` / `documents` 归 im 组、上游 `audit_logs` 不建；验证：`mp-migrate up` 在空库成功、`mp-migrate check` 对 `rls-exempt.json` 全覆盖、ADR 编号在 `adr-check` 中登记（依赖：f1 任务 1.6、4.12）
- [x] 6.2 `crates/infra/migrations` 改名 `mp-migrations`：保留 `lock.rs`（Changed / Unlocked / Missing）、`guard.rs`（仅回环）、`runner.rs`、`bootstrap.rs`，嵌入 `db/migrations/core` 与 `db/migrations/im` 两个集合（`cfg(feature="im")`）；验证：`cargo test -p mp-migrations` 中 lock 三类错误与 guard 拒绝远端主机的测试通过
- [x] 6.3 编写 `0000_mp_platform`（`uuid_v7()`、`sha256` 与 `environment` DOMAIN、`touch_updated_at()`、`idempotency_key`、`platform_settings`、`worker_lease`、`async_job`）与 `0001` 沿用表及加列（按 ADR 结果）；验证：`migration_0000_contract_test`、`migration_0001_contract_test` 空库 up、RLS 生效、down 可逆通过（`0001b_casbin_domain_uuid` 由 f3 编写并纳入同一锁文件）
- [x] 6.4 编写 `0002_mp_saas`–`0005_mp_miniapp`（含 `pg_trgm` 与 `ix_miniapp_name_trgm`）；验证：对应 `migration_000N_contract_test` 通过
- [x] 6.5 编写 `0006_mp_review`–`0009_mp_auth`（`version_code_seq`、`trg_review_no_self`、`ck_code_ttl`、`access_token` / `device_session` 日分区父表 + 8 个日分区）；验证：对应契约测试通过，`pg_inherits` 中 `mp_auth.access_token` 有 8 个分区
- [x] 6.6 编写 `0010_mp_search`–`0014_mp_file`（`generation_seq`、`audit_log` / `analytics_outbox` / `webhook_delivery` / `release_event` 月分区父表 + 3 个月分区、`ck_two_person`）；验证：对应契约测试通过
- [x] 6.7 按 ADR-0007 由上游全链导出 `ab_im` 基线 `db/migrations/im/0100_ab_im_baseline`（只含 IM 表，核心表不迁入 `ab_im`，不建 `p2p_peers` / `p2p_mailbox_items`），写锁；验证：默认构建 `mp-migrate up` 后无 `ab_im` schema 且 pending=0，`--features im` 构建追加执行成功且 `mp-migrate check` 通过（f5 依赖本任务）
- [x] 6.8 写锁工具 `node scripts/migrate/lock.mjs add` 与 `migrations.lock.json`（含 `irreversible` 标记）；验证：CT-28 `migration_lock_contract_test` 断言锁与嵌入文件一致
- [x] 6.9 `db/roles.sql`：14 个 `mp_*` 域的 `_app`、`_readonly`、`_worker` 与 `mp_migrator`、`mp_ops_readonly`，outbox 表对各域 `_app` 授 INSERT（`services/mp-server.md` §7）；验证：连续执行两次后 `\dp` 输出一致
- [x] 6.10 `db/rls.sql`：类 A 遍历策略、类 B 父表 EXISTS 策略、类 C 豁免（design Decision 3）；验证：连续执行两次后 `pg_policies` 一致，`rls_policy_contract_test` 对每类各一张表断言策略存在
- [x] 6.11 `mp-migrate check`：lock + pending=0 + RLS 覆盖（读 `docs/detailed-design/db/rls-exempt.json`）+ 连接角色非属主；验证：新增未隔离表、待执行迁移、以 `mp_migrator` 连接三种夹具各使 `check` 失败并输出原因
- [x] 6.12 expand-only 检查（正则 + `pg_query`，`-- contract` 单独成迁移放行）接入 f1 `migrations` 作业；验证：含 `DROP COLUMN` 的普通迁移夹具失败、带 `-- contract` 的夹具通过
- [ ] 6.13 全链可逆验证脚本（`up → down → up`，跳过 `irreversible`）与上一发布快照 up；验证：`scripts/migrate/reversibility.sh` 在 CI `migrations` 作业中绿
  - 2026-12-06 本机 Docker PostgreSQL 从 141 条 core 与 im 迁移的快照升级到 142 条，包含一条新的并发索引夹具。完整回滚、重建和角色幂等验证通过，4,748 行结构指纹一致。CI 基线检查仍待处理历史告警。 [本机记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-06-f2-concurrent-index-migrations.md)
- [x] 6.14 启动迁移断言（pending > 0 → 退出码 3）与 `scripts/local/mp-db.sh up`（迁移 + roles + rls 一键）；验证：`should_exit_with_code_3_when_migrations_pending` 通过，`mp-db.sh up` 后 `mp-migrate check` 通过
- [x] 6.15 把仓储与测试夹具从上游链切到 `db/migrations`，`diesel print-schema` 重生成 `schema.rs`（IM 表放 `schema_im.rs`，门控）；验证：第 4 组全部测试在新迁移集上仍全绿

## 7. 四层租户隔离（第 5–6 周，BE1）

- [x] 7.1 `TenantIsolationMiddleware`：租户来自身份；`X-Tenant-Id` 仅 admin scope 且 system tenant 身份生效、否则忽略；租户状态 1303 / 1301（分发 3301）/ 1300，30 秒缓存；验证：`tenant_isolation_middleware_test` 覆盖切换、忽略、三种状态共 6 例
- [x] 7.2 `TenantTx::run`（事务局部 `ab.tenant_id`）与连接复用不泄漏；验证：`should_have_empty_tenant_setting_when_connection_reused_after_commit` 通过
- [x] 7.3 `TenantTx::run_system(SystemScope)`：system tenant UUID + `SET LOCAL ROLE mp_ops_readonly | mp_<d>_worker`，写白名单 `tenants`、`tenant_plan`、`approval`、`audit_log`；验证：`should_reject_system_write_when_table_not_whitelisted` 与白名单写成功两例通过
- [x] 7.4 `assert_tenant_predicate!`（diesel Instrumentation + `pg_query`，识别 `tenant_id` 谓词或 `/* system */`）；验证：故意遗漏谓词的夹具仓储测试失败并输出 SQL，带 system 标记的查询通过
- [x] 7.5 共有用例套件 `tenant_rls_shared_cases!`（未设租户 0 行、未设租户写拒绝、租户 B 看不到 A），应用到第 4 组全部仓储测试与本 change 新增的全部仓储（`rls-exempt.json` 的 `exempt` 表除外）；`docs/migration/tenant-predicate-backlog.md` 中 f2 负责的条目清零（用户决定 2026-11-02 方案 C：user / 会话 / 会话 outbox 仓储归 f3 任务 2.10 清零）；验证：`cargo test -p mp-server --test '*_postgres_contract_test'` 全绿，`repository_tenant_predicate_test` 通过，backlog 的 f2 小节为空
- [x] 7.6 服务启动拒绝属主角色连接；验证：`should_fail_startup_when_connection_role_owns_tables` 通过
- [x] 7.7 Casbin 域隔离：用夹具策略验证跨域角色无效与 `*` 域平台角色；验证：`casbin_domain_isolation_test` 两例通过（真实种子策略依赖 f3 的 Casbin 种子任务，届时复跑 CT-04）

## 8. 闸口 G2（第 6 周，BE1）

- [ ] 8.1 删除 f1 workflow 中 `crates/mp-server` 的 `NOT_YET_PRESENT` 豁免，使编译矩阵、`contract-pg17`、`migrations` 作业对 mp-server 真正阻断；验证：workflow 中该豁免行已删除，主干对应作业绿
- [ ] 8.2 G2 证据：默认 feature 严格模式全绿；RLS 未设租户必拒（7.5 套件）；tenant-predicate-backlog 中 f2 负责的条目为零（f3 负责的条目在 f3 闸口清零）；`db/migrations` 0000–0014 空库 up + roles + rls + `mp-migrate check` 通过；验证：`docs/gates/G2-f2.md` 记录 CI 运行链接、测试计数与 `mp-migrate status` 输出，由 BE2 复核

## 9. 幂等（第 7 周，BE1）
- [x] 9.1 `mp-infra::idempotency` 仓储：`(tenant_id, surface, principal, request_id)` 查询与插入、24h `expires_at`；验证：CT-05 `idempotency_repository_postgres_contract_test` 的同键同哈希回放、不同哈希、过期三例与 RLS 共有用例通过
- [x] 9.2 幂等中间件：接受 body / 表单 / 头三种 `request_id`，`request_hash` 规范化（去 `request_id`、multipart 取字段 + 文件 sha256），命中重放带 `X-Idempotent-Replay: true`，不同哈希 3900；公开面主体 `anon:<HMAC(ip)>`；验证：`idempotency_middleware_test` 覆盖三种来源、重放、3900、不同主体互不重放
- [x] 9.3 在 `TenantTx` 提交前写幂等记录，并发同键靠主键等待实现只执行一次，回滚不保存；只为 catalog `idempotent: true` 的方法保存（`auth.login`、`auth.refresh` 等标为 false，其响应含令牌，不得落库；9.2 的 `Idempotent` 装饰器已按同一标志跳过）；验证：`should_execute_once_when_10_concurrent_duplicates`（业务表 1 行、9 个重放）与 `should_reexecute_when_first_attempt_rolled_back` 通过

## 10. worker 框架（第 7–8 周，BE1）
- [x] 10.1 `Worker` trait 与 `run_with_lease` 抢占（`INSERT … ON CONFLICT … WHERE expires_at < now() RETURNING fencing`）；验证：`should_grant_lease_to_one_holder_when_two_compete` 通过
- [x] 10.2 心跳续约（`lease_ttl/3`）与失主取消；验证：`should_cancel_when_heartbeat_updates_zero_rows` 通过，`mp_worker_lease_held{name}` 随之归零
- [x] 10.3 栅栏：`WorkerCtx::tx()` 开头 `SELECT … FOR SHARE` 校验 `(name, holder, fencing)`（随后 `SET LOCAL ROLE mp_<d>_worker`、不设租户，走 RLS `p_worker_all`；这不是 `run_system` 的系统租户模式，不受其写白名单约束）；验证：`should_rollback_stale_holder_write_when_fencing_advanced` 通过
- [x] 10.4 有界批（`FOR UPDATE SKIP LOCKED LIMIT batch_limit`）、满批立即下一轮、空批休眠、错误退避 1s→30s 与 `mp_worker_tick_errors_total`；验证：用可推进时钟的 `worker_scheduling_test` 断言 2500 行三轮、6 次失败的退避序列
- [x] 10.5 按 `MP_ROLE` 启动 worker（`worker` / `all`，`signing_key_rotation` 允许 `auth`）；验证：`should_start_no_worker_when_role_is_api` 与 `should_start_all_platform_workers_when_role_is_worker` 通过

## 11. outbox、异步任务、分区与 TTL（第 8–9 周，BE1）
- [x] 11.1 `OutboxWriter` trait（只接受租户事务连接）；验证：`should_leave_no_outbox_row_when_business_tx_rolls_back` 通过
- [x] 11.2 通用 outbox 中继（`OutboxSource` / `OutboxSink`，四张表映射，持久化 `attempts` 与退避，`mp_outbox_pending{domain}`）；为 `search_outbox` 增加 `next_attempt_at`，为 `analytics_outbox` 增加 `attempts`、`next_attempt_at`；用测试 Sink 验证首次失败重试、成功标记、积压指标
- [x] 11.3 `async_job` 创建接口助手（返回 `job_id`）与 `async_job_runner`（`pending → running → done | failed`，`attempts ≥ 3` 失败，换主时 `running → pending`）；验证：`async_job_runner_test` 覆盖完成、三次失败、崩溃恢复三例
- [x] 11.4 `partition_maintainer`：日分区预建 7 天、删 8 天前；月分区预建 3 个月、按保留期删除，`audit_log` 先导出归档、导出失败不删；验证：`partition_maintainer_test` 用可推进时钟断言日 / 月滚动与导出失败保留
- [x] 11.5 `ttl_cleaner` 框架（每批 1000、批间释放事务）并接入 `idempotency_key`；其他表的清理项由各属主模块注册；验证：`should_delete_5000_expired_keys_in_5_batches` 通过

## 12. 分级限流（第 9–10 周，BE1）
- [x] 12.1 改造 `HttpRateLimiter`：头名改为 `RateLimit-Limit/-Remaining/-Reset` + `Retry-After`，`KeyStrategy::{Ip, Tenant, Credential(kind)}`；验证：`rate_limit_headers_test` 断言正常响应额度头与 429 `code=1005`
- [x] 12.2 IP 维度用于公开面与授权中心面（默认 120 / 60s）；验证：`should_return_1005_on_121st_request_from_same_ip` 通过
- [x] 12.3 控制台租户维度在身份之后、按 `tenant_plan.rate_limit_rpm`（600 / 3000 / 自定义）；open API bearer method decorator 接入时复用该 limiter；验证：`should_limit_basic_tenant_at_600_rpm_without_affecting_others` 通过
- [x] 12.4 凭据维度与默认值配置表（清单令牌 60、每 IP 清单 1200、每宿主 ≥ 20000、搜索每宿主 3000、`launch.check` 每设备 30、OAuth token 端点 300 rpm）；验证：`credential_rate_limit_test` 用清单令牌维度断言第 61 次 1005（f3 / MVP3 在路由上选用维度）
- [x] 12.5 Redis 不可用降级为进程内固定窗口（阈值 = 全局 / `MP_INSTANCE_COUNT`）；验证：`should_fallback_to_in_process_window_when_redis_down`（3 实例、第 41 次 1005）通过

## 13. 启动序列、观测与优雅停机（第 10 周，BE1）
- [x] 13.1 启动序列按 `services/mp-server.md` §3：审计不可用启动失败、存储失败启动失败、Redis 不可用降级继续；验证：L2 `startup_sequence_test` 三例通过
- [ ] 13.2 观测：复制 `crates/infra/observability` 的分级与脱敏，请求日志必填字段（`op` = 方法 ID、`surface`、`tenant_hash` 等），`Secret<T>` 包装凭据配置；`log-leak` 作业注入 `MP_SENTINEL_` 语料；验证：CT-27 通过，`log-leak` 作业命中 0（依赖：f1 任务 2.6 的作业骨架）
- [x] 13.3 指标：`mp_http_requests_total{surface,code}`、`mp_worker_lease_held{name}`、`mp_worker_tick_errors_total{name}`、`mp_outbox_pending{domain}`；验证：`metrics_catalog_test` 断言 `/metrics` 含上述指标名
- [x] 13.4 优雅停机：信号 → `ready=false` → 等 `SHUTDOWN_DRAIN_SECS` → 取消 worker（≤ 30s，删租约）→ HTTP 停止（≤ 15s）→ 退出码 0；验证：L2 `graceful_shutdown_test` 断言 `/ready` 立即 503、3 秒在途请求完成、租约行被删除
- [ ] 13.5 告警规则：新建 `config/prometheus/alerts.mp.rules.yml`，覆盖 `ops/observability.md` §6 全部告警 ID（P0 最小集先行）；验证：CT-30 `alert_rules_contract_test` 断言规则文件包含 §6 的每个 ID 且表达式引用的指标在 `/metrics` 中存在
  - 2026-12-10 `A-PG-REPL` 补齐同步副本仍可查询时的 WAL 接收中断信号。Docker PostgreSQL 17.12 同步主从、postgres_exporter 和 Prometheus 验证 `pg_up=1`、回放延迟为 0 时，WAL 断开持续两分钟触发告警，重连后消除。 [实库回执](../../../docs/handoff/TASK-SNAPSHOT-2026-12-10-f2-pg-replication-alert.md)
  - 2026-12-04 本地监控 Compose 和服务端配置均加载平台规则，修复十个迁移后失效的配置挂载。`promtool` 验证四份规则，本机 Prometheus 规则 API 核对 83 条规则和 22 个平台告警 ID。各业务触发后的 `/metrics` 样本及部署采集继续验收。 [阶段回执](../../../docs/gates/evidence/f2-local-observability-rules-20261204/receipt.json)
  - 2026-12-05 补齐 `A-MANIFEST-TOKEN` 的拒绝计数，`/metrics` 输出文档规定的三种原因。Prometheus 规则用例覆盖基线和持续峰值。其它告警的业务触发与 exporter 采集仍需逐项验收。 [回归记录](../../../docs/bugfix/BugFix-20261205-manifest-token-alert-counter.md)
  - 2026-12-05 Device 与开发者令牌路由接入 `A-OAUTH-FAIL`、`A-OAUTH-REUSE` 的固定标签计数。合同验证认证拒绝样本和 HTTP 分母，Prometheus 用例覆盖授权失效基线及持续失败与重用。 [回归记录](../../../docs/bugfix/BugFix-20261205-oauth-token-alert-counters.md)
  - 2026-12-05 `A-ANALYTICS-LAG` 接入按后端导出的分析积压年龄，重试期间继续计入未确认行。Prometheus 用例覆盖阈值边界、持续超限与恢复。 [回归记录](../../../docs/bugfix/BugFix-20261205-analytics-flush-lag-alert.md)
  - 2026-12-05 搜索查询库按面、引擎和兜底情况导出 `A-SEARCH-DOWN` 所需计数。实库 13 项、无引擎编译及规则用例通过，HTTP 路由接线由 MVP2 搜索后端跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261205-search-fallback-alert.md)

## 14. 闸口复核与 F 退出（第 10 周、第 14 周，BE1）

- [ ] 14.1 第 10 周交接：第 5、7、9–13 组全部测试在 CI 绿，覆盖率改动行 ≥ 90%；向 f3、f4、f5 与 MVP1 交付 `docs/server/README.md`（如何挂载方法、写 TenantTx、注册 worker、写 outbox、选限流维度）；验证：`coverage` 作业绿，README 中示例代码被 `cargo test --doc -p mp-server` 编译通过
- [ ] 14.2 第 14 周 G4 复核 F 退出标准第 1–3 条：全部 feature 组合（含 `im`、`scylla-backend`、`search-*`、`analytics-*`）编译通过；上游后端测试全绿；RLS 未设租户必拒、Instrumentation 断言租户谓词；验证：`docs/gates/G4-f2.md` 记录 CI 运行链接与计数（依赖：f4 任务 13.1、13.3（分析双后端合入）、f5 任务 2.1–2.6（IM 测试移植合入））

## CI 跟进（GitHub Actions 计费恢复前暂缓勾选）

以下记录区分本地证据和剩余验收。需要 CI 结果的任务在作业恢复后按原条件复核。
- 3.2：本地 `node scripts/ci/brand-check.mjs` 输出 clean（2026-10-30）。
- 4.6：本地 `scripts/migrate/test-env.sh run -- scripts/test/run-cargo-test-strict.sh --label mp-server-default -- cargo test -p mp-server --no-fail-fast` 退出码 0（680 通过、0 失败；唯一 ignored 测试 `should_exit_with_code_3_when_migrations_pending` 用 `--ignored` 补跑通过），`ignore-check` clean（2026-10-30）。CI `test-default` 作业已于 2026-11-02（任务 8.1 时）改为默认 feature 加严格脚本（`cargo test --workspace --no-fail-fast`），`--all-features` 留给 `test-features` 作业；CI 恢复后以该作业结果勾选。
- 3.5：本地五种组合 `cargo check -p mp-server --all-targets` 全部通过，`--all-features` 下 analytics 无失败，无需登记到 f4（2026-10-30）。
- 8.1：`rust.yml` 已删除 mp-server 的全部 `NOT_YET_PRESENT` 豁免（以及失效的 `db/migrations/core` 豁免），`contract-pg17` 改用 `scripts/test/contract-targets.mjs` 只选默认 feature 可编译的目标；本地编译矩阵 6 组、`contract-pg17`（25/0）、`migrations` 作业全部通过；`test-no-default` 在 13.2 补齐 `log-fields.json` 前为红（2026-11-02）。CI 恢复后以主干作业结果勾选。
- 8.2：`docs/gates/G2-f2.md` 已写入本地证据；CI 运行链接与 BE2 复核待 CI 恢复后补齐再勾选（2026-11-02）。

- 13.2：CT-27 通过，本地按 `log-leak` 命令注入测试语料，JSON sink 命中 0（2026-11-24）。Actions 账单或支出限制导致远端作业未启动，待远端验收。
- 13.2：主契约生成器已同步刷新日志字段表，新增 OAuth 字段沿用 D/B 分级。GitHub Actions 的 Rust 与 DD 工作流仍为 `disabled_manually`。 [生成验收](../../../docs/bugfix/BugFix-20261128-log-fields-catalog-drift.md)

- 6.13：用历史迁移基线 `7aa4cb2` 和当前核心迁移在本机独立 PG17 实测快照升级及可逆链，2095 行 schema fingerprint 一致（2026-11-24）。仓库尚无上一发布 tag，远端 `migrations` 验收待补。
- 6.13（2026-12-10）：快照验证比对既有上下行 SQL 与事务配置，再应用历史角色和 RLS。Docker PG17.12 复验核心 102 条、核心加 IM 142 条的增量升级及可逆链，指纹分别一致。工作流已增加核心加 IM 验证。正式发布快照与现有分支的扩展门禁继续跟踪。 [本机回执](../../../docs/handoff/TASK-SNAPSHOT-2026-12-10-f2-migration-snapshot.md)
- 14.1：已写 `docs/server/README.md`，5 个 Rust 示例通过 doc test（2026-11-24）。CI 分组回归与改动行覆盖率仍待证据。
- 13.5：21 个 ID 与 PromQL 校验通过，已接入 HTTP 延迟、就绪、连接池等待、脱敏、outbox 年龄及 RLS 缺失租户写入拒绝。PG17 实测拒绝后 `/metrics` 计数变化。完整验收待其余业务指标和目标环境 exporter 数据。

- 2026-11-24：3.5 五种本地编译组合通过。4.6 本地默认严格脚本 966 通过、0 失败、2 个既有 ignored。8.2 当前空库 21 条迁移已应用、0 条待执行，见 G2。
- 14.1 本地复测：mp-server 改动行覆盖率 93.3%（1589/1704），覆盖率跑测 976 例通过。保留 workspace coverage 作业的 90% 门槛，仍待远端运行。
- 8.1 复测：mp-server 的纯 `--no-default-features` 已通过。Workspace 同命令仍依赖 f6 的 FFI / WASM 无 IM 构建。仓库级 `ignore-check` 报告主干 SDK 的 81 项存量忽略，mp-server 无违规。推送 CI 验收分支后确认 Rust workflow 为 `disabled_manually`，尚无当次作业结果。
- 4.6 接入 RLS 告警后用本地独立 PG17、MinIO 和 Redis 复跑默认严格套件，982 例通过、0 例失败、2 个既有 ignored，未出现 `Skipping`。
