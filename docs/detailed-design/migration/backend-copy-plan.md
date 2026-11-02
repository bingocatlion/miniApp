# 后端逐文件搬迁计划：`crates/backend` → `crates/mp-server`

> 决策 D3：整体复制 `agent-code-platform/crates/backend` 为 `mp-server`，feature 门控，已有测试绿后再按 R 节拆 crate。本文件把 R 节的目录级处置表细化到文件级。
> 处置：**keep** 原样搬；**modify** 搬后改（列出改点）；**gate im** 搬但整文件 `#[cfg(feature = "im")]`；**gate scylla** 保持 `#[cfg(feature = "scylla-backend")]`；**delete** 不搬（git 历史可回取）。路径相对 `crates/backend/`。
> 假设：mp-platform 新仓库，`crates/mp-server` 为唯一二进制；`crates/im-protocol` 随 `im` feature 作为 optional path 依赖一并复制到 `crates/mp-im-protocol`（不改内容）。

## 1. 根目录与构建文件

| 文件 | 处置 | 说明 |
|---|---|---|
| `Cargo.toml` | modify | §3 |
| `build.rs` | keep | 只做 `rpc_method_manifest.json` 嵌入；P0 保留，P1 删 |
| `casbin/model.conf` | keep | `r = sub, dom, obj, act` 不变 |
| `casbin/policy.csv` | modify | 清空 IM / 社交策略；P1 由 `permissions.json` 生成 |
| `config/default.toml`、`development.toml`、`production.toml`、`local.toml.example` | modify | 去 `[messaging]`、`[updates]`、`[p2p]`、`[billing]` 段；新增 `MP_ROLE`、`SEARCH_ENGINE`、`ANALYTICS_BACKEND`、`HOST_SIGN_WINDOW_SECS`（`ids-time-config.md` §3） |
| `config/{local_storage,proxy_s3,direct_s3}.toml` | keep | 存储后端样例 |
| `config/embedding.example.toml` | keep | 搜索向量 |
| `config/{grafana,loki,monitoring,otel,prometheus,promtail,tempo,blackbox}/` | keep | 观测栈；dashboard 中 IM 面板 P1 清理 |
| `config/rpc_method_manifest.json`、`rpc_acceptance_evidence.json`、`rpc_stub_remediation_baseline.json` | gate im | 只被 `rpc_stub_inventory_contract_test` 与协议服务使用 |
| `locales/{zh-CN,en-US,ja-JP}.toml` | modify | 保留 `error.*`、`validation.*`、`success.*`；删 IM 词条；新增 `error-codes.md` 3000 段全部 key（三语必须齐，`i18n` 单测校验） |
| `scripts/run-cargo-test-strict.sh` | keep | 作为 P0 验收命令 |
| `migrations/` | 见 §5 | |
| `tests/` | 见 §6 | |

## 2. `src/` 逐目录

### 2.1 `src/` 顶层

| 文件 | 处置 | 说明 |
|---|---|---|
| `main.rs`（884 行） | modify | §4 |
| `lib.rs` | modify | `pub mod messaging / updates / p2p` 加 `#[cfg(feature = "im")]`；删 `p2p` feature，P2P 归入 `im`（ADR-0001）；增 `pub mod` 新域（P1） |
| `db.rs`、`db_types.rs` | keep | diesel 连接池、自定义类型 |
| `schema.rs` | modify | P0 原样；migrations 瘦身后用 `diesel print-schema` 重生成，IM 表放 `schema_im.rs`（gate im） |
| `tracing_setup.rs` | keep | |

### 2.2 `src/api/`

