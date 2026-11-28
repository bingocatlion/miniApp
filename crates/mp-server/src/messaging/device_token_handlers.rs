//! Account device-token RPC adapter boundary.
//!
//! Production registration is conditional on the native endpoint aggregate
//! being available. The authentication-owned owner authority supplies the
//! server-verified same-device proof for `other_uids`.

// The production gateway remains gated by the public device-token acceptance inventory.
#![cfg_attr(not(test), allow(dead_code))]

use async_trait::async_trait;
use chrono::Utc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    AccountRegisterDeviceRequest, AccountRegisterDeviceResponse, AccountUnregisterDeviceRequest,
    AccountUnregisterDeviceResponse, ApiMethodId,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture};
use prost::Message;
use uuid::Uuid;

use crate::messaging::auth_handlers::auth_session_scope_from_context;
use crate::messaging::gateway::method_registry::{MethodMeta, MethodRegistry};
use crate::repository::{
    AuthRefreshSessionFilter, AuthRefreshSessionRepository, AuthSessionScope, DevicePushTokenScope,
    DeviceTokenEndpointRepository, Pagination, RepositoryError, TenantAppMappingRepository,
};
use crate::services::device_token_envelope::{
    DeviceTokenEnvelopeError, DeviceTokenEnvelopeKeyProvider,
};
use crate::services::device_token_registration::{
    DevicePushRegistrationError, DevicePushRegistrationRequest, DevicePushUnregistrationError,
    DevicePushUnregistrationRequest, DeviceTokenRegistrationService,
    ServerIssuedDevicePushOwnerScope, ServerVerifiedDevicePushOwners,
};

/// Authentication-owned source of same-device owner evidence.
///
/// Implementations must derive the scope from the authenticated session, not
/// from the request payload.
#[async_trait]
pub(crate) trait DevicePushOwnerAuthority: Send + Sync {
    async fn issue_scope(
        &self,
        context: &RpcContext,
    ) -> ProtocolResult<ServerIssuedDevicePushOwnerScope>;
}

/// Resolves token ownership against the authority that authenticated the channel.
struct DevicePushOwnerAuthorities {
    legacy: Arc<dyn DevicePushOwnerAuthority>,
    platform: Option<Arc<dyn DevicePushOwnerAuthority>>,
}

#[async_trait]
impl DevicePushOwnerAuthority for DevicePushOwnerAuthorities {
    /// Requires a configured platform authority for platform-issued sessions.
    async fn issue_scope(
        &self,
        context: &RpcContext,
    ) -> ProtocolResult<ServerIssuedDevicePushOwnerScope> {
        if context.platform_session().is_none() {
            return self.legacy.issue_scope(context).await;
        }
        self.platform
            .as_ref()
            .ok_or_else(platform_push_authority_unavailable)?
            .issue_scope(context)
            .await
    }
}

/// Reports a platform authority outage without exposing its datastore.
fn platform_push_authority_unavailable() -> ProtocolError {
    ProtocolError::RpcError {
        code: 503,
        message: "PLATFORM_IM_AUTHORITY_UNAVAILABLE".into(),
    }
}

#[cfg(feature = "diesel-backend")]
pub(super) struct PlatformPushOwnerAuthority(
    pub Arc<super::wire2_auth::PlatformSessionAuthenticator>,
);

#[cfg(feature = "diesel-backend")]
#[async_trait]
impl DevicePushOwnerAuthority for PlatformPushOwnerAuthority {
    /// Proves the exact current platform authorization and issues evidence for its account.
    async fn issue_scope(
        &self,
        context: &RpcContext,
    ) -> ProtocolResult<ServerIssuedDevicePushOwnerScope> {
        let platform = context.platform_session().ok_or_else(|| {
            ProtocolError::AuthenticationFailed("platform authorization session required".into())
        })?;
        let mut scope = auth_session_scope_from_context(context)?;
        scope.auth_session_id = platform.authorization_id;
        self.0
            .read_scoped_authority(
                scope.clone(),
                platform.device_session_id,
                platform.expires_at_us,
            )
            .await
            .map_err(|status| {
                if status.code == im_protocol::wire2::control::error_code::UNAVAILABLE {
                    platform_push_authority_unavailable()
                } else {
                    ProtocolError::AuthenticationFailed("authorization session inactive".into())
                }
            })?;
        tracing::debug!(
            app_id = scope.app_id,
            "verified platform IM device-token ownership"
        );
        ServerIssuedDevicePushOwnerScope::from_server(
            scope.tenant_id,
            scope.app_id,
            scope.user_id,
            scope.device_id,
            Vec::new(),
        )
        .map_err(map_registration_validation_error)
    }
}

/// Authentication-owned owner authority backed by active authorization sessions.
///
/// The current session is validated by its complete scope before sibling users
/// are read. Only sessions sharing the authenticated tenant, app, and device
/// can contribute owner IDs; request `other_uids` remains an equality check in
/// `DeviceTokenRegistrationService`.
pub(crate) struct AuthSessionDevicePushOwnerAuthority {
    sessions: Arc<dyn AuthRefreshSessionRepository>,
}

impl AuthSessionDevicePushOwnerAuthority {
    pub(crate) fn new(sessions: Arc<dyn AuthRefreshSessionRepository>) -> Self {
        Self { sessions }
    }
}

#[async_trait]
impl DevicePushOwnerAuthority for AuthSessionDevicePushOwnerAuthority {
    async fn issue_scope(
        &self,
        context: &RpcContext,
    ) -> ProtocolResult<ServerIssuedDevicePushOwnerScope> {
        let tenant_id = context
            .tenant_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("tenant scope required".into()))?
            .parse::<Uuid>()
            .map_err(|_| ProtocolError::AuthenticationFailed("tenant scope invalid".into()))?;
        let app_id = context
            .app_id()
            .filter(|value| *value > 0)
            .ok_or_else(|| ProtocolError::AuthenticationFailed("app scope required".into()))?;
        let user_id = context
            .user_id()
            .filter(|value| *value > 0)
            .ok_or_else(|| ProtocolError::AuthenticationFailed("user scope required".into()))?;
        let auth_session_id = context
            .auth_session_id()
            .ok_or_else(|| {
                ProtocolError::AuthenticationFailed("authorization session required".into())
            })?
            .parse::<Uuid>()
            .map_err(|_| {
                ProtocolError::AuthenticationFailed("authorization session invalid".into())
            })?;
        let scope = AuthSessionScope {
            tenant_id,
            app_id,
            user_id,
            device_id: context.device_id(),
            protocol_session_id: context.session_id(),
            auth_session_id,
        };
        self.sessions
            .find_active_by_scope(&scope)
            .await
            .map_err(map_owner_authority_repository_error)?
            .ok_or_else(|| {
                ProtocolError::AuthenticationFailed("authorization session inactive".into())
            })?;

        let mut page = 1;
        let mut owner_ids = std::collections::BTreeSet::new();
        loop {
            let result = self
                .sessions
                .list(
                    AuthRefreshSessionFilter {
                        tenant_id: Some(tenant_id),
                        app_id: Some(app_id),
                        device_id: Some(context.device_id()),
                        active: Some(true),
                        ..AuthRefreshSessionFilter::default()
                    },
                    Pagination::new(page, 256),
                )
                .await
                .map_err(map_owner_authority_repository_error)?;
            let item_count = result.items.len();
            for session in result.items {
                if session.tenant_id == tenant_id
                    && session.app_id == app_id
                    && session.device_id == context.device_id()
                    && session.user_id != user_id
                    && session.revoked_at.is_none()
                    && session.expires_at > Utc::now()
                {
                    owner_ids.insert(session.user_id);
                }
            }
            if item_count == 0
                || (result.total > 0 && (page as i64).saturating_mul(256) >= result.total)
            {
                break;
            }
            page = page.saturating_add(1);
        }

        ServerIssuedDevicePushOwnerScope::from_server(
            tenant_id,
            app_id,
            user_id,
            context.device_id(),
            owner_ids.into_iter().collect(),
        )
        .map_err(map_registration_validation_error)
    }
}

