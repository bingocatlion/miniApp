//! Device-token provider policy shared by future registration and delivery paths.

use crate::repository::{
    AuthRefreshSessionRepository, DevicePushProvider, DevicePushTokenScope, DeviceTokenEndpoint,
    DeviceTokenEndpointKey, DeviceTokenEndpointOwnerScope, DeviceTokenEndpointRepository,
    DeviceTokenOwnerRelation, RegisterDeviceTokenEndpoint, RepositoryError,
};
use crate::services::device_token_envelope::{
    self, DeviceTokenEnvelopeContext, DeviceTokenEnvelopeError, DeviceTokenEnvelopeKeyProvider,
    DeviceTokenMaterialKind,
};
use im_protocol::rpc_context::RpcContext;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::collections::HashSet;
use thiserror::Error;
use uuid::Uuid;

/// `account.registerDevice` token type for Huawei Push Kit.
pub const HARMONY_TOKEN_TYPE: i32 = 13;

/// Normalized provider mode for a supported device-token registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DevicePushRegistrationMode {
    pub provider: DevicePushProvider,
    pub app_sandbox: bool,
    pub no_muted: bool,
    pub accepts_secret: bool,
    pub apns_voip: bool,
}

/// Provider-policy rejection that a future RPC handler can map without inspecting text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevicePushRegistrationError {
    InvalidScope(String),
    EmptyToken,
    InvalidOtherUid(i64),
    MissingSameDeviceProof,
    OwnerProofMismatch,
    /// A mutation of an existing endpoint must be fenced by its current version.
    ExpectedVersionRequired,
    InvalidFcmSandbox,
    InvalidSecretForApns,
    InvalidHarmonyEndpoint,
    SecretKeyUnavailable,
    UnsupportedTokenType(i32),
}

/// Persistence failures returned after request normalization.
#[derive(Debug, Error)]
pub enum DevicePushRegistrationPersistenceError {
    #[error("device-token registration rejected: {0:?}")]
    Validation(DevicePushRegistrationError),
    #[error("device-token material envelope failed: {0}")]
    Envelope(#[from] DeviceTokenEnvelopeError),
    #[error("device-token endpoint persistence failed: {0}")]
    Repository(#[from] RepositoryError),
}

/// Persistence failures returned after a server-scoped device-token removal.
#[derive(Debug, Error)]
pub enum DevicePushUnregistrationError {
    #[error("device-token unregister rejected: {0:?}")]
    Validation(DevicePushRegistrationError),
    #[error("device-token unregister found ambiguous endpoint matches")]
    AmbiguousEndpoint,
    #[error("device-token endpoint persistence failed: {0}")]
    Repository(#[from] RepositoryError),
}

/// Wire fields accepted by the device-token registration boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevicePushRegistrationRequest {
    pub token_type: i32,
    pub token: String,
    pub app_sandbox: bool,
    pub secret: Vec<u8>,
    pub no_muted: bool,
    pub other_uids: Vec<i64>,
    pub expected_version: Option<u64>,
}

/// Wire fields accepted by the device-token removal boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevicePushUnregistrationRequest {
    pub token_type: i32,
    pub token: String,
    pub other_uids: Vec<i64>,
    pub expected_version: Option<u64>,
}

/// Server-verified same-device owner evidence supplied by the authentication boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerVerifiedDevicePushOwners {
    user_ids: Vec<i64>,
}

/// Server-issued owner scope that can be bound to one authenticated RPC context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerIssuedDevicePushOwnerScope {
    tenant_id: Uuid,
    app_id: i64,
    user_id: i64,
    device_id: i64,
    same_device_user_ids: Vec<i64>,
}

impl ServerIssuedDevicePushOwnerScope {
    /// Build an owner scope from an authentication-owned same-device proof.
    pub(crate) fn from_server(
        tenant_id: Uuid,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        same_device_user_ids: Vec<i64>,
    ) -> Result<Self, DevicePushRegistrationError> {
        if tenant_id.is_nil() {
            return Err(DevicePushRegistrationError::InvalidScope(
                "tenant_id must not be nil".into(),
            ));
        }
        if app_id <= 0 {
            return Err(DevicePushRegistrationError::InvalidScope(
                "app_id must be positive".into(),
            ));
        }
        if user_id <= 0 || device_id <= 0 {
            return Err(DevicePushRegistrationError::InvalidScope(
                "authenticated owner ids must be positive".into(),
            ));
        }
        let verified = ServerVerifiedDevicePushOwners::from_authority(same_device_user_ids)?;
        if verified.user_ids.contains(&user_id) {
            return Err(DevicePushRegistrationError::InvalidOtherUid(user_id));
        }
        Ok(Self {
            tenant_id,
            app_id,
            user_id,
            device_id,
            same_device_user_ids: verified.user_ids,
        })
    }
}