| 文件 | 处置 | 说明 |
|---|---|---|
| `mod.rs` | modify | `configure()` 去掉 `assistant / billing / contacts`，`messages` 改 `#[cfg(feature="im")]`；保持 `file` 先注册（避免动态路由遮蔽） |
| `admin.rs`（4 行 re-export） | keep | |
| `admin_impl/mod.rs` | modify | 只保留下表 keep 项的 `pub mod` |
| `admin_impl/common.rs` | keep | 分页、租户上下文助手 |
| `admin_impl/admin_users.rs` | keep | `admin.users.*` |
| `admin_impl/admin_operations.rs` | keep | 运维视图 → `admin.system.*` |
| `admin_impl/admin_analytics.rs`、`admin_analytics_stub.rs` | keep | `admin.analytics.query` 基础 |
| `admin_impl/admin_chats.rs`、`admin_messages.rs`、`admin_moderation.rs`、`admin_protocol.rs`、`admin_reports.rs` | gate im | IM 运营；`mp-im` P7 |
| `admin_impl/admin_channels.rs`、`admin_feed.rs`、`admin_join_requests.rs`、`admin_matchmaking.rs` | delete | 社交功能 |
| `analytics.rs` | keep | `dev/tenant.analytics.query` 的 HTTP 层骨架，P1 改路径前缀 |
| `auth.rs`（913 行） | modify | 登录限流器、刷新会话 keep；按路径前缀设置 JWT `aud`（`mp-dev / mp-tenant / mp-ops`）；注册仅 dev 面；加 `totp`、`captcha` 字段；响应改 `{access_token, refresh_token, expires_in, user}` |
| `casbin.rs`（1157 行） | keep | `admin.policies.* / roles.*` |
| `file.rs`（1735 行） | modify | 分片上传、abort keep；删 `encryption_key` 下发与 IM 媒体回调；路径挂到 `/v1/open/files` 并走 `OAuthBearer + Scope` 中间件（P2） |
| `menu.rs`、`menu/seeds.rs`、`menu/admin_feature_menu_seeds.json` | modify | 种子改为三控制台菜单（`frontend/consoles.md` §6 的 key） |
| `tenant.rs` | modify | `admin.tenants.*`；加 `plan_id`、`state` 机（`state-machines.md` §5）、第二审批钩子 |
| `user.rs` | modify | `auth.user_info` 响应加 `user_ref、buttons[]（方法 ID）、home_path、locale、orgs[]` |
| `messages.rs` | gate im | |
| `assistant.rs`、`contacts.rs`、`billing.rs`（1238 行） | delete | `billing` 留 git 历史，商业化回搬（D7） |

### 2.3 `src/services/`

| 文件 | 处置 | 说明 |
|---|---|---|
| `mod.rs` | modify | 删 billing re-export；IM 项加 `cfg(feature="im")` |
| `auth.rs`（2172 行） | modify | 保留口令 / argon2 / JWT / 刷新族；按 aud 分密钥 `JWT_SECRET_DEV/TENANT/OPS`；加 TOTP（`account_security.rs` 已有骨架） |
| `account_security.rs` | keep | 失败计数、锁定 |
| `auth_session_outbox_dispatcher.rs` | keep | 会话事件 outbox（登出吊销族） |
| `user.rs`、`tenant.rs`、`menu.rs`、`casbin.rs`、`casbin_adapter.rs`、`file.rs`（1961 行） | keep | `file.rs` 删 IM 媒体消息钩子（约 120 行，`message_id` 相关） |
| `authorization_policy_cache.rs`、`authorization_policy_event_outbox_dispatcher.rs`、`authorization_policy_expiry_dispatcher.rs` | gate im | IM 会话授权策略；OAuth consent 不复用它 |
| `device_token_endpoint_outbox_dispatcher.rs`、`device_token_envelope.rs`、`device_token_key_retirement.rs`、`device_token_registration.rs` | gate im | 推送 token |
| `message.rs`、`message_auth.rs`、`moderation_report_outbox_dispatcher.rs` | gate im | |
| `scylla_authorization_policy_repair_dispatcher.rs` | gate im + scylla | |
| `billing.rs`、`billing_checker.rs` | delete | |

### 2.4 `src/repository/`

| 文件 | 处置 | 说明 |
|---|---|---|
| `mod.rs` | modify | `DatabaseManager` 去掉 IM 仓储工厂方法（或 `cfg(feature="im")`）；保留 user / tenant / casbin / menu / file / document / admin_log / auth_refresh_session / tenant_app_mapping |
| `traits.rs`、`error.rs`、`entities.rs`、`observed.rs` | modify | `traits.rs` 把 IM trait 移到 `im_extension_traits.rs`（已存在）并 gate |
| `auth_session_outbox.rs` | keep | |
| `authorization_policy_event_outbox.rs`、`authorization_policy_expiry.rs`、`chat_channel_entities.rs`、`chat_channel_traits.rs`、`device_token_endpoint.rs`、`dialog_repository.rs`、`im_extension_traits.rs`、`mock_message_repository.rs`、`moderation_report_outbox.rs`、`state_backed_chat_channel.rs` | gate im | |
| `diesel_impl/mod.rs` | modify | 同上 |
| `diesel_impl/{user,tenant,casbin,menu,file,document,admin_log,auth_refresh_session,tenant_tx,tenant_app_mapping,like_utils}.rs` | keep | `tenant_tx.rs` 的 GUC **保持** `ab.tenant_id`（`db/schema.md` §5、§12 的 RLS 策略用此名，契约权威）；新增 `run_system`（`services/mp-server.md` §7） |
| `diesel_impl/{authorization_policy_postgres,chat_channel,device_profile,device_token_endpoint,dialog,group_membership,message,message_visibility,moderation_keyword,moderation_report_outbox,report}.rs` | gate im | |
| `diesel_impl/{admin_bot_account,contact,contact_request,feed_interaction,join_request,matchmaking,matchmaking_template}.rs` | delete | |
| `scylla_impl/mod.rs` + `{user,tenant,casbin,menu,file,document,admin_log,auth_refresh_session,auth_session_outbox,tenant_app_mapping}.rs` | gate scylla | 默认关 |
| `scylla_impl/{authorization_policy,chat_channel,device_profile,device_token_endpoint,dialog,message,message_visibility,moderation,moderation_report_outbox}.rs` | gate scylla + im | |
| `scylla_impl/{admin_bot_account,channel,chat,contact,feed_interaction,forum_topic,join_request,matchmaking}.rs` | delete | |

