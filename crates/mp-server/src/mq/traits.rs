//! 消息队列适配器 Trait 定义
//!
//! 定义统一的适配器接口，所有后端必须实现这些 trait。

use async_trait::async_trait;
use futures_util::stream::Stream;
use std::pin::Pin;

#[cfg(feature = "im")]
pub use crate::updates::backlog::{MqBacklogSnapshot, MqPartitionBacklog};
// Without `im` the `updates` tree is not compiled; its self-contained backlog types are still needed by the
// MQ adapters (backend-copy-plan §2.6).
#[cfg(not(feature = "im"))]
#[path = "../updates/backlog.rs"]
mod backlog;
#[cfg(not(feature = "im"))]
pub use backlog::{MqBacklogSnapshot, MqPartitionBacklog};

use super::error::{MqError, MqResult};
use super::message::{Message, Offset, PartitionInfo, ReceivedMessage};

/// 消息流类型别名
pub type MessageStream = Pin<Box<dyn Stream<Item = MqResult<ReceivedMessage>> + Send>>;

/// 健康状态
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthStatus {
    /// 是否健康
    pub healthy: bool,
    /// 状态消息
    pub message: Option<String>,
    /// 延迟（毫秒）
    pub latency_ms: Option<u64>,
}

impl HealthStatus {
    /// 创建健康状态
    pub fn healthy() -> Self {
        Self {
            healthy: true,
            message: None,
            latency_ms: None,
        }
    }

    /// 创建不健康状态
    pub fn unhealthy(message: impl Into<String>) -> Self {
        Self {
            healthy: false,
            message: Some(message.into()),
            latency_ms: None,
        }
    }

    /// 附加延迟信息
    pub fn with_latency(mut self, latency_ms: u64) -> Self {
        self.latency_ms = Some(latency_ms);
        self
    }
}

/// 服务指标
#[derive(Debug, Clone, Default)]
pub struct ServiceMetrics {
    /// 连接数
    pub connections: u64,
    /// 活跃连接数
    pub active_connections: u64,
    /// 消息发送数
    pub messages_sent: u64,
    /// 消息接收数
    pub messages_received: u64,
    /// 错误数
    pub errors: u64,
    /// 平均延迟（毫秒）
    pub avg_latency_ms: f64,
}

/// 健康检查 trait
#[async_trait]
pub trait HealthCheck: Send + Sync {
    /// 执行健康检查
    async fn check_health(&self) -> MqResult<HealthStatus>;

    /// 获取服务版本信息
    async fn version(&self) -> MqResult<String> {
        Ok("unknown".to_string())
    }

    /// 获取服务指标
    async fn metrics(&self) -> MqResult<ServiceMetrics> {
        Ok(ServiceMetrics::default())
    }
}

/// 主题管理 trait
#[async_trait]
pub trait TopicManager: Send + Sync {
    /// 创建主题
    async fn create_topic(&self, name: &str, partitions: u32, replicas: u32) -> MqResult<()>;

    /// 删除主题
    async fn delete_topic(&self, name: &str) -> MqResult<()>;

    /// 列出所有主题
    async fn list_topics(&self) -> MqResult<Vec<String>>;

    /// 检查主题是否存在
    async fn topic_exists(&self, name: &str) -> MqResult<bool>;

    /// 获取主题的分区信息
    async fn get_partition_info(&self, topic: &str) -> MqResult<Vec<PartitionInfo>>;

    /// 获取主题的消息数量
    async fn get_message_count(&self, _topic: &str) -> MqResult<u64> {
        Ok(0)
    }

    /// 获取 topic + consumer group 维度的 backlog 诊断快照。
    ///
    /// 默认返回 `supported=false`，因为 topic 消息总数不能证明消费组 lag。
    async fn backlog_snapshot(
        &self,
        topic: &str,
        consumer_group: Option<&str>,
    ) -> MqResult<MqBacklogSnapshot> {
        Ok(MqBacklogSnapshot::unsupported(
            "unknown",
            topic,
            consumer_group,
            "backlog snapshot unsupported",
        ))
    }
}

