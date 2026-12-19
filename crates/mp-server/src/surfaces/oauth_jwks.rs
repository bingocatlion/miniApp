//! Public verification keys for an OAuth issuer.

use std::sync::Arc;

use actix_web::{web, HttpRequest};
use mp_contract::{
    server::{mount_scoped, Handle, RawJson},
    OauthJwks, OauthJwksRequest, OauthJwksResponse,
};
use serde_json::json;

use super::issuer_host::request_host;
use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    repository::{
        diesel_impl::oauth_jwks::{self, IssuerKeys},
        RepositoryError,
    },
    worker::Clock,
};

/// Database, issuer DNS configuration and current time for the well-known JWKS method.
pub struct JwksRuntime {
    pool: DbPool,
    clock: Arc<dyn Clock>,
    platform_base_domain: Option<String>,
}

impl JwksRuntime {
    /// Configures the PostgreSQL source and default issuer DNS suffix.
    pub fn new(pool: DbPool, clock: Arc<dyn Clock>, platform_base_domain: Option<String>) -> Self {
        Self {
            pool,
            clock,
            platform_base_domain,
        }
    }

    /// Exposes the configured issuer authority to the account token route.
    #[cfg(feature = "miniapp-sdk-oauth")]
    pub(super) fn authority(&self) -> (&DbPool, &dyn Clock, Option<&str>) {
        (
            &self.pool,
            self.clock.as_ref(),
            self.platform_base_domain.as_deref(),
        )
    }
}

/// Mounts the catalog's anonymous JWKS endpoint.
pub(super) fn mount(cfg: &mut web::ServiceConfig, scope_prefix: &str) {
    mount_scoped::<OauthJwks, _, _>(cfg, scope_prefix, ReadKeys, RawJson);
}

#[derive(Clone, Copy)]
struct ReadKeys;

impl Handle<OauthJwks> for ReadKeys {
    type Error = JsonApiError;

    /// Resolves the requested issuer and returns its public verification material.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        _body: OauthJwksRequest,
    ) -> Result<OauthJwksResponse, Self::Error> {
        let host =
            request_host(&request).ok_or_else(|| JsonApiError::new(ErrorCode::ResourceNotFound))?;
        let runtime = request
            .app_data::<web::Data<JwksRuntime>>()
            .cloned()
            .ok_or_else(|| unavailable("runtime"))?;
        let keys = web::block(move || {
            let mut connection = runtime.pool.get()?;
            oauth_jwks::load(
                &mut connection,
                &host,
                runtime.platform_base_domain.as_deref(),
                runtime.clock.now(),
            )
        })
        .await
        .map_err(|_| unavailable("blocking task"))?
        .map_err(|_: RepositoryError| unavailable("key lookup"))?;
        match keys {
            IssuerKeys::Active(keys) => Ok(json!({ "keys": keys })),
            IssuerKeys::Unknown => Err(JsonApiError::new(ErrorCode::ResourceNotFound)),
            IssuerKeys::Suspended => Err(JsonApiError::new(ErrorCode::TenantSuspended)),
            IssuerKeys::Inactive => Err(JsonApiError::new(ErrorCode::TenantInactive)),
        }
    }
}

/// Returns a retryable response while logging only the failed operation.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "issuer public key lookup unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