### 2.5 `src/middleware/`、`src/errors/`、`src/config/`、`src/i18n/`、`src/security/`

| 文件 | 处置 | 说明 |
|---|---|---|
| `middleware/{mod,auth,casbin,tenant,i18n,observability,rate_limit}.rs` | keep / modify | `auth.rs`：按路径前缀校验 `aud`；`tenant.rs`：`TenantContext` 字段改名 `ab_` → `mp_`，`X-Tenant-Id` 仅 system tenant 生效；`rate_limit.rs`：加按套餐 `rate_limit_rpm` 与 Host Key 维度（P1）；`casbin.rs`：`obj` 用方法 ID |
| `errors/mod.rs`（410 行） | modify | `ErrorCode` 枚举补齐 `error-codes.md`（1004–1006、1104–1105、1303–1304、1603、3000–3902）；`http_status()`、`i18n_key()`、`retryable()` 同步；信封字段 `msg` → `message`、加 `error_key / details / request_id` |
| `config/mod.rs`（692 行）、`production.rs` | modify | `AppConfig::load()` 分层 keep；删 messaging / updates / p2p / billing 结构体；加 `MP_ROLE`、`SearchConfig`、`AnalyticsConfig` 开关 |
| `i18n/mod.rs` | keep | `parse_accept_language` |
| `security/isolation.rs`、`mod.rs` | keep | app_id 隔离断言，改名 `tenant/app` 语义 |

### 2.6 可插拔后端与横切

| 目录 / 文件 | 处置 | 说明 |
|---|---|---|
| `cache/*`（8 文件） | keep | Redis key 前缀 `ab:` → 逻辑前缀 `mp:`，客户端包装层再替换为 `mp:{env}:`（`services/mp-server.md` §11 `REDIS_KEY_PREFIX`）；租户相关键在逻辑键中自带 `{tenant}` 段 |
| `storage/{mod,traits,types,utils,error,local,proxy_s3,direct_s3}.rs` | keep | 包对象键 `packages/{tenant}/{app}/{version}.zip`（P1 在 `mp-miniapp` 使用） |
| `mq/{mod,traits,client,config,message,error,metrics,retry,basu_impl,nats_impl,tests}.rs` | keep | |
| `audit/{mod,traits,models,file_audit,quickwit}.rs` | keep | `AUDIT_BACKEND` |
| `audit/db_audit.rs` | modify | 改写到 `mp_audit.audit_log`（主键 `(id, created_at)`），不再使用上游 `audit_logs` 表（ADR-0002） |
| `search/{mod,traits,client,config,models,error,filter_safety,typesense_impl,meilisearch_impl}.rs`、`search/embedding/*`、`search/multilingual/*` | keep | `models.rs` 文档结构改为小程序（P3） |
| `analytics/{mod,traits,models}.rs` | modify | 恢复 `duckdb_impl.rs` / `clickhouse_impl.rs`（D4：取回或按 trait 重写）；feature `analytics-duckdb` / `analytics-clickhouse` |
| `monitoring/{mod,alert_rules,db_metrics,file_metrics,http_metrics,mq_metrics,redis_metrics}.rs` | keep | |
| `monitoring/{im_metrics,ws_metrics,e2ee_metrics,updates_metrics,rpc_metrics}.rs` | gate im | `e2ee_metrics` 实际可删，P1 删 |
| `observability/{mod,config,labels,metrics,noop,scrubber,tracing}.rs` | keep | 脱敏层 |
| `cluster/{mod,registry,redis_registry,heartbeat,failover,runtime,shard_router,shard_expansion,tests}.rs` | modify | 分片只被 updates 使用；P0 keep，`ClusterRuntime` 仅在 `im` 启动（§4） |
| `cli/{mod,commands,db_init}.rs` | modify | 子命令保留 `serve / migrate / db-init / hash-password / sync-policies`；删 IM 相关 |
| `bin/hash_password.rs`、`bin/sync_casbin_policies.rs` | keep | |
| `bin/*_contract.rs`（6 个两节点 / 进程契约二进制）、`bin/support/` | gate im | 都依赖 authorization_policy / device_profile / moderation |
| `models/{mod,user,tenant,router,file,document}.rs` | keep | |
| `models/message.rs` | gate im | |
| `test_support/mod.rs` | keep | |
| `messaging/**`（约 90 文件） | gate im | 整目录 `#[cfg(feature="im")] mod messaging;`；目录内 `feed_handlers`、`matchmaking_*`、`contacts_users_handlers`、`bot_assistant_handlers`、`p2p_*_handlers`、`e2ee_handlers`、`legacy_secret_chat_handlers`、`dh_config_handlers` 在 P7 启用 IM 前删除（P0 不动，避免编译链断裂） |
| `updates/**` | gate im | 推送 / 增量更新系统 |
| `p2p/**` | gate im | 保留（ADR-0001：F 内 P2P 运行态）；feature `p2p` 删除，代码改由 `im` 门控；8 条测试的 `required-features` 改为 `["im"]` |

