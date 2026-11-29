//! Encrypted delivery targets and native owner lookup.
use super::endpoint_contract::{
    DeviceTokenEndpoint, DeviceTokenEndpointKey, DeviceTokenEndpointOwnerScope,
    DeviceTokenOwnerRelation, EndpointStoreError,
};
use super::external_push_policy::PushDeliveryClass;
use super::token_envelope::{
    self as device_token_envelope, DeviceTokenEnvelopeError, DeviceTokenEnvelopeKeyProvider,
    DeviceTokenMaterialKind,
};
use super::token_registration::{resolve_device_push_registration_mode, DeviceTokenMutations};
use mp_kernel::im_push::{DevicePushProvider, DevicePushTokenScope};
use std::{collections::BTreeSet, sync::Arc};
#[cfg(test)]
use uuid::Uuid;

/// Endpoint metadata and encrypted material selected for one provider call.
#[derive(Clone)]
pub struct ResolvedDeviceTokenEndpoint {
    pub key: DeviceTokenEndpointKey,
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
    /// Builds a provider target from a scoped, persisted endpoint.
    pub fn from_persisted(
        endpoint: DeviceTokenEndpoint,
        scope: DeviceTokenEndpointOwnerScope,
        key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
    ) -> Result<Self, EndpointStoreError> {
        endpoint
            .key
            .validate()
            .map_err(EndpointStoreError::Validation)?;
        if endpoint.key.tenant_id != scope.tenant_id
            || endpoint.key.app_id != scope.app_id
            || !endpoint.owner_snapshot.contains(&scope.owner)
        {
            return Err(EndpointStoreError::Validation(
                "device-token endpoint owner scope mismatch".into(),
            ));
        }
        let mode = resolve_device_push_registration_mode(
            endpoint.key.token_type,
            endpoint.key.app_sandbox,
            endpoint
                .encrypted_secret
                .as_ref()
                .map_or(&[][..], |_| &[1u8][..]),
            endpoint.no_muted,
        )
        .map_err(|error| {
            EndpointStoreError::Validation(format!(
                "invalid device-token endpoint provider mode: {error:?}"
            ))
        })?;
        Ok(Self {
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
            key_provider,
        })
    }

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
        let key = DeviceTokenEndpointKey {
            tenant_id: Uuid::new_v4(),
            app_id: 1,
            token_type: match provider {
                DevicePushProvider::Fcm => 2,
                DevicePushProvider::Apns => 1,
                DevicePushProvider::Harmony => crate::push::token_registration::HARMONY_TOKEN_TYPE,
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
    pub fn open_token(&self) -> Result<Vec<u8>, DeviceTokenEnvelopeError> {
        device_token_envelope::open(
            self.key_provider.as_ref(),
            &self.envelope_context(),
            DeviceTokenMaterialKind::Token,
            &self.encrypted_token,
        )
    }

    /// Open optional provider secret only at the provider boundary.
    pub fn open_secret(&self) -> Result<Option<Vec<u8>>, DeviceTokenEnvelopeError> {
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
    pub async fn remove_if_current<R: DeviceTokenMutations + ?Sized>(
        &self,
        repository: &R,
    ) -> Result<bool, R::Error> {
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
    ) -> Result<(u32, [u8; 32]), crate::push::token_envelope::DeviceTokenEnvelopeKeyError> {
        Ok((1, [0x42; 32]))
    }

    fn resolve_key(
        &self,
        key_version: u32,
    ) -> Result<[u8; 32], crate::push::token_envelope::DeviceTokenEnvelopeKeyError> {
        (key_version == 1)
            .then_some([0x42; 32])
            .ok_or(crate::push::token_envelope::DeviceTokenEnvelopeKeyError::Unavailable)
    }
}

/// Selects encrypted targets from one native owner scope.
#[derive(Clone)]
pub struct DeviceTokenEndpointPushResolver<E> {
    repository: Arc<dyn DeviceTokenMutations<Error = E>>,
    key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
}

impl<E> std::fmt::Debug for DeviceTokenEndpointPushResolver<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceTokenEndpointPushResolver")
            .finish_non_exhaustive()
    }
}

impl<E> DeviceTokenEndpointPushResolver<E>
where
    E: From<EndpointStoreError> + std::error::Error + Send + Sync + 'static,
{
    /// Connects the native owner index to the provider's protected key source.
    pub fn new(
        repository: Arc<dyn DeviceTokenMutations<Error = E>>,
        key_provider: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
    ) -> Self {
        Self {
            repository,
            key_provider,
        }
    }

    /// Resolves only eligible endpoints for this exact authenticated owner.
    pub async fn list_for_notification(
        &self,
        scope: DeviceTokenEndpointOwnerScope,
        class: PushDeliveryClass,
    ) -> Result<Vec<ResolvedDeviceTokenEndpoint>, E> {
        scope.validate().map_err(EndpointStoreError::Validation)?;
        let endpoints = self.repository.list_for_owner(&scope).await?;
        endpoints
            .into_iter()
            .filter(|endpoint| class == PushDeliveryClass::Visible || !endpoint.no_muted)
            .map(|endpoint| {
                ResolvedDeviceTokenEndpoint::from_persisted(
                    endpoint,
                    scope,
                    Arc::clone(&self.key_provider),
                )
                .map_err(E::from)
            })
            .collect()
    }

    /// Removes the exact endpoint version the provider reported invalid.
    pub async fn remove_invalid(&self, endpoint: &ResolvedDeviceTokenEndpoint) -> Result<bool, E> {
        endpoint.remove_if_current(self.repository.as_ref()).await
    }
}
