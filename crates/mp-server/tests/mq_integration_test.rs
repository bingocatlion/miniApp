//! MQ 集成测试
//!
//! Migration S2 removed the Kafka / Redpanda / Fluvio / Iggy / RobustMQ backends; the node bus is NATS only
//! (feature `mq-nats`, backend-copy-plan §2.6). The test runs against the throwaway NATS (JetStream) server of
//! `MP_TEST_ENV_NATS=1 scripts/migrate/test-env.sh run -- ...`; a missing `MP_TEST_NATS_URL` fails it instead of
//! skipping it (AI-TDD strict mode). Without `mq-nats` this target has no tests because the NATS adapter is unavailable.

#![cfg(feature = "mq-nats")]

use std::time::Duration;

use futures_util::StreamExt;
use mp_server::mq::{
    Message, MessageQueueAdapter, MqBackend, MqConfig, NatsAdapter, NatsConfig, TopicManager,
};
use tokio::time::timeout;

/// 操作超时时间
const OP_TIMEOUT: Duration = Duration::from_secs(5);

fn nats_url() -> String {
    std::env::var("MP_TEST_NATS_URL").expect(
        "MP_TEST_NATS_URL must point at a throwaway NATS server; run under \
         `MP_TEST_ENV_NATS=1 scripts/migrate/test-env.sh run -- ...`",
    )
}

#[tokio::test]
async fn nats_jetstream_topic_round_trips_published_messages_in_order() {
    // An isolated subject prefix per run: the JetStream stream is named after it.
    let prefix = format!("mp_test_{}", uuid::Uuid::new_v4().simple());
    let config = MqConfig::builder()
        .backend(MqBackend::Nats)
        .endpoint(nats_url())
        .client_id(format!("mp-mq-integration-{}", std::process::id()))
        .nats(NatsConfig {
            subject_prefix: Some(prefix),
            use_jetstream: true,
            ..NatsConfig::default()
        })
        .build()
        .expect("build JetStream config");
    let adapter = NatsAdapter::new(&config).await.expect("connect JetStream");
    let topic = "roundtrip";
    adapter
        .create_topic(topic, 1, 1)
        .await
        .expect("create JetStream topic");

    let first = adapter
        .send_message(topic, Message::new(&b"first"[..]))
        .await
        .expect("publish first");
    let second = adapter
        .send_message(topic, Message::new(&b"second"[..]))
        .await
        .expect("publish second");
    assert!(
        second > first,
        "JetStream sequence must grow: {first:?} -> {second:?}"
    );

    let mut stream = adapter.subscribe(topic).await.expect("subscribe topic");
    for expected in [&b"first"[..], &b"second"[..]] {
        let received = timeout(OP_TIMEOUT, stream.next())
            .await
            .expect("message within timeout")
            .expect("subscription still open")
            .expect("receive message");
        assert_eq!(received.payload(), expected);
    }

    adapter.delete_topic(topic).await.expect("delete topic");
}
