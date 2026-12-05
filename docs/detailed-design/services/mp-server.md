# mp-server 二进制装配设计

> 权威级别：服务端模块设计（README §文档权威顺序第 4 级）。与 `_conventions/`、`db/`、`api/catalog.md` 冲突时以后者为准。来源标注：`[搬: <agent-code-platform 路径>]` 直接迁移、`[参: <路径>]` 参考改写、`[新]` 新写。架构依据：架构文档 §M、§N、§R、§P28；决策 D3（整体复制 `crates/backend` 后再拆 crate）。

## 1. 定位与边界

- `mp-server` 是平台唯一的业务二进制：一个镜像、N 个无状态实例；PostgreSQL 17 是唯一真相源，Redis 只放缓存 / 限流 / 租约提示，搜索与分析库是可重建投影 [参: `docs/agent-base/detailed-design/services/ab-server.md` §1]。
- P0 阶段 `mp-server` = `crates/backend` 整体复制并按架构文档 §R 删减表处置；域 crate（`mp-identity`、`mp-saas`…）在测试跑绿后逐个拆出，本文件描述的模块树是**目标结构**，P0 允许仍以 `src/<module>/` 目录存在。
- 依赖方向：`mp-server → 各域 crate → mp-kernel`；域 crate 不依赖 actix、reqwest、redis（通过 `mp-infra` 的 trait）[参: `docs/agent-base/detailed-design/workspace/rust-workspace.md` §3]。

## 2. crate / 模块树

```text
crates/
  mp-kernel/            [搬: crates/backend/src/errors/mod.rs, i18n/mod.rs, locales/]
    src/errors.rs       ErrorCode 枚举（扩 3000 段，见 error-codes.md）、ErrorResponse{+request_id}、SuccessResponse、PagedResponse
    src/i18n.rs         I18n::new("locales")、parse_accept_language、三份 toml 校验
    src/ids.rs          [新] Ref 编码：prefix + Crockford base32(uuid)
    src/time.rs         [新] RFC3339 毫秒序列化
  mp-infra/             [搬: crates/backend/src/{db.rs,repository/{traits.rs,error.rs,mod.rs},repository/diesel_impl/tenant_tx.rs,cache/,storage/,mq/,audit/}]
    src/tenant_tx.rs    TenantTx::run / run_system（§7）
    src/outbox.rs       [新] OutboxWriter trait（search / analytics / webhook / mail 四张表的同事务写入）
    src/worker.rs       [新] Worker 框架：PG 租约、心跳、有界批（§8）
    src/idempotency.rs  [新] mp_platform.idempotency_key 读写
  mp-identity/  mp-saas/  mp-developer/  mp-miniapp/  mp-review/  mp-release/
  mp-dist/      mp-auth/  mp-search/     mp-analytics/ mp-notify/  mp-im/ (feature im)
    每个域 crate：src/{service.rs, repository.rs(trait), diesel_impl/, api/, dto.rs, events.rs}
  mp-server/            [搬: crates/backend/src/{main.rs,cli/,config/,middleware/,tracing_setup.rs,monitoring/,observability/,cluster/}]
    src/main.rs         §3 启动序列
    src/security/kms.rs  KmsEnvelope 接口与开发文件实现
    src/roles.rs        [新] MP_ROLE 解析与角色 → 启动项映射（§4）
    src/surfaces/       [新] 七个面的 App 装配：console.rs(dev/tenant/admin)、public.rs、dist.rs、oauth.rs、open.rs、health.rs
    src/middleware/     [搬] auth.rs、tenant.rs、casbin.rs、i18n.rs、observability.rs、rate_limit.rs；[新] host_signature.rs、oauth_bearer.rs、idempotency.rs、request_id.rs
    src/state.rs        [新] AppState（§6）
    src/shutdown.rs     [参: main.rs:831-884]
```

## 3. 启动序列（`main.rs`）

[参: `crates/backend/src/main.rs:300-884`]，按原顺序保留，增减处标注。

1. 解析 CLI（`serve | migrate-check | db-init | hash-password | sync-policies | index rebuild | analytics backfill | privacy delete-user`；原 `migrate` 子命令 P0 保留，P1 起由 `tools/mp-migrate` 取代，见 `migration/backend-copy-plan.md` §2.6）[搬: `cli/`]；读 `MP_ROLE`（`roles.rs`）。
2. `tracing_setup::init()`：JSON 日志、`otel` feature 时 OTLP；脱敏层 [搬: `crates/infra/observability`]。
3. `AppConfig::load()` [搬: `config/mod.rs:68`]：`config/default.toml → config/{RUN_MODE}.toml → config/local.toml → APP__*` 环境变量。**提前到最前**（原代码在 Casbin 之后加载，导致 Casbin 路径只能从 env 读）。
4. `I18n::new("locales")` [搬]；启动时校验三份 toml 的 key 集合一致，缺键 → 启动失败（error-codes.md 规则）。
5. `DatabaseManager::from_env()` [搬: `repository/mod.rs`]；`SystemMetrics` 注入；`diesel_pool()`。
6. **[新] 迁移版本断言** `mp_migrations::assert_no_pending(pool)`：待执行迁移 > 0 → 退出码 3，不启动（ops 文档的 `mp-migrate` Job 先跑）。
7. `AuditLogManager::new(pool)` [搬: `audit/mod.rs:55`]；已启用的审计后端初始化失败 → **启动失败**。显式关闭审计仍遵循本地 / 测试配置，不将关闭状态误判为后端故障。
8. `CACHE_BACKEND=redis` 时通过 `RedisConfig::from_platform_env()` 校验种子地址和模式，用 `UnifiedRedisClient::new_lazy()` 构造客户端。就绪探针建立连接并发送 PING。不可达时按 §9 降级。
9. 存储 `create_storage_backend(&cfg.filesystem)` [搬: `storage/mod.rs`]，`FileService::init()` [搬: `services/file.rs:70`]；失败 → 启动失败。
10. 搜索 `SearchClient::from_config(SearchConfig)` [搬: `search/client.rs`]；`SEARCH_ENGINE=none` 时为 `None`。
11. 分析 `AnalyticsRuntime::from_env()` [参: `analytics/mod.rs:45`]：只构建 Writer / Reader，不再开 mpsc 通道（事件改走 outbox，见 `mp-analytics.md`）。
12. Casbin：`DefaultModel::from_file(cfg.casbin.model_path)`、`DatabaseAdapter` [搬: `services/casbin_adapter.rs`]、`CasbinService::init_default_policies(domain)` 对 `list_domains()` 逐域执行 [搬: main.rs:455-493]；策略基线来自 `docs/product/permissions.json` 生成物（`mp-identity.md` §5）。
13. 域服务装配（§6 的 `AppState`）：顺序 identity → saas → developer → miniapp → review → release → dist → auth → search → analytics → notify →（im）。每个域服务只接收 trait 对象，不接收 pool。
14. 按角色启动 worker（§4、§8）。
15. 按角色构建 `HttpServer`（§5），`bind` 或 `bind_rustls_0_23` [搬: main.rs:788-830]；`AddrInUse` → `build_addr_in_use_error` [搬]。
16. feature `im` 且角色含 `im`：`IntegratedMessagingService::start()` [搬: main.rs:574-635，行段以 `migration/backend-copy-plan.md` §4 为准]，端口 `PROTOCOL_SERVER_PORT`。
17. 写就绪标记 `ready=true`；进入 §10 的信号等待。

