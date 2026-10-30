//! 消息队列客户端模块
//!
//! 提供统一的客户端接口和订阅句柄。

use futures_util::stream::StreamExt;
use std::sync::Arc;

use super::{
    config::MqConfig,
    create_adapter,
    error::{MqError, MqResult},
    message::{Message, Offset, ReceivedMessage},
    metrics::{MetricsTimer, MqMetrics, MqOperationType},
    retry::{ExponentialBackoff, RetryExecutor, RetryStrategy},
    traits::{HealthCheck, HealthStatus, MessageQueueAdapter, MessageStream, TopicManager},
};

/// 消息队列客户端
pub struct MqClient {
    /// 适配器实例
    adapter: Arc<Box<dyn MessageQueueAdapter>>,
    /// 配置
    config: Arc<MqConfig>,
    /// 指标收集器
    metrics: Arc<MqMetrics>,
    /// 重试执行器
    retry_executor: Option<Arc<RetryExecutor<ExponentialBackoff>>>,
}

impl MqClient {
    /// 创建新的客户端
    pub async fn new(config: MqConfig) -> MqResult<Self> {
        config.validate().map_err(|e| MqError::configuration(e))?;

        let mut adapter = create_adapter(&config).await?;
        adapter.connect().await?;

        let metrics = if config.enable_metrics {
            Arc::new(MqMetrics::new())
        } else {
            Arc::new(MqMetrics::new())
        };

        metrics.increment_active_connections();

        let retry_executor = if config.retry.enabled {
            let strategy = ExponentialBackoff::from_config(&config.retry);
            Some(Arc::new(RetryExecutor::new(strategy)))
        } else {
            None
        };

        Ok(Self {
            adapter: Arc::new(adapter),
            config: Arc::new(config),
            metrics,
            retry_executor,
        })
    }

    /// 创建客户端构建器
    pub fn builder() -> MqClientBuilder {
        MqClientBuilder::new()
    }

    // ==================== 消息发送 ====================

    /// 发送消息（便捷方法，使用字节切片）
    ///
    /// # Arguments
    /// * `topic` - 主题名称
    /// * `payload` - 消息负载
    pub async fn send(&self, topic: &str, payload: &[u8]) -> MqResult<Offset> {
        let message = Message::new(payload);
        self.send_message(topic, message).await
    }

    /// 发送消息对象
    ///
    /// # Arguments
    /// * `topic` - 主题名称
    /// * `message` - 消息对象
    pub async fn send_message(&self, topic: &str, message: Message) -> MqResult<Offset> {
        let timer = MetricsTimer::new(self.metrics.clone(), MqOperationType::Send);

        let result = if let Some(ref retry) = self.retry_executor {
            let adapter = self.adapter.clone();
            let topic = topic.to_string();
            let message = message.clone();

            retry
                .execute(|| {
                    let adapter = adapter.clone();
                    let topic = topic.clone();
                    let message = message.clone();
                    async move { adapter.send_message(&topic, message).await }
                })
                .await
        } else {
            self.adapter.send_message(topic, message.clone()).await
        };

        match &result {
            Ok(_) => {
                timer.success();
                self.metrics.record_bytes_sent(message.size() as u64);
            }
            Err(_) => timer.failure(),
        }

        result.map_err(|e| e.with_topic(topic))
    }

    /// 批量发送消息
    ///
    /// # Arguments
    /// * `topic` - 主题名称
    /// * `payloads` - 消息负载列表
    pub async fn send_batch(&self, topic: &str, payloads: &[&[u8]]) -> MqResult<Vec<Offset>> {
        let messages: Vec<Message> = payloads
            .iter()
            .map(|payload| Message::new(*payload))
            .collect();

        self.send_messages_batch(topic, messages).await
    }

