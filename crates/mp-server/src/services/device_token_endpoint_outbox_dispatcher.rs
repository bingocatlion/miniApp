//! Durable dispatcher for device-token endpoint invalidation intents.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tracing::{debug, warn};
use uuid::Uuid;

#[cfg(feature = "mq-nats")]
use crate::mq::{Message, MessageQueueAdapter};
use crate::repository::{
    AuthRefreshSessionRepository, DevicePushTokenScope, DeviceTokenEndpointKey,
    DeviceTokenEndpointOutboxEntity, DeviceTokenEndpointOutboxKind, DeviceTokenEndpointRepository,
    RepositoryError,
};
#[cfg(feature = "mq-nats")]
use crate::updates::event_bus::mq_adapter::MqEventProducerAdapter;

/// Dedicated internal topic for device-token endpoint cache invalidations.
#[cfg(feature = "mq-nats")]
pub const DEVICE_TOKEN_ENDPOINT_INVALIDATION_MQ_TOPIC: &str = "device-token.invalidations";

/// Opaque cluster invalidation payload emitted after an endpoint mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceTokenEndpointInvalidation {
    pub event_id: Uuid,
    pub key: DeviceTokenEndpointKey,
    pub version: u64,
    pub kind: DeviceTokenEndpointOutboxKind,
}

/// Versioned wire envelope for the internal endpoint invalidation topic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceTokenEndpointInvalidationEnvelope {
    pub event_id: Uuid,
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub token_type: i32,
    pub app_sandbox: bool,
    pub token_hash: String,
    pub version: u64,
    pub kind: String,
}

impl DeviceTokenEndpointInvalidationEnvelope {
    /// Build an opaque envelope without including raw token material.
    pub fn from_invalidation(event: &DeviceTokenEndpointInvalidation) -> Self {
        Self {
            event_id: event.event_id,
            tenant_id: event.key.tenant_id,
            app_id: event.key.app_id,
            token_type: event.key.token_type,
            app_sandbox: event.key.app_sandbox,
            token_hash: event.key.token_hash.clone(),
            version: event.version,
            kind: match event.kind {
                DeviceTokenEndpointOutboxKind::Registered => "registered",
                DeviceTokenEndpointOutboxKind::OwnerSetReplaced => "owner_set_replaced",
                DeviceTokenEndpointOutboxKind::OwnerRemoved => "owner_removed",
                DeviceTokenEndpointOutboxKind::EndpointRemoved => "endpoint_removed",
                DeviceTokenEndpointOutboxKind::Reencrypted => "reencrypted",
            }
            .to_string(),
        }
    }

    /// Encode the internal envelope for the broker payload.
    pub fn encode(event: &DeviceTokenEndpointInvalidation) -> Result<Vec<u8>, String> {
        let envelope = Self::from_invalidation(event);
        rmp_serde::to_vec_named(&envelope).map_err(|error| error.to_string())
    }
}

/// Durable MQ publisher for the internal endpoint invalidation topic.
#[cfg(feature = "mq-nats")]
#[derive(Clone, Debug)]
pub struct MqDeviceTokenEndpointInvalidationPublisher {
    producer: MqEventProducerAdapter,
}

#[cfg(feature = "mq-nats")]
impl MqDeviceTokenEndpointInvalidationPublisher {
    /// Build a publisher on the existing broker adapter and topic.
    pub fn new(mq: Arc<dyn MessageQueueAdapter>, topic: impl Into<String>) -> Self {
        Self {
            producer: MqEventProducerAdapter::new(mq, topic),
        }
    }

    /// Build a publisher from the Updates runtime's existing broker connection.
    pub fn from_producer(producer: MqEventProducerAdapter) -> Self {
        Self { producer }
    }
}

#[cfg(feature = "mq-nats")]
#[async_trait]
impl DeviceTokenEndpointInvalidationPublisher for MqDeviceTokenEndpointInvalidationPublisher {
    async fn publish(&self, event: DeviceTokenEndpointInvalidation) -> Result<(), String> {
        let payload = DeviceTokenEndpointInvalidationEnvelope::encode(&event)?;
        let key = format!(
            "{}:{}:{}:{}:{}",
            event.key.tenant_id,
            event.key.app_id,
            event.key.token_type,
            event.key.app_sandbox,
            event.key.token_hash
        )
        .into_bytes();
        self.producer
            .publish_message_with_broker_ack(
                Message::builder()
                    .payload(payload)
                    .key(key)
                    .header("type", "device_token_endpoint_invalidation")
                    .build(),
            )
            .await
            .map_err(|error| error.to_string())
    }
}