impl ServerVerifiedDevicePushOwners {
    /// Build owner evidence only after the authentication boundary has verified
    /// each user is authorized on the caller's device.
    pub(crate) fn from_authority(
        mut user_ids: Vec<i64>,
    ) -> Result<Self, DevicePushRegistrationError> {
        let mut seen = HashSet::with_capacity(user_ids.len());
        for user_id in &user_ids {
            if *user_id <= 0 || !seen.insert(*user_id) {
                return Err(DevicePushRegistrationError::InvalidOtherUid(*user_id));
            }
        }
        user_ids.sort_unstable();
        Ok(Self { user_ids })
    }

    /// Bind server-issued owner evidence to the authenticated RPC context.
    pub fn from_authenticated_context(
        context: &RpcContext,
        scope: &ServerIssuedDevicePushOwnerScope,
    ) -> Result<Self, DevicePushRegistrationError> {
        let has_auth_session = context
            .auth_session_id()
            .is_some_and(|session_id| !session_id.trim().is_empty());
        if !context.is_authenticated() || !has_auth_session {
            return Err(DevicePushRegistrationError::InvalidScope(
                "authenticated RPC context is required".into(),
            ));
        }
        if context.user_id() != Some(scope.user_id) {
            return Err(DevicePushRegistrationError::InvalidScope(
                "owner scope user_id does not match authenticated context".into(),
            ));
        }
        if context.device_id() != scope.device_id {
            return Err(DevicePushRegistrationError::InvalidScope(
                "owner scope device_id does not match authenticated context".into(),
            ));
        }
        if context.app_id() != Some(scope.app_id) {
            return Err(DevicePushRegistrationError::InvalidScope(
                "owner scope app_id does not match authenticated context".into(),
            ));
        }
        let context_tenant = context
            .tenant_id()
            .ok_or_else(|| {
                DevicePushRegistrationError::InvalidScope("tenant_id is required".into())
            })
            .and_then(|value| {
                Uuid::parse_str(value).map_err(|_| {
                    DevicePushRegistrationError::InvalidScope("tenant_id must be a UUID".into())
                })
            })?;
        if context_tenant != scope.tenant_id {
            return Err(DevicePushRegistrationError::InvalidScope(
                "owner scope tenant_id does not match authenticated context".into(),
            ));
        }
        Self::from_authority(scope.same_device_user_ids.clone())
    }

    /// Return the normalized same-device user ids proved by the server.
    pub fn user_ids(&self) -> &[i64] {
        &self.user_ids
    }
}

/// Normalized registration data ready for a future persistence transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedDevicePushRegistration {
    pub scope: DevicePushTokenScope,
    pub mode: DevicePushRegistrationMode,
    pub token_hash: String,
    pub other_uids: Vec<i64>,
}

/// Pure normalization boundary for public device-token registration.
#[derive(Debug, Default, Clone, Copy)]
pub struct DeviceTokenRegistrationService;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RegistrationMode {
    Endpoint,
    Device,
    VerifiedHost,
}

impl DeviceTokenRegistrationService {
    /// Construct the stateless normalization service.
    pub fn new() -> Self {
        Self
    }

    /// Normalize a server-scoped registration before any persistence side effect.
    pub fn prepare(
        &self,
        scope: DevicePushTokenScope,
        request: DevicePushRegistrationRequest,
        verified_owners: Option<&ServerVerifiedDevicePushOwners>,
    ) -> Result<PreparedDevicePushRegistration, DevicePushRegistrationError> {
        self.prepare_internal(scope, request, verified_owners, true)
    }

    /// Persist a server-scoped endpoint registration using encrypted material.
    pub async fn register<R, K>(
        &self,
        repository: &R,
        key_provider: &K,
        scope: DevicePushTokenScope,
        request: DevicePushRegistrationRequest,
        verified_owners: Option<&ServerVerifiedDevicePushOwners>,
    ) -> Result<DeviceTokenEndpoint, DevicePushRegistrationPersistenceError>
    where
        R: DeviceTokenEndpointRepository + ?Sized,
        K: DeviceTokenEnvelopeKeyProvider + ?Sized,
    {
        self.register_with_replacement(
            repository,
            key_provider,
            scope,
            request,
            verified_owners,
            RegistrationMode::Endpoint,
        )
        .await
    }

