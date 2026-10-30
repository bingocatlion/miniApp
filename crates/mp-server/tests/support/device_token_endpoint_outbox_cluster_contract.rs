use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{Duration as ChronoDuration, Utc};
use futures_util::StreamExt;
use mp_server::mq::{
    MessageQueueAdapter, MqBackend, MqConfig, NatsAdapter, NatsConfig, TopicManager,
};
use mp_server::repository::{
    DeviceTokenEndpointKey, DeviceTokenEndpointOutboxStatus, DeviceTokenEndpointRepository,
    DeviceTokenOwnerRelation, RegisterDeviceTokenEndpoint,
};
use mp_server::services::{
    DeviceTokenEndpointInvalidation, DeviceTokenEndpointInvalidationEnvelope,
    DeviceTokenEndpointInvalidationPublisher, DeviceTokenEndpointOutboxDispatcher,
    MqDeviceTokenEndpointInvalidationPublisher, DEVICE_TOKEN_ENDPOINT_INVALIDATION_MQ_TOPIC,
};
use uuid::Uuid;

struct FailingPublisher;

#[async_trait]
impl DeviceTokenEndpointInvalidationPublisher for FailingPublisher {
    async fn publish(&self, _: DeviceTokenEndpointInvalidation) -> Result<(), String> {
        Err("node-a publisher is unavailable".to_owned())
    }
}

