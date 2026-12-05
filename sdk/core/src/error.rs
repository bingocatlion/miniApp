//! Error types for the Owl SDK
//!
//! This module defines the error types used throughout the SDK.

use thiserror::Error;

/// Result type alias for SDK operations
pub type SdkResult<T> = Result<T, SdkError>;

/// Main error type for the Owl SDK
#[derive(Error, Debug, Clone)]
pub enum SdkError {
    /// Network-related errors
    #[error("Network error: {0}")]
    NetworkError(String),

    /// Authentication-related errors
    #[error("Authentication error: {0}")]
    AuthenticationError(String),

    /// File operation errors
    #[error("File operation error: {0}")]
    FileOperationError(String),

    /// Invalid input provided
    #[error("Invalid input: {0}")]
    InvalidInput(String),

    /// Validation error (legacy compatibility)
    #[error("Validation error: {0}")]
    Validation(String),

    /// Operation was cancelled
    #[error("Operation cancelled")]
    OperationCancelled,

    /// Storage-related errors
    #[error("Storage error: {0}")]
    StorageError(String),

    /// SDK not initialized
    #[error("SDK not initialized")]
    NotInitialized,

    /// A live platform SDK already holds the requested storage root.
    #[error("SDK already initialized with different configuration")]
    AlreadyInitialized,

    /// Configuration error
    #[error("Configuration error: {0}")]
    ConfigurationError(String),

    /// Serialization/deserialization error
    #[error("Serialization error: {0}")]
    SerializationError(String),

    /// Parse error (legacy compatibility)
    #[error("Parse error: {0}")]
    Parse(String),

    /// API error with status code (legacy compatibility)
    #[error("API error: {code} - {message}")]
    Api { code: i32, message: String },

    /// Structured error returned by a platform HTTP endpoint.
    #[error(transparent)]
    Platform(#[from] Box<crate::PlatformError>),

    /// Timeout error
    #[error("Operation timed out")]
    Timeout,

    /// Permission denied
    #[error("Permission denied: {0}")]
    PermissionDenied(String),

    /// Resource not found
    #[error("Resource not found: {0}")]
    NotFound(String),

    /// Resource already exists
    #[error("Resource already exists: {0}")]
    AlreadyExists(String),

    /// Internal error
    #[error("Internal error: {0}")]
    Internal(String),

    /// Unknown error
    #[error("Unknown error: {0}")]
    Unknown(String),

    /// Transport failure reported by the IM protocol.
    #[error("Network error: {0}")]
    Network(String),

    /// Authentication failure reported by the IM protocol.
    #[error("Authentication error: {0}")]
    Auth(String),

    /// 序列化/反序列化错误
    #[error("Serialization error: {0}")]
    Serialization(String),

    /// 配置错误
    #[error("Configuration error: {0}")]
    Config(String),

    /// 加密/解密错误
    #[error("Crypto error: {0}")]
    Crypto(String),

    /// IO 错误
    #[error("IO error: {0}")]
    Io(String),

    /// 连接错误
    #[error("Connection error: {0}")]
    ConnectionError(String),

    /// 未连接错误
    #[error("Not connected: {0}")]
    NotConnected(String),

    /// 消息错误
    #[error("Message error: {0}")]
    MessageError(String),

    /// 内部错误
    #[error("Internal error: {0}")]
    InternalError(String),

    /// 数据库操作错误（Updates 存储层）
    #[error("Database error: {0}")]
    DatabaseError(String),

    /// RPC 调用超时
    #[error("RPC timeout")]
    RpcTimeout,

    /// 数据库迁移错误
    #[error("Migration v{version} failed: {message}")]
    MigrationError { version: i32, message: String },

    /// 跨租户通信被拒绝（403）
    #[error("Tenant isolation violation")]
    TenantIsolationViolation,

    /// 增值功能未开通（403）
    #[error("Feature not available: {0}")]
    FeatureNotAvailable(String),

    /// 配额超限（429）
    #[error("Quota exceeded: resource={resource}, limit={limit}, current={current}")]
    QuotaExceeded {
        resource: String,
        limit: u64,
        current: u64,
    },
}

impl SdkError {
    /// Create a network error
    pub fn network(msg: impl Into<String>) -> Self {
        let error = Self::NetworkError(msg.into());
        tracing::error!(category = "network", error = %error, "Network error occurred");
        error
    }

