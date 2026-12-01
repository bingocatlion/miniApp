//! MQ 适配器：将 `MessageQueueAdapter` 统一桥接为 `UpdatesEventProducer`。

use std::sync::Arc;
use std::time::Instant;
use tokio::sync::Mutex;

use crate::monitoring::SystemMetrics;
use crate::mq::{
    Message, MessageQueueAdapter, MessageStream, MqBacklogSnapshot, MqError, ReceivedMessage,
};
use crate::updates::traits::event_bus::UpdatesEventProducer;
use crate::updates::types::{UpdatesEvent, UpdatesStorageError};
use mp_im::updates::event_bus::batch::{block_on_updates, PendingUpdatesBatch};
use mp_im::updates::event_bus::broker::{
    encode_broker_event, poll_pending_broker_batch, publish_best_effort, BrokerDelivery,
};

/// 基于 MQ 的更新事件生产者。
#[derive(Clone)]
pub struct MqEventProducerAdapter {
    mq: Arc<dyn MessageQueueAdapter>,
    topic: String,
    consumer_group: Option<String>,
    metrics: Option<Arc<SystemMetrics>>,
    record_updates_metrics: bool,
}

impl std::fmt::Debug for MqEventProducerAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MqEventProducerAdapter")
            .field("topic", &self.topic)
            .finish()
    }
}

impl MqEventProducerAdapter {
    /// 创建 MQ 事件生产者。
    pub fn new(mq: Arc<dyn MessageQueueAdapter>, topic: impl Into<String>) -> Self {
        Self {
            mq,
            topic: topic.into(),
            consumer_group: None,
            metrics: None,
            record_updates_metrics: false,
        }
    }

    /// Reuse this broker connection for an internal durable topic.
    pub fn with_topic(&self, topic: impl Into<String>) -> Self {
        Self {
            mq: Arc::clone(&self.mq),
            topic: topic.into(),
            consumer_group: self.consumer_group.clone(),
            metrics: self.metrics.clone(),
            record_updates_metrics: false,
        }
    }

    /// Ensure the producer topic exists before a durable dispatcher starts.
    pub async fn ensure_topic(&self) -> Result<(), UpdatesStorageError> {
        match self.mq.create_topic(&self.topic, 1, 1).await {
            Ok(()) => Ok(()),
            Err(create_error) => match self.mq.topic_exists(&self.topic).await {
                Ok(true) => Ok(()),
                Ok(false) | Err(_) => {
                    Err(UpdatesStorageError::Unavailable(create_error.to_string()))
                }
            },
        }
    }

    /// 设置后台事件消费者的消费组。
    ///
    /// Kafka / Redpanda 集群在线 push 需要每个 backend 节点使用独立 group，
    /// 否则同组消费者会把 PushNotification 分配给单个节点并提前 ack。
    pub fn with_consumer_group(mut self, consumer_group: Option<String>) -> Self {
        self.consumer_group = consumer_group.and_then(|group| {
            let group = group.trim().to_string();
            if group.is_empty() {
                None
            } else {
                Some(group)
            }
        });
        self
    }

    /// Identifies the connected implementation, including an explicit adapter override.
    pub(crate) fn uses_nats(&self) -> bool {
        self.mq.backend_name() == "nats"
    }

    /// Returns the group the broker actually uses to distribute messages to nodes.
    #[cfg(feature = "redis-cache")]
    pub(crate) fn subscription_group(&self) -> Option<String> {
        self.consumer_group
            .as_deref()
            .and_then(|group| self.mq.subscription_group(group))
    }

    /// 注入系统指标，用于记录 MQ publish 成功 / 失败计数。
    pub fn with_metrics(mut self, metrics: Arc<SystemMetrics>) -> Self {
        self.metrics = Some(metrics);
        self.record_updates_metrics = true;
        self
    }

    /// 注入系统指标，仅记录 MQ producer/consumer 观测指标。
    pub fn with_mq_metrics(mut self, metrics: Arc<SystemMetrics>) -> Self {
        self.metrics = Some(metrics);
        self.record_updates_metrics = false;
        self
    }

    /// Maps shared Updates bytes to the native broker message type.
    fn event_message(event: &UpdatesEvent) -> Result<Message, UpdatesStorageError> {
        let encoded = encode_broker_event(event)?;
        Ok(match encoded.partition_key {
            Some(key) => Message::builder().payload(encoded.payload).key(key).build(),
            None => Message::new(encoded.payload),
        })
    }

    /// Publish an outbox event only after the broker has acknowledged it.
    ///
    /// Ordinary updates retain their asynchronous best-effort behavior through
    /// `UpdatesEventProducer`. Transactional outbox dispatchers must use this
    /// path so a broker failure leaves the durable intent retryable.
    pub async fn publish_with_broker_ack(
        &self,
        event: UpdatesEvent,
    ) -> Result<(), UpdatesStorageError> {
        let message = Self::event_message(&event)?;
        self.publish_message_with_broker_ack(message).await
    }

    /// Publish an internal message only after the broker acknowledges it.
    ///
    /// Internal durable outboxes may use this seam when their payload is not
    /// an `UpdatesEvent` and must not enter the user update stream.
    pub async fn publish_message_with_broker_ack(
        &self,
        message: Message,
    ) -> Result<(), UpdatesStorageError> {
        self.publish_message(message, true).await
    }

