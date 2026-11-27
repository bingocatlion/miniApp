//! Exchanges an authoritative platform device session for a short-lived Wire2 credential.

use std::sync::Arc;

use base64::Engine as _;
use chrono::{DateTime, Utc};
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use mp_contract::OauthImCredentialsResponse;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    config::KmsConfig,
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    messaging::protocol_storage::derive_platform_device_id,
    repository::{
        diesel_impl::{
            device_session::{
                DeviceSessionBinding, DeviceSessionRepository, PreparedImDeviceCredentials,
            },
            TenantTx,
        },
        RepositoryError,
    },
    security::kms::KmsEnvelope,
    worker::{Clock, SystemClock},
};

use super::{device_certificate::DeviceCertificateService, tenant_key::TenantKeyService};

pub const IM_AUDIENCE: &str = "mp-im";
pub const DEFAULT_IM_CREDENTIAL_TTL: i64 = 900;

/// Public routing parameters for one authorized deployment environment.
#[derive(Clone)]
pub struct ImCredentialSettings {
    endpoint: String,
    server_public_key: String,
    environment: &'static str,
    ttl_seconds: i64,
}

impl ImCredentialSettings {
    /// Validates a public WSS endpoint, the gateway key and the lifetime at startup.
    pub fn new(
        endpoint: String,
        server_public_key: [u8; 32],
        environment: &str,
        ttl_seconds: i64,
    ) -> Result<Self, &'static str> {
        let url = url::Url::parse(&endpoint).map_err(|_| "invalid IM Wire2 endpoint")?;
        if url.scheme() != "wss"
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("IM Wire2 endpoint must be a public WSS URL");
        }
        if server_public_key == [0; 32] || !(1..=DEFAULT_IM_CREDENTIAL_TTL).contains(&ttl_seconds) {
            return Err("invalid IM Wire2 public key or credential lifetime");
        }
        let environment = match environment {
            "production" => "production",
            "sandbox" => "sandbox",
            _ => return Err("unsupported IM credential environment"),
        };
        Ok(Self {
            endpoint,
            server_public_key: hex::encode(server_public_key),
            environment,
            ttl_seconds,
        })
    }
}

/// The signed IM identity and exact underlying platform session, independent of core login JWTs.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct PlatformImClaims {
    pub aud: String,
    pub sub: String,
    pub tenant_id: Uuid,
    pub host_app_id: Uuid,
    pub device_key_id: Uuid,
    pub app_id: i64,
    pub device_id: i64,
    pub auth_session_id: Uuid,
    pub jti: Uuid,
    pub iat: i64,
    pub exp: i64,
}

/// Coordinate certificate policy, identity allocation and IM JWT signing.
pub struct ImCredentialService {
    pool: DbPool,
    tenant_keys: TenantKeyService,
    certificates: DeviceCertificateService,
    signing_key: Arc<EncodingKey>,
    settings: ImCredentialSettings,
    clock: Arc<dyn Clock>,
}