/// Prove that a retryable native endpoint intent can move from a failed node to
/// a second node and settle only after the second node receives a broker ACK.
pub async fn assert_endpoint_outbox_fails_over_to_second_node(
    repository: Arc<dyn DeviceTokenEndpointRepository>,
    app_id: i64,
    backend_name: &str,
) {
    let endpoint = std::env::var("UAKWEB_TEST_NATS_URL")
        .unwrap_or_else(|_| "nats://127.0.0.1:4222".to_owned());
    let run_id = Uuid::new_v4().simple().to_string();
    let subject_prefix =
        format!("uakweb.device-token-endpoint-outbox.cluster.{backend_name}.{run_id}");
    let observer_group = format!("device-token-endpoint-{backend_name}-cluster-observer-{run_id}");
    let adapter = Arc::new(
        NatsAdapter::new(
            &MqConfig::builder()
                .backend(MqBackend::Nats)
                .endpoint(endpoint)
                .client_id(format!(
                    "uakweb-device-token-endpoint-{backend_name}-node-b-{run_id}"
                ))
                .nats(NatsConfig {
                    subject_prefix: Some(subject_prefix),
                    use_jetstream: true,
                    ..NatsConfig::default()
                })
                .build()
                .expect("NATS cluster contract config should be valid"),
        )
        .await
        .expect("NATS JetStream should be reachable for the cluster contract"),
    );
    adapter
        .create_topic(DEVICE_TOKEN_ENDPOINT_INVALIDATION_MQ_TOPIC, 1, 1)
        .await
        .expect("create isolated endpoint invalidation topic");
    let mut received_messages = adapter
        .subscribe_with_group(
            DEVICE_TOKEN_ENDPOINT_INVALIDATION_MQ_TOPIC,
            Some(&observer_group),
        )
        .await
        .expect("start durable endpoint invalidation observer before failover");

    let key = DeviceTokenEndpointKey {
        tenant_id: Uuid::new_v4(),
        app_id,
        token_type: 2,
        app_sandbox: false,
        token_hash: format!("{backend_name}-cluster-opaque-token-hash-{run_id}"),
    };
    let owner = DeviceTokenOwnerRelation {
        user_id: 9_001,
        device_id: 9_101,
    };
    let encrypted_token =
        format!("{backend_name}-cluster-encrypted-token-must-not-reach-the-broker").into_bytes();
    let encrypted_secret =
        format!("{backend_name}-cluster-encrypted-secret-must-not-reach-the-broker").into_bytes();
    repository
        .register(RegisterDeviceTokenEndpoint {
            key: key.clone(),
            encrypted_token: encrypted_token.clone(),
            token_key_version: 7,
            encrypted_secret: Some(encrypted_secret.clone()),
            secret_key_version: Some(8),
            no_muted: false,
            caller: owner,
            owner_snapshot: BTreeSet::from([owner]),
            expected_version: None,
        })
        .await
        .expect("persist native endpoint mutation and durable outbox intent");
    let pending = repository
        .list_outbox(&key)
        .await
        .expect("read native pending endpoint intent");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].status, DeviceTokenEndpointOutboxStatus::Pending);

    let node_a = DeviceTokenEndpointOutboxDispatcher::new_with_lease_owner(
        Arc::clone(&repository),
        Arc::new(FailingPublisher),
        format!("{backend_name}-cluster-node-a-{run_id}"),
    );
    let first_attempt_at = Utc::now();
    assert_eq!(
        node_a
            .dispatch_due(first_attempt_at, 1)
            .await
            .expect("node A publisher error must remain retryable"),
        0
    );
    let retryable = repository
        .list_outbox(&key)
        .await
        .expect("read retryable endpoint intent after node A failure");
    assert_eq!(retryable.len(), 1);
    assert_eq!(retryable[0].event_id, pending[0].event_id);
    assert_eq!(
        retryable[0].status,
        DeviceTokenEndpointOutboxStatus::Pending
    );
    assert_eq!(retryable[0].retry_count, 1);
    assert_eq!(
        retryable[0].last_error.as_deref(),
        Some("node-a publisher is unavailable")
    );
    assert!(retryable[0].delivered_at.is_none());

    let node_b = DeviceTokenEndpointOutboxDispatcher::new_with_lease_owner(
        Arc::clone(&repository),
        Arc::new(MqDeviceTokenEndpointInvalidationPublisher::new(
            Arc::clone(&adapter) as Arc<dyn MessageQueueAdapter>,
            DEVICE_TOKEN_ENDPOINT_INVALIDATION_MQ_TOPIC,
        )),
        format!("{backend_name}-cluster-node-b-{run_id}"),
    );
    assert_eq!(
        node_b
            .dispatch_due(first_attempt_at + ChronoDuration::seconds(6), 1)
            .await
            .expect("node B must recover and publish the exact retryable endpoint intent"),
        1
    );

    let received = tokio::time::timeout(Duration::from_secs(5), received_messages.next())
        .await
        .expect("JetStream observer must receive node B's recovered invalidation")
        .expect("JetStream observer stream must remain open")
        .expect("JetStream observer must receive a valid message");
    assert_eq!(
        received.message.headers.get("type").map(String::as_str),
        Some("device_token_endpoint_invalidation")
    );
    let payload = received.message.payload.clone();
    let envelope: DeviceTokenEndpointInvalidationEnvelope =
        rmp_serde::from_slice(&payload).expect("decode opaque MessagePack invalidation envelope");
    assert_eq!(envelope.event_id, pending[0].event_id);
    assert_eq!(envelope.tenant_id, key.tenant_id);
    assert_eq!(envelope.app_id, key.app_id);
    assert_eq!(envelope.token_type, key.token_type);
    assert_eq!(envelope.app_sandbox, key.app_sandbox);
    assert_eq!(envelope.token_hash, key.token_hash);
    assert_eq!(envelope.version, 1);
    assert_eq!(envelope.kind, "registered");
    assert!(!payload
        .windows(encrypted_token.len())
        .any(|bytes| bytes == encrypted_token.as_slice()));
    assert!(!payload
        .windows(encrypted_secret.len())
        .any(|bytes| bytes == encrypted_secret.as_slice()));
    received
        .ack()
        .await
        .expect("JetStream observer acknowledgement should succeed");

    let delivered = repository
        .list_outbox(&key)
        .await
        .expect("read native endpoint intent after node B broker acknowledgement");
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].event_id, pending[0].event_id);
    assert_eq!(
        delivered[0].status,
        DeviceTokenEndpointOutboxStatus::Delivered
    );
    assert_eq!(delivered[0].retry_count, 1);
    assert!(delivered[0].delivered_at.is_some());

    adapter
        .delete_topic(DEVICE_TOKEN_ENDPOINT_INVALIDATION_MQ_TOPIC)
        .await
        .expect("delete isolated endpoint invalidation topic");
}