在初始化 i18n 和外部依赖前，服务入口通过 `AppConfig.kms.open` 加载显式选定的 KMS。配置和域服务依赖 `security::kms`，KMS 接口与文件提供者独立于服务装配。开发文件提供者在校验环境后才会读密钥文件。参见 [部署配置与调用示例](../ops/deployment.md#10-配置与密钥注入)。

### 非生产示例宿主初始化

使用带 `diesel-backend` 的构建和已迁移的演示数据库。将演示库操作员连接配置为 `DATABASE_URL`，并设置 `KMS_BACKEND`、`KMS_TENANT_KEY_WRAP_REF` 和 `KMS_HOST_KEY_WRAP_REF`。开发环境使用本地 KMS 时，`KMS_LOCAL_KEY_FILE` 指向受控的 32 字节二进制密钥。运行服务时沿用同一套密钥配置。

```sh
RUN_MODE=development mp-server seed sample-app
```

命令要求显式的 `RUN_MODE=development` 或 `RUN_MODE=staging`。Staging 需要对应环境支持的 KMS，本地 KMS 的开发环境限制同样适用。

标准输出是一行 JSON，包含 `tenant_ref`、`tenant_domain`、`host_ref`、`host_key`、`developer_org_ref`。演示宿主用 `host_key` 与首次签发时的 `host_key_secret` 构造 production 环境的宿主签名。将密钥直接存入演示宿主后端的秘密配置。重复执行沿用原宿主及密钥，回执省略 `host_key_secret`。种子组织的归属账号处于禁用状态。

启用 `im` feature 时，可在同一条命令中开通 production IM 并初始化演示用户。数据库应已应用 IM 迁移。操作员登录须能使用 `mp_identity_worker` 与 `ab_im_app`，和 `im enable-host` 的要求一致。

```sh
RUN_MODE=development mp-server seed sample-app --with-im
```

回执增加 `im.app_id` 和 `im.users`。演示后端使用 `sample-alice`、`sample-bob` 作为宿主账号，按正常流程发起宿主签名会话请求并绑定设备。回执中每名用户包含 `host_user_id` 和 `user_ref`。IM 会话和协议凭据由设备登录时签发。配置 IM OAuth 服务时，选用 `production` 宿主环境。

启用 `miniapp-distribution` 时，指定已编译的 Dimina ZIP 可发布示例小程序。将 ZIP 与同目录的 `config.json` 一起提供。配置文件的 `appId` 须与 ZIP 文件名一致，`versionName` 决定种子版本，`path` 须位于包内页面清单。

```sh
RUN_MODE=development PACKAGE_BUCKET=private mp-server seed sample-app \
  --package dimina/shared/jsapp/wx92269e3b2f304afc/wx92269e3b2f304afc.zip
```

种子命令和分发服务使用同一存储配置及 `PACKAGE_BUCKET`。本地存储可用 `APP__FILESYSTEM__LOCAL__BASE_PATH` 指定同一个绝对路径。使用本地签名下载时，分发服务也配置 `APP__STORAGE_TRANSFER__BASE_URL` 和 `APP__STORAGE_TRANSFER__SIGNING_KEY`。

回执增加 `release.app_id`、`release.app_alias`、`release.version_name`、`release.version_code` 与 `release.sha256`。宿主用 `release.app_alias` 发起 `launch:check`，随后用返回的规范小程序 ID 和设备清单令牌查询清单。相同包可重复执行。别名已对应其他发布或同版本改包时，命令拒绝写入并保留原发布。

本地播种和四端演示配置见 [示例小程序播种与宿主接入](../../server/sample-app-host-guide.md)。

## 4. `MP_ROLE` 与启动项

[新]。取值见 `ids-time-config.md` §3（`all | api | worker | im | auth`，多值用逗号，如 `api,auth`）。

| 角色 | HTTP 面 | worker | 其他 |
|---|---|---|---|
| `api` | console(dev/tenant/admin)、public、dist、health | 无 | dist 可另起专用池（同为 `api`，ingress 按路径分流，`ops/deployment.md` §4） |
| `auth` | `/oauth2`、`/.well-known`、`/v1/open`、health | `signing_key_rotation`（§8） | 独立扩容，JWKS 本地缓存；`/v1/open` 随 `auth.<tenant>` 域名路由到本角色（`ops/deployment.md` §3） |
| `worker` | health 仅 | 全部后台 worker（§8.1 清单） | — |
| `im` | health 仅 | `im_push`（feature `im`） | 监听 8081 协议服务 |
| `all` | 上述全部 | 上述全部 | 单机 / 开发默认；`ANALYTICS_BACKEND=duckdb` 时**必须**用单实例 `all`（DuckDB 读写同进程，`mp-analytics.md` §6） |

规则：角色只是负载隔离，不改变代码边界；同镜像不同 `MP_ROLE` 的 Deployment 共享同一 `migrations.lock.json`。

## 5. 各面中间件顺序

actix `wrap` 逆序执行；下表按**执行顺序**（外 → 内）列出，是 `api-conventions.md` §1 中间件链的细化（契约链中的环节顺序不变，本表只插入 RequestId、TenantRateLimit、Idempotency 等内部环节）。`TenantIsolationMiddleware` 读取 `AuthenticatedUser` 扩展，因此 Auth 先于 TenantIsolation [搬: `middleware/tenant.rs:120-130`]；按租户的限流只能在身份解析之后执行。

| 面 | 执行顺序 | 备注 |
|---|---|---|
| console `/api/v1/{dev,tenant,admin}` | RequestId → HttpObservability → SecurityHeaders → Cors → I18n [搬] → Auth(aud 按前缀) [搬: `middleware/auth.rs`] → TenantIsolation [搬: `middleware/tenant.rs`] → TenantRateLimit（`tenant_plan.rate_limit_rpm`）→ Idempotency [新] → Casbin（`CasbinGuard` 作为 scope 级 wrap）[搬: `middleware/casbin.rs:157`] | 根级 IP limiter 对控制台放行；租户身份解析后限额；`X-Tenant-Id` 仅 admin 前缀识别 |
| public `/api/v1/public` | RequestId → HttpObservability → SecurityHeaders → Cors → HttpRateLimiter（每 IP 120/60s，api-conventions §5）→ I18n | 无 Auth；`public.tenant_applications.create` 另有每 IP 5 次/天（`mp-saas.md` §7）。成功和 429 响应均带 `RateLimit-Limit`、`RateLimit-Remaining`、`RateLimit-Reset`；429 使用 1005 错误信封并带 `Retry-After` |
| dist `/v1/dist` | RequestId → HttpObservability → SecurityHeaders → DistRateLimit [新] → HostSignature [新，`mp-identity.md` §9] **或** ManifestToken [新，`mp-dist.md` §4.1，仅 `GET /apps/{appId}/manifest`] → TenantIsolation（由 host_app 推出 tenant）→ I18n | 无 Cors；`Origin: null` 允许；`POST /auth/code2session` 走 AppSecret（`mp-dist.md` §11），不经 HostSignature；DistRateLimit 维度见 `mp-dist.md` §4.1 |
| oauth `/oauth2`、`/.well-known` | RequestId → HttpObservability → SecurityHeaders → HttpRateLimiter(IP, 120/60s) + ClientRateLimit → 按路由三选一：OAuthClientAuth（token / introspect / revoke；`/oauth2/token` 的 `client_id` 以 `.sdk` 结尾时改走 DeviceSession，catalog `oauth.token.device`）、DeviceSession（authorize / consent / native / session）、HostSignature（`device:challenge`、`device:session`，catalog §7）[新，`mp-auth.md`] | 错误体加 RFC 6749 字段 |
| open `/v1/open` | RequestId → HttpObservability → SecurityHeaders → HttpRateLimiter(IP) → OAuthBearer [新] → TenantRateLimit（token 的租户，套餐 rpm）→ Scope [新] | token 解析后注入 `TenantContext`；缺 scope → `OAuthInsufficientScope`（3419）。当前尚无已挂载的 open API 业务 handler，RPM 限流须在 bearer method decorator 接入时启用；现有未挂载路径仍受根级 IP 限流 |
| health `/api/v1/health/*`、`/metrics`、`/api/v1/version` | 无 | 内网 |

`HttpRateLimiter` 对所有经过限流的面，在成功和 429 响应中都写入 `RateLimit-Limit`、`RateLimit-Remaining`、`RateLimit-Reset`；429 另外携带 `Retry-After`，响应体使用标准 1005 错误信封。key 维度由 `KeyStrategy::{Ip, Tenant, Credential(kind)}` 选择。Tenant strategy 使用已经注入的 `TenantContext`；Credential strategy 使用认证适配器注入的非敏感稳定标识，身份未就绪时回退到 IP。

控制台的租户限流在 `ConsoleTenant` 完成身份与租户解析后执行。限额读取 `public.tenants.plan_id → mp_saas.tenant_plan.rate_limit_rpm`；基础默认 600 RPM，标准套餐由套餐行配置为 3000，自定义值逐租户生效。应用角色通过 `mp_platform.tenant_rate_limit_rpm(uuid)` SECURITY DEFINER 函数只读取 RPM，不获得 `tenant_plan` 表的 SELECT 权限。目录缓存沿用 30 秒 TTL。

根级 IP 限流器对控制台路径放行，由认证后的套餐限流接管；公开面与授权中心默认仍按每 IP 120 次 / 60 秒限流。由于根级 limiter 在 OAuth scope 前执行，OAuth 路径上的 429 由限流器直接附加 RFC 6749 的 `slow_down` 与 `error_description`，保持授权中心错误体契约。

凭据限流默认值集中由 `CredentialRateLimitRule` 提供：manifest token 60/分钟、manifest IP 1200/分钟、宿主 20000/分钟、搜索宿主 3000/分钟、`launch.check` 设备 30/分钟、OAuth token 客户端 300/分钟。凭据 key 使用认证后注入的稳定非敏感 subject；签名密钥、bearer token 不进入限流 key。各业务路由选择对应规则由 f3 / MVP3 接入；目前此处提供策略与身份适配，不代表所有凭据路由已启用。

配置 Redis 限流但连接失败，或 Redis 在请求期报错时，limiter 使用进程内固定窗口；本机额度按 `floor(全局额度 / MP_INSTANCE_COUNT)` 计算。`MP_INSTANCE_COUNT` 是同一限流面的实例总数，默认为 1。恢复 Redis 后下一次请求自动回到共享后端。

HTTP 和协议网关共用 `mp_infra::cache::RedisSlidingWindow`。脚本按有序集合分数清理旧请求并计算剩余重试时间，准入后在同一次执行中设置过期时间。`HTTP_RATE_LIMIT_REDIS_PREFIX` 和 `RATE_LIMIT_REDIS_PREFIX` 是逻辑前缀，会按 `REDIS_KEY_PREFIX` 映射到部署的 Redis 命名空间。升级时可设 `REDIS_KEY_PREFIX=mp:` 保持默认限流键的可见性。

`RequestId`：读 `X-Request-Id`（必须 UUID v7，否则忽略并生成）→ 写入 `req.extensions()` 与响应头；错误响应由 `ErrorResponse.request_id` 带出 [参: `errors/mod.rs:272`]。

## 6. `AppState` 与 `app_data` 注入

[参: main.rs:751-786]，原代码逐个 `web::Data::new(Arc<...>)`，改为一个聚合结构按面裁剪注入，避免 `app_data` 缺失时 500。

```rust
pub struct AppState {
    pub cfg: Arc<AppConfig>,
    pub i18n: Arc<I18n>,
    pub metrics: Arc<SystemMetrics>,
    pub pool: DbPool,                                  // 仅中间件与 TenantTx 使用
    pub redis: Option<Arc<UnifiedRedisClient>>,
    pub audit: Arc<AuditLogManager>,
    pub storage: Arc<dyn StorageBackend>,
    pub search: Option<Arc<dyn SearchEngineAdapter>>,
    pub analytics: AnalyticsRuntime,                   // writer/reader 可为 None
    pub enforcer: Arc<RwLock<Enforcer>>,
    pub identity: Arc<IdentityServices>,               // auth, user, tenant, menu, casbin, host_app
    pub saas: Arc<SaasServices>, pub developer: Arc<DeveloperServices>,
    pub miniapp: Arc<MiniAppServices>, pub review: Arc<ReviewServices>,
    pub release: Arc<ReleaseServices>, pub dist: Arc<DistServices>,
    pub oauth: Arc<OAuthServices>, pub notify: Arc<NotifyServices>,
    #[cfg(feature = "im")] pub im: Option<Arc<ImServices>>,
}
```

注入规则：`App::new().app_data(web::Data::from(state.clone()))`，handler 通过 `web::Data<AppState>` 取；为兼容搬来的 handler（`web::Data<Arc<AuthService>>` 等 [搬: `api/auth.rs`]），`surfaces/console.rs` 同时注入 `state.identity.auth` 等旧形状，P1 拆 crate 时删除。

## 7. 租户事务规则（`TenantTx`）

[搬: `repository/diesel_impl/tenant_tx.rs`]，去掉 `run_for_app`（IM 专用，移入 `mp-im`），新增 `run_system`：

```rust
impl TenantTx {
    pub fn run<T>(conn: &mut PgConnection, tenant_id: Uuid, f: impl FnOnce(&mut PgConnection) -> Result<T, RepositoryError>) -> Result<T, RepositoryError>;
    /// 系统租户：set ab.tenant_id = 0000…，SET LOCAL ROLE 由 SystemScope 决定。
    pub fn run_system<T>(conn: &mut PgConnection, scope: SystemScope, f: impl FnOnce(&mut PgConnection) -> Result<T, RepositoryError>) -> Result<T, RepositoryError>;
}
pub enum SystemScope { OpsReadonly, IdentityLookup, Worker(&'static str /* domain */) }
```

- 每个 handler 恰好一个 `TenantTx::run`；跨域写入（如发布同时写 `release`、`search_outbox`、`analytics_outbox`、`audit_log`）允许在**同一事务**内，因为本平台单库多 schema 且 `mp_<d>_app` 角色被授予 outbox 表的 INSERT（与 agent-base ADR-0006 "不跨 schema 写"不同，这是有意简化：outbox 表是基础设施表，`db/schema.md` §12 已定义 worker 角色）。
- `run_system` 的写白名单：`tenants`、`tenant_plan`、`approval`、`audit_log`（`db/schema.md` §12）；其余写入在 `Instrumentation` 断言中失败。

旧账号仓储按全局 ID 解析归属时，`IdentityLookup` 使用 `mp_identity_app` 执行只读事务，调用精确查找函数获取租户和账号 ID。账号记录读取和写入进入已解析租户的事务，并在 SQL 中带 `tenant_id`。旧全局用户名登录只接受唯一归属，重名账号仍可走各自的租户登录。无租户过滤的列表使用 `mp_ops_readonly`，应用登录应仅获显式 `SET ROLE` 权限。已提供租户的列表、查找和存在性检查直接使用 `TenantTx::run`。

旧授权会话的撤销和两条 outbox 投递意图同属一个租户事务。兼容读取和租约回执以 `app_id` 与精确会话或事件 UUID 获取唯一租户，再执行带租户谓词的查询或更新。平台派发器以 `mp_platform_worker` 调用迁移 `0079` 的跨租户认领函数。函数按批次锁定已到期的任务，跳过其他派发实例已锁定的行，并为每次认领生成新令牌。完成及重试必须匹配应用、事件、持有方和令牌。

兼容刷新会话使用相同的只读流程解析精确哈希或唯一前缀。按账号撤销优先使用核心账号的租户，没有对应账号的历史会话仅在归属唯一时可撤销。写入冲突时，已有哈希所属租户保持原值。按完整会话域或设备域访问时直接使用可信的租户标识。全局分页使用运营只读角色。

### 7.1 同事务写入 outbox

业务事务需要产生投递意图时，使用 `TenantTx::run_outbox`。它先按 `TenantTx::run` 设置事务级租户，再创建不可脱离当前连接的 `TenantTxConn`。`OutboxWriter` 只接收该能力对象，PostgreSQL writer 从其绑定的租户 ID 写入，不接受调用者传入租户 ID。

```rust,ignore
TenantTx::run_outbox(&mut conn, tenant_id, |tx| {
    writer.write_search(tx, NewSearchOutbox {
        index: "miniapp".into(),
        doc_id: miniapp_id.to_string(),
        op: "upsert".into(),
        generation,
        payload: Some(payload),
    })?;
    Ok(())
})?;
```

`TenantTxConn` 不公开底层连接或构造器。outbox 插入与业务写入共用同一 PostgreSQL 事务，因此业务闭包返回错误时两者一并回滚。writer 覆盖 `mp_search.search_outbox`、`mp_analytics.analytics_outbox`、`mp_notify.webhook_delivery` 和 `mp_notify.mail_queue`。

## 8. Worker 框架（PG 租约互斥）

[新]，参照 agent-base `relay_lease` 栅栏 [参: `docs/agent-base/adr/0006-outbox-transport.md` 决定 4]。

表 `mp_platform.worker_lease(name, holder, expires_at, fencing)`，DDL 见 `db/schema.md` §2（权威）。`fencing` 即栅栏号（下文的 epoch），每次换主 +1。

```rust
#[async_trait]
pub trait Worker: Send + Sync {
    fn name(&self) -> &'static str;              // 租约名，如 "search_indexer"
    fn interval(&self) -> Duration;              // 空转轮询间隔
    fn batch_limit(&self) -> usize;              // 有界批，默认 1000
    /// 返回处理条数；0 表示本轮空
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError>;
}
pub struct WorkerCtx { pub pool: DbPool, pub holder: String, pub fencing: i64, pub cancel: CancellationToken }
```

调度算法（`worker.rs::run_with_lease`）：

1. `holder = {hostname}:{pid}:{random}`；循环：`INSERT INTO worker_lease(name, holder, expires_at, fencing) VALUES ($1, $2, now()+lease_ttl, 1) ON CONFLICT (name) DO UPDATE SET holder=EXCLUDED.holder, fencing=worker_lease.fencing+1, expires_at=now()+lease_ttl WHERE worker_lease.expires_at < now()` RETURNING fencing。无返回 → 未抢到，sleep `interval`，重试。
2. 抢到后启动心跳任务：每 `lease_ttl/3` 执行 `UPDATE worker_lease SET expires_at=now()+lease_ttl WHERE name=$1 AND holder=$2 AND fencing=$3`；更新 0 行 → 失主，取消 `cancel`。
3. 主循环 `tick`：worker 每个写事务开头执行 `SELECT 1 FROM worker_lease WHERE name=$1 AND holder=$2 AND fencing=$3 AND expires_at > now() FOR SHARE`（栅栏），无行 → 回滚并失主；拉取用 `FOR UPDATE SKIP LOCKED LIMIT batch_limit`。
4. `tick` 返回 0 → sleep `interval`；返回 ≥ batch_limit → 立即下一轮；错误 → 指数退避 1s…30s 并计数 `mp_worker_tick_errors_total`。
5. `cancel` 触发（失主或关停）→ 等待当前 `tick` 结束（≤ 30s）→ `DELETE FROM worker_lease WHERE name=$1 AND holder=$2 AND fencing=$3`。

租约是唯一的单实例互斥手段；不使用 Redis 锁（`ops/deployment.md` §4 同此）。

默认 `lease_ttl = 30s`，`interval = 1s`（outbox 类）/ `60s`（清理类）/ `1h`（`daily_snapshot`、`quota_monthly_reset`、`partition_maintainer`）。

### 8.2 通用 Outbox relay

为 search、analytics、webhook、mail 各启动一个 `OutboxRelayWorker`。每个 worker 只读取对应的 source，并使用其领域 worker 角色；mail 与 webhook 共用 `mp_notify_worker`。source 以 `next_attempt_at <= now()` 选择有界批，投递成功后在 fenced worker 事务中标记完成；投递失败则增加 `attempts` 并持久化下一次尝试时间。退避从 1 秒开始倍增，最大 30 秒，不因重试次数自动丢弃记录。Pending gauge 计入所有未完成行，包括等待退避到期的记录。

Source 映射：search 的完成标记为 `processed_at`，analytics 为 `flushed_at`，webhook 状态改为 `delivered`，mail 状态改为 `sent`。投递发生在数据库事务外，完成标记和失败时间更新各自使用单独的栅栏事务；因此进程在投递成功后、标记完成前崩溃时可能重复投递，sink 应按 outbox ID 做幂等处理。

进程中的分析源由 `analytics_flusher` 消费，通用 analytics source 继续供 backlog 和旧契约工具使用。`analytics_flusher` 的批次事务、重试上限和后端配置见 [mp-analytics.md](mp-analytics.md#5-outbox-worker-analytics_flusher)。

分析 flusher 的逐行清理与 partition maintainer 的整月清理共用 `ANALYTICS_OUTBOX_RETENTION_DAYS`。部署值和默认行为见 [分析配置](mp-analytics.md#12-配置)。

### 8.1 worker 清单（租约名 = worker 名，全部在 `worker` 或 `all` 角色启动，`signing_key_rotation` 另可在 `auth` 角色启动）

| worker | 职责 | 文档 |
|---|---|---|
| `package_validator` | 包校验与扫描 | `mp-miniapp.md` §7 |
| `review_sla` | 审核到期、领取超时、提醒 | `mp-review.md` §7 |
| `search_indexer` / `search_rebuild` | 搜索 outbox 投影 / 索引重建 | `mp-search.md` §5、§6 |
| `outbox_relay_search` / `outbox_relay_analytics` / `outbox_relay_webhook` / `outbox_relay_mail` | 四类 outbox 通用投递与持久化重试 | 本文 §8.2 |
| `analytics_flusher` / `daily_snapshot` | 分析 flush / 日快照 | `mp-analytics.md` §5、§9 |
| `webhook_deliverer` / `mail_sender` | Webhook / 邮件投递 | `mp-notify.md` §4、§5 |
| `oauth_revocation` | 撤销链大批量扇出（`mp_auth.revocation_job`） | `mp-auth.md` §10 |
| `signing_key_rotation` | JWKS 密钥轮换 | `mp-auth.md` §12 |
| `host_key_expirer` | Host Key `rotating → revoked` | `mp-identity.md` §8 |
| `quota_monthly_reset` | 月度配额旧行清理与存储对账 | `mp-saas.md` §4 |
| `tenant_retention` | 租户 tombstone 90 天后全域删除 | `mp-saas.md` §9 |
| `upload_session_reaper` | 过期分片会话 abort、孤儿包对象清理 | `mp-miniapp.md` §6.1 |
| `async_job_runner` | 导出、`privacy.delete_user` 等异步任务（§14.5） | 本文 |
| `audit_mirror` | 消费已提交的审计镜像任务，按后端投递与重试 | 本文 §14.4 |
| `partition_maintainer` | 每日预建 `access_token` / `device_session` 未来 7 天日分区并 drop 超 8 天分区；每月确保 `audit_log` 当月及未来 3 个月分区，滚动创建 `analytics_outbox` / `webhook_delivery` / `release_event` 分区；前三者按 NFR 保留期删除（`audit_log` 先导出归档），`release_event` 永久保留 | 本文 |
| `ttl_cleaner` | 有界批次清理；当前已接入 `mp_platform.idempotency_key`（每批 1000、每小时）；其他 TTL 表由属主模块注册并使用其领域 worker 权限 | 本文 §8.3、各域文档 |
| `approval_expiry` | 每分钟在 Audit worker 租约下扫描过期的待审批记录。每批最多 1,000 条，跳过锁定记录 | 本文 §14.6 |
| `dist_credential_cleanup` | 每小时清理过期已满 24 小时的清单令牌和启动票据，两个表共用每批 1,000 条 | [分发服务](mp-dist.md) |
| `native_otp_cleanup` | 每小时清理过期已满 24 小时的原生账号验证码，每批最多 1,000 条 | [认证服务](mp-auth.md) |
| `native_otp_sender` | 网关配置齐全时投递邮件和短信验证码，持久化退避，清除过期任务 | [通知服务](mp-notify.md#5-邮件) |
| `p2p_call_state_cleanup` | 启用 PostgreSQL IM 且使用默认 app 范围时，清理超过保留期限的通话状态 | [IM 服务](mp-im.md) |
| `im_push` | IM 推送（feature `im`，`im` 角色） | `mp-im.md` |

### 8.3 TTL 清理扩展约定

`IdempotencyKeyCleaner` 是平台 TTL 清理实现：每次 `tick` 仅删除最多 1000 条已到期记录，使用 fenced worker 事务，批次间通过独立 tick 提交并释放事务。查询使用 `FOR UPDATE SKIP LOCKED` 支持多个实例安全并发；满批时通用 worker loop 立即开始下一批，未满批则按小时轮询。

新增其他 TTL 表时，由属主模块定义自己的清理 worker、保留条件与角色授权，并将实现注册到 `main.rs` worker 清单；不得让平台 worker 获得跨域表 DELETE 权限。

### 8.4 通知订阅接口

平台总线只承载允许丢失的通知，例如缓存失效或策略刷新提示。搜索投影、分析事件和 Webhook 在业务事务内写入 PostgreSQL 的持久队列。审计在同一事务内追加 PostgreSQL 权威记录，所选镜像的投递意图也在同一事务入队。提交后即使进程在发送通知前退出，worker 仍通过租约轮询已提交的待处理行。发布流程要求在同一事务写入发布状态和搜索投影意图。审计接入见本文件 §14.4。业务写入和投影接入见 [搜索投影](mp-search.md)与[发布流程](mp-release.md)。

| 使用方 | 当前主题 | 路由 |
|---|---|---|
| 平台 `PlatformBus` | 生产代码尚未注册主题 | `MQ_BACKEND` 选择 Basu 或 Core NATS。现有入口装配共享客户端和就绪探针。 |
| IM updates 的 MQ 适配器 | `updates.events`，配置 `EVENT_BUS_NATS_SUBJECT_PREFIX` 后为 `<prefix>.updates.events` | `UPDATES_EVENT_BUS_BACKEND=nats` 选择 IM 传输。IM 的进程内路径使用独立的 Basu 事件总线。 |

IM updates 的配置和消费约定见 [IM 服务](mp-im.md)。

发布接口先提交发布状态和 `search_outbox`，再返回成功。发布进程退出后，独立 worker 从 PostgreSQL 读取原代号，投影到租户索引并确认同一行。两种搜索引擎均通过发布进程被强制终止后启动 worker 的本机合同。两个进程各自使用进程内 Basu。 [崩溃恢复合同](../../../crates/mp-server/tests/contract/dev_release_sa01.rs) [双引擎回执](../../gates/evidence/f4-local-search-after-api-crash/receipt.json)

`MqClient::subscribe_with_group(topic, Some(group))` 为同组成员共享每条消息。独立消费组各自收到完整副本。传入 `None` 或调用 `subscribe(topic)` 建立普通订阅。Basu 的主题、消息和游标都属于当前进程。Core NATS 按 subject 路由在线订阅，JetStream 的持久主题由流配置管理。

```rust
use mp_server::mq::{MqClient, MqResult};

async fn receive_hint(bus: &MqClient, apply: impl FnOnce(&[u8]) -> bool) -> MqResult<()> {
    let mut subscription = bus
        .subscribe_with_group("example.refresh_hint", Some("refresh-workers"))
        .await?;
    if let Some(delivery) = subscription.next().await {
        let message = delivery?;
        if apply(message.payload()) {
            message.ack().await?;
        } else {
            message.nack().await?;
        }
    }
    Ok(())
}
```

两种确认都结束对当前投递的处理。JetStream 收到 `nack` 后由 broker 重投。Basu 和 Core NATS 的确认在本地完成，两者都按可丢失通知的语义运行。

发布端通过 `MqConfig::builder().retry(RetryConfig { .. })` 设置退避。`max_attempts` 表示首次发送以外的重试次数，默认 3。可重试错误使用配置的初始间隔、倍数、抖动和最大间隔。单条或批量发送最终返回错误时，`mp_mq_send_failures_total{backend}` 为这次调用增加一次。调用方应在业务事务结束后发通知，避免让退避延长事务。

## 9. 健康与就绪

[搬: `monitoring/mod.rs`、`configure_with_path`]。

- `GET /api/v1/health/live`：进程存活，始终 200。
- `GET /api/v1/health/ready`：必需检查通过返回 200，否则 503。响应包括 `{checks:{db, migrations, audit, storage, redis, mq, search, analytics, im}}`。
  - `db`：`SELECT 1` 任一域池；`migrations`：无待执行；`audit`：`AuditLogger::health_check` [搬: `audit/traits.rs:25`]；`storage`：`exists(bucket, ".probe")`。
  - S3 探针对象缺失时仍报告存储可达。连接与授权错误会使 `checks.storage` 为 `down`，就绪端点返回 503。响应使用固定错误摘要。
  - 就绪探针检查权威数据库审计的表读取、`INSERT`、ID 序列权限和连接事务的读写状态。探针不追加审计事件。数据库审计初始化失败时服务退出，运行中失败时就绪端点返回 503。文件和 Quickwit 镜像的故障由投递 worker 记录并重试。
  - `redis`、`mq`、`search`、`analytics` 不可达时报告 `degraded`，其他必需检查通过时仍返回 200。启用 IM 角色时，协议服务和配置的 Updates 存储都须就绪，`checks.im=down` 返回 503。其他角色报告 `checks.im=disabled`。
  - Redis、Typesense、Meilisearch 和 ClickHouse 的进程契约依次验证离线启动、连接恢复、已建立连接中断和再次恢复。MinIO 契约验证两种 S3 模式的 503 到 200 恢复，PG17 审计契约逐项撤销并恢复追加所需权限。 [进程契约](../../../crates/mp-server/tests/adapter_process_readiness_test.rs) [存储契约](../../../crates/mp-server/tests/health_ready_test.rs) [审计契约](../../../crates/mp-server/tests/audit_readiness_postgres_contract_test.rs)
- `GET /metrics`：Prometheus [搬: `SystemMetrics`]；指标名以 `ops/observability.md` §3 目录为准（`mp_outbox_pending{domain}`、`mp_manifest_requests_total{outcome}`、`mp_oauth_tokens_issued_total`、`mp_http_requests_total{surface,code}` 等），本模块新增 `mp_worker_lease_held{name}`、`mp_worker_tick_errors_total{name}`。
- `GET /api/v1/version`：`{build, contract_release_id, min_sdk_version}`。

## 10. 优雅关停

实现入口为 `main.rs` 的信号处理和 `shutdown::graceful_shutdown`。

兼容 IM 入口由 `im_bootstrap::ImHost` 装配。它选择运行网关的角色并提供就绪探针、Wire2 路由、平台凭据、推送凭据和维护任务。Auth 角色可单独签发凭据，`im` 或 `all` 角色才启动兼容网关。关闭 feature 时，适配器报告 `checks.im=disabled`，公开面仍由原路由返回 3800。 [装配入口](../../../crates/mp-server/src/im_bootstrap.rs)

1. SIGINT / SIGTERM → `ready=false`（`/ready` 立即 503，LB 摘流）；等待 `SHUTDOWN_DRAIN_SECS`（默认 5s）。
2. `cancel` 所有 worker（§8 第 5 步）。运行中的 tick 最多等待 25 秒，剩余时间释放租约。整个 worker 阶段最多 30 秒。数据库无法在期限内删除租约时，由租约 TTL 兜底。
3. `ImHost::stop()` 通过 `mp_im::stop` 停止兼容 IM 协议服务，并注销当前 Redis 集群节点。协议停止报错时仍执行节点注销。
4. `server.stop(graceful=true)` 等待在途请求，上限 15s [搬]。
5. `ImHost::drain_socket_cleanup()` 等待 HTTP 结束后的断连清理与恢复快照。释放 Redis 连接，flush tracing，正常退出。

## 10.1 IM 宿主与小程序业务

默认构建开启 `miniapp-distribution`，装配清单、清单令牌轮换、启动检查、发布快照仓储和 SDK 事件上报。选择 `--no-default-features --features diesel-backend,im` 时，IM 宿主保留设备注册、设备会话和 IM 凭据接入。清单、轮换、启动检查和事件上报返回 404 / 1002，并使用通用 HTTP 配额。设备注册仍按现有契约返回首个清单令牌。 [业务库接入](mp-miniapp.md#21-分发规则的独立接入)

### 小程序平台单独部署

使用下列组合构建小程序平台宿主。部署时应用 PostgreSQL `core` 迁移，按需运行 `api`、`auth` 和 `worker` 角色。HTTP、数据库及存储适配器由 `mp-server` 装配，分发和应用授权规则由 `mp-miniapp` 提供。

```sh
cargo build --locked -p mp-server --no-default-features \
  --features miniapp-distribution,miniapp-sdk-oauth --bin mp-server
```

该组合的生产与构建依赖图排除 IM 运行时和协议库。`checks.im.status` 报告 `disabled`，`oauth.im.credentials` 返回 404 / 3800。单独部署仍支持设备注册、启动、清单、包下载和 SDK OAuth 路由。接入小程序内 IM 时，使用启用 `im` 的 Auth 签发服务，客户端持凭据连接独立 IM 网关的 Wire2 地址。 [双向依赖门禁](../../../scripts/test/im-host-dependency-boundary.sh) [本机验收](../../gates/evidence/platform-only-1135f6ff/receipt.json)

### PostgreSQL IM 源码迁移

在平台工作区运行 `python3 scripts/package/export-im-host.py output/im-host-source`，从当前 Git 提交导出到新目录。导出目录是独立 Cargo workspace，包含 `mp-server`、`mp-im`、协议、公共库、`mp-migrate`、PostgreSQL 迁移和编译所需的契约。目录内的 `README.md` 记录构建命令，`SOURCE_REVISION` 记录源提交。 [导出器](../../../scripts/package/export-im-host.py)

例如把源码包从 `im-host-source` 移到另一目录后，可复用原来的 `CARGO_TARGET_DIR`。`mp-migrations` 生成的嵌入清单会在每次编译时从当前包路径加载迁移、锁文件和 RLS 契约。验收脚本会先检验缓存清单从旧目录切换后的编译结果。 [目录迁移示例](../../bugfix/BugFix-20261202-migration-embedding-cache.md)

导出清单只选择生产目标，排除 `mp-miniapp`、`mp-dist`、SDK 和测试专用工作区成员。兼容宿主继续使用现有平台身份、设备、租户映射和 `core,im` 迁移。接入自有身份的项目使用各网关已有的身份和配置接入点。 [隔离构建合同](../../../scripts/test/im-host-source-bundle-test.sh)

迁移依赖检查覆盖 PostgreSQL 兼容宿主、独立网关和组合 workspace。三种构建的生产与构建依赖均排除小程序业务、分发和 SDK。独立网关也排除 `mp-server`。启用 SDK OAuth 的小程序库单独检查，生产依赖保持与 IM 运行时分离。 [依赖检查](../../../scripts/test/im-host-dependency-boundary.sh)

源码包携带兼容宿主和 `mp-im` 的 ScyllaDB CQL 迁移。包内的 `scripts/migrate/scylla-migrations.sh` 按原版本顺序列出需要执行的文件。用 `--no-default-features --features diesel-backend,im,scylla-backend,redis-cache,mq-nats` 构建，可按部署选择 PostgreSQL 或 ScyllaDB 兼容仓储。按包内说明配置 ScyllaDB keyspace 并应用全部版本化 CQL，包含启动时读取的 Casbin 策略表。平台身份与凭据签发使用 `DATABASE_URL` 指向的 PostgreSQL。独立网关使用 PostgreSQL 与 Redis。 [空库启动回归](../../bugfix/BugFix-20261201-im-scylla-casbin-migration.md)

迁移时将 `mp-server` 与 `mp-im`、`mp-im-protocol` 及源码包中的公共依赖一起带走。`mp-server` 提供 HTTP 宿主、设备会话和 IM 凭据。`mp-im` 提供消息、同步和 P2P，并可用 `mp-im-gateway` 单独部署。`mp-miniapp` 留在小程序平台，承载清单、灰度、启动授权、启动票据规则和 SDK 事件校验。平台构建通过 `miniapp-distribution` 装配 HTTP 路由及专用持久化适配器，包括启动票据仓储。 [小程序业务边界](mp-miniapp.md#21-分发规则的独立接入)

| 依赖边界 | 职责 |
| --- | --- |
| `mp-server` → `mp-im` → `mp-im-protocol` | 复用 HTTP 宿主和 IM API，承载消息、同步、P2P 与 Wire2 协议 |
| 平台宿主装配 → `mp-miniapp` → `mp-dist` | 装配小程序分发与启动业务，使用领域规则和分桶算法 |

迁移包保留兼容身份与 `core,im` 数据库迁移。平台默认通过 `miniapp-sdk-oauth` 装配 `/oauth2/authorize` 和设备凭据方式的 `/oauth2/token`，由 `mp-miniapp` 处理小程序授权和令牌生命周期。迁移宿主的 Auth 可验证平台已签发的用户令牌，并用当前设备会话换取 IM 凭据。未启用小程序授权的宿主对这两条小程序 OAuth 请求返回 404 / 1002。 [SDK 授权接入](mp-miniapp.md#22-sdk-oauth)

| 部署方式 | 设备会话和 IM 凭据 | Wire2 |
| --- | --- | --- |
| 独立网关 | `mp-server` 的 `MP_ROLE=auth` | `mp-im-gateway` |
| 兼容网关 | `mp-server` 的 `MP_ROLE=auth` | `mp-server` 的 `MP_ROLE=im` |
| 单进程兼容宿主 | `mp-server` 的 `MP_ROLE=all` | 同一进程 |

签发 IM 凭据的宿主通过 `IM_WIRE2_ENDPOINT` 下发客户端实际连接的 Wire2 地址。独立网关和签发宿主使用同一份 IM JWT 签名密钥。 [部署配置](../ops/deployment.md#31-预发-im-部署清单)

新增的小程序分发规则放在 `mp-miniapp`，由平台宿主注入授权、仓储和外部服务。当前 IM 源码包携带完整的 `core,im` 数据库迁移，其中 `core` 会建立 `mp_miniapp` 等平台 schema。有历史数据的部署继续通过 worker 角色清理已过期的启动票据和设备注册产生的清单令牌。 [现有 core 迁移](../../../db/migrations/core/2026-10-30-000005_0005_mp_miniapp/up.sql) [凭据清理](mp-dist.md)

`mp-im-protocol/proto/api.proto` 和 `types.proto` 属于 `im.protocol`。新增小程序平台的 Protobuf API 时，使用独立 protobuf package 及自己的 `api.proto` 和 `types.proto`。平台现有 HTTP 契约位于 `mp-contract`。 [IM 协议](../../../crates/mp-im-protocol/proto/api.proto)

在原工作区执行 `bash scripts/test/im-host-source-bundle-test.sh --runtime` 可运行源码包的实际联调。`DATABASE_URL` 指向可创建测试数据库的隔离 PostgreSQL，`MP_TEST_REDIS_URL` 指向隔离 Redis。移动导出目录后，用包内的 `mp-migrate` 建表、用包内 `mp-server` 的 Auth 角色签发凭据，再验收独立 WSS 网关的双节点收发和 SDK 双宿主重连。 [数据库夹具](../../../scripts/migrate/test-env.sh)

双宿主检查在原工作区以 `miniapp-sdk-oauth` 编译平台测试宿主，使用实际小程序授权码和令牌处理器。包内 Auth 收到设备会话和 SDK 令牌后兑换 IM 连接凭据。脚本先校验包内 Auth 的路由清单和生产依赖。 [源码包合同](../../../scripts/test/im-host-source-bundle-test.sh)

用 `--runtime-scylla` 时，额外提供 `SCYLLA_CONTACT_POINTS`、已应用包内 CQL 的隔离 `SCYLLA_KEYSPACE` 和隔离的 `MP_TEST_NATS_URL`。脚本从迁移后的目录链接兼容宿主，通过 HTTPS 读取并验证签名密钥。两个 SDK 向包内 Auth 换凭据，再通过 WSS 复验在线互发及断线补齐。该路径的回执为 `gatewayMode=packaged-scylla`。 [运行检查](../../../scripts/test/im-host-source-bundle-test.sh)

## 11. 配置键（本文件新增部分）

| 键 | 默认 | 说明 |
|---|---|---|
| `MP_ROLE` | `all` | §4 |
| `MP_INSTANCE_COUNT` | 1 | Redis 限流降级时用于拆分进程内额度 |
| `WORKER_LEASE_TTL_SECS` | 30 | §8 |
| `WORKER_BATCH_LIMIT` | 1000 | 有界批上限 |
| `SHUTDOWN_DRAIN_SECS` / `SHUTDOWN_TIMEOUT_SECS` | 5 / 15 | §10 |
| `APP__SERVER__WORKER_MAX_BLOCKING_THREADS` | Actix 默认设置 | 对应 `[server].worker_max_blocking_threads`。接受正整数，限制每个 HTTP worker 的阻塞任务线程数。HTTP 和 HTTPS 共用该配置。 |
| `CASBIN_MODEL_PATH` | `casbin/model.conf` | [搬] |
| `CORS_ALLOWED_ORIGINS` 等 5 项 | [搬: main.rs:689-703] | 控制台域名白名单 |
| `APP_TLS_ENABLED`、`TLS_CERT_PATH`、`TLS_KEY_PATH` | false | [搬] |
| `MONITORING_ENABLED`、`MONITORING_METRICS_PATH` | true / `/metrics` | [搬] |
| `REDIS_KEY_PREFIX` | `mp:{RUN_MODE}:` | 对应 `[redis].key_prefix`，支持 `APP__REDIS__KEY_PREFIX` 覆盖。搜索和 HTTP、协议限流共用启动配置，Redis 包装层将逻辑键开头的 `mp:` 替换为物理前缀。 |
| `MIN_SDK_VERSION` | `0.1.0` | 运行时读取；`X-SDK-Version` 低于它返回 426 / 1006（`version::SdkVersionGate`），并由 `GET /api/v1/version` 报告 |
| `MP_CONTRACT_RELEASE_ID`、`MP_BUILD`（构建时） | `dev-<contract_hash>`、crate 版本 | `build.rs` 嵌入；发布构建由 `node scripts/contract/release-id.mjs` 生成前者（`<git sha12>-<contract_hash>`，后缀必须等于 `catalog.json` 的 `contract_hash`，否则构建失败），后者为 CalVer |
| `PLATFORM_SETTINGS_REFRESH_SECS` | 30 | §14.7 |

其余见 `ids-time-config.md` §3。

Rust 缓存入口位于 `mp_infra::cache`。用 `CacheKeyspace::new("staging", None)?` 构造前缀后，将其交给 `CacheConnection::new(connection, keys)`。调用 `cache.set("mp:hostkey:hk_ABC", bytes, Some(600)).await?` 会写入 `mp:staging:hostkey:hk_ABC` 并设置 600 秒过期时间。非法键或缺少过期时间时调用返回配置或参数错误，Redis 无需接收命令。

`cache.set_if_absent("mp:hostkey:hk_ABC", bytes, Some(600)).await?` 只在键不存在时写入，返回是否写入。用 `cache.expire(key, Some(90)).await?` 续期，用 `cache.increment(counter_key, Some(90)).await?` 原子递增整数并刷新过期时间。

使用 `CacheClient::from_topology(RedisConfig::from_platform_env()?, keys)?` 应用平台拓扑。选用 `CACHE_BACKEND=redis` 时，搜索 worker 使用这一入口处理 Redis 墓碑。三拓扑契约可通过 `scripts/migrate/test-env.sh run -- cargo test -p mp-server --features redis-cache --test cache_contract_test` 运行。单独运行该目标时，测试环境只启动 Redis。已安装 Redis 工具时可使用本机进程，也可设置 `MP_TEST_ENV_REDIS_TOPOLOGY_DOCKER=1` 使用容器。

连接拓扑、连接池和断路器由 `mp_infra::redis_runtime` 提供。原 `mp_server::cache` 路径继续导出这些类型。用 `client.get_connection_with_system_metrics(Arc::clone(&metrics)).await?` 将连接和命令指标写入服务的 `SystemMetrics` 注册表。

已有 IM 状态使用 `mp_infra::redis_state`。例如，`RedisStateClient::open(url)?.connect()?.get_integer(counter_key)?` 可读取现有序列号。序列号、投递队列、配置中心和集群注册沿用各自的数据地址和生命周期。运行 `node --test scripts/test/redis-dependency-boundary.test.mjs` 可以检查工作区内 Redis SDK 的直接依赖归属。

使用 `mp_server::cache::TenantCache::for_tenant(&context)` 绑定当前请求的租户。调用 `tenant_cache.get(&mut cache, "manifest", &miniapp_id.to_string()).await?` 会读取该租户的发布快照键。业务域和资源 ID 各为一段，写入还需要传入以秒为单位的正数 TTL。

## 12. 指标与日志

- 每个面一个 `surface` 标签；每个 worker `name` 标签；租约抢占 / 失主事件以 `warn` 记录，含 `holder`、`epoch`。
- 日志脱敏：`Secret<T>` 包装 `JWT_SECRET`、host key secret、client secret [搬: `crates/infra/observability`]。
- 请求日志由 `HttpObservability` 生成，`JsonLogLayer` 对 stdout 和滚动文件使用同一套字段分类。响应通过内部扩展携带业务错误码，日志层不读取响应正文。
- 部署通过 `MP_LOG_HMAC_KEY` 向同一环境的实例注入共享密钥。本地未配置时使用进程随机密钥。

## 13. 测试点

| 层 | 用例 |
|---|---|
| L0 | `roles.rs`：`MP_ROLE=api,auth` 解析；非法值启动失败。`worker.rs`：两个 holder 竞争同名租约只有一个成功；心跳失败后 `cancel` 触发；epoch 栅栏阻止旧持有者推进 |
| L1 | `TenantTx::run_system` 对非白名单表写入被拒；`Instrumentation` 断言每条 SQL 含租户谓词 |
| L2 | 启动序列：缺迁移退出码 3；审计不可用启动失败；Redis 不可用仍 ready（degraded） |
| L2 | 关停：SIGTERM 后 `/ready` 503，在途请求 15s 内完成，worker 租约被删除 |
| L2 | 各面中间件顺序：admin 面 `X-Tenant-Id` 非 system tenant 被忽略；dist 面无签名 401 `SignatureInvalid` |

## 14. 平台内建模块（无独立域 crate，代码在 `mp-infra` / `mp-server`）

以下 catalog 方法与表没有独立服务文档，由本节设计并归属 `mp-server`（§15）。

### 14.1 文件 `file`（`open.files.*`、`dev.files.*`）

[搬: `services/file.rs` `init_presigned_multipart`:1491、`confirm_multipart`:1811、`abort_multipart`:1268、`api/file.rs`]，挂到 `/v1/open/files`（`OAuthBearer` + `Scope`）。

| 方法 | 算法 |
|---|---|
| `open.files.presign{filename, size, content_type, sha256?}`（`file.write`） | 1. `size ≤ plan.max_file_mb`，否则 `FileTooLargeForPlan`（3701）；`content_type` ∈ 平台白名单（`platform_settings.file_content_types`），否则 `FileTypeNotAllowed`（1602）。2. 预检 `file_quota_usage.used_bytes + size ≤ file_quota_gb`，否则 `FileQuotaExceeded`（3700）。3. 预分配 `file_id`，对象键 `files/{tenant_id}/{app_id}/{owner}/{file_id}`（`owner` = openid 或 `_app`），`init_multipart`；`upload_session(purpose='user_file', miniapp_id, user_id = token 的用户或 NULL, file_id, part_size = 8 MiB（5–64 MiB）, total_size=size, sha256, meta{filename, content_type}, expires_at = now+24h)`。4. 返回 `{upload_session_ref, parts[{n, url(1h)}], complete_url = /v1/open/files/{mp_file_ref}:complete}`；catalog 路径中的 `{file}` 即该预分配的 `mp_file_` ref |
| `open.files.complete{etags[]}` | 会话 `open` 且属本 token 的小程序（user token 还要求同一用户）；`complete_multipart`；`get_metadata` 大小 = `total_size`，否则 `FileUploadIncomplete`（1603）。同事务：`INSERT files(id=file_id, tenant_id, app_id, owner_user_id, scope='miniapp_user', …)`；`UPDATE file_quota_usage SET used_bytes = used_bytes + size, file_count = file_count + 1 WHERE … AND used_bytes + size <= quota`（0 行 → 删对象，3700）；`QuotaGuard::reserve(StorageBytes, size)`（同样原子，`mp-saas.md` §4）；`upload_session.state = completed`；webhook `file.uploaded` |
| `open.files.get / download / delete / list` | user token：只能访问 `owner_user_id = 本用户` 的文件；client token：本小程序全部文件。`download` 302 签名 URL 600s；`delete` 删对象 + 删行 + 两个配额 `release`；`list?owner=openid` 游标分页 |
| `dev.files.list / delete`（组织 Admin+） | 仅元数据（`filename`、`size`、`content_type`、`owner_openid`、`created_at`），不提供内容下载；`delete` 同上并审计 `file.delete` |

预签名由 `OpenFileUploadService::presign(issuer_host, bearer_digest, request)` 完成。它按当前签发方解析租户，检查用户或机密客户端令牌的有效 `file.write`，并读取 `mp_file.open_upload_policy` 给出的文件大小上限、MIME 白名单和应用剩余配额。读取使用租户事务，已配置套餐优先于默认套餐。操作者须配置 `platform_settings.file_content_types` 为 MIME 字符串数组。用户对象键使用稳定 OpenID，取得密钥后会复验用户授权。机密客户端对象键使用 `_app`。

用相同的文件名、字节数、MIME 类型和可选 SHA-256 再次调用 `open.files.presign`，并传入首次返回的 `upload_session_ref`，即可续签。服务复验当前 `file.write`，用租户、应用、用途及用户权限锁定原会话，并核对文件声明。`uploaded_parts[{n, etag}]` 列出存储侧已收到且大小匹配的分片，`parts[{n, url}]` 只为缺失或大小不匹配的分片签发 PUT 地址。新地址最长有效 1 小时且受原会话截止时间限制。响应沿用原 `upload_session_ref` 与 `complete_url`。分片未齐或链接过期时用新的 `X-Request-Id` 请求当前计划，同一次 HTTP 续签的网络重试使用原请求 ID。

两个上传方法挂载在 Open HTTP 面，原始回执和重放回执都使用 `Cache-Control: no-store`。`X-Request-Id` 配合 scope 中间件计算请求指纹，记录按签发租户、应用及用户或机密客户端划分。服务在回放前检查当前 OAuth 授权。同键同请求返回首个回执，并发预签名只保留一个会话，取消落败的对象上传。原业务写入和幂等回执同时提交，同键异请求返回 3900。配置本地存储或代理 S3 时，Open 角色会提供签名传输入口，并使用文件配置中的私有存储桶。

小程序文件完成使用 `UploadSessionService::complete_file(scope, session_id, etags, limit_bytes, publish)`。通过已有业务回调写文件行和事件。`FileQuota::reserve` 按核验后的对象大小计量，3700 会回滚回调写入、清理合并对象并将会话设为 `aborted`。删除事务用实际删除行的 `file_size` 调用 `FileQuota::release(conn, tenant_id, miniapp_id, size_bytes)`，并传播错误以同时回滚删除。并发或重复删除只有首次成功改变文件状态的事务释放配额。

Open 完成路径使用 `UploadSessionService::complete_file_by_ref(scope, file_ref, etags, limit_bytes, publish)`。该入口解码 `mp_file_` 中的文件 UUID，在租户事务内按租户、应用、文件和 `user_file` 用途定位会话并锁行。终端用户还须与会话所有者匹配。服务对无法唯一定位的会话返回 1002，重复完成已发布的会话返回原回执。旧上传流程继续使用上传会话 UUID。

`OpenFileUploadService::complete` 复验签发方和文件写入授权，在合并对象通过核验后再次检查授权与套餐。在同一个发布事务中预留应用与租户存储配额、写入 `public.files` 和订阅客户端的 `file.uploaded`，并保存完成回执。租户累计计量使用 `storage_bytes` 台账做原子累加，首次写入时以应用文件和包用量初始化。配额拒绝会回滚文件、两级计量与通知，清理未发布对象并终止会话。

应用文件使用 `scope='miniapp_user'` 和 `owner_user_id`，机密客户端拥有的文件将用户列留空。该作用域允许省略旧上传账号和 MD5，旧文件仓储按作用域隔离读写。迁移 `0099` 的回滚在存在缺少旧字段的应用文件时由 PostgreSQL 阻止，以保护已发布记录。

`GET /v1/open/files/{file}` 返回 `file_ref`、`filename`、`size`、`content_type` 和 `created_at`。`GET /v1/open/files/{file}:download` 返回 302，`Location` 携带最长有效 600 秒的签名 GET 地址。调用方从该地址获取内容时使用独立请求。两条路由均要求当前有效的 `file.read`。查询在签发租户的事务中限定应用、文件用途和完成状态。用户令牌进一步限定文件所有者，机密客户端令牌可读取其应用内的文件。已删除、未完成或越权的文件统一返回 1002。不返回存储桶和对象路径。下载重定向使用 `Cache-Control: no-store` 和 `Referrer-Policy: no-referrer`。

`upload_session` 过期由 `upload_session_reaper` 处理（state-machines §9）。

回收器由 `MP_ROLE=worker` 或 `all` 启动，使用配置中的存储桶和 `mp_file_worker` 角色。未满批时每分钟轮询，满批后立即继续。单批选择最多 1,000 条开放会话，跳过正在完成或取消的行。在每条会话的受租约保护事务中取消底层上传，并清理该会话预留的未发布对象，成功后写入 `expired`。存储失败的会话留待退避重试。

业务代码通过 `repository::diesel_impl::upload_session::UploadSessionRepository` 操作该表。例如 `UploadSessionRepository::create(conn, tenant_id, &draft)?` 返回带 UUIDv7 的 `open` 会话，`UploadSessionRepository::find(conn, tenant_id, session.id)?` 按相同租户读回。完成业务校验后，调用 `UploadSessionRepository::transition_open(conn, tenant_id, session.id, UploadSessionState::Completed)?`。返回 `None` 表示当前租户中没有这条开放会话。调用方可再读当前状态以处理重试。

分片创建可调用 `UploadSessionService::new(pool, file_storage.backend()).create(tenant_id, request).await?`。请求使用 `ObjectKey` 构造目标，由业务调用方填写该用途的 `max_total_size`。20 MiB 包按默认 8 MiB 切分返回三条编号连续的 PUT URL，每条有效一小时，会话有效 24 小时。仓储元数据中的 `bucket` 和 `storage_key` 由创建服务根据目标设置。

完成可调用 `service.complete(scope, upload_id, etags, publish).await?`，其中 `scope` 包含租户、小程序、用途和可选用户。按分片编号升序传递 ETag。回调 `publish(conn, session, object)` 在会话事务中写文件和配额并返回业务响应。服务保存首次提交的响应供重试回放。客户端取消可调用 `service.abort(scope, upload_id).await?`。完成和取消通过同一会话行锁协调。

`StorageBackend::generate_presigned_{upload,download,part}_url` 返回客户端直接请求的 HTTP 方法、URL 与过期时间。直连 S3 返回原生 URL。配置应用签名的本地与代理 S3 将 URL 发往 `/api/v1/storage/transfer`，读取用 GET，写对象或分片用 PUT，分片响应返回 `ETag`。入口先校验签名和作用域，再访问存储。上传体受文件大小配置限制。部署参数见 `ops/deployment.md` §7。

### 14.2 KV 同步 `store`（`open.store.sync.push/pull`，可选能力，P5）

`mp_file.store_kv` 在租户事务内按 OAuth 授权的应用和账号定位。先校验实时 `store.sync` 授权，再读取已提交的重放记录。写入批次与重放回执一起提交。每个账号的应用 Store 用事务级锁串行分配版本，确保一次读取推进游标后，同一 Store 中版本更早的写入已经提交。

`push{items[{key,value,base_version}]}` 逐键比较当前版本。版本 `0` 表示未创建，`value: null` 写墓碑。请求返回 `applied[{key,version}]` 和 `conflicts[{key,server_value,server_version}]`。冲突键保持当前版本，由客户端使用返回的版本合并后重推。每批最多 100 个不同的键，每个 JSON 值最多 64 KiB。

`pull?since=<version>` 按 `version` 升序返回最多 100 条当前记录，保留墓碑。客户端使用 `next_since` 继续拉取，并依据 `has_more` 判断当页后是否还有记录。 [请求与响应](../api/catalog.md#15-open-store-增量同步)

### 14.3 贴纸 `open.stickers.packs.list`

feature `animation`（P7）。feature 关闭时返回 `{items: [], next_cursor: null}`；P7 再定义贴纸包表（`files.scope='sticker'` 存图片）。

### 14.4 审计（`tenant.audit.*`、`admin.audit.*`，表 `mp_audit.audit_log`）

- 业务仓储在 `TenantTx::run_outbox` 内调用 `AuditLogManager::write_in(tx, entry)`。writer 从事务读取租户并在同一连接追加 `mp_audit.audit_log`，同时按当前配置入队。调用方用 `?` 将字段校验和 SQL 错误返回给事务。动作分类与必填字段见 `security/authn-authz.md` §8。
- `AuditWriter.write_in_with_mirror(tx, entry, target)` 同时提交审计行和 `mp_platform.async_job` 中的 `audit.mirror` 任务。任务保存镜像目标、租户、审计 ID 和创建时间。数据库入队函数以事务租户校验源行，业务角色通过该函数入队。
- `audit_mirror` 在 `worker` 或 `all` 角色运行。服务登录需能切换到 `mp_platform_worker` 消费队列，以及 `mp_audit_worker` 读取源行。投递在数据库事务外执行，每批最多八条。失败后以 5 秒起步、最多 5 分钟的退避重新调度，并增加 `mp_audit_mirror_failures_total{backend}`。
- 文件后端同步写入原始审计 JSONL。Quickwit 后端把完整审计行置于 `details`，按接收回执清理队列。Quickwit 0.8.1 的回执表示接收排队，新版的明确拒收会保留任务。外部回执丢失时同一审计 ID 可能再次投递。 [Quickwit 0.8.1 接口](https://quickwit.io/docs/0.8.1/reference/rest-api#ingest-data-into-an-index) [Quickwit 接收回执](https://quickwit.io/docs/reference/rest-api#ingest-data-into-an-index)
- PostgreSQL 构建默认启用 `AUDIT_BACKEND=db`。`AUDIT_BACKEND=file|quickwit` 为已提交的数据库审计行启用异步镜像。服务启动和就绪均检查数据库，现有 `AuditLogManager::log` 调用经租户事务追加数据库行与镜像任务。
- `tenant.audit.list`（TenantAuditor+）：过滤 `actor`、`action` 前缀、`resource_ref`、`from/to`（≤ 90 天），走只读副本池；`admin.audit.list` 跨租户 `run_system(OpsReadonly)`，可带 `tenant`。
- `*.audit.export`：建 `async_job(kind='audit_export')`（§14.5），CSV 写 `mp-exports/tmp/…`，完成后站内信 + 24h 签名 URL。
- `partition_maintainer` 按 `(id, created_at)` 分页，将过期整月写入 Snappy 压缩的 Parquet。列包括 `id`、`tenant_id`、`created_at`（UTC 微秒）和原行 JSON `record`。
- 每次尝试分片上传至私有的 `mp-exports/archive/audit/audit_log_pYYYYMM-<uuid>.parquet`。确认对象长度后，带租约的 PostgreSQL 事务锁住该月写入、复核行数、登记 `mp_platform.audit_partition_archive.archive_key` 并删除分区。失败保留原分区并增加 `mp_audit_archive_failures_total`。归档生命周期见 `ops/deployment.md` §7。
- `AuditPartitionArchiver` 通过 `AuditPartitionReader` 按页读出审计分区；单页最多 5000 行。注入的 adapter 必须完成 Parquet 编码与对象持久化后才返回成功。成功后 worker 在同一个 fenced 事务中写归档回执并 drop；失败时保留原分区。

```rust,ignore
TenantTx::run_outbox(&mut conn, tenant_id, |tx| {
    audit.write_in(tx, AuditEntry {
        surface: "console".into(),
        actor_kind: "user".into(),
        actor_id: actor_id.to_string(),
        action: "miniapp.publish".into(),
        resource_ref: format!("miniapp:{miniapp_id}"),
        created_at: now,
        details: AuditDetails::State {
            before: json!({"from": "approved"}),
            after: json!({"to": "published", "reason": "review passed"}),
        },
    })?;
    writer.write_search(tx, projection_intent)
})?;
```

### 14.5 异步任务 `async_job`

导出（`tenant.analytics.export`、`tenant.audit.export`、`admin.audit.export`）与 `privacy.delete_user` 使用持久任务表 `mp_platform.async_job`（`db/schema.md` §11）。通过 `TenantTx::run_outbox` 内的 `AsyncJobWriter::enqueue` 写入任务并返回 `job_id`，确保任务和业务数据原子提交。`async_job_runner` 持有 worker 租约，在 fenced 事务中把遗留 `running` 恢复为 `pending`，再以 `FOR UPDATE SKIP LOCKED` 认领有界批次；处理成功写入 `done` 与 `result_ref`，失败后回到 `pending`，第 3 次失败转为 `failed`。任务处理在数据库事务外执行，处理器应按 `job_id` 保证副作用幂等。接口返回 `{job_id}`，完成通知走站内信。表未加前，P1–P4 只实现同步小导出（≤ 10 万行）。

启用 IM 的服务在 `worker` 或 `all` 角色下注册 `im.device_ready` 消费器。该实例在相同租约内按任务类型限制领取与恢复范围。首次同步响应入队后，相应的任务才具备领取资格。 [IM 首次同步](mp-im.md)

```rust,ignore
TenantTx::run_outbox(&mut conn, tenant_id, |tx| {
    AsyncJobWriter.enqueue(tx, NewAsyncJob {
        kind: "tenant.analytics.export".into(),
        params,
        created_by: Some(user_id),
    })
})?; // 返回 job_id
```

### 14.6 审批 `approval`（`admin.approvals.*`，表 `mp_audit.approval`）

```rust
pub trait ApprovalExecutor: Send + Sync {
    fn action(&self) -> &'static str;                 // app.force_offline | tenant.suspend | tenant.tombstone | org.suspend_cross_tenant | signing_key.emergency_rotate | analytics.backend_switch
    fn allowed_approver_roles(&self) -> &'static [&'static str];
    fn execute(&self, conn: &mut PgConnection, approval: &Approval, approver: i64) -> Result<(), ErrorCode>;
}
```

1. 发起：高危动作的 handler 调 `ApprovalService::request(action, resource_ref, payload)` → `approval(state=pending, tenant_id = 目标租户或 system tenant, expires_at = now + 24h)`；notify `approval.requested`；接口返回 HTTP 202 + `SecondApprovalRequired`（3902，`details.approval_id`）。
2. `admin.approvals.approve`：同一事务内锁 approval 行；`state=pending` 且未过期；`approver ≠ requested_by`（DB `ck_two_person` 兜底，否则 `PermissionDenied`）；approver 角色 ∈ `allowed_approver_roles`（= 发起该动作所需角色或 `platform_admin`）；需 5 分钟内 MFA step-up；→ `approved` → 调 `execute`（以审批人身份、幂等）→ `executed, executed_at`。`execute` 失败 → 整个事务回滚，审批仍为 `pending`，返回该错误码。
3. `admin.approvals.reject` → `rejected`。`approval_expiry` 将到期的 `pending` 行置为 `expired`，并在同一事务写入每笔 `approval.expired` 审计。审批列表显示存储的状态。
4. 审计：申请、批准、拒绝、执行各一条（APPROVAL 类）。`mp_audit.approval` 行不随 `audit_log` 分区删除，永久保留（随租户删除）。
5. PlatformAdmin、PlatformSecurity 或 PlatformAuditor 可通过 `GET /api/v1/admin/approvals?page=1&page_size=20` 读取审批列表。提供 `X-Tenant-Id` 时使用中间件核验的租户选择，否则读取全平台审批。默认按 `created_at DESC, id DESC` 分页。每项包含 `approval_id`、`action`、`resource_ref`、`requested_by`、`state`、`reason`、`created_at`、`expires_at`、`executed_at`。理由仅投影执行载荷中的字符串字段，其他载荷内容保留在服务端。
6. `idempotency::tx::run_http` 将业务提交和原始 HTTP 状态及完整信封保存到同一事务。审批相关写入在处理器确认当前权限和资源范围后，才可读取或重放业务回执。待审批记录重放 HTTP 202、3902 和同一审批标识。
7. `POST /api/v1/admin/tenants/{tnt}:suspend` 与 `:unsuspend` 接收 `reason` 和可选的 `expected_revision`。申请包含近期 TOTP 证明，锁定并保存实际目标修订号及申请人最高适用角色。请求 ID 按目标租户和签名运营主体绑定，显式 `X-Tenant-Id` 须与路径一致。解封申请允许选择处于封禁状态的目标。待审批提交一并保存审计、合格审批人的通知及幂等回执，租户维持申请前的状态。
8. 裁决端点接受 `{}` 或带 `reason` 的 JSON。成功信封的 `data` 包含 `approval_id` 和 `state`，批准返回 `executed`，驳回返回 `rejected`。HTTP 409 的 3900 表示审批已过期或状态已变化，3901 提供当前目标修订。客户端可复用同一请求 ID 重试相同裁决，并继续通过审批列表读取状态。
9. 裁决按租户、审批的顺序加锁。封禁同时撤销控制台会话并登记 R7。控制台签发在租户事务中持共享锁并复核状态，使封禁涵盖并发签发的会话。审批提交后逐一清除目标租户的发布快照，并通过 Redis 通知其他进程清除本地条目。分发每次验证凭据时读取实时租户状态。

```http
POST /api/v1/admin/approvals/018f0000-0000-7000-8000-000000000001:approve
Authorization: Bearer <ops-access-token>
X-Request-Id: 018f0000-0000-7000-8000-000000000002
Content-Type: application/json

{"reason":"确认封禁范围和恢复条件"}
```

### 14.7 平台设置与系统（`admin.system.*`、`admin.i18n.messages.*`、`public.locales.get`、`public.announcements.list`）

- `platform_settings` 是 kv 表；允许的键白名单：`locales`、`min_sdk_version`、`default_plan_id`、`scope_catalog_revision`（只读，由 `admin.scopes.*` 维护）、`manifest_schema_version`、`categories`、`file_content_types`、`review_sla_hours`、`allow_review_relax`、`i18n_keys`、`i18n.messages`、`im_blocklist`、`announcements`、`kill.*`（`kill.dist.search`、`kill.webhook.delivery`、`kill.package.upload`、`kill.cdn`）。`admin.system.settings` 读写（`expected_revision`，审计 ADMIN 类）。
- 各实例每 `PLATFORM_SETTINGS_REFRESH_SECS`（30s）读一次 `SELECT key, revision`，revision 变化的键重载；写入时另发 Redis `PUBLISH mp:settings:inval`，Redis 可用时 ≤ 1s 生效。
- `admin.i18n.messages.*`：后端词条热更新存 `platform_settings['i18n.messages'] = {locale:{key:text}}`，只允许覆盖已存在于 `locales/*.toml` 的 key；重载同上。
- `public.locales.get` → `{supported = platform_settings.locales, default = 'zh-CN'}`；`public.announcements.list` 读 `platform_settings.announcements`（数组 ≤ 50 条 `{id, title_i18n, body_i18n, published_at, expires_at}`，只返回未过期），按 `published_at DESC` 分页，Redis 缓存 60s。
- 两个公开目录通过只允许 `locales` 和 `announcements` 的数据库函数读取设置。公告在读缓存后按当前时间过滤尚未发布和已过期的条目。HTTP 响应保持 `Cache-Control: no-store`。
- `admin.system.health`：本实例 `/ready` 结果 + `worker_lease` 全表（持有者、到期）+ 各 outbox 积压数；`admin.system.metrics`：本实例指标注册表中 `mp_outbox_*`、`mp_worker_*`、`mp_http_*` 的当前值快照（JSON）。

#### 控制台退役菜单

`POST /api/v1/menu/sync-admin-features` 使用当前功能种子。导航树与菜单策略同步按规范化路径跳过退役的 Feed、匹配、计费、助手、机器人、贴纸、频道和论坛菜单及其子树。菜单管理列表保留对已有记录的查看能力。比如退役路径 `/admin/feed/posts` 会隐藏，同级自定义路径 `/admin/feed-insights` 可以继续使用。

## 15. 模块归属表（catalog 方法与表的唯一属主）

规则：每个 catalog 方法 ID（§1–§8b）恰有一个属主文档；属主负责 handler、守卫、审计与测试，其他模块只通过属主的 service trait 调用。表的属主负责迁移与仓储；其他模块的写入经属主 service（outbox 表除外，见 §7）。

### 15.1 方法 ID → 属主

| 方法 ID（前缀或具体） | 属主 |
|---|---|
| `public.tenant_applications.create`、`public.tenant_branding.get` | `mp-saas.md` |
| `public.locales.get`、`public.announcements.list` | 本文 §14.7 |
| `auth.*`（login、register、verify_email、refresh、logout、mfa.*、password.*、user_info、menu） | `mp-identity.md` |
| `dev.orgs.*`、`dev.members.*`、`dev.invites.accept` | `mp-developer.md` |
| `dev.apps.create/list/get/update/delete`、`dev.apps.i18n.put`、`dev.apps.secret.rotate`、`dev.apps.capabilities.request` | `mp-miniapp.md` |
| `dev.versions.upload`、`dev.versions.upload_sessions.*`、`dev.versions.list/get/download` | `mp-miniapp.md` |
| `dev.versions.submit_review`、`dev.versions.withdraw`、`dev.reviews.get` | `mp-review.md` |
| `dev.apps.host_bindings.*`、`dev.releases.*`、`dev.apps.delist/relist` | `mp-release.md` |
| `dev.oauth_client.get/update`、`dev.oauth_client.secret.rotate`、`dev.authorizations.*` | `mp-auth.md` |
| `dev.oauth_client.webhook.test`、`dev.webhooks.deliveries.*` | `mp-notify.md` |
| `dev.analytics.query` | `mp-analytics.md` |
| `dev.files.*` | 本文 §14.1 |
| `dev.search` | `mp-search.md` |
| `dev.usage.get` | `mp-saas.md` |
| `tenant.dashboard.get` | `mp-analytics.md` |
| `tenant.host_apps.*`（含 `keys.*`）、`tenant.members.*` | `mp-identity.md` |
| `tenant.host_apps.push_credentials.*` | `mp-im.md`（ADR-0001） |
| `tenant.host_bindings.*` | `mp-release.md` |
| `tenant.developer_orgs.*` | `mp-developer.md` |
| `tenant.apps.list/get/suspend/unsuspend`、`tenant.apps.capabilities.decide` | `mp-miniapp.md` |
| `tenant.apps.force_offline/restore` | `mp-release.md` |
| `tenant.reviews.*`、`tenant.review_templates.*` | `mp-review.md` |
| `tenant.users.*`（含 `authorizations.*`） | `mp-auth.md` |
| `tenant.auth_policy.*`、`tenant.featured.*`、`tenant.settings.*`、`tenant.domains.*`、`tenant.i18n_overrides.*`、`tenant.usage.get` | `mp-saas.md` |
| `tenant.search` | `mp-search.md` |
| `tenant.analytics.*` | `mp-analytics.md` |
| `tenant.audit.*` | 本文 §14.4 |
| `admin.tenants.*`（含 `plan.set`）、`admin.tenant_applications.*`、`admin.plans.*`、`admin.domains.*` | `mp-saas.md` |
| `admin.reviews.*` | `mp-review.md` |
| `admin.apps.list/get/suspend` | `mp-miniapp.md` |
| `admin.apps.force_offline/restore` | `mp-release.md` |
| `admin.developer_orgs.*` | `mp-developer.md` |
| `admin.users.*`、`admin.policies.*`、`admin.roles.*`、`admin.menus.*` | `mp-identity.md` |
| `admin.scopes.*`、`admin.signing_keys.*` | `mp-auth.md` |
| `admin.search.indexes.*` | `mp-search.md` |
| `admin.analytics.*` | `mp-analytics.md` |
| `admin.i18n.messages.*`、`admin.system.*` | 本文 §14.7 |
| `admin.approvals.*` | 本文 §14.6 |
| `admin.audit.*` | 本文 §14.4 |
| `admin.notifications.templates.*` | `mp-notify.md` |
| `{dev,tenant,admin}.inbox.*` | `mp-notify.md` |
| `dist.manifest.get`、`dist.apps.list`、`dist.events.batch`、`dist.host_sessions.*`、`dist.auth.code2session`、`dist.device.register`、`dist.manifest_token.rotate`、`dist.launch.check` | `mp-dist.md` |
| `dist.search` | `mp-search.md`（`mp-dist` 只做路由转发） |
| `oauth.*`（除下行） | `mp-auth.md` |
| `oauth.im.credentials` | `mp-im.md` |
| `open.users.*`、`open.authorizations.list/revoke` | `mp-auth.md` |
| `open.authorizations.webhook_events`（事件目录） | `mp-notify.md` |
| `open.files.*`、`open.store.sync.*`、`open.stickers.packs.list` | 本文 §14.1–§14.3 |
| `open.im.messages.send`、`open.notify.send` | `mp-im.md` |

### 15.2 表 → 属主

| 表 | 属主 | 其他写入方（经属主 service） |
|---|---|---|
| `mp_platform.idempotency_key`、`worker_lease`、`platform_settings` | 本文（§8、§14.7、`mp-infra::idempotency`） | — |
| `tenants` | `mp-saas.md` | `mp-identity`（只读 `TenantContext`） |
| `users`、`auth_refresh_sessions`、`routers`、`casbin_rule` | `mp-identity.md` | `mp-saas`（建租户时写 Casbin 基线与菜单） |
| `files` | 本文 §14.1 | `mp-saas`（logo）、`mp-miniapp`（图标引用） |
| `mp_saas.*`（`tenant_plan`、`tenant_settings`、`tenant_domain`、`tenant_application`、`tenant_i18n_override`、`featured_slot`、`quota_usage`） | `mp-saas.md` | 各域经 `QuotaGuard` 写 `quota_usage` |
| `mp_identity.host_app`、`host_app_key`、`host_app_admin`、`push_credential` | `mp-identity.md` | `mp-im` 只读 `push_credential` |
| `mp_developer.*` | `mp-developer.md` | — |
| `mp_miniapp.miniapp`、`miniapp_i18n`、`package_artifact`、`miniapp_version`、`capability_request`、`alias_history`、`scan_rule`、`scan_report` | `mp-miniapp.md` | `mp-review`、`mp-release` 推进 `miniapp_version.state` / `listing`（同事务，锁序见各文档） |
| `mp_review.review`、`review_template` | `mp-review.md` | — |
| `mp_release.release`、`release_event`、`miniapp_host_binding`、`version_code_seq` | `mp-release.md` | — |
| `mp_dist.host_session`、`manifest_token`、`launch_ticket`、`sdk_event_inbox`、`login_code`（v1 不使用，保留） | `mp-dist.md` | — |
| `mp_auth.*`（`mp_user`、`openid_mapping`、`unionid_mapping`、`scope_catalog`、`oauth_client`、`consent`、`device_key`、`device_session`、`authorization_code`、`refresh_family`、`access_token`、`refresh_token`、`mfa_challenge`、`sign_in_throttle`、`signing_key`、`revocation_job`） | `mp-auth.md` | `mp-dist` 写 `device_key`、`mp_user(source=host)`；`mp-identity` 写 `mfa_challenge`、`sign_in_throttle`（控制台登录）；`mp-notify` 写 `oauth_client.webhook_*` 计数 |
| `mp_search.*` | `mp-search.md` | 各域写 `search_outbox` |
| `mp_analytics.*` | `mp-analytics.md` | 各域写 `analytics_outbox` |
| `mp_audit.audit_log`、`approval` | 本文 §14.4、§14.6 | 各域写 `audit_log` |
| `mp_notify.*`（`webhook_delivery`、`inbox_item`、`mail_template`、`mail_queue`） | `mp-notify.md` | 各域经 `NotifyOutbox` 入队 |
| `mp_file.file_quota_usage`、`upload_session` | 本文 §14.1 | `mp-miniapp` 用 `upload_session(purpose='package')` |
| `mp_im.*`、`ab_im.*`（feature `im`） | `mp-im.md` | — |
