//! Native repository backed token resolution for external push delivery.
//!
//! The delivery event only carries `app_id` and `user_id`. This resolver first
//! proves the user's tenant owns that app before exposing a scoped token to a
//! provider. Raw token material remains inside this delivery boundary.

use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use dashmap::DashMap;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::external_push_failure_store::ExternalPushEndpointIdentity;
use super::external_push_policy::PushDeliveryClass;
use crate::repository::{
    DevicePushProvider, DevicePushTokenScope, DeviceTokenEndpointOwnerScope,
    DeviceTokenEndpointRepository, DeviceTokenOwnerRelation, Pagination, RepositoryError,
    TenantAppMappingFilter, TenantAppMappingRepository, UserRepository,
};
use crate::services::device_token_envelope::{
    self, DeviceTokenEnvelopeError, DeviceTokenEnvelopeKeyProvider, DeviceTokenMaterialKind,
};
use crate::services::device_token_registration::resolve_device_push_registration_mode;

/// Endpoint metadata and encrypted material selected for one provider call.
#[derive(Clone)]
pub struct ResolvedDeviceTokenEndpoint {
    pub key: crate::repository::DeviceTokenEndpointKey,
    pub owner: DeviceTokenOwnerRelation,
    pub provider: DevicePushProvider,
    pub app_sandbox: bool,
    pub apns_voip: bool,
    pub no_muted: bool,
    pub version: u64,
    owner_snapshot: BTreeSet<DeviceTokenOwnerRelation>,
    encrypted_token: Vec<u8>,
    encrypted_secret: Option<Vec<u8>>,
    key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
}

/// Delivery target that keeps endpoint ciphertext opaque until provider send.
#[derive(Clone)]
pub enum ResolvedExternalPushTarget {
    Legacy(ResolvedDevicePushToken),
    Endpoint(ResolvedDeviceTokenEndpoint),
}

impl std::fmt::Debug for ResolvedExternalPushTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Legacy(token) => f.debug_tuple("Legacy").field(token).finish(),
            Self::Endpoint(endpoint) => f.debug_tuple("Endpoint").field(endpoint).finish(),
        }
    }
}

impl ResolvedExternalPushTarget {
    pub(crate) fn provider(&self) -> DevicePushProvider {
        match self {
            Self::Legacy(token) => token.provider,
            Self::Endpoint(endpoint) => endpoint.provider,
        }
    }

    pub(crate) fn device_id(&self) -> i64 {
        match self {
            Self::Legacy(token) => token.scope.device_id,
            Self::Endpoint(endpoint) => endpoint.owner.device_id,
        }
    }

    /// Keeps non-native resolvers from widening a verified tenant scope.
    pub(crate) fn tenant_id(&self) -> Uuid {
        match self {
            Self::Legacy(token) => token.scope.tenant_id,
            Self::Endpoint(endpoint) => endpoint.key.tenant_id,
        }
    }

    /// Return the physical endpoint key/version needed to fence durable retries.
    pub(crate) fn endpoint_identity(&self) -> Option<ExternalPushEndpointIdentity> {
        match self {
            Self::Legacy(_) => None,
            Self::Endpoint(endpoint) => Some(ExternalPushEndpointIdentity::new(
                endpoint.key.clone(),
                endpoint.version,
            )),
        }
    }

    pub(crate) async fn send(
        &self,
        provider: &dyn super::provider::ExternalPushProvider,
        payload: &super::provider::PushPayload,
    ) -> super::provider::PushResult {
        match self {
            Self::Legacy(token) => {
                provider
                    .send_scoped(&token.scope, token.token.as_str(), payload)
                    .await
            }
            Self::Endpoint(endpoint) => provider.send_endpoint(endpoint, payload).await,
        }
    }

    pub(crate) async fn remove_invalid(
        &self,
        resolver: &dyn ExternalPushTokenResolver,
    ) -> Result<bool, RepositoryError> {
        match self {
            Self::Legacy(token) => token.remove_if_current(resolver).await,
            Self::Endpoint(endpoint) => resolver.remove_invalid_endpoint(endpoint).await,
        }
    }
}

/// Uses the verified owner scope when available, leaving legacy delivery through its existing path.
pub(crate) async fn visible_endpoints(
    resolver: &dyn ExternalPushTokenResolver,
    tenant: Option<Uuid>,
    app_id: i64,
    user_id: i64,
    devices: &[i64],
) -> Result<Option<Vec<ResolvedDeviceTokenEndpoint>>, RepositoryError> {
    if let Some(tenant) = tenant {
        return resolver
            .list_endpoints_for_verified_account(
                tenant,
                app_id,
                user_id,
                devices,
                PushDeliveryClass::Visible,
            )
            .await;
    }
    resolver
        .list_endpoints_for_notification_with_class(
            app_id,
            user_id,
            devices,
            PushDeliveryClass::Visible,
        )
        .await
}