    /// Create an authentication error
    pub fn auth(msg: impl Into<String>) -> Self {
        let error = Self::AuthenticationError(msg.into());
        tracing::error!(category = "auth", error = %error, "Authentication error occurred");
        error
    }

    /// Create a file operation error
    pub fn file_operation(msg: impl Into<String>) -> Self {
        let error = Self::FileOperationError(msg.into());
        tracing::error!(category = "file", error = %error, "File operation error occurred");
        error
    }

    /// Create an invalid input error
    pub fn invalid_input(msg: impl Into<String>) -> Self {
        let error = Self::InvalidInput(msg.into());
        tracing::warn!(category = "input", error = %error, "Invalid input provided");
        error
    }

    /// Create a validation error (legacy compatibility)
    pub fn validation(msg: impl Into<String>) -> Self {
        let error = Self::Validation(msg.into());
        tracing::warn!(category = "validation", error = %error, "Validation error occurred");
        error
    }

    /// Create a storage error
    pub fn storage(msg: impl Into<String>) -> Self {
        let error = Self::StorageError(msg.into());
        tracing::error!(category = "storage", error = %error, "Storage error occurred");
        error
    }

    /// Create a configuration error
    pub fn config(msg: impl Into<String>) -> Self {
        let error = Self::ConfigurationError(msg.into());
        tracing::error!(category = "config", error = %error, "Configuration error occurred");
        error
    }

    /// Create a serialization error
    pub fn serialization(msg: impl Into<String>) -> Self {
        let error = Self::SerializationError(msg.into());
        tracing::error!(category = "serialization", error = %error, "Serialization error occurred");
        error
    }

    /// Create an API error (legacy compatibility)
    pub fn api(code: i32, message: String) -> Self {
        let error = Self::Api { code, message };
        tracing::error!(category = "api", error = %error, "API error occurred");
        error
    }

    /// Create a permission denied error
    pub fn permission_denied(msg: impl Into<String>) -> Self {
        let error = Self::PermissionDenied(msg.into());
        tracing::warn!(category = "permission", error = %error, "Permission denied");
        error
    }

    /// Create a not found error
    pub fn not_found(msg: impl Into<String>) -> Self {
        let error = Self::NotFound(msg.into());
        tracing::warn!(category = "not_found", error = %error, "Resource not found");
        error
    }

    /// Create an already exists error
    pub fn already_exists(msg: impl Into<String>) -> Self {
        let error = Self::AlreadyExists(msg.into());
        tracing::warn!(category = "already_exists", error = %error, "Resource already exists");
        error
    }

    /// Create an internal error
    pub fn internal(msg: impl Into<String>) -> Self {
        let error = Self::Internal(msg.into());
        tracing::error!(category = "internal", error = %error, "Internal error occurred");
        error
    }

    /// Create an unknown error
    pub fn unknown(msg: impl Into<String>) -> Self {
        let error = Self::Unknown(msg.into());
        tracing::error!(category = "unknown", error = %error, "Unknown error occurred");
        error
    }

