//! Error types for the Owl SDK
//!
//! This module defines the error types used throughout the SDK.

use std::{fmt, ops::Deref};

use crate::SdkErrorRecord;

/// Result type alias for SDK operations
pub type SdkResult<T> = Result<T, SdkError>;

/// Structured failure returned by the platform and IM SDK.
#[derive(Clone)]
#[non_exhaustive]
pub struct SdkError {
    /// Legacy diagnostic, used by IM recovery and error adapters.
    #[doc(hidden)]
    pub diagnostic: SdkErrorKind,
    /// Canonical error fields shared by Rust, C ABI, WASM and UniFFI.
    #[doc(hidden)]
    pub record: Box<SdkErrorRecord>,
    debug_context: Option<&'static str>,
}

/// Legacy diagnostic carried by an SDK error where compatibility code needs it.
#[doc(hidden)]
#[derive(Debug, Clone)]
pub enum SdkErrorKind {
    /// Network-related errors
    NetworkError(String),

    /// Authentication-related errors
    AuthenticationError(String),

    /// File operation errors
    FileOperationError(String),

    /// Invalid input provided
    InvalidInput(String),

    /// Validation error (legacy compatibility)
    Validation(String),

    /// Operation was cancelled
    OperationCancelled,

    /// Storage-related errors
    StorageError(String),

    /// SDK not initialized
    NotInitialized,

    /// A live platform SDK already holds the requested storage root.
    AlreadyInitialized,

    /// Configuration error
    ConfigurationError(String),

    /// Serialization/deserialization error
    SerializationError(String),

    /// Parse error (legacy compatibility)
    Parse(String),

    /// API error with status code (legacy compatibility)
    Api { code: i32, message: String },

    /// Structured error returned by a platform HTTP endpoint.
    Platform,

    /// Timeout error
    Timeout,

    /// Permission denied
    PermissionDenied(String),

    /// Resource not found
    NotFound(String),

    /// Resource already exists
    AlreadyExists(String),

    /// Internal error
    Internal(String),

    /// Unknown error
    Unknown(String),

    /// Transport failure reported by the IM protocol.
    Network(String),

    /// Authentication failure reported by the IM protocol.
    Auth(String),

    /// 序列化/反序列化错误
    Serialization(String),

    /// 配置错误
    Config(String),

    /// 加密/解密错误
    Crypto(String),

    /// IO 错误
    Io(String),

    /// 连接错误
    ConnectionError(String),

    /// 未连接错误
    NotConnected(String),

    /// 消息错误
    MessageError(String),

    /// 内部错误
    InternalError(String),

    /// 数据库操作错误（Updates 存储层）
    DatabaseError(String),

    /// RPC 调用超时
    RpcTimeout,

    /// 数据库迁移错误
    MigrationError { version: i32, message: String },

    /// 跨租户通信被拒绝（403）
    TenantIsolationViolation,

    /// 增值功能未开通（403）
    FeatureNotAvailable(String),

    /// 配额超限（429）
    QuotaExceeded {
        resource: String,
        limit: u64,
        current: u64,
    },
}

