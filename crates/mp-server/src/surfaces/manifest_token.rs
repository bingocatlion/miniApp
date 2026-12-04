//! Authentication for the catalog manifest method.

use std::{sync::Arc, time::Duration};

use actix_web::{HttpMessage, HttpRequest};
use chrono::{DateTime, Utc};
use futures_util::future::LocalBoxFuture;
use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use uuid::Uuid;

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    middleware::{
        rate_limit::{CredentialKind as RateLimitKind, RateLimitCredential},
        TenantContext,
    },
    repository::diesel_impl::manifest_token::{ManifestTokenRepository, ManifestTokenStatus},
    worker::Clock,
};

use super::credentials::{Credential, CredentialKind, CredentialVerifier};

#[cfg(feature = "redis-cache")]
use {
    crate::{
        monitoring::SystemMetrics,
        repository::diesel_impl::manifest_token::ManifestTokenBinding,
        services::credential_hint_cache::{CredentialHintCache, CredentialHintKind},
    },
    mp_infra::cache::CacheClient,
};

/// Verifies a distribution manifest token using PostgreSQL.
pub struct ManifestTokenVerifier {
    pool: DbPool,
    clock: Arc<dyn Clock>,
    usage: moka::sync::Cache<[u8; 32], ()>,
    #[cfg(feature = "redis-cache")]
    cache: Option<CredentialHintCache>,
}

/// Verified device attributes needed by the manifest handler.
pub struct ManifestDeviceContext {
    pub host_app_id: Uuid,
    pub device_key_id: Uuid,
    pub device_hash: [u8; 32],
    pub platform: Option<String>,
}

impl ManifestTokenVerifier {
    /// Construct the manifest verifier with the serving pool and request clock.
    pub fn new(pool: DbPool, clock: Arc<dyn Clock>) -> Self {
        Self {
            pool,
            clock,
            usage: moka::sync::Cache::builder()
                .max_capacity(100_000)
                .time_to_live(Duration::from_secs(60))
                .build(),
            #[cfg(feature = "redis-cache")]
            cache: None,
        }
    }

    /// Enables shared positive hints, with live confirmation on every hit.
    #[cfg(feature = "redis-cache")]
    pub fn with_redis(mut self, client: CacheClient, metrics: Arc<SystemMetrics>) -> Self {
        self.cache = Some(CredentialHintCache::new(
            CredentialHintKind::ManifestToken,
            client,
            metrics,
        ));
        self
    }
}

/// Accept exactly one unambiguous manifest credential and ignore unrelated query fields.
fn presented_digest(req: &HttpRequest) -> Option<[u8; 32]> {
    let mut tokens = url::form_urlencoded::parse(req.query_string().as_bytes())
        .filter(|(name, _)| name == "mt")
        .map(|(_, value)| value);
    let token = tokens.next()?;
    if tokens.next().is_some() {
        return None;
    }
    OpaqueToken::presented_hash(TokenPrefix::Manifest, &token)
}

/// Convert a rejected database status to its public contract error.
fn rejected(status: ManifestTokenStatus) -> JsonApiError {
    let reason = match status {
        ManifestTokenStatus::Missing => "invalid",
        ManifestTokenStatus::Expired => "expired",
        ManifestTokenStatus::Revoked => "revoked",
        ManifestTokenStatus::DeviceRevoked => "device_revoked",
        ManifestTokenStatus::HostMismatch => "host_mismatch",
        ManifestTokenStatus::HostSuspended => {
            return JsonApiError::new(ErrorCode::HostAppSuspended)
        }
        ManifestTokenStatus::Active(_) => return unavailable(),
    };
    JsonApiError::manifest_token_invalid(reason)
}

