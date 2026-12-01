//! Platform repository adapter for the shared ScyllaDB device-token aggregate.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

use crate::repository::{
    DeviceTokenEndpoint, DeviceTokenEndpointKey, DeviceTokenEndpointKeyVersionScope,
    DeviceTokenEndpointOutboxEntity, DeviceTokenEndpointOwnerScope, DeviceTokenEndpointRepository,
    DeviceTokenKeyRetirementAudit, DeviceTokenKeyRetirementFreeze, DeviceTokenOwnerRelation,
    ReencryptDeviceTokenEndpoint, RegisterDeviceTokenEndpoint, RepositoryError,
};
use mp_im::push::scylla_endpoints::ScyllaDeviceTokenEndpoints;

/// Implements the compatibility repository traits with the shared ScyllaDB store.
pub struct ScyllaDeviceTokenEndpointRepository {
    store: ScyllaDeviceTokenEndpoints,
}

impl ScyllaDeviceTokenEndpointRepository {
    /// Constructs the IM endpoint repository for the supplied ScyllaDB session.
    pub fn new(session: Arc<Session>) -> Self {
        Self {
            store: ScyllaDeviceTokenEndpoints::new(session),
        }
    }
}

#[async_trait]
impl DeviceTokenEndpointRepository for ScyllaDeviceTokenEndpointRepository {
    /// Registers an endpoint through the shared store.
    async fn register(
        &self,
        request: RegisterDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, RepositoryError> {
        self.store.register(request).await.map_err(Into::into)
    }

    /// Applies device-scoped registration and rotation.
    async fn register_for_device(
        &self,
        request: RegisterDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, RepositoryError> {
        self.store
            .register_for_device(request)
            .await
            .map_err(Into::into)
    }

    /// Replaces an endpoint’s encrypted material under its version fence.
    async fn reencrypt(
        &self,
        request: ReencryptDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, RepositoryError> {
        self.store.reencrypt(request).await.map_err(Into::into)
    }

    /// Removes the caller from the matched endpoint.
    async fn unregister(
        &self,
        key: &DeviceTokenEndpointKey,
        caller: DeviceTokenOwnerRelation,
        owner_snapshot: BTreeSet<DeviceTokenOwnerRelation>,
        expected_version: Option<u64>,
    ) -> Result<bool, RepositoryError> {
        self.store
            .unregister(key, caller, owner_snapshot, expected_version)
            .await
            .map_err(Into::into)
    }

    /// Looks up one endpoint by its complete key.
    async fn find(
        &self,
        key: &DeviceTokenEndpointKey,
    ) -> Result<Option<DeviceTokenEndpoint>, RepositoryError> {
        self.store.find(key).await.map_err(Into::into)
    }

    /// Looks up endpoints attached to one owner.
    async fn list_for_owner(
        &self,
        scope: &DeviceTokenEndpointOwnerScope,
    ) -> Result<Vec<DeviceTokenEndpoint>, RepositoryError> {
        self.store.list_for_owner(scope).await.map_err(Into::into)
    }

    /// Looks up endpoints using the given key version.
    async fn list_for_key_version(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
    ) -> Result<Vec<DeviceTokenEndpoint>, RepositoryError> {
        self.store
            .list_for_key_version(scope)
            .await
            .map_err(Into::into)
    }

    /// Records an auditable empty-reference proof.
    async fn record_empty_key_version_proof(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
        now: DateTime<Utc>,
    ) -> Result<DeviceTokenKeyRetirementAudit, RepositoryError> {
        self.store
            .record_empty_key_version_proof(scope, now)
            .await
            .map_err(Into::into)
    }

    /// Freezes writes to the key version.
    async fn acquire_key_retirement_freeze(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
        owner: &str,
        started_at: DateTime<Utc>,
    ) -> Result<DeviceTokenKeyRetirementFreeze, RepositoryError> {
        self.store
            .acquire_key_retirement_freeze(scope, owner, started_at)
            .await
            .map_err(Into::into)
    }

    /// Releases the matching key-version freeze.
    async fn release_key_retirement_freeze(
        &self,
        freeze: &DeviceTokenKeyRetirementFreeze,
    ) -> Result<bool, RepositoryError> {
        self.store
            .release_key_retirement_freeze(freeze)
            .await
            .map_err(Into::into)
    }

    /// Reads the recorded retirement proofs.
    async fn list_key_retirement_audits(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
    ) -> Result<Vec<DeviceTokenKeyRetirementAudit>, RepositoryError> {
        self.store
            .list_key_retirement_audits(scope)
            .await
            .map_err(Into::into)
    }

    /// Reads an endpoint’s committed invalidation events.
    async fn list_outbox(
        &self,
        key: &DeviceTokenEndpointKey,
    ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, RepositoryError> {
        self.store.list_outbox(key).await.map_err(Into::into)
    }

    /// Claims due invalidation events.
    async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, RepositoryError> {
        self.store
            .claim_due(lease_owner, now, lease_duration, limit)
            .await
            .map_err(Into::into)
    }

    /// Reschedules an event whose delivery failed.
    async fn mark_delivery_failed(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
        error: &str,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        self.store
            .mark_delivery_failed(event_id, lease_owner, lease_token, error, next_attempt_at)
            .await
            .map_err(Into::into)
    }

    /// Confirms delivery of a leased event.
    async fn mark_delivered(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
    ) -> Result<(), RepositoryError> {
        self.store
            .mark_delivered(event_id, lease_owner, lease_token)
            .await
            .map_err(Into::into)
    }
}