/// Transport boundary for endpoint invalidation fan-out.
#[async_trait]
pub trait DeviceTokenEndpointInvalidationPublisher: Send + Sync {
    async fn publish(&self, event: DeviceTokenEndpointInvalidation) -> Result<(), String>;
}

/// Verifies a platform endpoint owner from current device authority.
#[cfg(feature = "diesel-backend")]
#[async_trait]
pub(crate) trait PlatformPushOwnerActivity: Send + Sync {
    /// Reports whether the exact owner can retain its endpoint.
    async fn is_active(&self, scope: &DevicePushTokenScope) -> Result<bool, RepositoryError>;
}

enum RegistrationOwners {
    Gateway(Arc<dyn AuthRefreshSessionRepository>),
    #[cfg(feature = "diesel-backend")]
    Platform(Arc<dyn PlatformPushOwnerActivity>),
}

impl RegistrationOwners {
    /// Rechecks ownership through the source configured for this Wire2 gateway.
    async fn is_active(&self, scope: &DevicePushTokenScope) -> Result<bool, RepositoryError> {
        match self {
            Self::Gateway(sessions) => sessions.has_active_device_owner(scope).await,
            #[cfg(feature = "diesel-backend")]
            Self::Platform(authority) => authority.is_active(scope).await,
        }
    }
}

/// Claims, publishes, and acknowledges endpoint invalidation intents.
pub struct DeviceTokenEndpointOutboxDispatcher {
    repository: Arc<dyn DeviceTokenEndpointRepository>,
    publisher: Result<Option<Arc<dyn DeviceTokenEndpointInvalidationPublisher>>, String>,
    active_owners: Option<RegistrationOwners>,
    lease_owner: String,
    lease_duration: Duration,
    retry_delay: Duration,
}

impl DeviceTokenEndpointOutboxDispatcher {
    /// Construct a dispatcher with a stable node-scoped lease owner.
    pub fn new(
        repository: Arc<dyn DeviceTokenEndpointRepository>,
        publisher: Arc<dyn DeviceTokenEndpointInvalidationPublisher>,
    ) -> Self {
        Self::new_with_lease_owner(repository, publisher, Self::node_lease_owner())
    }

    /// Construct a dispatcher with an explicit lease owner for cluster wiring and tests.
    pub fn new_with_lease_owner(
        repository: Arc<dyn DeviceTokenEndpointRepository>,
        publisher: Arc<dyn DeviceTokenEndpointInvalidationPublisher>,
        lease_owner: impl Into<String>,
    ) -> Self {
        Self {
            repository,
            publisher: Ok(Some(publisher)),
            active_owners: None,
            lease_owner: lease_owner.into(),
            lease_duration: Duration::from_secs(30),
            retry_delay: Duration::from_secs(5),
        }
    }

    /// Recovers registered owners before completing invalidation delivery.
    /// A local bus completes without fan-out. A configured broker error leaves delivery pending.
    pub fn new_for_registration_recovery(
        repository: Arc<dyn DeviceTokenEndpointRepository>,
        sessions: Arc<dyn AuthRefreshSessionRepository>,
        publisher: Result<Option<Arc<dyn DeviceTokenEndpointInvalidationPublisher>>, String>,
    ) -> Self {
        Self {
            repository,
            publisher,
            active_owners: Some(RegistrationOwners::Gateway(sessions)),
            lease_owner: Self::node_lease_owner(),
            lease_duration: Duration::from_secs(30),
            retry_delay: Duration::from_secs(5),
        }
    }

    /// Selects platform device authority for gateways that accept platform credentials.
    #[cfg(feature = "diesel-backend")]
    pub(crate) fn with_platform_owners(
        mut self,
        authority: Arc<dyn PlatformPushOwnerActivity>,
    ) -> Self {
        self.active_owners = Some(RegistrationOwners::Platform(authority));
        self
    }