    /// Records the outcome at the point the selected publication mode can confirm it.
    async fn publish_message(
        &self,
        message: Message,
        confirmed: bool,
    ) -> Result<(), UpdatesStorageError> {
        let topic = &self.topic;
        let backend = self.mq.backend_name();
        let bytes = message.size() as u64;
        let started_at = Instant::now();
        let result = if confirmed {
            self.mq.send_confirmed(topic, message).await
        } else {
            self.mq.send_message(topic, message).await
        };
        let status = if result.is_ok() { "ok" } else { "error" };
        if let Some(metrics) = &self.metrics {
            metrics.record_mq_message_sent(topic, backend, status, elapsed_us(started_at), bytes);
            if self.record_updates_metrics {
                if result.is_ok() {
                    metrics.record_updates_event_bus_published();
                } else {
                    metrics.record_updates_event_bus_publish_failed();
                }
            }
        }
        result
            .map(|_| ())
            .map_err(|error| UpdatesStorageError::Unavailable(error.to_string()))
    }

    /// 基于同一 MQ 连接与 topic 构建消费者。
    pub fn build_consumer(&self) -> MqEventConsumerAdapter {
        MqEventConsumerAdapter::new(
            Arc::clone(&self.mq),
            self.topic.clone(),
            self.consumer_group.clone(),
        )
        .with_optional_metrics(self.metrics.clone())
    }
}

#[async_trait::async_trait]
impl UpdatesEventProducer for MqEventProducerAdapter {
    /// Schedules ordinary Updates publication using the same send and metrics as durable outboxes.
    fn publish(&self, event: UpdatesEvent) -> Result<(), UpdatesStorageError> {
        let message = Self::event_message(&event)?;
        let producer = self.clone();
        publish_best_effort(async move { producer.publish_message(message, false).await })
    }

    /// Ordinary publication dispatches before broker confirmation.
    fn publishes_immediately(&self) -> bool {
        false
    }

    /// Durable device notifications settle only after the real broker acknowledgement.
    async fn publish_confirmed(&self, event: UpdatesEvent) -> Result<(), UpdatesStorageError> {
        self.publish_with_broker_ack(event).await
    }
}

// ── MQ Consumer 适配器 ───────────────────────────────────────────────

/// 基于 MQ 的更新事件消费者。
///
/// 从 `MessageQueueAdapter::subscribe()` 获取消息流，
/// 使用 `decode_event_msgpack` 解码后返回 `UpdatesEvent` 列表。
pub struct MqEventConsumerAdapter {
    mq: Arc<dyn MessageQueueAdapter>,
    topic: String,
    consumer_group: Option<String>,
    stream: Mutex<Option<MessageStream>>,
    metrics: Option<Arc<SystemMetrics>>,
}

impl std::fmt::Debug for MqEventConsumerAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MqEventConsumerAdapter")
            .field("topic", &self.topic)
            .field("consumer_group", &self.consumer_group)
            .finish()
    }
}

impl MqEventConsumerAdapter {
    /// 创建 MQ 事件消费者。
    pub fn new(
        mq: Arc<dyn MessageQueueAdapter>,
        topic: impl Into<String>,
        consumer_group: Option<String>,
    ) -> Self {
        Self {
            mq,
            topic: topic.into(),
            consumer_group,
            stream: Mutex::new(None),
            metrics: None,
        }
    }

    /// 注入系统指标，用于记录 MQ consume / backlog 生产路径指标。
    pub fn with_metrics(mut self, metrics: Arc<SystemMetrics>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    fn with_optional_metrics(mut self, metrics: Option<Arc<SystemMetrics>>) -> Self {
        self.metrics = metrics;
        self
    }

    /// 获取当前 MQ consumer 的 backlog 诊断快照。
    pub async fn backlog_snapshot(&self) -> Result<MqBacklogSnapshot, UpdatesStorageError> {
        let snapshot = self
            .mq
            .backlog_snapshot(&self.topic, self.consumer_group.as_deref())
            .await
            .map_err(|error| UpdatesStorageError::Unavailable(error.to_string()))?;
        self.record_backlog_metrics(&snapshot);
        Ok(snapshot)
    }

    fn consumer_group_label(&self) -> &str {
        self.consumer_group.as_deref().unwrap_or("none")
    }

    fn record_backlog_metrics(&self, snapshot: &MqBacklogSnapshot) {
        if !snapshot.supported {
            return;
        }

        if let Some(metrics) = &self.metrics {
            if let Some(backlog) = snapshot.backlog {
                metrics.set_mq_backlog(
                    &snapshot.topic,
                    snapshot.consumer_group.as_deref().unwrap_or("none"),
                    snapshot.backend,
                    backlog,
                );
            }
            if let Some(lag) = snapshot.lag {
                metrics.set_mq_consumer_lag(
                    &snapshot.topic,
                    snapshot.consumer_group.as_deref().unwrap_or("none"),
                    snapshot.backend,
                    lag,
                );
            }
        }
    }

    fn record_received_metrics(&self, status: &str, duration_us: u64, bytes: u64) {
        if let Some(metrics) = &self.metrics {
            metrics.record_mq_message_received(
                &self.topic,
                self.consumer_group_label(),
                self.mq.backend_name(),
                status,
                duration_us,
                bytes,
            );
        }
    }

    /// Poll the current subscription or open a new one after the previous stream ended.
    async fn recv_batch_async(
        &self,
        limit: usize,
    ) -> Result<PendingUpdatesBatch, UpdatesStorageError> {
        let mut stream_guard = self.stream.lock().await;
        if stream_guard.is_none() {
            *stream_guard = Some(
                self.mq
                    .subscribe_with_group(&self.topic, self.consumer_group.as_deref())
                    .await
                    .map_err(|error| UpdatesStorageError::Unavailable(error.to_string()))?,
            );
        }
        let stream = stream_guard
            .as_mut()
            .expect("stream must be initialized before polling");
        let batch = poll_pending_broker_batch(stream, limit, |status, duration_us, bytes| {
            self.record_received_metrics(status, duration_us, bytes);
        })
        .await;
        if batch.stream_ended {
            log::debug!(
                "MQ consumer subscription ended: topic={} group={}",
                self.topic,
                self.consumer_group_label()
            );
            *stream_guard = None;
        }
        Ok(batch.batch)
    }

    /// Use a temporary subscription for the synchronous consumer API.
    async fn recv_batch_once_async(
        mq: Arc<dyn MessageQueueAdapter>,
        topic: String,
        consumer_group: Option<String>,
        metrics: Option<Arc<SystemMetrics>>,
        limit: usize,
    ) -> Result<PendingUpdatesBatch, UpdatesStorageError> {
        let backend = mq.backend_name();
        let mut stream = mq
            .subscribe_with_group(&topic, consumer_group.as_deref())
            .await
            .map_err(|error| UpdatesStorageError::Unavailable(error.to_string()))?;
        let group = consumer_group.as_deref().unwrap_or("none");
        let batch = poll_pending_broker_batch(&mut stream, limit, |status, duration_us, bytes| {
            record_received_metrics(
                metrics.as_deref(),
                &topic,
                group,
                backend,
                status,
                duration_us,
                bytes,
            );
        })
        .await;
        Ok(batch.batch)
    }
}

impl BrokerDelivery for ReceivedMessage {
    type Error = MqError;

