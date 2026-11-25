//! 缓存错误类型定义
//!
//! 统一的错误类型，整合 redis-rs 错误、配置错误等

use thiserror::Error;

/// 缓存操作结果
pub type CacheResult<T> = Result<T, CacheError>;

/// 缓存错误类型
#[derive(Error, Debug)]
pub enum CacheError {
    /// Redis 连接错误
    #[error("Redis connection error: {0}")]
    Connection(String),

    /// Redis 命令执行错误
    #[error("Redis command error: {0}")]
    Command(String),

    /// 配置错误
    #[error("Configuration error: {0}")]
    Configuration(String),

    /// 序列化错误
    #[error("Serialization error: {0}")]
    Serialization(String),

    /// 反序列化错误
    #[error("Deserialization error: {0}")]
    Deserialization(String),

    /// 连接池错误
    #[error("Connection pool error: {0}")]
    Pool(String),

    /// 超时错误
    #[error("Timeout error: {0}")]
    Timeout(String),

    /// 重试耗尽
    #[error("Retry exhausted after {attempts} attempts: {last_error}")]
    RetryExhausted { attempts: u32, last_error: String },

    /// 集群错误
    #[error("Cluster error: {0}")]
    Cluster(String),

    /// 哨兵错误
    #[error("Sentinel error: {0}")]
    Sentinel(String),

    /// 键不存在
    #[error("Key not found: {0}")]
    KeyNotFound(String),

    /// 类型错误
    #[error("Type error: expected {expected}, got {actual}")]
    TypeError { expected: String, actual: String },

    /// 锁获取失败
    #[error("Failed to acquire lock: {0}")]
    LockFailed(String),

    /// 缓存未启用
    #[error("Cache is not enabled")]
    NotEnabled,

    /// 其他错误
    #[error("Cache error: {0}")]
    Other(String),
}

impl CacheError {
    /// 检查是否为可重试的错误
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            CacheError::Connection(_)
                | CacheError::Timeout(_)
                | CacheError::Cluster(_)
                | CacheError::Sentinel(_)
        )
    }

    /// 检查是否为连接相关错误
    pub fn is_connection_error(&self) -> bool {
        matches!(
            self,
            CacheError::Connection(_) | CacheError::Pool(_) | CacheError::Timeout(_)
        )
    }

    /// 检查是否为配置错误
    pub fn is_configuration_error(&self) -> bool {
        matches!(self, CacheError::Configuration(_))
    }

    /// 获取错误码（用于监控）
    pub fn error_code(&self) -> &'static str {
        match self {
            CacheError::Connection(_) => "connection_error",
            CacheError::Command(_) => "command_error",
            CacheError::Configuration(_) => "config_error",
            CacheError::Serialization(_) => "serialization_error",
            CacheError::Deserialization(_) => "deserialization_error",
            CacheError::Pool(_) => "pool_error",
            CacheError::Timeout(_) => "timeout_error",
            CacheError::RetryExhausted { .. } => "retry_exhausted",
            CacheError::Cluster(_) => "cluster_error",
            CacheError::Sentinel(_) => "sentinel_error",
            CacheError::KeyNotFound(_) => "key_not_found",
            CacheError::TypeError { .. } => "type_error",
            CacheError::LockFailed(_) => "lock_failed",
            CacheError::NotEnabled => "not_enabled",
            CacheError::Other(_) => "other_error",
        }
    }
}

/// 从 redis::RedisError 转换
impl From<redis::RedisError> for CacheError {
    fn from(err: redis::RedisError) -> Self {
        use redis::{ErrorKind, ServerErrorKind};

        match err.kind() {
            ErrorKind::Io => CacheError::Connection(err.to_string()),
            ErrorKind::Server(ServerErrorKind::BusyLoading) => {
                CacheError::Connection(err.to_string())
            }
            ErrorKind::Server(ServerErrorKind::ClusterDown)
            | ErrorKind::ClusterConnectionNotFound => CacheError::Cluster(err.to_string()),
            ErrorKind::Server(ServerErrorKind::MasterDown) => CacheError::Sentinel(err.to_string()),
            ErrorKind::UnexpectedReturnType => CacheError::TypeError {
                expected: "expected type".to_string(),
                actual: err.to_string(),
            },
            ErrorKind::Server(ServerErrorKind::ResponseError)
                if err.to_string().contains("WRONGTYPE") =>
            {
                CacheError::TypeError {
                    expected: "expected type".to_string(),
                    actual: err.to_string(),
                }
            }
            _ => CacheError::Command(err.to_string()),
        }
    }
}

/// 从 serde_json::Error 转换
impl From<serde_json::Error> for CacheError {
    fn from(err: serde_json::Error) -> Self {
        if err.is_data() || err.is_eof() || err.is_syntax() {
            CacheError::Deserialization(err.to_string())
        } else {
            CacheError::Serialization(err.to_string())
        }
    }
}

/// 从 std::io::Error 转换
impl From<std::io::Error> for CacheError {
    fn from(err: std::io::Error) -> Self {
        CacheError::Connection(err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_error_retryable() {
        assert!(CacheError::Connection("test".to_string()).is_retryable());
        assert!(CacheError::Timeout("test".to_string()).is_retryable());
        assert!(!CacheError::Configuration("test".to_string()).is_retryable());
        assert!(!CacheError::KeyNotFound("test".to_string()).is_retryable());
    }

    #[test]
    fn test_error_codes() {
        assert_eq!(
            CacheError::Connection("".to_string()).error_code(),
            "connection_error"
        );
        assert_eq!(
            CacheError::Command("".to_string()).error_code(),
            "command_error"
        );
        assert_eq!(
            CacheError::KeyNotFound("".to_string()).error_code(),
            "key_not_found"
        );
    }
}
