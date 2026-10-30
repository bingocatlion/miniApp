//! 消息队列错误类型模块
//!
//! 提供统一的错误类型，支持跨后端错误映射。

use std::error::Error;
use std::fmt;

/// 消息队列结果类型别名
pub type MqResult<T> = Result<T, MqError>;

/// 错误类型分类
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// 连接错误
    Connection,
    /// 发送错误
    Send,
    /// 接收错误
    Receive,
    /// 订阅错误
    Subscribe,
    /// 主题错误
    Topic,
    /// 配置错误
    Configuration,
    /// 认证错误
    Authentication,
    /// 授权错误
    Authorization,
    /// 超时错误
    Timeout,
    /// 序列化错误
    Serialization,
    /// 反序列化错误
    Deserialization,
    /// 事务错误
    Transaction,
    /// 资源耗尽
    ResourceExhausted,
    /// 后端不可用
    BackendUnavailable,
    /// 未知错误
    Unknown,
}

impl ErrorKind {
    /// 获取错误类型名称
    pub fn name(&self) -> &'static str {
        match self {
            ErrorKind::Connection => "connection",
            ErrorKind::Send => "send",
            ErrorKind::Receive => "receive",
            ErrorKind::Subscribe => "subscribe",
            ErrorKind::Topic => "topic",
            ErrorKind::Configuration => "configuration",
            ErrorKind::Authentication => "authentication",
            ErrorKind::Authorization => "authorization",
            ErrorKind::Timeout => "timeout",
            ErrorKind::Serialization => "serialization",
            ErrorKind::Deserialization => "deserialization",
            ErrorKind::Transaction => "transaction",
            ErrorKind::ResourceExhausted => "resource_exhausted",
            ErrorKind::BackendUnavailable => "backend_unavailable",
            ErrorKind::Unknown => "unknown",
        }
    }

    /// 是否可重试
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            ErrorKind::Connection
                | ErrorKind::Timeout
                | ErrorKind::Send
                | ErrorKind::ResourceExhausted
        )
    }
}

/// 消息队列统一错误类型
#[derive(Debug)]
pub struct MqError {
    /// 错误类型
    kind: ErrorKind,
    /// 错误消息
    message: String,
    /// 原始错误
    source: Option<Box<dyn Error + Send + Sync>>,
    /// 后端类型
    backend: Option<String>,
    /// 主题名称
    topic: Option<String>,
    /// 是否可重试
    retryable: bool,
}

impl MqError {
    /// 创建新的错误
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        let retryable = kind.is_retryable();
        Self {
            kind,
            message: message.into(),
            source: None,
            backend: None,
            topic: None,
            retryable,
        }
    }

    /// 附加原始错误
    pub fn with_source(mut self, source: impl Error + Send + Sync + 'static) -> Self {
        self.source = Some(Box::new(source));
        self
    }

    /// 附加后端信息
    pub fn with_backend(mut self, backend: impl Into<String>) -> Self {
        self.backend = Some(backend.into());
        self
    }

    /// 附加主题信息
    pub fn with_topic(mut self, topic: impl Into<String>) -> Self {
        self.topic = Some(topic.into());
        self
    }

    /// 设置是否可重试
    pub fn with_retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    /// 获取错误类型
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// 获取错误消息
    pub fn message(&self) -> &str {
        &self.message
    }

    /// 获取后端类型
    pub fn backend(&self) -> Option<&str> {
        self.backend.as_deref()
    }

    /// 获取主题名称
    pub fn topic(&self) -> Option<&str> {
        self.topic.as_deref()
    }

    /// 是否可重试
    pub fn is_retryable(&self) -> bool {
        self.retryable
    }

    // ==================== 便捷构造函数 ====================

    /// 连接错误
    pub fn connection(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Connection, message)
    }

    /// 发送错误
    pub fn send(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Send, message)
    }

    /// 接收错误
    pub fn receive(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Receive, message)
    }

    /// 订阅错误
    pub fn subscribe(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Subscribe, message)
    }

    /// 主题错误
    pub fn topic_error(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Topic, message)
    }

    /// 配置错误
    pub fn configuration(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Configuration, message)
    }

    /// 认证错误
    pub fn authentication(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Authentication, message)
    }

    /// 授权错误
    pub fn authorization(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Authorization, message)
    }

    /// 超时错误
    pub fn timeout(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Timeout, message)
    }

    /// 序列化错误
    pub fn serialization(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Serialization, message)
    }

    /// 反序列化错误
    pub fn deserialization(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Deserialization, message)
    }

    /// 事务错误
    pub fn transaction(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Transaction, message)
    }

    /// 资源耗尽
    pub fn resource_exhausted(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::ResourceExhausted, message)
    }

    /// 后端不可用
    pub fn backend_not_available(backend: &str, message: impl Into<String>) -> Self {
        Self::new(ErrorKind::BackendUnavailable, message)
            .with_backend(backend)
            .with_retryable(false)
    }

    /// 未知错误
    pub fn unknown(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Unknown, message)
    }
}