impl std::fmt::Debug for ResolvedDeviceTokenEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedDeviceTokenEndpoint")
            .field("key", &self.key)
            .field("owner", &self.owner)
            .field("provider", &self.provider)
            .field("app_sandbox", &self.app_sandbox)
            .field("apns_voip", &self.apns_voip)
            .field("no_muted", &self.no_muted)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

impl ResolvedDeviceTokenEndpoint {
    #[cfg(test)]
    pub(crate) fn test_endpoint(provider: DevicePushProvider, token: &str) -> Self {
        Self::test_endpoint_with_identity(provider, token, "test-token-hash", 1)
    }

    #[cfg(test)]
    pub(crate) fn test_endpoint_with_identity(
        provider: DevicePushProvider,
        token: &str,
        token_hash: &str,
        version: u64,
    ) -> Self {
        let key = crate::repository::DeviceTokenEndpointKey {
            tenant_id: Uuid::new_v4(),
            app_id: 1,
            token_type: match provider {
                DevicePushProvider::Fcm => 2,
                DevicePushProvider::Apns => 1,
                DevicePushProvider::Harmony => {
                    crate::services::device_token_registration::HARMONY_TOKEN_TYPE
                }
            },
            app_sandbox: false,
            token_hash: token_hash.to_string(),
        };
        let owner = DeviceTokenOwnerRelation {
            user_id: 1,
            device_id: 1,
        };
        let context = device_token_envelope::DeviceTokenEnvelopeContext {
            scope: DevicePushTokenScope {
                tenant_id: key.tenant_id,
                app_id: key.app_id,
                user_id: owner.user_id,
                device_id: owner.device_id,
            },
            token_type: key.token_type,
            app_sandbox: key.app_sandbox,
            token_hash: key.token_hash.clone(),
        };
        let encrypted_token = device_token_envelope::seal(
            &TestEndpointKeyProvider,
            &context,
            DeviceTokenMaterialKind::Token,
            token.as_bytes(),
        )
        .expect("test endpoint token should seal");

        Self {
            key,
            owner,
            provider,
            app_sandbox: false,
            apns_voip: false,
            no_muted: false,
            version,
            owner_snapshot: BTreeSet::from([owner]),
            encrypted_token,
            encrypted_secret: None,
            key_provider: Arc::new(TestEndpointKeyProvider),
        }
    }

    fn envelope_context(&self) -> device_token_envelope::DeviceTokenEnvelopeContext {
        device_token_envelope::DeviceTokenEnvelopeContext {
            scope: DevicePushTokenScope {
                tenant_id: self.key.tenant_id,
                app_id: self.key.app_id,
                user_id: self.owner.user_id,
                device_id: self.owner.device_id,
            },
            token_type: self.key.token_type,
            app_sandbox: self.key.app_sandbox,
            token_hash: self.key.token_hash.clone(),
        }
    }

    /// Open the token only at the provider boundary.
    pub(crate) fn open_token(&self) -> Result<Vec<u8>, DeviceTokenEnvelopeError> {
        device_token_envelope::open(
            self.key_provider.as_ref(),
            &self.envelope_context(),
            DeviceTokenMaterialKind::Token,
            &self.encrypted_token,
        )
    }

    /// Open optional provider secret only at the provider boundary.
    pub(crate) fn open_secret(&self) -> Result<Option<Vec<u8>>, DeviceTokenEnvelopeError> {
        self.encrypted_secret
            .as_deref()
            .map(|encrypted_secret| {
                device_token_envelope::open(
                    self.key_provider.as_ref(),
                    &self.envelope_context(),
                    DeviceTokenMaterialKind::Secret,
                    encrypted_secret,
                )
            })
            .transpose()
    }

    /// Remove this exact physical endpoint if its version and owner snapshot are current.
    pub(crate) async fn remove_if_current(
        &self,
        repository: &dyn DeviceTokenEndpointRepository,
    ) -> Result<bool, RepositoryError> {
        repository
            .unregister(
                &self.key,
                self.owner,
                self.owner_snapshot.clone(),
                Some(self.version),
            )
            .await
    }
}

#[cfg(test)]
#[derive(Debug)]
struct TestEndpointKeyProvider;

#[cfg(test)]
impl DeviceTokenEnvelopeKeyProvider for TestEndpointKeyProvider {
    fn current_key(
        &self,
    ) -> Result<(u32, [u8; 32]), crate::services::device_token_envelope::DeviceTokenEnvelopeKeyError>
    {
        Ok((1, [0x42; 32]))
    }

