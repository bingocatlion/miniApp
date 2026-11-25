//! 通用消息队列服务抽象层
//!
//! 当前平台可选进程内 Basu 与启用 `mq-nats` 时的 NATS，共用消息 API。
//!
//! # 特性
//!
//! - **适配器无感**: 统一 API，支持多种消息队列后端
//! - **功能完备**: 发送、接收、订阅、批量操作、事务
//! - **高性能**: 异步 API、连接池、批量优化
//! - **生产就绪**: 完善错误处理、重试机制、监控指标
//!
//! # 架构设计
//!
//! ```text
//! +-----------------------------------+
//! |       应用程序层 (Application)     |
//! +-----------------------------------+
//! |   通用消息队列服务模块 (Common MQ)  |
//! +-----------------------------------+
//! | 适配层 (Adapter Layer)            |
//! |  +------------+  +-------------+  |
//! |  | Fluvio适配器|  | RobustMQ适配器| |
//! |  +------------+  +-------------+  |
//! |  +------------+  +-------------+  |
//! |  | Iggy适配器  |  | Kafka适配器   | |
//! |  +------------+  +-------------+  |
//! |  +------------+  +-------------+  |
//! |  | NATS适配器  |  | Redpanda适配器| |
//! |  +------------+  +-------------+  |
//! +-----------------------------------+
//! | 底层消息队列服务                    |
//! +-----------------------------------+
//! ```
//!
//! # 使用示例
//!
//! ```rust,ignore
//! use mp_server::mq::{MqClient, MqConfig, MqBackend, MessageBuilder};
//!
//! // 创建配置
//! let config = MqConfig::builder()
//!     .backend(MqBackend::Basu)
//!     .endpoint("localhost:9092")
//!     .build()?;
//!
//! // 创建客户端
//! let client = MqClient::new(config).await?;
//!
//! // 发送消息
//! client.send("my-topic", b"Hello, World!").await?;
//!
//! // 发送带元数据的消息
//! let message = MessageBuilder::new()
//!     .payload(b"Hello")
//!     .key(b"user-1")
//!     .header("type", "greeting")
//!     .build();
//! client.send_message("my-topic", message).await?;
//!
//! // 批量发送
//! let messages = vec![b"msg1".as_slice(), b"msg2", b"msg3"];
//! client.send_batch("my-topic", &messages).await?;
//!
//! // 订阅消息
//! let mut stream = client.subscribe("my-topic").await?;
//! while let Some(msg) = stream.next().await {
//!     match msg {
//!         Ok(received) => {
//!             println!("Received: {:?}", received.payload);
//!             received.ack().await?;
//!         }
//!         Err(e) => eprintln!("Error: {}", e),
//!     }
//! }
//! ```

mod basu_impl;
mod client;
mod config;
mod error;
mod message;
mod metrics;
mod platform;
mod retry;
mod traits;

#[cfg(feature = "mq-nats")]
mod nats_impl;

#[cfg(test)]
mod tests;

// 公开导出
pub use config::{
    FluvioConfig, IggyConfig, KafkaConfig, MqBackend, MqConfig, MqConfigBuilder, NatsConfig,
    PoolConfig, RedpandaConfig, RetryConfig, RobustMqConfig, TlsConfig,
};

pub use error::{ErrorKind, MqError, MqResult};

pub use traits::{
    HealthCheck, HealthStatus, MessageQueueAdapter, MessageStream, MqBacklogSnapshot,
    MqPartitionBacklog, TopicManager, TransactionSupport,
};

pub use message::{
    DeliveryGuarantee, Message, MessageBuilder, MessageHeaders, MessagePriority, MessageStatus,
    Offset, PartitionInfo, ReceivedMessage,
};

pub use client::{MqClient, MqClientBuilder, SubscriptionHandle};
pub(crate) use metrics::append_send_failure_metrics;
pub use platform::PlatformBus;

pub use retry::{ExponentialBackoff, FixedDelay, NoRetry, RetryExecutor, RetryStrategy};

pub use metrics::{
    LatencyHistogram, MetricsSnapshot as MqMetricsSnapshot, MqMetrics, MqOperationType,
};

#[cfg(feature = "mq-nats")]
pub use nats_impl::NatsAdapter;

/// Prelude 模块，方便导入常用类型
pub mod prelude {
    pub use super::{
        DeliveryGuarantee, HealthCheck, HealthStatus, Message, MessageBuilder, MessageQueueAdapter,
        MessageStream, MqBackend, MqBacklogSnapshot, MqClient, MqClientBuilder, MqConfig,
        MqConfigBuilder, MqError, MqPartitionBacklog, MqResult, ReceivedMessage, TopicManager,
    };
}

/// 创建适配器的工厂函数
pub async fn create_adapter(config: &MqConfig) -> MqResult<Box<dyn MessageQueueAdapter>> {
    match config.backend {
        MqBackend::Basu => {
            let adapter = basu_impl::BasuMqAdapter::new(config).await?;
            Ok(Box::new(adapter))
        }
        #[cfg(feature = "mq-nats")]
        MqBackend::Nats => {
            let adapter = nats_impl::NatsAdapter::new(config).await?;
            Ok(Box::new(adapter))
        }
        #[allow(unreachable_patterns)]
        _ => Err(MqError::backend_not_available(
            &config.backend.to_string(),
            "Backend not compiled. Enable the corresponding feature flag.",
        )),
    }
}