impl ImCredentialService {
    /// Binds the production dependencies and a dedicated, unwrapped IM signing secret.
    pub fn new(
        pool: DbPool,
        tenant_keys: TenantKeyService,
        certificates: DeviceCertificateService,
        signing_secret: &[u8; 32],
        settings: ImCredentialSettings,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            pool,
            tenant_keys,
            certificates,
            signing_key: Arc::new(EncodingKey::from_secret(signing_secret)),
            settings,
            clock,
        }
    }

    /// Opens configured signing and routing dependencies for the OAuth serving process.
    pub async fn configured(
        pool: DbPool,
        kms: Option<Arc<dyn KmsEnvelope>>,
        config: &KmsConfig,
        run_mode: &str,
        local_server_key: Option<[u8; 32]>,
    ) -> std::io::Result<Option<Self>> {
        let endpoint = match std::env::var("IM_WIRE2_ENDPOINT") {
            Ok(value) => value,
            Err(std::env::VarError::NotPresent) => return Ok(None),
            Err(_) => return Err(config_error("invalid IM_WIRE2_ENDPOINT")),
        };
        let public_key: [u8; 32] = hex::decode(required_setting("IM_WIRE2_SERVER_PUBLIC_KEY")?)
            .ok()
            .and_then(|key| key.try_into().ok())
            .ok_or_else(|| {
                config_error("IM_WIRE2_SERVER_PUBLIC_KEY must be 32 hexadecimal bytes")
            })?;
        if local_server_key.is_some_and(|key| key != public_key) {
            return Err(config_error(
                "configured IM Wire2 key differs from the local gateway key",
            ));
        }
        let environment =
            std::env::var("IM_CREDENTIAL_ENVIRONMENT").unwrap_or_else(|_| "production".to_string());
        let ttl = match std::env::var("IM_CREDENTIAL_TTL_SECS") {
            Ok(value) => value
                .parse()
                .map_err(|_| config_error("invalid IM_CREDENTIAL_TTL_SECS"))?,
            Err(std::env::VarError::NotPresent) => DEFAULT_IM_CREDENTIAL_TTL,
            Err(_) => return Err(config_error("invalid IM_CREDENTIAL_TTL_SECS")),
        };
        let settings = ImCredentialSettings::new(endpoint, public_key, &environment, ttl)
            .map_err(config_error)?;
        let kms = kms.ok_or_else(|| config_error("IM credentials require a configured KMS"))?;
        let envelope = base64::engine::general_purpose::STANDARD
            .decode(required_setting("JWT_SECRET_IM")?)
            .map_err(|_| config_error("JWT_SECRET_IM must contain a base64 KMS envelope"))?;
        let key_ref = required_setting("IM_JWT_WRAP_KEY_REF")?;
        let secret = kms
            .unwrap(&key_ref, &envelope)
            .await
            .map_err(|_| config_error("IM JWT signing key unavailable"))?;
        let secret: &[u8; 32] = secret
            .as_slice()
            .try_into()
            .map_err(|_| config_error("IM JWT signing key must be 32 bytes"))?;
        let tenant_ref = config
            .tenant_key_wrap_ref
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| config_error("IM credentials require KMS_TENANT_KEY_WRAP_REF"))?;
        let certificate_signer = config
            .open_device_certificate_key(run_mode)
            .map_err(|_| config_error("IM device certificate signing key unavailable"))?
            .ok_or_else(|| config_error("IM credentials require DEVICE_CERT_SIGNING_KEY_REF"))?;
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let tenant_keys = TenantKeyService::new(pool.clone(), kms, tenant_ref);
        let certificates = DeviceCertificateService::new(
            pool.clone(),
            Arc::new(certificate_signer),
            clock.clone(),
        );
        Ok(Some(Self::new(
            pool,
            tenant_keys,
            certificates,
            secret,
            settings,
            clock,
        )))
    }

    /// Issues a token only after the device authority and all bindings commit.
    pub async fn issue(
        &self,
        binding: DeviceSessionBinding,
        digest: [u8; 32],
    ) -> Result<OauthImCredentialsResponse, JsonApiError> {
        if binding.user_id.is_none() {
            return Err(denied(ErrorCode::ImSessionNotAllowed, "account_not_bound"));
        }
        let certificate = match self.certificates.issue_from_digest(digest).await {
            Ok(certificate) => Some(certificate),
            Err(error)
                if error.code == ErrorCode::PermissionDenied
                    && error.details.as_ref().and_then(|v| v["reason"].as_str())
                        == Some("p2p_disabled") =>
            {
                None
            }
            Err(error) => return Err(error),
        };
        let tenant_key = self
            .tenant_keys
            .get_or_init(binding.tenant_id)
            .await
            .map_err(|_| unavailable("tenant key"))?;
        let candidate = derive_platform_device_id(binding.device_key_id, tenant_key.expose())
            .map_err(|_| unavailable("device binding"))?;
        let pool = self.pool.clone();
        let key = self.signing_key.clone();
        let settings = self.settings.clone();
        let now = self.clock.now();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get().map_err(RepositoryError::from)?;
            TenantTx::run_with(&mut conn, binding.tenant_id, |conn| {
                let prepared = DeviceSessionRepository::prepare_im_credentials(
                    conn,
                    &binding,
                    &digest,
                    settings.environment,
                    candidate,
                    now,
                )?;
                build_response(prepared, binding, now, &settings, &key, certificate)
                    .map_err(IssueError::Rejected)
            })
        })
        .await
        .map_err(|_| unavailable("database task"))?
        .map_err(|error| match error {
            IssueError::Storage => unavailable("database"),
            IssueError::Rejected(error) => error,
        })
    }
}

