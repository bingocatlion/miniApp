//! 错误类型定义
//!
//! 本模块定义了 SDK 的统一错误类型系统，用于跨平台错误处理。
//! 错误类型遵循设计文档中的规范，支持 WASM 和 UniFFI 绑定。

/// SDK统一错误类型
///
/// 这个枚举定义了 SDK 中所有可能的错误类型。
/// 每个错误类型都包含一个描述性消息，用于调试和用户反馈。
///
/// # Requirements
/// - 6.5: 网络错误提供错误类型标识
/// - 6.6: 认证错误提供错误类型标识
/// - 6.7: 文件操作错误提供错误类型标识
#[derive(Debug, Clone, thiserror::Error)]
pub enum SdkError {
    /// Structured error returned by a platform HTTP endpoint.
    #[error(transparent)]
    Platform(#[from] Box<crate::PlatformError>),
    /// 网络错误
    ///
    /// 包括连接失败、超时、DNS 解析失败等网络相关错误
    #[error("Network error: {0}")]
    Network(String),

    /// 认证错误
    ///
    /// 包括登录失败、Token 无效、权限不足等认证相关错误
    #[error("Authentication error: {0}")]
    Auth(String),

    /// 序列化/反序列化错误
    #[error("Serialization error: {0}")]
    Serialization(String),

    /// API错误
    #[error("API error: {code} - {message}")]
    Api { code: i32, message: String },

    /// 配置错误
    #[error("Configuration error: {0}")]
    Config(String),

    /// 验证错误
    #[error("Validation error: {0}")]
    Validation(String),

    /// 加密/解密错误
    #[error("Crypto error: {0}")]
    Crypto(String),

    /// IO 错误
    #[error("IO error: {0}")]
    Io(String),

    /// 解析错误
    #[error("Parse error: {0}")]
    Parse(String),

    /// 连接错误
    #[error("Connection error: {0}")]
    ConnectionError(String),

    /// 未连接错误
    #[error("Not connected: {0}")]
    NotConnected(String),

    /// 消息错误
    #[error("Message error: {0}")]
    MessageError(String),

    /// 序列化错误
    #[error("Serialization error: {0}")]
    SerializationError(String),

    /// 内部错误
    #[error("Internal error: {0}")]
    InternalError(String),

    /// 文件操作错误
    ///
    /// 包括文件上传/下载失败、文件不存在、权限不足等文件操作相关错误
    #[error("File operation error: {0}")]
    FileOperationError(String),

    /// 无效输入错误
    ///
    /// 包括参数验证失败、格式错误等输入相关错误
    #[error("Invalid input: {0}")]
    InvalidInput(String),

    /// 操作取消错误
    ///
    /// 当用户或系统取消正在进行的操作时返回此错误
    #[error("Operation cancelled")]
    OperationCancelled,

    /// 存储错误
    ///
    /// 包括数据库操作失败、存储初始化失败等存储相关错误
    #[error("Storage error: {0}")]
    StorageError(String),

    /// 未知错误
    ///
    /// 用于处理未预期的错误情况
    #[error("Unknown error: {0}")]
    Unknown(String),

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
    /// 获取错误类型标识
    ///
    /// 返回一个静态字符串，表示错误的类型。
    /// 这个方法用于跨平台错误处理，特别是在 WASM 和 UniFFI 绑定中。
    ///
    /// 根据设计文档，错误类型被映射为以下标准类型:
    /// - NetworkError: 所有网络和连接相关的错误
    /// - AuthenticationError: 所有认证相关的错误
    /// - FileOperationError: 所有文件操作相关的错误
    /// - InvalidInput: 所有输入验证和配置相关的错误
    /// - OperationCancelled: 操作取消错误
    /// - Unknown: 其他未分类的错误
    ///
    /// # Returns
    /// 返回错误类型的字符串标识
    ///
    /// # Example
    /// ```
    /// use mp_sdk_core::errors::SdkError;
    ///
    /// let error = SdkError::network("Connection failed");
    /// assert_eq!(error.error_type(), "NetworkError");
    /// ```
    pub fn error_type(&self) -> &'static str {
        match self {
            // Network-related errors
            SdkError::Network(_) => "NetworkError",
            SdkError::ConnectionError(_) => "NetworkError",
            SdkError::NotConnected(_) => "NetworkError",

            // Authentication-related errors
            SdkError::Auth(_) => "AuthenticationError",

            // File operation errors
            SdkError::FileOperationError(_) => "FileOperationError",
            SdkError::Io(_) => "FileOperationError",

            // Input validation errors
            SdkError::InvalidInput(_) => "InvalidInput",
            SdkError::Config(_) => "InvalidInput",
            SdkError::Validation(_) => "InvalidInput",
            SdkError::Parse(_) => "InvalidInput",
            SdkError::Serialization(_) => "InvalidInput",
            SdkError::SerializationError(_) => "InvalidInput",

            // Operation cancelled
            SdkError::OperationCancelled => "OperationCancelled",

            // Unknown/Other errors
            SdkError::Api { .. } | SdkError::Platform(_) => "Unknown",
            SdkError::Crypto(_) => "Unknown",
            SdkError::MessageError(_) => "Unknown",
            SdkError::InternalError(_) => "Unknown",
            SdkError::Unknown(_) => "Unknown",
            SdkError::DatabaseError(_) => "DatabaseError",
            SdkError::StorageError(_) => "StorageError",
            SdkError::RpcTimeout => "NetworkError",
            SdkError::MigrationError { .. } => "DatabaseError",
            SdkError::TenantIsolationViolation => "AuthenticationError",
            SdkError::FeatureNotAvailable(_) => "AuthenticationError",
            SdkError::QuotaExceeded { .. } => "Unknown",
        }
    }

