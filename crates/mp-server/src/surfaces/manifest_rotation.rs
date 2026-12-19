//! Host and device authenticated manifest token rotation.

use std::{num::NonZeroU16, sync::Arc};

use actix_web::{
    http::header::CACHE_CONTROL,
    middleware::{from_fn, DefaultHeaders},
    web, HttpRequest,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::SecondsFormat;
use ed25519_dalek::{Signature, VerifyingKey};
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    DistManifestTokenRotate, DistManifestTokenRotateRequest, DistManifestTokenRotateResponse,
};
use mp_kernel::{ids::PublicIdKind, manifest_rotation::signing_input};
use serde_json::json;
use uuid::Uuid;

use crate::{
    config::DistConfig,
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    repository::diesel_impl::manifest_token::{ManifestRotationError, ManifestTokenRepository},
    worker::Clock,
};

use super::{
    device_registration::verified_device_scope, host_signature::verify_configured, Envelope,
};

#[cfg(feature = "redis-cache")]
use {
    crate::{
        monitoring::SystemMetrics,
        services::credential_hint_cache::{CredentialHintCache, CredentialHintKind},
    },
    mp_infra::cache::CacheClient,
};

const PROOF_WINDOW_SECONDS: u64 = 300;

/// Database and clock for the distribution write.
pub struct ManifestRotationRuntime {
    pool: DbPool,
    clock: Arc<dyn Clock>,
    ttl_days: NonZeroU16,
    overlap_days: u16,
    #[cfg(feature = "redis-cache")]
    cache: Option<CredentialHintCache>,
}

impl ManifestRotationRuntime {
    /// Connect the route to the serving pool and request clock.
    pub fn new(pool: DbPool, clock: Arc<dyn Clock>) -> Self {
        Self {
            pool,
            clock,
            ttl_days: DistConfig::MANIFEST_TOKEN_TTL_DAYS,
            overlap_days: DistConfig::MANIFEST_TOKEN_OVERLAP_DAYS,
            #[cfg(feature = "redis-cache")]
            cache: None,
        }
    }

    /// Selects the deployed lifetime of fresh and overlapping tokens.
    pub fn with_lifetimes(mut self, ttl_days: NonZeroU16, overlap_days: u16) -> Self {
        self.ttl_days = ttl_days;
        self.overlap_days = overlap_days;
        self
    }

    /// Shares post-commit invalidations with the distributed manifest reader.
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

/// Mount the catalog method behind raw-body host verification.
pub fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<DistManifestTokenRotate, _, _, _>(
        cfg,
        prefix,
        RotateManifest,
        Envelope,
        |resource| {
            resource
                .wrap(from_fn(verify_configured))
                .wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store")))
        },
    );
}

#[derive(Clone, Copy)]
struct RotateManifest;

impl Handle<DistManifestTokenRotate> for RotateManifest {
    type Error = JsonApiError;

    /// Authorize the current Ed25519 key before issuing or retiring credentials.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: DistManifestTokenRotateRequest,
    ) -> Result<DistManifestTokenRotateResponse, Self::Error> {
        let scope = verified_device_scope(&request)?;
        let device = PublicIdKind::DeviceKey
            .decode(&body.device_key_ref)
            .map(Uuid::from_u128)
            .ok_or_else(unknown_device)?;
        let runtime = request
            .app_data::<web::Data<ManifestRotationRuntime>>()
            .ok_or_else(|| unavailable("runtime"))?;
        let now = runtime.clock.now();
        let timestamp = unique_header(&request, "x-device-ts")
            .and_then(|text| {
                let timestamp = text.parse::<i64>().ok()?;
                (timestamp.to_string() == text).then_some(timestamp)
            })
            .ok_or_else(invalid_proof)?;
        if timestamp.abs_diff(now.timestamp()) > PROOF_WINDOW_SECONDS {
            return Err(invalid_proof());
        }
        let mut bytes = [0; 64];
        let written = unique_header(&request, "x-device-sign")
            .and_then(|value| URL_SAFE_NO_PAD.decode_slice(value, &mut bytes).ok());
        if written != Some(bytes.len()) {
            return Err(invalid_proof());
        }
        let signature = Signature::from_bytes(&bytes);
        let proof = signing_input(&body.device_key_ref, timestamp);
        let pool = runtime.pool.clone();
        let ttl_days = runtime.ttl_days;
        let overlap_days = runtime.overlap_days;
        let rotation = web::block(move || {
            let mut conn = pool.get().map_err(|_| unavailable("pool"))?;
            ManifestTokenRepository::rotate_verified(
                &mut conn,
                scope,
                device,
                now,
                ttl_days,
                overlap_days,
                |key| {
                    VerifyingKey::from_bytes(key)
                        .is_ok_and(|key| key.verify_strict(proof.as_bytes(), &signature).is_ok())
                },
            )
            .map_err(|error| match error {
                ManifestRotationError::UnknownDevice => unknown_device(),
                ManifestRotationError::InvalidProof => invalid_proof(),
                ManifestRotationError::Repository(_) => unavailable("storage"),
            })
        })
        .await
        .map_err(|_| unavailable("database task"))??;
        #[cfg(feature = "redis-cache")]
        if let Some(cache) = &runtime.cache {
            cache.evict(&rotation.previous_digests).await;
        }
        let token = rotation.issued;
        tracing::debug!(tenant_id = %scope.tenant_id, device_key_id = %device, "rotated manifest credential");
        Ok(DistManifestTokenRotateResponse {
            expires_at: token
                .expires_at
                .to_rfc3339_opts(SecondsFormat::Millis, true),
            manifest_token: token.token.expose().to_owned(),
        })
    }
}

/// Read one proof header, rejecting ambiguous duplicates.
fn unique_header<'a>(request: &'a HttpRequest, name: &'static str) -> Option<&'a str> {
    let mut values = request.headers().get_all(name);
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

/// Treat malformed and unauthorized device references uniformly.
fn unknown_device() -> JsonApiError {
    JsonApiError::new(ErrorCode::HostKeyInvalid).with_details(json!({"reason": "device_unknown"}))
}

/// Reject invalid proof without disclosing submitted headers.
fn invalid_proof() -> JsonApiError {
    JsonApiError::new(ErrorCode::SignatureInvalid)
}

/// Report the failed infrastructure stage.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "manifest rotation unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
