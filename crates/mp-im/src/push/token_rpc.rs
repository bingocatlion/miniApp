//! Wire2 Account handlers for authenticated device-token lifecycle operations.

use super::endpoint_contract::EndpointStoreError;
use super::token_envelope::{DeviceTokenEnvelopeError, DeviceTokenEnvelopeKeyProvider};
use super::token_registration::{
    DevicePushRegistrationError, DevicePushRegistrationPersistenceError,
    DevicePushRegistrationRequest, DevicePushUnregistrationError, DevicePushUnregistrationRequest,
    DeviceTokenMutations, DeviceTokenRegistrationService, ServerIssuedDevicePushOwnerScope,
    ServerVerifiedDevicePushOwners,
};
use crate::protocol::auth_scope::auth_session_scope_from_context;
use async_trait::async_trait;
use im_protocol::protocol::{
    AccountRegisterDeviceRequest, AccountRegisterDeviceResponse, AccountUnregisterDeviceRequest,
    AccountUnregisterDeviceResponse, ApiMethodId,
};
use im_protocol::server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use mp_kernel::im_push::DevicePushTokenScope;
use prost::Message;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(feature = "postgres")]
use crate::protocol::platform_auth::{PlatformSessionAuthenticator, PlatformSessionScope};

/// Authentication-owned source of same-device owner evidence.
///
/// Implementations must derive the scope from the authenticated session, not
/// from the request payload.
#[async_trait]
pub trait DevicePushOwnerAuthority: Send + Sync {
    /// Issues owner evidence for one authenticated connection.
    async fn issue_scope(
        &self,
        context: &RpcContext,
    ) -> ProtocolResult<ServerIssuedDevicePushOwnerScope>;
}

/// The two public Account endpoint mutations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceTokenRpcMethod {
    Register,
    Unregister,
}

/// Issues device-owner evidence from the current platform Wire2 authorization.
#[cfg(feature = "postgres")]
pub struct PlatformPushOwnerAuthority(PlatformSessionAuthenticator);

#[cfg(feature = "postgres")]
impl PlatformPushOwnerAuthority {
    /// Uses the same scoped authority as the gateway's online authorization recheck.
    pub fn new(authority: PlatformSessionAuthenticator) -> Self {
        Self(authority)
    }
}