    /// Read the payload without consuming the acknowledgement.
    fn payload(&self) -> &[u8] {
        &self.message.payload
    }

    /// Include broker message metadata in the original receive counter.
    fn size_bytes(&self) -> u64 {
        self.message.size() as u64
    }

    /// Delegate acknowledgement to the subscription's broker callback.
    async fn acknowledge(self) -> Result<(), Self::Error> {
        self.ack().await
    }
}

#[async_trait::async_trait]
impl crate::updates::traits::event_bus::UpdatesEventConsumer for MqEventConsumerAdapter {
    /// Raw polling retains its historical acknowledgement-at-read behavior.
    fn poll_batch(&self, limit: usize) -> Result<Vec<UpdatesEvent>, UpdatesStorageError> {
        block_on_updates(async {
            let batch = Self::recv_batch_once_async(
                Arc::clone(&self.mq),
                self.topic.clone(),
                self.consumer_group.clone(),
                self.metrics.clone(),
                limit,
            )
            .await?;
            Ok(batch.acknowledge_all().await)
        })
    }

    /// Polls a synchronous processing batch without acknowledging its valid deliveries.
    fn poll_pending_batch(&self, limit: usize) -> Result<PendingUpdatesBatch, UpdatesStorageError> {
        block_on_updates(Self::recv_batch_once_async(
            Arc::clone(&self.mq),
            self.topic.clone(),
            self.consumer_group.clone(),
            self.metrics.clone(),
            limit,
        ))
    }

    fn pending_events_len(&self) -> Option<usize> {
        let mq = Arc::clone(&self.mq);
        let topic = self.topic.clone();
        let consumer_group = self.consumer_group.clone();
        let metrics = self.metrics.clone();

        let snapshot = if tokio::runtime::Handle::try_current().is_ok() {
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .ok()?;
                rt.block_on(async move {
                    mq.backlog_snapshot(&topic, consumer_group.as_deref())
                        .await
                        .ok()
                        .inspect(|snapshot| {
                            record_backlog_metrics(metrics.as_deref(), snapshot);
                        })
                })
            })
            .join()
            .ok()
            .flatten()
        } else {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()?;
            rt.block_on(async move {
                mq.backlog_snapshot(&topic, consumer_group.as_deref())
                    .await
                    .ok()
                    .inspect(|snapshot| {
                        record_backlog_metrics(metrics.as_deref(), snapshot);
                    })
            })
        }?;

        if !snapshot.supported {
            return None;
        }
        snapshot.backlog.or(snapshot.lag).and_then(|value| {
            if value > usize::MAX as u64 {
                None
            } else {
                Some(value as usize)
            }
        })
    }

    fn mq_observability_labels(
        &self,
    ) -> Option<crate::updates::traits::event_bus::MqObservabilityLabels> {
        Some(crate::updates::traits::event_bus::MqObservabilityLabels {
            topic: self.topic.clone(),
            consumer_group: self.consumer_group_label().to_string(),
            backend: self.mq.backend_name(),
        })
    }

    /// Raw asynchronous polling accepts the messages before returning them.
    async fn poll_batch_async(
        &self,
        limit: usize,
    ) -> Result<Vec<UpdatesEvent>, UpdatesStorageError> {
        Ok(self.recv_batch_async(limit).await?.acknowledge_all().await)
    }

    /// Uses the live subscription and gives the processing layer its broker receipts.
    async fn poll_pending_batch_async(
        &self,
        limit: usize,
    ) -> Result<PendingUpdatesBatch, UpdatesStorageError> {
        self.recv_batch_async(limit).await
    }
}

fn elapsed_us(started_at: Instant) -> u64 {
    started_at.elapsed().as_micros().min(u128::from(u64::MAX)) as u64
}

