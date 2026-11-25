//! Common notification bus contract for the available adapters.

#[path = "contract/mq.rs"]
mod contract;

use mp_server::mq::{MqBackend, MqConfig};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

/// The public Basu client delegates its topic and health operations.
#[tokio::test]
async fn basu_client_dispatches_topic_operations() {
    contract::client_round_trip(basu_config(), "basu").await;
}

/// Two Basu consumers on the same topic share the group's messages.
#[tokio::test]
async fn basu_consumer_groups() {
    contract::consumer_groups(basu_config(), "basu").await;
}

/// Basu accepts both acknowledgements and rejects without scheduling a retry.
#[tokio::test]
async fn basu_acknowledgements() {
    contract::acknowledgements(basu_config(), Some("workers"), false).await;
}

/// The publisher can read the notification locally, while a second process cannot.
#[tokio::test]
async fn basu_is_process_local() {
    const CHILD: &str = "MP_TEST_BASU_PROCESS_PROBE";
    const READY: &str = "basu probe ready";
    const PUBLISHED: &str = "parent published";
    const DEADLINE: Duration = Duration::from_secs(5);

    let bus = mp_server::mq::MqClient::new(basu_config()).await.unwrap();
    let topic = "process_local";
    bus.create_topic(topic, 1, 1).await.unwrap();
    let mut subscriber = bus.subscribe(topic).await.unwrap();

    if std::env::var_os(CHILD).is_some() {
        println!("{READY}");
        let mut signal = String::new();
        tokio::time::timeout(
            DEADLINE,
            BufReader::new(tokio::io::stdin()).read_line(&mut signal),
        )
        .await
        .expect("parent signalled its publish")
        .unwrap();
        assert_eq!(signal.trim_end(), PUBLISHED);
        assert!(
            tokio::time::timeout(Duration::from_millis(250), subscriber.next())
                .await
                .is_err()
        );
        return;
    }

    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "basu_is_process_local", "--nocapture"])
        .env(CHILD, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    tokio::time::timeout(DEADLINE, async {
        while let Some(line) = output.next_line().await.unwrap() {
            if line == READY {
                return;
            }
        }
        panic!("Basu child exited before subscribing");
    })
    .await
    .expect("child confirmed subscription");
    bus.send(topic, b"private").await.unwrap();
    let received = contract::receive(&mut subscriber).await;
    assert_eq!(received.payload(), b"private");
    received.ack().await.unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{PUBLISHED}\n").as_bytes())
        .await
        .unwrap();
    let status = tokio::time::timeout(DEADLINE, child.wait())
        .await
        .expect("child completed the isolation check")
        .unwrap();
    assert!(
        status.success(),
        "Basu child isolation check failed: {status}"
    );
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

/// Core NATS acknowledgements are local, with no broker redelivery.
#[cfg(feature = "mq-nats")]
#[tokio::test]
async fn nats_core_acknowledgements() {
    contract::acknowledgements(nats_config(false), Some("workers"), false).await;
}

/// JetStream redelivers a rejected message on a durable pull consumer.
#[cfg(feature = "mq-nats")]
#[tokio::test]
async fn nats_jetstream_group_acknowledgements() {
    contract::acknowledgements(nats_config(true), Some("workers"), true).await;
}

/// JetStream redelivers a rejected message on an ephemeral push consumer.
#[cfg(feature = "mq-nats")]
#[tokio::test]
async fn nats_jetstream_acknowledgements() {
    contract::acknowledgements(nats_config(true), None, true).await;
}

/// Create the default process-local adapter through the public factory configuration.
fn basu_config() -> MqConfig {
    MqConfig::builder()
        .backend(MqBackend::Basu)
        .build()
        .unwrap()
}

/// Isolate subjects and, when enabled, stream names on the disposable broker.
#[cfg(feature = "mq-nats")]
fn nats_config(use_jetstream: bool) -> MqConfig {
    use mp_server::mq::NatsConfig;

    let url = std::env::var("MP_TEST_NATS_URL").expect(
        "run against an isolated broker with MP_TEST_ENV_NATS=1 scripts/migrate/test-env.sh run",
    );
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