#[cfg(feature = "postgres")]
#[async_trait]
impl DevicePushOwnerAuthority for PlatformPushOwnerAuthority {
    /// Validates the live authorization and proves the current account on this device.
    async fn issue_scope(
        &self,
        context: &RpcContext,
    ) -> ProtocolResult<ServerIssuedDevicePushOwnerScope> {
        let platform = context.platform_session().ok_or_else(|| {
            ProtocolError::AuthenticationFailed("platform authorization session required".into())
        })?;
        let scope = auth_session_scope_from_context(context)?;
        self.0
            .check_scoped_authority(
                PlatformSessionScope {
                    tenant_id: scope.tenant_id,
                    app_id: scope.app_id,
                    user_id: scope.user_id,
                    device_id: scope.device_id,
                    protocol_session_id: scope.protocol_session_id,
                    auth_session_id: platform.authorization_id,
                },
                platform.device_session_id,
                platform.expires_at_us,
            )
            .await
            .map_err(|status| {
                if status.code == im_protocol::wire2::control::error_code::UNAVAILABLE {
                    ProtocolError::RpcError {
                        code: 503,
                        message: "PLATFORM_IM_AUTHORITY_UNAVAILABLE".into(),
                    }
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

/// Installs both platform-authenticated device-token operations on a PostgreSQL gateway.
#[cfg(feature = "postgres")]
pub fn register_postgres_device_token_handlers(
    rpc: &mut im_protocol::server::rpc::RpcServer,
    pool: crate::envelope::rpc::PgPool,
    authority: PlatformSessionAuthenticator,
    key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
) {
    let repository: Arc<dyn DeviceTokenMutations<Error = EndpointStoreError>> =
        Arc::new(super::postgres_endpoints::PostgresDeviceTokenEndpoints::new(pool));
    let owners: Arc<dyn DevicePushOwnerAuthority> =
        Arc::new(PlatformPushOwnerAuthority::new(authority));
    for method in [
        DeviceTokenRpcMethod::Register,
        DeviceTokenRpcMethod::Unregister,
    ] {
        rpc.register_handler(Box::new(DeviceTokenHandlers::new(
            method,
            Arc::clone(&repository),
            Arc::clone(&key_provider),
            Arc::clone(&owners),
            map_endpoint_store_error,
        )));
    }
}

impl DeviceTokenRpcMethod {
    /// Returns the stable Wire2 method number.
    pub fn method_id(self) -> i32 {
        match self {
            Self::Register => ApiMethodId::ApiAccountRegisterdevice as i32,
            Self::Unregister => ApiMethodId::ApiAccountUnregisterdevice as i32,
        }
    }
}

/// Typed Account RPC backed by the native endpoint mutation service.
pub struct DeviceTokenHandlers<E> {
    method: DeviceTokenRpcMethod,
    service: DeviceTokenRegistrationService,
    endpoint_repository: Arc<dyn DeviceTokenMutations<Error = E>>,
    key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
    owner_authority: Arc<dyn DevicePushOwnerAuthority>,
    map_repository_error: fn(E) -> ProtocolError,
}

impl<E> DeviceTokenHandlers<E>
where
    E: From<EndpointStoreError> + std::error::Error + Send + Sync + 'static,
{
    /// Construct the adapter without registering either public RPC.
    pub fn new(
        method: DeviceTokenRpcMethod,
        endpoint_repository: Arc<dyn DeviceTokenMutations<Error = E>>,
        key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
        owner_authority: Arc<dyn DevicePushOwnerAuthority>,
        map_repository_error: fn(E) -> ProtocolError,
    ) -> Self {
        Self {
            method,
            service: DeviceTokenRegistrationService::new(),
            endpoint_repository,
            key_provider,
            owner_authority,
            map_repository_error,
        }
    }

    /// Normalizes optional Wire2 registration fields.
    pub fn registration_request(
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

    /// Converts the single-endpoint removal selector.
    pub fn unregistration_request(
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
        .map_err(|error| map_registration_persistence_error(error, self.map_repository_error))?;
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
                .map_err(self.map_repository_error)?;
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
        .map_err(|error| map_unregistration_error(error, self.map_repository_error))?;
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

impl<E> RpcHandler for DeviceTokenHandlers<E>
where
    E: From<EndpointStoreError> + std::error::Error + Send + Sync + 'static,
{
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

/// Translates validation rejections without including endpoint material.
pub fn map_registration_validation_error(error: DevicePushRegistrationError) -> ProtocolError {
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

/// Maps an envelope, validation or repository failure to the Wire2 contract.
pub fn map_registration_persistence_error<E>(
    error: DevicePushRegistrationPersistenceError<E>,
    map_repository_error: fn(E) -> ProtocolError,
) -> ProtocolError {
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

fn map_unregistration_error<E>(
    error: DevicePushUnregistrationError<E>,
    map_repository_error: fn(E) -> ProtocolError,
) -> ProtocolError {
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

#[cfg(feature = "postgres")]
fn map_endpoint_store_error(error: EndpointStoreError) -> ProtocolError {
    match error {
        EndpointStoreError::Validation(message) => ProtocolError::RpcError { code: 409, message },
        EndpointStoreError::Configuration(message) => {
            ProtocolError::RpcError { code: 503, message }
        }
        EndpointStoreError::Connection(_) | EndpointStoreError::Query(_) => {
            ProtocolError::RpcError {
                code: 503,
                message: "DEVICE_TOKEN_ENDPOINT_STORE_UNAVAILABLE".into(),
            }
        }
        EndpointStoreError::NotFound(message) => ProtocolError::RpcError { code: 404, message },
        other => ProtocolError::InternalError(other.to_string()),
    }
}