/// Reads only the active owner IDs for a verified device from the restricted IM pool.
#[cfg(feature = "diesel-backend")]
struct PostgresDevicePushOwnerAuthority {
    pool: crate::db::DbPool,
}

#[cfg(feature = "diesel-backend")]
#[async_trait]
impl DevicePushOwnerAuthority for PostgresDevicePushOwnerAuthority {
    async fn issue_scope(
        &self,
        context: &RpcContext,
    ) -> ProtocolResult<ServerIssuedDevicePushOwnerScope> {
        use crate::repository::diesel_impl::TenantTx;
        use diesel::prelude::*;
        use diesel::sql_types::{BigInt, Uuid as SqlUuid};

        #[derive(QueryableByName)]
        struct Owner {
            #[diesel(sql_type = BigInt)]
            user_id: i64,
        }

        let scope = auth_session_scope_from_context(context)?;
        let pool = self.pool.clone();
        let checked = scope.clone();
        let owners = tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            TenantTx::run(&mut conn, checked.tenant_id, |tx| {
                Ok(diesel::sql_query(
                    "SELECT user_id FROM mp_im.read_device_push_owners($1,$2,$3,$4,$5,$6)",
                )
                .bind::<SqlUuid, _>(checked.tenant_id)
                .bind::<BigInt, _>(checked.app_id)
                .bind::<BigInt, _>(checked.user_id)
                .bind::<BigInt, _>(checked.device_id)
                .bind::<BigInt, _>(checked.protocol_session_id)
                .bind::<SqlUuid, _>(checked.auth_session_id)
                .load::<Owner>(tx)?)
            })
        })
        .await
        .map_err(|error| {
            map_owner_authority_repository_error(RepositoryError::Internal(error.to_string()))
        })?
        .map_err(map_owner_authority_repository_error)?;
        if owners.is_empty() {
            return Err(ProtocolError::AuthenticationFailed(
                "authorization session inactive".into(),
            ));
        }
        ServerIssuedDevicePushOwnerScope::from_server(
            scope.tenant_id,
            scope.app_id,
            scope.user_id,
            scope.device_id,
            owners
                .into_iter()
                .map(|owner| owner.user_id)
                .filter(|&user_id| user_id != scope.user_id)
                .collect(),
        )
        .map_err(map_registration_validation_error)
    }
}

/// Typed Account device-token handlers backed by verified owner evidence.
pub(crate) struct DeviceTokenHandlers {
    method: DeviceTokenRpcMethod,
    service: DeviceTokenRegistrationService,
    endpoint_repository: Arc<dyn DeviceTokenEndpointRepository>,
    key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    owner_authority: Arc<dyn DevicePushOwnerAuthority>,
}

/// Register the authenticated Account device-token handlers on a gateway.
#[cfg(test)]
pub(crate) fn register_device_token_handlers(
    registry: &mut MethodRegistry,
    endpoint_repository: Arc<dyn DeviceTokenEndpointRepository>,
    key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    owner_authority: Arc<dyn DevicePushOwnerAuthority>,
) -> bool {
    register_device_token_handlers_with_probe(
        registry,
        endpoint_repository,
        key_provider,
        tenant_app_mappings,
        owner_authority,
        true,
    )
}

/// Registers the catalogued owner. Published routes defer unavailable keys to the write RPC.
fn register_device_token_handlers_with_probe(
    registry: &mut MethodRegistry,
    endpoint_repository: Arc<dyn DeviceTokenEndpointRepository>,
    key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    owner_authority: Arc<dyn DevicePushOwnerAuthority>,
    probe_key: bool,
) -> bool {
    if probe_key && key_provider.current_key().is_err() {
        return false;
    }
    for (method, name) in [
        (DeviceTokenRpcMethod::Register, "account.registerDevice"),
        (DeviceTokenRpcMethod::Unregister, "account.unregisterDevice"),
    ] {
        registry.register_catalogued(
            "device_token_handlers",
            MethodMeta {
                method_id: method.method_id(),
                name: name.to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(DeviceTokenHandlers::new(
                method,
                Arc::clone(&endpoint_repository),
                Arc::clone(&key_provider),
                Arc::clone(&tenant_app_mappings),
                Arc::clone(&owner_authority),
            )),
        );
    }
    true
}

const DEVICE_TOKEN_METHOD_IDS: [i32; 2] = [
    ApiMethodId::ApiAccountRegisterdevice as i32,
    ApiMethodId::ApiAccountUnregisterdevice as i32,
];

/// Installs both owner-scoped RPCs only when the generated acceptance manifest exposes the pair.
pub(crate) fn register_public_device_token_handlers(
    registry: &mut MethodRegistry,
    database: &crate::repository::DatabaseManager,
    key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
    platform: Option<Arc<dyn DevicePushOwnerAuthority>>,
) -> ProtocolResult<&'static [i32]> {
    use crate::messaging::gateway::method_descriptor::{
        find_method_descriptor, ImplementationStatus,
    };
    use crate::repository::DatabaseBackend;

    if !DEVICE_TOKEN_METHOD_IDS.iter().all(|&id| {
        find_method_descriptor(id)
            .is_some_and(|descriptor| descriptor.status == ImplementationStatus::Implemented)
    }) {
        return Ok(&[]);
    }
    match database.backend() {
        #[cfg(feature = "diesel-backend")]
        DatabaseBackend::Diesel => {
            let pool = database.diesel_pool().cloned().ok_or_else(|| {
                ProtocolError::InternalError("device-token PostgreSQL pool is unavailable".into())
            })?;
            register_postgres_device_token_handlers_with_probe(
                registry,
                pool,
                key_provider,
                platform,
                false,
            );
        }
        #[cfg(feature = "scylla-backend")]
        DatabaseBackend::ScyllaDB => {
            let session = database.scylla_session().ok_or_else(|| {
                ProtocolError::InternalError("device-token ScyllaDB session is unavailable".into())
            })?;
            register_scylla_device_token_handlers_with_probe(
                registry,
                session,
                key_provider,
                platform,
                false,
            );
        }
        backend => {
            return Err(ProtocolError::InternalError(format!(
                "public device-token RPCs require a native endpoint backend, got {backend:?}"
            )))
        }
    }
    Ok(&DEVICE_TOKEN_METHOD_IDS)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeviceTokenRpcMethod {
    Register,
    Unregister,
}

impl DeviceTokenRpcMethod {
    fn method_id(self) -> i32 {
        match self {
            Self::Register => ApiMethodId::ApiAccountRegisterdevice as i32,
            Self::Unregister => ApiMethodId::ApiAccountUnregisterdevice as i32,
        }
    }
}

impl DeviceTokenHandlers {
    /// Construct the adapter without registering either public RPC.
    pub(crate) fn new(
        method: DeviceTokenRpcMethod,
        endpoint_repository: Arc<dyn DeviceTokenEndpointRepository>,
        key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
        owner_authority: Arc<dyn DevicePushOwnerAuthority>,
    ) -> Self {
        Self {
            method,
            service: DeviceTokenRegistrationService::new(),
            endpoint_repository,
            key_provider,
            tenant_app_mappings,
            owner_authority,
        }
    }

    fn registration_request(
        request: AccountRegisterDeviceRequest,
    ) -> DevicePushRegistrationRequest {
        DevicePushRegistrationRequest {
            token_type: request.token_type,
            token: request.token,
            app_sandbox: request.app_sandbox,
            secret: request.secret,
            no_muted: request.no_muted.unwrap_or(false),
            other_uids: request.other_uids,
            expected_version: request.expected_version,
        }
    }

    fn unregistration_request(
        request: AccountUnregisterDeviceRequest,
    ) -> DevicePushUnregistrationRequest {
        DevicePushUnregistrationRequest {
            token_type: request.token_type,
            token: request.token,
            other_uids: request.other_uids,
            expected_version: request.expected_version,
        }
    }

    async fn scope_and_owners(
        &self,
        context: &RpcContext,
    ) -> ProtocolResult<(DevicePushTokenScope, ServerVerifiedDevicePushOwners)> {
        let scope = auth_session_scope_from_context(context)?;
        if !self
            .tenant_app_mappings
            .is_bound_to_tenant(scope.tenant_id, scope.app_id)
            .await
            .map_err(map_owner_authority_repository_error)?
        {
            return Err(ProtocolError::AuthenticationFailed(
                "TENANT_APP_SCOPE_MISMATCH".into(),
            ));
        }
        let issued_scope = self.owner_authority.issue_scope(context).await?;
        let owners =
            ServerVerifiedDevicePushOwners::from_authenticated_context(context, &issued_scope)
                .map_err(map_registration_validation_error)?;
        Ok((
            DevicePushTokenScope {
                tenant_id: scope.tenant_id,
                app_id: scope.app_id,
                user_id: scope.user_id,
                device_id: scope.device_id,
            },
            owners,
        ))
    }

    async fn register(
        &self,
        context: &RpcContext,
        params: &[u8],
        cancellation: &RpcCancellationToken,
    ) -> ProtocolResult<Vec<u8>> {
        let started = Instant::now();
        if cancellation.is_cancelled() {
            return Err(ProtocolError::RpcError {
                code: 408,
                message: "RPC_CANCELLED".into(),
            });
        }
        let request = AccountRegisterDeviceRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let (scope, owners) = self.scope_and_owners(context).await?;
        if cancellation.is_cancelled() {
            return Err(ProtocolError::RpcError {
                code: 408,
                message: "RPC_CANCELLED".into(),
            });
        }
        let use_verified_device_owners = request.use_verified_device_owners;
        let request = Self::registration_request(request);
        let mut endpoint = if use_verified_device_owners {
            self.service
                .register_for_verified_host(
                    &*self.endpoint_repository,
                    &*self.key_provider,
                    scope,
                    request,
                    &owners,
                )
                .await
        } else {
            self.service
                .register_for_device(
                    &*self.endpoint_repository,
                    &*self.key_provider,
                    scope,
                    request,
                    Some(&owners),
                )
                .await
        }
        .map_err(map_registration_persistence_error)?;
        if endpoint.owner_snapshot.len() > 1 {
            // The owner proof was captured before persistence. Check it again
            // before acknowledging a shared endpoint, including legacy claims.
            let (scope, current_owners) = self.scope_and_owners(context).await?;
            endpoint = self
                .service
                .prune_inactive_siblings(
                    &*self.endpoint_repository,
                    endpoint,
                    scope,
                    &current_owners,
                )
                .await
                .map_err(map_repository_error)?;
        }
        tracing::debug!(
            method = "account.registerDevice",
            user_id = endpoint
                .owner_snapshot
                .iter()
                .next()
                .map(|owner| owner.user_id),
            token_type = endpoint.key.token_type,
            app_sandbox = endpoint.key.app_sandbox,
            owner_count = endpoint.owner_snapshot.len(),
            version = endpoint.version,
            duration_ms = started.elapsed().as_millis() as u64,
            "device-token registration adapter completed"
        );
        Ok(AccountRegisterDeviceResponse {
            result: true,
            endpoint_version: Some(endpoint.version),
        }
        .encode_to_vec())
    }

    async fn unregister(
        &self,
        context: &RpcContext,
        params: &[u8],
        cancellation: &RpcCancellationToken,
    ) -> ProtocolResult<Vec<u8>> {
        let started = Instant::now();
        if cancellation.is_cancelled() {
            return Err(ProtocolError::RpcError {
                code: 408,
                message: "RPC_CANCELLED".into(),
            });
        }
        let request = AccountUnregisterDeviceRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let (scope, owners) = self.scope_and_owners(context).await?;
        if cancellation.is_cancelled() {
            return Err(ProtocolError::RpcError {
                code: 408,
                message: "RPC_CANCELLED".into(),
            });
        }
        let removed = if request.unregister_current_device {
            if request.token_type != 0
                || !request.token.is_empty()
                || !request.other_uids.is_empty()
                || request.expected_version.is_some()
            {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "DEVICE_TOKEN_REQUEST_INVALID".into(),
                });
            }
            self.service
                .unregister_current_device(&*self.endpoint_repository, scope)
                .await
        } else {
            self.service
                .unregister(
                    &*self.endpoint_repository,
                    scope,
                    Self::unregistration_request(request),
                    Some(&owners),
                )
                .await
        }
        .map_err(map_unregistration_error)?;
        tracing::debug!(
            method = "account.unregisterDevice",
            user_id = context.user_id(),
            removed,
            duration_ms = started.elapsed().as_millis() as u64,
            "device-token unregistration adapter completed"
        );
        Ok(AccountUnregisterDeviceResponse { result: removed }.encode_to_vec())
    }
}