    /// Persists a registration and retires older bindings in the authenticated device slot.
    pub async fn register_for_device<R, K>(
        &self,
        repository: &R,
        key_provider: &K,
        scope: DevicePushTokenScope,
        request: DevicePushRegistrationRequest,
        verified_owners: Option<&ServerVerifiedDevicePushOwners>,
    ) -> Result<DeviceTokenEndpoint, DevicePushRegistrationPersistenceError>
    where
        R: DeviceTokenEndpointRepository + ?Sized,
        K: DeviceTokenEnvelopeKeyProvider + ?Sized,
    {
        self.register_with_replacement(
            repository,
            key_provider,
            scope,
            request,
            verified_owners,
            RegistrationMode::Device,
        )
        .await
    }

    /// Updates the device slot using only active same-device accounts established by the server.
    pub(crate) async fn register_for_verified_host<R, K>(
        &self,
        repository: &R,
        key_provider: &K,
        scope: DevicePushTokenScope,
        mut request: DevicePushRegistrationRequest,
        verified_owners: &ServerVerifiedDevicePushOwners,
    ) -> Result<DeviceTokenEndpoint, DevicePushRegistrationPersistenceError>
    where
        R: DeviceTokenEndpointRepository + ?Sized,
        K: DeviceTokenEnvelopeKeyProvider + ?Sized,
    {
        if !request.other_uids.is_empty() {
            return Err(DevicePushRegistrationPersistenceError::Validation(
                DevicePushRegistrationError::OwnerProofMismatch,
            ));
        }
        request.other_uids = verified_owners.user_ids.clone();
        self.register_with_replacement(
            repository,
            key_provider,
            scope,
            request,
            Some(verified_owners),
            RegistrationMode::VerifiedHost,
        )
        .await
    }

    /// Reuses encrypted endpoint material and CAS across both registration paths.
    async fn register_with_replacement<R, K>(
        &self,
        repository: &R,
        key_provider: &K,
        scope: DevicePushTokenScope,
        request: DevicePushRegistrationRequest,
        verified_owners: Option<&ServerVerifiedDevicePushOwners>,
        mode: RegistrationMode,
    ) -> Result<DeviceTokenEndpoint, DevicePushRegistrationPersistenceError>
    where
        R: DeviceTokenEndpointRepository + ?Sized,
        K: DeviceTokenEnvelopeKeyProvider + ?Sized,
    {
        let replace_for_device = mode != RegistrationMode::Endpoint;
        let mut expected_version = request.expected_version;
        let prepared = self
            .prepare_internal(scope.clone(), request.clone(), verified_owners, false)
            .map_err(DevicePushRegistrationPersistenceError::Validation)?;
        let caller = DeviceTokenOwnerRelation {
            user_id: scope.user_id,
            device_id: scope.device_id,
        };
        let mut owner_snapshot = BTreeSet::from([caller]);
        if let Some(verified_owners) = verified_owners {
            owner_snapshot.extend(verified_owners.user_ids.iter().copied().map(|user_id| {
                DeviceTokenOwnerRelation {
                    user_id,
                    device_id: scope.device_id,
                }
            }));
        }
        let key = DeviceTokenEndpointKey {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            token_type: request.token_type,
            app_sandbox: request.app_sandbox,
            token_hash: prepared.token_hash.clone(),
        };
        let context = DeviceTokenEnvelopeContext {
            scope,
            token_type: request.token_type,
            app_sandbox: request.app_sandbox,
            token_hash: prepared.token_hash,
        };
        if let Some(existing) = repository.find(&key).await? {
            if mode == RegistrationMode::VerifiedHost
                && expected_version.is_none()
                && !existing.owner_snapshot.is_empty()
                && existing
                    .owner_snapshot
                    .iter()
                    .all(|owner| owner.device_id == caller.device_id)
            {
                expected_version = Some(existing.version);
            }
            if expected_version.is_none_or(|version| version == existing.version)
                && existing.no_muted == prepared.mode.no_muted
                && existing.owner_snapshot == owner_snapshot
            {
                let stored_token = device_token_envelope::open_async(
                    key_provider,
                    &context,
                    DeviceTokenMaterialKind::Token,
                    &existing.encrypted_token,
                )
                .await?;
                let stored_secret = match existing.encrypted_secret.as_deref() {
                    Some(envelope) => Some(
                        device_token_envelope::open_async(
                            key_provider,
                            &context,
                            DeviceTokenMaterialKind::Secret,
                            envelope,
                        )
                        .await?,
                    ),
                    None => None,
                };
                if stored_token == request.token.as_bytes()
                    && stored_secret.as_deref()
                        == (!request.secret.is_empty()).then_some(request.secret.as_slice())
                {
                    if !replace_for_device {
                        return Ok(existing);
                    }
                    return Ok(repository
                        .register_for_device(RegisterDeviceTokenEndpoint {
                            key: existing.key,
                            encrypted_token: existing.encrypted_token,
                            token_key_version: existing.token_key_version,
                            encrypted_secret: existing.encrypted_secret,
                            secret_key_version: existing.secret_key_version,
                            no_muted: existing.no_muted,
                            caller,
                            owner_snapshot,
                            expected_version: Some(existing.version),
                        })
                        .await?);
                }
            }
            if expected_version.is_none() {
                return Err(DevicePushRegistrationPersistenceError::Validation(
                    DevicePushRegistrationError::ExpectedVersionRequired,
                ));
            }
        }
        let sealed_token = device_token_envelope::seal_with_key_version_async(
            key_provider,
            &context,
            DeviceTokenMaterialKind::Token,
            request.token.as_bytes(),
        )
        .await?;
        let sealed_secret = if request.secret.is_empty() {
            None
        } else {
            Some(
                device_token_envelope::seal_with_key_version_async(
                    key_provider,
                    &context,
                    DeviceTokenMaterialKind::Secret,
                    &request.secret,
                )
                .await?,
            )
        };
        let (encrypted_secret, secret_key_version) = match sealed_secret {
            Some(sealed) => (Some(sealed.envelope), Some(sealed.key_version)),
            None => (None, None),
        };
        let registration = RegisterDeviceTokenEndpoint {
            key,
            encrypted_token: sealed_token.envelope,
            token_key_version: sealed_token.key_version,
            encrypted_secret,
            secret_key_version,
            no_muted: prepared.mode.no_muted,
            caller,
            owner_snapshot,
            expected_version,
        };
        let endpoint = if replace_for_device {
            repository.register_for_device(registration).await?
        } else {
            repository.register(registration).await?
        };
        Ok(endpoint)
    }