## 3. `Cargo.toml` 编辑

```toml
[package] name = "mp-server"   # 原 backend
[features]
default = ["diesel-backend", "protocol-storage-postgres", "s3-storage"]
database = []
diesel-backend = ["diesel", "database"]
scylla-backend = ["scylla", "database"]
redis-cache = ["redis"]
s3-storage = ["aws-sdk-s3", "aws-config"]
mq-nats = ["async-nats"]
otel = [...]                                   # 原样
search-typesense = ["typesense-rs", "whatlang"]
search-meilisearch = ["meilisearch-sdk", "whatlang"]
search-embedding-openai = []
analytics-duckdb = ["duckdb"]                  # 新增，可选 dep
analytics-clickhouse = ["clickhouse"]          # 新增
im = ["mp-im-protocol", "prost", "tokio-tungstenite", "actix-web-actors", "ed25519-dalek", "protocol-storage-postgres"]
protocol-storage-postgres = ["diesel"]
enable-casbin-tests = []
# p2p 不再是独立 feature，代码归入 im（ADR-0001）
```

依赖改动：`im-protocol` → `mp-im-protocol = { path = "../mp-im-protocol", optional = true }`；`prost`、`tokio-tungstenite`、`actix-web-actors`、`ed25519-dalek`、`actix` 改 `optional = true`（仅 IM 用；`actix` 若 `cluster` 仍用则保留必选）；`validator`、`argon2`、`jsonwebtoken`、`actix-multipart`、`moka`、`hmac`、`sha2` 必选保留；dev-deps 删 `uakweb-sdk-core`、`prost013`；`[[test]] p2p_*` 8 条删除；新增 `[[test]] name="im_*" required-features=["im"]` 覆盖 §6 的 im 测试。`cargo deny` 规则沿用（禁 sqlx / sea-orm）。

## 4. `main.rs` 编辑

按行段落（`[搬: src/main.rs]`，行号为当前文件）：

