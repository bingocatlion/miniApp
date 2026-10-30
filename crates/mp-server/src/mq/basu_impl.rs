//! Basu 消息队列适配器（进程内内存实现）。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_stream::stream;
use async_trait::async_trait;
use tokio::sync::RwLock;

use super::config::MqConfig;
use super::error::{MqError, MqResult};
use super::message::{Message, Offset, PartitionInfo, ReceivedMessage};
use super::traits::{
    HealthCheck, HealthStatus, MessageQueueAdapter, MessageStream, MqBacklogSnapshot,
    ServiceMetrics, TopicManager,
};

#[derive(Debug, Default)]
struct BasuTopicState {
    messages: Vec<Message>,
}

#[derive(Debug, Default)]
struct BasuState {
    connected: bool,
    topics: HashMap<String, BasuTopicState>,
}

/// Basu 适配器：单机、零外部依赖、用于本地开发/测试。
pub struct BasuMqAdapter {
    config: MqConfig,
    state: Arc<RwLock<BasuState>>,
}

impl BasuMqAdapter {
    /// 创建新的 Basu 适配器。
    pub async fn new(config: &MqConfig) -> MqResult<Self> {
        Ok(Self {
            config: config.clone(),
            state: Arc::new(RwLock::new(BasuState::default())),
        })
    }

    async fn ensure_topic_exists(&self, topic: &str) -> MqResult<()> {
        if self.state.read().await.topics.contains_key(topic) {
            Ok(())
        } else {
            Err(MqError::topic_error(format!("topic not found: {topic}")).with_topic(topic))
        }
    }
}

#[async_trait]
impl MessageQueueAdapter for BasuMqAdapter {
    async fn connect(&mut self) -> MqResult<()> {
        self.state.write().await.connected = true;
        Ok(())
    }

    async fn disconnect(&mut self) -> MqResult<()> {
        self.state.write().await.connected = false;
        Ok(())
    }

    async fn is_connected(&self) -> bool {
        self.state.read().await.connected
    }

    async fn send_message(&self, topic: &str, message: Message) -> MqResult<Offset> {
        self.ensure_topic_exists(topic).await?;
        let mut state = self.state.write().await;
        let topic_state = state
            .topics
            .get_mut(topic)
            .ok_or_else(|| MqError::topic_error(format!("topic not found: {topic}")))?;
        let offset = Offset::new(topic_state.messages.len() as u64);
        topic_state.messages.push(message);
        Ok(offset)
    }

    async fn send_messages_batch(
        &self,
        topic: &str,
        messages: Vec<Message>,
    ) -> MqResult<Vec<Offset>> {
        self.ensure_topic_exists(topic).await?;
        let mut state = self.state.write().await;
        let topic_state = state
            .topics
            .get_mut(topic)
            .ok_or_else(|| MqError::topic_error(format!("topic not found: {topic}")))?;
        let start = topic_state.messages.len() as u64;
        let mut offsets = Vec::with_capacity(messages.len());
        for (idx, message) in messages.into_iter().enumerate() {
            offsets.push(Offset::new(start + idx as u64));
            topic_state.messages.push(message);
        }
        Ok(offsets)
    }

    async fn subscribe(&self, topic: &str) -> MqResult<MessageStream> {
        self.ensure_topic_exists(topic).await?;
        let topic_name = topic.to_string();
        let state = Arc::clone(&self.state);
        let output = stream! {
            let mut next_offset = 0u64;
            loop {
                let batch = {
                    let read = state.read().await;
                    let Some(topic_state) = read.topics.get(&topic_name) else {
                        yield Err(MqError::subscribe(format!("topic removed: {topic_name}")));
                        break;
                    };
                    let start = next_offset as usize;
                    if start >= topic_state.messages.len() {
                        Vec::new()
                    } else {
                        topic_state.messages[start..].to_vec()
                    }
                };

                if batch.is_empty() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }

                for message in batch {
                    let offset = Offset::new(next_offset);
                    next_offset += 1;
                    yield Ok(ReceivedMessage::new(
                        message,
                        topic_name.clone(),
                        Some(0),
                        offset,
                    ));
                }
            }
        };
        Ok(Box::pin(output))
    }

    async fn consume_from_offset(&self, topic: &str, offset: Offset) -> MqResult<MessageStream> {
        self.ensure_topic_exists(topic).await?;
        let topic_name = topic.to_string();
        let state = Arc::clone(&self.state);
        let output = stream! {
            let mut next_offset = offset.value();
            loop {
                let batch = {
                    let read = state.read().await;
                    let Some(topic_state) = read.topics.get(&topic_name) else {
                        yield Err(MqError::subscribe(format!("topic removed: {topic_name}")));
                        break;
                    };
                    let start = next_offset as usize;
                    if start >= topic_state.messages.len() {
                        Vec::new()
                    } else {
                        topic_state.messages[start..].to_vec()
                    }
                };

                if batch.is_empty() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }

                for message in batch {
                    let current_offset = Offset::new(next_offset);
                    next_offset += 1;
                    yield Ok(ReceivedMessage::new(
                        message,
                        topic_name.clone(),
                        Some(0),
                        current_offset,
                    ));
                }
            }
        };
        Ok(Box::pin(output))
    }

    fn backend_name(&self) -> &'static str {
        "basu"
    }

    fn client_id(&self) -> Option<&str> {
        self.config.client_id.as_deref()
    }
}

#[async_trait]
impl TopicManager for BasuMqAdapter {
    async fn create_topic(&self, name: &str, _partitions: u32, _replicas: u32) -> MqResult<()> {
        self.state
            .write()
            .await
            .topics
            .entry(name.to_string())
            .or_insert_with(BasuTopicState::default);
        Ok(())
    }

