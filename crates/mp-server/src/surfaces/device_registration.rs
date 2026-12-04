//! Host-signed registration of SDK device keys.

use std::{num::NonZeroU16, sync::Arc};

use actix_web::{
    http::header::CACHE_CONTROL,
    middleware::{from_fn, DefaultHeaders},
    web, HttpMessage, HttpRequest,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::SecondsFormat;
use ed25519_dalek::VerifyingKey;
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    DistDeviceRegister, DistDeviceRegisterRequest, DistDeviceRegisterResponse,
};
use mp_kernel::{identity_derivation::device_hash, ids::PublicIdKind};
use serde_json::json;
use uuid::Uuid;

use crate::{
    config::DistConfig,
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    middleware::TenantContext,
    repository::{
        diesel_impl::device_key::{DeviceKeyRepository, DeviceRegistration, DeviceScope},
        RepositoryError,
    },
    services::tenant_key::TenantKeyService,
    worker::Clock,
};

use super::{
    host_signature::{verify_configured, HostContext},
    Envelope,
};

#[cfg(feature = "redis-cache")]
use {
    crate::{
        monitoring::SystemMetrics,
        services::credential_hint_cache::{CredentialHintCache, CredentialHintKind},
    },
    mp_infra::cache::CacheClient,
};

/// Runtime dependencies for a device registration request.
pub struct DeviceRegistrationRuntime {
    pub(crate) pool: DbPool,
    tenant_keys: TenantKeyService,
    pub(crate) clock: Arc<dyn Clock>,
    manifest_token_ttl_days: NonZeroU16,
    #[cfg(feature = "redis-cache")]
    credential_caches: Option<(CredentialHintCache, CredentialHintCache)>,
}

impl DeviceRegistrationRuntime {
    /// Uses the platform database and the tenant's stable derivation key.
    pub fn new(pool: DbPool, tenant_keys: TenantKeyService, clock: Arc<dyn Clock>) -> Self {
        Self {
            pool,
            tenant_keys,
            clock,
            manifest_token_ttl_days: DistConfig::MANIFEST_TOKEN_TTL_DAYS,
            #[cfg(feature = "redis-cache")]
            credential_caches: None,
        }
    }

    /// Enables post-commit invalidation of the previous device key's credential hints.
    #[cfg(feature = "redis-cache")]
    pub fn with_redis(mut self, client: CacheClient, metrics: Arc<SystemMetrics>) -> Self {
        self.credential_caches = Some((
            CredentialHintCache::new(
                CredentialHintKind::ManifestToken,
                client.clone(),
                metrics.clone(),
            ),
            CredentialHintCache::new(CredentialHintKind::DeviceSession, client, metrics),
        ));
        self
    }

    /// Selects the deployed lifetime for the device's initial manifest token.
    pub fn with_manifest_token_ttl_days(mut self, days: NonZeroU16) -> Self {
        self.manifest_token_ttl_days = days;
        self
    }

    /// Derives the same tenant-scoped device digest for all signed distribution requests.
    pub(crate) async fn device_digest(
        &self,
        tenant: Uuid,
        device: &str,
    ) -> Result<[u8; 32], JsonApiError> {
        let key = self
            .tenant_keys
            .get_or_init(tenant)
            .await
            .map_err(|_| unavailable("tenant key"))?;
        Ok(device_hash(key.expose(), device))
    }
}

/// Mounts the registration method with raw-body signature verification.
pub fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<DistDeviceRegister, _, _, _>(
        cfg,
        prefix,
        RegisterDevice,
        Envelope,
        |resource| {
            resource
                .wrap(from_fn(verify_configured))
                .wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store")))
        },
    );
}

#[derive(Clone, Copy)]
struct RegisterDevice;

impl Handle<DistDeviceRegister> for RegisterDevice {
    type Error = JsonApiError;

    /// Allocates the device ID and its first manifest credential under verified host identity.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: DistDeviceRegisterRequest,
    ) -> Result<DistDeviceRegisterResponse, Self::Error> {
        let scope = verified_device_scope(&request)?;
        let public_key = validate_device(&body)?;
        let runtime = request
            .app_data::<web::Data<DeviceRegistrationRuntime>>()
            .ok_or_else(|| unavailable("runtime"))?;
        let digest = runtime.device_digest(scope.tenant_id, &body.device).await?;
        let pool = runtime.pool.clone();
        let now = runtime.clock.now();
        let ttl_days = runtime.manifest_token_ttl_days;
        let (result, _revoked_credentials) = web::block(move || {
            let mut connection = pool.get()?;
            DeviceKeyRepository::register_and_issue_with_ttl(
                &mut connection,
                scope,
                DeviceRegistration {
                    device_hash: &digest,
                    public_key: &public_key,
                    platform: &body.platform,
                    sdk_version: &body.sdk,
                },
                now,
                ttl_days,
            )
        })
        .await
        .map_err(|_| unavailable("database task"))?
        .map_err(|error| match error {
            RepositoryError::NotFound(_) => JsonApiError::new(ErrorCode::HostKeyInvalid)
                .with_details(json!({"reason": "device_unknown"})),
            _ => unavailable("database"),
        })?;
        #[cfg(feature = "redis-cache")]
        if let Some((manifest_cache, session_cache)) = &runtime.credential_caches {
            tokio::join!(
                manifest_cache.evict(&_revoked_credentials.manifests),
                session_cache.evict(&_revoked_credentials.device_sessions),
            );
        }
        Ok(DistDeviceRegisterResponse {
            device_key_ref: PublicIdKind::DeviceKey.encode(result.device_key_id.as_u128()),
            manifest_token: result.manifest.token.expose().to_owned(),
            manifest_token_expires_at: result
                .manifest
                .expires_at
                .to_rfc3339_opts(SecondsFormat::Millis, true),
        })
    }
}

/// Retrieves device authority installed by host signature verification.
pub(super) fn verified_device_scope(request: &HttpRequest) -> Result<DeviceScope, JsonApiError> {
    let extensions = request.extensions();
    let host = extensions
        .get::<HostContext>()
        .ok_or_else(|| JsonApiError::new(ErrorCode::HostKeyInvalid))?;
    let tenant = extensions
        .get::<TenantContext>()
        .ok_or_else(|| JsonApiError::new(ErrorCode::HostKeyInvalid))?;
    Ok(DeviceScope {
        tenant_id: tenant.tenant_id,
        host_app_id: host.host_app_id,
    })
}

/// Parses a canonical Ed25519 public key and checks the supported platform names.
fn validate_device(body: &DistDeviceRegisterRequest) -> Result<[u8; 32], JsonApiError> {
    if !matches!(
        body.platform.as_str(),
        "android" | "ios" | "harmony" | "web"
    ) {
        return Err(JsonApiError::invalid_fields(&[("platform", "unsupported")]));
    }
    let invalid_key = || JsonApiError::invalid_fields(&[("public_key", "invalid")]);
    let mut public_key = [0_u8; 32];
    let size = URL_SAFE_NO_PAD
        .decode_slice(&body.public_key, &mut public_key)
        .map_err(|_| invalid_key())?;
    if size != public_key.len() {
        return Err(invalid_key());
    }
    let parsed = VerifyingKey::from_bytes(&public_key).map_err(|_| invalid_key())?;
    if parsed.is_weak() {
        return Err(invalid_key());
    }
    Ok(public_key)
}

/// Reports a dependency failure with only the failed stage in logs.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "device registration dependency unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