    fn resolve_key(
        &self,
        key_version: u32,
    ) -> Result<[u8; 32], crate::services::device_token_envelope::DeviceTokenEnvelopeKeyError> {
        (key_version == 1)
            .then_some([0x42; 32])
            .ok_or(crate::services::device_token_envelope::DeviceTokenEnvelopeKeyError::Unavailable)
    }
}

/// Native endpoint resolver for the Push delivery boundary.
#[derive(Clone)]
pub struct DeviceTokenEndpointPushResolver {
    repository: Arc<dyn DeviceTokenEndpointRepository>,
    key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
}

impl std::fmt::Debug for DeviceTokenEndpointPushResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceTokenEndpointPushResolver")
            .finish_non_exhaustive()
    }
}

impl DeviceTokenEndpointPushResolver {
    pub fn new(
        repository: Arc<dyn DeviceTokenEndpointRepository>,
        key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
    ) -> Self {
        Self {
            repository,
            key_provider,
        }
    }

    /// Resolve owner-scoped endpoints and apply visible/muted eligibility.
    pub async fn list_for_notification(
        &self,
        scope: DeviceTokenEndpointOwnerScope,
        class: PushDeliveryClass,
    ) -> Result<Vec<ResolvedDeviceTokenEndpoint>, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        let endpoints = self.repository.list_for_owner(&scope).await?;
        endpoints
            .into_iter()
            .filter(|endpoint| class == PushDeliveryClass::Visible || !endpoint.no_muted)
            .map(|endpoint| {
                endpoint
                    .key
                    .validate()
                    .map_err(RepositoryError::Validation)?;
                let mode = resolve_device_push_registration_mode(
                    endpoint.key.token_type,
                    endpoint.key.app_sandbox,
                    endpoint
                        .encrypted_secret
                        .as_deref()
                        .map_or(&[][..], |_| &[1u8][..]),
                    endpoint.no_muted,
                )
                .map_err(|error| {
                    RepositoryError::Validation(format!(
                        "invalid device-token endpoint provider mode: {error:?}"
                    ))
                })?;
                Ok(ResolvedDeviceTokenEndpoint {
                    key: endpoint.key,
                    owner: scope.owner,
                    provider: mode.provider,
                    app_sandbox: mode.app_sandbox,
                    apns_voip: mode.apns_voip,
                    no_muted: endpoint.no_muted,
                    version: endpoint.version,
                    owner_snapshot: endpoint.owner_snapshot,
                    encrypted_token: endpoint.encrypted_token,
                    encrypted_secret: endpoint.encrypted_secret,
                    key_provider: Arc::clone(&self.key_provider),
                })
            })
            .collect()
    }
}

/// Token with the scoped deletion metadata required after an invalid-provider response.
#[derive(Debug, Clone)]
pub struct ResolvedDevicePushToken {
    pub scope: DevicePushTokenScope,
    pub provider: DevicePushProvider,
    pub token: String,
    token_hash: String,
}

impl ResolvedDevicePushToken {
    /// Remove the exact persisted token only if it has not been replaced since resolution.
    pub async fn remove_if_current(
        &self,
        resolver: &dyn ExternalPushTokenResolver,
    ) -> Result<bool, RepositoryError> {
        resolver.remove_invalid(&self.scope, &self.token_hash).await
    }
}

/// Resolves delivery tokens from native persistence without trusting an event tenant id.
#[async_trait]
pub trait ExternalPushTokenResolver: Send + Sync + std::fmt::Debug {
    async fn list_for_notification(
        &self,
        app_id: i64,
        user_id: i64,
        device_ids: &[i64],
    ) -> Result<Vec<ResolvedDevicePushToken>, RepositoryError>;

    async fn list_endpoints_for_notification(
        &self,
        _app_id: i64,
        _user_id: i64,
        _device_ids: &[i64],
    ) -> Result<Option<Vec<ResolvedDeviceTokenEndpoint>>, RepositoryError> {
        Ok(None)
    }

    async fn list_endpoints_for_notification_with_class(
        &self,
        app_id: i64,
        user_id: i64,
        device_ids: &[i64],
        class: PushDeliveryClass,
    ) -> Result<Option<Vec<ResolvedDeviceTokenEndpoint>>, RepositoryError> {
        let endpoints = self
            .list_endpoints_for_notification(app_id, user_id, device_ids)
            .await?;
        Ok(endpoints.map(|endpoints| {
            endpoints
                .into_iter()
                .filter(|endpoint| class == PushDeliveryClass::Visible || !endpoint.no_muted)
                .collect()
        }))
    }