impl fmt::Display for MqError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.kind.name(), self.message)?;

        if let Some(backend) = &self.backend {
            write!(f, " (backend: {})", backend)?;
        }

        if let Some(topic) = &self.topic {
            write!(f, " (topic: {})", topic)?;
        }

        if let Some(source) = &self.source {
            write!(f, ": {}", source)?;
        }

        Ok(())
    }
}

impl Error for MqError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.source
            .as_ref()
            .map(|e| e.as_ref() as &(dyn Error + 'static))
    }
}

// ==================== 错误转换 ====================

impl From<std::io::Error> for MqError {
    fn from(err: std::io::Error) -> Self {
        MqError::connection(err.to_string()).with_source(err)
    }
}

impl From<serde_json::Error> for MqError {
    fn from(err: serde_json::Error) -> Self {
        if err.is_data() || err.is_syntax() {
            MqError::deserialization(err.to_string()).with_source(err)
        } else {
            MqError::serialization(err.to_string()).with_source(err)
        }
    }
}

impl From<bincode::Error> for MqError {
    fn from(err: bincode::Error) -> Self {
        MqError::serialization(err.to_string())
    }
}

impl From<tokio::time::error::Elapsed> for MqError {
    fn from(err: tokio::time::error::Elapsed) -> Self {
        MqError::timeout(err.to_string()).with_source(err)
    }
}

// ==================== 错误扩展 trait ====================

/// 错误扩展 trait，用于添加上下文信息
pub trait MqErrorExt<T> {
    /// 附加后端信息
    fn with_backend(self, backend: impl Into<String>) -> MqResult<T>;

    /// 附加主题信息
    fn with_topic(self, topic: impl Into<String>) -> MqResult<T>;

    /// 附加上下文信息
    fn context(self, message: impl Into<String>) -> MqResult<T>;
}

impl<T> MqErrorExt<T> for MqResult<T> {
    fn with_backend(self, backend: impl Into<String>) -> MqResult<T> {
        self.map_err(|e| e.with_backend(backend))
    }

    fn with_topic(self, topic: impl Into<String>) -> MqResult<T> {
        self.map_err(|e| e.with_topic(topic))
    }

    fn context(self, message: impl Into<String>) -> MqResult<T> {
        self.map_err(|mut e| {
            e.message = format!("{}: {}", message.into(), e.message);
            e
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_error_creation() {
        let err = MqError::connection("Failed to connect");
        assert_eq!(err.kind(), ErrorKind::Connection);
        assert!(err.is_retryable());
        assert!(err.message().contains("Failed to connect"));
    }

    #[test]
    fn test_error_with_context() {
        let err = MqError::send("Message too large")
            .with_backend("fluvio")
            .with_topic("test-topic");

        assert_eq!(err.backend(), Some("fluvio"));
        assert_eq!(err.topic(), Some("test-topic"));
    }

    #[test]
    fn test_error_display() {
        let err = MqError::timeout("Connection timed out").with_backend("iggy");

        let display = err.to_string();
        assert!(display.contains("timeout"));
        assert!(display.contains("Connection timed out"));
        assert!(display.contains("iggy"));
    }

    #[test]
    fn test_error_retryable() {
        assert!(MqError::connection("err").is_retryable());
        assert!(MqError::timeout("err").is_retryable());
        assert!(!MqError::authentication("err").is_retryable());
        assert!(!MqError::configuration("err").is_retryable());
    }
}