impl fmt::Display for SdkErrorKind {
    /// Formats the legacy diagnostic for callers that use its established text.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NetworkError(message) => write!(formatter, "Network error: {message}"),
            Self::AuthenticationError(message) => {
                write!(formatter, "Authentication error: {message}")
            }
            Self::FileOperationError(message) => {
                write!(formatter, "File operation error: {message}")
            }
            Self::InvalidInput(message) => write!(formatter, "Invalid input: {message}"),
            Self::Validation(message) => write!(formatter, "Validation error: {message}"),
            Self::OperationCancelled => write!(formatter, "Operation cancelled"),
            Self::StorageError(message) => write!(formatter, "Storage error: {message}"),
            Self::NotInitialized => write!(formatter, "SDK not initialized"),
            Self::AlreadyInitialized => write!(
                formatter,
                "SDK already initialized with different configuration"
            ),
            Self::ConfigurationError(message) => {
                write!(formatter, "Configuration error: {message}")
            }
            Self::SerializationError(message) => {
                write!(formatter, "Serialization error: {message}")
            }
            Self::Parse(message) => write!(formatter, "Parse error: {message}"),
            Self::Api { code, message } => write!(formatter, "API error: {code} - {message}"),
            Self::Platform => write!(formatter, "Platform rejection"),
            Self::Timeout => write!(formatter, "Operation timed out"),
            Self::PermissionDenied(message) => write!(formatter, "Permission denied: {message}"),
            Self::NotFound(message) => write!(formatter, "Resource not found: {message}"),
            Self::AlreadyExists(message) => write!(formatter, "Resource already exists: {message}"),
            Self::Internal(message) => write!(formatter, "Internal error: {message}"),
            Self::Unknown(message) => write!(formatter, "Unknown error: {message}"),
            Self::Network(message) => write!(formatter, "Network error: {message}"),
            Self::Auth(message) => write!(formatter, "Authentication error: {message}"),
            Self::Serialization(message) => write!(formatter, "Serialization error: {message}"),
            Self::Config(message) => write!(formatter, "Configuration error: {message}"),
            Self::Crypto(message) => write!(formatter, "Crypto error: {message}"),
            Self::Io(message) => write!(formatter, "IO error: {message}"),
            Self::ConnectionError(message) => write!(formatter, "Connection error: {message}"),
            Self::NotConnected(message) => write!(formatter, "Not connected: {message}"),
            Self::MessageError(message) => write!(formatter, "Message error: {message}"),
            Self::InternalError(message) => write!(formatter, "Internal error: {message}"),
            Self::DatabaseError(message) => write!(formatter, "Database error: {message}"),
            Self::RpcTimeout => write!(formatter, "RPC timeout"),
            Self::MigrationError { version, message } => {
                write!(formatter, "Migration v{version} failed: {message}")
            }
            Self::TenantIsolationViolation => write!(formatter, "Tenant isolation violation"),
            Self::FeatureNotAvailable(message) => {
                write!(formatter, "Feature not available: {message}")
            }
            Self::QuotaExceeded {
                resource,
                limit,
                current,
            } => write!(
                formatter,
                "Quota exceeded: resource={resource}, limit={limit}, current={current}"
            ),
        }
    }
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
        let error = Self::api_failure(code, message);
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
        match &self.diagnostic {
            SdkErrorKind::Internal(_)
            | SdkErrorKind::InternalError(_)
            | SdkErrorKind::Crypto(_)
            | SdkErrorKind::MessageError(_) => true,
            SdkErrorKind::Platform => self.record.retryable,
            _ => self.local_error().is_some_and(|info| info.retryable),
        }
    }

    /// Resolves a known SDK-local failure to its canonical code and display metadata.
    /// The `error_code` method also serves legacy callers with earlier numeric assignments.
    pub fn local_error(&self) -> Option<&'static crate::LocalErrorInfo> {
        self.diagnostic
            .local_code()
            .and_then(crate::LocalErrorInfo::for_code)
    }

    /// Returns the platform error record when the HTTP endpoint supplied one.
    pub fn as_platform_error(&self) -> Option<&crate::PlatformError> {
        matches!(self.diagnostic, SdkErrorKind::Platform).then_some(&self.record)
    }

    /// Preserves the host-facing classification of errors originating in the IM protocol.
    #[cfg(feature = "im")]
    pub(crate) fn into_host_error(self) -> Self {
        let debug_context = self.debug_context;
        let mut error = match self.diagnostic {
            SdkErrorKind::Network(message)
            | SdkErrorKind::ConnectionError(message)
            | SdkErrorKind::NotConnected(message) => Self::NetworkError(message),
            SdkErrorKind::Auth(message) => Self::AuthenticationError(message),
            SdkErrorKind::Serialization(message) => Self::SerializationError(message),
            SdkErrorKind::Config(message) => Self::ConfigurationError(message),
            SdkErrorKind::Crypto(message)
            | SdkErrorKind::MessageError(message)
            | SdkErrorKind::InternalError(message) => Self::Internal(message),
            SdkErrorKind::Io(message) => Self::FileOperationError(message),
            SdkErrorKind::DatabaseError(message) => Self::StorageError(message),
            SdkErrorKind::RpcTimeout => Self::timeout(),
            SdkErrorKind::MigrationError { version, message } => {
                Self::StorageError(format!("Migration v{version} failed: {message}"))
            }
            diagnostic @ SdkErrorKind::QuotaExceeded { .. } => {
                Self::Unknown(diagnostic.to_string())
            }
            SdkErrorKind::TenantIsolationViolation => {
                Self::AuthenticationError("Tenant isolation violation".into())
            }
            SdkErrorKind::FeatureNotAvailable(message) => Self::PermissionDenied(message),
            diagnostic => Self {
                diagnostic,
                record: self.record,
                debug_context: None,
            },
        };
        error.debug_context = debug_context;
        error
    }

    /// Returns codes carried by API rejections, excluding local transport errors.
    pub(crate) fn api_code(&self) -> Option<i32> {
        match &self.diagnostic {
            SdkErrorKind::Api { code, .. } => Some(*code),
            SdkErrorKind::Platform => Some(self.record.code),
            _ => None,
        }
    }

    /// Returns a stable numeric error code (legacy compatibility)
    pub fn error_code(&self) -> i32 {
        match &self.diagnostic {
            SdkErrorKind::NetworkError(_) => 1000,
            SdkErrorKind::AuthenticationError(_) => 2000,
            SdkErrorKind::FileOperationError(_) => 3000,
            SdkErrorKind::InvalidInput(_) => 4000,
            SdkErrorKind::Validation(_) => 4001,
            SdkErrorKind::OperationCancelled => 5000,
            SdkErrorKind::StorageError(_) => 6000,
            SdkErrorKind::NotInitialized => 7000,
            SdkErrorKind::AlreadyInitialized => 9021,
            SdkErrorKind::ConfigurationError(_) => 8000,
            SdkErrorKind::SerializationError(_) => 9000,
            SdkErrorKind::Parse(_) => 9001,
            SdkErrorKind::Timeout => 10000,
            SdkErrorKind::PermissionDenied(_) => 11000,
            SdkErrorKind::NotFound(_) => 12000,
            SdkErrorKind::AlreadyExists(_) => 13000,
            SdkErrorKind::Internal(_) => 14000,
            SdkErrorKind::Unknown(_) => 9999,
            SdkErrorKind::Api { code, .. } => *code,
            SdkErrorKind::Platform => self.record.code,
            SdkErrorKind::Network(_) => 1000,
            SdkErrorKind::Auth(_) => 2000,
            SdkErrorKind::Serialization(_) => 3000,
            SdkErrorKind::Config(_) => 4000,
            SdkErrorKind::Crypto(_) => 6000,
            SdkErrorKind::Io(_) => 7000,
            SdkErrorKind::ConnectionError(_) => 8100,
            SdkErrorKind::NotConnected(_) => 8200,
            SdkErrorKind::MessageError(_) => 8300,
            SdkErrorKind::InternalError(_) => 8500,
            SdkErrorKind::DatabaseError(_) => 9000,
            SdkErrorKind::RpcTimeout => 9100,
            SdkErrorKind::MigrationError { .. } => 9200,
            SdkErrorKind::TenantIsolationViolation => 4030,
            SdkErrorKind::FeatureNotAvailable(_) => 4031,
            SdkErrorKind::QuotaExceeded { .. } => 4290,
        }
    }

    /// Returns the numeric diagnostic used by the legacy IM error response.
    pub fn legacy_im_error_code(&self) -> i32 {
        match &self.diagnostic {
            SdkErrorKind::Validation(_) => 5000,
            SdkErrorKind::Parse(_) => 8000,
            SdkErrorKind::SerializationError(_) => 8400,
            SdkErrorKind::StorageError(_) => 9050,
            _ => self.error_code(),
        }
    }

    /// Get the error category for logging/metrics
    pub fn category(&self) -> &'static str {
        match &self.diagnostic {
            SdkErrorKind::NetworkError(_)
            | SdkErrorKind::Network(_)
            | SdkErrorKind::ConnectionError(_)
            | SdkErrorKind::NotConnected(_) => "network",
            SdkErrorKind::AuthenticationError(_)
            | SdkErrorKind::Auth(_)
            | SdkErrorKind::TenantIsolationViolation => "auth",
            SdkErrorKind::FileOperationError(_) | SdkErrorKind::Io(_) => "file",
            SdkErrorKind::InvalidInput(_) => "input",
            SdkErrorKind::Validation(_) => "validation",
            SdkErrorKind::OperationCancelled => "cancelled",
            SdkErrorKind::StorageError(_)
            | SdkErrorKind::DatabaseError(_)
            | SdkErrorKind::MigrationError { .. } => "storage",
            SdkErrorKind::NotInitialized | SdkErrorKind::AlreadyInitialized => "initialization",
            SdkErrorKind::ConfigurationError(_) | SdkErrorKind::Config(_) => "config",
            SdkErrorKind::SerializationError(_) | SdkErrorKind::Serialization(_) => "serialization",
            SdkErrorKind::Parse(_) => "parse",
            SdkErrorKind::Api { .. } | SdkErrorKind::Platform => "api",
            SdkErrorKind::Timeout | SdkErrorKind::RpcTimeout => "timeout",
            SdkErrorKind::PermissionDenied(_) | SdkErrorKind::FeatureNotAvailable(_) => {
                "permission"
            }
            SdkErrorKind::NotFound(_) => "not_found",
            SdkErrorKind::AlreadyExists(_) => "already_exists",
            SdkErrorKind::Internal(_)
            | SdkErrorKind::InternalError(_)
            | SdkErrorKind::Crypto(_)
            | SdkErrorKind::MessageError(_) => "internal",
            SdkErrorKind::Unknown(_) | SdkErrorKind::QuotaExceeded { .. } => "unknown",
        }
    }

    /// Convert to a user-friendly error message
    pub fn user_message(&self) -> String {
        match &self.diagnostic {
            SdkErrorKind::NetworkError(_)
            | SdkErrorKind::Network(_)
            | SdkErrorKind::ConnectionError(_)
            | SdkErrorKind::NotConnected(_) => {
                "Network connection failed. Please check your internet connection.".to_string()
            }
            SdkErrorKind::AuthenticationError(_)
            | SdkErrorKind::Auth(_)
            | SdkErrorKind::TenantIsolationViolation => {
                "Authentication failed. Please check your credentials.".to_string()
            }
            SdkErrorKind::FileOperationError(_) | SdkErrorKind::Io(_) => {
                "File operation failed. Please try again.".to_string()
            }
            SdkErrorKind::InvalidInput(_) => {
                "Invalid input provided. Please check your data.".to_string()
            }
            SdkErrorKind::Validation(_) => "Validation failed. Please check your data.".to_string(),
            SdkErrorKind::OperationCancelled => "Operation was cancelled.".to_string(),
            SdkErrorKind::StorageError(_)
            | SdkErrorKind::DatabaseError(_)
            | SdkErrorKind::MigrationError { .. } => {
                "Storage operation failed. Please try again.".to_string()
            }
            SdkErrorKind::NotInitialized => {
                "SDK not initialized. Please initialize the SDK first.".to_string()
            }
            SdkErrorKind::AlreadyInitialized => self.to_string(),
            SdkErrorKind::ConfigurationError(_) | SdkErrorKind::Config(_) => {
                "Configuration error. Please check your settings.".to_string()
            }
            SdkErrorKind::SerializationError(_) | SdkErrorKind::Serialization(_) => {
                "Data processing error. Please try again.".to_string()
            }
            SdkErrorKind::Parse(_) => "Response parsing failed. Please try again.".to_string(),
            SdkErrorKind::Api { message, .. } => message.clone(),
            SdkErrorKind::Platform => self.record.message.clone(),
            SdkErrorKind::Timeout | SdkErrorKind::RpcTimeout => {
                "Operation timed out. Please try again.".to_string()
            }
            SdkErrorKind::PermissionDenied(_) | SdkErrorKind::FeatureNotAvailable(_) => {
                "Permission denied. Please check your access rights.".to_string()
            }
            SdkErrorKind::NotFound(_) => "Resource not found.".to_string(),
            SdkErrorKind::AlreadyExists(_) => "Resource already exists.".to_string(),
            SdkErrorKind::Internal(_)
            | SdkErrorKind::InternalError(_)
            | SdkErrorKind::Crypto(_)
            | SdkErrorKind::MessageError(_) => {
                "Internal error occurred. Please contact support.".to_string()
            }
            SdkErrorKind::Unknown(_) | SdkErrorKind::QuotaExceeded { .. } => {
                "An unexpected error occurred. Please try again.".to_string()
            }
        }
    }

    /// Returns the established error type string used by the legacy WASM API.
    pub fn error_type(&self) -> &'static str {
        match &self.diagnostic {
            SdkErrorKind::NetworkError(_)
            | SdkErrorKind::Network(_)
            | SdkErrorKind::ConnectionError(_)
            | SdkErrorKind::NotConnected(_)
            | SdkErrorKind::RpcTimeout
            | SdkErrorKind::Timeout => "NetworkError",
            SdkErrorKind::AuthenticationError(_)
            | SdkErrorKind::Auth(_)
            | SdkErrorKind::TenantIsolationViolation
            | SdkErrorKind::FeatureNotAvailable(_)
            | SdkErrorKind::PermissionDenied(_) => "AuthenticationError",
            SdkErrorKind::FileOperationError(_) | SdkErrorKind::Io(_) => "FileOperationError",
            SdkErrorKind::InvalidInput(_)
            | SdkErrorKind::Config(_)
            | SdkErrorKind::ConfigurationError(_)
            | SdkErrorKind::Validation(_)
            | SdkErrorKind::Parse(_)
            | SdkErrorKind::Serialization(_)
            | SdkErrorKind::SerializationError(_) => "InvalidInput",
            SdkErrorKind::OperationCancelled => "OperationCancelled",
            SdkErrorKind::DatabaseError(_) | SdkErrorKind::MigrationError { .. } => "DatabaseError",
            SdkErrorKind::StorageError(_) => "StorageError",
            _ => "Unknown",
        }
    }

    /// Returns the display message used by the legacy SDK response.
    pub fn error_message(&self) -> String {
        self.to_string()
    }

    /// Creates an error for an operation cancelled by the caller or the system.
    pub fn operation_cancelled() -> Self {
        SdkErrorKind::OperationCancelled.into()
    }
}

