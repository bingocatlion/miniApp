//! Authentication for routes addressed by host-signed HTTP requests.

use std::{
    future::{ready, Ready},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use actix_web::{
    body::{EitherBody, MessageBody},
    dev::{Service, ServiceRequest, ServiceResponse, Transform},
    middleware::Next,
    web::{Bytes, BytesMut, Data},
    Error, HttpMessage, HttpRequest, ResponseError,
};
use chrono::{DateTime, TimeDelta, Utc};
use futures_util::{future::LocalBoxFuture, StreamExt};
use moka::future::Cache;
use mp_observability::types::Secret;
use serde_json::json;
use uuid::Uuid;
use zeroize::Zeroizing;

#[cfg(feature = "redis-cache")]
use mp_infra::cache::{
    CacheClient, CacheOperationError, CachePolicyError, CacheSubscription, CacheTtl,
};

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    middleware::{tenant::tenant_status, TenantContext},
    monitoring::SystemMetrics,
    repository::{
        diesel_impl::host_app::{
            mark_host_signing_key_used, DieselHostAppRepository, HostSigningAuthority,
        },
        HostAppRepository, HostSigningKey,
    },
    security::{
        host_signature::{decode_query_component, verify, HostSignatureRequest},
        kms::KmsEnvelope,
    },
    worker::Clock,
};

#[cfg(feature = "redis-cache")]
use crate::{
    config::DistConfig, repository::diesel_impl::host_app::confirm_signing_metadata,
    services::host_key_cache::HostKeyCache,
};

const MAX_BODY_BYTES: usize = 1024 * 1024;
const SIGNING_KEY_TTL: Duration = Duration::from_secs(300);
const SIGNING_KEY_CAPACITY: u64 = 100_000;

type SigningKey = Arc<Zeroizing<[u8; 32]>>;

/// Verified host identity attached to a signed request.
#[derive(Clone, Debug)]
pub struct HostContext {
    pub host_app_id: Uuid,
    pub host_key_id: Uuid,
    pub environment: String,
    pub tenant_state: String,
    #[cfg(feature = "miniapp-distribution")]
    signing_key_ref: Secret<String>,
}

#[cfg(feature = "miniapp-distribution")]
impl HostContext {
    /// Checks the search query's host reference against the verified signing key.
    pub(crate) fn matches_signing_key(&self, requested: &str) -> bool {
        self.signing_key_ref.expose() == requested
    }
}

/// Policy selected by each host-signed resource for suspended tenants.
#[derive(Clone, Copy, Debug, Default)]
pub enum TenantSuspendedPolicy {
    #[default]
    Reject,
    PassThrough,
}

/// Authenticates the raw HTTP request on a host-signed resource.
pub struct HostSignatureMiddleware {
    verifier: Arc<Verifier>,
}

/// A peer subscriber for changes to cached signing material.
#[cfg(feature = "redis-cache")]
pub struct HostSignatureInvalidations {
    subscription: CacheSubscription,
    signing_keys: Cache<Uuid, SigningKey>,
}

#[cfg(feature = "redis-cache")]
impl HostSignatureInvalidations {
    /// Consume one peer invalidation, or report a closed subscription.
    pub async fn apply_next(&mut self) -> Result<bool, CacheOperationError> {
        let Some(payload) = self.subscription.next_payload().await? else {
            return Ok(false);
        };
        if let Ok(key_id) = Uuid::try_parse_ascii(&payload) {
            self.signing_keys.invalidate(&key_id).await;
        }
        Ok(true)
    }
}

#[derive(Clone)]
struct Verifier {
    pool: DbPool,
    kms: Arc<dyn KmsEnvelope>,
    key_ref: String,
    clock: Arc<dyn Clock>,
    window_secs: u64,
    signing_keys: Cache<Uuid, SigningKey>,
    tenant_policy: TenantSuspendedPolicy,
    usage: moka::sync::Cache<(Uuid, Option<DateTime<Utc>>), ()>,
    #[cfg(feature = "redis-cache")]
    shared: Option<HostKeyCache>,
    #[cfg(feature = "redis-cache")]
    replay_ttl_secs: u64,
}

enum KeyMaterial {
    Wrapped(Secret<Vec<u8>>),
    #[cfg(feature = "redis-cache")]
    Cached(SigningKey),
}

struct PresentedSignature {
    host_key: String,
    timestamp: String,
    value: String,
}