    /// Removes sibling relationships that ceased to be authorized during registration.
    /// Uses the committed endpoint version so a concurrent slot mutation remains authoritative.
    pub(crate) async fn prune_inactive_siblings<R>(
        &self,
        repository: &R,
        mut endpoint: DeviceTokenEndpoint,
        scope: DevicePushTokenScope,
        current_owners: &ServerVerifiedDevicePushOwners,
    ) -> Result<DeviceTokenEndpoint, RepositoryError>
    where
        R: DeviceTokenEndpointRepository + ?Sized,
    {
        let stale: Vec<_> = endpoint
            .owner_snapshot
            .iter()
            .copied()
            .filter(|owner| {
                owner.device_id == scope.device_id
                    && owner.user_id != scope.user_id
                    && current_owners
                        .user_ids
                        .binary_search(&owner.user_id)
                        .is_err()
            })
            .collect();
        for owner in stale {
            if !endpoint.owner_snapshot.contains(&owner) {
                continue;
            }
            repository
                .unregister(
                    &endpoint.key,
                    owner,
                    endpoint.owner_snapshot,
                    Some(endpoint.version),
                )
                .await?;
            endpoint = repository.find(&endpoint.key).await?.ok_or_else(|| {
                RepositoryError::Validation("device-token registration was superseded".into())
            })?;
        }
        Ok(endpoint)
    }

    /// Removes each current endpoint relation for the authenticated account/device.
    /// Each write is fenced against rotations. A retry lists the remaining relations again.
    pub(crate) async fn unregister_current_device<R>(
        &self,
        repository: &R,
        scope: DevicePushTokenScope,
    ) -> Result<bool, DevicePushUnregistrationError>
    where
        R: DeviceTokenEndpointRepository + ?Sized,
    {
        self.unregister_device_relations(repository, None, scope)
            .await
    }

    /// Replays deferred cleanup only while the logged-out account still has no active device session.
    pub(crate) async fn recover_device_logout(
        &self,
        repository: &dyn DeviceTokenEndpointRepository,
        sessions: &dyn AuthRefreshSessionRepository,
        scope: DevicePushTokenScope,
    ) -> Result<bool, DevicePushUnregistrationError> {
        self.unregister_device_relations(repository, Some(sessions), scope)
            .await
    }