impl SdkError {
    /// Returns the public data shared by the SDK bindings.
    pub fn record(&self) -> &SdkErrorRecord {
        &self.record
    }

    /// Creates a coded failure while keeping the original diagnostic message.
    pub fn api_failure(code: i32, message: String) -> Self {
        SdkErrorKind::Api { code, message }.into()
    }

    /// Constructs an error from a previously decoded platform rejection.
    #[allow(non_snake_case)]
    pub fn Platform(record: Box<SdkErrorRecord>) -> Self {
        Self {
            diagnostic: SdkErrorKind::Platform,
            record,
            debug_context: None,
        }
    }

    /// Adds a source-defined diagnostic label without exposing the original error payload.
    #[cfg(feature = "im")]
    pub(crate) fn with_debug_context(mut self, context: &'static str) -> Self {
        self.debug_context = Some(context);
        self
    }

    /// Creates the Timeout diagnostic with its catalog data.
    pub fn timeout() -> Self {
        SdkErrorKind::Timeout.into()
    }

    /// Creates the NotInitialized diagnostic with its catalog data.
    pub fn not_initialized() -> Self {
        SdkErrorKind::NotInitialized.into()
    }

    /// Creates the AlreadyInitialized diagnostic with its catalog data.
    pub fn already_initialized() -> Self {
        SdkErrorKind::AlreadyInitialized.into()
    }

