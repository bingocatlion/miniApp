//! Error handling for FFI layer
//!
//! This module provides error type conversions between the core SDK
//! and the UniFFI-exposed error types.

use mp_sdk_core::error::SdkError as CoreSdkError;
use std::cell::RefCell;

thread_local! {
    static LAST_ERROR_DETAIL: RefCell<Option<String>> = const { RefCell::new(None) };
}

#[cfg(feature = "im")]
pub(crate) fn clear_last_error_detail() {
    LAST_ERROR_DETAIL.with(|detail| {
        *detail.borrow_mut() = None;
    });
}

pub(crate) fn set_last_error_detail(message: impl Into<String>) {
    LAST_ERROR_DETAIL.with(|detail| {
        *detail.borrow_mut() = Some(message.into());
    });
}

#[cfg(feature = "im")]
pub(crate) fn last_error_detail() -> Option<String> {
    LAST_ERROR_DETAIL.with(|detail| detail.borrow().clone())
}

/// FFI-exposed error type that matches the UDL definition
#[derive(Debug, Clone, thiserror::Error)]
pub enum SdkError {
    #[error("Network error")]
    NetworkError,

    #[error("Authentication error")]
    AuthenticationError,

    #[error("File operation error")]
    FileOperationError,

    #[error("Invalid input")]
    InvalidInput,

    #[error("Operation cancelled")]
    OperationCancelled,

    #[error("Storage error")]
    StorageError,

    #[error("SDK not initialized")]
    NotInitialized,

    #[error("Configuration error")]
    ConfigurationError,

    #[error("Serialization error")]
    SerializationError,

    #[error("Operation timed out")]
    Timeout,

    #[error("Permission denied")]
    PermissionDenied,

    #[error("Resource not found")]
    NotFound,

    #[error("Resource already exists")]
    AlreadyExists,

    #[error("Internal error")]
    Internal,

    #[error("Unknown error")]
    Unknown,

    #[error("Backend API error")]
    ApiError,

    #[error("Backend API error: 501")]
    ApiError501,

    #[error("Rate limit exceeded")]
    RateLimitExceeded,

    #[error("Quota exceeded")]
    QuotaExceeded,

    #[error("Service unavailable")]
    ServiceUnavailable,

    #[error("Maintenance mode")]
    MaintenanceMode,

    #[error("Version mismatch")]
    VersionMismatch,

    #[error("Feature not supported")]
    FeatureNotSupported,

    #[error("Cryptographic error")]
    CryptographicError,

    #[error("Database error")]
    DatabaseError,

    #[error("Network connectivity error")]
    NetworkConnectivityError,

    #[error("Certificate error")]
    CertificateError,
}

impl From<CoreSdkError> for SdkError {
    fn from(error: CoreSdkError) -> Self {
        set_last_error_detail(error.to_string());
        match error {
            CoreSdkError::NetworkError(_)
            | CoreSdkError::Network(_)
            | CoreSdkError::ConnectionError(_)
            | CoreSdkError::NotConnected(_) => SdkError::NetworkError,
            CoreSdkError::AuthenticationError(_)
            | CoreSdkError::Auth(_)
            | CoreSdkError::TenantIsolationViolation => SdkError::AuthenticationError,
            CoreSdkError::FileOperationError(_) | CoreSdkError::Io(_) => {
                SdkError::FileOperationError
            }
            CoreSdkError::InvalidInput(_) => SdkError::InvalidInput,
            CoreSdkError::Validation(_) => SdkError::InvalidInput,
            CoreSdkError::OperationCancelled => SdkError::OperationCancelled,
            CoreSdkError::StorageError(_) => SdkError::StorageError,
            CoreSdkError::DatabaseError(_) | CoreSdkError::MigrationError { .. } => {
                SdkError::DatabaseError
            }
            CoreSdkError::NotInitialized => SdkError::NotInitialized,
            CoreSdkError::ConfigurationError(_) | CoreSdkError::Config(_) => {
                SdkError::ConfigurationError
            }
            CoreSdkError::SerializationError(_) | CoreSdkError::Serialization(_) => {
                SdkError::SerializationError
            }
            CoreSdkError::Parse(_) => SdkError::SerializationError,
            CoreSdkError::Api { code: 501, .. } => SdkError::ApiError501,
            CoreSdkError::Platform(error) if error.code == 501 => SdkError::ApiError501,
            CoreSdkError::Api { .. } | CoreSdkError::Platform(_) => SdkError::ApiError,
            CoreSdkError::Timeout | CoreSdkError::RpcTimeout => SdkError::Timeout,
            CoreSdkError::PermissionDenied(_) => SdkError::PermissionDenied,
            CoreSdkError::NotFound(_) => SdkError::NotFound,
            CoreSdkError::AlreadyExists(_) | CoreSdkError::AlreadyInitialized => {
                SdkError::AlreadyExists
            }
            CoreSdkError::Internal(_)
            | CoreSdkError::InternalError(_)
            | CoreSdkError::MessageError(_) => SdkError::Internal,
            CoreSdkError::Crypto(_) => SdkError::CryptographicError,
            CoreSdkError::FeatureNotAvailable(_) => SdkError::FeatureNotSupported,
            CoreSdkError::QuotaExceeded { .. } => SdkError::QuotaExceeded,
            CoreSdkError::Unknown(_) => SdkError::Unknown,
        }
    }
}

