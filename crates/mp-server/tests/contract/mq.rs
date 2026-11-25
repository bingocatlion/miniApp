//! Transport-independent topic, delivery-order, and consumer-group assertions.

use std::time::Duration;

use mp_server::mq::{Message, MqClient, MqConfig, ReceivedMessage, SubscriptionHandle};

const DEADLINE: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(200);

/// Exercise topic operations and ordered delivery through the client used by services.
pub async fn client_round_trip(config: MqConfig, backend: &str) {
    let configured_topic_name = config.nats.subject_prefix.clone();
    let client = MqClient::new(config).await.unwrap();
    assert_eq!(client.backend_name(), backend);
    assert!(client.health_check().await.unwrap().healthy);
    let topic = "roundtrip";
    assert!(!client.topic_exists(topic).await.unwrap());
    client.create_topic(topic, 1, 1).await.unwrap();
    assert!(client.topic_exists(topic).await.unwrap());

    let listed_name = configured_topic_name.as_deref().unwrap_or(topic);
    assert!(client
        .list_topics()
        .await
        .unwrap()
        .iter()
        .any(|name| name == listed_name));

    let first_offset = client.send(topic, b"first").await.unwrap();
    let mut subscriber = client.subscribe(topic).await.unwrap();
    let batch_offsets = client
        .send_batch(topic, &[b"second", b"third"])
        .await
        .unwrap();
    assert_eq!(batch_offsets.len(), 2);
    assert!(first_offset < batch_offsets[0] && batch_offsets[0] < batch_offsets[1]);

    let offsets = std::iter::once(first_offset).chain(batch_offsets);
    for (expected, offset) in [b"first".as_slice(), b"second", b"third"]
        .into_iter()
        .zip(offsets)
    {
        let message = receive(&mut subscriber).await;
        assert_eq!(message.payload(), expected);
        assert_eq!(message.offset, offset);
        message.ack().await.unwrap();
    }
    drop(subscriber);
    client.delete_topic(topic).await.unwrap();
    assert!(!client.topic_exists(topic).await.unwrap());
}

/// Every member is eligible, but each group receives one copy of each message in total.
pub async fn consumer_groups(config: MqConfig, backend: &str) {
    let client = MqClient::new(config).await.unwrap();
    assert_eq!(client.backend_name(), backend);
    let topic = "groups";
    client.create_topic(topic, 1, 1).await.unwrap();
    let mut first = client
        .subscribe_with_group(topic, Some("workers"))
        .await
        .unwrap();
    let mut second = client
        .subscribe_with_group(topic, Some("workers"))
        .await
        .unwrap();
    let mut other = client
        .subscribe_with_group(topic, Some("other"))
        .await
        .unwrap();

    let batch = (0..10).map(|num| Message::new([num])).collect();
    client.send_messages_batch(topic, batch).await.unwrap();

    let mut shared = tokio::time::timeout(DEADLINE, async {
        let mut received = Vec::new();
        for _ in 0..10 {
            let message = tokio::select! {
                next = first.next() => next,
                next = second.next() => next,
            }
            .expect("group stream remains open")
            .unwrap();
            received.push(message.payload()[0]);
            message.ack().await.unwrap();
        }
        received
    })
    .await
    .expect("all messages reach the group");
    shared.sort_unstable();
    assert_eq!(
        shared,
        (0..10).collect::<Vec<_>>(),
        "exactly one delivery per message in a group"
    );

    for expected in 0..10 {
        let message = receive(&mut other).await;
        assert_eq!(message.payload(), [expected]);
        message.ack().await.unwrap();
    }

    assert!(
        tokio::time::timeout(QUIET, async {
            tokio::select! { next = first.next() => next, next = second.next() => next }
        })
        .await
        .is_err(),
        "same group must not receive an extra copy"
    );
    assert!(
        tokio::time::timeout(QUIET, other.next()).await.is_err(),
        "other group must not receive an extra copy"
    );
    drop((first, second, other));
    client.delete_topic(topic).await.unwrap();
}

/// Only JetStream supports a broker redelivery after rejecting a notification.
pub async fn acknowledgements(config: MqConfig, group: Option<&str>, redelivers: bool) {
    let client = MqClient::new(config).await.unwrap();
    let topic = "acknowledgements";
    client.create_topic(topic, 1, 1).await.unwrap();
    let mut subscriber = client.subscribe_with_group(topic, group).await.unwrap();

    client.send(topic, b"rejected").await.unwrap();
    let rejected = receive(&mut subscriber).await;
    assert_eq!(rejected.payload(), b"rejected");
    let offset = rejected.offset;
    rejected.nack().await.unwrap();

    if redelivers {
        let retry = receive(&mut subscriber).await;
        assert_eq!(retry.payload(), b"rejected");
        assert_eq!(retry.offset, offset);
        retry.ack().await.unwrap();
    }
    client.send(topic, b"next").await.unwrap();
    let next = receive(&mut subscriber).await;
    assert_eq!(next.payload(), b"next");
    next.ack().await.unwrap();
    assert!(tokio::time::timeout(QUIET, subscriber.next())
        .await
        .is_err());
    drop(subscriber);
    client.delete_topic(topic).await.unwrap();
}

/// Wait for a message with a finite deadline and surface broker errors.
pub async fn receive(subscriber: &mut SubscriptionHandle) -> ReceivedMessage {
    tokio::time::timeout(DEADLINE, subscriber.next())
        .await
        .expect("message within deadline")
        .expect("subscription open")
        .unwrap()
}
