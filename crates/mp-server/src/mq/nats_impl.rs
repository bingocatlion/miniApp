//! NATS 消息队列适配器实现。

use async_nats::jetstream::{self, Context as JetStreamContext};
use async_nats::{Client, ConnectOptions};
use async_stream::stream;
use async_trait::async_trait;
use bytes::Bytes;
use futures_util::stream::StreamExt;

use super::config::MqConfig;
use super::error::{ErrorKind, MqError, MqResult};
use super::message::{Message, Offset, PartitionInfo, ReceivedMessage};
use super::traits::{
    HealthCheck, HealthStatus, MessageQueueAdapter, MessageStream, MqBacklogSnapshot,
    MqPartitionBacklog, TopicManager, Transaction, TransactionSupport,
};

/// NATS / JetStream 适配器。
pub struct NatsAdapter {
    client: Client,
    jetstream: Option<JetStreamContext>,
    config: MqConfig,
}

impl NatsAdapter {
    /// 创建新的 NATS 适配器并建立连接。
    pub async fn new(config: &MqConfig) -> MqResult<Self> {
        let nats_config = &config.nats;

        let mut options = ConnectOptions::new()
            .connection_timeout(config.connect_timeout())
            .name(
                config
                    .client_id
                    .clone()
                    .unwrap_or_else(|| "uak-backend".to_string()),
            );

        if let Some(user) = &config.username {
            if let Some(pass) = &config.password {
                options = options.user_and_password(user.clone(), pass.clone());
            }
        }

        if let Some(token) = &nats_config.token {
            options = options.token(token.clone());
        }

        if let Some(creds) = &nats_config.creds_file {
            options = options
                .credentials_file(creds)
                .await
                .map_err(|e| MqError::configuration(format!("load NATS credentials: {e}")))?;
        }

        if config.tls.enabled {
            options = options.require_tls(true);
        }

        let client = async_nats::connect_with_options(&config.endpoint, options)
            .await
            .map_err(|e| MqError::connection(e.to_string()))?;
        let jetstream = if nats_config.use_jetstream {
            Some(jetstream::new(client.clone()))
        } else {
            None
        };

        Ok(Self {
            client,
            jetstream,
            config: config.clone(),
        })
    }

    fn resolve_subject(&self, topic: &str) -> String {
        self.config
            .nats
            .subject_prefix
            .as_ref()
            .map(|prefix| format!("{prefix}.{topic}"))
            .unwrap_or_else(|| topic.to_string())
    }

    fn stream_name(&self, topic: &str) -> String {
        self.config
            .nats
            .subject_prefix
            .as_ref()
            .cloned()
            .unwrap_or_else(|| topic.to_string())
            .replace(['.', '>', '*'], "_")
    }

    fn durable_consumer_name(consumer_group: Option<&str>) -> Option<String> {
        consumer_group.and_then(nats_consumer_name)
    }

    fn headers_from_message(message: &Message) -> async_nats::HeaderMap {
        let mut headers = async_nats::HeaderMap::new();
        for (key, value) in message.headers.iter() {
            headers.insert(key.as_str(), value.as_str());
        }
        headers
    }

    fn message_from_nats(payload: Vec<u8>, headers: Option<async_nats::HeaderMap>) -> Message {
        let mut builder = Message::builder().payload(payload);
        if let Some(headers) = headers {
            for (name, values) in headers.iter() {
                if let Some(value) = values.first() {
                    builder = builder.header(name.to_string(), value.to_string());
                }
            }
        }
        builder.build()
    }
}

fn nats_consumer_name(consumer_group: &str) -> Option<String> {
    let trimmed = consumer_group.trim();
    if trimmed.is_empty() {
        return None;
    }

    let sanitized = trimmed
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect::<String>();

    (!sanitized.is_empty()).then_some(sanitized)
}

fn nats_consumer_lag(num_pending: u64, num_ack_pending: usize) -> u64 {
    num_pending.saturating_add(num_ack_pending as u64)
}