    /// Uses the endpoint version read before the replacement-login check to fence the removal.
    async fn unregister_device_relations<R>(
        &self,
        repository: &R,
        sessions: Option<&dyn AuthRefreshSessionRepository>,
        scope: DevicePushTokenScope,
    ) -> Result<bool, DevicePushUnregistrationError>
    where
        R: DeviceTokenEndpointRepository + ?Sized,
    {
        scope.validate().map_err(|error| {
            DevicePushUnregistrationError::Validation(DevicePushRegistrationError::InvalidScope(
                error,
            ))
        })?;
        let owner_scope = DeviceTokenEndpointOwnerScope {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            owner: DeviceTokenOwnerRelation {
                user_id: scope.user_id,
                device_id: scope.device_id,
            },
        };
        let mut removed = false;
        for endpoint in repository.list_for_owner(&owner_scope).await? {
            if endpoint.key.tenant_id != owner_scope.tenant_id
                || endpoint.key.app_id != owner_scope.app_id
                || !endpoint.owner_snapshot.contains(&owner_scope.owner)
            {
                return Err(RepositoryError::Internal(
                    "device-token owner index scope mismatch".into(),
                )
                .into());
            }
            if let Some(sessions) = sessions {
                if sessions.has_active_device_owner(&scope).await? {
                    break;
                }
            }
            removed |= repository
                .unregister(
                    &endpoint.key,
                    owner_scope.owner,
                    endpoint.owner_snapshot,
                    Some(endpoint.version),
                )
                .await?;
        }
        Ok(removed)
    }

    /// Remove only the authenticated caller relation from one physical endpoint.
    pub async fn unregister<R>(
        &self,
        repository: &R,
        scope: DevicePushTokenScope,
        request: DevicePushUnregistrationRequest,
        verified_owners: Option<&ServerVerifiedDevicePushOwners>,
    ) -> Result<bool, DevicePushUnregistrationError>
    where
        R: DeviceTokenEndpointRepository + ?Sized,
    {
        scope
            .validate()
            .map_err(DevicePushRegistrationError::InvalidScope)
            .map_err(DevicePushUnregistrationError::Validation)?;
        let Some(verified_owners) = verified_owners else {
            return Err(DevicePushUnregistrationError::Validation(
                DevicePushRegistrationError::MissingSameDeviceProof,
            ));
        };
        if request.token.trim().is_empty() {
            return Err(DevicePushUnregistrationError::Validation(
                DevicePushRegistrationError::EmptyToken,
            ));
        }
        if !matches!(request.token_type, 1 | 2 | 9 | HARMONY_TOKEN_TYPE) {
            return Err(DevicePushUnregistrationError::Validation(
                DevicePushRegistrationError::UnsupportedTokenType(request.token_type),
            ));
        }

        let mut other_uids = HashSet::with_capacity(request.other_uids.len());
        for user_id in &request.other_uids {
            if *user_id <= 0 || !other_uids.insert(*user_id) || *user_id == scope.user_id {
                return Err(DevicePushUnregistrationError::Validation(
                    DevicePushRegistrationError::InvalidOtherUid(*user_id),
                ));
            }
        }
        let mut other_uids = request.other_uids;
        other_uids.sort_unstable();
        if other_uids != verified_owners.user_ids {
            return Err(DevicePushUnregistrationError::Validation(
                DevicePushRegistrationError::OwnerProofMismatch,
            ));
        }

        let caller = DeviceTokenOwnerRelation {
            user_id: scope.user_id,
            device_id: scope.device_id,
        };
        let owner_scope = DeviceTokenEndpointOwnerScope {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            owner: caller,
        };
        let token_hash = format!("{:x}", Sha256::digest(request.token.as_bytes()));
        let mut matching_endpoints = repository
            .list_for_owner(&owner_scope)
            .await?
            .into_iter()
            .filter(|endpoint| {
                endpoint.key.tenant_id == scope.tenant_id
                    && endpoint.key.app_id == scope.app_id
                    && endpoint.key.token_type == request.token_type
                    && endpoint.key.token_hash == token_hash
                    && endpoint.owner_snapshot.contains(&caller)
            });
        let Some(endpoint) = matching_endpoints.next() else {
            return Ok(false);
        };
        if matching_endpoints.next().is_some() {
            return Err(DevicePushUnregistrationError::AmbiguousEndpoint);
        }
        if request.expected_version.is_none() {
            return Err(DevicePushUnregistrationError::Validation(
                DevicePushRegistrationError::ExpectedVersionRequired,
            ));
        }

        repository
            .unregister(
                &endpoint.key,
                caller,
                endpoint.owner_snapshot,
                request.expected_version,
            )
            .await
            .map_err(DevicePushUnregistrationError::Repository)
    }