    async fn delete_topic(&self, name: &str) -> MqResult<()> {
        self.state.write().await.topics.remove(name);
        Ok(())
    }

    async fn list_topics(&self) -> MqResult<Vec<String>> {
        Ok(self.state.read().await.topics.keys().cloned().collect())
    }

    async fn topic_exists(&self, name: &str) -> MqResult<bool> {
        Ok(self.state.read().await.topics.contains_key(name))
    }

    async fn get_partition_info(&self, topic: &str) -> MqResult<Vec<PartitionInfo>> {
        self.ensure_topic_exists(topic).await?;
        let end_offset = {
            let read = self.state.read().await;
            read.topics
                .get(topic)
                .map(|state| Offset::new(state.messages.len() as u64))
                .unwrap_or_else(|| Offset::new(0))
        };
        Ok(vec![PartitionInfo {
            id: 0,
            leader: Some("basu-local".to_string()),
            replicas: vec!["basu-local".to_string()],
            in_sync_replicas: vec!["basu-local".to_string()],
            beginning_offset: Offset::new(0),
            end_offset,
        }])
    }

    async fn get_message_count(&self, topic: &str) -> MqResult<u64> {
        self.ensure_topic_exists(topic).await?;
        let read = self.state.read().await;
        Ok(read
            .topics
            .get(topic)
            .map(|state| state.messages.len() as u64)
            .unwrap_or(0))
    }

    async fn backlog_snapshot(
        &self,
        topic: &str,
        consumer_group: Option<&str>,
    ) -> MqResult<MqBacklogSnapshot> {
        let message_count = self.get_message_count(topic).await?;
        let mut snapshot = MqBacklogSnapshot::unsupported(
            self.backend_name(),
            topic,
            consumer_group,
            "basu topic message_count is not consumer-group backlog",
        );
        snapshot.message_count = Some(message_count);
        Ok(snapshot)
    }
}

#[async_trait]
impl HealthCheck for BasuMqAdapter {
    async fn check_health(&self) -> MqResult<HealthStatus> {
        if self.is_connected().await {
            Ok(HealthStatus::healthy().with_latency(0))
        } else {
            Ok(HealthStatus::unhealthy("not connected"))
        }
    }

    async fn version(&self) -> MqResult<String> {
        Ok("basu-embedded-1".to_string())
    }

    async fn metrics(&self) -> MqResult<ServiceMetrics> {
        let read = self.state.read().await;
        let messages_sent = read
            .topics
            .values()
            .map(|topic| topic.messages.len() as u64)
            .sum::<u64>();
        Ok(ServiceMetrics {
            connections: 1,
            active_connections: u64::from(read.connected),
            messages_sent,
            messages_received: 0,
            errors: 0,
            avg_latency_ms: 0.0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;
    use tokio::time::{timeout, Duration};

    #[tokio::test]
    async fn basu_adapter_supports_send_and_subscribe() {
        let config = MqConfig::default();
        let mut adapter = BasuMqAdapter::new(&config)
            .await
            .expect("new should succeed");
        adapter.connect().await.expect("connect should succeed");
        adapter
            .create_topic("updates", 1, 1)
            .await
            .expect("create topic should succeed");

        let offset = adapter
            .send_message("updates", Message::new(b"hello"))
            .await
            .expect("send should succeed");
        assert_eq!(offset.value(), 0);

        let mut stream = adapter
            .subscribe("updates")
            .await
            .expect("subscribe should succeed");
        let received = timeout(Duration::from_secs(1), stream.next())
            .await
            .expect("next should not timeout")
            .expect("stream should yield message")
            .expect("message should be ok");
        assert_eq!(received.payload(), b"hello");
        assert_eq!(received.offset.value(), 0);
    }

    #[tokio::test]
    async fn basu_adapter_topic_management_and_count_work() {
        let config = MqConfig::default();
        let mut adapter = BasuMqAdapter::new(&config)
            .await
            .expect("new should succeed");
        adapter.connect().await.expect("connect should succeed");
        adapter
            .create_topic("events", 1, 1)
            .await
            .expect("create topic should succeed");

        adapter
            .send_messages_batch(
                "events",
                vec![Message::new(b"a"), Message::new(b"b"), Message::new(b"c")],
            )
            .await
            .expect("batch send should succeed");

        let count = adapter
            .get_message_count("events")
            .await
            .expect("count should succeed");
        assert_eq!(count, 3);

        let partitions = adapter
            .get_partition_info("events")
            .await
            .expect("partition info should succeed");
        assert_eq!(partitions.len(), 1);
        assert_eq!(partitions[0].end_offset.value(), 3);
    }

    #[tokio::test]
    async fn basu_backlog_snapshot_reports_message_count_without_claiming_lag() {
        let config = MqConfig::default();
        let mut adapter = BasuMqAdapter::new(&config)
            .await
            .expect("new should succeed");
        adapter.connect().await.expect("connect should succeed");
        adapter
            .create_topic("events", 1, 1)
            .await
            .expect("create topic should succeed");
        adapter
            .send_messages_batch("events", vec![Message::new(b"a"), Message::new(b"b")])
            .await
            .expect("batch send should succeed");

        let snapshot = adapter
            .backlog_snapshot("events", Some("updates-writer"))
            .await
            .expect("snapshot should succeed");

        assert_eq!(snapshot.backend, "basu");
        assert_eq!(snapshot.topic, "events");
        assert_eq!(snapshot.consumer_group.as_deref(), Some("updates-writer"));
        assert_eq!(snapshot.message_count, Some(2));
        assert!(!snapshot.supported);
        assert_eq!(snapshot.backlog, None);
        assert_eq!(snapshot.lag, None);
        assert!(snapshot
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("not consumer-group backlog"));
    }
}