fn nats_partition_backlog(
    first_sequence: u64,
    last_sequence: u64,
    ack_floor_sequence: u64,
    num_pending: u64,
    num_ack_pending: usize,
) -> MqPartitionBacklog {
    MqPartitionBacklog {
        partition_id: 0,
        beginning_offset: Some(first_sequence),
        end_offset: Some(last_sequence),
        committed_offset: Some(ack_floor_sequence),
        lag: Some(nats_consumer_lag(num_pending, num_ack_pending)),
    }
}

#[async_trait]
impl MessageQueueAdapter for NatsAdapter {
    async fn connect(&mut self) -> MqResult<()> {
        match self.client.connection_state() {
            async_nats::connection::State::Connected => Ok(()),
            state => Err(MqError::connection(format!(
                "NATS client is not connected: {state:?}"
            ))),
        }
    }

    async fn disconnect(&mut self) -> MqResult<()> {
        self.client
            .flush()
            .await
            .map_err(|e| MqError::connection(e.to_string()))
    }

    async fn is_connected(&self) -> bool {
        matches!(
            self.client.connection_state(),
            async_nats::connection::State::Connected
        )
    }

    async fn send_message(&self, topic: &str, message: Message) -> MqResult<Offset> {
        let subject = self.resolve_subject(topic);
        let payload = Bytes::copy_from_slice(&message.payload);
        let headers = Self::headers_from_message(&message);

        if let Some(js) = &self.jetstream {
            let ack = if headers.is_empty() {
                js.publish(subject, payload)
                    .await
                    .map_err(|e| MqError::send(e.to_string()))?
            } else {
                js.publish_with_headers(subject, headers, payload)
                    .await
                    .map_err(|e| MqError::send(e.to_string()))?
            }
            .await
            .map_err(|e| MqError::send(e.to_string()))?;
            Ok(Offset::new(ack.sequence))
        } else {
            if headers.is_empty() {
                self.client
                    .publish(subject, payload)
                    .await
                    .map_err(|e| MqError::send(e.to_string()))?;
            } else {
                self.client
                    .publish_with_headers(subject, headers, payload)
                    .await
                    .map_err(|e| MqError::send(e.to_string()))?;
            }
            Ok(Offset::new(0))
        }
    }

    async fn send_messages_batch(
        &self,
        topic: &str,
        messages: Vec<Message>,
    ) -> MqResult<Vec<Offset>> {
        let mut offsets = Vec::with_capacity(messages.len());
        for message in messages {
            offsets.push(self.send_message(topic, message).await?);
        }
        Ok(offsets)
    }

    async fn subscribe(&self, topic: &str) -> MqResult<MessageStream> {
        self.subscribe_with_group(topic, None).await
    }