    /// Resolves explicit device IDs for an account whose tenant and app are already verified.
    async fn list_endpoints_for_verified_account(
        &self,
        _tenant_id: Uuid,
        app_id: i64,
        user_id: i64,
        device_ids: &[i64],
        class: PushDeliveryClass,
    ) -> Result<Option<Vec<ResolvedDeviceTokenEndpoint>>, RepositoryError> {
        self.list_endpoints_for_notification_with_class(app_id, user_id, device_ids, class)
            .await
    }

    async fn remove_invalid(
        &self,
        scope: &DevicePushTokenScope,
        expected_token_hash: &str,
    ) -> Result<bool, RepositoryError>;

    async fn remove_invalid_endpoint(
        &self,
        endpoint: &ResolvedDeviceTokenEndpoint,
    ) -> Result<bool, RepositoryError> {
        self.remove_invalid(
            &DevicePushTokenScope {
                tenant_id: endpoint.key.tenant_id,
                app_id: endpoint.key.app_id,
                user_id: endpoint.owner.user_id,
                device_id: endpoint.owner.device_id,
            },
            &endpoint.key.token_hash,
        )
        .await
    }
}

/// Endpoint-backed resolver used by production delivery.
///
/// Explicit device IDs are required because the endpoint owner index is keyed
/// by `(tenant, app, user, device)`; an empty list must not degrade to a scan.
#[derive(Clone)]
pub struct EndpointExternalPushTokenResolver {
    users: Arc<dyn UserRepository>,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    endpoints: Arc<dyn DeviceTokenEndpointRepository>,
    key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
}

impl std::fmt::Debug for EndpointExternalPushTokenResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EndpointExternalPushTokenResolver")
            .finish_non_exhaustive()
    }
}

impl EndpointExternalPushTokenResolver {
    pub fn new(
        users: Arc<dyn UserRepository>,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
        endpoints: Arc<dyn DeviceTokenEndpointRepository>,
        key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
    ) -> Self {
        Self {
            users,
            tenant_app_mappings,
            endpoints,
            key_provider,
        }
    }

    async fn resolve_scope(
        &self,
        app_id: i64,
        user_id: i64,
    ) -> Result<Option<(Uuid, i64, i64)>, RepositoryError> {
        if app_id <= 0 || user_id <= 0 {
            return Ok(None);
        }
        let Some(user) = self.users.find_by_id(user_id).await? else {
            return Ok(None);
        };
        let mappings = self
            .tenant_app_mappings
            .list(
                TenantAppMappingFilter {
                    tenant_id: Some(user.tenant_id),
                    app_id: Some(app_id),
                    search: None,
                },
                Pagination::new(1, 1),
            )
            .await?;
        if mappings.items.is_empty() {
            return Ok(None);
        }
        Ok(Some((user.tenant_id, app_id, user_id)))
    }
}

#[async_trait]
impl ExternalPushTokenResolver for EndpointExternalPushTokenResolver {
    async fn list_for_notification(
        &self,
        _app_id: i64,
        _user_id: i64,
        _device_ids: &[i64],
    ) -> Result<Vec<ResolvedDevicePushToken>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "endpoint resolver only supports opaque endpoint delivery".into(),
        ))
    }

    async fn list_endpoints_for_notification(
        &self,
        app_id: i64,
        user_id: i64,
        device_ids: &[i64],
    ) -> Result<Option<Vec<ResolvedDeviceTokenEndpoint>>, RepositoryError> {
        self.list_endpoints_for_notification_with_class(
            app_id,
            user_id,
            device_ids,
            PushDeliveryClass::Visible,
        )
        .await
    }

    async fn list_endpoints_for_notification_with_class(
        &self,
        app_id: i64,
        user_id: i64,
        device_ids: &[i64],
        class: PushDeliveryClass,
    ) -> Result<Option<Vec<ResolvedDeviceTokenEndpoint>>, RepositoryError> {
        let Some((tenant_id, app_id, user_id)) = self.resolve_scope(app_id, user_id).await? else {
            return Ok(Some(Vec::new()));
        };
        self.list_endpoints_for_verified_account(tenant_id, app_id, user_id, device_ids, class)
            .await
    }

    /// Uses a committed application mapping rather than the legacy public user directory.
    async fn list_endpoints_for_verified_account(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        user_id: i64,
        device_ids: &[i64],
        class: PushDeliveryClass,
    ) -> Result<Option<Vec<ResolvedDeviceTokenEndpoint>>, RepositoryError> {
        if device_ids.is_empty() || device_ids.iter().any(|device_id| *device_id <= 0) {
            return Ok(Some(Vec::new()));
        }

        let resolver = DeviceTokenEndpointPushResolver::new(
            Arc::clone(&self.endpoints),
            Arc::clone(&self.key_provider),
        );
        let mut resolved = Vec::new();
        for device_id in device_ids.iter().copied() {
            let owner_scope = DeviceTokenEndpointOwnerScope {
                tenant_id,
                app_id,
                owner: DeviceTokenOwnerRelation { user_id, device_id },
            };
            resolved.extend(resolver.list_for_notification(owner_scope, class).await?);
        }
        Ok(Some(resolved))
    }

    async fn remove_invalid(
        &self,
        scope: &DevicePushTokenScope,
        expected_token_hash: &str,
    ) -> Result<bool, RepositoryError> {
        let owner = DeviceTokenOwnerRelation {
            user_id: scope.user_id,
            device_id: scope.device_id,
        };
        let owner_scope = DeviceTokenEndpointOwnerScope {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            owner,
        };
        for endpoint in self.endpoints.list_for_owner(&owner_scope).await? {
            if endpoint.key.token_hash != expected_token_hash {
                continue;
            }
            return self
                .endpoints
                .unregister(
                    &endpoint.key,
                    owner,
                    endpoint.owner_snapshot,
                    Some(endpoint.version),
                )
                .await;
        }
        Ok(false)
    }

    async fn remove_invalid_endpoint(
        &self,
        endpoint: &ResolvedDeviceTokenEndpoint,
    ) -> Result<bool, RepositoryError> {
        endpoint.remove_if_current(self.endpoints.as_ref()).await
    }
}