| 行段 | 内容 | 处置 |
|---|---|---|
| 1–38 | `mod` 声明 | `mod messaging; mod updates; mod p2p;` 加 `#[cfg(feature="im")]`；`mod cluster` 加 `#[cfg(feature="im")]`（cluster 只服务 updates 分片） |
| 39–60 | `use` | 删 `messaging::*`、`MessageAuthService` 的无条件 use，改为 `#[cfg(feature="im")] use ...` |
| 242–330 | CLI 解析、panic hook、tracing、`CommandExecutor`、host / port、`I18n::new("locales")`、`DatabaseManager::from_env()`、`SystemMetrics` | keep |
| 331–385 | audit、analytics manager / query service 初始化 | keep |
| 386–410 | tenant / menu / user / auth service；`auth_service.with_audit / with_analytics` | keep |
| 411–438 | `ProtocolIdAllocator::from_database_manager`、`MessageAuthService` | gate im |
| 439–500 | Casbin model、`DatabaseAdapter`、`CasbinService::init_default_policies` 遍历 domains | keep；`"default"` 域改为 system tenant |
| 501–573 | `UpdatesConfig::from_env`、`ClusterRuntime`、`ConnectionManager`、`RepositoryManager`、`PermissionIntegrator` | gate im（整块包进 `#[cfg(feature="im")] let im_runtime = im::bootstrap(...)`） |
| 574–635 | `ProtocolServerConfig`、`IntegratedMessagingService::new / start` | gate im |
| 636–668 | CORS env 读取、`*_data` clone | keep；删 `integrated_messaging_data` 无条件 clone |
| 669–780 | `HttpServer::new` 闭包：CORS、`app_data`、`monitoring::configure_with_path`、中间件 | keep；`app_data(integrated_messaging)` 与 `cluster_runtime` gate im |
| 781–783 | `.configure(api::configure)`、`.configure(configure_integrated_messaging)` | 后者 gate im |
| 784–830 | TLS / 明文 bind | keep；按 `MP_ROLE` 决定挂载哪些面（`services/mp-server.md` §4：`worker` / `im` 角色仍监听，只提供健康检查与 `/metrics`，关停时 `/health/ready` 返回 503） |
| 831–884 | 信号与优雅关闭：`integrated_messaging.stop()`、`cluster_runtime.shutdown()` | gate im；HTTP 15s 超时 keep |

目标：P0 结束时 `main.rs` 在 `--no-default-features --features diesel-backend` 下不含任何 messaging 符号；P1 把 §4 的 im 块移到 `crates/mp-im/src/bootstrap.rs`，`main.rs` 控制在 300 行内。

## 5. `migrations/` 处置

P0 原则：**不删除链上任何 up/down**（diesel 版本表与后续迁移互相依赖，删中间项会断链）；通过目录分组 + 运行器参数控制执行集合。P1 再在 `db/migrations/` 用 `mp_<domain>` schema 重写并废弃本目录。

| 迁移 | 组 | 处置 |
|---|---|---|
| `00000000000000_diesel_initial_setup` | core | keep |
| `2024-12-23-000001_create_tenants`、`000002_create_users`、`000003_create_routers`、`000004_create_casbin_rule` | core | keep（`db/schema.md` 基础表） |
| `2024-12-23-000005_create_messages` | core | keep（被 `2026-10-27-100008_drop_legacy_messages` 删除；链依赖） |
| `2024-12-27-000001_create_files`、`000002_create_documents` | core | keep |
| `2026-01-06-000001_create_audit_logs` | — | delete（ADR-0002：由 `mp_audit.audit_log` 取代） |
| `2026-07-14-000026_create_auth_session_outbox` | core | keep（ADR-0002） |
| `2026-04-09-000013_create_admin_logs`、`2024-12-27-000002_create_documents` | im | gate im（仅 IM 聊天代码使用，ADR-0002） |
| `2026-03-03-000009_add_files_encryption_key` | core | keep（列可空，不用） |
| `2026-03-04-000010_seed_system_management` | core | modify：种子用户 / 菜单 / 策略换成三控制台 |
| `2026-04-09-000012_add_app_id_isolation`、`000013_create_admin_logs`、`04-10-000014/000015`（files / documents app_id）、`04-14-000021_user_id_uuid_to_bigint` | core | keep |
| `2026-05-05-000025_create_auth_refresh_sessions`、`2026-07-14-000026_create_auth_session_outbox` | core | keep |
| `2026-06-01-000001_add_file_media_metadata` | core | keep |
| `2026-02-11 … 2026-02-16`（channel_join_requests、matchmaking、chat_channel_core、protocol_messages、user_contacts、privacy_blocklists、moderation_*、matchmaking_templates） | im | gate：移入 `migrations-im/`，`mp-migrate --set im` 执行 |
| `2026-03-21-000011_create_protocol_id_allocator`、`04-10-000016/000017`（messages app_id）、`04-11-000018_create_updates_tables`、`04-13-000019/000020`、`04-17 … 04-19`（dialogs）、`05-05-000024/000026/000027/000028`（feed、admin_user_devices、runtime_controlplane）、`06-21/06-22/06-29`、`07-17`、`07-23/07-25`（moderation）、`08-04 … 08-27`（authorization_policy、device_profile、device_token_*） | im | gate（同上） |
| `2026-05-23-000001_create_p2p_mailbox_items`、`05-25-000001_create_p2p_peers` | replace | 不搬原迁移（public schema、无 `tenant_id`）；由 0100+ 段 `ab_im_p2p` 在 `ab_im` 下重建两表并加 `tenant_id` 与 RLS（ADR-0001） |
| `2026-10-27-100000_ab_platform_helpers` | core | modify：schema `ab_platform` → `mp_platform`（`uuid_v7` 函数被 `ids-time-config.md` 引用）；`db/migrations` 不单独搬：`uuid_v7` 等已在 0000，触发器守卫随 0100 基线进 `ab_im`（ADR-0007） |
| `2026-10-27-100001 … 100013_ab_im_*`、`2026-10-29-100014` | im | gate；`ab_im_rls` 与 `db/rls.sql` 的租户策略模板复用；测试链内删去 p2p 语句；`db/migrations/im` 不逐个搬，改为上游全链导出的 `0100_ab_im_baseline`，核心表不迁入 `ab_im`（ADR-0007） |