    async fn subscribe_with_group(
        &self,
        topic: &str,
        group_id: Option<&str>,
    ) -> MqResult<MessageStream> {
        let subject = self.resolve_subject(topic);

        if let Some(js) = &self.jetstream {
            let stream_name = self.stream_name(topic);
            let consumer_name = Self::durable_consumer_name(group_id);
            let stream = js
                .get_stream(stream_name)
                .await
                .map_err(|e| MqError::subscribe(format!("JetStream stream: {e}")))?;
            if let Some(consumer_name) = consumer_name.as_deref() {
                // Durable consumer groups use JetStream pull mode. The SDK's
                // `messages` stream keeps issuing pull requests as batches are
                // consumed, so callers observe the same continuous stream
                // semantics as the push implementation.
                let consumer_config = jetstream::consumer::pull::Config {
                    durable_name: Some(consumer_name.to_string()),
                    name: Some(consumer_name.to_string()),
                    filter_subject: subject.clone(),
                    deliver_policy: jetstream::consumer::DeliverPolicy::All,
                    ack_policy: jetstream::consumer::AckPolicy::Explicit,
                    ..Default::default()
                };
                let consumer = stream
                    .get_or_create_consumer(consumer_name, consumer_config)
                    .await
                    .map_err(|e| MqError::subscribe(format!("JetStream consumer: {e}")))?;
                // Ensure the durable consumer creation request has reached the
                // server before returning; independent node subscriptions are
                // established before their first pull request.
                self.client
                    .flush()
                    .await
                    .map_err(|e| MqError::subscribe(format!("NATS consumer flush: {e}")))?;
                let mut messages = consumer
                    .messages()
                    .await
                    .map_err(|e| MqError::subscribe(e.to_string()))?;

                let output = stream! {
                    while let Some(item) = messages.next().await {
                        match item {
                            Ok(msg) => {
                                let offset = msg
                                    .info()
                                    .map(|info| Offset::new(info.stream_sequence))
                                    .unwrap_or_else(|_| Offset::new(0));
                                let message = Self::message_from_nats(
                                    msg.payload.to_vec(),
                                    msg.headers.clone(),
                                );
                                let ack_message = msg.clone();
                                yield Ok(ReceivedMessage::new(
                                    message,
                                    msg.subject.to_string(),
                                    Some(0),
                                    offset,
                                )
                                .with_ack(move || async move {
                                    ack_message
                                        .ack()
                                        .await
                                        .map_err(|e| MqError::new(ErrorKind::Receive, e.to_string()))
                                }));
                            }
                            Err(error) => yield Err(MqError::receive(error.to_string())),
                        }
                    }
                };
                Ok(Box::pin(output))
            } else {
                let deliver_subject = format!("{subject}.deliver.{}", uuid::Uuid::new_v4());
                let consumer_config = jetstream::consumer::push::Config {
                    durable_name: None,
                    name: None,
                    filter_subject: subject.clone(),
                    deliver_policy: jetstream::consumer::DeliverPolicy::All,
                    deliver_subject: deliver_subject.clone(),
                    ..Default::default()
                };
                let consumer = stream
                    .create_consumer(consumer_config)
                    .await
                    .map_err(|e| MqError::subscribe(format!("JetStream consumer: {e}")))?;
                let mut messages = consumer
                    .messages()
                    .await
                    .map_err(|e| MqError::subscribe(e.to_string()))?;
                // JetStream push consumers are delivered through a newly created
                // core subscription. Flush before returning so callers can safely
                // publish immediately after establishing independent groups.
                self.client
                    .flush()
                    .await
                    .map_err(|e| MqError::subscribe(format!("NATS subscription flush: {e}")))?;

                let output = stream! {
                    while let Some(item) = messages.next().await {
                        match item {
                            Ok(msg) => {
                                let offset = msg
                                    .info()
                                    .map(|info| Offset::new(info.stream_sequence))
                                    .unwrap_or_else(|_| Offset::new(0));
                                let message = Self::message_from_nats(
                                    msg.payload.to_vec(),
                                    msg.headers.clone(),
                                );
                                let ack_message = msg.clone();
                                yield Ok(ReceivedMessage::new(
                                    message,
                                    msg.subject.to_string(),
                                    Some(0),
                                    offset,
                                )
                                .with_ack(move || async move {
                                    ack_message
                                        .ack()
                                        .await
                                        .map_err(|e| MqError::new(ErrorKind::Receive, e.to_string()))
                                }));
                            }
                            Err(error) => yield Err(MqError::receive(error.to_string())),
                        }
                    }
                };
                Ok(Box::pin(output))
            }
        } else {
            let mut sub = match group_id.map(str::trim).filter(|group| !group.is_empty()) {
                Some(group) => self.client.queue_subscribe(subject, group.to_owned()).await,
                None => self.client.subscribe(subject).await,
            }
            .map_err(|e| MqError::subscribe(e.to_string()))?;
            self.client
                .flush()
                .await
                .map_err(|e| MqError::subscribe(format!("NATS subscription flush: {e}")))?;

            let output = stream! {
                while let Some(msg) = sub.next().await {
                    let message = Self::message_from_nats(
                        msg.payload.to_vec(),
                        msg.headers.clone(),
                    );
                    yield Ok(ReceivedMessage::new(
                        message,
                        msg.subject.to_string(),
                        Some(0),
                        Offset::new(0),
                    ));
                }
            };
            Ok(Box::pin(output))
        }
    }