impl RpcHandler for DeviceTokenHandlers {
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "device-token handlers require asynchronous dispatch".into(),
        ))
    }

    fn supports_async_dispatch(&self) -> bool {
        true
    }

    fn handle_async<'a>(
        &'a self,
        context: &'a RpcContext,
        params: &'a [u8],
        cancellation: RpcCancellationToken,
    ) -> RpcHandlerFuture<'a> {
        Box::pin(async move {
            match self.method {
                DeviceTokenRpcMethod::Register => {
                    self.register(context, params, &cancellation).await
                }
                DeviceTokenRpcMethod::Unregister => {
                    self.unregister(context, params, &cancellation).await
                }
            }
        })
    }

    fn method_id(&self) -> i32 {
        self.method.method_id()
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

fn map_registration_validation_error(error: DevicePushRegistrationError) -> ProtocolError {
    match error {
        DevicePushRegistrationError::InvalidScope(message) => {
            ProtocolError::RpcError { code: 401, message }
        }
        DevicePushRegistrationError::OwnerProofMismatch
        | DevicePushRegistrationError::InvalidOtherUid(_) => ProtocolError::RpcError {
            code: 403,
            message: "DEVICE_TOKEN_OWNER_PROOF_INVALID".into(),
        },
        DevicePushRegistrationError::ExpectedVersionRequired => ProtocolError::RpcError {
            code: 409,
            message: "DEVICE_TOKEN_EXPECTED_VERSION_REQUIRED".into(),
        },
        DevicePushRegistrationError::MissingSameDeviceProof => ProtocolError::RpcError {
            code: 501,
            message: "DEVICE_TOKEN_OWNER_AUTHORITY_NOT_READY".into(),
        },
        DevicePushRegistrationError::SecretKeyUnavailable => ProtocolError::RpcError {
            code: 503,
            message: "DEVICE_TOKEN_KEY_UNAVAILABLE".into(),
        },
        DevicePushRegistrationError::UnsupportedTokenType(_) => ProtocolError::RpcError {
            code: 501,
            message: "DEVICE_TOKEN_TYPE_UNSUPPORTED".into(),
        },
        DevicePushRegistrationError::EmptyToken
        | DevicePushRegistrationError::InvalidFcmSandbox
        | DevicePushRegistrationError::InvalidHarmonyEndpoint
        | DevicePushRegistrationError::InvalidSecretForApns => ProtocolError::RpcError {
            code: 400,
            message: "DEVICE_TOKEN_REQUEST_INVALID".into(),
        },
    }
}

fn map_registration_persistence_error(
    error: crate::services::device_token_registration::DevicePushRegistrationPersistenceError,
) -> ProtocolError {
    use crate::services::device_token_registration::DevicePushRegistrationPersistenceError;
    match error {
        DevicePushRegistrationPersistenceError::Validation(error) => {
            map_registration_validation_error(error)
        }
        DevicePushRegistrationPersistenceError::Envelope(error) => match error {
            DeviceTokenEnvelopeError::KeyUnavailable => ProtocolError::RpcError {
                code: 503,
                message: "DEVICE_TOKEN_KEY_UNAVAILABLE".into(),
            },
            _ => ProtocolError::InternalError("device-token envelope failed".into()),
        },
        DevicePushRegistrationPersistenceError::Repository(error) => map_repository_error(error),
    }
}

fn map_unregistration_error(error: DevicePushUnregistrationError) -> ProtocolError {
    match error {
        DevicePushUnregistrationError::Validation(error) => {
            map_registration_validation_error(error)
        }
        DevicePushUnregistrationError::AmbiguousEndpoint => ProtocolError::RpcError {
            code: 409,
            message: "DEVICE_TOKEN_ENDPOINT_AMBIGUOUS".into(),
        },
        DevicePushUnregistrationError::Repository(error) => map_repository_error(error),
    }
}

fn map_repository_error(error: RepositoryError) -> ProtocolError {
    match error {
        RepositoryError::Validation(message) => ProtocolError::RpcError { code: 409, message },
        RepositoryError::Configuration(message) => ProtocolError::RpcError { code: 503, message },
        RepositoryError::Connection(_) | RepositoryError::Query(_) => ProtocolError::RpcError {
            code: 503,
            message: "DEVICE_TOKEN_ENDPOINT_STORE_UNAVAILABLE".into(),
        },
        RepositoryError::NotFound(message) => ProtocolError::RpcError { code: 404, message },
        other => ProtocolError::InternalError(other.to_string()),
    }
}

fn map_owner_authority_repository_error(error: RepositoryError) -> ProtocolError {
    tracing::error!(error = %error, "device-token owner authority repository failed");
    ProtocolError::RpcError {
        code: 503,
        message: "DEVICE_TOKEN_OWNER_AUTHORITY_UNAVAILABLE".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use chrono::{Duration as ChronoDuration, Utc};
    use sha2::Digest;
    use std::collections::{BTreeSet, HashMap};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use crate::messaging::gateway::rate_limiter::{RateLimitConfig, RateLimiter};
    use crate::messaging::gateway::GatewayAuditLogger;
    use crate::repository::{
        DeviceTokenEndpoint, DeviceTokenEndpointKey, DeviceTokenEndpointOutboxEntity,
        DeviceTokenOwnerRelation, RegisterDeviceTokenEndpoint,
    };
    use crate::services::device_token_envelope::DeviceTokenEnvelopeKeyError;

    type RecordedUnregisterRequest = (
        DeviceTokenEndpointKey,
        DeviceTokenOwnerRelation,
        BTreeSet<DeviceTokenOwnerRelation>,
        Option<u64>,
    );

    #[derive(Default)]
    struct RecordingEndpointRepository {
        registration: Mutex<Option<RegisterDeviceTokenEndpoint>>,
        endpoint: Mutex<Option<DeviceTokenEndpoint>>,
        unregister_request: Mutex<Option<RecordedUnregisterRequest>>,
    }

    #[async_trait]
    impl DeviceTokenEndpointRepository for RecordingEndpointRepository {
        async fn register(
            &self,
            request: RegisterDeviceTokenEndpoint,
        ) -> Result<DeviceTokenEndpoint, RepositoryError> {
            request.validate().map_err(RepositoryError::Validation)?;
            *self
                .registration
                .lock()
                .expect("endpoint registration lock") = Some(request.clone());
            Ok(DeviceTokenEndpoint {
                key: request.key,
                encrypted_token: request.encrypted_token,
                token_key_version: request.token_key_version,
                encrypted_secret: request.encrypted_secret,
                secret_key_version: request.secret_key_version,
                no_muted: request.no_muted,
                owner_snapshot: request.owner_snapshot,
                version: 9,
                created_at: Utc::now(),
                updated_at: Utc::now(),
            })
        }

        async fn register_for_device(
            &self,
            request: RegisterDeviceTokenEndpoint,
        ) -> Result<DeviceTokenEndpoint, RepositoryError> {
            self.register(request).await
        }

        async fn unregister(
            &self,
            key: &DeviceTokenEndpointKey,
            caller: DeviceTokenOwnerRelation,
            owner_snapshot: BTreeSet<DeviceTokenOwnerRelation>,
            expected_version: Option<u64>,
        ) -> Result<bool, RepositoryError> {
            *self
                .unregister_request
                .lock()
                .expect("unregister request lock") =
                Some((key.clone(), caller, owner_snapshot, expected_version));
            Ok(true)
        }

        async fn find(
            &self,
            _key: &DeviceTokenEndpointKey,
        ) -> Result<Option<DeviceTokenEndpoint>, RepositoryError> {
            Ok(self.endpoint.lock().expect("endpoint lock").clone())
        }

        async fn list_outbox(
            &self,
            _key: &DeviceTokenEndpointKey,
        ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, RepositoryError> {
            Err(RepositoryError::Configuration(
                "outbox is not used by the registration contract".into(),
            ))
        }

        async fn list_for_owner(
            &self,
            _scope: &crate::repository::DeviceTokenEndpointOwnerScope,
        ) -> Result<Vec<DeviceTokenEndpoint>, RepositoryError> {
            Ok(self
                .endpoint
                .lock()
                .expect("endpoint lock")
                .clone()
                .into_iter()
                .collect())
        }
    }

    struct TestKeyProvider;

    impl DeviceTokenEnvelopeKeyProvider for TestKeyProvider {
        fn current_key(&self) -> Result<(u32, [u8; 32]), DeviceTokenEnvelopeKeyError> {
            Ok((1, [0x11; 32]))
        }

        fn resolve_key(&self, key_version: u32) -> Result<[u8; 32], DeviceTokenEnvelopeKeyError> {
            (key_version == 1)
                .then_some([0x11; 32])
                .ok_or(DeviceTokenEnvelopeKeyError::Unavailable)
        }
    }

    struct StaticOwnerAuthority {
        scope: ServerIssuedDevicePushOwnerScope,
    }

    #[async_trait]
    impl DevicePushOwnerAuthority for StaticOwnerAuthority {
        async fn issue_scope(
            &self,
            _context: &RpcContext,
        ) -> ProtocolResult<ServerIssuedDevicePushOwnerScope> {
            Ok(self.scope.clone())
        }
    }

    struct CountingOwnerAuthority {
        scope: ServerIssuedDevicePushOwnerScope,
        issued_scopes: AtomicUsize,
    }

    #[async_trait]
    impl DevicePushOwnerAuthority for CountingOwnerAuthority {
        async fn issue_scope(
            &self,
            _context: &RpcContext,
        ) -> ProtocolResult<ServerIssuedDevicePushOwnerScope> {
            self.issued_scopes.fetch_add(1, Ordering::SeqCst);
            Ok(self.scope.clone())
        }
    }

    struct CancellingOwnerAuthority {
        scope: ServerIssuedDevicePushOwnerScope,
        cancellation: RpcCancellationToken,
    }

    #[async_trait]
    impl DevicePushOwnerAuthority for CancellingOwnerAuthority {
        async fn issue_scope(
            &self,
            _context: &RpcContext,
        ) -> ProtocolResult<ServerIssuedDevicePushOwnerScope> {
            self.cancellation.cancel();
            Ok(self.scope.clone())
        }
    }

    #[derive(Default)]
    struct FakeAuthSessions {
        sessions: std::sync::Mutex<HashMap<Uuid, crate::repository::AuthRefreshSessionEntity>>,
        fail_current_lookup: std::sync::atomic::AtomicBool,
    }

    #[async_trait]
    impl AuthRefreshSessionRepository for FakeAuthSessions {
        async fn upsert(
            &self,
            _session: crate::repository::NewAuthRefreshSessionEntity,
        ) -> Result<crate::repository::AuthRefreshSessionEntity, RepositoryError> {
            unreachable!("owner authority test does not write sessions")
        }

        async fn touch(&self, _token_hash: &str) -> Result<bool, RepositoryError> {
            unreachable!("owner authority test does not touch sessions")
        }

        async fn revoke_by_hash(&self, _token_hash: &str) -> Result<bool, RepositoryError> {
            unreachable!("owner authority test does not revoke sessions")
        }

        async fn revoke_for_user(&self, _user_id: i64) -> Result<usize, RepositoryError> {
            unreachable!("owner authority test does not revoke sessions")
        }

        async fn find_active_by_scope(
            &self,
            scope: &AuthSessionScope,
        ) -> Result<Option<crate::repository::AuthRefreshSessionEntity>, RepositoryError> {
            if self
                .fail_current_lookup
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                return Err(RepositoryError::Connection(
                    "authorization session store unavailable".into(),
                ));
            }
            let now = Utc::now();
            Ok(self
                .sessions
                .lock()
                .expect("session lock")
                .values()
                .find(|session| {
                    session.tenant_id == scope.tenant_id
                        && session.app_id == scope.app_id
                        && session.user_id == scope.user_id
                        && session.device_id == scope.device_id
                        && session.protocol_session_id == scope.protocol_session_id
                        && session.auth_session_id == scope.auth_session_id
                        && session.revoked_at.is_none()
                        && session.expires_at > now
                })
                .cloned())
        }

        async fn validate_active(&self, scope: &AuthSessionScope) -> Result<bool, RepositoryError> {
            Ok(self.find_active_by_scope(scope).await?.is_some())
        }

        async fn revoke_current_session(
            &self,
            _scope: &AuthSessionScope,
            _reason: &str,
        ) -> Result<bool, RepositoryError> {
            unreachable!("owner authority test does not revoke sessions")
        }

        async fn get_by_token_prefix(
            &self,
            _token_prefix: &str,
        ) -> Result<Option<crate::repository::AuthRefreshSessionEntity>, RepositoryError> {
            unreachable!("owner authority test does not resolve token prefixes")
        }

        async fn list(
            &self,
            filter: AuthRefreshSessionFilter,
            pagination: Pagination,
        ) -> Result<
            crate::repository::PagedResult<crate::repository::AuthRefreshSessionEntity>,
            RepositoryError,
        > {
            let mut sessions: Vec<_> = self
                .sessions
                .lock()
                .expect("session lock")
                .values()
                .filter(|session| {
                    filter.tenant_id.is_none_or(|id| session.tenant_id == id)
                        && filter.app_id.is_none_or(|id| session.app_id == id)
                        && filter.device_id.is_none_or(|id| session.device_id == id)
                        && filter.active.is_none_or(|active| {
                            active
                                == (session.revoked_at.is_none() && session.expires_at > Utc::now())
                        })
                })
                .cloned()
                .collect();
            sessions.sort_by_key(|session| session.user_id);
            let total = sessions.len() as i64;
            let offset = pagination.offset() as usize;
            let items = sessions
                .into_iter()
                .skip(offset)
                .take(pagination.page_size as usize)
                .collect();
            Ok(crate::repository::PagedResult::new(
                items,
                total,
                &pagination,
            ))
        }
    }

    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    fn auth_session(
        tenant_id: Uuid,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        protocol_session_id: i64,
        auth_session_id: Uuid,
        expires_at: chrono::DateTime<Utc>,
        revoked_at: Option<chrono::DateTime<Utc>>,
    ) -> crate::repository::AuthRefreshSessionEntity {
        crate::repository::AuthRefreshSessionEntity {
            tenant_id,
            app_id,
            user_id,
            device_id,
            protocol_session_id,
            auth_session_id,
            token_hash: format!("hash-{user_id}"),
            token_prefix: format!("prefix-{user_id}"),
            user_agent: None,
            platform_id: None,
            ip: None,
            created_at: Utc::now(),
            last_seen_at: Utc::now(),
            expires_at,
            revoked_at,
        }
    }

    #[tokio::test]
    async fn authority_issues_only_active_same_device_owner_scope() {
        let tenant_id = Uuid::new_v4();
        let current_auth = Uuid::new_v4();
        let repository = Arc::new(FakeAuthSessions::default());
        repository.sessions.lock().expect("session lock").extend([
            (
                current_auth,
                auth_session(
                    tenant_id,
                    7,
                    10,
                    44,
                    55,
                    current_auth,
                    Utc::now() + ChronoDuration::hours(1),
                    None,
                ),
            ),
            (
                Uuid::new_v4(),
                auth_session(
                    tenant_id,
                    7,
                    20,
                    44,
                    56,
                    Uuid::new_v4(),
                    Utc::now() + ChronoDuration::hours(1),
                    None,
                ),
            ),
            (
                Uuid::new_v4(),
                auth_session(
                    tenant_id,
                    8,
                    30,
                    44,
                    57,
                    Uuid::new_v4(),
                    Utc::now() + ChronoDuration::hours(1),
                    None,
                ),
            ),
            (
                Uuid::new_v4(),
                auth_session(
                    tenant_id,
                    7,
                    40,
                    45,
                    58,
                    Uuid::new_v4(),
                    Utc::now() + ChronoDuration::hours(1),
                    None,
                ),
            ),
            (
                Uuid::new_v4(),
                auth_session(
                    tenant_id,
                    7,
                    50,
                    44,
                    59,
                    Uuid::new_v4(),
                    Utc::now() + ChronoDuration::hours(1),
                    Some(Utc::now()),
                ),
            ),
        ]);
        let authority = AuthSessionDevicePushOwnerAuthority::new(repository);
        let context = RpcContext::builder()
            .connection_id("owner-authority-test".into())
            .session_id(55)
            .device_id(44)
            .user_id(Some(10))
            .app_id(Some(7))
            .auth_session_id(Some(current_auth.to_string()))
            .tenant_id(Some(tenant_id.to_string()))
            .request_id(1)
            .method_id(ApiMethodId::ApiAccountRegisterdevice as i32)
            .build();

        let scope = authority
            .issue_scope(&context)
            .await
            .expect("active session should issue owner scope");
        let owners = ServerVerifiedDevicePushOwners::from_authenticated_context(&context, &scope)
            .expect("issued scope should bind to context");
        assert_eq!(owners.user_ids(), &[20]);
    }

    #[tokio::test]
    async fn authority_fails_closed_when_current_session_lookup_is_unavailable() {
        let tenant_id = Uuid::new_v4();
        let repository = Arc::new(FakeAuthSessions::default());
        repository
            .fail_current_lookup
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let authority = AuthSessionDevicePushOwnerAuthority::new(repository);
        let context = RpcContext::builder()
            .connection_id("owner-authority-unavailable-test".into())
            .session_id(55)
            .device_id(44)
            .user_id(Some(10))
            .app_id(Some(7))
            .auth_session_id(Some(Uuid::new_v4().to_string()))
            .tenant_id(Some(tenant_id.to_string()))
            .request_id(1)
            .method_id(ApiMethodId::ApiAccountRegisterdevice as i32)
            .build();

        let error = authority
            .issue_scope(&context)
            .await
            .expect_err("an unavailable current-session lookup must not issue owner scope");
        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 503, message }
                if message == "DEVICE_TOKEN_OWNER_AUTHORITY_UNAVAILABLE"
        ));
    }

    #[tokio::test]
    async fn should_return_persisted_version_and_forward_protocol_cas_when_registering() {
        // given
        let tenant_id = Uuid::new_v4();
        let repository = Arc::new(RecordingEndpointRepository::default());
        let owner_authority = Arc::new(StaticOwnerAuthority {
            scope: ServerIssuedDevicePushOwnerScope::from_server(tenant_id, 7, 10, 44, vec![20])
                .expect("server-owned same-device scope"),
        });
        let handler = DeviceTokenHandlers::new(
            DeviceTokenRpcMethod::Register,
            repository.clone(),
            Arc::new(TestKeyProvider),
            crate::messaging::tenant_app_scope::test_support::mappings(true),
            owner_authority,
        );
        let context = RpcContext::builder()
            .connection_id("device-token-register-contract".into())
            .session_id(55)
            .device_id(44)
            .user_id(Some(10))
            .app_id(Some(7))
            .auth_session_id(Some(Uuid::new_v4().to_string()))
            .tenant_id(Some(tenant_id.to_string()))
            .request_id(1)
            .method_id(ApiMethodId::ApiAccountRegisterdevice as i32)
            .build();
        let request = AccountRegisterDeviceRequest {
            no_muted: Some(true),
            token_type: 2,
            token: "opaque-device-token".into(),
            app_sandbox: false,
            secret: Vec::new(),
            other_uids: vec![20],
            expected_version: Some(6),
            ..Default::default()
        };

        // when
        let response = handler
            .handle_async(
                &context,
                &request.encode_to_vec(),
                RpcCancellationToken::default(),
            )
            .await
            .expect("registered endpoint response");

        // then
        let response = AccountRegisterDeviceResponse::decode(response.as_slice())
            .expect("protobuf registration response");
        assert!(response.result);
        assert_eq!(response.endpoint_version, Some(9));
        let registration = repository
            .registration
            .lock()
            .expect("endpoint registration lock")
            .clone()
            .expect("endpoint registration");
        assert_eq!(registration.expected_version, Some(6));
        assert_eq!(
            registration.owner_snapshot,
            BTreeSet::from([
                DeviceTokenOwnerRelation {
                    user_id: 10,
                    device_id: 44,
                },
                DeviceTokenOwnerRelation {
                    user_id: 20,
                    device_id: 44,
                },
            ])
        );
    }

    #[tokio::test]
    async fn should_forward_protocol_cas_when_unregistering_current_owner() {
        // given
        let tenant_id = Uuid::new_v4();
        let caller = DeviceTokenOwnerRelation {
            user_id: 10,
            device_id: 44,
        };
        let sibling = DeviceTokenOwnerRelation {
            user_id: 20,
            device_id: 44,
        };
        let key = DeviceTokenEndpointKey {
            tenant_id,
            app_id: 7,
            token_type: 2,
            app_sandbox: false,
            token_hash: format!("{:x}", sha2::Sha256::digest(b"opaque-device-token")),
        };
        let repository = Arc::new(RecordingEndpointRepository {
            endpoint: Mutex::new(Some(DeviceTokenEndpoint {
                key: key.clone(),
                encrypted_token: vec![1],
                token_key_version: 7,
                encrypted_secret: None,
                secret_key_version: None,
                no_muted: false,
                owner_snapshot: BTreeSet::from([caller, sibling]),
                version: 7,
                created_at: Utc::now(),
                updated_at: Utc::now(),
            })),
            ..Default::default()
        });
        let owner_authority = Arc::new(StaticOwnerAuthority {
            scope: ServerIssuedDevicePushOwnerScope::from_server(tenant_id, 7, 10, 44, vec![20])
                .expect("server-owned same-device scope"),
        });
        let handler = DeviceTokenHandlers::new(
            DeviceTokenRpcMethod::Unregister,
            repository.clone(),
            Arc::new(TestKeyProvider),
            crate::messaging::tenant_app_scope::test_support::mappings(true),
            owner_authority,
        );
        let context = RpcContext::builder()
            .connection_id("device-token-unregister-contract".into())
            .session_id(55)
            .device_id(44)
            .user_id(Some(10))
            .app_id(Some(7))
            .auth_session_id(Some(Uuid::new_v4().to_string()))
            .tenant_id(Some(tenant_id.to_string()))
            .request_id(1)
            .method_id(ApiMethodId::ApiAccountUnregisterdevice as i32)
            .build();
        let request = AccountUnregisterDeviceRequest {
            token_type: 2,
            token: "opaque-device-token".into(),
            other_uids: vec![20],
            expected_version: Some(7),
            ..Default::default()
        };

        // when
        let response = handler
            .handle_async(
                &context,
                &request.encode_to_vec(),
                RpcCancellationToken::default(),
            )
            .await
            .expect("unregistration response");

        // then
        let response = AccountUnregisterDeviceResponse::decode(response.as_slice())
            .expect("protobuf unregistration response");
        assert!(response.result);
        let unregister = repository
            .unregister_request
            .lock()
            .expect("recording repository lock")
            .clone()
            .expect("unregistration request");
        assert_eq!(
            unregister,
            (key, caller, BTreeSet::from([caller, sibling]), Some(7))
        );
    }

    #[tokio::test]
    async fn should_not_persist_when_registration_is_cancelled() {
        // given
        let tenant_id = Uuid::new_v4();
        let repository = Arc::new(RecordingEndpointRepository::default());
        let owner_authority = Arc::new(CountingOwnerAuthority {
            scope: ServerIssuedDevicePushOwnerScope::from_server(tenant_id, 7, 10, 44, Vec::new())
                .expect("server-owned same-device scope"),
            issued_scopes: AtomicUsize::new(0),
        });
        let handler = DeviceTokenHandlers::new(
            DeviceTokenRpcMethod::Register,
            repository.clone(),
            Arc::new(TestKeyProvider),
            crate::messaging::tenant_app_scope::test_support::mappings(true),
            owner_authority.clone(),
        );
        let context = RpcContext::builder()
            .connection_id("device-token-cancel-contract".into())
            .session_id(55)
            .device_id(44)
            .user_id(Some(10))
            .app_id(Some(7))
            .auth_session_id(Some(Uuid::new_v4().to_string()))
            .tenant_id(Some(tenant_id.to_string()))
            .request_id(1)
            .method_id(ApiMethodId::ApiAccountRegisterdevice as i32)
            .build();
        let request = AccountRegisterDeviceRequest {
            no_muted: None,
            token_type: 2,
            token: "opaque-device-token".into(),
            app_sandbox: false,
            secret: Vec::new(),
            other_uids: Vec::new(),
            expected_version: None,
            ..Default::default()
        };
        let cancellation = RpcCancellationToken::default();
        cancellation.cancel();

        // when
        let error = handler
            .handle_async(&context, &request.encode_to_vec(), cancellation)
            .await
            .expect_err("cancelled registration must not persist");

        // then
        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 408, message } if message == "RPC_CANCELLED"
        ));
        assert!(repository
            .registration
            .lock()
            .expect("endpoint registration lock")
            .is_none());
        assert_eq!(owner_authority.issued_scopes.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn should_not_issue_owner_scope_when_unregistration_is_cancelled() {
        // given
        let tenant_id = Uuid::new_v4();
        let repository = Arc::new(RecordingEndpointRepository::default());
        let owner_authority = Arc::new(CountingOwnerAuthority {
            scope: ServerIssuedDevicePushOwnerScope::from_server(tenant_id, 7, 10, 44, Vec::new())
                .expect("server-owned same-device scope"),
            issued_scopes: AtomicUsize::new(0),
        });
        let handler = DeviceTokenHandlers::new(
            DeviceTokenRpcMethod::Unregister,
            repository,
            Arc::new(TestKeyProvider),
            crate::messaging::tenant_app_scope::test_support::mappings(true),
            owner_authority.clone(),
        );
        let context = RpcContext::builder()
            .connection_id("device-token-unregister-cancel-contract".into())
            .session_id(55)
            .device_id(44)
            .user_id(Some(10))
            .app_id(Some(7))
            .auth_session_id(Some(Uuid::new_v4().to_string()))
            .tenant_id(Some(tenant_id.to_string()))
            .request_id(1)
            .method_id(ApiMethodId::ApiAccountUnregisterdevice as i32)
            .build();
        let request = AccountUnregisterDeviceRequest {
            token_type: 2,
            token: "opaque-device-token".into(),
            other_uids: Vec::new(),
            expected_version: None,
            ..Default::default()
        };
        let cancellation = RpcCancellationToken::default();
        cancellation.cancel();

        // when
        let error = handler
            .handle_async(&context, &request.encode_to_vec(), cancellation)
            .await
            .expect_err("cancelled unregistration must not issue an owner scope");

        // then
        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 408, message } if message == "RPC_CANCELLED"
        ));
        assert_eq!(owner_authority.issued_scopes.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn should_not_persist_when_registration_is_cancelled_during_owner_scope_lookup() {
        // given
        let tenant_id = Uuid::new_v4();
        let repository = Arc::new(RecordingEndpointRepository::default());
        let cancellation = RpcCancellationToken::default();
        let handler = DeviceTokenHandlers::new(
            DeviceTokenRpcMethod::Register,
            repository.clone(),
            Arc::new(TestKeyProvider),
            crate::messaging::tenant_app_scope::test_support::mappings(true),
            Arc::new(CancellingOwnerAuthority {
                scope: ServerIssuedDevicePushOwnerScope::from_server(
                    tenant_id,
                    7,
                    10,
                    44,
                    Vec::new(),
                )
                .expect("server-owned same-device scope"),
                cancellation: cancellation.clone(),
            }),
        );
        let context = RpcContext::builder()
            .connection_id("device-token-register-midflight-cancel-contract".into())
            .session_id(55)
            .device_id(44)
            .user_id(Some(10))
            .app_id(Some(7))
            .auth_session_id(Some(Uuid::new_v4().to_string()))
            .tenant_id(Some(tenant_id.to_string()))
            .request_id(1)
            .method_id(ApiMethodId::ApiAccountRegisterdevice as i32)
            .build();
        let request = AccountRegisterDeviceRequest {
            no_muted: None,
            token_type: 2,
            token: "opaque-device-token".into(),
            app_sandbox: false,
            secret: Vec::new(),
            other_uids: Vec::new(),
            expected_version: None,
            ..Default::default()
        };

        // when
        let error = handler
            .handle_async(&context, &request.encode_to_vec(), cancellation)
            .await
            .expect_err("mid-flight cancellation must stop registration before persistence");

        // then
        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 408, message } if message == "RPC_CANCELLED"
        ));
        assert!(repository
            .registration
            .lock()
            .expect("endpoint registration lock")
            .is_none());
    }

    #[tokio::test]
    async fn should_reject_malformed_registration_before_owner_scope_lookup() {
        // given
        let tenant_id = Uuid::new_v4();
        let owner_authority = Arc::new(CountingOwnerAuthority {
            scope: ServerIssuedDevicePushOwnerScope::from_server(tenant_id, 7, 10, 44, Vec::new())
                .expect("server-owned same-device scope"),
            issued_scopes: AtomicUsize::new(0),
        });
        let handler = DeviceTokenHandlers::new(
            DeviceTokenRpcMethod::Register,
            Arc::new(RecordingEndpointRepository::default()),
            Arc::new(TestKeyProvider),
            crate::messaging::tenant_app_scope::test_support::mappings(true),
            owner_authority.clone(),
        );
        let context = RpcContext::builder()
            .connection_id("device-token-malformed-request-contract".into())
            .session_id(55)
            .device_id(44)
            .user_id(Some(10))
            .app_id(Some(7))
            .auth_session_id(Some(Uuid::new_v4().to_string()))
            .tenant_id(Some(tenant_id.to_string()))
            .request_id(1)
            .method_id(ApiMethodId::ApiAccountRegisterdevice as i32)
            .build();

        // when
        let error = handler
            .handle_async(&context, &[0xff], RpcCancellationToken::default())
            .await
            .expect_err("malformed protobuf must be rejected");

        // then
        assert!(matches!(error, ProtocolError::DecodingError(_)));
        assert_eq!(owner_authority.issued_scopes.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn should_reject_malformed_unregistration_before_owner_scope_lookup() {
        // given
        let tenant_id = Uuid::new_v4();
        let owner_authority = Arc::new(CountingOwnerAuthority {
            scope: ServerIssuedDevicePushOwnerScope::from_server(tenant_id, 7, 10, 44, Vec::new())
                .expect("server-owned same-device scope"),
            issued_scopes: AtomicUsize::new(0),
        });
        let handler = DeviceTokenHandlers::new(
            DeviceTokenRpcMethod::Unregister,
            Arc::new(RecordingEndpointRepository::default()),
            Arc::new(TestKeyProvider),
            crate::messaging::tenant_app_scope::test_support::mappings(true),
            owner_authority.clone(),
        );
        let context = RpcContext::builder()
            .connection_id("device-token-malformed-unregistration-contract".into())
            .session_id(55)
            .device_id(44)
            .user_id(Some(10))
            .app_id(Some(7))
            .auth_session_id(Some(Uuid::new_v4().to_string()))
            .tenant_id(Some(tenant_id.to_string()))
            .request_id(1)
            .method_id(ApiMethodId::ApiAccountUnregisterdevice as i32)
            .build();

        // when
        let error = handler
            .handle_async(&context, &[0xff], RpcCancellationToken::default())
            .await
            .expect_err("malformed protobuf must be rejected");

        // then
        assert!(matches!(error, ProtocolError::DecodingError(_)));
        assert_eq!(owner_authority.issued_scopes.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn should_not_unregister_when_cancellation_arrives_during_owner_scope_lookup() {
        // given
        let tenant_id = Uuid::new_v4();
        let cancellation = RpcCancellationToken::default();
        let handler = DeviceTokenHandlers::new(
            DeviceTokenRpcMethod::Unregister,
            Arc::new(RecordingEndpointRepository::default()),
            Arc::new(TestKeyProvider),
            crate::messaging::tenant_app_scope::test_support::mappings(true),
            Arc::new(CancellingOwnerAuthority {
                scope: ServerIssuedDevicePushOwnerScope::from_server(
                    tenant_id,
                    7,
                    10,
                    44,
                    Vec::new(),
                )
                .expect("server-owned same-device scope"),
                cancellation: cancellation.clone(),
            }),
        );
        let context = RpcContext::builder()
            .connection_id("device-token-unregister-midflight-cancel-contract".into())
            .session_id(55)
            .device_id(44)
            .user_id(Some(10))
            .app_id(Some(7))
            .auth_session_id(Some(Uuid::new_v4().to_string()))
            .tenant_id(Some(tenant_id.to_string()))
            .request_id(1)
            .method_id(ApiMethodId::ApiAccountUnregisterdevice as i32)
            .build();
        let request = AccountUnregisterDeviceRequest {
            token_type: 2,
            token: "opaque-device-token".into(),
            other_uids: Vec::new(),
            expected_version: None,
            ..Default::default()
        };

        // when
        let error = handler
            .handle_async(&context, &request.encode_to_vec(), cancellation)
            .await
            .expect_err("mid-flight cancellation must stop unregistration before persistence");

        // then
        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 408, message } if message == "RPC_CANCELLED"
        ));
    }

    #[test]
    fn protobuf_registration_fields_are_normalized_without_token_logging() {
        let request = AccountRegisterDeviceRequest {
            no_muted: Some(true),
            token_type: 2,
            token: "opaque-token".to_string(),
            app_sandbox: false,
            secret: vec![1, 2, 3],
            other_uids: vec![7, 8],
            expected_version: None,
            ..Default::default()
        };

        assert_eq!(
            DeviceTokenHandlers::registration_request(request),
            DevicePushRegistrationRequest {
                token_type: 2,
                token: "opaque-token".to_string(),
                app_sandbox: false,
                secret: vec![1, 2, 3],
                no_muted: true,
                other_uids: vec![7, 8],
                expected_version: None,
            }
        );
    }

    #[test]
    fn should_register_authenticated_mutating_device_token_routes() {
        let tenant_id = Uuid::new_v4();
        let scope = ServerIssuedDevicePushOwnerScope::from_server(tenant_id, 7, 10, 44, vec![20])
            .expect("server-owned same-device scope");
        let mut registry = MethodRegistry::new(
            Arc::new(RateLimiter::new(RateLimitConfig::default())),
            Arc::new(GatewayAuditLogger::new()),
        );

        register_device_token_handlers(
            &mut registry,
            Arc::new(RecordingEndpointRepository::default()),
            Arc::new(TestKeyProvider),
            crate::messaging::tenant_app_scope::test_support::mappings(true),
            Arc::new(StaticOwnerAuthority { scope }),
        );

        for (method_id, name) in [
            (
                ApiMethodId::ApiAccountRegisterdevice as i32,
                "account.registerDevice",
            ),
            (
                ApiMethodId::ApiAccountUnregisterdevice as i32,
                "account.unregisterDevice",
            ),
        ] {
            let meta = registry
                .get_meta(method_id)
                .expect("registered device-token route");
            assert_eq!(meta.name, name);
            assert!(meta.requires_auth);
            assert!(meta.mutating);
        }
    }

    #[test]
    fn should_keep_device_token_routes_unregistered_when_key_provider_is_unavailable() {
        let tenant_id = Uuid::new_v4();
        let scope = ServerIssuedDevicePushOwnerScope::from_server(tenant_id, 7, 10, 44, vec![20])
            .expect("server-owned same-device scope");
        let mut registry = MethodRegistry::new(
            Arc::new(RateLimiter::new(RateLimitConfig::default())),
            Arc::new(GatewayAuditLogger::new()),
        );

        register_device_token_handlers(
            &mut registry,
            Arc::new(RecordingEndpointRepository::default()),
            Arc::new(crate::services::UnavailableDeviceTokenEnvelopeKeyProvider),
            crate::messaging::tenant_app_scope::test_support::mappings(true),
            Arc::new(StaticOwnerAuthority { scope }),
        );

        assert!(registry
            .get_meta(ApiMethodId::ApiAccountRegisterdevice as i32)
            .is_none());
        assert!(registry
            .get_meta(ApiMethodId::ApiAccountUnregisterdevice as i32)
            .is_none());
    }

    #[test]
    fn protobuf_unregistration_fields_are_normalized() {
        let request = AccountUnregisterDeviceRequest {
            token_type: 1,
            token: "opaque-token".to_string(),
            other_uids: vec![9],
            expected_version: None,
            ..Default::default()
        };

        assert_eq!(
            DeviceTokenHandlers::unregistration_request(request),
            DevicePushUnregistrationRequest {
                token_type: 1,
                token: "opaque-token".to_string(),
                other_uids: vec![9],
                expected_version: None,
            }
        );
    }

    #[test]
    fn should_preserve_protocol_expected_version_when_normalizing_registration() {
        // given
        let request = AccountRegisterDeviceRequest {
            no_muted: Some(false),
            token_type: 2,
            token: "opaque-token".to_string(),
            app_sandbox: false,
            secret: Vec::new(),
            other_uids: Vec::new(),
            expected_version: Some(7),
            ..Default::default()
        };

        // when
        let normalized = DeviceTokenHandlers::registration_request(request);

        // then
        assert_eq!(normalized.expected_version, Some(7));
    }

    #[test]
    fn should_preserve_protocol_expected_version_when_normalizing_unregistration() {
        // given
        let request = AccountUnregisterDeviceRequest {
            token_type: 1,
            token: "opaque-token".to_string(),
            other_uids: Vec::new(),
            expected_version: Some(9),
            ..Default::default()
        };

        // when
        let normalized = DeviceTokenHandlers::unregistration_request(request);

        // then
        assert_eq!(normalized.expected_version, Some(9));
    }

    #[test]
    fn owner_proof_mismatch_is_forbidden() {
        let error =
            map_registration_validation_error(DevicePushRegistrationError::OwnerProofMismatch);
        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 403, message }
                if message == "DEVICE_TOKEN_OWNER_PROOF_INVALID"
        ));
    }

    #[test]
    fn unavailable_key_is_service_unavailable() {
        let error = map_registration_persistence_error(
            crate::services::device_token_registration::DevicePushRegistrationPersistenceError::Envelope(
                DeviceTokenEnvelopeError::KeyUnavailable,
            ),
        );
        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 503, message }
                if message == "DEVICE_TOKEN_KEY_UNAVAILABLE"
        ));
    }

    #[test]
    fn missing_expected_version_is_a_conflict() {
        let error =
            map_registration_validation_error(DevicePushRegistrationError::ExpectedVersionRequired);
        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 409, message }
                if message == "DEVICE_TOKEN_EXPECTED_VERSION_REQUIRED"
        ));
    }

    #[test]
    fn missing_owner_authority_stays_explicitly_unimplemented() {
        let error =
            map_registration_validation_error(DevicePushRegistrationError::MissingSameDeviceProof);
        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 501, message }
                if message == "DEVICE_TOKEN_OWNER_AUTHORITY_NOT_READY"
        ));
    }

    #[test]
    fn unsupported_device_token_type_stays_explicitly_unimplemented() {
        let error =
            map_registration_validation_error(DevicePushRegistrationError::UnsupportedTokenType(3));
        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 501, message }
                if message == "DEVICE_TOKEN_TYPE_UNSUPPORTED"
        ));
    }

    #[test]
    fn endpoint_repository_connection_failure_is_service_unavailable() {
        let error = map_registration_persistence_error(
            crate::services::device_token_registration::DevicePushRegistrationPersistenceError::Repository(
                RepositoryError::Connection("endpoint store unavailable".into()),
            ),
        );

        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 503, message }
                if message == "DEVICE_TOKEN_ENDPOINT_STORE_UNAVAILABLE"
        ));
    }

    #[test]
    fn endpoint_repository_query_failure_is_service_unavailable() {
        let error = map_registration_persistence_error(
            crate::services::device_token_registration::DevicePushRegistrationPersistenceError::Repository(
                RepositoryError::Query("endpoint query failed".into()),
            ),
        );

        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 503, message }
                if message == "DEVICE_TOKEN_ENDPOINT_STORE_UNAVAILABLE"
        ));
    }
}

