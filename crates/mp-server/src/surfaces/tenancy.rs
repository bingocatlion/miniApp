//! Request-layer tenant isolation (`tenant-isolation` spec「请求层租户来自身份」「租户状态拦截」, f2 task 7.1).
//!
//! - [`status_refusal`]: `tenants.state` → refusal code per surface (`pending` 1303, `suspended` 1301 or 3301 on
//!   dist, `tombstoned` 1300).
//! - [`PgTenantDirectory`]: reads `public.tenants (state, default_locale)`.
//! - [`CachedTenantDirectory`]: 30 s in-process cache in front of any directory; `invalidate` is called by tenant
//!   writers (and by the Redis invalidation broadcast once tenant writes exist, f3).
//! - [`DistTenant`]: dist handler decorator checking the tenant derived from the host credential.

use crate::errors::{ErrorCode, JsonApiError};
use crate::surfaces::console::{TenantDirectory, TenantInfo};
use crate::surfaces::credentials::Credential;
use actix_web::{HttpMessage, HttpRequest};
use futures_util::future::LocalBoxFuture;
use mp_contract::server::Handle;
use mp_contract::MethodSpec;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// TTL of [`CachedTenantDirectory`] (f2 design: 30 s in-process cache).
pub const TENANT_CACHE_TTL: Duration = Duration::from_secs(30);

/// Which surface family asks: dist reports a suspended tenant as delisted (3301).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TenantCheckSurface {
    Console,
    Dist,
}

/// Refusal code for a tenant `state`, `None` when the tenant may be served.
pub fn status_refusal(state: &str, surface: TenantCheckSurface) -> Option<ErrorCode> {
    match (state, surface) {
        ("active", _) => None,
        ("pending", _) => Some(ErrorCode::TenantInactive),
        ("suspended", TenantCheckSurface::Console) => Some(ErrorCode::TenantSuspended),
        ("suspended", TenantCheckSurface::Dist) => Some(ErrorCode::MiniAppDelisted),
        ("tombstoned", _) => Some(ErrorCode::TenantNotFound),
        _ => Some(ErrorCode::TenantAccessDenied),
    }
}

/// Tenant directory on `public.tenants`.
#[cfg(feature = "diesel-backend")]
#[derive(Clone)]
pub struct PgTenantDirectory {
    pool: crate::db::DbPool,
}

#[cfg(feature = "diesel-backend")]
impl PgTenantDirectory {
    pub fn new(pool: crate::db::DbPool) -> Self {
        Self { pool }
    }
}

#[cfg(feature = "diesel-backend")]
impl TenantDirectory for PgTenantDirectory {
    fn lookup(&self, tenant_id: Uuid) -> LocalBoxFuture<'static, Result<TenantInfo, ErrorCode>> {
        let pool = self.pool.clone();
        Box::pin(async move {
            let row = tokio::task::spawn_blocking(move || {
                use diesel::prelude::*;
                use diesel::sql_types::{Integer, Text, Uuid as SqlUuid};
                #[derive(diesel::QueryableByName)]
                struct TenantRateRow {
                    #[diesel(sql_type = Text)]
                    state: String,
                    #[diesel(sql_type = Text)]
                    default_locale: String,
                    #[diesel(sql_type = Integer)]
                    rate_limit_rpm: i32,
                }
                let mut conn = pool.get().map_err(|e| e.to_string())?;
                crate::repository::diesel_impl::TenantTx::run(&mut conn, tenant_id, |conn| {
                    Ok(diesel::sql_query(
                        "SELECT state, default_locale, mp_platform.tenant_rate_limit_rpm(id) AS rate_limit_rpm \
                         FROM public.tenants WHERE id = $1",
                    )
                    .bind::<SqlUuid, _>(tenant_id)
                    .get_result::<TenantRateRow>(conn)
                    .optional()?)
                })
                .map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);
            match row {
                Ok(Some(row)) => Ok(TenantInfo {
                    tenant_id,
                    status: row.state,
                    default_locale: Some(row.default_locale),
                    rate_limit_rpm: row.rate_limit_rpm.max(1) as u32,
                }),
                Ok(None) => Err(ErrorCode::TenantNotFound),
                Err(e) => {
                    tracing::error!(%tenant_id, error = %e, "tenant lookup failed");
                    Err(ErrorCode::ServiceUnavailable)
                }
            }
        })
    }
}

/// 30 s cache in front of a [`TenantDirectory`]; only successful lookups and `TenantNotFound` are cached.
#[derive(Clone)]
pub struct CachedTenantDirectory {
    inner: Arc<dyn TenantDirectory>,
    cache: moka::sync::Cache<Uuid, Result<TenantInfo, ErrorCode>>,
}