    fn prepare_internal(
        &self,
        scope: DevicePushTokenScope,
        request: DevicePushRegistrationRequest,
        verified_owners: Option<&ServerVerifiedDevicePushOwners>,
        reject_unavailable_secret: bool,
    ) -> Result<PreparedDevicePushRegistration, DevicePushRegistrationError> {
        scope
            .validate()
            .map_err(DevicePushRegistrationError::InvalidScope)?;

        let Some(verified_owners) = verified_owners else {
            return Err(DevicePushRegistrationError::MissingSameDeviceProof);
        };

        if request.token.trim().is_empty() {
            return Err(DevicePushRegistrationError::EmptyToken);
        }

        let mut owner_ids = HashSet::with_capacity(request.other_uids.len());
        for user_id in &request.other_uids {
            if *user_id <= 0 || !owner_ids.insert(*user_id) || *user_id == scope.user_id {
                return Err(DevicePushRegistrationError::InvalidOtherUid(*user_id));
            }
        }

        let mut normalized_other_uids = request.other_uids;
        normalized_other_uids.sort_unstable();
        if normalized_other_uids != verified_owners.user_ids {
            return Err(DevicePushRegistrationError::OwnerProofMismatch);
        }

        let mode = resolve_device_push_registration_mode(
            request.token_type,
            request.app_sandbox,
            &request.secret,
            request.no_muted,
        )?;

        if reject_unavailable_secret && !request.secret.is_empty() {
            return Err(DevicePushRegistrationError::SecretKeyUnavailable);
        }

        let token_hash = format!("{:x}", Sha256::digest(request.token.as_bytes()));

        Ok(PreparedDevicePushRegistration {
            scope,
            mode,
            token_hash,
            other_uids: normalized_other_uids,
        })
    }
}

/// Resolve protocol metadata into a provider mode.
pub fn resolve_device_push_registration_mode(
    token_type: i32,
    app_sandbox: bool,
    secret: &[u8],
    no_muted: bool,
) -> Result<DevicePushRegistrationMode, DevicePushRegistrationError> {
    if token_type == HARMONY_TOKEN_TYPE {
        if app_sandbox || !secret.is_empty() {
            return Err(DevicePushRegistrationError::InvalidHarmonyEndpoint);
        }
        return Ok(DevicePushRegistrationMode {
            provider: DevicePushProvider::Harmony,
            app_sandbox,
            no_muted,
            accepts_secret: false,
            apns_voip: false,
        });
    }
    if token_type == 2 && app_sandbox {
        return Err(DevicePushRegistrationError::InvalidFcmSandbox);
    }

    if token_type == 1 && !secret.is_empty() {
        return Err(DevicePushRegistrationError::InvalidSecretForApns);
    }

    if token_type == 2 && !app_sandbox {
        return Ok(DevicePushRegistrationMode {
            provider: DevicePushProvider::Fcm,
            app_sandbox,
            no_muted,
            accepts_secret: true,
            apns_voip: false,
        });
    }

    if token_type == 1 {
        return Ok(DevicePushRegistrationMode {
            provider: DevicePushProvider::Apns,
            app_sandbox,
            no_muted,
            accepts_secret: false,
            apns_voip: false,
        });
    }

    if token_type == 9 {
        return Ok(DevicePushRegistrationMode {
            provider: DevicePushProvider::Apns,
            app_sandbox,
            no_muted,
            accepts_secret: true,
            apns_voip: true,
        });
    }

    Err(DevicePushRegistrationError::UnsupportedTokenType(
        token_type,
    ))
}

#[cfg(all(test, feature = "diesel-backend"))]
mod native_service_tests {
    use super::*;
    #[cfg(feature = "diesel-backend")]
    use crate::db::DbConnection;
    #[cfg(feature = "diesel-backend")]
    use crate::repository::diesel_impl::DieselDeviceTokenEndpointRepository;
    use crate::repository::{
        DeviceTokenEndpointOutboxKind, DeviceTokenEndpointRepository, DeviceTokenOwnerRelation,
    };
    use crate::services::device_token_envelope::{
        self, DeviceTokenEnvelopeContext, DeviceTokenEnvelopeKeyError,
        DeviceTokenEnvelopeKeyProvider, DeviceTokenMaterialKind,
    };
    #[cfg(feature = "diesel-backend")]
    use diesel::r2d2::{ConnectionManager, Pool};
    use futures_util::future::join_all;
    use std::collections::BTreeSet;
    #[cfg(feature = "diesel-backend")]
    use std::process::Command;
    use uuid::Uuid;

    const NATIVE_SQL_SERVICE_RESTART_TENANT_ENV: &str =
        "DEVICE_TOKEN_NATIVE_SQL_SERVICE_RESTART_TENANT";

    #[derive(Clone, Copy)]
    pub(super) struct TestKeyProvider;

    impl DeviceTokenEnvelopeKeyProvider for TestKeyProvider {
        fn current_key(&self) -> Result<(u32, [u8; 32]), DeviceTokenEnvelopeKeyError> {
            Ok((7, [0x11; 32]))
        }

        fn resolve_key(&self, key_version: u32) -> Result<[u8; 32], DeviceTokenEnvelopeKeyError> {
            (key_version == 7)
                .then_some([0x11; 32])
                .ok_or(DeviceTokenEnvelopeKeyError::Unavailable)
        }
    }

