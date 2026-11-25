//! 统一连接模块
//!
//! 提供统一的 Redis 连接抽象，支持单节点、哨兵、集群模式

use redis::cluster_async::ClusterConnection;
use redis::{aio::MultiplexedConnection, Arg, Cmd, Pipeline, Value};
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;
use tokio::time::timeout;

use super::RedisMetricSink;
use crate::redis_runtime::config::RedisConfig;
use crate::redis_runtime::error::CacheError;

/// 统一的 Redis 连接抽象
///
/// 封装不同模式的连接，提供统一的命令执行接口
#[derive(Clone)]
pub enum UnifiedRedisConnection {
    /// 单节点/哨兵模式连接
    Standalone {
        connection: MultiplexedConnection,
        system_metrics: Option<Arc<dyn RedisMetricSink>>,
        redis_mode: &'static str,
    },
    /// 集群模式连接
    Cluster {
        connection: ClusterConnection,
        system_metrics: Option<Arc<dyn RedisMetricSink>>,
    },
}

impl std::fmt::Debug for UnifiedRedisConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Standalone { .. } => f.debug_tuple("Standalone").field(&"...").finish(),
            Self::Cluster { .. } => f.debug_tuple("Cluster").field(&"...").finish(),
        }
    }
}

impl UnifiedRedisConnection {
    /// 创建单节点 Redis 连接。
    pub fn standalone(connection: MultiplexedConnection) -> Self {
        Self::standalone_with_mode(connection, "standalone")
    }

    /// 创建带模式标签的单节点/哨兵 Redis 连接。
    pub fn standalone_with_mode(
        connection: MultiplexedConnection,
        redis_mode: &'static str,
    ) -> Self {
        Self::Standalone {
            connection,
            system_metrics: None,
            redis_mode,
        }
    }

    /// 创建集群 Redis 连接。
    pub fn cluster(connection: ClusterConnection) -> Self {
        Self::Cluster {
            connection,
            system_metrics: None,
        }
    }

    /// 为连接附加 SystemMetrics，用于生产 Redis 命令自动可观测性。
    pub fn with_system_metrics(mut self, system_metrics: Arc<dyn RedisMetricSink>) -> Self {
        match &mut self {
            Self::Standalone {
                system_metrics: metrics,
                ..
            } => *metrics = Some(system_metrics),
            Self::Cluster {
                system_metrics: metrics,
                ..
            } => *metrics = Some(system_metrics),
        }
        self
    }