impl CachedTenantDirectory {
    pub fn new(inner: Arc<dyn TenantDirectory>, ttl: Duration) -> Self {
        Self {
            inner,
            cache: moka::sync::Cache::builder()
                .time_to_live(ttl)
                .max_capacity(100_000)
                .build(),
        }
    }

    /// Drops the cached entry after a tenant write (state, locale, plan).
    pub fn invalidate(&self, tenant_id: Uuid) {
        self.cache.invalidate(&tenant_id);
    }
}

impl TenantDirectory for CachedTenantDirectory {
    fn lookup(&self, tenant_id: Uuid) -> LocalBoxFuture<'static, Result<TenantInfo, ErrorCode>> {
        if let Some(hit) = self.cache.get(&tenant_id) {
            return Box::pin(std::future::ready(hit));
        }
        let fut = self.inner.lookup(tenant_id);
        let cache = self.cache.clone();
        Box::pin(async move {
            let result = fut.await;
            if matches!(result, Ok(_) | Err(ErrorCode::TenantNotFound)) {
                cache.insert(tenant_id, result.clone());
            }
            result
        })
    }
}

/// Dist handler decorator: the tenant behind the verified host credential must be servable (3301 / 1303 /
/// 1300). Wrap it inside [`crate::surfaces::credentials::WithCredential`] so the credential exists.
#[derive(Clone)]
pub struct DistTenant<H> {
    inner: H,
    tenants: Arc<dyn TenantDirectory>,
}

impl<H> DistTenant<H> {
    pub fn new(inner: H, tenants: Arc<dyn TenantDirectory>) -> Self {
        Self { inner, tenants }
    }
}

impl<M, H> Handle<M> for DistTenant<H>
where
    M: MethodSpec + 'static,
    H: Handle<M, Error = JsonApiError>,
{
    type Error = JsonApiError;

    async fn handle(
        &self,
        req: HttpRequest,
        path: Vec<String>,
        body: M::Req,
    ) -> Result<M::Resp, JsonApiError> {
        let tenant_id = req
            .extensions()
            .get::<Credential>()
            .and_then(|c| c.tenant_id)
            .ok_or_else(|| JsonApiError::new(ErrorCode::HostKeyInvalid))?;
        let info = self
            .tenants
            .lookup(tenant_id)
            .await
            .map_err(JsonApiError::new)?;
        if let Some(code) = status_refusal(&info.status, TenantCheckSurface::Dist) {
            tracing::debug!(%tenant_id, state = %info.status, method = M::ID, "dist tenant refused");
            return Err(JsonApiError::new(code));
        }
        self.inner.handle(req, path, body).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn refusal_codes_per_state_and_surface() {
        use TenantCheckSurface::*;
        assert_eq!(status_refusal("active", Console), None);
        assert_eq!(
            status_refusal("pending", Console),
            Some(ErrorCode::TenantInactive)
        );
        assert_eq!(
            status_refusal("suspended", Console),
            Some(ErrorCode::TenantSuspended)
        );
        assert_eq!(
            status_refusal("suspended", Dist),
            Some(ErrorCode::MiniAppDelisted)
        );
        assert_eq!(
            status_refusal("tombstoned", Dist),
            Some(ErrorCode::TenantNotFound)
        );
        assert_eq!(
            status_refusal("weird", Console),
            Some(ErrorCode::TenantAccessDenied)
        );
    }

    struct Counting(AtomicUsize);
    impl TenantDirectory for Counting {
        fn lookup(
            &self,
            tenant_id: Uuid,
        ) -> LocalBoxFuture<'static, Result<TenantInfo, ErrorCode>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(std::future::ready(Ok(TenantInfo {
                tenant_id,
                status: "active".into(),
                default_locale: None,
                rate_limit_rpm: 600,
            })))
        }
    }

    #[actix_web::test]
    async fn cache_serves_repeat_lookups_until_invalidated() {
        let inner = Arc::new(Counting(AtomicUsize::new(0)));
        let cached = CachedTenantDirectory::new(inner.clone(), TENANT_CACHE_TTL);
        let t = Uuid::from_u128(1);
        cached.lookup(t).await.unwrap();
        cached.lookup(t).await.unwrap();
        assert_eq!(inner.0.load(Ordering::SeqCst), 1);
        cached.invalidate(t);
        cached.lookup(t).await.unwrap();
        assert_eq!(inner.0.load(Ordering::SeqCst), 2);
    }
}