    /// 批量发送消息对象
    ///
    /// # Arguments
    /// * `topic` - 主题名称
    /// * `messages` - 消息对象列表
    pub async fn send_messages_batch(
        &self,
        topic: &str,
        messages: Vec<Message>,
    ) -> MqResult<Vec<Offset>> {
        let timer = MetricsTimer::new(self.metrics.clone(), MqOperationType::BatchSend);

        let total_bytes: usize = messages.iter().map(|m| m.size()).sum();

        let result = if let Some(ref retry) = self.retry_executor {
            let adapter = self.adapter.clone();
            let topic = topic.to_string();
            let messages = messages.clone();

            retry
                .execute(|| {
                    let adapter = adapter.clone();
                    let topic = topic.clone();
                    let messages = messages.clone();
                    async move { adapter.send_messages_batch(&topic, messages).await }
                })
                .await
        } else {
            self.adapter.send_messages_batch(topic, messages).await
        };

        match &result {
            Ok(_) => {
                timer.success();
                self.metrics.record_bytes_sent(total_bytes as u64);
            }
            Err(_) => timer.failure(),
        }

        result.map_err(|e| e.with_topic(topic))
    }

    // ==================== 消息接收 ====================

    /// 订阅主题
    ///
    /// # Arguments
    /// * `topic` - 主题名称
    ///
    /// # Returns
    /// 返回订阅句柄
    pub async fn subscribe(&self, topic: &str) -> MqResult<SubscriptionHandle> {
        let timer = MetricsTimer::new(self.metrics.clone(), MqOperationType::Subscribe);

        let stream = self.adapter.subscribe(topic).await;

        match &stream {
            Ok(_) => timer.success(),
            Err(_) => timer.failure(),
        }

        let stream = stream.map_err(|e| e.with_topic(topic))?;

        Ok(SubscriptionHandle {
            stream,
            topic: topic.to_string(),
            metrics: self.metrics.clone(),
        })
    }

    /// 订阅多个主题
    ///
    /// # Arguments
    /// * `topics` - 主题名称列表
    pub async fn subscribe_multiple(&self, topics: &[&str]) -> MqResult<SubscriptionHandle> {
        let timer = MetricsTimer::new(self.metrics.clone(), MqOperationType::Subscribe);

        let stream = self.adapter.subscribe_multiple(topics).await;

        match &stream {
            Ok(_) => timer.success(),
            Err(_) => timer.failure(),
        }

        let stream = stream?;
        let topics_str = topics.join(",");

        Ok(SubscriptionHandle {
            stream,
            topic: topics_str,
            metrics: self.metrics.clone(),
        })
    }

    /// 从指定偏移量开始消费
    ///
    /// # Arguments
    /// * `topic` - 主题名称
    /// * `offset` - 起始偏移量
    pub async fn consume_from_offset(
        &self,
        topic: &str,
        offset: Offset,
    ) -> MqResult<SubscriptionHandle> {
        let timer = MetricsTimer::new(self.metrics.clone(), MqOperationType::Subscribe);

        let stream = self.adapter.consume_from_offset(topic, offset).await;

        match &stream {
            Ok(_) => timer.success(),
            Err(_) => timer.failure(),
        }

        let stream = stream.map_err(|e| e.with_topic(topic))?;

        Ok(SubscriptionHandle {
            stream,
            topic: topic.to_string(),
            metrics: self.metrics.clone(),
        })
    }

    // ==================== 主题管理 ====================

    /// 创建主题（如果适配器支持）
    pub async fn create_topic(
        &self,
        topic: &str,
        partitions: u32,
        replication_factor: u32,
    ) -> MqResult<()> {
        if let Some(manager) = self.adapter_as_topic_manager() {
            manager
                .create_topic(topic, partitions, replication_factor)
                .await
        } else {
            Err(MqError::topic_error(
                "Topic management not supported by this backend",
            ))
        }
    }

    /// 删除主题（如果适配器支持）
    pub async fn delete_topic(&self, topic: &str) -> MqResult<()> {
        if let Some(manager) = self.adapter_as_topic_manager() {
            manager.delete_topic(topic).await
        } else {
            Err(MqError::topic_error(
                "Topic management not supported by this backend",
            ))
        }
    }

    /// 列出所有主题（如果适配器支持）
    pub async fn list_topics(&self) -> MqResult<Vec<String>> {
        if let Some(manager) = self.adapter_as_topic_manager() {
            manager.list_topics().await
        } else {
            Err(MqError::topic_error(
                "Topic management not supported by this backend",
            ))
        }
    }

    /// 检查主题是否存在（如果适配器支持）
    pub async fn topic_exists(&self, topic: &str) -> MqResult<bool> {
        if let Some(manager) = self.adapter_as_topic_manager() {
            manager.topic_exists(topic).await
        } else {
            Err(MqError::topic_error(
                "Topic management not supported by this backend",
            ))
        }
    }