/// Report a dependency failure without returning database or credential details.
fn unavailable() -> JsonApiError {
    tracing::warn!("manifest token lookup unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}

/// Record best-effort usage without delaying the response or queueing per-request writes.
fn record_usage(
    usage: &moka::sync::Cache<[u8; 32], ()>,
    pool: DbPool,
    digest: [u8; 32],
    tenant_id: Uuid,
    now: DateTime<Utc>,
) {
    usage.get_with(digest, || {
        drop(tokio::task::spawn_blocking(move || {
            if let Some(mut conn) = pool.try_get() {
                if ManifestTokenRepository::mark_used(&mut conn, tenant_id, &digest, now).is_err() {
                    tracing::debug!(%tenant_id, "manifest token usage write unavailable");
                }
            }
        }));
    });
}

impl CredentialVerifier for ManifestTokenVerifier {
    /// Declare the catalog credential type for this verifier.
    fn kind(&self) -> CredentialKind {
        CredentialKind::ManifestToken
    }

    /// Verify the manifest token supplied by the request.
    fn verify(&self, req: &HttpRequest) -> LocalBoxFuture<'static, Result<Credential, ErrorCode>> {
        let detailed = self.verify_detailed(req);
        Box::pin(async move { detailed.await.map_err(|error| error.code) })
    }

    /// Authenticate the token and install only context derived from its persisted binding.
    fn verify_detailed(
        &self,
        req: &HttpRequest,
    ) -> LocalBoxFuture<'static, Result<Credential, JsonApiError>> {
        let req = req.clone();
        let digest = presented_digest(&req);
        let clock = self.clock.clone();
        let pool = self.pool.clone();
        let usage = self.usage.clone();
        #[cfg(feature = "redis-cache")]
        let cache = self.cache.clone();
        Box::pin(async move {
            let digest = digest.ok_or_else(|| JsonApiError::manifest_token_invalid("invalid"))?;
            #[cfg(feature = "redis-cache")]
            let observed = match &cache {
                Some(cache) => cache.read(&digest).await,
                None => None,
            };
            let now = clock.now();
            #[cfg(feature = "redis-cache")]
            let hint = observed
                .as_deref()
                .and_then(|value| serde_json::from_slice::<ManifestTokenBinding>(value).ok())
                .filter(|binding| binding.expires_at > now);
            let lookup_pool = pool.clone();
            let (context, _confirmed) = tokio::task::spawn_blocking(move || {
                let mut conn = lookup_pool.get().map_err(|_| unavailable())?;
                #[cfg(feature = "redis-cache")]
                if let Some(hint) = hint {
                    if let Some(context) =
                        ManifestTokenRepository::confirm_context(&mut conn, &digest, hint, now)
                            .map_err(|_| unavailable())?
                    {
                        return Ok((Ok(context), true));
                    }
                }
                ManifestTokenRepository::lookup_context(&mut conn, &digest, now)
                    .map(|context| (context, false))
                    .map_err(|_| unavailable())
            })
            .await
            .map_err(|_| unavailable())??;
            #[cfg(feature = "redis-cache")]
            if let Some(cache) = cache {
                cache.record_lookup(_confirmed);
                if !_confirmed {
                    if let Some(observed) = observed {
                        cache.forget_observed(&digest, &observed).await;
                    }
                    if let Ok(context) = &context {
                        if context.tenant_state == "active" {
                            cache
                                .remember(
                                    &digest,
                                    &context.binding,
                                    context.binding.expires_at,
                                    clock.now(),
                                )
                                .await;
                        }
                    }
                }
            }
            let context = context.map_err(rejected)?;

            let binding = context.binding;
            let mut extensions = req.extensions_mut();
            extensions.insert(TenantContext {
                tenant_id: binding.tenant_id,
                tenant_domain: context.tenant_domain,
                tenant_status: context.tenant_state,
                is_system_admin: false,
            });
            extensions.insert(ManifestDeviceContext {
                host_app_id: binding.host_app_id,
                device_key_id: binding.device_key_id,
                device_hash: context.device_hash,
                platform: context.platform,
            });
            extensions.insert(RateLimitCredential {
                kind: RateLimitKind::ManifestToken,
                identifier: hex::encode(digest),
            });
            drop(extensions);
            record_usage(&usage, pool, digest, binding.tenant_id, now);
            Ok(Credential {
                kind: CredentialKind::ManifestToken,
                tenant_id: Some(binding.tenant_id),
                subject: binding.device_key_id.to_string(),
                scopes: Default::default(),
            })
        })
    }
}