/// Reports a configuration problem without rendering configured values.
fn config_error(message: &'static str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidInput, message)
}

/// Reads a required setting while keeping its contents out of errors.
fn required_setting(name: &'static str) -> std::io::Result<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| config_error(name))
}

enum IssueError {
    Storage,
    Rejected(JsonApiError),
}

impl From<RepositoryError> for IssueError {
    fn from(_: RepositoryError) -> Self {
        Self::Storage
    }
}

impl From<diesel::result::Error> for IssueError {
    fn from(_: diesel::result::Error) -> Self {
        Self::Storage
    }
}

/// Encodes a response using the committed identity and the remaining device session lifetime.
fn build_response(
    prepared: PreparedImDeviceCredentials,
    binding: DeviceSessionBinding,
    now: DateTime<Utc>,
    settings: &ImCredentialSettings,
    key: &EncodingKey,
    device_certificate: Option<String>,
) -> Result<OauthImCredentialsResponse, JsonApiError> {
    if let Some(reason) = prepared.denial.as_deref() {
        return Err(match reason {
            "account_not_bound" => denied(ErrorCode::ImSessionNotAllowed, "account_not_bound"),
            "tenant_disabled" => denied(ErrorCode::ImSessionNotAllowed, "tenant_disabled"),
            "host_not_enabled" => denied(ErrorCode::ImDisabled, "host_not_enabled"),
            _ => JsonApiError::new(ErrorCode::OAuthTokenRevoked),
        });
    }
    let (Some(auth_session_id), Some(app_id), Some(user_id), Some(device_id), Some(expires_at)) = (
        prepared.auth_session_id,
        prepared.im_app_id,
        prepared.im_user_id,
        prepared.im_device_id,
        prepared.expires_at,
    ) else {
        return Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked));
    };
    let iat = now.timestamp();
    let exp = expires_at.timestamp().min(iat + settings.ttl_seconds);
    if exp <= iat {
        return Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked));
    }
    let claims = PlatformImClaims {
        aud: IM_AUDIENCE.to_string(),
        sub: user_id.to_string(),
        tenant_id: binding.tenant_id,
        host_app_id: binding.host_app_id,
        device_key_id: binding.device_key_id,
        app_id,
        device_id,
        auth_session_id,
        jti: Uuid::now_v7(),
        iat,
        exp,
    };
    let protocol_token = encode(&Header::new(Algorithm::HS256), &claims, key)
        .map_err(|_| unavailable("protocol signing"))?;
    tracing::debug!(tenant_id = %binding.tenant_id, app_id, "IM credentials allocated");
    Ok(OauthImCredentialsResponse {
        protocol_token,
        expires_in: exp - iat,
        im_app_id: app_id.to_string(),
        im_user_id: claims.sub,
        im_device_id: device_id.to_string(),
        endpoint: settings.endpoint.clone(),
        wire_major: im_protocol::wire2::frame::WIRE_MAJOR.to_string(),
        server_static_key: settings.server_public_key.clone(),
        device_certificate,
    })
}

/// Includes the stable OAuth denial reason without reporting internal state.
fn denied(code: ErrorCode, reason: &'static str) -> JsonApiError {
    JsonApiError::new(code).with_details(serde_json::json!({ "reason": reason }))
}

/// Maps an unavailable dependency to a retryable response without secret material.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "IM credential dependency unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