fn token_hash(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// In-memory resolver for focused delivery tests. It shares the same scope and
/// hash-guarded invalid-token behavior as the production abstraction.
#[derive(Debug, Default)]
pub struct InMemoryExternalPushTokenResolver {
    tokens: DashMap<DevicePushTokenScope, ResolvedDevicePushToken>,
}

impl InMemoryExternalPushTokenResolver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&self, token: ResolvedDevicePushToken) {
        self.tokens.insert(token.scope.clone(), token);
    }
}

#[async_trait]
impl ExternalPushTokenResolver for InMemoryExternalPushTokenResolver {
    async fn list_for_notification(
        &self,
        app_id: i64,
        user_id: i64,
        device_ids: &[i64],
    ) -> Result<Vec<ResolvedDevicePushToken>, RepositoryError> {
        let target_all_devices = device_ids.is_empty() || device_ids.iter().any(|id| *id <= 0);
        Ok(self
            .tokens
            .iter()
            .filter(|entry| {
                let scope = entry.key();
                scope.app_id == app_id
                    && scope.user_id == user_id
                    && (target_all_devices || device_ids.contains(&scope.device_id))
            })
            .map(|entry| entry.value().clone())
            .collect())
    }

    async fn remove_invalid(
        &self,
        scope: &DevicePushTokenScope,
        expected_token_hash: &str,
    ) -> Result<bool, RepositoryError> {
        let Some(current) = self.tokens.get(scope) else {
            return Ok(false);
        };
        if current.token_hash != expected_token_hash {
            return Ok(false);
        }
        drop(current);
        Ok(self.tokens.remove(scope).is_some())
    }
}