    /// 创建网络错误
    ///
    /// # Arguments
    /// * `msg` - 错误消息
    pub fn network<S: Into<String>>(msg: S) -> Self {
        Self::Network(msg.into())
    }

    /// 创建认证错误
    ///
    /// # Arguments
    /// * `msg` - 错误消息
    pub fn auth<S: Into<String>>(msg: S) -> Self {
        Self::Auth(msg.into())
    }

    /// 创建API错误
    ///
    /// # Arguments
    /// * `code` - 错误代码
    /// * `message` - 错误消息
    pub fn api(code: i32, message: String) -> Self {
        Self::Api { code, message }
    }

    /// 创建验证错误
    ///
    /// # Arguments
    /// * `msg` - 错误消息
    pub fn validation<S: Into<String>>(msg: S) -> Self {
        Self::Validation(msg.into())
    }

    /// 创建文件操作错误
    ///
    /// # Arguments
    /// * `msg` - 错误消息
    pub fn file_operation<S: Into<String>>(msg: S) -> Self {
        Self::FileOperationError(msg.into())
    }

    /// 创建无效输入错误
    ///
    /// # Arguments
    /// * `msg` - 错误消息
    pub fn invalid_input<S: Into<String>>(msg: S) -> Self {
        Self::InvalidInput(msg.into())
    }

    /// 创建操作取消错误
    pub fn operation_cancelled() -> Self {
        Self::OperationCancelled
    }

    /// 创建未知错误
    ///
    /// # Arguments
    /// * `msg` - 错误消息
    pub fn unknown<S: Into<String>>(msg: S) -> Self {
        Self::Unknown(msg.into())
    }

    /// 获取错误代码（用于跨语言传递）
    ///
    /// 返回一个数字代码，用于在不同语言之间传递错误类型
    pub fn error_code(&self) -> i32 {
        match self {
            Self::Network(_) => 1000,
            Self::Auth(_) => 2000,
            Self::Serialization(_) => 3000,
            Self::Api { code, .. } => *code,
            Self::Platform(error) => error.code,
            Self::Config(_) => 4000,
            Self::Validation(_) => 5000,
            Self::Crypto(_) => 6000,
            Self::Io(_) => 7000,
            Self::Parse(_) => 8000,
            Self::ConnectionError(_) => 8100,
            Self::NotConnected(_) => 8200,
            Self::MessageError(_) => 8300,
            Self::SerializationError(_) => 8400,
            Self::InternalError(_) => 8500,
            Self::FileOperationError(_) => 3000,
            Self::InvalidInput(_) => 4000,
            Self::OperationCancelled => 5000,
            Self::Unknown(_) => 9999,
            Self::DatabaseError(_) => 9000,
            Self::StorageError(_) => 9050,
            Self::RpcTimeout => 9100,
            Self::MigrationError { .. } => 9200,
            Self::TenantIsolationViolation => 4030,
            Self::FeatureNotAvailable(_) => 4031,
            Self::QuotaExceeded { .. } => 4290,
        }
    }

    /// 获取错误消息
    ///
    /// 返回错误的完整描述性消息
    pub fn error_message(&self) -> String {
        self.to_string()
    }
}

// 允许将字符串直接用于创建 SdkError::Api
impl From<String> for SdkError {
    fn from(s: String) -> Self {
        SdkError::Unknown(s)
    }
}

// 允许将 &str 直接转换为未知错误
impl From<&str> for SdkError {
    fn from(s: &str) -> Self {
        SdkError::Unknown(s.to_string())
    }
}

/// SDK Result类型别名
///
/// 这是一个便捷的类型别名，用于返回可能失败的操作结果
pub type Result<T> = std::result::Result<T, SdkError>;

#[cfg(not(target_arch = "wasm32"))]
impl From<rusqlite::Error> for SdkError {
    fn from(err: rusqlite::Error) -> Self {
        SdkError::InternalError(err.to_string())
    }
}