impl HostSignatureMiddleware {
    /// Shares the verifier's request clock with signed handlers that persist deadlines.
    pub(super) fn clock(&self) -> Arc<dyn Clock> {
        self.verifier.clock.clone()
    }

    /// Select how the resource handles a suspended tenant.
    pub fn with_tenant_suspended_policy(mut self, policy: TenantSuspendedPolicy) -> Self {
        Arc::make_mut(&mut self.verifier).tenant_policy = policy;
        self
    }

    /// Bind the serving pool, credential envelope provider, and request clock.
    pub fn new(
        pool: DbPool,
        kms: Arc<dyn KmsEnvelope>,
        key_ref: impl Into<String>,
        clock: Arc<dyn Clock>,
        window_secs: u64,
    ) -> Self {
        Self {
            verifier: Arc::new(Verifier {
                pool,
                kms,
                key_ref: key_ref.into(),
                clock,
                window_secs,
                signing_keys: Cache::builder()
                    .max_capacity(SIGNING_KEY_CAPACITY)
                    .time_to_live(SIGNING_KEY_TTL)
                    .build(),
                tenant_policy: TenantSuspendedPolicy::default(),
                usage: moka::sync::Cache::builder()
                    .max_capacity(SIGNING_KEY_CAPACITY)
                    .time_to_live(Duration::from_secs(60))
                    .build(),
                #[cfg(feature = "redis-cache")]
                shared: None,
                #[cfg(feature = "redis-cache")]
                replay_ttl_secs: DistConfig::HOST_SIG_REPLAY_TTL_SECS,
            }),
        }
    }

    /// Read host key metadata using the configured Redis namespace.
    #[cfg(feature = "redis-cache")]
    pub fn with_redis(mut self, client: CacheClient, metrics: Arc<SystemMetrics>) -> Self {
        Arc::make_mut(&mut self.verifier).shared = Some(HostKeyCache::new(client, metrics));
        self
    }

    /// Configure the Redis replay reservation lifetime from the distribution configuration.
    #[cfg(feature = "redis-cache")]
    pub fn with_replay_ttl_secs(mut self, seconds: u64) -> Result<Self, CachePolicyError> {
        let ttl = CacheTtl::from_seconds(Some(seconds))?;
        Arc::make_mut(&mut self.verifier).replay_ttl_secs = ttl.seconds();
        Ok(self)
    }

    /// Subscribe to eviction of this verifier's process-local signing material.
    #[cfg(feature = "redis-cache")]
    pub async fn subscribe_invalidations(
        &self,
    ) -> Result<Option<HostSignatureInvalidations>, CacheOperationError> {
        let Some(cache) = &self.verifier.shared else {
            return Ok(None);
        };
        Ok(Some(HostSignatureInvalidations {
            subscription: cache.subscribe().await?,
            signing_keys: self.verifier.signing_keys.clone(),
        }))
    }
}

impl<S, B> Transform<S, ServiceRequest> for HostSignatureMiddleware
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Transform = HostSignatureService<S>;
    type InitError = ();
    type Future = Ready<Result<Self::Transform, ()>>;

    /// Install the guard before the resource deserializes the body.
    fn new_transform(&self, service: S) -> Self::Future {
        ready(Ok(HostSignatureService {
            service: Rc::new(service),
            verifier: self.verifier.clone(),
        }))
    }
}

/// Resource service protected by host signature verification.
pub struct HostSignatureService<S> {
    service: Rc<S>,
    verifier: Arc<Verifier>,
}

impl<S, B> Service<ServiceRequest> for HostSignatureService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    actix_web::dev::forward_ready!(service);

    /// Verify the input before passing the original bytes to the handler.
    fn call(&self, mut request: ServiceRequest) -> Self::Future {
        let verifier = self.verifier.clone();
        let service = self.service.clone();
        Box::pin(async move {
            let authentication = verifier
                .authenticate(&mut request, verifier.tenant_policy)
                .await;
            observe_authentication(request.request(), &authentication);
            match authentication {
                Ok(body) => {
                    request.set_payload(body.into());
                    Ok(service.call(request).await?.map_into_left_body())
                }
                Err(error) => Ok(request
                    .into_response(error.error_response())
                    .map_into_right_body()),
            }
        })
    }
}

/// Runs the application's host signature verifier before decoding a mounted catalog method.
pub async fn verify_configured<B: MessageBody>(
    request: ServiceRequest,
    next: Next<B>,
) -> Result<ServiceResponse<EitherBody<B>>, Error> {
    verify_configured_policy(request, next, None).await
}

