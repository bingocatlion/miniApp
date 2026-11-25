//! Redis 统一缓存抽象层
//!
//! 提供支持单节点、哨兵模式和集群模式的统一 Redis 缓存操作接口。
//!
//! # 架构设计
//!
//! - `UnifiedRedisClient`: 统一客户端入口，工厂模式创建
//! - `UnifiedRedisConnection`: 统一连接抽象，屏蔽底层差异
//! - `CommandBuilder`: 类型安全的命令构建器
//! - `RedisConfig`: 配置管理
//!
//! # 使用示例
//!
//! ```rust,ignore
//! use crate::redis_runtime::{UnifiedRedisClient, RedisConfig, CommandBuilder};
//!
//! // 从配置创建客户端
//! let config = RedisConfig::from_env()?;
//! let client = UnifiedRedisClient::new(config).await?;
//!
//! // 获取连接
//! let mut conn = client.get_connection().await?;
//!
//! // 使用命令构建器
//! let cmd = CommandBuilder::set("user:1", "John").ex(3600).build();
//! let result = conn.execute(&cmd).await?;
//!
//! // 使用管道
//! let pipeline = CommandBuilder::pipeline()
//!     .set("key1", "value1")
//!     .set("key2", "value2")
//!     .build();
//! let results = conn.execute_pipeline(&pipeline).await?;
//! ```

mod client;
mod command;
mod config;
mod connection;
mod error;
mod metrics;
mod pool;

pub use client::{RedisClientFactory, UnifiedRedisClient};
pub use command::{CommandBuilder, PipelineBuilder, SetBuilder};
pub use config::{PoolConfig, RedisConfig, RedisMode, RetryConfig, SentinelConfig};
pub use connection::{ConnectionWrapper, UnifiedRedisConnection};
pub use error::{CacheError, CacheResult};
pub use metrics::{CacheMetrics, LatencySummary};
pub use pool::{ConnectionPool, PoolMetrics, PoolState, PooledConnectionGuard};

/// 重导出 redis-rs 的 Value 类型
pub use redis::Value;

/// Reports Redis connection and command events to the service that owns its metrics registry.
pub trait RedisMetricSink: Send + Sync {
    /// Records the result and duration of a Redis command.
    fn record_redis_operation(
        &self,
        operation: &str,
        status: &str,
        redis_mode: &str,
        duration_us: u64,
    );

    /// Records one connection attempt or a rejection by the circuit breaker.
    fn record_redis_connection_attempt(&self, status: &str, redis_mode: &str);

    /// Reports the current state of the circuit breaker for a Redis mode.
    fn set_redis_circuit_open(&self, redis_mode: &str, open: bool);
}

/// 预导入模块
pub mod prelude {
    pub use super::{
        CacheError, CacheResult, CommandBuilder, ConnectionPool, PipelineBuilder,
        RedisClientFactory, RedisConfig, RedisMode, UnifiedRedisClient, UnifiedRedisConnection,
        Value,
    };
}
