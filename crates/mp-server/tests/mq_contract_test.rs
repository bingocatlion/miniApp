//! Common notification bus contract for the available adapters.

#[path = "contract/mq.rs"]
mod contract;

use mp_server::mq::{MqBackend, MqConfig};

/// The public Basu client delegates its topic and health operations.
#[tokio::test]
async fn basu_client_dispatches_topic_operations() {
    contract::client_round_trip(
        MqConfig::builder()
            .backend(MqBackend::Basu)
            .build()
            .unwrap(),
        "basu",
    )
    .await;
}

/// Two Basu consumers on the same topic share the group's messages.
#[tokio::test]
async fn basu_consumer_groups() {
    contract::consumer_groups(
        MqConfig::builder()
            .backend(MqBackend::Basu)
            .build()
            .unwrap(),
        "basu",
    )
    .await;
}

/// The public NATS client delegates topic operations to JetStream.
#[cfg(feature = "mq-nats")]
#[tokio::test]
async fn nats_client_dispatches_topic_operations() {
    contract::client_round_trip(nats_config(true), "nats").await;
}

/// The same queue-group behavior applies to a persistent JetStream consumer.
#[cfg(feature = "mq-nats")]
#[tokio::test]
async fn nats_jetstream_consumer_groups() {
    contract::consumer_groups(nats_config(true), "nats").await;
}

/// The platform's Core NATS publishes to one member of each subscribed group.
#[cfg(feature = "mq-nats")]
#[tokio::test]
async fn nats_core_consumer_groups() {
    contract::consumer_groups(nats_config(false), "nats").await;
}

/// Isolate subjects and, when enabled, stream names on the disposable broker.
#[cfg(feature = "mq-nats")]
fn nats_config(use_jetstream: bool) -> MqConfig {
    use mp_server::mq::NatsConfig;

    let url = std::env::var("MP_TEST_NATS_URL").expect("isolated NATS fixture");
    MqConfig::builder()
        .backend(MqBackend::Nats)
        .endpoint(url)
        .nats(NatsConfig {
            use_jetstream,
            subject_prefix: Some(format!("mp_contract_{}", uuid::Uuid::new_v4().simple())),
            ..NatsConfig::default()
        })
        .build()
        .unwrap()
}