/// Launch checks report the suspended tenant as a business denial after authentication.
pub async fn verify_for_launch<B: MessageBody>(
    request: ServiceRequest,
    next: Next<B>,
) -> Result<ServiceResponse<EitherBody<B>>, Error> {
    verify_configured_policy(request, next, Some(TenantSuspendedPolicy::PassThrough)).await
}

/// Run the shared verifier with the resource's tenant state policy.
async fn verify_configured_policy<B: MessageBody>(
    mut request: ServiceRequest,
    next: Next<B>,
    policy: Option<TenantSuspendedPolicy>,
) -> Result<ServiceResponse<EitherBody<B>>, Error> {
    let verifier = request
        .app_data::<Data<HostSignatureMiddleware>>()
        .map(|configured| configured.verifier.clone());
    let authentication = match verifier {
        Some(verifier) => {
            verifier
                .authenticate(&mut request, policy.unwrap_or(verifier.tenant_policy))
                .await
        }
        None => presented_signature(request.request()).and_then(|_| Err(unavailable("runtime"))),
    };
    observe_authentication(request.request(), &authentication);
    match authentication {
        Ok(body) => {
            request.set_payload(body.into());
            Ok(next.call(request).await?.map_into_left_body())
        }
        Err(error) => Ok(request
            .into_response(error.error_response())
            .map_into_right_body()),
    }
}

/// Records every credential rejection and samples successful checks without request data.
fn observe_authentication(request: &HttpRequest, result: &Result<Bytes, JsonApiError>) {
    match result {
        Err(error)
            if matches!(
                error.code,
                ErrorCode::HostKeyInvalid | ErrorCode::SignatureInvalid
            ) =>
        {
            if let Some(metrics) = request.app_data::<Data<SystemMetrics>>() {
                metrics.record_host_signature_failure();
            }
            tracing::warn!(code = error.code.code(), "host signature rejected");
        }
        Ok(_) if rand::random::<f64>() < 0.01 => tracing::info!("host signature accepted"),
        _ => {}
    }
}

impl Verifier {
    /// Use PostgreSQL to decide whether a presented key can still verify requests.
    async fn authenticate(
        &self,
        request: &mut ServiceRequest,
        policy: TenantSuspendedPolicy,
    ) -> Result<Bytes, JsonApiError> {
        let presented = presented_signature(request.request())?;
        let now = self.clock.now();
        let (authority, material) = self.load_material(&presented.host_key, now).await?;
        validate_timestamp(&presented.timestamp, now.timestamp(), self.window_secs)?;
        let body = read_body(request).await?;
        let key = match material {
            KeyMaterial::Wrapped(envelope) => self.open_key(authority.key_id, envelope).await?,
            #[cfg(feature = "redis-cache")]
            KeyMaterial::Cached(key) => key,
        };
        let signed = HostSignatureRequest {
            method: request.method().as_str(),
            path: request.uri().path(),
            query: request.query_string(),
            timestamp: &presented.timestamp,
            body: &body,
        };
        if !verify(&key, &signed, &presented.value).map_err(|_| invalid_signature())? {
            return Err(invalid_signature());
        }
        #[cfg(feature = "redis-cache")]
        if let Some(cache) = &self.shared {
            if cache
                .is_replay(&presented.value, self.replay_ttl_secs)
                .await
            {
                return Err(invalid_signature().with_details(json!({"reason": "replay"})));
            }
        }
        Self::authorize_state(&authority, policy)?;
        self.record_usage(&authority, now);
        let mut extensions = request.extensions_mut();
        extensions.insert(HostContext {
            host_app_id: authority.host_app_id,
            host_key_id: authority.key_id,
            environment: authority.environment,
            tenant_state: authority.tenant_state.clone(),
            #[cfg(feature = "miniapp-distribution")]
            signing_key_ref: Secret::from(presented.host_key),
        });
        extensions.insert(TenantContext {
            tenant_id: authority.tenant_id,
            tenant_domain: authority.tenant_domain,
            tenant_status: authority.tenant_state,
            is_system_admin: false,
        });
        Ok(body)
    }