    #[cfg(feature = "diesel-backend")]
    fn repository() -> DieselDeviceTokenEndpointRepository {
        // Lib unit tests hide DATABASE_URL at start (AB-H-26); the native-SQL tests read it through test_support.
        let url = crate::test_support::database_url("device token native SQL service tests");
        let pool = Pool::builder()
            .max_size(4)
            .build(ConnectionManager::<DbConnection>::new(url))
            .expect("native SQL pool");
        #[cfg(feature = "diesel-backend")]
        {
            DieselDeviceTokenEndpointRepository::new(pool)
        }
    }

    fn scope() -> DevicePushTokenScope {
        scope_for(Uuid::new_v4())
    }

    pub(super) fn scope_for(tenant_id: Uuid) -> DevicePushTokenScope {
        DevicePushTokenScope {
            tenant_id,
            app_id: 41,
            user_id: 71,
            device_id: 81,
        }
    }

    pub(super) fn request(expected_version: Option<u64>) -> DevicePushRegistrationRequest {
        DevicePushRegistrationRequest {
            token_type: 9,
            token: "native-sql-apns-voip-token".into(),
            app_sandbox: false,
            secret: b"native-sql-voip-secret".to_vec(),
            no_muted: true,
            other_uids: vec![72],
            expected_version,
        }
    }

    pub(super) fn verified_owners() -> ServerVerifiedDevicePushOwners {
        ServerVerifiedDevicePushOwners::from_authority(vec![72])
            .expect("test owner evidence must be valid")
    }

    pub(super) async fn assert_round_trip<R>(repository: &R)
    where
        R: DeviceTokenEndpointRepository + Sync,
    {
        // given
        let service = DeviceTokenRegistrationService::new();
        let key_provider = TestKeyProvider;
        let scope = scope();
        let verified_owners = verified_owners();

        // when
        let first = service
            .register(
                repository,
                &key_provider,
                scope.clone(),
                request(None),
                Some(&verified_owners),
            )
            .await
            .expect("first native SQL registration");
        let replay = service
            .register(
                repository,
                &key_provider,
                scope.clone(),
                request(Some(first.version)),
                Some(&verified_owners),
            )
            .await
            .expect("idempotent native SQL registration replay");

        // then
        assert_eq!(replay, first);
        let stored = repository
            .find(&first.key)
            .await
            .expect("native SQL endpoint readback")
            .expect("stored native SQL endpoint");
        let context = DeviceTokenEnvelopeContext {
            scope: scope.clone(),
            token_type: stored.key.token_type,
            app_sandbox: stored.key.app_sandbox,
            token_hash: stored.key.token_hash.clone(),
        };
        assert_eq!(
            device_token_envelope::open(
                &key_provider,
                &context,
                DeviceTokenMaterialKind::Token,
                &stored.encrypted_token,
            )
            .expect("native SQL token envelope decrypts"),
            b"native-sql-apns-voip-token"
        );
        assert_eq!(
            device_token_envelope::open(
                &key_provider,
                &context,
                DeviceTokenMaterialKind::Secret,
                stored
                    .encrypted_secret
                    .as_deref()
                    .expect("stored native SQL secret envelope"),
            )
            .expect("native SQL secret envelope decrypts"),
            b"native-sql-voip-secret"
        );
        assert_eq!(
            repository
                .list_outbox(&first.key)
                .await
                .expect("initial native SQL outbox")
                .len(),
            1
        );

        assert!(service
            .register(
                repository,
                &key_provider,
                scope.clone(),
                request(Some(first.version + 1)),
                Some(&verified_owners),
            )
            .await
            .is_err());
        assert_eq!(
            repository
                .find(&first.key)
                .await
                .expect("read endpoint after stale CAS")
                .expect("endpoint must remain")
                .version,
            first.version
        );

        assert!(service
            .unregister(
                repository,
                scope.clone(),
                DevicePushUnregistrationRequest {
                    token_type: 9,
                    token: "native-sql-apns-voip-token".into(),
                    other_uids: vec![72],
                    expected_version: Some(first.version),
                },
                Some(&verified_owners),
            )
            .await
            .expect("caller-only native SQL unregister"));
        let remaining = repository
            .find(&first.key)
            .await
            .expect("remaining native SQL endpoint")
            .expect("sibling owner retains endpoint");
        assert_eq!(
            remaining.owner_snapshot,
            BTreeSet::from([DeviceTokenOwnerRelation {
                user_id: 72,
                device_id: scope.device_id,
            }])
        );
        let outbox = repository
            .list_outbox(&first.key)
            .await
            .expect("final native SQL outbox");
        assert_eq!(outbox.len(), 2);
        assert_eq!(outbox[1].kind, DeviceTokenEndpointOutboxKind::OwnerRemoved);
        assert_eq!(outbox[1].version, remaining.version);
    }