/// Assembles scoped PostgreSQL token handlers for acceptance of the native RPC path.
#[cfg(feature = "diesel-backend")]
pub fn register_postgres_device_token_handlers(
    registry: &mut MethodRegistry,
    pool: crate::db::DbPool,
    key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
) -> bool {
    register_postgres_device_token_handlers_with_probe(registry, pool, key_provider, None, true)
}

/// Shares the PostgreSQL scope and owner lookup between the gateway and acceptance fixtures.
#[cfg(feature = "diesel-backend")]
fn register_postgres_device_token_handlers_with_probe(
    registry: &mut MethodRegistry,
    pool: crate::db::DbPool,
    key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
    platform: Option<Arc<dyn DevicePushOwnerAuthority>>,
    probe_key: bool,
) -> bool {
    use crate::repository::diesel_impl::{
        DieselDeviceTokenEndpointRepository, DieselTenantAppMappingRepository,
    };

    register_device_token_handlers_with_probe(
        registry,
        Arc::new(DieselDeviceTokenEndpointRepository::new(pool.clone())),
        key_provider,
        Arc::new(DieselTenantAppMappingRepository::new(pool.clone())),
        Arc::new(DevicePushOwnerAuthorities {
            legacy: Arc::new(PostgresDevicePushOwnerAuthority { pool }),
            platform,
        }),
        probe_key,
    )
}