    /// Apply the host and resource's tenant policy after successful proof verification.
    fn authorize_state(
        authority: &HostSigningAuthority,
        policy: TenantSuspendedPolicy,
    ) -> Result<(), JsonApiError> {
        if authority.host_state != "active" {
            return Err(JsonApiError::new(ErrorCode::HostAppSuspended));
        }
        match authority.tenant_state.as_str() {
            tenant_status::ACTIVE => Ok(()),
            tenant_status::SUSPENDED if matches!(policy, TenantSuspendedPolicy::PassThrough) => {
                Ok(())
            }
            tenant_status::SUSPENDED => Err(JsonApiError::new(ErrorCode::TenantSuspended)),
            _ => Err(JsonApiError::new(ErrorCode::TenantInactive)),
        }
    }

    /// Schedule one best-effort usage write per observed timestamp without waiting for a checkout.
    fn record_usage(&self, authority: &HostSigningAuthority, now: DateTime<Utc>) {
        if authority
            .last_used_at
            .is_some_and(|last| now.signed_duration_since(last) < TimeDelta::minutes(1))
        {
            return;
        }
        let HostSigningAuthority {
            tenant_id,
            host_app_id,
            key_id,
            last_used_at,
            ..
        } = *authority;
        self.usage.get_with((key_id, last_used_at), || {
            let pool = self.pool.clone();
            drop(tokio::task::spawn_blocking(move || {
                if let Some(mut conn) = pool.try_get() {
                    if mark_host_signing_key_used(&mut conn, tenant_id, host_app_id, key_id, now)
                        .is_err()
                    {
                        tracing::debug!(%tenant_id, "host signing key usage write unavailable");
                    }
                }
            }));
        });
    }

    /// Resolve live authority before releasing cached or wrapped material to the verifier.
    async fn load_material(
        &self,
        host_key: &str,
        now: DateTime<Utc>,
    ) -> Result<(HostSigningAuthority, KeyMaterial), JsonApiError> {
        #[cfg(feature = "redis-cache")]
        if let Some((authority, key)) = self.try_cached_key(host_key, now).await? {
            return Ok((authority, KeyMaterial::Cached(key)));
        }
        let live = self.load_live_key(host_key.to_owned(), now).await?;
        #[cfg(feature = "redis-cache")]
        if let Some(cache) = &self.shared {
            cache.remember(&live).await;
        }
        Ok((
            HostSigningAuthority::from(&live),
            KeyMaterial::Wrapped(live.sign_key_enc),
        ))
    }

    /// Serve a local signing key only after PostgreSQL confirms an exact Redis metadata match.
    #[cfg(feature = "redis-cache")]
    async fn try_cached_key(
        &self,
        host_key: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<(HostSigningAuthority, SigningKey)>, JsonApiError> {
        let Some(cache) = &self.shared else {
            return Ok(None);
        };
        let Some(hint) = cache.lookup(host_key).await else {
            return Ok(None);
        };
        let Some(key) = self.signing_keys.get(&hint.key_id).await else {
            return Ok(None);
        };
        let pool = self.pool.clone();
        let host_key = host_key.to_owned();
        let authority = tokio::task::spawn_blocking(move || {
            let mut conn = pool.get().map_err(|_| unavailable("database checkout"))?;
            confirm_signing_metadata(&mut conn, &host_key, now, &hint)
                .map_err(|_| unavailable("database status check"))
        })
        .await
        .map_err(|_| unavailable("database task"))??;
        Ok(authority.map(|authority| (authority, key)))
    }

    /// Resolve one currently valid key under the serving role, without exposing SQL inputs.
    async fn load_live_key(
        &self,
        host_key: String,
        now: DateTime<Utc>,
    ) -> Result<HostSigningKey, JsonApiError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get().map_err(|_| unavailable("database checkout"))?;
            DieselHostAppRepository
                .find_signing_key(&mut conn, &host_key, now)
                .map_err(|_| unavailable("database lookup"))?
                .ok_or_else(|| JsonApiError::new(ErrorCode::HostKeyInvalid))
        })
        .await
        .map_err(|_| unavailable("database task"))?
    }

    /// Cache plaintext key bytes only in this process, keyed by the immutable database UUID.
    async fn open_key(
        &self,
        id: Uuid,
        envelope: Secret<Vec<u8>>,
    ) -> Result<SigningKey, JsonApiError> {
        self.signing_keys
            .try_get_with(id, async {
                let opened = self
                    .kms
                    .unwrap(&self.key_ref, envelope.expose())
                    .await
                    .map_err(|_| ())?;
                let bytes = <[u8; 32]>::try_from(opened.as_slice()).map_err(|_| ())?;
                Ok::<_, ()>(Arc::new(Zeroizing::new(bytes)))
            })
            .await
            .map_err(|_| unavailable("KMS unwrap"))
    }
}

