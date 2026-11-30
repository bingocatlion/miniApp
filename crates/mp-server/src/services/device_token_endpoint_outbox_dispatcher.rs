//! Host broker and authority adapters for endpoint invalidation intents.

use std::{ops::Deref, sync::Arc, time::Duration};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use tokio::sync::broadcast;
use uuid::Uuid;

#[cfg(feature = "mq-nats")]
use crate::mq::{Message, MessageQueueAdapter};
use crate::repository::{
    AuthRefreshSessionRepository, DevicePushTokenScope, DeviceTokenEndpointOutboxEntity,
    DeviceTokenEndpointRepository, RepositoryError,
};
#[cfg(test)]
use crate::repository::{DeviceTokenEndpointKey, DeviceTokenEndpointOutboxKind};
use crate::services::device_token_registration::HostEndpointStore;
#[cfg(feature = "mq-nats")]
use crate::updates::event_bus::mq_adapter::MqEventProducerAdapter;
pub use mp_im::push::endpoint_outbox::{
    DeviceTokenEndpointInvalidation, DeviceTokenEndpointInvalidationEnvelope,
    DeviceTokenEndpointInvalidationPublisher,
};
use mp_im::push::{
    endpoint_outbox::{
        DeviceTokenEndpointOutboxDispatcher as SharedDispatcher, DeviceTokenOutboxStore,
    },
    token_registration::DeviceTokenLogoutAuthority,
};

/// Dedicated internal topic for device-token endpoint cache invalidations.
#[cfg(feature = "mq-nats")]
pub const DEVICE_TOKEN_ENDPOINT_INVALIDATION_MQ_TOPIC: &str = "device-token.invalidations";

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

/// Adapts the host's refresh-session lookup to the shared owner check.
struct GatewayOwners(Arc<dyn AuthRefreshSessionRepository>);

#[async_trait]
impl DeviceTokenLogoutAuthority<RepositoryError> for GatewayOwners {
    /// Checks the current legacy authorization for the exact device owner.
    async fn has_active_device_owner(
        &self,
        scope: &DevicePushTokenScope,
    ) -> Result<bool, RepositoryError> {
        self.0.has_active_device_owner(scope).await
    }
}

#[async_trait]
impl<R> DeviceTokenOutboxStore for HostEndpointStore<R>
where
    R: Deref + Send + Sync,
    R::Target: DeviceTokenEndpointRepository,
{
    /// Claims outbox rows with the host's current native backend.
    async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, RepositoryError> {
        self.0
            .claim_due(lease_owner, now, lease_duration, limit)
            .await
    }

    /// Records a failed publish or owner lookup using the same lease.
    async fn mark_delivery_failed(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
        error: &str,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        self.0
            .mark_delivery_failed(event_id, lease_owner, lease_token, error, next_attempt_at)
            .await
    }

    /// Confirms delivery under the current lease.
    async fn mark_delivered(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
    ) -> Result<(), RepositoryError> {
        self.0
            .mark_delivered(event_id, lease_owner, lease_token)
            .await
    }
}

/// Adapts host storage, authority and broker configuration to the shared dispatcher.
pub struct DeviceTokenEndpointOutboxDispatcher(SharedDispatcher<RepositoryError>);

impl DeviceTokenEndpointOutboxDispatcher {
    /// Constructs a dispatcher with a stable node-scoped lease owner.
    pub fn new(
        repository: Arc<dyn DeviceTokenEndpointRepository>,
        publisher: Arc<dyn DeviceTokenEndpointInvalidationPublisher>,
    ) -> Self {
        Self::new_with_lease_owner(repository, publisher, Self::node_lease_owner())
    }

    /// Constructs a dispatcher with an explicit lease owner.
    pub fn new_with_lease_owner(
        repository: Arc<dyn DeviceTokenEndpointRepository>,
        publisher: Arc<dyn DeviceTokenEndpointInvalidationPublisher>,
        lease_owner: impl Into<String>,
    ) -> Self {
        Self(SharedDispatcher::new(
            Arc::new(HostEndpointStore(repository)),
            Ok(Some(publisher)),
            lease_owner.into(),
        ))
    }

    /// Validates active legacy owners before completing an intent.
    pub fn new_for_registration_recovery(
        repository: Arc<dyn DeviceTokenEndpointRepository>,
        sessions: Arc<dyn AuthRefreshSessionRepository>,
        publisher: Result<Option<Arc<dyn DeviceTokenEndpointInvalidationPublisher>>, String>,
    ) -> Self {
        Self(
            SharedDispatcher::new(
                Arc::new(HostEndpointStore(repository)),
                publisher,
                Self::node_lease_owner(),
            )
            .with_owner_activity(Arc::new(GatewayOwners(sessions))),
        )
    }