    /// Chooses a stable process identity for outbox leases.
    fn node_lease_owner() -> String {
        std::env::var("UPDATES_CLUSTER_NODE_ID")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("device-token-endpoint-outbox:{}", std::process::id()))
    }

    /// Override the retry delay for runtime tuning and deterministic tests.
    pub fn with_retry_delay(mut self, retry_delay: Duration) -> Self {
        if !retry_delay.is_zero() {
            self.retry_delay = retry_delay;
        }
        self
    }

    /// Deliver one bounded due batch; publish failures remain retryable.
    pub async fn dispatch_due(
        &self,
        now: DateTime<Utc>,
        limit: usize,
    ) -> Result<usize, RepositoryError> {
        let started_at = std::time::Instant::now();
        debug!(
            lease_owner = %self.lease_owner,
            limit,
            "device-token endpoint outbox dispatch started"
        );
        let events = self
            .repository
            .claim_due(&self.lease_owner, now, self.lease_duration, limit)
            .await?;
        let mut delivered = 0;
        for event in events {
            if self.deliver_one(event, now).await? {
                delivered += 1;
            }
        }
        debug!(
            delivered,
            cost_time_ms = started_at.elapsed().as_millis(),
            "device-token endpoint outbox dispatch completed"
        );
        Ok(delivered)
    }

    /// Recover durable intents until the owning protocol server shuts down.
    pub async fn run_until_shutdown(
        &self,
        mut shutdown_rx: broadcast::Receiver<()>,
        poll_interval: Duration,
        batch_limit: usize,
    ) {
        let mut interval = tokio::time::interval(poll_interval.max(Duration::from_millis(1)));
        loop {
            tokio::select! {
                _ = interval.tick() => {
                    if let Err(error) = self.dispatch_due(Utc::now(), batch_limit.max(1)).await {
                        warn!(error = %error, "device-token endpoint outbox dispatcher tick failed");
                    }
                }
                shutdown = shutdown_rx.recv() => match shutdown {
                    Ok(()) | Err(broadcast::error::RecvError::Closed) => break,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                },
            }
        }
    }

    async fn deliver_one(
        &self,
        event: DeviceTokenEndpointOutboxEntity,
        now: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        let started_at = std::time::Instant::now();
        let lease_token = event.lease_token.ok_or_else(|| {
            RepositoryError::Internal(
                "claimed device-token endpoint outbox event has no lease token".into(),
            )
        })?;
        match self.reconcile_and_publish(&event).await {
            Ok(()) => {
                self.repository
                    .mark_delivered(event.event_id, &self.lease_owner, &lease_token.to_string())
                    .await?;
                debug!(
                    event_id = %event.event_id,
                    version = event.version,
                    kind = ?event.kind,
                    cost_time_ms = started_at.elapsed().as_millis(),
                    "device-token endpoint invalidation delivered"
                );
                Ok(true)
            }
            Err(error) => {
                self.repository
                    .mark_delivery_failed(
                        event.event_id,
                        &self.lease_owner,
                        &lease_token.to_string(),
                        &error,
                        now + chrono::Duration::from_std(self.retry_delay).unwrap_or_default(),
                    )
                    .await?;
                debug!(
                    event_id = %event.event_id,
                    version = event.version,
                    kind = ?event.kind,
                    cost_time_ms = started_at.elapsed().as_millis(),
                    "device-token endpoint invalidation queued for retry"
                );
                Ok(false)
            }
        }
    }

    /// Rechecks the live endpoint before acknowledging a registration event, even if fan-out is unavailable.
    async fn reconcile_and_publish(
        &self,
        event: &DeviceTokenEndpointOutboxEntity,
    ) -> Result<(), String> {
        if let Some(owners) = &self.active_owners {
            if matches!(
                event.kind,
                DeviceTokenEndpointOutboxKind::Registered
                    | DeviceTokenEndpointOutboxKind::OwnerSetReplaced
            ) {
                self.reconcile_registration(event, owners)
                    .await
                    .map_err(|error| error.to_string())?;
            }
        }
        if let Some(publisher) = self.publisher.as_ref().map_err(Clone::clone)? {
            publisher
                .publish(DeviceTokenEndpointInvalidation {
                    event_id: event.event_id,
                    key: event.key.clone(),
                    version: event.version,
                    kind: event.kind,
                })
                .await?;
        }
        Ok(())
    }

    /// Removes only inactive owner relations using the version read before the authorization lookup.
    async fn reconcile_registration(
        &self,
        event: &DeviceTokenEndpointOutboxEntity,
        owners: &RegistrationOwners,
    ) -> Result<(), RepositoryError> {
        let Some(mut endpoint) = self.repository.find(&event.key).await? else {
            return Ok(());
        };
        if endpoint.version < event.version {
            return Err(RepositoryError::Validation(
                "committed device-token registration version is not visible".into(),
            ));
        }
        for owner in endpoint.owner_snapshot.clone() {
            if !endpoint.owner_snapshot.contains(&owner)
                || owners
                    .is_active(&DevicePushTokenScope {
                        tenant_id: event.key.tenant_id,
                        app_id: event.key.app_id,
                        user_id: owner.user_id,
                        device_id: owner.device_id,
                    })
                    .await?
            {
                continue;
            }
            self.repository
                .unregister(
                    &event.key,
                    owner,
                    endpoint.owner_snapshot,
                    Some(endpoint.version),
                )
                .await?;
            let Some(current) = self.repository.find(&event.key).await? else {
                break;
            };
            endpoint = current;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::collections::BTreeSet;
    use std::sync::Mutex;

    use crate::repository::{
        DeviceTokenEndpoint, DeviceTokenEndpointOwnerScope, DeviceTokenOwnerRelation,
        RegisterDeviceTokenEndpoint,
    };

    #[test]
    fn should_encode_opaque_endpoint_identity_when_invalidation_is_published() {
        let event = DeviceTokenEndpointInvalidation {
            event_id: Uuid::from_u128(7),
            key: DeviceTokenEndpointKey {
                tenant_id: Uuid::from_u128(8),
                app_id: 9,
                token_type: 1,
                app_sandbox: true,
                token_hash: "hash-only".to_string(),
            },
            version: 3,
            kind: DeviceTokenEndpointOutboxKind::EndpointRemoved,
        };

        let envelope = DeviceTokenEndpointInvalidationEnvelope::from_invalidation(&event);

        assert_eq!(envelope.event_id, event.event_id);
        assert_eq!(envelope.tenant_id, event.key.tenant_id);
        assert_eq!(envelope.app_id, event.key.app_id);
        assert_eq!(envelope.token_type, event.key.token_type);
        assert_eq!(envelope.app_sandbox, event.key.app_sandbox);
        assert_eq!(envelope.token_hash, event.key.token_hash);
        assert_eq!(envelope.version, event.version);
        assert_eq!(envelope.kind, "endpoint_removed");
    }

    type RecordedFailure = (Uuid, String, String, String, DateTime<Utc>);

    #[derive(Default)]
    struct RecordingRepository {
        claimed: Mutex<Vec<DeviceTokenEndpointOutboxEntity>>,
        delivered: Mutex<Vec<(Uuid, String, String)>>,
        failed: Mutex<Vec<RecordedFailure>>,
    }

    #[async_trait]
    impl DeviceTokenEndpointRepository for RecordingRepository {
        async fn register(
            &self,
            _request: RegisterDeviceTokenEndpoint,
        ) -> Result<DeviceTokenEndpoint, RepositoryError> {
            Err(RepositoryError::Configuration("unused".into()))
        }

        async fn unregister(
            &self,
            _key: &DeviceTokenEndpointKey,
            _caller: DeviceTokenOwnerRelation,
            _owner_snapshot: BTreeSet<DeviceTokenOwnerRelation>,
            _expected_version: Option<u64>,
        ) -> Result<bool, RepositoryError> {
            Err(RepositoryError::Configuration("unused".into()))
        }

        async fn find(
            &self,
            _key: &DeviceTokenEndpointKey,
        ) -> Result<Option<DeviceTokenEndpoint>, RepositoryError> {
            Err(RepositoryError::Configuration("unused".into()))
        }

        async fn list_for_owner(
            &self,
            _scope: &DeviceTokenEndpointOwnerScope,
        ) -> Result<Vec<DeviceTokenEndpoint>, RepositoryError> {
            Err(RepositoryError::Configuration("unused".into()))
        }

        async fn list_outbox(
            &self,
            _key: &DeviceTokenEndpointKey,
        ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, RepositoryError> {
            Err(RepositoryError::Configuration("unused".into()))
        }

        async fn claim_due(
            &self,
            _lease_owner: &str,
            _now: DateTime<Utc>,
            _lease_duration: Duration,
            _limit: usize,
        ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, RepositoryError> {
            Ok(std::mem::take(
                &mut *self.claimed.lock().expect("claim lock"),
            ))
        }

        async fn mark_delivery_failed(
            &self,
            _event_id: Uuid,
            _lease_owner: &str,
            _lease_token: &str,
            _error: &str,
            _next_attempt_at: DateTime<Utc>,
        ) -> Result<(), RepositoryError> {
            self.failed.lock().expect("failure lock").push((
                _event_id,
                _lease_owner.to_owned(),
                _lease_token.to_owned(),
                _error.to_owned(),
                _next_attempt_at,
            ));
            Ok(())
        }

        async fn mark_delivered(
            &self,
            event_id: Uuid,
            lease_owner: &str,
            lease_token: &str,
        ) -> Result<(), RepositoryError> {
            self.delivered.lock().expect("delivery lock").push((
                event_id,
                lease_owner.to_owned(),
                lease_token.to_owned(),
            ));
            Ok(())
        }
    }

    #[derive(Default)]
    struct RecordingPublisher {
        events: Mutex<Vec<DeviceTokenEndpointInvalidation>>,
        failure: Mutex<Option<String>>,
    }

    #[async_trait]
    impl DeviceTokenEndpointInvalidationPublisher for RecordingPublisher {
        async fn publish(&self, event: DeviceTokenEndpointInvalidation) -> Result<(), String> {
            self.events.lock().expect("publisher lock").push(event);
            self.failure
                .lock()
                .expect("failure lock")
                .clone()
                .map_or(Ok(()), Err)
        }
    }

    fn event() -> DeviceTokenEndpointOutboxEntity {
        let now = Utc::now();
        DeviceTokenEndpointOutboxEntity {
            event_id: Uuid::new_v4(),
            key: DeviceTokenEndpointKey {
                tenant_id: Uuid::new_v4(),
                app_id: 17,
                token_type: 2,
                app_sandbox: false,
                token_hash: "hash-a".into(),
            },
            version: 3,
            kind: DeviceTokenEndpointOutboxKind::OwnerSetReplaced,
            status: crate::repository::DeviceTokenEndpointOutboxStatus::Leased,
            retry_count: 0,
            next_attempt_at: now,
            lease_owner: Some("node-a".into()),
            lease_token: Some(Uuid::new_v4()),
            lease_expires_at: Some(now + chrono::Duration::seconds(30)),
            last_error: None,
            created_at: now,
            delivered_at: None,
        }
    }

    #[tokio::test]
    async fn should_publish_claimed_invalidation_and_ack_lease() {
        // given
        let event = event();
        let repository = Arc::new(RecordingRepository::default());
        repository
            .claimed
            .lock()
            .expect("claim lock")
            .push(event.clone());
        let publisher = Arc::new(RecordingPublisher::default());
        let dispatcher = DeviceTokenEndpointOutboxDispatcher::new_with_lease_owner(
            Arc::clone(&repository) as Arc<dyn DeviceTokenEndpointRepository>,
            Arc::clone(&publisher) as Arc<dyn DeviceTokenEndpointInvalidationPublisher>,
            "node-a",
        );

        // when
        let delivered = dispatcher.dispatch_due(Utc::now(), 8).await.unwrap();

        // then
        assert_eq!(delivered, 1);
        assert_eq!(
            publisher.events.lock().expect("publisher lock").as_slice(),
            &[DeviceTokenEndpointInvalidation {
                event_id: event.event_id,
                key: event.key.clone(),
                version: event.version,
                kind: event.kind,
            }]
        );
        assert_eq!(repository.delivered.lock().expect("delivery lock").len(), 1);
    }

    #[tokio::test]
    async fn should_return_failed_invalidation_to_retry_queue() {
        // given
        let event = event();
        let repository = Arc::new(RecordingRepository::default());
        repository
            .claimed
            .lock()
            .expect("claim lock")
            .push(event.clone());
        let publisher = Arc::new(RecordingPublisher {
            events: Mutex::new(Vec::new()),
            failure: Mutex::new(Some("broker unavailable".into())),
        });
        let dispatcher = DeviceTokenEndpointOutboxDispatcher::new_with_lease_owner(
            Arc::clone(&repository) as Arc<dyn DeviceTokenEndpointRepository>,
            Arc::clone(&publisher) as Arc<dyn DeviceTokenEndpointInvalidationPublisher>,
            "node-a",
        );
        let now = Utc::now();

        // when
        let delivered = dispatcher.dispatch_due(now, 8).await.unwrap();

        // then
        assert_eq!(delivered, 0);
        assert_eq!(repository.delivered.lock().expect("delivery lock").len(), 0);
        let failed = repository.failed.lock().expect("failure lock");
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, event.event_id);
        assert_eq!(failed[0].3, "broker unavailable");
        assert!(failed[0].4 > now);
    }
}