P0 验证：`mp-migrate up --set core` 必须成功；`--set core,im` 追加跑 im 组也必须成功（保证 P7 可启用）。`crates/infra/migrations`（lock 哈希门禁 `migrations.lock.json`）目录不动、crate 名改为 `mp-migrations`（与 `ops/cicd-and-migrations.md` §1 布局一致），`tools/ab-migrate` 搬为 `tools/mp-migrate`，`up` 子命令加 `--set core|im` 参数。

## 6. `tests/` 处置

| 测试 | 处置 |
|---|---|
| `tenant_repository_postgres_contract_test`、`user_repository_postgres_contract_test`、`user_repository_postgres_observability_test`、`menu_repository_postgres_contract_test`、`file_repository_postgres_contract_test`、`document_repository_postgres_contract_test`、`tenant_app_mapping_repository_postgres_contract_test`、`auth_refresh_session_repository_postgres_contract_test`、`refresh_session_repo_contract_test`、`auth_session_outbox_postgres_contract_test`、`auth_session_outbox_postgres_failure_contract_test`、`auth_session_outbox_native_architecture_contract_test` | keep（P0 必绿） |
| `auth_session_outbox_nats_runner_contract_test`、`auth_session_outbox_postgres_nats_two_node_contract_test` | keep，`required-features=["mq-nats"]` |
| `casbin_integration_test`、`cache_integration_test`、`mq_integration_test`、`storage_integration_test`、`storage_parity_contract_test`、`file_storage_integration_test`、`file_api_abort_regression_test`、`file_id_structure_test`、`file_media_metadata_contract_test`、`db_connection_test`、`diesel_like_escape_contract_test`、`pg_test_db_harness_contract_test`、`production_repository_backend_contract_test`、`app_id_scope_static_contract_test` | keep |
| `search_integration_test`、`search_filter_safety_contract_test`、`search_models_test`、`search_vector_hybrid_test`、`embedding_provider_test` | keep，`required-features=["search-typesense"]`（已有） |
| `admin_analytics_contract_test`、`monitoring_endpoint_test`、`sensitive_logging_contract_test`、`observability_alert_fixture_contract_test`、`grafana_dashboard_drilldown_contract_test`、`business_alert_live_script_contract_test`、`otel_tempo_*`、`redis_observability_runtime_test`、`minimal_property_tests` | keep（`otel_*` 需 `otel` feature） |
| `*_scylla_*`（user / tenant_app_mapping / auth_refresh_session / admin_bot_account / dialog / protocol_id_allocator / updates_scylla…） | gate scylla；其中 IM 相关再加 im；`admin_bot_account_scylla_test` delete |
| `admin_bot_account_repository_postgres_contract_test`、`channel_*`、`chat_*`、`contact_repository_*`、`forum_topic_*`、`report_repository_*` | delete（社交 / bot） |
| `authorization_policy_*`（8 个）、`admin_device_token_*`、`device_token_*`（7 个）、`external_push_*`、`push_*`、`dialog_repository_postgres_contract_test`、`im_*`（5 个）、`messages_received_queue_handler_test`、`moderation_report_outbox_*`、`protocol_*`、`rpc_stub_inventory_contract_test`、`updates_*`（7 个）、`file_v5_protocol_rpc_test` | gate im（`[[test]] required-features=["im"]`） |
| `p2p_*`（8 个） | keep，`required-features = ["im"]`（ADR-0001） |
| `sdk_backend_integration_test` | delete（依赖 `uakweb-sdk-core` dev-dep；SDK 对接测试改到 `sdk/tests`） |
| `tests/common/{mod,dialog_repository_contract}.rs`、`tests/support/` | modify：`dialog_repository_contract` gate im |