/// Build a scoped in-memory token for delivery tests without exposing its hash.
pub fn test_resolved_device_push_token(
    app_id: i64,
    user_id: i64,
    device_id: i64,
    provider: DevicePushProvider,
    token: impl Into<String>,
) -> ResolvedDevicePushToken {
    let token = token.into();
    ResolvedDevicePushToken {
        scope: DevicePushTokenScope {
            tenant_id: Uuid::nil(),
            app_id,
            user_id,
            device_id,
        },
        provider,
        token_hash: token_hash(&token),
        token,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::{
        DeviceTokenEndpoint, DeviceTokenEndpointKey, DeviceTokenEndpointOutboxEntity,
        DeviceTokenEndpointOwnerScope, DeviceTokenEndpointRepository, DeviceTokenOwnerRelation,
        RegisterDeviceTokenEndpoint,
    };
    use crate::services::device_token_envelope::{
        self, DeviceTokenEnvelopeContext, DeviceTokenEnvelopeError, DeviceTokenEnvelopeKeyError,
        DeviceTokenEnvelopeKeyProvider, DeviceTokenMaterialKind,
    };
    use crate::updates::push::external_push_policy::PushDeliveryClass;
    use crate::updates::push::provider::{ExternalPushProvider, PushPayload, PushResult};
    use async_trait::async_trait;
    use chrono::Utc;
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::{Arc as StdArc, Mutex};

    #[derive(Default)]
    struct EndpointRepository {
        endpoints: Mutex<Vec<DeviceTokenEndpoint>>,
    }

    #[async_trait]
    impl DeviceTokenEndpointRepository for EndpointRepository {
        async fn register(
            &self,
            _request: RegisterDeviceTokenEndpoint,
        ) -> Result<DeviceTokenEndpoint, RepositoryError> {
            Err(RepositoryError::Configuration(
                "unused in resolver test".into(),
            ))
        }

        async fn unregister(
            &self,
            key: &DeviceTokenEndpointKey,
            caller: DeviceTokenOwnerRelation,
            owner_snapshot: BTreeSet<DeviceTokenOwnerRelation>,
            expected_version: Option<u64>,
        ) -> Result<bool, RepositoryError> {
            let mut endpoints = self
                .endpoints
                .lock()
                .expect("endpoint test repository lock");
            let Some(index) = endpoints.iter().position(|endpoint| endpoint.key == *key) else {
                return Ok(false);
            };
            let endpoint = &endpoints[index];
            if expected_version.is_some_and(|version| version != endpoint.version)
                || endpoint.owner_snapshot != owner_snapshot
                || !endpoint.owner_snapshot.contains(&caller)
            {
                return Ok(false);
            }
            let mut owners = endpoint.owner_snapshot.clone();
            owners.remove(&caller);
            if owners.is_empty() {
                endpoints.remove(index);
            } else {
                let mut updated = endpoint.clone();
                updated.owner_snapshot = owners;
                updated.version = updated.version.saturating_add(1);
                updated.updated_at = Utc::now();
                endpoints[index] = updated;
            }
            Ok(true)
        }

        async fn find(
            &self,
            _key: &DeviceTokenEndpointKey,
        ) -> Result<Option<DeviceTokenEndpoint>, RepositoryError> {
            Err(RepositoryError::Configuration(
                "unused in resolver test".into(),
            ))
        }

        async fn list_for_owner(
            &self,
            scope: &DeviceTokenEndpointOwnerScope,
        ) -> Result<Vec<DeviceTokenEndpoint>, RepositoryError> {
            Ok(self
                .endpoints
                .lock()
                .expect("endpoint test repository lock")
                .iter()
                .filter(|endpoint| {
                    endpoint.key.tenant_id == scope.tenant_id
                        && endpoint.key.app_id == scope.app_id
                        && endpoint.owner_snapshot.contains(&scope.owner)
                })
                .cloned()
                .collect())
        }

        async fn list_outbox(
            &self,
            _key: &DeviceTokenEndpointKey,
        ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, RepositoryError> {
            Err(RepositoryError::Configuration(
                "unused in resolver test".into(),
            ))
        }
    }

    struct TestKeyProvider {
        keys: BTreeMap<u32, [u8; 32]>,
    }

    impl DeviceTokenEnvelopeKeyProvider for TestKeyProvider {
        fn current_key(&self) -> Result<(u32, [u8; 32]), DeviceTokenEnvelopeKeyError> {
            self.keys
                .iter()
                .next_back()
                .map(|(version, key)| (*version, *key))
                .ok_or(DeviceTokenEnvelopeKeyError::Unavailable)
        }

        fn resolve_key(&self, key_version: u32) -> Result<[u8; 32], DeviceTokenEnvelopeKeyError> {
            self.keys
                .get(&key_version)
                .copied()
                .ok_or(DeviceTokenEnvelopeKeyError::Unavailable)
        }
    }

    fn key_provider() -> Arc<TestKeyProvider> {
        Arc::new(TestKeyProvider {
            keys: BTreeMap::from([(7, [0x11; 32])]),
        })
    }

    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    fn endpoint(
        tenant_id: Uuid,
        app_id: i64,
        owner: DeviceTokenOwnerRelation,
        token_type: i32,
        app_sandbox: bool,
        token: &str,
        secret: Option<&[u8]>,
        no_muted: bool,
        key_provider: &TestKeyProvider,
    ) -> DeviceTokenEndpoint {
        let scope = DevicePushTokenScope {
            tenant_id,
            app_id,
            user_id: owner.user_id,
            device_id: owner.device_id,
        };
        let token_hash = format!("{:x}", Sha256::digest(token.as_bytes()));
        let context = DeviceTokenEnvelopeContext {
            scope,
            token_type,
            app_sandbox,
            token_hash: token_hash.clone(),
        };
        let encrypted_token = device_token_envelope::seal(
            key_provider,
            &context,
            DeviceTokenMaterialKind::Token,
            token.as_bytes(),
        )
        .expect("test token must seal");
        let encrypted_secret = secret.map(|secret| {
            device_token_envelope::seal(
                key_provider,
                &context,
                DeviceTokenMaterialKind::Secret,
                secret,
            )
            .expect("test secret must seal")
        });
        DeviceTokenEndpoint {
            key: DeviceTokenEndpointKey {
                tenant_id,
                app_id,
                token_type,
                app_sandbox,
                token_hash,
            },
            encrypted_token,
            token_key_version: 1,
            encrypted_secret,
            secret_key_version: secret.map(|_| 1),
            no_muted,
            owner_snapshot: BTreeSet::from([owner]),
            version: 1,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[derive(Debug, Default)]
    struct RecordingProvider {
        tokens: StdArc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl ExternalPushProvider for RecordingProvider {
        fn name(&self) -> &str {
            "fcm"
        }

        async fn send(&self, device_token: &str, _payload: &PushPayload) -> PushResult {
            self.tokens
                .lock()
                .expect("recording provider lock")
                .push(device_token.to_string());
            PushResult::Sent
        }

        fn is_available(&self) -> bool {
            true
        }
    }

    #[tokio::test]
    async fn endpoint_target_decrypts_only_inside_provider_send_boundary() {
        let key_provider = key_provider();
        let tenant_id = Uuid::new_v4();
        let owner = DeviceTokenOwnerRelation {
            user_id: 42,
            device_id: 7,
        };
        let stored = endpoint(
            tenant_id,
            9,
            owner,
            2,
            false,
            "opaque-token",
            Some(b"opaque-secret"),
            false,
            &key_provider,
        );
        let endpoint = DeviceTokenEndpointPushResolver::new(
            Arc::new(EndpointRepository {
                endpoints: Mutex::new(vec![stored]),
            }),
            key_provider,
        )
        .list_for_notification(
            DeviceTokenEndpointOwnerScope {
                tenant_id,
                app_id: 9,
                owner,
            },
            PushDeliveryClass::Visible,
        )
        .await
        .expect("endpoint resolution")
        .pop()
        .expect("one endpoint");
        let provider = RecordingProvider::default();
        let target = ResolvedExternalPushTarget::Endpoint(endpoint);

        let result = target
            .send(
                &provider,
                &PushPayload {
                    title: None,
                    body: Some("test".to_string()),
                    data: Default::default(),
                    badge: None,
                    sound: None,
                },
            )
            .await;

        assert!(matches!(result, PushResult::Sent));
        assert_eq!(
            provider
                .tokens
                .lock()
                .expect("recording provider lock")
                .as_slice(),
            &["opaque-token"]
        );
    }

    #[tokio::test]
    async fn invalid_token_cleanup_removes_only_exact_physical_endpoint() {
        let key_provider = key_provider();
        let tenant_id = Uuid::new_v4();
        let owner = DeviceTokenOwnerRelation {
            user_id: 42,
            device_id: 7,
        };
        let shared_token = "same-token";
        let endpoint_apns = endpoint(
            tenant_id,
            9,
            owner,
            1,
            false,
            shared_token,
            None,
            false,
            &key_provider,
        );
        let endpoint_fcm = endpoint(
            tenant_id,
            9,
            owner,
            2,
            false,
            shared_token,
            None,
            false,
            &key_provider,
        );
        let repository = StdArc::new(EndpointRepository {
            endpoints: Mutex::new(vec![endpoint_fcm.clone(), endpoint_apns.clone()]),
        });
        let resolved = DeviceTokenEndpointPushResolver::new(repository.clone(), key_provider)
            .list_for_notification(
                DeviceTokenEndpointOwnerScope {
                    tenant_id,
                    app_id: 9,
                    owner,
                },
                PushDeliveryClass::Visible,
            )
            .await
            .expect("endpoint resolution");
        let resolved_apns = resolved
            .into_iter()
            .find(|endpoint| endpoint.key.token_type == 1)
            .expect("APNS endpoint");

        let removed = resolved_apns
            .remove_if_current(repository.as_ref())
            .await
            .expect("invalid-token cleanup");

        assert!(removed);
        let remaining = repository
            .list_for_owner(&DeviceTokenEndpointOwnerScope {
                tenant_id,
                app_id: 9,
                owner,
            })
            .await
            .expect("remaining endpoints");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].key, endpoint_fcm.key);
    }

    #[tokio::test]
    async fn invalid_token_cleanup_does_not_remove_a_replaced_token() {
        let resolver = InMemoryExternalPushTokenResolver::new();
        let old = test_resolved_device_push_token(9, 42, 7, DevicePushProvider::Fcm, "old-token");
        let scope = old.scope.clone();
        let old_hash = old.token_hash.clone();
        resolver.insert(old);
        resolver.insert(test_resolved_device_push_token(
            9,
            42,
            7,
            DevicePushProvider::Fcm,
            "replacement-token",
        ));

        assert!(!resolver.remove_invalid(&scope, &old_hash).await.unwrap());
        let tokens = resolver.list_for_notification(9, 42, &[7]).await.unwrap();
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].token, "replacement-token");
    }

    #[tokio::test]
    async fn endpoint_resolver_scopes_owner_and_filters_muted_delivery() {
        let key_provider = key_provider();
        let tenant_id = Uuid::new_v4();
        let owner = DeviceTokenOwnerRelation {
            user_id: 42,
            device_id: 7,
        };
        let repository = Arc::new(EndpointRepository {
            endpoints: Mutex::new(vec![
                endpoint(
                    tenant_id,
                    9,
                    owner,
                    1,
                    false,
                    "visible-only",
                    None,
                    true,
                    &key_provider,
                ),
                endpoint(
                    tenant_id,
                    9,
                    owner,
                    2,
                    false,
                    "muted-ok",
                    Some(b"fcm-secret"),
                    false,
                    &key_provider,
                ),
            ]),
        });
        let resolver = DeviceTokenEndpointPushResolver::new(repository, key_provider);
        let scope = DeviceTokenEndpointOwnerScope {
            tenant_id,
            app_id: 9,
            owner,
        };

        let visible = resolver
            .list_for_notification(scope, PushDeliveryClass::Visible)
            .await
            .expect("visible resolution");
        assert_eq!(visible.len(), 2);
        assert!(visible.iter().all(|endpoint| {
            !format!("{endpoint:?}").contains("visible-only")
                && !format!("{endpoint:?}").contains("fcm-secret")
        }));

        let muted = resolver
            .list_for_notification(scope, PushDeliveryClass::Muted)
            .await
            .expect("muted resolution");
        assert_eq!(muted.len(), 1);
        assert!(!muted[0].no_muted);
    }

    #[tokio::test]
    async fn endpoint_resolver_selects_apns_voip_and_opens_material_at_boundary() {
        let key_provider = key_provider();
        let tenant_id = Uuid::new_v4();
        let owner = DeviceTokenOwnerRelation {
            user_id: 42,
            device_id: 7,
        };
        let repository = Arc::new(EndpointRepository {
            endpoints: Mutex::new(vec![endpoint(
                tenant_id,
                9,
                owner,
                9,
                true,
                "voip-token",
                Some(b"voip-secret"),
                false,
                &key_provider,
            )]),
        });
        let resolver = DeviceTokenEndpointPushResolver::new(repository, key_provider);
        let scope = DeviceTokenEndpointOwnerScope {
            tenant_id,
            app_id: 9,
            owner,
        };

        let endpoints = resolver
            .list_for_notification(scope, PushDeliveryClass::Visible)
            .await
            .expect("endpoint resolution");
        assert_eq!(endpoints.len(), 1);
        let endpoint = &endpoints[0];
        assert_eq!(endpoint.provider, DevicePushProvider::Apns);
        assert!(endpoint.app_sandbox);
        assert!(endpoint.apns_voip);
        assert_eq!(endpoint.open_token().expect("token decrypt"), b"voip-token");
        assert_eq!(
            endpoint.open_secret().expect("secret decrypt"),
            Some(b"voip-secret".to_vec())
        );
    }

    #[tokio::test]
    async fn endpoint_resolver_fails_closed_when_historical_key_is_unavailable() {
        let sealing_provider = key_provider();
        let tenant_id = Uuid::new_v4();
        let owner = DeviceTokenOwnerRelation {
            user_id: 42,
            device_id: 7,
        };
        let repository = Arc::new(EndpointRepository {
            endpoints: Mutex::new(vec![endpoint(
                tenant_id,
                9,
                owner,
                1,
                false,
                "key-bound-token",
                None,
                false,
                &sealing_provider,
            )]),
        });
        let unavailable_provider = Arc::new(TestKeyProvider {
            keys: BTreeMap::new(),
        });
        let resolver = DeviceTokenEndpointPushResolver::new(repository, unavailable_provider);
        let scope = DeviceTokenEndpointOwnerScope {
            tenant_id,
            app_id: 9,
            owner,
        };

        let endpoints = resolver
            .list_for_notification(scope, PushDeliveryClass::Visible)
            .await
            .expect("metadata resolution must not require a key");
        assert_eq!(
            endpoints[0].open_token(),
            Err(DeviceTokenEnvelopeError::KeyUnavailable)
        );
    }
}