    /// Creates the RpcTimeout diagnostic with its catalog data.
    pub fn rpc_timeout() -> Self {
        SdkErrorKind::RpcTimeout.into()
    }

    /// Creates the TenantIsolationViolation diagnostic with its catalog data.
    pub fn tenant_isolation_violation() -> Self {
        SdkErrorKind::TenantIsolationViolation.into()
    }
}

// Legacy names remain constructor functions. They now store a canonical error record.
macro_rules! diagnostic_constructors {
    ($($variant:ident),* $(,)?) => {
        #[allow(non_snake_case)]
        impl SdkError {
            $(
                #[doc = concat!("Creates an SDK error with the ", stringify!($variant), " diagnostic.")]
                pub fn $variant(message: String) -> Self {
                    SdkErrorKind::$variant(message).into()
                }
            )*
        }
    };
}

diagnostic_constructors! {
    NetworkError,
    AuthenticationError,
    FileOperationError,
    InvalidInput,
    Validation,
    StorageError,
    ConfigurationError,
    SerializationError,
    Parse,
    PermissionDenied,
    NotFound,
    AlreadyExists,
    Internal,
    Unknown,
    Network,
    Auth,
    Serialization,
    Config,
    Crypto,
    Io,
    ConnectionError,
    NotConnected,
    MessageError,
    InternalError,
    DatabaseError,
    FeatureNotAvailable,
}