## 7. 重命名规则

| 对象 | 规则 | 工具 |
|---|---|---|
| crate | `backend` → `mp-server`；`im-protocol` → `mp-im-protocol`；`ab-migrations` → `mp-migrations`；`ab-migrate` → `mp-migrate` | `Cargo.toml` + `sed` |
| Rust 标识符 | `ab_` 前缀 → `mp_`（`ab_platform`、`ab_im_*`、`AB_WIRE2_*` 环境变量 → `MP_WIRE2_*`） | `rg -l 'ab_\|AB_' src migrations \| xargs sed -i '' -E 's/\bab_(im)/KEEPAB_\1/g; s/\bab_/mp_/g; s/\bAB_/MP_/g; s/KEEPAB_/ab_/g'`（`ab_im` schema 保留原名，`services/mp-im.md` §2），之后人工复查 `ab_` 出现在字符串字面量（日志、SQL 注释）的位置 |
| PG | schema `ab_platform` → `mp_platform`；角色 `ab_*_app` → `mp_*_app`（`db/roles.sql`、`db/rls.sql`）；GUC `ab.tenant_id` **不改名**（契约 schema §12 使用此名） | 同上 + `psql` 验证 |
| 品牌字符串 | `UakWeb` / `uakweb` / `Agent Base` / `agent-base` → `Owl`（ADR-0008；README、`User-Agent`、OpenAPI title、日志前缀） | `rg -i 'uakweb\|agent.base'` 清零为 CI 门禁 |
| 配置前缀 | `APP__` 保留（`ids-time-config.md` §3） | — |
| 禁止改名 | diesel 迁移目录名与版本号（链一致性）、`casbin_rule` 表名、`users.id bigint` | — |

## 8. P0 步骤与验证命令

```bash
# 0. 新仓库骨架
mkdir -p mp-platform/crates && cd mp-platform
cp -R ../agent-code-platform/crates/backend crates/mp-server
cp -R ../agent-code-platform/crates/im-protocol crates/mp-im-protocol
cp -R ../agent-code-platform/crates/infra crates/infra
cp -R ../agent-code-platform/tools/ab-migrate tools/mp-migrate
cp -R ../agent-code-platform/db db && cp -R ../agent-code-platform/deploy deploy
cp ../agent-code-platform/rust-toolchain.toml .          # 1.96.0
# workspace Cargo.toml：members = crates/mp-server, crates/mp-im-protocol, crates/infra/*, tools/*

# 1. 删除（§2.2/2.3/2.4/2.6 delete 项）
git rm -r crates/mp-server/src/api/{assistant,contacts,billing}.rs \
  crates/mp-server/src/services/{billing,billing_checker}.rs ...
# 2. feature 门控：按 §2 在 mod.rs / lib.rs / main.rs 加 cfg；Cargo.toml 按 §3
# 3. 重命名：§7
# 4. 编译矩阵
cargo check -p mp-server                                              # default
cargo check -p mp-server --no-default-features --features diesel-backend
cargo check -p mp-server --features im                                # IM 全链路仍可编译
cargo check -p mp-server --features scylla-backend,redis-cache,mq-nats,search-typesense,otel
cargo check -p mp-server --all-features                               # 含 analytics-* 在 D4 完成前允许失败并记录
cargo clippy -p mp-server --all-targets -- -D warnings
# 5. 数据库
docker compose -f deploy/local/docker-compose.yml up -d postgres redis
cargo run -p mp-migrate -- up --set core && cargo run -p mp-migrate -- up --set core,im
# 6. 测试
cargo test -p mp-server --lib
cargo test -p mp-server --test tenant_repository_postgres_contract_test --test user_repository_postgres_contract_test \
  --test menu_repository_postgres_contract_test --test file_repository_postgres_contract_test --test casbin_integration_test \
  --test auth_refresh_session_repository_postgres_contract_test --test auth_session_outbox_postgres_contract_test \
  --test storage_integration_test --test monitoring_endpoint_test --test sensitive_logging_contract_test
cargo test -p mp-server --features im --test im_send_atomic_postgres_test --test updates_postgres_runtime_test   # 门控路径抽检
bash crates/mp-server/scripts/run-cargo-test-strict.sh                 # 全量严格模式（含 -D warnings、禁 ignored）
# 7. 启动冒烟
MP_ROLE=api cargo run -p mp-server -- serve &
curl -s localhost:8080/api/v1/health/ready ; curl -s -X POST localhost:8080/api/v1/admin/auth/login -d '{"username":"admin","password":"..."}'
```