/// 错误响应结构（用于API错误）
///
/// 这个结构用于序列化错误信息，特别是在 API 响应中
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct ErrorResponse {
    /// 错误代码
    pub code: i32,
    /// 错误消息
    pub message: String,
    /// 错误类型
    pub error_type: String,
    /// 可选的详细信息
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

impl From<SdkError> for ErrorResponse {
    fn from(error: SdkError) -> Self {
        Self {
            code: error.error_code(),
            message: error.error_message(),
            error_type: error.error_type().to_string(),
            details: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_network_error_creation() {
        let err = SdkError::network("Connection failed");
        assert_eq!(err.error_type(), "NetworkError");
        assert_eq!(err.error_code(), 1000);
        assert!(err.error_message().contains("Connection failed"));
    }

    #[test]
    fn test_authentication_error_creation() {
        let err = SdkError::auth("Invalid token");
        assert_eq!(err.error_type(), "AuthenticationError");
        assert_eq!(err.error_code(), 2000);
        assert!(err.error_message().contains("Invalid token"));
    }

    #[test]
    fn test_file_operation_error_creation() {
        let err = SdkError::file_operation("File not found");
        assert_eq!(err.error_type(), "FileOperationError");
        assert_eq!(err.error_code(), 3000);
        assert!(err.error_message().contains("File not found"));
    }

    #[test]
    fn test_invalid_input_error_creation() {
        let err = SdkError::invalid_input("Invalid parameter");
        assert_eq!(err.error_type(), "InvalidInput");
        assert_eq!(err.error_code(), 4000);
        assert!(err.error_message().contains("Invalid parameter"));
    }

    #[test]
    fn test_operation_cancelled_error() {
        let err = SdkError::operation_cancelled();
        assert_eq!(err.error_type(), "OperationCancelled");
        assert_eq!(err.error_code(), 5000);
        assert!(err.error_message().contains("Operation cancelled"));
    }

    #[test]
    fn test_unknown_error_creation() {
        let err = SdkError::unknown("Unexpected error");
        assert_eq!(err.error_type(), "Unknown");
        assert_eq!(err.error_code(), 9999);
        assert!(err.error_message().contains("Unexpected error"));
    }

    #[test]
    fn test_error_type_mapping() {
        // Test that error_type() correctly maps old variants to new standard types

        // Network-related errors should map to "NetworkError"
        assert_eq!(
            SdkError::Network("test".to_string()).error_type(),
            "NetworkError"
        );
        assert_eq!(
            SdkError::ConnectionError("test".to_string()).error_type(),
            "NetworkError"
        );
        assert_eq!(
            SdkError::NotConnected("test".to_string()).error_type(),
            "NetworkError"
        );

        // Authentication errors
        assert_eq!(
            SdkError::Auth("test".to_string()).error_type(),
            "AuthenticationError"
        );

        // File operation errors
        assert_eq!(
            SdkError::FileOperationError("test".to_string()).error_type(),
            "FileOperationError"
        );
        assert_eq!(
            SdkError::Io("test".to_string()).error_type(),
            "FileOperationError"
        );

        // Input validation errors
        assert_eq!(
            SdkError::InvalidInput("test".to_string()).error_type(),
            "InvalidInput"
        );
        assert_eq!(
            SdkError::Config("test".to_string()).error_type(),
            "InvalidInput"
        );
        assert_eq!(
            SdkError::Validation("test".to_string()).error_type(),
            "InvalidInput"
        );
        assert_eq!(
            SdkError::Parse("test".to_string()).error_type(),
            "InvalidInput"
        );
        assert_eq!(
            SdkError::Serialization("test".to_string()).error_type(),
            "InvalidInput"
        );

        // Operation cancelled
        assert_eq!(
            SdkError::OperationCancelled.error_type(),
            "OperationCancelled"
        );

        // Unknown errors
        assert_eq!(
            SdkError::Unknown("test".to_string()).error_type(),
            "Unknown"
        );
        assert_eq!(
            SdkError::InternalError("test".to_string()).error_type(),
            "Unknown"
        );
    }

    #[test]
    fn test_api_error() {
        let err = SdkError::api(404, "Not found".to_string());
        assert_eq!(err.error_code(), 404);
        assert!(err.error_message().contains("Not found"));
        assert_eq!(err.error_type(), "Unknown");
    }

    #[test]
    fn test_error_response_conversion() {
        let err = SdkError::auth("Invalid token");
        let response: ErrorResponse = err.into();
        assert_eq!(response.code, 2000);
        assert_eq!(response.error_type, "AuthenticationError");
        assert!(response.message.contains("Invalid token"));
        assert!(response.details.is_none());
    }

    #[test]
    fn test_string_conversion() {
        let err: SdkError = "Some error".into();
        assert_eq!(err.error_type(), "Unknown");
        assert!(err.error_message().contains("Some error"));
    }

    #[test]
    fn test_display_trait() {
        // Test that Display trait is properly implemented via thiserror
        let err = SdkError::Network("Connection timeout".to_string());
        let display_str = format!("{}", err);
        assert!(display_str.contains("Network error"));
        assert!(display_str.contains("Connection timeout"));
    }

    #[test]
    fn test_error_trait() {
        // Test that Error trait is properly implemented via thiserror
        use std::error::Error;
        let err = SdkError::Auth("Auth failed".to_string());
        let _: &dyn Error = &err; // Should compile if Error trait is implemented
    }

    #[test]
    fn test_backward_compatibility() {
        // Test that old error creation methods still work
        let err = SdkError::network("test");
        assert!(matches!(err, SdkError::Network(_)));

        let err = SdkError::validation("test");
        assert!(matches!(err, SdkError::Validation(_)));
    }
}