/// 核心消息队列适配器 trait
///
/// 所有消息队列后端必须实现此 trait，提供基本的消息操作。
#[async_trait]
pub trait MessageQueueAdapter: TopicManager + HealthCheck + Send + Sync {
    // ==================== 连接管理 ====================

    /// 连接到消息队列服务
    async fn connect(&mut self) -> MqResult<()>;

    /// 断开与消息队列服务的连接
    async fn disconnect(&mut self) -> MqResult<()>;

    /// 检查连接是否活跃
    async fn is_connected(&self) -> bool;

    // ==================== 消息发送 ====================

    /// 发送单条消息
    async fn send_message(&self, topic: &str, message: Message) -> MqResult<Offset>;

    /// Waits for broker acceptance when the ordinary send returns after local enqueueing.
    async fn send_confirmed(&self, topic: &str, message: Message) -> MqResult<Offset> {
        self.send_message(topic, message).await
    }

    /// 批量发送消息
    async fn send_messages_batch(
        &self,
        topic: &str,
        messages: Vec<Message>,
    ) -> MqResult<Vec<Offset>>;

    // ==================== 消息接收 ====================

    /// 订阅主题
    async fn subscribe(&self, topic: &str) -> MqResult<MessageStream>;

    /// Returns the broker's identity for a subscription shared by several consumers.
    fn subscription_group(&self, group_id: &str) -> Option<String> {
        Some(group_id.to_owned())
    }

    /// 使用指定消费组订阅主题。
    ///
    /// Kafka / Redpanda 这类 group-based broker 用它区分“共享写入消费组”和
    /// “每节点在线 push fanout 消费组”。不支持消费组覆盖的后端默认回落到普通订阅。
    async fn subscribe_with_group(
        &self,
        topic: &str,
        _group_id: Option<&str>,
    ) -> MqResult<MessageStream> {
        self.subscribe(topic).await
    }

    /// 订阅多个主题
    async fn subscribe_multiple(&self, topics: &[&str]) -> MqResult<MessageStream> {
        // 默认实现：只订阅第一个主题
        if topics.is_empty() {
            return Err(MqError::subscribe("No topics provided"));
        }
        self.subscribe(topics[0]).await
    }

    /// 从指定偏移量开始消费
    async fn consume_from_offset(&self, topic: &str, offset: Offset) -> MqResult<MessageStream> {
        // 默认实现：不支持
        let _ = (topic, offset);
        Err(MqError::subscribe("consume_from_offset not supported"))
    }

    /// 确认消息
    async fn ack(&self, _message: &ReceivedMessage) -> MqResult<()> {
        Ok(())
    }

    /// 拒绝消息
    async fn nack(&self, _message: &ReceivedMessage) -> MqResult<()> {
        Ok(())
    }

    // ==================== 元数据 ====================

    /// 获取后端名称
    fn backend_name(&self) -> &'static str {
        "unknown"
    }

    /// 获取配置的客户端 ID
    fn client_id(&self) -> Option<&str> {
        None
    }
}

/// 事务支持 trait（可选实现）
#[async_trait]
pub trait TransactionSupport: Send + Sync {
    /// 开始事务
    async fn begin_transaction(&self) -> MqResult<Box<dyn Transaction>>;
}

/// 事务 trait
#[async_trait]
pub trait Transaction: Send + Sync {
    /// 发送消息（在事务中）
    async fn send(&mut self, topic: &str, message: Message) -> MqResult<()>;

    /// 批量发送消息（在事务中）
    async fn send_batch(&mut self, topic: &str, messages: Vec<Message>) -> MqResult<()> {
        for msg in messages {
            self.send(topic, msg).await?;
        }
        Ok(())
    }

    /// 提交事务
    async fn commit(self: Box<Self>) -> MqResult<()>;

    /// 回滚事务
    async fn rollback(self: Box<Self>) -> MqResult<()>;
}