impl SdkErrorKind {
    /// Maps SDK-local and explicitly coded diagnostics to their canonical numeric code.
    fn local_code(&self) -> Option<i32> {
        let code = match self {
            SdkErrorKind::NetworkError(_)
            | SdkErrorKind::Network(_)
            | SdkErrorKind::ConnectionError(_)
            | SdkErrorKind::NotConnected(_) => 9001,
            SdkErrorKind::Timeout | SdkErrorKind::RpcTimeout => 9002,
            SdkErrorKind::OperationCancelled => 9003,
            SdkErrorKind::NotInitialized => 9010,
            SdkErrorKind::StorageError(_)
            | SdkErrorKind::DatabaseError(_)
            | SdkErrorKind::MigrationError { .. } => 9020,
            SdkErrorKind::AlreadyInitialized => 9021,
            SdkErrorKind::Api { code, .. } => *code,
            _ => return None,
        };
        Some(code)
    }
}

impl From<SdkErrorKind> for SdkError {
    /// Wraps an SDK diagnostic with its canonical error information.
    fn from(diagnostic: SdkErrorKind) -> Self {
        let code = match &diagnostic {
            SdkErrorKind::InvalidInput(_) | SdkErrorKind::Validation(_) => 1001,
            SdkErrorKind::NotFound(_) => 1002,
            SdkErrorKind::PermissionDenied(_) | SdkErrorKind::FeatureNotAvailable(_) => 1103,
            other => other.local_code().unwrap_or(1000),
        };
        Self {
            diagnostic,
            record: Box::new(SdkErrorRecord::from_code(code)),
            debug_context: None,
        }
    }
}

