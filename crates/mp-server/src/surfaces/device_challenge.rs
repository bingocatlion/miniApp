//! Issues short-lived, host-scoped challenges for device proof of possession.

use std::{sync::Arc, time::Duration};

use actix_web::{
    http::header::CACHE_CONTROL,
    middleware::{from_fn, DefaultHeaders},
    web, HttpMessage, HttpRequest,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ed25519_dalek::{Signature, VerifyingKey};
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    OauthDeviceChallenge, OauthDeviceChallengeRequest, OauthDeviceChallengeResponse,
    OauthDeviceSession, OauthDeviceSessionRequest, OauthDeviceSessionResponse,
};
use mp_infra::cache::CacheClient;
use mp_kernel::ids::{OpaqueToken, PublicIdKind, TokenPrefix};
use rand::{rngs::OsRng, RngCore};
use serde_json::json;
use uuid::Uuid;

use super::{
    device_registration::verified_device_scope,
    host_signature::{verify_configured, HostContext},
    issuer_host::request_host,
    Envelope,
};
use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    repository::{
        diesel_impl::{
            device_binding::{DeviceBindingError, DeviceBindingRepository},
            device_key::DeviceKeyRepository,
            device_session::{DeviceProofAuthority, DeviceSessionRepository},
        },
        RepositoryError,
    },
    worker::Clock,
};

const CHALLENGE_TTL_SECONDS: u64 = 60;
const CACHE_TIMEOUT: Duration = Duration::from_millis(500);

/// Dependencies for issuing one device challenge.
pub struct DeviceChallengeRuntime {
    pool: DbPool,
    cache: CacheClient,
    platform_base_domain: Option<String>,
    clock: Arc<dyn Clock>,
}

impl DeviceChallengeRuntime {
    /// Uses PostgreSQL for current device authority and Redis for expiring challenges.
    pub fn new(
        pool: DbPool,
        cache: CacheClient,
        platform_base_domain: Option<String>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            pool,
            cache,
            platform_base_domain,
            clock,
        }
    }

    /// Uses the same deployment-isolated Redis cache for expiring OAuth proofs.
    #[cfg(feature = "miniapp-sdk-oauth")]
    pub(super) fn cache(&self) -> &CacheClient {
        &self.cache
    }
}

/// Mounts the OAuth challenge with raw-body host authentication.
pub fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<OauthDeviceChallenge, _, _, _>(
        cfg,
        prefix,
        IssueChallenge,
        Envelope,
        |resource| {
            resource
                .wrap(from_fn(verify_configured))
                .wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store")))
        },
    );
    mount_scoped_resource::<OauthDeviceSession, _, _, _>(
        cfg,
        prefix,
        IssueSession,
        Envelope,
        |resource| {
            resource
                .wrap(from_fn(verify_configured))
                .wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store")))
        },
    );
}

#[derive(Clone, Copy)]
struct IssueChallenge;

impl Handle<OauthDeviceChallenge> for IssueChallenge {
    type Error = JsonApiError;

    /// Reserves one challenge for a device that is active under the authenticated host.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: OauthDeviceChallengeRequest,
    ) -> Result<OauthDeviceChallengeResponse, Self::Error> {
        let scope = verified_device_scope(&request)?;
        let device_key_id = PublicIdKind::DeviceKey
            .decode(&body.device_key_ref)
            .map(Uuid::from_u128)
            .ok_or_else(unknown_device)?;
        let runtime = request
            .app_data::<web::Data<DeviceChallengeRuntime>>()
            .ok_or_else(|| unavailable("runtime"))?;
        let pool = runtime.pool.clone();
        let active = web::block(move || {
            let mut connection = pool.get()?;
            DeviceKeyRepository::is_active(&mut connection, scope, device_key_id)
        })
        .await
        .map_err(|_| unavailable("database task"))?
        .map_err(|_: RepositoryError| unavailable("database"))?;
        if !active {
            return Err(unknown_device());
        }

        let mut bytes = [0_u8; 32];
        OsRng
            .try_fill_bytes(&mut bytes)
            .map_err(|_| unavailable("random"))?;
        let challenge = URL_SAFE_NO_PAD.encode(bytes);
        let stored = tokio::time::timeout(CACHE_TIMEOUT, async {
            runtime
                .cache
                .connect()
                .await?
                .set_if_absent(
                    &format!("mp:devch:{challenge}"),
                    device_key_id.to_string().as_bytes(),
                    Some(CHALLENGE_TTL_SECONDS),
                )
                .await
        })
        .await
        .map_err(|_| unavailable("cache timeout"))?
        .map_err(|_| unavailable("cache"))?;
        if !stored {
            return Err(unavailable("challenge collision"));
        }
        Ok(OauthDeviceChallengeResponse {
            challenge,
            expires_in: CHALLENGE_TTL_SECONDS as i64,
        })
    }
}

