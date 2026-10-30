#![cfg(feature = "mq-nats")]

use std::sync::Arc;
use std::time::Duration;

use mp_server::messaging::update_state::UpdateStateManager;
use mp_server::mq::{
    MessageQueueAdapter, MqBackend, MqConfig, NatsAdapter, NatsConfig, TopicManager,
};
use mp_server::repository::{AuthorizationPolicyEntity, AuthorizationPolicyScope};
use mp_server::services::authorization_policy_cache::AuthorizationPolicyCache;
use mp_server::updates::backends::memory::{MemoryCleanupTaskStore, MemoryQtsCounter};
use mp_server::updates::event_bus::consumer::WriteEventConsumer;
use mp_server::updates::event_bus::mq_adapter::{MqEventConsumerAdapter, MqEventProducerAdapter};
use mp_server::updates::traits::cleanup::CleanupTaskStore;
use mp_server::updates::traits::counters::QtsCounter;
use mp_server::updates::types::UpdatesEvent;
use uuid::Uuid;

const TOPIC: &str = "updates.events";

fn nats_config(endpoint: &str, subject_prefix: &str, client_id: String) -> MqConfig {
    MqConfig::builder()
        .backend(MqBackend::Nats)
        .endpoint(endpoint.to_owned())
        .client_id(client_id)
        .nats(NatsConfig {
            subject_prefix: Some(subject_prefix.to_owned()),
            use_jetstream: true,
            ..NatsConfig::default()
        })
        .build()
        .expect("NATS config should be valid")
}

fn policy_event(
    tenant_id: &str,
    app_id: i64,
    user_id: i64,
    version: i64,
    request_id: &str,
) -> UpdatesEvent {
    UpdatesEvent::AuthorizationPolicyChanged {
        tenant_id: tenant_id.to_owned(),
        app_id,
        user_id,
        policy_version: version,
        request_id: request_id.to_owned(),
        origin_node_id: Some("policy-origin-node".to_owned()),
    }
}

fn policy_consumer(
    adapter: Arc<dyn MessageQueueAdapter>,
    group: String,
    policy_cache: Arc<AuthorizationPolicyCache>,
) -> WriteEventConsumer<MqEventConsumerAdapter> {
    WriteEventConsumer::new(
        MqEventConsumerAdapter::new(adapter, TOPIC, Some(group)),
        Arc::new(UpdateStateManager::new()),
        Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
    )
    .with_authorization_policy_cache_invalidator(policy_cache)
}

/// Proves each independent NATS consumer group receives the same policy events
/// and each node retains only the highest version for every policy scope.
#[tokio::test]
#[ignore = "requires a real NATS broker with JetStream; run backend/scripts/authorization-policy-event-nats-docker-test.sh"]
async fn nats_two_node_policy_event_broadcasts_and_rejects_stale_versions() {
    let endpoint = std::env::var("UAKWEB_TEST_NATS_URL")
        .unwrap_or_else(|_| "nats://127.0.0.1:4222".to_owned());
    let run_id = Uuid::new_v4().simple().to_string();
    let subject_prefix = format!("uakweb.authorization-policy.test.{run_id}");

    let publisher = Arc::new(
        NatsAdapter::new(&nats_config(
            &endpoint,
            &subject_prefix,
            format!("uakweb-policy-publisher-{run_id}"),
        ))
        .await
        .expect("publisher NATS connection should be available"),
    );
    publisher
        .create_topic(TOPIC, 1, 1)
        .await
        .expect("create isolated policy event JetStream topic");

    let node_a = Arc::new(
        NatsAdapter::new(&nats_config(
            &endpoint,
            &subject_prefix,
            format!("uakweb-policy-node-a-{run_id}"),
        ))
        .await
        .expect("node A NATS connection should be available"),
    );
    let node_b = Arc::new(
        NatsAdapter::new(&nats_config(
            &endpoint,
            &subject_prefix,
            format!("uakweb-policy-node-b-{run_id}"),
        ))
        .await
        .expect("node B NATS connection should be available"),
    );

    let tenant_id = Uuid::new_v4().to_string();
    let second_tenant_id = Uuid::new_v4().to_string();
    let target_scope = AuthorizationPolicyScope {
        tenant_id: tenant_id.parse().expect("generated tenant UUID"),
        app_id: 71,
        user_id: 101,
    };
    let sibling_scope = AuthorizationPolicyScope {
        tenant_id: target_scope.tenant_id,
        app_id: 72,
        user_id: 101,
    };
    let cache_a = Arc::new(AuthorizationPolicyCache::default());
    let cache_b = Arc::new(AuthorizationPolicyCache::default());
    for cache in [&cache_a, &cache_b] {
        cache.put(AuthorizationPolicyEntity::new(
            target_scope.clone(),
            30,
            3,
            Uuid::new_v4(),
        ));
        cache.put(AuthorizationPolicyEntity::new(
            sibling_scope.clone(),
            30,
            3,
            Uuid::new_v4(),
        ));
    }
    let group_a = format!("policy-node-a-{run_id}");
    let group_b = format!("policy-node-b-{run_id}");
    let consumer_a = policy_consumer(
        node_a.clone() as Arc<dyn MessageQueueAdapter>,
        group_a,
        cache_a.clone(),
    );
    let consumer_b = policy_consumer(
        node_b.clone() as Arc<dyn MessageQueueAdapter>,
        group_b,
        cache_b.clone(),
    );
    let producer =
        MqEventProducerAdapter::new(publisher.clone() as Arc<dyn MessageQueueAdapter>, TOPIC);
    for event in [
        policy_event(&tenant_id, 71, 101, 1, "policy-v1"),
        policy_event(&tenant_id, 71, 101, 3, "policy-v3"),
        policy_event(&tenant_id, 71, 101, 2, "policy-v2-stale"),
        policy_event(&second_tenant_id, 72, 102, 5, "policy-other-scope"),
    ] {
        producer
            .publish_with_broker_ack(event)
            .await
            .expect("JetStream must acknowledge each policy event");
    }

    let (consumed_a, consumed_b) = tokio::time::timeout(Duration::from_secs(5), async {
        let mut consumed_a = 0;
        let mut consumed_b = 0;
        loop {
            // These are separate nodes, so their durable pull requests must
            // be in flight concurrently. Serial polling can leave node B's
            // consumer uncreated until node A's long pull batch expires.
            let (received_a, received_b) = tokio::join!(
                consumer_a.consume_once_async(10),
                consumer_b.consume_once_async(10),
            );
            consumed_a += received_a;
            consumed_b += received_b;
            if consumed_a == 4 && consumed_b == 4 {
                break (consumed_a, consumed_b);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("both independent consumer groups must receive all policy events");
    assert_eq!((consumed_a, consumed_b), (4, 4));

    for consumer in [&consumer_a, &consumer_b] {
        assert_eq!(
            consumer.authorization_policy_version(&tenant_id, 71, 101),
            Some(3),
            "stale v2 must not roll back the accepted v3 policy version",
        );
        assert_eq!(
            consumer.authorization_policy_version(&second_tenant_id, 72, 102),
            Some(5),
            "each node must retain the version for an independent tenant scope",
        );
    }
    for cache in [&cache_a, &cache_b] {
        assert!(
            cache.get(&target_scope).is_none(),
            "each real NATS node must evict only the accepted target policy scope"
        );
        assert!(
            cache.get(&sibling_scope).is_some(),
            "target invalidation must preserve the sibling app scope"
        );
    }

    publisher
        .delete_topic(TOPIC)
        .await
        .expect("delete isolated policy event JetStream topic");
}