/// Read one complete header tuple or parse the query tuple with the signer's decoding rules.
fn presented_signature(request: &HttpRequest) -> Result<PresentedSignature, JsonApiError> {
    const HEADERS: [&str; 3] = ["x-host-key", "x-host-ts", "x-host-sign"];
    let [host_key, timestamp, value] = if HEADERS
        .iter()
        .any(|name| request.headers().contains_key(*name))
    {
        [
            unique_header(request, HEADERS[0])?,
            unique_header(request, HEADERS[1])?,
            unique_header(request, HEADERS[2])?,
        ]
    } else {
        let mut parts = [None, None, None];
        for field in request
            .query_string()
            .split('&')
            .filter(|field| !field.is_empty())
        {
            let (name, value) = field.split_once('=').unwrap_or((field, ""));
            let name = decode_query_component(name).map_err(|_| invalid_signature())?;
            let index = match name.as_str() {
                "host" => 0,
                "ts" => 1,
                "sign" => 2,
                _ => continue,
            };
            let value = decode_query_component(value).map_err(|_| invalid_signature())?;
            if parts[index].replace(value).is_some() {
                return Err(invalid_signature());
            }
        }
        parts
    };
    Ok(PresentedSignature {
        host_key: host_key
            .filter(|value| !value.is_empty())
            .ok_or_else(|| JsonApiError::new(ErrorCode::HostKeyInvalid))?,
        timestamp: timestamp.unwrap_or_default(),
        value: value.unwrap_or_default(),
    })
}

/// Accept one header field and reject ambiguous repeats.
fn unique_header(request: &HttpRequest, name: &str) -> Result<Option<String>, JsonApiError> {
    let mut values = request.headers().get_all(name);
    let value = values.next();
    if values.next().is_some() {
        return Err(invalid_signature());
    }
    value
        .map(|value| {
            value
                .to_str()
                .map(str::to_owned)
                .map_err(|_| invalid_signature())
        })
        .transpose()
}

/// Accept the two inclusive boundaries of the configured timestamp window.
fn validate_timestamp(timestamp: &str, now: i64, window_secs: u64) -> Result<(), JsonApiError> {
    if timestamp
        .parse::<i64>()
        .is_ok_and(|value| now.abs_diff(value) <= window_secs)
    {
        Ok(())
    } else {
        Err(invalid_signature().with_details(json!({"reason": "stale"})))
    }
}

/// Buffer at most one MiB before returning the exact bytes used to calculate the HMAC.
async fn read_body(request: &mut ServiceRequest) -> Result<Bytes, JsonApiError> {
    let mut body = BytesMut::new();
    let mut payload = request.take_payload();
    while let Some(next) = payload.next().await {
        let chunk = next.map_err(|_| JsonApiError::invalid_fields(&[("body", "invalid")]))?;
        if body.len().saturating_add(chunk.len()) > MAX_BODY_BYTES {
            return Err(JsonApiError::invalid_fields(&[("body", "too_large")]));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body.freeze())
}

/// Keep rejected authentication details free of submitted signature or key text.
fn invalid_signature() -> JsonApiError {
    JsonApiError::new(ErrorCode::SignatureInvalid)
}

/// Report dependency failure without disclosing key envelopes or query parameters.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "host signature verifier unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The timestamp window includes both of its 300-second endpoints.
    #[test]
    fn should_accept_ts_exactly_300s_old() {
        let now = 1_790_000_000_i64;
        for timestamp in [now - 300, now, now + 300] {
            validate_timestamp(&timestamp.to_string(), now, 300).unwrap();
        }
    }

    /// Past and future timestamps beyond the window return the same stable error.
    #[test]
    fn should_reject_301s_with_reason_stale() {
        let now = 1_790_000_000_i64;
        for timestamp in [
            (now - 301).to_string(),
            (now + 301).to_string(),
            i64::MIN.to_string(),
            i64::MAX.to_string(),
            String::new(),
            "1790000000.0".into(),
        ] {
            let err = validate_timestamp(&timestamp, now, 300).unwrap_err();
            assert_eq!(err.code, ErrorCode::SignatureInvalid);
            assert_eq!(err.details.unwrap()["reason"], "stale");
        }
    }
}