    /// 获取连接模式名称
    pub fn mode_name(&self) -> &'static str {
        match self {
            Self::Standalone { redis_mode, .. } => redis_mode,
            Self::Cluster { .. } => "cluster",
        }
    }

    /// 执行单个命令
    ///
    /// # 参数
    ///
    /// * `cmd` - 要执行的 Redis 命令
    ///
    /// # 返回
    ///
    /// 返回 Redis 值或错误
    ///
    /// # 示例
    ///
    /// ```rust,ignore
    /// use crate::redis_runtime::{UnifiedRedisConnection, CommandBuilder};
    ///
    /// let cmd = CommandBuilder::get("key").build();
    /// let value = conn.execute(&cmd).await?;
    /// ```
    pub async fn execute(&mut self, cmd: &Cmd) -> Result<Value, CacheError> {
        let started_at = Instant::now();
        let operation = command_operation(cmd);
        let result = match self {
            Self::Standalone { connection, .. } => cmd
                .query_async(connection)
                .await
                .map_err(|e| CacheError::Command(e.to_string())),
            Self::Cluster { connection, .. } => cmd
                .query_async(connection)
                .await
                .map_err(|e| CacheError::Cluster(e.to_string())),
        };
        self.record_operation(&operation, result.is_ok(), started_at);
        result
    }

    /// 执行命令（带超时）
    ///
    /// # 参数
    ///
    /// * `cmd` - 要执行的 Redis 命令
    /// * `timeout_duration` - 超时时间
    ///
    /// # 返回
    ///
    /// 返回 Redis 值或错误（超时会返回 Timeout 错误）
    pub async fn execute_with_timeout(
        &mut self,
        cmd: &Cmd,
        timeout_duration: Duration,
    ) -> Result<Value, CacheError> {
        timeout(timeout_duration, self.execute(cmd))
            .await
            .map_err(|_| CacheError::Timeout(format!("命令执行超时: {:?}", timeout_duration)))?
    }

    /// 执行管道命令
    ///
    /// # 参数
    ///
    /// * `pipeline` - 要执行的 Redis 管道
    ///
    /// # 返回
    ///
    /// 返回值数组或错误
    ///
    /// # 示例
    ///
    /// ```rust,ignore
    /// use crate::redis_runtime::{UnifiedRedisConnection, CommandBuilder};
    ///
    /// let pipeline = CommandBuilder::pipeline()
    ///     .set("key1", "value1")
    ///     .set("key2", "value2")
    ///     .get("key1")
    ///     .build();
    ///
    /// let values = conn.execute_pipeline(&pipeline).await?;
    /// ```
    pub async fn execute_pipeline(
        &mut self,
        pipeline: &Pipeline,
    ) -> Result<Vec<Value>, CacheError> {
        let started_at = Instant::now();
        let result = match self {
            Self::Standalone { connection, .. } => pipeline
                .query_async(connection)
                .await
                .map_err(|e| CacheError::Command(e.to_string())),
            Self::Cluster { connection, .. } => pipeline
                .query_async(connection)
                .await
                .map_err(|e| CacheError::Cluster(e.to_string())),
        };
        self.record_operation("pipeline", result.is_ok(), started_at);
        result
    }

    /// 执行管道命令（带超时）
    pub async fn execute_pipeline_with_timeout(
        &mut self,
        pipeline: &Pipeline,
        timeout_duration: Duration,
    ) -> Result<Vec<Value>, CacheError> {
        timeout(timeout_duration, self.execute_pipeline(pipeline))
            .await
            .map_err(|_| CacheError::Timeout(format!("管道执行超时: {:?}", timeout_duration)))?
    }

    /// 执行命令并获取指定类型的结果
    ///
    /// # 类型参数
    ///
    /// * `T` - 目标类型，必须实现 `redis::FromRedisValue`
    ///
    /// # 参数
    ///
    /// * `cmd` - 要执行的 Redis 命令
    ///
    /// # 返回
    ///
    /// 返回转换后的值或错误
    pub async fn execute_typed<T: redis::FromRedisValue>(
        &mut self,
        cmd: &Cmd,
    ) -> Result<T, CacheError> {
        let value = self.execute(cmd).await?;
        redis::from_redis_value(value.clone()).map_err(|_e| CacheError::TypeError {
            expected: std::any::type_name::<T>().to_string(),
            actual: format!("{:?}", value),
        })
    }

    /// PING 命令检查连接健康状态
    pub async fn ping(&mut self) -> Result<bool, CacheError> {
        let mut cmd = Cmd::new();
        cmd.arg("PING");

        match self.execute(&cmd).await {
            Ok(Value::SimpleString(s)) if s == "PONG" => Ok(true),
            Ok(Value::BulkString(s)) if s == b"PONG" => Ok(true),
            Ok(_) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// 获取服务器信息
    pub async fn info(&mut self, section: Option<&str>) -> Result<String, CacheError> {
        let mut cmd = Cmd::new();
        cmd.arg("INFO");
        if let Some(s) = section {
            cmd.arg(s);
        }

        self.execute_typed(&cmd).await
    }

    /// 获取数据库大小
    pub async fn dbsize(&mut self) -> Result<i64, CacheError> {
        let mut cmd = Cmd::new();
        cmd.arg("DBSIZE");
        self.execute_typed(&cmd).await
    }
}

fn command_operation(cmd: &Cmd) -> String {
    match cmd.args_iter().next() {
        Some(Arg::Simple(value)) => std::str::from_utf8(value)
            .map(|value| value.to_ascii_lowercase())
            .unwrap_or_else(|_| "unknown".to_string()),
        Some(_) | None => "unknown".to_string(),
    }
}

impl UnifiedRedisConnection {
    fn record_operation(&self, operation: &str, success: bool, started_at: Instant) {
        let Some(metrics) = self.system_metrics() else {
            return;
        };
        let duration_us = started_at.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
        let status = if success { "ok" } else { "error" };
        metrics.record_redis_operation(operation, status, self.mode_name(), duration_us);
    }

    fn system_metrics(&self) -> Option<&Arc<dyn RedisMetricSink>> {
        match self {
            Self::Standalone { system_metrics, .. } => system_metrics.as_ref(),
            Self::Cluster { system_metrics, .. } => system_metrics.as_ref(),
        }
    }
}

/// 连接包装器，带配置信息
#[derive(Debug)]
pub struct ConnectionWrapper {
    /// 底层连接
    pub connection: UnifiedRedisConnection,
    /// 关联的配置
    pub config: RedisConfig,
}

impl ConnectionWrapper {
    /// 创建新的连接包装器
    pub fn new(connection: UnifiedRedisConnection, config: RedisConfig) -> Self {
        Self { connection, config }
    }

    /// 获取 key 前缀
    pub fn key_prefix(&self) -> Option<&str> {
        self.config.key_prefix.as_deref()
    }

    /// 添加前缀到 key
    pub fn prefixed_key(&self, key: &str) -> String {
        match &self.config.key_prefix {
            Some(prefix) => format!("{}:{}", prefix, key),
            None => key.to_string(),
        }
    }

    /// 执行命令（使用配置的超时时间）
    pub async fn execute(&mut self, cmd: &Cmd) -> Result<Value, CacheError> {
        self.connection
            .execute_with_timeout(cmd, self.config.command_timeout())
            .await
    }

    /// 执行管道命令（使用配置的超时时间）
    pub async fn execute_pipeline(
        &mut self,
        pipeline: &Pipeline,
    ) -> Result<Vec<Value>, CacheError> {
        self.connection
            .execute_pipeline_with_timeout(pipeline, self.config.command_timeout())
            .await
    }

    /// 检查连接健康状态
    pub async fn is_healthy(&mut self) -> bool {
        self.connection.ping().await.unwrap_or(false)
    }
}

impl std::ops::Deref for ConnectionWrapper {
    type Target = UnifiedRedisConnection;

    fn deref(&self) -> &Self::Target {
        &self.connection
    }
}

impl std::ops::DerefMut for ConnectionWrapper {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.connection
    }
}

#[cfg(test)]
mod tests {
    use super::{command_operation, Cmd};

    /// Only the command name contributes to the metrics label.
    #[test]
    fn should_label_commands_without_their_arguments() {
        let mut cmd = Cmd::new();
        cmd.arg("GET").arg("fixture-key");
        assert_eq!(command_operation(&cmd), "get");
        assert_eq!(command_operation(&Cmd::new()), "unknown");
    }
}
