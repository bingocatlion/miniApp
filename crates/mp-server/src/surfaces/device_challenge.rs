//! Issues short-lived, host-scoped challenges for device proof of possession.

use std::time::Duration;

use actix_web::{
    http::header::CACHE_CONTROL,
    middleware::{from_fn, DefaultHeaders},
    web, HttpRequest,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use mp_contract::{
    server::{mount_scoped_resource, Handle},
    OauthDeviceChallenge, OauthDeviceChallengeRequest, OauthDeviceChallengeResponse,
};
use mp_infra::cache::CacheClient;
use mp_kernel::ids::PublicIdKind;
use rand::{rngs::OsRng, RngCore};
use serde_json::json;
use uuid::Uuid;

use super::{
    device_registration::verified_device_scope, host_signature::verify_configured, Envelope,
};
use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    repository::{diesel_impl::device_key::DeviceKeyRepository, RepositoryError},
};

const CHALLENGE_TTL_SECONDS: u64 = 60;
const CACHE_TIMEOUT: Duration = Duration::from_millis(500);

/// Dependencies for issuing one device challenge.
pub struct DeviceChallengeRuntime {
    pool: DbPool,
    cache: CacheClient,
}

impl DeviceChallengeRuntime {
    /// Uses PostgreSQL for current device authority and Redis for expiring challenges.
    pub fn new(pool: DbPool, cache: CacheClient) -> Self {
        Self { pool, cache }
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

/// Gives malformed, foreign, missing and revoked devices the same public rejection.
fn unknown_device() -> JsonApiError {
    JsonApiError::new(ErrorCode::HostKeyInvalid).with_details(json!({"reason": "device_unknown"}))
}

/// Logs a bounded operation label without challenge values.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "device challenge dependency unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}
