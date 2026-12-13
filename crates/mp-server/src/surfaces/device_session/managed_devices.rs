//! Native account device administration through the existing Device credential.

use actix_web::{http::header::CACHE_CONTROL, middleware::DefaultHeaders, HttpMessage};
use mp_contract::{
    OauthSessionDevices, OauthSessionDevicesLogout, OauthSessionDevicesLogoutRequest,
    OauthSessionDevicesLogoutResponse, OauthSessionDevicesRequest, OauthSessionDevicesResponse,
    OauthSessionDevicesResponseDevices,
};
use uuid::Uuid;

use super::{
    dependency_failure, mount_scoped_resource, session_digest, verifier, web, Arc, Clock, DbPool,
    DeviceSessionBinding, DeviceSessionRepository, Envelope, ErrorCode, Handle, HttpRequest,
    JsonApiError, PublicIdKind, RepositoryError, SecondsFormat, WithCredential,
};
use crate::repository::diesel_impl::device_session::ManagedDeviceLogout;

/// Registers native device reads and logout in the OAuth catalog with cache disabled.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_resource::<OauthSessionDevices, _, _, _>(
        cfg,
        prefix,
        Entry,
        Envelope,
        |resource| resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
    mount_scoped_resource::<OauthSessionDevicesLogout, _, _, _>(
        cfg,
        prefix,
        Entry,
        Envelope,
        |resource| resource.wrap(DefaultHeaders::new().add((CACHE_CONTROL, "no-store"))),
    );
}

#[derive(Clone, Copy)]
struct Entry;

impl Handle<OauthSessionDevices> for Entry {
    type Error = JsonApiError;

    /// Resolves the presented device credential before listing native bindings.
    async fn handle(
        &self,
        req: HttpRequest,
        path: Vec<String>,
        body: OauthSessionDevicesRequest,
    ) -> Result<OauthSessionDevicesResponse, Self::Error> {
        let verifier = verifier(&req)?;
        let (pool, clock) = verifier.authority();
        let handler = WithCredential::new(ManagedSessions { pool, clock }, verifier.into_inner());
        Handle::<OauthSessionDevices>::handle(&handler, req, path, body).await
    }
}

impl Handle<OauthSessionDevicesLogout> for Entry {
    type Error = JsonApiError;

    /// Resolves the presented device credential before authorizing the target mutation.
    async fn handle(
        &self,
        req: HttpRequest,
        path: Vec<String>,
        body: OauthSessionDevicesLogoutRequest,
    ) -> Result<OauthSessionDevicesLogoutResponse, Self::Error> {
        let verifier = verifier(&req)?;
        let (pool, clock) = verifier.authority();
        let handler = WithCredential::new(ManagedSessions { pool, clock }, verifier.into_inner());
        Handle::<OauthSessionDevicesLogout>::handle(&handler, req, path, body).await
    }
}

#[derive(Clone)]
struct ManagedSessions {
    pool: DbPool,
    clock: Arc<dyn Clock>,
}

/// Derives the account and host exclusively from the verified credential.
fn native_authority(req: &HttpRequest) -> Result<(DeviceSessionBinding, [u8; 32]), JsonApiError> {
    let inactive = || JsonApiError::new(ErrorCode::OAuthTokenRevoked);
    let binding = req
        .extensions()
        .get::<DeviceSessionBinding>()
        .copied()
        .ok_or_else(inactive)?;
    if binding.user_id.is_none() || binding.host_session_id.is_some() {
        return Err(JsonApiError::new(ErrorCode::PermissionDenied));
    }
    let digest = session_digest(req).ok_or_else(inactive)?;
    Ok((binding, digest))
}

impl Handle<OauthSessionDevices> for ManagedSessions {
    type Error = JsonApiError;

    /// Projects only device management fields after the repository confirms the native binding.
    async fn handle(
        &self,
        req: HttpRequest,
        _path: Vec<String>,
        _body: OauthSessionDevicesRequest,
    ) -> Result<OauthSessionDevicesResponse, Self::Error> {
        let (binding, digest) = native_authority(&req)?;
        let pool = self.pool.clone();
        let now = self.clock.now();
        let devices = web::block(move || {
            let mut connection = pool.get()?;
            DeviceSessionRepository::list_managed_devices(&mut connection, binding, &digest, now)
        })
        .await
        .map_err(|_| JsonApiError::new(dependency_failure("list managed devices task")))?
        .map_err(|_: RepositoryError| {
            JsonApiError::new(dependency_failure("list managed devices database"))
        })?
        .ok_or_else(|| JsonApiError::new(ErrorCode::OAuthTokenRevoked))?;
        let devices = devices
            .into_iter()
            .map(|device| OauthSessionDevicesResponseDevices {
                device_key_ref: PublicIdKind::DeviceKey.encode(device.id.as_u128()),
                is_current: device.id == binding.device_key_id,
                platform: device.platform,
                last_registered_at: device
                    .last_seen_at
                    .map(|seen| seen.to_rfc3339_opts(SecondsFormat::Millis, true)),
                revision: device
                    .updated_at
                    .to_rfc3339_opts(SecondsFormat::Micros, true),
            })
            .collect();
        Ok(OauthSessionDevicesResponse { devices })
    }
}

impl Handle<OauthSessionDevicesLogout> for ManagedSessions {
    type Error = JsonApiError;

    /// Retires the exact authorized revision without accepting a target account or host from the body.
    async fn handle(
        &self,
        req: HttpRequest,
        _path: Vec<String>,
        body: OauthSessionDevicesLogoutRequest,
    ) -> Result<OauthSessionDevicesLogoutResponse, Self::Error> {
        let (binding, digest) = native_authority(&req)?;
        let invalid = || JsonApiError::new(ErrorCode::InvalidParams);
        let device_id = PublicIdKind::DeviceKey
            .decode(&body.device_key_ref)
            .map(Uuid::from_u128)
            .ok_or_else(invalid)?;
        let revision = chrono::DateTime::parse_from_rfc3339(&body.revision)
            .map_err(|_| invalid())?
            .to_utc();
        let pool = self.pool.clone();
        let now = self.clock.now();
        let outcome = web::block(move || {
            let mut connection = pool.get()?;
            DeviceSessionRepository::logout_managed_device(
                &mut connection,
                binding,
                &digest,
                device_id,
                revision,
                now,
            )
        })
        .await
        .map_err(|_| JsonApiError::new(dependency_failure("logout managed device task")))?
        .map_err(|_: RepositoryError| {
            JsonApiError::new(dependency_failure("logout managed device database"))
        })?;
        match outcome {
            ManagedDeviceLogout::Revoked => Ok(OauthSessionDevicesLogoutResponse {}),
            ManagedDeviceLogout::Inactive => Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked)),
            ManagedDeviceLogout::Unavailable => Err(JsonApiError::new(ErrorCode::ResourceNotFound)),
            ManagedDeviceLogout::Stale => Err(JsonApiError::new(ErrorCode::RevisionConflict)),
        }
    }
}
