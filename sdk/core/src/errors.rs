//! Legacy import path for the shared SDK error and serialized error response.

pub use crate::error::SdkError;

/// Result returned by the SDK's IM protocol and storage operations.
pub type Result<T> = crate::error::SdkResult<T>;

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
            code: error.legacy_im_error_code(),
            message: error.error_message(),
            error_type: error.error_type().to_string(),
            details: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Protocol and host code can propagate the same SDK error without converting its payload.
    #[test]
    fn protocol_and_host_share_one_sdk_error_type() {
        use std::any::Any;

        let protocol = SdkError::ConnectionError("fixture connection failure".into());
        let host = (&protocol as &dyn Any).downcast_ref::<crate::SdkError>();
        assert!(host.is_some(), "expected one Rust SDK error type");
        let host = host.unwrap();
        assert_eq!(host.local_error().unwrap().code, 9001);
        assert!(host.is_retryable());
    }

    /// Serialized IM clients retain their existing numeric diagnostics.
    #[test]
    fn legacy_im_response_preserves_codes_that_differ_from_host_codes() {
        for (error, host_code, im_code) in [
            (SdkError::Validation("invalid input".into()), 4001, 5000),
            (SdkError::Parse("invalid response".into()), 9001, 8000),
            (
                SdkError::SerializationError("invalid payload".into()),
                9000,
                8400,
            ),
            (SdkError::StorageError("database locked".into()), 6000, 9050),
        ] {
            assert_eq!(error.error_code(), host_code);
            let response: ErrorResponse = error.into();
            assert_eq!(response.code, im_code);
        }
    }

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
            crate::SdkError::operation_cancelled().error_type(),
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
        assert!(matches!(
            err,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::NetworkError(_),
                ..
            }
        ));

        let err = SdkError::validation("test");
        assert!(matches!(
            err,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::Validation(_),
                ..
            }
        ));
    }
}
