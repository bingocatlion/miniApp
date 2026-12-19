# mp-server 接入指南

本文供 f3、f4、f5 与 MVP1 接入服务骨架。接口契约以 [catalog](../detailed-design/api/catalog.md) 为准，服务装配见 [mp-server 设计](../detailed-design/services/mp-server.md)。

首次接入演示宿主时，参见 [示例小程序播种与宿主接入](sample-app-host-guide.md) 准备发布和凭据，并验证设备登记、启动和清单下载。

开发者与租户的全局搜索接入见 [D2.2 / T2.4 控制台搜索指南](console-search-integration.md)。

## 挂载 catalog 方法

在 `surfaces::mount_all` 对应的面调用 `mount_method`，把 `scope_prefix` 原样传入。生成的 trait 提供 HTTP 方法、路径、方法 ID 和输入输出类型。需要鉴权、权限或幂等的路由按该面契约组合现有装饰器。以下以公开语言列表为例。

```rust
use actix_web::{web, HttpRequest};
use mp_contract::{server::Handle, MethodSpec, PublicLocalesGet, PublicLocalesGetResponse};
use mp_server::{errors::JsonApiError, surfaces};

#[derive(Clone)]
struct Locales;

impl Handle<PublicLocalesGet> for Locales {
    type Error = JsonApiError;

    async fn handle(
        &self,
        _: HttpRequest,
        _: Vec<String>,
        _: <PublicLocalesGet as MethodSpec>::Req,
    ) -> Result<PublicLocalesGetResponse, Self::Error> {
        Ok(PublicLocalesGetResponse {
            default: "zh-CN".into(),
            supported: vec!["zh-CN".into(), "en-US".into(), "ja-JP".into()],
        })
    }
}

/// 在 Public scope 的装配分支调用。
fn mount(cfg: &mut web::ServiceConfig, scope_prefix: &str) {
    surfaces::mount_method::<PublicLocalesGet, _>(cfg, scope_prefix, Locales);
}
```

运行 `mp-server routes --json` 核对已注册 ID。控制台权限对象使用方法 ID。错误走 `JsonApiError`，日志、指标与响应共享业务码。

## 写租户事务和 outbox

租户来自认证中间件。仓储查询显式绑定 `tenant_id`，并使用已有的 `assert_tenant_predicate!` 与 `tenant_rls_shared_cases!` 核对谓词和 RLS。对数据库的同步操作放入阻塞任务。

```rust
# #[cfg(feature = "diesel-backend")]
# fn example() {
use diesel::{pg::PgConnection, sql_query, sql_types::{BigInt, Uuid as SqlUuid}, RunQueryDsl};
use mp_server::repository::{diesel_impl::TenantTx, RepositoryError};
use uuid::Uuid;

fn touch_user(conn: &mut PgConnection, tenant_id: Uuid, user_id: i64) -> Result<usize, RepositoryError> {
    TenantTx::run(conn, tenant_id, |tx| {
        Ok(sql_query("UPDATE users SET updated_at = now() WHERE tenant_id = $1 AND id = $2")
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<BigInt, _>(user_id)
            .execute(tx)?)
    })
}
# }
```

需要投递事件的业务使用 `TenantTx::run_outbox`。服务内的域仓储可用 `tx.connection()` 在同一事务写业务表，然后用 `OutboxWriter` 记录投递意图。业务写失败时事务会同时回滚 outbox。消费者只在投递成功后标记完成，并按事件标识处理重放。

```rust
# #[cfg(feature = "diesel-backend")]
# fn example() {
use diesel::pg::PgConnection;
use mp_server::{
    outbox::{NewSearchOutbox, OutboxWriter, PostgresOutboxWriter},
    repository::{diesel_impl::TenantTx, RepositoryError},
};
use uuid::Uuid;

fn publish_search_projection(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    intent: NewSearchOutbox,
) -> Result<(), RepositoryError> {
    TenantTx::run_outbox(conn, tenant_id, |tx| {
        PostgresOutboxWriter.write_search(tx, intent)
    })
}
# }
```

## 注册 worker

为 worker 分配固定名称，并在 `roles::BACKGROUND_WORKERS` 声明允许启动的角色。将实现加入启动时的 worker 列表。每轮限制处理行数，在 `WorkerCtx::tx_blocking` 里写入，以便提交前检查租约栅栏。退出时取消共享令牌，并等待任务释放租约。

```rust
# #[cfg(feature = "diesel-backend")]
# fn example() {
use mp_server::{db::DbPool, roles::RoleSet, ttl_cleaner::IdempotencyKeyCleaner, worker};
use std::sync::Arc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

fn start_workers(
    roles: &RoleSet,
    pool: DbPool,
    shutdown: CancellationToken,
) -> Vec<JoinHandle<()>> {
    let available: Vec<Arc<dyn worker::Worker>> = vec![Arc::new(IdempotencyKeyCleaner)];
    worker::start_for_roles(roles, &available, pool, shutdown)
}
# }
```

## 选择限流维度

公开面与授权中心的未认证流量用 IP。控制台在身份解析、租户状态检查之后按套餐用租户配额。宿主签名、清单令牌、设备和客户端用已验证的凭据标识。凭据规则表提供窗口和默认配额。

```rust
use mp_server::middleware::{
    rate_limit::{credential_rate_limit_policy, CredentialRateLimitRule},
    HttpRateLimitConfig, HttpRateLimiter,
};

let policy = credential_rate_limit_policy(CredentialRateLimitRule::ManifestToken);
let limiter = HttpRateLimiter::from_env(HttpRateLimitConfig {
    max_requests: policy.max_requests,
    window: policy.window,
})
.with_key_strategy(policy.key_strategy);
# let _ = limiter;
```

运行 `cargo test --doc -p mp-server` 编译以上示例。HTTP 回归应覆盖 429、1005、`RateLimit-*`、`Retry-After`，并检查多个租户或凭据的配额彼此独立。