    /// Check if this is a retryable error
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Internal(_)
            | Self::InternalError(_)
            | Self::Crypto(_)
            | Self::MessageError(_) => true,
            Self::Platform(error) => error.retryable,
            error => error.local_error().is_some_and(|info| info.retryable),
        }
    }

    /// Resolves a known SDK-local failure to its canonical code and display metadata.
    /// The `error_code` method also serves legacy callers with earlier numeric assignments.
    pub fn local_error(&self) -> Option<&'static crate::LocalErrorInfo> {
        let code = match self {
            Self::NetworkError(_)
            | Self::Network(_)
            | Self::ConnectionError(_)
            | Self::NotConnected(_) => 9001,
            Self::Timeout | Self::RpcTimeout => 9002,
            Self::OperationCancelled => 9003,
            Self::NotInitialized => 9010,
            Self::StorageError(_) | Self::DatabaseError(_) | Self::MigrationError { .. } => 9020,
            Self::AlreadyInitialized => 9021,
            Self::Api { code, .. } => *code,
            _ => return None,
        };
        crate::LocalErrorInfo::for_code(code)
    }

    /// Returns the platform error record when the HTTP endpoint supplied one.
    pub fn as_platform_error(&self) -> Option<&crate::PlatformError> {
        match self {
            Self::Platform(error) => Some(error),
            _ => None,
        }
    }

    /// Preserves the host-facing classification of errors originating in the IM protocol.
    #[cfg(feature = "im")]
    pub(crate) fn into_host_error(self) -> Self {
        match self {
            Self::Network(message)
            | Self::ConnectionError(message)
            | Self::NotConnected(message) => Self::NetworkError(message),
            Self::Auth(message) => Self::AuthenticationError(message),
            Self::Serialization(message) => Self::SerializationError(message),
            Self::Config(message) => Self::ConfigurationError(message),
            Self::Crypto(message) | Self::MessageError(message) | Self::InternalError(message) => {
                Self::Internal(message)
            }
            Self::Io(message) => Self::FileOperationError(message),
            Self::DatabaseError(message) => Self::StorageError(message),
            Self::RpcTimeout => Self::Timeout,
            Self::MigrationError { version, message } => {
                Self::StorageError(format!("Migration v{version} failed: {message}"))
            }
            Self::QuotaExceeded { .. } => Self::Unknown(self.to_string()),
            Self::TenantIsolationViolation => {
                Self::AuthenticationError("Tenant isolation violation".into())
            }
            Self::FeatureNotAvailable(message) => Self::PermissionDenied(message),
            other => other,
        }
    }

    /// Returns codes carried by API rejections, excluding local transport errors.
    pub(crate) fn api_code(&self) -> Option<i32> {
        match self {
            Self::Api { code, .. } => Some(*code),
            Self::Platform(error) => Some(error.code),
            _ => None,
        }
    }

    /// Returns a stable numeric error code (legacy compatibility)
    pub fn error_code(&self) -> i32 {
        match self {
            SdkError::NetworkError(_) => 1000,
            SdkError::AuthenticationError(_) => 2000,
            SdkError::FileOperationError(_) => 3000,
            SdkError::InvalidInput(_) => 4000,
            SdkError::Validation(_) => 4001,
            SdkError::OperationCancelled => 5000,
            SdkError::StorageError(_) => 6000,
            SdkError::NotInitialized => 7000,
            SdkError::AlreadyInitialized => 9021,
            SdkError::ConfigurationError(_) => 8000,
            SdkError::SerializationError(_) => 9000,
            SdkError::Parse(_) => 9001,
            SdkError::Timeout => 10000,
            SdkError::PermissionDenied(_) => 11000,
            SdkError::NotFound(_) => 12000,
            SdkError::AlreadyExists(_) => 13000,
            SdkError::Internal(_) => 14000,
            SdkError::Unknown(_) => 9999,
            SdkError::Api { code, .. } => *code,
            SdkError::Platform(error) => error.code,
            SdkError::Network(_) => 1000,
            SdkError::Auth(_) => 2000,
            SdkError::Serialization(_) => 3000,
            SdkError::Config(_) => 4000,
            SdkError::Crypto(_) => 6000,
            SdkError::Io(_) => 7000,
            SdkError::ConnectionError(_) => 8100,
            SdkError::NotConnected(_) => 8200,
            SdkError::MessageError(_) => 8300,
            SdkError::InternalError(_) => 8500,
            SdkError::DatabaseError(_) => 9000,
            SdkError::RpcTimeout => 9100,
            SdkError::MigrationError { .. } => 9200,
            SdkError::TenantIsolationViolation => 4030,
            SdkError::FeatureNotAvailable(_) => 4031,
            SdkError::QuotaExceeded { .. } => 4290,
        }
    }

    /// Returns the numeric diagnostic used by the legacy IM error response.
    pub fn legacy_im_error_code(&self) -> i32 {
        match self {
            Self::Validation(_) => 5000,
            Self::Parse(_) => 8000,
            Self::SerializationError(_) => 8400,
            Self::StorageError(_) => 9050,
            _ => self.error_code(),
        }
    }

    /// Get the error category for logging/metrics
    pub fn category(&self) -> &'static str {
        match self {
            SdkError::NetworkError(_)
            | SdkError::Network(_)
            | SdkError::ConnectionError(_)
            | SdkError::NotConnected(_) => "network",
            SdkError::AuthenticationError(_)
            | SdkError::Auth(_)
            | SdkError::TenantIsolationViolation => "auth",
            SdkError::FileOperationError(_) | SdkError::Io(_) => "file",
            SdkError::InvalidInput(_) => "input",
            SdkError::Validation(_) => "validation",
            SdkError::OperationCancelled => "cancelled",
            SdkError::StorageError(_)
            | SdkError::DatabaseError(_)
            | SdkError::MigrationError { .. } => "storage",
            SdkError::NotInitialized | SdkError::AlreadyInitialized => "initialization",
            SdkError::ConfigurationError(_) | SdkError::Config(_) => "config",
            SdkError::SerializationError(_) | SdkError::Serialization(_) => "serialization",
            SdkError::Parse(_) => "parse",
            SdkError::Api { .. } | SdkError::Platform(_) => "api",
            SdkError::Timeout | SdkError::RpcTimeout => "timeout",
            SdkError::PermissionDenied(_) | SdkError::FeatureNotAvailable(_) => "permission",
            SdkError::NotFound(_) => "not_found",
            SdkError::AlreadyExists(_) => "already_exists",
            SdkError::Internal(_)
            | SdkError::InternalError(_)
            | SdkError::Crypto(_)
            | SdkError::MessageError(_) => "internal",
            SdkError::Unknown(_) | SdkError::QuotaExceeded { .. } => "unknown",
        }
    }

    /// Convert to a user-friendly error message
    pub fn user_message(&self) -> String {
        match self {
            SdkError::NetworkError(_)
            | SdkError::Network(_)
            | SdkError::ConnectionError(_)
            | SdkError::NotConnected(_) => {
                "Network connection failed. Please check your internet connection.".to_string()
            }
            SdkError::AuthenticationError(_)
            | SdkError::Auth(_)
            | SdkError::TenantIsolationViolation => {
                "Authentication failed. Please check your credentials.".to_string()
            }
            SdkError::FileOperationError(_) | SdkError::Io(_) => {
                "File operation failed. Please try again.".to_string()
            }
            SdkError::InvalidInput(_) => {
                "Invalid input provided. Please check your data.".to_string()
            }
            SdkError::Validation(_) => "Validation failed. Please check your data.".to_string(),
            SdkError::OperationCancelled => "Operation was cancelled.".to_string(),
            SdkError::StorageError(_)
            | SdkError::DatabaseError(_)
            | SdkError::MigrationError { .. } => {
                "Storage operation failed. Please try again.".to_string()
            }
            SdkError::NotInitialized => {
                "SDK not initialized. Please initialize the SDK first.".to_string()
            }
            SdkError::AlreadyInitialized => self.to_string(),
            SdkError::ConfigurationError(_) | SdkError::Config(_) => {
                "Configuration error. Please check your settings.".to_string()
            }
            SdkError::SerializationError(_) | SdkError::Serialization(_) => {
                "Data processing error. Please try again.".to_string()
            }
            SdkError::Parse(_) => "Response parsing failed. Please try again.".to_string(),
            SdkError::Api { message, .. } => message.clone(),
            SdkError::Platform(error) => error.message.clone(),
            SdkError::Timeout | SdkError::RpcTimeout => {
                "Operation timed out. Please try again.".to_string()
            }
            SdkError::PermissionDenied(_) | SdkError::FeatureNotAvailable(_) => {
                "Permission denied. Please check your access rights.".to_string()
            }
            SdkError::NotFound(_) => "Resource not found.".to_string(),
            SdkError::AlreadyExists(_) => "Resource already exists.".to_string(),
            SdkError::Internal(_)
            | SdkError::InternalError(_)
            | SdkError::Crypto(_)
            | SdkError::MessageError(_) => {
                "Internal error occurred. Please contact support.".to_string()
            }
            SdkError::Unknown(_) | SdkError::QuotaExceeded { .. } => {
                "An unexpected error occurred. Please try again.".to_string()
            }
        }
    }

    /// Returns the established error type string used by the legacy WASM API.
    pub fn error_type(&self) -> &'static str {
        match self {
            Self::NetworkError(_)
            | Self::Network(_)
            | Self::ConnectionError(_)
            | Self::NotConnected(_)
            | Self::RpcTimeout
            | Self::Timeout => "NetworkError",
            Self::AuthenticationError(_)
            | Self::Auth(_)
            | Self::TenantIsolationViolation
            | Self::FeatureNotAvailable(_)
            | Self::PermissionDenied(_) => "AuthenticationError",
            Self::FileOperationError(_) | Self::Io(_) => "FileOperationError",
            Self::InvalidInput(_)
            | Self::Config(_)
            | Self::ConfigurationError(_)
            | Self::Validation(_)
            | Self::Parse(_)
            | Self::Serialization(_)
            | Self::SerializationError(_) => "InvalidInput",
            Self::OperationCancelled => "OperationCancelled",
            Self::DatabaseError(_) | Self::MigrationError { .. } => "DatabaseError",
            Self::StorageError(_) => "StorageError",
            _ => "Unknown",
        }
    }

    /// Returns the display message used by the legacy SDK response.
    pub fn error_message(&self) -> String {
        self.to_string()
    }

    /// Creates an error for an operation cancelled by the caller or the system.
    pub fn operation_cancelled() -> Self {
        Self::OperationCancelled
    }
}