fn record_backlog_metrics(metrics: Option<&SystemMetrics>, snapshot: &MqBacklogSnapshot) {
    if !snapshot.supported {
        return;
    }

    if let Some(metrics) = metrics {
        let consumer_group = snapshot.consumer_group.as_deref().unwrap_or("none");
        if let Some(backlog) = snapshot.backlog {
            metrics.set_mq_backlog(&snapshot.topic, consumer_group, snapshot.backend, backlog);
        }
        if let Some(lag) = snapshot.lag {
            metrics.set_mq_consumer_lag(&snapshot.topic, consumer_group, snapshot.backend, lag);
        }
    }
}

fn record_received_metrics(
    metrics: Option<&SystemMetrics>,
    topic: &str,
    consumer_group: &str,
    backend: &str,
    status: &str,
    duration_us: u64,
    bytes: u64,
) {
    if let Some(metrics) = metrics {
        metrics.record_mq_message_received(
            topic,
            consumer_group,
            backend,
            status,
            duration_us,
            bytes,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use futures_util::stream;
    use std::collections::HashSet;
    use std::sync::atomic::Ordering as AtomicOrdering;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    use crate::monitoring::SystemMetrics;
    use crate::mq::{
        HealthCheck, HealthStatus, MessageStream, MqError, MqResult, Offset, PartitionInfo,
        ReceivedMessage, TopicManager,
    };
    use crate::updates::backends::memory::MemoryPtsMessageStore;
    use crate::updates::event_bus::consumer::WriteEventConsumer;
    use crate::updates::push::provider::{ExternalPushProvider, PushPayload, PushResult};
    use crate::updates::traits::cleanup::CleanupTaskStore;
    use crate::updates::traits::counters::QtsCounter;
    use crate::updates::traits::event_bus::UpdatesEventConsumer;
    use crate::updates::traits::message_stores::PtsMessageStore;
    use crate::updates::traits::push_delivery::PushDeliveryBridge;
    use crate::updates::types::{PushNotification, PushType, UpdatePartitionKey, UpdatesEvent};
    use mp_im::updates::event_bus::broker::event_partition;

    #[test]
    fn traced_push_uses_same_user_partition_as_plain_push() {
        let notification = PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![3],
            push_type: PushType::Realtime,
            update_message: None,
            seq: Some(1),
        };
        let plain = UpdatesEvent::PushNotification(notification.clone());
        let traced = UpdatesEvent::TracedPushNotification {
            notification,
            traceparent: "00-11111111111111111111111111111111-2222222222222222-01".to_string(),
        };

        let expected = Some(UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        });
        assert_eq!(event_partition(&plain), expected);
        assert_eq!(event_partition(&traced), expected);
    }
    use crate::{
        messaging::update_state::UpdateStateManager,
        updates::backends::memory::{MemoryCleanupTaskStore, MemoryQtsCounter},
    };

    #[derive(Default)]
    struct MockMqAdapter {
        connected: AtomicBool,
        reject_existing_topic_creation: AtomicBool,
        topics: Mutex<HashSet<String>>,
        sent: Mutex<Vec<(String, Message)>>,
        on_acknowledge: Option<Arc<dyn Fn() + Send + Sync>>,
    }

    struct CountingPushDeliveryBridge {
        delivered: std::sync::atomic::AtomicUsize,
    }

    impl CountingPushDeliveryBridge {
        fn new() -> Self {
            Self {
                delivered: std::sync::atomic::AtomicUsize::new(0),
            }
        }

        fn delivered_count(&self) -> usize {
            self.delivered.load(AtomicOrdering::Relaxed)
        }
    }

    impl PushDeliveryBridge for CountingPushDeliveryBridge {
        fn deliver_push(&self, notification: &PushNotification) -> Result<(), String> {
            assert_eq!(notification.app_id, 9);
            assert_eq!(notification.user_id, 42);
            assert_eq!(notification.device_ids, vec![3]);
            self.delivered.fetch_add(1, AtomicOrdering::Relaxed);
            Ok(())
        }
    }

    #[derive(Debug)]
    struct FailingExternalPushProvider;

    #[async_trait]
    impl ExternalPushProvider for FailingExternalPushProvider {
        fn name(&self) -> &str {
            "should-not-run"
        }

        async fn send(&self, _device_token: &str, _payload: &PushPayload) -> PushResult {
            PushResult::Unavailable("unexpected external push".to_string())
        }

        fn is_available(&self) -> bool {
            true
        }
    }

    #[async_trait]
    impl HealthCheck for MockMqAdapter {
        async fn check_health(&self) -> MqResult<HealthStatus> {
            Ok(HealthStatus::healthy())
        }
    }

    #[async_trait]
    impl TopicManager for MockMqAdapter {
        async fn create_topic(&self, name: &str, _partitions: u32, _replicas: u32) -> MqResult<()> {
            let mut topics = self.topics.lock().expect("topics mutex poisoned");
            if self.reject_existing_topic_creation.load(Ordering::Relaxed) && topics.contains(name)
            {
                return Err(MqError::topic_error("topic already exists"));
            }
            topics.insert(name.to_string());
            Ok(())
        }

        async fn delete_topic(&self, name: &str) -> MqResult<()> {
            self.topics
                .lock()
                .expect("topics mutex poisoned")
                .remove(name);
            Ok(())
        }

        async fn list_topics(&self) -> MqResult<Vec<String>> {
            Ok(self
                .topics
                .lock()
                .expect("topics mutex poisoned")
                .iter()
                .cloned()
                .collect())
        }

        async fn topic_exists(&self, name: &str) -> MqResult<bool> {
            Ok(self
                .topics
                .lock()
                .expect("topics mutex poisoned")
                .contains(name))
        }

        async fn get_partition_info(&self, _topic: &str) -> MqResult<Vec<PartitionInfo>> {
            Ok(vec![PartitionInfo {
                id: 0,
                leader: None,
                replicas: Vec::new(),
                in_sync_replicas: Vec::new(),
                beginning_offset: Offset::new(0),
                end_offset: Offset::new(0),
            }])
        }
    }

    #[async_trait]
    impl MessageQueueAdapter for MockMqAdapter {
        async fn connect(&mut self) -> MqResult<()> {
            self.connected.store(true, Ordering::Relaxed);
            Ok(())
        }

        async fn disconnect(&mut self) -> MqResult<()> {
            self.connected.store(false, Ordering::Relaxed);
            Ok(())
        }

        async fn is_connected(&self) -> bool {
            self.connected.load(Ordering::Relaxed)
        }

        async fn send_message(&self, topic: &str, message: Message) -> MqResult<Offset> {
            if !self
                .topics
                .lock()
                .expect("topics mutex poisoned")
                .contains(topic)
            {
                return Err(MqError::topic_error("topic not found"));
            }
            let mut sent = self.sent.lock().expect("sent mutex poisoned");
            let offset = Offset::new(sent.len() as u64);
            sent.push((topic.to_string(), message));
            Ok(offset)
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
            let messages = self
                .sent
                .lock()
                .expect("sent mutex poisoned")
                .iter()
                .filter(|(sent_topic, _)| sent_topic == topic)
                .enumerate()
                .map(|(idx, (_, message))| {
                    let received = ReceivedMessage::new(
                        message.clone(),
                        topic.to_string(),
                        Some(0),
                        Offset::new(idx as u64),
                    );
                    if let Some(observer) = self.on_acknowledge.clone() {
                        return Ok(received.with_ack(move || async move {
                            observer();
                            Ok(())
                        }));
                    }
                    Ok(received)
                })
                .collect::<Vec<_>>();
            Ok(Box::pin(stream::iter(messages)))
        }
    }

    #[tokio::test]
    async fn mq_backlog_snapshot_default_is_unsupported_not_zero() {
        let adapter = Arc::new(MockMqAdapter::default());
        let snapshot = adapter
            .backlog_snapshot("updates.events", Some("updates-writer"))
            .await
            .expect("default backlog snapshot should return diagnostic state");

        assert_eq!(snapshot.backend, "unknown");
        assert_eq!(snapshot.topic, "updates.events");
        assert_eq!(snapshot.consumer_group.as_deref(), Some("updates-writer"));
        assert!(!snapshot.supported);
        assert_eq!(snapshot.backlog, None);
        assert_eq!(snapshot.lag, None);
        assert_eq!(snapshot.message_count, None);
        assert!(snapshot
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("unsupported"));

        let consumer =
            MqEventConsumerAdapter::new(adapter, "updates.events", Some("updates-writer".into()));
        assert_eq!(consumer.pending_events_len(), None);
    }

    #[test]
    fn mq_event_producer_publish_writes_to_topic_without_runtime() {
        let adapter = Arc::new(MockMqAdapter::default());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build runtime should succeed");
        runtime
            .block_on(adapter.create_topic("updates.events", 1, 1))
            .expect("create topic should succeed");

        let producer = MqEventProducerAdapter::new(adapter.clone(), "updates.events");
        producer
            .publish(UpdatesEvent::DeviceOnline {
                app_id: 9,
                user_id: 42,
                device_id: 3,
            })
            .expect("publish should succeed");

        let sent = adapter.sent.lock().expect("sent mutex poisoned");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "updates.events");
        assert_eq!(
            sent[0].1.key.as_deref(),
            Some(
                UpdatePartitionKey::User {
                    app_id: 9,
                    user_id: 42
                }
                .to_db_key()
                .as_bytes()
            )
        );
    }

    #[tokio::test]
    async fn mq_event_producer_publish_succeeds_inside_runtime() {
        let adapter = Arc::new(MockMqAdapter::default());
        adapter
            .create_topic("updates.events", 1, 1)
            .await
            .expect("create topic should succeed");
        let producer = MqEventProducerAdapter::new(adapter.clone(), "updates.events");

        producer
            .publish(UpdatesEvent::DeviceOffline {
                app_id: 9,
                user_id: 42,
                device_id: 3,
            })
            .expect("publish should succeed");

        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        let sent = adapter.sent.lock().expect("sent mutex poisoned");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "updates.events");
        assert_eq!(
            sent[0].1.key.as_deref(),
            Some(
                UpdatePartitionKey::User {
                    app_id: 9,
                    user_id: 42
                }
                .to_db_key()
                .as_bytes()
            )
        );
    }

    #[tokio::test]
    async fn durable_publish_waits_for_broker_failure_instead_of_spawning_it() {
        let adapter = Arc::new(MockMqAdapter::default());
        let producer = MqEventProducerAdapter::new(adapter.clone(), "missing.events");

        let error = producer
            .publish_with_broker_ack(UpdatesEvent::AuthorizationSessionRevoked {
                app_id: 9,
                user_id: 42,
                auth_session_id: uuid::Uuid::new_v4().to_string(),
                request_id: "durable-publish-contract".to_string(),
                origin_node_id: Some("node-1".to_string()),
            })
            .await
            .expect_err("missing broker topic must fail the durable publish inline");
        assert!(matches!(error, UpdatesStorageError::Unavailable(_)));
        assert!(adapter.sent.lock().expect("sent mutex poisoned").is_empty());
    }

    #[tokio::test]
    async fn moderation_report_durable_publish_waits_for_broker_failure() {
        let adapter = Arc::new(MockMqAdapter::default());
        let producer = MqEventProducerAdapter::new(adapter.clone(), "missing.events");

        let error = producer
            .publish_with_broker_ack(UpdatesEvent::ModerationReportCreated {
                tenant_id: uuid::Uuid::new_v4().to_string(),
                app_id: 9,
                report_id: 42,
                target_type: "user".to_string(),
                target_id: Some("7".to_string()),
                report_status: "open".to_string(),
                event_id: uuid::Uuid::new_v4().to_string(),
            })
            .await
            .expect_err("missing broker topic must fail the moderation publish inline");

        assert!(matches!(error, UpdatesStorageError::Unavailable(_)));
        assert!(adapter.sent.lock().expect("sent mutex poisoned").is_empty());
    }

    #[tokio::test]
    async fn durable_internal_message_publish_waits_for_broker_ack() {
        let adapter = Arc::new(MockMqAdapter::default());
        adapter
            .create_topic("device-token.invalidations", 1, 1)
            .await
            .expect("create topic should succeed");
        let producer = MqEventProducerAdapter::new(adapter.clone(), "device-token.invalidations");

        producer
            .publish_message_with_broker_ack(
                Message::builder()
                    .payload(vec![1, 2, 3])
                    .key("endpoint-key")
                    .header("type", "device_token_endpoint_invalidation")
                    .build(),
            )
            .await
            .expect("broker acknowledgement must complete before success");

        let sent = adapter.sent.lock().expect("sent mutex poisoned");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "device-token.invalidations");
        assert_eq!(sent[0].1.payload, vec![1, 2, 3]);
        assert_eq!(sent[0].1.key.as_deref(), Some(b"endpoint-key".as_slice()));
        assert_eq!(
            sent[0].1.headers.get("type"),
            Some(&"device_token_endpoint_invalidation".to_string())
        );
    }

    #[tokio::test]
    async fn mq_event_producer_reuses_connection_for_internal_durable_topic() {
        let adapter = Arc::new(MockMqAdapter::default());
        adapter
            .create_topic("updates.events", 1, 1)
            .await
            .expect("create updates topic should succeed");
        let updates_producer = MqEventProducerAdapter::new(adapter.clone(), "updates.events");

        let internal_producer = updates_producer.with_topic("device-token.invalidations");
        internal_producer
            .ensure_topic()
            .await
            .expect("internal durable topic must be provisioned through the existing connection");
        internal_producer
            .publish_message_with_broker_ack(Message::new(vec![1, 2, 3]))
            .await
            .expect("internal producer must publish through the reused connection");

        assert!(adapter
            .topic_exists("device-token.invalidations")
            .await
            .expect("query provisioned topic"));
        let sent = adapter.sent.lock().expect("sent mutex poisoned");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "device-token.invalidations");
    }

    #[tokio::test]
    async fn ensure_topic_accepts_an_existing_internal_durable_topic() {
        // given
        let adapter = Arc::new(MockMqAdapter::default());
        adapter
            .create_topic("device-token.invalidations", 1, 1)
            .await
            .expect("create topic should succeed");
        adapter
            .reject_existing_topic_creation
            .store(true, Ordering::Relaxed);
        let producer = MqEventProducerAdapter::new(adapter, "device-token.invalidations");

        // when
        let result = producer.ensure_topic().await;

        // then
        result.expect("an existing durable topic must not disable its dispatcher");
    }

    #[test]
    fn mq_event_producer_channel_event_uses_channel_partition_key() {
        let adapter = Arc::new(MockMqAdapter::default());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build runtime should succeed");
        runtime
            .block_on(adapter.create_topic("updates.events", 1, 1))
            .expect("create topic should succeed");

        let producer = MqEventProducerAdapter::new(adapter.clone(), "updates.events");
        producer
            .publish(UpdatesEvent::WriteChannel(
                crate::updates::types::UpdateMessage {
                    app_id: 9,
                    channel_id: Some(777),
                    user_id: 0,
                    device_id: 3,
                    pts: 1,
                    qts: 0,
                    seq: 0,
                    event_id: None,
                    update: im_protocol::protocol::UkUpdate { kind: None },

                    pts_count: 1,
                    qts_count: 1,
                    target_device_id: None,
                    account_seq: None,
                    delivery_seq: None,
                },
            ))
            .expect("publish should succeed");

        let sent = adapter.sent.lock().expect("sent mutex poisoned");
        assert_eq!(sent.len(), 1);
        assert_eq!(
            sent[0].1.key.as_deref(),
            Some(
                UpdatePartitionKey::Channel {
                    app_id: 9,
                    channel_id: 777
                }
                .to_db_key()
                .as_bytes()
            )
        );
    }

    #[test]
    fn mq_event_producer_qts_event_uses_device_partition_key() {
        let adapter = Arc::new(MockMqAdapter::default());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build runtime should succeed");
        runtime
            .block_on(adapter.create_topic("updates.events", 1, 1))
            .expect("create topic should succeed");

        let producer = MqEventProducerAdapter::new(adapter.clone(), "updates.events");
        producer
            .publish(UpdatesEvent::WriteQts(
                crate::updates::types::UpdateMessage {
                    app_id: 9,
                    channel_id: None,
                    user_id: 42,
                    device_id: 3,
                    pts: 0,
                    qts: 7,
                    seq: 1,
                    event_id: None,
                    update: im_protocol::protocol::UkUpdate { kind: None },

                    pts_count: 1,
                    qts_count: 1,
                    target_device_id: None,
                    account_seq: None,
                    delivery_seq: None,
                },
            ))
            .expect("publish should succeed");

        let sent = adapter.sent.lock().expect("sent mutex poisoned");
        assert_eq!(sent.len(), 1);
        assert_eq!(
            sent[0].1.key.as_deref(),
            Some(
                UpdatePartitionKey::Device {
                    app_id: 9,
                    user_id: 42,
                    device_id: 3,
                }
                .to_db_key()
                .as_bytes()
            )
        );
    }

    #[test]
    fn mq_event_producer_records_publish_metrics_without_runtime() {
        let adapter = Arc::new(MockMqAdapter::default());
        let metrics = Arc::new(SystemMetrics::default());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build runtime should succeed");
        runtime
            .block_on(adapter.create_topic("updates.events", 1, 1))
            .expect("create topic should succeed");

        let producer = MqEventProducerAdapter::new(adapter.clone(), "updates.events")
            .with_metrics(Arc::clone(&metrics));
        producer
            .publish(UpdatesEvent::DeviceOnline {
                app_id: 9,
                user_id: 42,
                device_id: 3,
            })
            .expect("publish should succeed");

        assert_eq!(
            metrics
                .updates
                .event_bus_published_total
                .load(AtomicOrdering::Relaxed),
            1
        );
        assert_eq!(
            metrics
                .updates
                .event_bus_publish_failed_total
                .load(AtomicOrdering::Relaxed),
            0
        );

        let failing = MqEventProducerAdapter::new(adapter, "missing.events")
            .with_metrics(Arc::clone(&metrics));
        let error = failing
            .publish(UpdatesEvent::DeviceOffline {
                app_id: 9,
                user_id: 42,
                device_id: 3,
            })
            .expect_err("missing topic should fail without runtime");
        assert!(matches!(error, UpdatesStorageError::Unavailable(_)));
        assert_eq!(
            metrics
                .updates
                .event_bus_publish_failed_total
                .load(AtomicOrdering::Relaxed),
            1
        );
    }

    #[test]
    fn mq_event_producer_with_mq_metrics_skips_updates_counters() {
        let adapter = Arc::new(MockMqAdapter::default());
        let metrics = Arc::new(SystemMetrics::default());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build runtime should succeed");
        runtime
            .block_on(adapter.create_topic("updates.events", 1, 1))
            .expect("create topic should succeed");

        let producer = MqEventProducerAdapter::new(adapter, "updates.events")
            .with_mq_metrics(Arc::clone(&metrics));
        producer
            .publish(UpdatesEvent::DeviceOnline {
                app_id: 9,
                user_id: 42,
                device_id: 3,
            })
            .expect("publish should succeed");

        assert_eq!(
            metrics
                .updates
                .event_bus_published_total
                .load(AtomicOrdering::Relaxed),
            0
        );
        assert_eq!(
            metrics
                .updates
                .event_bus_publish_failed_total
                .load(AtomicOrdering::Relaxed),
            0
        );
    }

    #[tokio::test]
    async fn mq_event_consumer_poll_batch_inside_runtime_decodes_events() {
        let adapter = Arc::new(MockMqAdapter::default());
        adapter
            .create_topic("updates.events", 1, 1)
            .await
            .expect("create topic should succeed");
        let producer = MqEventProducerAdapter::new(adapter.clone(), "updates.events");
        producer
            .publish(UpdatesEvent::DeviceOnline {
                app_id: 9,
                user_id: 42,
                device_id: 3,
            })
            .expect("publish should succeed");
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;

        let consumer = producer.build_consumer();
        let events =
            crate::updates::traits::event_bus::UpdatesEventConsumer::poll_batch(&consumer, 10)
                .expect("poll batch should succeed inside runtime");

        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            UpdatesEvent::DeviceOnline {
                app_id: 9,
                user_id: 42,
                device_id: 3
            }
        ));
    }

    /// A closed subscription must be replaced before the next batch can see new events.
    #[tokio::test]
    async fn mq_event_consumer_resubscribes_after_a_stream_ends() {
        let adapter = Arc::new(MockMqAdapter::default());
        adapter
            .create_topic("updates.events", 1, 1)
            .await
            .expect("create topic should succeed");
        let producer = MqEventProducerAdapter::new(adapter, "updates.events");
        let consumer = producer.build_consumer();

        let first_batch = consumer.poll_batch_async(10).await.unwrap();
        assert!(first_batch.is_empty());

        producer
            .publish_with_broker_ack(UpdatesEvent::DeviceOnline {
                app_id: 9,
                user_id: 42,
                device_id: 3,
            })
            .await
            .expect("broker should acknowledge the event");

        let next_batch = consumer.poll_batch_async(10).await.unwrap();
        assert!(matches!(
            next_batch.as_slice(),
            [UpdatesEvent::DeviceOnline {
                app_id: 9,
                user_id: 42,
                device_id: 3
            }]
        ));
    }

    /// An acknowledged PTS write must already be visible to the Updates reader.
    #[tokio::test]
    async fn should_apply_updates_before_acknowledging_broker_delivery() {
        // given
        let state = Arc::new(UpdateStateManager::new());
        let observed_pts = Arc::new(Mutex::new(Vec::new()));
        let adapter = Arc::new(MockMqAdapter {
            on_acknowledge: Some(Arc::new({
                let state = Arc::clone(&state);
                let observed_pts = Arc::clone(&observed_pts);
                move || {
                    observed_pts.lock().unwrap().push(
                        state
                            .get_state_for_app_user(9, 42)
                            .map(|snapshot| snapshot.pts),
                    );
                }
            })),
            ..Default::default()
        });
        adapter.create_topic("updates.events", 1, 1).await.unwrap();
        let producer = MqEventProducerAdapter::new(adapter, "updates.events");
        let consumer = WriteEventConsumer::new(
            producer.build_consumer(),
            Arc::clone(&state),
            Arc::new(MemoryQtsCounter::default()),
            Arc::new(MemoryCleanupTaskStore::default()),
        );
        producer
            .publish_with_broker_ack(UpdatesEvent::WritePts(
                crate::updates::types::UpdateMessage::with_legacy_defaults(
                    9,
                    None,
                    42,
                    3,
                    7,
                    0,
                    1,
                    im_protocol::protocol::UkUpdate::default(),
                ),
            ))
            .await
            .unwrap();

        // when
        let count = consumer.consume_once_async(1).await;

        // then
        assert_eq!(count, 1);
        assert_eq!(
            *observed_pts.lock().unwrap(),
            [Some(7)],
            "the journal write must be visible when the broker receives ACK",
        );
    }

    #[test]
    fn shared_mq_duplicate_consumption_is_idempotent_for_pts_writes() {
        let adapter = Arc::new(MockMqAdapter::default());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build runtime should succeed");
        runtime
            .block_on(adapter.create_topic("updates.events", 1, 1))
            .expect("create topic should succeed");

        let metrics = Arc::new(SystemMetrics::default());
        let producer = MqEventProducerAdapter::new(adapter.clone(), "updates.events")
            .with_metrics(Arc::clone(&metrics));
        let message = crate::updates::types::UpdateMessage {
            app_id: 9,
            channel_id: None,
            user_id: 42,
            device_id: 3,
            pts: 7,
            qts: 0,
            seq: 1,
            event_id: None,
            update: im_protocol::protocol::UkUpdate { kind: None },

            pts_count: 1,
            qts_count: 1,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
        };

        producer
            .publish(UpdatesEvent::WritePts(message.clone()))
            .expect("publish should succeed");

        let pts_store = Arc::new(MemoryPtsMessageStore::default());
        let key = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        {
            let mut sent = adapter.sent.lock().expect("sent mutex poisoned");
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].0, "updates.events");
            let duplicate_message = sent[0].1.clone();
            sent.push(("updates.events".to_string(), duplicate_message));
        }

        let consumer = producer.build_consumer();
        let events =
            crate::updates::traits::event_bus::UpdatesEventConsumer::poll_batch(&consumer, 2)
                .expect("poll duplicate mq events");
        assert_eq!(events.len(), 2);

        for event in events {
            match event {
                UpdatesEvent::WritePts(message) => pts_store
                    .append_pts_message(key.clone(), message)
                    .expect("append pts message"),
                other => panic!("unexpected event: {other:?}"),
            }
        }
        let stored = pts_store
            .list_pts_messages_since(key, 0)
            .expect("list pts after duplicate consume");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].pts, 7);
        assert_eq!(stored[0].user_id, 42);
        assert_eq!(
            metrics
                .updates
                .event_bus_published_total
                .load(AtomicOrdering::Relaxed),
            1
        );
    }

    #[test]
    fn shared_mq_cross_node_push_is_consumed_and_delivered_with_metrics() {
        let push_bridge = Arc::new(CountingPushDeliveryBridge::new());
        let acknowledged_pushes = Arc::new(Mutex::new(Vec::new()));
        let adapter = Arc::new(MockMqAdapter {
            on_acknowledge: Some(Arc::new({
                let push_bridge = Arc::clone(&push_bridge);
                let acknowledged_pushes = Arc::clone(&acknowledged_pushes);
                move || {
                    acknowledged_pushes
                        .lock()
                        .unwrap()
                        .push(push_bridge.delivered_count());
                }
            })),
            ..Default::default()
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build runtime should succeed");
        runtime
            .block_on(adapter.create_topic("updates.events", 1, 1))
            .expect("create topic should succeed");

        let metrics = Arc::new(SystemMetrics::default());
        let node1_producer = MqEventProducerAdapter::new(adapter.clone(), "updates.events")
            .with_metrics(Arc::clone(&metrics));
        let node2_consumer = node1_producer.build_consumer();
        let write_consumer = WriteEventConsumer::new(
            node2_consumer,
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        )
        .with_push_delivery(push_bridge.clone() as Arc<dyn PushDeliveryBridge>)
        .with_metrics(Arc::clone(&metrics));

        node1_producer
            .publish(UpdatesEvent::PushNotification(PushNotification {
                app_id: 9,
                user_id: 42,
                device_ids: vec![3],
                push_type: PushType::Realtime,
                update_message: None,
                seq: Some(1),
            }))
            .expect("node1 publish push should succeed");

        assert_eq!(write_consumer.consume_once(1), 1);
        assert_eq!(push_bridge.delivered_count(), 1);
        assert_eq!(*acknowledged_pushes.lock().unwrap(), [1]);
        assert_eq!(
            metrics
                .updates
                .event_bus_published_total
                .load(AtomicOrdering::Relaxed),
            1
        );
        assert_eq!(
            metrics
                .updates
                .event_bus_consumed_total
                .load(AtomicOrdering::Relaxed),
            1
        );
        assert_eq!(
            metrics
                .updates
                .push_delivered_total
                .load(AtomicOrdering::Relaxed),
            1
        );
        assert_eq!(
            metrics
                .updates
                .push_failed_total
                .load(AtomicOrdering::Relaxed),
            0
        );
    }
}