    fn backend_name(&self) -> &'static str {
        "nats"
    }
}

#[async_trait]
impl TopicManager for NatsAdapter {
    async fn create_topic(&self, name: &str, _partitions: u32, _replicas: u32) -> MqResult<()> {
        if let Some(js) = &self.jetstream {
            let subject = self.resolve_subject(name);
            let stream_name = self.stream_name(name);
            if js.get_stream(stream_name.clone()).await.is_ok() {
                return Ok(());
            }
            js.create_stream(jetstream::stream::Config {
                name: stream_name,
                subjects: vec![subject],
                ..Default::default()
            })
            .await
            .map(|_| ())
            .or_else(|error| {
                let message = error.to_string();
                if message.contains("stream name already in use")
                    || message.contains("stream already exists")
                {
                    Ok(())
                } else {
                    Err(MqError::new(ErrorKind::Topic, message))
                }
            })?;
        }
        Ok(())
    }

    async fn delete_topic(&self, name: &str) -> MqResult<()> {
        if let Some(js) = &self.jetstream {
            js.delete_stream(self.stream_name(name))
                .await
                .map_err(|e| MqError::new(ErrorKind::Topic, e.to_string()))?;
        }
        Ok(())
    }

    async fn list_topics(&self) -> MqResult<Vec<String>> {
        if let Some(js) = &self.jetstream {
            let mut streams = js.streams();
            let mut names = Vec::new();
            while let Some(stream) = streams.next().await {
                match stream {
                    Ok(info) => names.push(info.config.name),
                    Err(error) => return Err(MqError::new(ErrorKind::Topic, error.to_string())),
                }
            }
            Ok(names)
        } else {
            Ok(Vec::new())
        }
    }

    async fn topic_exists(&self, name: &str) -> MqResult<bool> {
        if let Some(js) = &self.jetstream {
            Ok(js.get_stream(self.stream_name(name)).await.is_ok())
        } else {
            Ok(true)
        }
    }

    async fn get_partition_info(&self, topic: &str) -> MqResult<Vec<PartitionInfo>> {
        Ok(vec![PartitionInfo {
            id: 0,
            leader: Some("nats".to_string()),
            replicas: Vec::new(),
            in_sync_replicas: Vec::new(),
            beginning_offset: Offset::new(0),
            end_offset: Offset::new(self.get_message_count(topic).await?),
        }])
    }

    async fn get_message_count(&self, topic: &str) -> MqResult<u64> {
        if let Some(js) = &self.jetstream {
            match js.get_stream(self.stream_name(topic)).await {
                Ok(mut stream) => stream
                    .info()
                    .await
                    .map(|info| info.state.messages)
                    .map_err(|e| MqError::new(ErrorKind::Topic, e.to_string())),
                Err(_) => Ok(0),
            }
        } else {
            Ok(0)
        }
    }