impl From<SdkError> for CoreSdkError {
    fn from(error: SdkError) -> Self {
        match error {
            SdkError::NetworkError => CoreSdkError::NetworkError("Network error".to_string()),
            SdkError::AuthenticationError => {
                CoreSdkError::AuthenticationError("Authentication error".to_string())
            }
            SdkError::FileOperationError => {
                CoreSdkError::FileOperationError("File operation error".to_string())
            }
            SdkError::InvalidInput => CoreSdkError::InvalidInput("Invalid input".to_string()),
            SdkError::OperationCancelled => CoreSdkError::OperationCancelled,
            SdkError::StorageError => CoreSdkError::StorageError("Storage error".to_string()),
            SdkError::NotInitialized => CoreSdkError::NotInitialized,
            SdkError::ConfigurationError => {
                CoreSdkError::ConfigurationError("Configuration error".to_string())
            }
            SdkError::SerializationError => {
                CoreSdkError::SerializationError("Serialization error".to_string())
            }
            SdkError::Timeout => CoreSdkError::Timeout,
            SdkError::PermissionDenied => {
                CoreSdkError::PermissionDenied("Permission denied".to_string())
            }
            SdkError::NotFound => CoreSdkError::NotFound("Resource not found".to_string()),
            SdkError::AlreadyExists => {
                CoreSdkError::AlreadyExists("Resource already exists".to_string())
            }
            SdkError::Internal => CoreSdkError::Internal("Internal error".to_string()),
            SdkError::Unknown => CoreSdkError::Unknown("Unknown error".to_string()),
            SdkError::ApiError => CoreSdkError::Api {
                code: 500,
                message: "Backend API error".to_string(),
            },
            SdkError::ApiError501 => CoreSdkError::Api {
                code: 501,
                message: "Backend API error: 501".to_string(),
            },
            // Map additional error types to appropriate core errors
            SdkError::RateLimitExceeded => {
                CoreSdkError::NetworkError("Rate limit exceeded".to_string())
            }
            SdkError::QuotaExceeded => CoreSdkError::PermissionDenied("Quota exceeded".to_string()),
            SdkError::ServiceUnavailable => {
                CoreSdkError::NetworkError("Service unavailable".to_string())
            }
            SdkError::MaintenanceMode => CoreSdkError::NetworkError("Maintenance mode".to_string()),
            SdkError::VersionMismatch => {
                CoreSdkError::ConfigurationError("Version mismatch".to_string())
            }
            SdkError::FeatureNotSupported => {
                CoreSdkError::InvalidInput("Feature not supported".to_string())
            }
            SdkError::CryptographicError => {
                CoreSdkError::Internal("Cryptographic error".to_string())
            }
            SdkError::DatabaseError => CoreSdkError::StorageError("Database error".to_string()),
            SdkError::NetworkConnectivityError => {
                CoreSdkError::NetworkError("Network connectivity error".to_string())
            }
            SdkError::CertificateError => {
                CoreSdkError::NetworkError("Certificate error".to_string())
            }
        }
    }
}

/// Result type for FFI operations
pub type FfiResult<T> = Result<T, SdkError>;

/// Convert a core SDK result to an FFI result
pub fn convert_result<T>(result: mp_sdk_core::SdkResult<T>) -> FfiResult<T> {
    result.map_err(SdkError::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_error_conversion_from_core() {
        let core_error = CoreSdkError::network("Connection failed");
        let ffi_error = SdkError::from(core_error);

        match ffi_error {
            SdkError::NetworkError => {
                // Success - error type matches
            }
            _ => panic!("Wrong error type"),
        }
    }

    #[test]
    fn test_error_conversion_to_core() {
        let ffi_error = SdkError::AuthenticationError;
        let core_error = CoreSdkError::from(ffi_error);

        match core_error {
            CoreSdkError::AuthenticationError(msg) => {
                assert_eq!(msg, "Authentication error");
            }
            _ => panic!("Wrong error type"),
        }
    }

    #[test]
    fn test_convert_result() {
        let core_result: mp_sdk_core::SdkResult<String> = Err(CoreSdkError::Timeout);
        let ffi_result = convert_result(core_result);

        assert!(ffi_result.is_err());
        match ffi_result.unwrap_err() {
            SdkError::Timeout => {}
            _ => panic!("Wrong error type"),
        }
    }
}
