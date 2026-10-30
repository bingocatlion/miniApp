#![cfg(all(feature = "diesel-backend", feature = "mq-nats"))]

#[path = "support/device_token_endpoint_outbox_cluster_contract.rs"]
mod cluster_contract;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use diesel::r2d2::{ConnectionManager, Pool};
use futures_util::StreamExt;
use mp_server::db::DbConnection;
use mp_server::mq::{
    MessageQueueAdapter, MqBackend, MqConfig, NatsAdapter, NatsConfig, TopicManager,
};
use mp_server::repository::diesel_impl::DieselDeviceTokenEndpointRepository;
use mp_server::repository::{
    DeviceTokenEndpointKey, DeviceTokenEndpointOutboxStatus, DeviceTokenEndpointRepository,
    DeviceTokenOwnerRelation, RegisterDeviceTokenEndpoint,
};
use mp_server::services::{
    DeviceTokenEndpointInvalidationEnvelope, DeviceTokenEndpointOutboxDispatcher,
    MqDeviceTokenEndpointInvalidationPublisher, DEVICE_TOKEN_ENDPOINT_INVALIDATION_MQ_TOPIC,
};
use uuid::Uuid;

const APP_ID: i64 = 904;

/// Open the task-owned PostgreSQL pool selected by the runner's database URL.
fn postgres_pool() -> mp_server::db::DbPool {
    let database_url = std::env::var("DATABASE_URL")
        .expect("DATABASE_URL is required for the PostgreSQL/NATS endpoint-outbox contract");
    Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<DbConnection>::new(database_url))
        .expect("build PostgreSQL endpoint-outbox pool")
}

/// Proves a PostgreSQL endpoint outbox is settled only after JetStream accepts
/// its opaque invalidation message.
#[tokio::test]
#[ignore = "slow: requires PostgreSQL and NATS JetStream; run crates/mp-server/scripts/device-token-endpoint-outbox-postgres-nats-docker-test.sh"]
async fn postgres_endpoint_outbox_delivers_opaque_invalidation_after_broker_ack() {
    // given
    let endpoint =
        std::env::var("MP_TEST_NATS_URL").unwrap_or_else(|_| "nats://127.0.0.1:4222".to_owned());
    let run_id = Uuid::new_v4().simple().to_string();
    let subject_prefix = format!("mp.device-token-endpoint-outbox.postgres.{run_id}");
    let consumer_group = format!("device-token-endpoint-postgres-observer-{run_id}");
    let config = MqConfig::builder()
        .backend(MqBackend::Nats)
        .endpoint(endpoint)
        .client_id(format!(
            "mp-device-token-endpoint-postgres-producer-{run_id}"
        ))
        .nats(NatsConfig {
            subject_prefix: Some(subject_prefix),
            use_jetstream: true,
            ..NatsConfig::default()
        })
        .build()
        .expect("NATS config should be valid");
    let adapter = Arc::new(
        NatsAdapter::new(&config)
            .await
            .expect("NATS JetStream should be reachable"),
    );
    adapter
        .create_topic(DEVICE_TOKEN_ENDPOINT_INVALIDATION_MQ_TOPIC, 1, 1)
        .await
        .expect("create isolated endpoint invalidation topic");
    let mut received_messages = adapter
        .subscribe_with_group(
            DEVICE_TOKEN_ENDPOINT_INVALIDATION_MQ_TOPIC,
            Some(&consumer_group),
        )
        .await
        .expect("start durable endpoint invalidation observer before dispatch");
    let repository = Arc::new(DieselDeviceTokenEndpointRepository::new(postgres_pool()));
    let key = DeviceTokenEndpointKey {
        tenant_id: Uuid::new_v4(),
        app_id: APP_ID,
        token_type: 2,
        app_sandbox: false,
        token_hash: format!("opaque-postgres-token-hash-{run_id}"),
    };
    let owner = DeviceTokenOwnerRelation {
        user_id: 4_244,
        device_id: 33,
    };
    let encrypted_token = b"postgres-encrypted-token-must-not-reach-the-broker".to_vec();
    repository
        .register(RegisterDeviceTokenEndpoint {
            key: key.clone(),
            encrypted_token: encrypted_token.clone(),
            token_key_version: 7,
            encrypted_secret: Some(b"postgres-encrypted-secret-must-not-reach-the-broker".to_vec()),
            secret_key_version: Some(8),
            no_muted: false,
            caller: owner,
            owner_snapshot: BTreeSet::from([owner]),
            expected_version: None,
        })
        .await
        .expect("persist native PostgreSQL endpoint mutation and durable outbox intent");
    let pending = repository
        .list_outbox(&key)
        .await
        .expect("read native PostgreSQL pending endpoint intent");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].status, DeviceTokenEndpointOutboxStatus::Pending);

    let publisher = Arc::new(MqDeviceTokenEndpointInvalidationPublisher::new(
        Arc::clone(&adapter) as Arc<dyn MessageQueueAdapter>,
        DEVICE_TOKEN_ENDPOINT_INVALIDATION_MQ_TOPIC,
    ));
    let dispatcher = DeviceTokenEndpointOutboxDispatcher::new_with_lease_owner(
        Arc::clone(&repository) as Arc<dyn DeviceTokenEndpointRepository>,
        publisher,
        format!("device-token-endpoint-postgres-producer-{run_id}"),
    );

    // when
    assert_eq!(
        dispatcher
            .dispatch_due(Utc::now(), 8)
            .await
            .expect("broker-acknowledged invalidation should mark the exact lease delivered"),
        1
    );

    // then
    let received = tokio::time::timeout(Duration::from_secs(5), received_messages.next())
        .await
        .expect("JetStream observer must receive the durable endpoint invalidation")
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
        .windows(b"postgres-encrypted-secret-must-not-reach-the-broker".len())
        .any(|bytes| bytes == b"postgres-encrypted-secret-must-not-reach-the-broker"));
    received
        .ack()
        .await
        .expect("JetStream observer acknowledgement should succeed");

    let delivered = repository
        .list_outbox(&key)
        .await
        .expect("read broker-acknowledged native PostgreSQL outbox intent");
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].event_id, pending[0].event_id);
    assert_eq!(
        delivered[0].status,
        DeviceTokenEndpointOutboxStatus::Delivered
    );
    assert_eq!(delivered[0].retry_count, 0);
    assert!(delivered[0].delivered_at.is_some());

    adapter
        .delete_topic(DEVICE_TOKEN_ENDPOINT_INVALIDATION_MQ_TOPIC)
        .await
        .expect("delete isolated endpoint invalidation topic");
}

/// Proves PostgreSQL retains a failed node's endpoint intent for node B.
#[tokio::test]
#[ignore = "slow: requires PostgreSQL and NATS JetStream; run crates/mp-server/scripts/device-token-endpoint-outbox-postgres-nats-docker-test.sh"]
async fn postgres_endpoint_outbox_retries_on_second_node_after_node_a_failure() {
    let repository = Arc::new(DieselDeviceTokenEndpointRepository::new(postgres_pool()));

    cluster_contract::assert_endpoint_outbox_fails_over_to_second_node(
        repository as Arc<dyn DeviceTokenEndpointRepository>,
        APP_ID,
        "postgres",
    )
    .await;
}
