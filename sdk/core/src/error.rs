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
            Self::Internal(_) => true,
            Self::Platform(error) => error.retryable,
            error => error.local_error().is_some_and(|info| info.retryable),
        }
    }

    /// Resolves a known SDK-local failure to its canonical code and display metadata.
    /// The `error_code` method also serves legacy callers with earlier numeric assignments.
    pub fn local_error(&self) -> Option<&'static crate::LocalErrorInfo> {
        let code = match self {
            Self::NetworkError(_) => 9001,
            Self::Timeout => 9002,
            Self::OperationCancelled => 9003,
            Self::NotInitialized => 9010,
            Self::StorageError(_) => 9020,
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
        }
    }

    /// Get the error category for logging/metrics
    pub fn category(&self) -> &'static str {
        match self {
            SdkError::NetworkError(_) => "network",
            SdkError::AuthenticationError(_) => "auth",
            SdkError::FileOperationError(_) => "file",
            SdkError::InvalidInput(_) => "input",
            SdkError::Validation(_) => "validation",
            SdkError::OperationCancelled => "cancelled",
            SdkError::StorageError(_) => "storage",
            SdkError::NotInitialized | SdkError::AlreadyInitialized => "initialization",
            SdkError::ConfigurationError(_) => "config",
            SdkError::SerializationError(_) => "serialization",
            SdkError::Parse(_) => "parse",
            SdkError::Api { .. } | SdkError::Platform(_) => "api",
            SdkError::Timeout => "timeout",
            SdkError::PermissionDenied(_) => "permission",
            SdkError::NotFound(_) => "not_found",
            SdkError::AlreadyExists(_) => "already_exists",
            SdkError::Internal(_) => "internal",
            SdkError::Unknown(_) => "unknown",
        }
    }

    /// Convert to a user-friendly error message
    pub fn user_message(&self) -> String {
        match self {
            SdkError::NetworkError(_) => {
                "Network connection failed. Please check your internet connection.".to_string()
            }
            SdkError::AuthenticationError(_) => {
                "Authentication failed. Please check your credentials.".to_string()
            }
            SdkError::FileOperationError(_) => {
                "File operation failed. Please try again.".to_string()
            }
            SdkError::InvalidInput(_) => {
                "Invalid input provided. Please check your data.".to_string()
            }
            SdkError::Validation(_) => "Validation failed. Please check your data.".to_string(),
            SdkError::OperationCancelled => "Operation was cancelled.".to_string(),
            SdkError::StorageError(_) => "Storage operation failed. Please try again.".to_string(),
            SdkError::NotInitialized => {
                "SDK not initialized. Please initialize the SDK first.".to_string()
            }
            SdkError::AlreadyInitialized => self.to_string(),
            SdkError::ConfigurationError(_) => {
                "Configuration error. Please check your settings.".to_string()
            }
            SdkError::SerializationError(_) => {
                "Data processing error. Please try again.".to_string()
            }
            SdkError::Parse(_) => "Response parsing failed. Please try again.".to_string(),
            SdkError::Api { message, .. } => message.clone(),
            SdkError::Platform(error) => error.message.clone(),
            SdkError::Timeout => "Operation timed out. Please try again.".to_string(),
            SdkError::PermissionDenied(_) => {
                "Permission denied. Please check your access rights.".to_string()
            }
            SdkError::NotFound(_) => "Resource not found.".to_string(),
            SdkError::AlreadyExists(_) => "Resource already exists.".to_string(),
            SdkError::Internal(_) => "Internal error occurred. Please contact support.".to_string(),
            SdkError::Unknown(_) => "An unexpected error occurred. Please try again.".to_string(),
        }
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

#[cfg(all(feature = "sqlite", not(target_arch = "wasm32")))]
impl From<rusqlite::Error> for SdkError {
    fn from(err: rusqlite::Error) -> Self {
        SdkError::StorageError(err.to_string())
    }
}

impl From<crate::errors::SdkError> for SdkError {
    fn from(err: crate::errors::SdkError) -> Self {
        match err {
            crate::errors::SdkError::Network(message)
            | crate::errors::SdkError::ConnectionError(message)
            | crate::errors::SdkError::NotConnected(message) => SdkError::NetworkError(message),
            crate::errors::SdkError::Auth(message) => SdkError::AuthenticationError(message),
            crate::errors::SdkError::Serialization(message)
            | crate::errors::SdkError::SerializationError(message) => {
                SdkError::SerializationError(message)
            }
            crate::errors::SdkError::Api { code, message } => SdkError::Api { code, message },
            crate::errors::SdkError::Platform(error) => SdkError::Platform(error),
            crate::errors::SdkError::Config(message) => SdkError::ConfigurationError(message),
            crate::errors::SdkError::Validation(message) => SdkError::Validation(message),
            crate::errors::SdkError::Crypto(message)
            | crate::errors::SdkError::MessageError(message)
            | crate::errors::SdkError::InternalError(message) => SdkError::Internal(message),
            crate::errors::SdkError::Io(message) => SdkError::FileOperationError(message),
            crate::errors::SdkError::Parse(message) => SdkError::Parse(message),
            crate::errors::SdkError::FileOperationError(message) => {
                SdkError::FileOperationError(message)
            }
            crate::errors::SdkError::InvalidInput(message) => SdkError::InvalidInput(message),
            crate::errors::SdkError::OperationCancelled => SdkError::OperationCancelled,
            crate::errors::SdkError::Unknown(message) => SdkError::Unknown(message),
            crate::errors::SdkError::DatabaseError(message) => SdkError::StorageError(message),
            crate::errors::SdkError::StorageError(message) => SdkError::StorageError(message),
            crate::errors::SdkError::RpcTimeout => SdkError::Timeout,
            crate::errors::SdkError::MigrationError { version, message } => {
                SdkError::StorageError(format!("Migration v{} failed: {}", version, message))
            }
            crate::errors::SdkError::QuotaExceeded {
                resource,
                limit,
                current,
            } => SdkError::Unknown(format!(
                "Quota exceeded: resource={}, limit={}, current={}",
                resource, limit, current
            )),
            crate::errors::SdkError::TenantIsolationViolation => {
                SdkError::AuthenticationError("Tenant isolation violation".to_string())
            }
            crate::errors::SdkError::FeatureNotAvailable(message) => {
                SdkError::PermissionDenied(message)
            }
        }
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