/// Derives same-device owner evidence from active Scylla authorization scopes.
#[cfg(feature = "scylla-backend")]
struct ScyllaDevicePushOwnerAuthority {
    sessions: crate::repository::scylla_impl::ScyllaAuthRefreshSessionRepository,
}

#[cfg(feature = "scylla-backend")]
#[async_trait]
impl DevicePushOwnerAuthority for ScyllaDevicePushOwnerAuthority {
    /// Resolve the caller and sibling accounts without using the management session listing.
    async fn issue_scope(
        &self,
        context: &RpcContext,
    ) -> ProtocolResult<ServerIssuedDevicePushOwnerScope> {
        let scope = auth_session_scope_from_context(context)?;
        let owners = self
            .sessions
            .active_device_push_owner_ids(&scope)
            .await
            .map_err(map_owner_authority_repository_error)?
            .ok_or_else(|| {
                ProtocolError::AuthenticationFailed("authorization session inactive".into())
            })?;
        ServerIssuedDevicePushOwnerScope::from_server(
            scope.tenant_id,
            scope.app_id,
            scope.user_id,
            scope.device_id,
            owners,
        )
        .map_err(map_registration_validation_error)
    }
}

/// Assembles native Scylla device-token handlers for Wire2 acceptance.
#[cfg(feature = "scylla-backend")]
pub fn register_scylla_device_token_handlers(
    registry: &mut MethodRegistry,
    session: Arc<scylla::client::session::Session>,
    key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
) -> bool {
    register_scylla_device_token_handlers_with_probe(registry, session, key_provider, None, true)
}

/// Shares the ScyllaDB scope and owner lookup between the gateway and acceptance fixtures.
#[cfg(feature = "scylla-backend")]
fn register_scylla_device_token_handlers_with_probe(
    registry: &mut MethodRegistry,
    session: Arc<scylla::client::session::Session>,
    key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
    platform: Option<Arc<dyn DevicePushOwnerAuthority>>,
    probe_key: bool,
) -> bool {
    use crate::repository::scylla_impl::{
        ScyllaAuthRefreshSessionRepository, ScyllaDeviceTokenEndpointRepository,
        ScyllaTenantAppMappingRepository,
    };
    register_device_token_handlers_with_probe(
        registry,
        Arc::new(ScyllaDeviceTokenEndpointRepository::new(session.clone())),
        key_provider,
        Arc::new(ScyllaTenantAppMappingRepository::new(session.clone())),
        Arc::new(DevicePushOwnerAuthorities {
            legacy: Arc::new(ScyllaDevicePushOwnerAuthority {
                sessions: ScyllaAuthRefreshSessionRepository::new(session),
            }),
            platform,
        }),
        probe_key,
    )
}