## 9. 预期坑

| 坑 | 表现 | 对策 |
|---|---|---|
| `main.rs` 884 行 IM 混杂 | `IntegratedMessagingService` 被 `app_data`、关闭序列、`AuthService` 构造多处引用 | 先把 §4 的 411–438、501–635、862–870 三段提取为 `fn bootstrap_im(...) -> Option<ImRuntime>`，整函数 `cfg(feature="im")`，`None` 分支不注册 `app_data` |
| services 对 messaging 的隐式依赖 | `services/file.rs` 引用 `message_id`、`services/auth.rs` 调 `MessageAuthService` 失效钩子 | 在 `file.rs` 引入 `trait MediaHook`（默认 no-op），im 下实现；`auth.rs` 用 `auth_session_outbox` 事件代替直接调用 |
| `repository/mod.rs` `DatabaseManager` 工厂 | 50+ 处 `cfg(feature="diesel-backend")/scylla` 交叉，再叠加 im | 不在工厂内加 im cfg，改为把 IM 仓储工厂移到 `repository/im_factory.rs`（整文件 gate） |
| Scylla cfg | `scylla_impl` 与 postgres 实现 1:1 镜像，删 postgres 文件时 scylla 侧遗漏 → `--features scylla-backend` 编译失败 | 编译矩阵第 4 行必跑；删除按 §2.4 成对执行 |
| `schema.rs` 含 IM 表 | 删 IM 仓储后 `schema.rs` 仍 `table!` IM 表，diesel 不报错但 `print-schema` 重生成会丢 | P0 保持；P1 拆 `schema_im.rs` |
| `cluster` 仅被 `updates` 使用 | gate im 后 `monitoring` / `admin_operations` 仍引用 `ClusterRuntime` | `admin_operations` 的分片视图 gate im；`SystemMetrics` 的 cluster 字段 `Option` |
| `locales/*.toml` 缺 key | `I18n::new` 在 key 缺失时 panic（启动期） | 先加 3000 段 key 的占位文案，再逐步翻译；单测断言三语 key 集合相等 |
| 迁移链 | 删除 `create_messages` 会使 `drop_legacy_messages` 失败 | §5 原则：不删链，只分组 |
| `build.rs` 读 `config/rpc_method_manifest.json` | gate im 后文件存在但无用；删文件会使 build 失败 | P0 保留文件；P1 删 `build.rs` |
| dev-dep `uakweb-sdk-core` | 拉入整个 SDK 与 `im-protocol/client` 编译时间 +5 min | 删 dev-dep 与 `sdk_backend_integration_test` |
| Casbin 默认策略 | `init_default_policies("default")` 的策略含 IM 资源 | `policy.csv` 清空，P1 从 `permissions.json` 生成 |

## 10. P0 验收清单

逐项结果见 `docs/migration/p0-receipt.md`（2026-11-02）。健康检查一项的 Redis 探针由 f4 接入；登录响应结构与 `buttons[]` 两项属于 f3。

- [x] `cargo check` 五种 feature 组合通过（`--all-features` 允许仅 analytics-* 失败并登记 D4）
- [x] `cargo clippy --all-targets -D warnings` 通过
- [x] `rg -i 'uakweb|agent-base|\bab_' crates/mp-server/src` 输出为空（迁移目录名、`ab_im` schema 名与 `ab.tenant_id` GUC 除外）
- [x] 默认 feature 下二进制不含 `messaging` 符号：`nm target/debug/mp-server | grep -c messaging` 为 0
- [x] `mp-migrate --set core` 在空库成功；`--set core,im` 成功；`down` 全链回退成功
- [x] §6 keep 列表测试全绿；`run-cargo-test-strict.sh` 退出码 0
- [ ] `/api/v1/health/ready` 返回 DB / Redis / S3 三项 ok；`/metrics` 可抓取
- [ ] `admin` 面登录返回 `{access_token, refresh_token, expires_in, user}`；错误信封含 `code / error_key / message / request_id`
- [ ] `auth.user_info` 返回 `buttons[]`（至少含种子策略中的方法 ID）
- [x] 默认构建 `cargo build --release` 耗时与二进制体积记录到 `docs/migration/p0-receipt.md`（基线：backend 全量）