// Implement the ErrorHandling trait
impl crate::traits::ErrorHandling for SdkError {
    fn is_retryable(&self) -> bool {
        self.is_retryable()
    }

    fn category(&self) -> &'static str {
        self.category()
    }

    fn user_message(&self) -> String {
        self.user_message()
    }
}

// Implement conversions from common error types
impl From<reqwest::Error> for SdkError {
    fn from(err: reqwest::Error) -> Self {
        if err.is_timeout() {
            return SdkError::Timeout;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if err.is_connect() {
                return SdkError::NetworkError(format!("Connection error: {}", err));
            }
        }
        SdkError::NetworkError(err.to_string())
    }
}

impl From<serde_json::Error> for SdkError {
    fn from(err: serde_json::Error) -> Self {
        SdkError::SerializationError(err.to_string())
    }
}

impl From<url::ParseError> for SdkError {
    fn from(err: url::ParseError) -> Self {
        SdkError::InvalidInput(format!("Invalid URL: {}", err))
    }
}

impl From<std::io::Error> for SdkError {
    fn from(err: std::io::Error) -> Self {
        match err.kind() {
            std::io::ErrorKind::NotFound => SdkError::NotFound(err.to_string()),
            std::io::ErrorKind::PermissionDenied => SdkError::PermissionDenied(err.to_string()),
            std::io::ErrorKind::TimedOut => SdkError::Timeout,
            _ => SdkError::Internal(err.to_string()),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl From<rusqlite::Error> for SdkError {
    fn from(err: rusqlite::Error) -> Self {
        SdkError::StorageError(err.to_string())
    }
}

impl From<String> for SdkError {
    fn from(s: String) -> Self {
        SdkError::Unknown(s)
    }
}

impl From<&str> for SdkError {
    fn from(s: &str) -> Self {
        SdkError::Unknown(s.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_error_creation() {
        let err = SdkError::network("Connection failed");
        assert!(matches!(err, SdkError::NetworkError(_)));
        assert_eq!(err.category(), "network");
        assert!(err.is_retryable());
    }

    #[test]
    fn test_error_categories() {
        assert_eq!(
            SdkError::NetworkError("test".to_string()).category(),
            "network"
        );
        assert_eq!(
            SdkError::AuthenticationError("test".to_string()).category(),
            "auth"
        );
        assert_eq!(
            SdkError::FileOperationError("test".to_string()).category(),
            "file"
        );
        assert_eq!(
            SdkError::InvalidInput("test".to_string()).category(),
            "input"
        );
    }

    #[test]
    fn test_retryable_errors() {
        assert!(SdkError::NetworkError("test".to_string()).is_retryable());
        assert!(SdkError::Timeout.is_retryable());
        assert!(SdkError::Internal("test".to_string()).is_retryable());
        assert!(!SdkError::AuthenticationError("test".to_string()).is_retryable());
        assert!(!SdkError::InvalidInput("test".to_string()).is_retryable());
    }
}