    pub(super) async fn assert_concurrent_versioned_mutations<R>(repository: &R)
    where
        R: DeviceTokenEndpointRepository + Sync,
    {
        let service = DeviceTokenRegistrationService::new();
        let key_provider = TestKeyProvider;
        let scope = scope();
        let verified_owners = verified_owners();
        let first = service
            .register(
                repository,
                &key_provider,
                scope.clone(),
                request(None),
                Some(&verified_owners),
            )
            .await
            .expect("initial native registration");

        let outcomes = join_all((0..8).map(|index| {
            let scope = scope.clone();
            let verified_owners = verified_owners.clone();
            async move {
                let mut replacement = request(Some(first.version));
                replacement.secret = format!("native-replacement-{index}").into_bytes();
                service
                    .register(
                        repository,
                        &key_provider,
                        scope,
                        replacement,
                        Some(&verified_owners),
                    )
                    .await
            }
        }))
        .await;

        assert_eq!(
            outcomes.iter().filter(|outcome| outcome.is_ok()).count(),
            1,
            "exactly one stale replacement may win"
        );
        let key = outcomes
            .iter()
            .find_map(|outcome| outcome.as_ref().ok().map(|endpoint| endpoint.key.clone()))
            .expect("the winning replacement must return an endpoint");
        let final_endpoint = repository
            .find(&key)
            .await
            .expect("concurrent endpoint readback")
            .expect("concurrent endpoint must remain");
        assert_eq!(final_endpoint.version, first.version + 1);
        assert_eq!(
            repository
                .list_outbox(&key)
                .await
                .expect("concurrent outbox readback")
                .len(),
            2
        );
    }

    #[cfg(feature = "diesel-backend")]
    #[tokio::test]
    async fn should_round_trip_device_token_service_through_native_sql() {
        assert_round_trip(&repository()).await;
    }

    #[cfg(feature = "diesel-backend")]
    #[tokio::test]
    async fn should_replay_encrypted_registration_after_native_sql_service_process_restart() {
        assert_restart_replay().await;
    }

    #[cfg(feature = "diesel-backend")]
    async fn assert_restart_replay() {
        if let Some(value) = std::env::var_os(NATIVE_SQL_SERVICE_RESTART_TENANT_ENV) {
            let tenant_id = value
                .to_string_lossy()
                .parse::<Uuid>()
                .expect("restart tenant UUID");
            let repository = repository();
            DeviceTokenRegistrationService::new()
                .register(
                    &repository,
                    &TestKeyProvider,
                    scope_for(tenant_id),
                    request(None),
                    Some(&verified_owners()),
                )
                .await
                .expect("seed native SQL service registration before restart");
            return;
        }

        let tenant_id = Uuid::new_v4();
        let status = Command::new(std::env::current_exe().expect("current test executable"))
            .arg(
                "services::device_token_registration::native_service_tests::should_replay_encrypted_registration_after_native_sql_service_process_restart",
            )
            .arg("--exact")
            .arg("--nocapture")
            .arg("--test-threads=1")
            .env(
                NATIVE_SQL_SERVICE_RESTART_TENANT_ENV,
                tenant_id.to_string(),
            )
            // This process removed DATABASE_URL at start; the seed process needs it to find the same database.
            .env(
                "DATABASE_URL",
                crate::test_support::database_url("device token native SQL service restart"),
            )
            .status()
            .expect("run native SQL service seed process");
        assert!(status.success(), "native SQL service seed failed: {status}");

        let scope = scope_for(tenant_id);
        let restarted_repository = repository();
        let replay = DeviceTokenRegistrationService::new()
            .register(
                &restarted_repository,
                &TestKeyProvider,
                scope,
                request(Some(1)),
                Some(&verified_owners()),
            )
            .await
            .expect("replay encrypted native SQL service registration after restart");
        assert_eq!(replay.version, 1);
        assert_ne!(replay.encrypted_token, b"native-sql-apns-voip-token");
        assert_ne!(
            replay.encrypted_secret.as_deref(),
            Some(b"native-sql-voip-secret".as_slice())
        );
        assert_eq!(
            restarted_repository
                .list_outbox(&replay.key)
                .await
                .expect("read native SQL service outbox after restart")
                .len(),
            1
        );
    }

    #[cfg(feature = "diesel-backend")]
    #[tokio::test]
    async fn should_serialize_versioned_device_token_service_mutations_through_native_sql() {
        assert_concurrent_versioned_mutations(&repository()).await;
    }
}