#[derive(Clone, Copy)]
struct IssueSession;

impl Handle<OauthDeviceSession> for IssueSession {
    type Error = JsonApiError;

    /// Verifies possession and consumes one challenge before issuing a scoped session.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        body: OauthDeviceSessionRequest,
    ) -> Result<OauthDeviceSessionResponse, Self::Error> {
        let scope = verified_device_scope(&request)?;
        let host_key_environment = request
            .extensions()
            .get::<HostContext>()
            .map(|host| host.environment.clone())
            .ok_or_else(|| JsonApiError::new(ErrorCode::HostKeyInvalid))?;
        let device_key_id = PublicIdKind::DeviceKey
            .decode(&body.device_key_ref)
            .map(Uuid::from_u128)
            .ok_or_else(unknown_device)?;
        let bytes =
            decode_wire::<32>(&body.challenge).ok_or_else(|| invalid_proof("challenge_invalid"))?;
        let signature =
            decode_wire::<64>(&body.signature).ok_or_else(|| invalid_proof("signature_invalid"))?;
        let host = request_host(&request).ok_or_else(unknown_issuer)?;
        let runtime = request
            .app_data::<web::Data<DeviceChallengeRuntime>>()
            .ok_or_else(|| unavailable("runtime"))?;
        let host_token_hash = body
            .host_user_token
            .as_deref()
            .map(|token| {
                OpaqueToken::presented_hash(TokenPrefix::HostUser, token)
                    .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))
            })
            .transpose()?;

        let pool = runtime.pool.clone();
        let lookup_host = host.clone();
        let authority = web::block(move || {
            let mut connection = pool.get()?;
            DeviceSessionRepository::proof_authority(
                &mut connection,
                scope,
                device_key_id,
                &lookup_host,
            )
        })
        .await
        .map_err(|_| unavailable("authority task"))?
        .map_err(|_: RepositoryError| unavailable("authority"))?
        .ok_or_else(unknown_device)?;
        let issuer = resolve_issuer(&authority, &host, runtime.platform_base_domain.as_deref())
            .ok_or_else(unknown_issuer)?;
        let public_key: [u8; 32] = authority
            .public_key
            .try_into()
            .map_err(|_| unavailable("device key encoding"))?;

        let address = format!("mp:devch:{}", body.challenge);
        let expected = device_key_id.to_string();
        let mut cache = cache_timeout("challenge connection", runtime.cache.connect()).await?;
        let Some((bound, expires_at)) =
            cache_timeout("challenge read", cache.get_expiring::<String>(&address)).await?
        else {
            return Err(invalid_proof("challenge_invalid"));
        };
        if bound != expected || expires_at <= runtime.clock.now().timestamp_millis() {
            return Err(invalid_proof("challenge_invalid"));
        }
        let verifier = VerifyingKey::from_bytes(&public_key)
            .map_err(|_| invalid_proof("signature_invalid"))?;
        let mut message = bytes.to_vec();
        message.extend_from_slice(issuer.as_bytes());
        verifier
            .verify_strict(&message, &Signature::from_bytes(&signature))
            .map_err(|_| invalid_proof("signature_invalid"))?;

        let consumed = cache_timeout(
            "challenge consume",
            cache.delete_if_value(&address, expected.as_bytes()),
        )
        .await?;
        let now = runtime.clock.now();
        if !consumed || expires_at <= now.timestamp_millis() {
            return Err(invalid_proof("challenge_invalid"));
        }
        let pool = runtime.pool.clone();
        let issued = web::block(move || {
            let mut connection = pool.get().map_err(RepositoryError::from)?;
            DeviceBindingRepository::issue(
                &mut connection,
                scope,
                device_key_id,
                &public_key,
                host_token_hash.as_ref(),
                &host_key_environment,
                now,
            )
        })
        .await
        .map_err(|_| unavailable("issuance task"))?
        .map_err(|error| match error {
            DeviceBindingError::InvalidBinding => JsonApiError::new(ErrorCode::OAuthTokenRevoked),
            DeviceBindingError::DeviceLimit => JsonApiError::new(ErrorCode::DeviceLimitExceeded),
            DeviceBindingError::Repository(_) => unavailable("issuance"),
        })?;
        Ok(OauthDeviceSessionResponse {
            device_session: issued.token.expose().to_owned(),
            expires_in: (issued.expires_at - now).num_seconds(),
            user_ref: issued
                .user_id
                .map(|id| PublicIdKind::EndUser.encode(id.as_u128())),
        })
    }
}