impl From<Box<SdkErrorRecord>> for SdkError {
    /// Keeps the platform's exact code, display text, correlation and recovery policy.
    fn from(record: Box<SdkErrorRecord>) -> Self {
        Self::Platform(record)
    }
}

impl Deref for SdkError {
    type Target = SdkErrorRecord;

    /// Exposes the structured fields directly to Rust SDK callers.
    fn deref(&self) -> &Self::Target {
        self.record()
    }
}

impl fmt::Display for SdkError {
    /// Keeps diagnostic formatting used by existing Rust and IM clients.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let SdkErrorKind::Platform = self.diagnostic {
            fmt::Display::fmt(&self.record, formatter)
        } else {
            fmt::Display::fmt(&self.diagnostic, formatter)
        }
    }
}

impl fmt::Debug for SdkError {
    /// Identifies the error without including private server response text.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.debug_context {
            Some(context) => formatter
                .debug_struct("SdkError")
                .field("record", &self.record)
                .field("context", &context)
                .finish(),
            None => fmt::Debug::fmt(&self.record, formatter),
        }
    }
}

impl std::error::Error for SdkError {}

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
            return SdkError::timeout();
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
            std::io::ErrorKind::TimedOut => SdkError::timeout(),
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

    /// Callers receive one Rust error shape for both local and service failures.
    #[test]
    fn local_and_platform_failures_share_one_structured_shape() {
        let local = SdkError::network("fixture transport diagnostic");
        let mut record = crate::SdkErrorRecord::from_code(1206);
        record.request_id = Some("fixture-request".into());
        let platform = SdkError::from(Box::new(record));
        let SdkError { .. } = &local;
        let SdkError { .. } = &platform;
        assert_eq!(local.code, 9001);
        assert_eq!(local.error_key, "sdk.network_unreachable");
        assert!(local.retryable);
        assert_eq!(platform.code, 1206);
        assert_eq!(platform.request_id.as_deref(), Some("fixture-request"));
    }

    /// Every legacy diagnostic yields a public catalog code without exposing its payload.
    #[test]
    fn legacy_diagnostics_fold_into_canonical_records() {
        const DIAGNOSTIC: &str = "private diagnostic fixture";
        for (diagnostic, code) in [
            (SdkErrorKind::NetworkError(DIAGNOSTIC.into()), 9001),
            (SdkErrorKind::AuthenticationError(DIAGNOSTIC.into()), 1000),
            (SdkErrorKind::FileOperationError(DIAGNOSTIC.into()), 1000),
            (SdkErrorKind::InvalidInput(DIAGNOSTIC.into()), 1001),
            (SdkErrorKind::Validation(DIAGNOSTIC.into()), 1001),
            (SdkErrorKind::OperationCancelled, 9003),
            (SdkErrorKind::StorageError(DIAGNOSTIC.into()), 9020),
            (SdkErrorKind::NotInitialized, 9010),
            (SdkErrorKind::AlreadyInitialized, 9021),
            (SdkErrorKind::ConfigurationError(DIAGNOSTIC.into()), 1000),
            (SdkErrorKind::SerializationError(DIAGNOSTIC.into()), 1000),
            (SdkErrorKind::Parse(DIAGNOSTIC.into()), 1000),
            (
                SdkErrorKind::Api {
                    code: 3801,
                    message: DIAGNOSTIC.into(),
                },
                3801,
            ),
            (SdkErrorKind::Timeout, 9002),
            (SdkErrorKind::PermissionDenied(DIAGNOSTIC.into()), 1103),
            (SdkErrorKind::NotFound(DIAGNOSTIC.into()), 1002),
            (SdkErrorKind::AlreadyExists(DIAGNOSTIC.into()), 1000),
            (SdkErrorKind::Internal(DIAGNOSTIC.into()), 1000),
            (SdkErrorKind::Unknown(DIAGNOSTIC.into()), 1000),
            (SdkErrorKind::Network(DIAGNOSTIC.into()), 9001),
            (SdkErrorKind::Auth(DIAGNOSTIC.into()), 1000),
            (SdkErrorKind::Serialization(DIAGNOSTIC.into()), 1000),
            (SdkErrorKind::Config(DIAGNOSTIC.into()), 1000),
            (SdkErrorKind::Crypto(DIAGNOSTIC.into()), 1000),
            (SdkErrorKind::Io(DIAGNOSTIC.into()), 1000),
            (SdkErrorKind::ConnectionError(DIAGNOSTIC.into()), 9001),
            (SdkErrorKind::NotConnected(DIAGNOSTIC.into()), 9001),
            (SdkErrorKind::MessageError(DIAGNOSTIC.into()), 1000),
            (SdkErrorKind::InternalError(DIAGNOSTIC.into()), 1000),
            (SdkErrorKind::DatabaseError(DIAGNOSTIC.into()), 9020),
            (SdkErrorKind::RpcTimeout, 9002),
            (
                SdkErrorKind::MigrationError {
                    version: 1,
                    message: DIAGNOSTIC.into(),
                },
                9020,
            ),
            (SdkErrorKind::TenantIsolationViolation, 1000),
            (SdkErrorKind::FeatureNotAvailable(DIAGNOSTIC.into()), 1103),
            (
                SdkErrorKind::QuotaExceeded {
                    resource: DIAGNOSTIC.into(),
                    limit: 1,
                    current: 2,
                },
                1000,
            ),
        ] {
            let error = SdkError::from(diagnostic);
            assert_eq!(error.record(), &SdkErrorRecord::from_code(code));
            assert!(!error.record().to_json().contains(DIAGNOSTIC));
            assert!(!format!("{error:?}").contains(DIAGNOSTIC));
        }
    }

    #[test]
    fn test_error_creation() {
        let err = SdkError::network("Connection failed");
        assert!(matches!(
            err,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::NetworkError(_),
                ..
            }
        ));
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
        assert!(crate::SdkError::timeout().is_retryable());
        assert!(SdkError::Internal("test".to_string()).is_retryable());
        assert!(!SdkError::AuthenticationError("test".to_string()).is_retryable());
        assert!(!SdkError::InvalidInput("test".to_string()).is_retryable());
    }
}