    async fn backlog_snapshot(
        &self,
        topic: &str,
        consumer_group: Option<&str>,
    ) -> MqResult<MqBacklogSnapshot> {
        let Some(js) = &self.jetstream else {
            return Ok(MqBacklogSnapshot::unsupported(
                "nats",
                topic,
                consumer_group,
                "NATS core subjects do not expose consumer-group backlog",
            ));
        };

        let Some(consumer_name) = Self::durable_consumer_name(consumer_group) else {
            return Ok(MqBacklogSnapshot::unsupported(
                "nats",
                topic,
                None,
                "consumer group is required for NATS JetStream backlog snapshot",
            ));
        };

        let mut stream = match js.get_stream(self.stream_name(topic)).await {
            Ok(stream) => stream,
            Err(error) => {
                return Ok(MqBacklogSnapshot::unsupported(
                    "nats",
                    topic,
                    Some(&consumer_name),
                    format!("JetStream stream not found: {error}"),
                ));
            }
        };

        let stream_info = stream
            .info()
            .await
            .map_err(|e| MqError::new(ErrorKind::Topic, e.to_string()))?
            .clone();

        let consumer_info = match stream.consumer_info(&consumer_name).await {
            Ok(info) => info,
            Err(error) => {
                let mut snapshot = MqBacklogSnapshot::unsupported(
                    "nats",
                    topic,
                    Some(&consumer_name),
                    format!("JetStream consumer not found: {error}"),
                );
                snapshot.message_count = Some(stream_info.state.messages);
                return Ok(snapshot);
            }
        };

        let lag = nats_consumer_lag(consumer_info.num_pending, consumer_info.num_ack_pending);
        let partition = nats_partition_backlog(
            stream_info.state.first_sequence,
            stream_info.state.last_sequence,
            consumer_info.ack_floor.stream_sequence,
            consumer_info.num_pending,
            consumer_info.num_ack_pending,
        );

        Ok(MqBacklogSnapshot {
            backend: "nats",
            topic: topic.to_string(),
            consumer_group: Some(consumer_name),
            supported: true,
            backlog: Some(lag),
            lag: Some(lag),
            message_count: Some(stream_info.state.messages),
            partitions: vec![partition],
            sampled_at_ms: chrono::Utc::now().timestamp_millis(),
            error: None,
        })
    }
}

#[async_trait]
impl HealthCheck for NatsAdapter {
    async fn check_health(&self) -> MqResult<HealthStatus> {
        match self.client.connection_state() {
            async_nats::connection::State::Connected => Ok(HealthStatus::healthy()),
            state => Ok(HealthStatus::unhealthy(format!(
                "NATS client state: {state:?}"
            ))),
        }
    }
}

struct UnsupportedNatsTransaction;

#[async_trait]
impl Transaction for UnsupportedNatsTransaction {
    async fn send(&mut self, _topic: &str, _message: Message) -> MqResult<()> {
        Err(MqError::transaction(
            "NATS transaction support is not wired through this adapter",
        ))
    }

    async fn commit(self: Box<Self>) -> MqResult<()> {
        Err(MqError::transaction(
            "NATS transaction support is not wired through this adapter",
        ))
    }

    async fn rollback(self: Box<Self>) -> MqResult<()> {
        Ok(())
    }
}

#[async_trait]
impl TransactionSupport for NatsAdapter {
    async fn begin_transaction(&self) -> MqResult<Box<dyn Transaction>> {
        Ok(Box::new(UnsupportedNatsTransaction))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nats_consumer_name_rejects_empty_groups() {
        assert_eq!(nats_consumer_name(""), None);
        assert_eq!(nats_consumer_name("   "), None);
    }

    #[test]
    fn nats_consumer_name_sanitizes_jetstream_consumer_name() {
        assert_eq!(
            nats_consumer_name("updates.writer/primary").as_deref(),
            Some("updates_writer_primary")
        );
        assert_eq!(
            nats_consumer_name("updates-writer_1").as_deref(),
            Some("updates-writer_1")
        );
    }

    #[test]
    fn nats_consumer_lag_counts_pending_and_unacked_deliveries() {
        assert_eq!(nats_consumer_lag(7, 3), 10);
        assert_eq!(nats_consumer_lag(u64::MAX, 1), u64::MAX);
    }

    #[test]
    fn nats_partition_backlog_uses_stream_and_consumer_sequences() {
        let partition = nats_partition_backlog(11, 42, 30, 8, 4);

        assert_eq!(partition.partition_id, 0);
        assert_eq!(partition.beginning_offset, Some(11));
        assert_eq!(partition.end_offset, Some(42));
        assert_eq!(partition.committed_offset, Some(30));
        assert_eq!(partition.lag, Some(12));
    }
}