    // ==================== 健康检查 ====================

    /// 执行健康检查
    pub async fn health_check(&self) -> MqResult<HealthStatus> {
        if let Some(health) = self.adapter_as_health_check() {
            let timer = MetricsTimer::new(self.metrics.clone(), MqOperationType::HealthCheck);
            let result = health.check_health().await;

            match &result {
                Ok(_) => timer.success(),
                Err(_) => timer.failure(),
            }

            result
        } else {
            // 默认健康检查：测试连接
            if self.adapter.is_connected().await {
                Ok(HealthStatus::healthy())
            } else {
                Ok(HealthStatus::unhealthy("Not connected"))
            }
        }
    }

    // ==================== 工具方法 ====================

    /// 获取指标快照
    pub fn metrics(&self) -> Arc<MqMetrics> {
        self.metrics.clone()
    }

    /// 获取配置
    pub fn config(&self) -> &MqConfig {
        &self.config
    }

    /// 获取后端名称
    pub fn backend_name(&self) -> &'static str {
        self.adapter.backend_name()
    }

    /// 检查连接状态
    pub async fn is_connected(&self) -> bool {
        self.adapter.is_connected().await
    }

    /// 断开连接
    pub async fn disconnect(&mut self) -> MqResult<()> {
        self.metrics.decrement_active_connections();
        Arc::get_mut(&mut self.adapter)
            .ok_or_else(|| MqError::connection("Cannot get mutable reference to adapter"))?
            .disconnect()
            .await
    }

    // ==================== 内部方法 ====================

    fn adapter_as_topic_manager(&self) -> Option<&dyn TopicManager> {
        // 尝试将适配器转换为 TopicManager
        // 注意：这需要适配器同时实现 TopicManager trait
        None // 默认不支持
    }

    fn adapter_as_health_check(&self) -> Option<&dyn HealthCheck> {
        // 尝试将适配器转换为 HealthCheck
        None // 默认不支持
    }
}

impl Drop for MqClient {
    fn drop(&mut self) {
        self.metrics.decrement_active_connections();
    }
}

/// 订阅句柄
pub struct SubscriptionHandle {
    stream: MessageStream,
    topic: String,
    metrics: Arc<MqMetrics>,
}

impl SubscriptionHandle {
    /// 接收下一条消息
    pub async fn next(&mut self) -> Option<MqResult<ReceivedMessage>> {
        let timer = MetricsTimer::new(self.metrics.clone(), MqOperationType::Receive);

        match self.stream.next().await {
            Some(Ok(msg)) => {
                timer.success();
                self.metrics
                    .record_bytes_received(msg.message.size() as u64);
                Some(Ok(msg))
            }
            Some(Err(e)) => {
                timer.failure();
                Some(Err(e.with_topic(&self.topic)))
            }
            None => None,
        }
    }

    /// 获取主题名称
    pub fn topic(&self) -> &str {
        &self.topic
    }

    /// 转换为异步迭代器
    pub fn into_stream(self) -> MessageStream {
        self.stream
    }
}

/// 客户端构建器
pub struct MqClientBuilder {
    config: MqConfig,
}

impl MqClientBuilder {
    /// 创建新的构建器
    pub fn new() -> Self {
        Self {
            config: MqConfig::default(),
        }
    }

    /// 设置后端
    pub fn backend(mut self, backend: super::config::MqBackend) -> Self {
        self.config.backend = backend;
        self
    }

    /// 设置端点
    pub fn endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.config.endpoint = endpoint.into();
        self
    }

    /// 设置配置
    pub fn config(mut self, config: MqConfig) -> Self {
        self.config = config;
        self
    }

    /// 构建客户端
    pub async fn build(self) -> MqResult<MqClient> {
        MqClient::new(self.config).await
    }
}

impl Default for MqClientBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_client_builder() {
        let builder = MqClient::builder()
            .backend(super::super::config::MqBackend::Fluvio)
            .endpoint("localhost:9003");

        assert_eq!(
            builder.config.backend,
            super::super::config::MqBackend::Fluvio
        );
        assert_eq!(builder.config.endpoint, "localhost:9003");
    }
}