    /// Selects platform device authority for gateways that accept platform credentials.
    #[cfg(feature = "diesel-backend")]
    pub(crate) fn with_platform_owners(
        self,
        authority: Arc<dyn DeviceTokenLogoutAuthority<RepositoryError>>,
    ) -> Self {
        Self(self.0.with_owner_activity(authority))
    }

    /// Hands the configured repository and broker adapters to the shared runtime.
    pub(crate) fn into_shared(self) -> SharedDispatcher<RepositoryError> {
        self.0
    }

    /// Chooses a stable process identity for outbox leases.
    fn node_lease_owner() -> String {
        im_protocol::server::configured_cluster_node_label()
            .unwrap_or_else(|| format!("device-token-endpoint-outbox:{}", std::process::id()))
    }

    /// Overrides the retry delay for runtime tuning and deterministic tests.
    pub fn with_retry_delay(self, retry_delay: Duration) -> Self {
        Self(self.0.with_retry_delay(retry_delay))
    }

    /// Delivers one bounded due batch and retains failures for retry.
    pub async fn dispatch_due(
        &self,
        now: DateTime<Utc>,
        limit: usize,
    ) -> Result<usize, RepositoryError> {
        self.0.dispatch_due(now, limit).await
    }

    /// Recovers durable intents until the owning gateway shuts down.
    pub async fn run_until_shutdown(
        &self,
        shutdown_rx: broadcast::Receiver<()>,
        poll_interval: Duration,
        batch_limit: usize,
    ) {
        self.0
            .run_until_shutdown(shutdown_rx, poll_interval, batch_limit)
            .await;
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

    #[derive(Default)]
    struct BlockingPublisher {
        started: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }

    #[async_trait]
    impl DeviceTokenEndpointInvalidationPublisher for BlockingPublisher {
        /// Keeps the claimed event in flight until the test allows broker acknowledgement.
        async fn publish(&self, _event: DeviceTokenEndpointInvalidation) -> Result<(), String> {
            self.started.notify_one();
            self.release.notified().await;
            Ok(())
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

    /// Shutting down the compatibility gateway waits for broker acknowledgement and lease settlement.
    #[tokio::test(start_paused = true)]
    async fn should_drain_endpoint_outbox_when_compatibility_gateway_stops() {
        use crate::messaging::{
            protocol_server::{ProtocolServer, ProtocolServerConfig},
            protocol_storage::{
                build_protocol_storage, ProtocolStorageBackend, ProtocolStorageConfig,
            },
        };
        use tokio::time::timeout;

        // given
        let storage = build_protocol_storage(&ProtocolStorageConfig {
            backend: ProtocolStorageBackend::Memory,
            postgres_url: None,
        })
        .unwrap();
        let mut gateway =
            ProtocolServer::new_with_storage(ProtocolServerConfig::default(), Arc::new(storage))
                .await
                .unwrap();
        let event = event();
        let expected = (
            event.event_id,
            "node-a".to_owned(),
            event.lease_token.unwrap().to_string(),
        );
        let repository = Arc::new(RecordingRepository::default());
        repository.claimed.lock().unwrap().push(event);
        let publisher = Arc::new(BlockingPublisher::default());
        gateway.set_device_token_endpoint_outbox_dispatcher(
            DeviceTokenEndpointOutboxDispatcher::new_with_lease_owner(
                repository.clone(),
                publisher.clone(),
                "node-a",
            ),
        );
        gateway.start_shared().await.unwrap();
        timeout(Duration::from_secs(2), publisher.started.notified())
            .await
            .expect("the worker starts publishing its claimed event");

        // when
        let first_stop = timeout(Duration::from_secs(1), gateway.request_shutdown()).await;

        // then
        assert!(
            first_stop.is_err(),
            "gateway returned before the outbox event settled"
        );
        assert!(repository.delivered.lock().unwrap().is_empty());
        publisher.release.notify_one();
        timeout(Duration::from_secs(1), gateway.request_shutdown())
            .await
            .expect("the restarted waiter finishes after broker acknowledgement")
            .unwrap();
        assert_eq!(repository.delivered.lock().unwrap().as_slice(), &[expected]);
    }
}