/// Resolves the configured HTTPS issuer only for the requested authorized host.
fn resolve_issuer(
    authority: &DeviceProofAuthority,
    host: &str,
    platform_base: Option<&str>,
) -> Option<String> {
    let authorized = if authority.has_custom_domain {
        authority.custom_match
    } else {
        let tenant_ref = authority.tenant_ref.as_deref()?;
        let default_host = format!("auth.{tenant_ref}.{}", platform_base?);
        host.eq_ignore_ascii_case(&default_host)
    };
    authorized.then(|| format!("https://{host}"))
}

/// Decodes a fixed-length canonical base64url value.
fn decode_wire<const N: usize>(value: &str) -> Option<[u8; N]> {
    let mut decoded = [0_u8; N];
    (URL_SAFE_NO_PAD.decode_slice(value, &mut decoded).ok()? == N).then_some(decoded)
}

/// Bounds cache operations without exposing credential material.
async fn cache_timeout<T>(
    stage: &'static str,
    operation: impl std::future::Future<Output = Result<T, mp_infra::cache::CacheOperationError>>,
) -> Result<T, JsonApiError> {
    tokio::time::timeout(CACHE_TIMEOUT, operation)
        .await
        .map_err(|_| unavailable(stage))?
        .map_err(|_| unavailable(stage))
}

/// Uses the OAuth error code with a stable proof rejection reason.
fn invalid_proof(reason: &'static str) -> JsonApiError {
    JsonApiError::new(ErrorCode::OAuthInvalidGrant).with_details(json!({"reason": reason}))
}

/// Rejects a request for an issuer outside the authenticated tenant.
fn unknown_issuer() -> JsonApiError {
    JsonApiError::new(ErrorCode::ResourceNotFound)
}

/// Gives malformed, foreign, missing and revoked devices the same public rejection.
fn unknown_device() -> JsonApiError {
    JsonApiError::new(ErrorCode::HostKeyInvalid).with_details(json!({"reason": "device_unknown"}))
}

/// Logs a bounded operation label without challenge values.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "device challenge dependency unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::test::TestRequest;

    /// Issuer selection trusts the direct HTTPS authority and rejects ambiguous input.
    #[test]
    fn should_normalize_direct_authority_and_reject_conflicts() {
        let h2 = TestRequest::get()
            .uri("https://Auth.Example.test/oauth2/device:session")
            .to_http_request();
        assert_eq!(request_host(&h2).as_deref(), Some("auth.example.test"));

        let explicit = TestRequest::get()
            .insert_header(("host", "Auth.Example.test:443"))
            .insert_header(("x-forwarded-host", "unrelated.example.test"))
            .to_http_request();
        assert_eq!(
            request_host(&explicit).as_deref(),
            Some("auth.example.test")
        );

        for invalid in ["example.test:444", "example.test:bogus", "u@example.test"] {
            let request = TestRequest::get()
                .insert_header(("host", invalid))
                .to_http_request();
            assert!(request_host(&request).is_none(), "{invalid}");
        }
        let conflict = TestRequest::get()
            .uri("https://auth.example.test/oauth2/device:session")
            .insert_header(("host", "unrelated.example.test"))
            .to_http_request();
        assert!(request_host(&conflict).is_none());
    }

    /// Active custom domains override the platform fallback and permit only a matching domain.
    #[test]
    fn should_choose_only_an_authorized_issuer_domain() {
        let mut authority = DeviceProofAuthority {
            public_key: vec![0; 32],
            tenant_ref: Some("MP_TNT_EXAMPLE".into()),
            has_custom_domain: false,
            custom_match: false,
        };
        let base = Some("example.test");
        let default = "auth.mp_tnt_example.example.test";
        assert_eq!(
            resolve_issuer(&authority, default, base),
            Some(format!("https://{default}"))
        );
        assert_eq!(resolve_issuer(&authority, default, None), None);
        authority.has_custom_domain = true;
        assert_eq!(resolve_issuer(&authority, default, base), None);
        authority.custom_match = true;
        assert_eq!(
            resolve_issuer(&authority, "issuer.example.test", None).as_deref(),
            Some("https://issuer.example.test")
        );
    }
}
