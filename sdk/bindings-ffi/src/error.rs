//! Error handling for FFI layer
//!
//! This module provides error type conversions between the core SDK
//! and the UniFFI-exposed error types.

use mp_sdk_core::{error::SdkError as CoreSdkError, SdkErrorRecord};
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

/// Canonical error data transferred to native SDK callers.
#[derive(Clone, PartialEq, Eq)]
pub struct PlatformRequestFailure {
    /// Numeric catalog code.
    pub code: i32,
    /// Localization key supplied by the platform or the catalog.
    pub error_key: String,
    /// Server message for display.
    pub display_message: String,
    /// Identifier used to correlate the failed request with server logs.
    pub request_id: Option<String>,
    /// Catalog retryable flag, separate from replay safety.
    pub retryable: bool,
    /// Structured platform details serialized as JSON.
    pub details_json: Option<String>,
    /// Catalog recovery behavior, R0 through R4.
    pub retry_class: String,
}

impl std::fmt::Debug for PlatformRequestFailure {
    /// Reports error classification without printing response contents.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PlatformRequestFailure")
            .field("code", &self.code)
            .field("retry_class", &self.retry_class)
            .finish_non_exhaustive()
    }
}

impl From<SdkErrorRecord> for PlatformRequestFailure {
    /// Copies the SDK error fields into the native transport record.
    fn from(record: SdkErrorRecord) -> Self {
        Self {
            code: record.code,
            error_key: record.error_key,
            display_message: record.message,
            request_id: record.request_id,
            retryable: record.retryable,
            details_json: record.details.map(|details| details.to_string()),
            retry_class: record.retry_class.as_str().into(),
        }
    }
}

// Keep the Rust constructors, native case names and default records tied together.
macro_rules! sdk_errors {
    ($($variant:ident, $constructor:ident, $code:literal, $message:literal;)*) => {
        /// Native SDK error with a classified case and the canonical error record.
        #[derive(Debug, Clone, thiserror::Error)]
        pub enum SdkError {
            $(
                #[doc = $message]
                #[error($message)]
                $variant { failure: PlatformRequestFailure },
            )*
        }

        pub(crate) enum SdkErrorKind {
            $($variant,)*
        }

        impl SdkErrorKind {
            /// Keeps core error data when a compatibility entry point chooses its case.
            pub(crate) fn with_core_error(self, error: CoreSdkError) -> SdkError {
                self.with_record(SdkErrorRecord::from(error).into())
            }

            /// Pairs the native error case with its transport record.
            fn with_record(self, failure: PlatformRequestFailure) -> SdkError {
                match self {
                    $(Self::$variant => SdkError::$variant { failure },)*
                }
            }
        }

        impl SdkError {
            /// Returns the same failure data used by the other SDK bindings.
            pub fn failure(&self) -> &PlatformRequestFailure {
                match self {
                    $(Self::$variant { failure } => failure,)*
                }
            }

            $(
                #[doc = concat!("Creates a local native error for this category. ", $message)]
                pub fn $constructor() -> Self {
                    let mut failure = SdkErrorRecord::from_code($code);
                    if $code == 1000 || $code == 500 || $code == 501 {
                        failure.message = $message.into();
                    }
                    SdkErrorKind::$variant.with_record(failure.into())
                }
            )*
        }
    }
}

sdk_errors! {
    NetworkError, network_error, 9001, "Network error";
    AuthenticationError, authentication_error, 1000, "Authentication error";
    FileOperationError, file_operation_error, 1000, "File operation error";
    InvalidInput, invalid_input, 1001, "Invalid input";
    OperationCancelled, operation_cancelled, 9003, "Operation cancelled";
    StorageError, storage_error, 9020, "Storage error";
    NotInitialized, not_initialized, 9010, "SDK not initialized";
    ConfigurationError, configuration_error, 1000, "Configuration error";
    SerializationError, serialization_error, 1000, "Serialization error";
    Timeout, timeout, 9002, "Operation timed out";
    PermissionDenied, permission_denied, 1103, "Permission denied";
    NotFound, not_found, 1002, "Resource not found";
    AlreadyExists, already_exists, 1000, "Resource already exists";
    Internal, internal, 1000, "Internal error";
    Unknown, unknown, 1000, "Unknown error";
    ApiError, api_error, 500, "Backend API error";
    ApiError501, api_error501, 501, "Backend API error: 501";
    RateLimitExceeded, rate_limit_exceeded, 1005, "Rate limit exceeded";
    QuotaExceeded, quota_exceeded, 1000, "Quota exceeded";
    ServiceUnavailable, service_unavailable, 1000, "Service unavailable";
    MaintenanceMode, maintenance_mode, 1000, "Maintenance mode";
    VersionMismatch, version_mismatch, 1000, "Version mismatch";
    FeatureNotSupported, feature_not_supported, 9012, "Feature not supported";
    CryptographicError, cryptographic_error, 1000, "Cryptographic error";
    DatabaseError, database_error, 9020, "Database error";
    NetworkConnectivityError, network_connectivity_error, 9001, "Network connectivity error";
    CertificateError, certificate_error, 1000, "Certificate error";
}

impl From<CoreSdkError> for SdkError {
    fn from(error: CoreSdkError) -> Self {
        set_last_error_detail(error.to_string());
        let kind = match &error.diagnostic {
            mp_sdk_core::SdkErrorKind::NetworkError(_)
            | mp_sdk_core::SdkErrorKind::Network(_)
            | mp_sdk_core::SdkErrorKind::ConnectionError(_)
            | mp_sdk_core::SdkErrorKind::NotConnected(_) => SdkErrorKind::NetworkError,
            mp_sdk_core::SdkErrorKind::AuthenticationError(_)
            | mp_sdk_core::SdkErrorKind::Auth(_)
            | mp_sdk_core::SdkErrorKind::TenantIsolationViolation => {
                SdkErrorKind::AuthenticationError
            }
            mp_sdk_core::SdkErrorKind::FileOperationError(_) | mp_sdk_core::SdkErrorKind::Io(_) => {
                SdkErrorKind::FileOperationError
            }
            mp_sdk_core::SdkErrorKind::InvalidInput(_) => SdkErrorKind::InvalidInput,
            mp_sdk_core::SdkErrorKind::Validation(_) => SdkErrorKind::InvalidInput,
            mp_sdk_core::SdkErrorKind::OperationCancelled => SdkErrorKind::OperationCancelled,
            mp_sdk_core::SdkErrorKind::StorageError(_) => SdkErrorKind::StorageError,
            mp_sdk_core::SdkErrorKind::DatabaseError(_)
            | mp_sdk_core::SdkErrorKind::MigrationError { .. } => SdkErrorKind::DatabaseError,
            mp_sdk_core::SdkErrorKind::NotInitialized => SdkErrorKind::NotInitialized,
            mp_sdk_core::SdkErrorKind::ConfigurationError(_)
            | mp_sdk_core::SdkErrorKind::Config(_) => SdkErrorKind::ConfigurationError,
            mp_sdk_core::SdkErrorKind::SerializationError(_)
            | mp_sdk_core::SdkErrorKind::Serialization(_) => SdkErrorKind::SerializationError,
            mp_sdk_core::SdkErrorKind::Parse(_) => SdkErrorKind::SerializationError,
            mp_sdk_core::SdkErrorKind::Api { code: 501, .. } => SdkErrorKind::ApiError501,
            mp_sdk_core::SdkErrorKind::Platform if error.code == 501 => SdkErrorKind::ApiError501,
            mp_sdk_core::SdkErrorKind::Api { .. } | mp_sdk_core::SdkErrorKind::Platform => {
                SdkErrorKind::ApiError
            }
            mp_sdk_core::SdkErrorKind::Timeout | mp_sdk_core::SdkErrorKind::RpcTimeout => {
                SdkErrorKind::Timeout
            }
            mp_sdk_core::SdkErrorKind::PermissionDenied(_) => SdkErrorKind::PermissionDenied,
            mp_sdk_core::SdkErrorKind::NotFound(_) => SdkErrorKind::NotFound,
            mp_sdk_core::SdkErrorKind::AlreadyExists(_)
            | mp_sdk_core::SdkErrorKind::AlreadyInitialized => SdkErrorKind::AlreadyExists,
            mp_sdk_core::SdkErrorKind::Internal(_)
            | mp_sdk_core::SdkErrorKind::InternalError(_)
            | mp_sdk_core::SdkErrorKind::MessageError(_) => SdkErrorKind::Internal,
            mp_sdk_core::SdkErrorKind::Crypto(_) => SdkErrorKind::CryptographicError,
            mp_sdk_core::SdkErrorKind::FeatureNotAvailable(_) => SdkErrorKind::FeatureNotSupported,
            mp_sdk_core::SdkErrorKind::QuotaExceeded { .. } => SdkErrorKind::QuotaExceeded,
            mp_sdk_core::SdkErrorKind::Unknown(_) => SdkErrorKind::Unknown,
        };
        kind.with_core_error(error)
    }
}

impl From<SdkError> for CoreSdkError {
    fn from(error: SdkError) -> Self {
        match error {
            SdkError::NetworkError { .. } => {
                CoreSdkError::NetworkError("Network error".to_string())
            }
            SdkError::AuthenticationError { .. } => {
                CoreSdkError::AuthenticationError("Authentication error".to_string())
            }
            SdkError::FileOperationError { .. } => {
                CoreSdkError::FileOperationError("File operation error".to_string())
            }
            SdkError::InvalidInput { .. } => {
                CoreSdkError::InvalidInput("Invalid input".to_string())
            }
            SdkError::OperationCancelled { .. } => mp_sdk_core::SdkError::operation_cancelled(),
            SdkError::StorageError { .. } => {
                CoreSdkError::StorageError("Storage error".to_string())
            }
            SdkError::NotInitialized { .. } => mp_sdk_core::SdkError::not_initialized(),
            SdkError::ConfigurationError { .. } => {
                CoreSdkError::ConfigurationError("Configuration error".to_string())
            }
            SdkError::SerializationError { .. } => {
                CoreSdkError::SerializationError("Serialization error".to_string())
            }
            SdkError::Timeout { .. } => mp_sdk_core::SdkError::timeout(),
            SdkError::PermissionDenied { .. } => {
                CoreSdkError::PermissionDenied("Permission denied".to_string())
            }
            SdkError::NotFound { .. } => CoreSdkError::NotFound("Resource not found".to_string()),
            SdkError::AlreadyExists { .. } => {
                CoreSdkError::AlreadyExists("Resource already exists".to_string())
            }
            SdkError::Internal { .. } => CoreSdkError::Internal("Internal error".to_string()),
            SdkError::Unknown { .. } => CoreSdkError::Unknown("Unknown error".to_string()),
            SdkError::ApiError { failure } => {
                mp_sdk_core::SdkError::api_failure(failure.code, failure.display_message)
            }
            SdkError::ApiError501 { .. } => {
                mp_sdk_core::SdkError::api_failure(501, "Backend API error: 501".to_string())
            }
            // Map additional error types to appropriate core errors
            SdkError::RateLimitExceeded { .. } => {
                CoreSdkError::NetworkError("Rate limit exceeded".to_string())
            }
            SdkError::QuotaExceeded { .. } => {
                CoreSdkError::PermissionDenied("Quota exceeded".to_string())
            }
            SdkError::ServiceUnavailable { .. } => {
                CoreSdkError::NetworkError("Service unavailable".to_string())
            }
            SdkError::MaintenanceMode { .. } => {
                CoreSdkError::NetworkError("Maintenance mode".to_string())
            }
            SdkError::VersionMismatch { .. } => {
                CoreSdkError::ConfigurationError("Version mismatch".to_string())
            }
            SdkError::FeatureNotSupported { .. } => {
                CoreSdkError::InvalidInput("Feature not supported".to_string())
            }
            SdkError::CryptographicError { .. } => {
                CoreSdkError::Internal("Cryptographic error".to_string())
            }
            SdkError::DatabaseError { .. } => {
                CoreSdkError::StorageError("Database error".to_string())
            }
            SdkError::NetworkConnectivityError { .. } => {
                CoreSdkError::NetworkError("Network connectivity error".to_string())
            }
            SdkError::CertificateError { .. } => {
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

    /// The default UniFFI error carries a platform correlation ID through its wire encoding.
    #[test]
    fn generic_error_lowers_the_platform_request_id() {
        let mut record = mp_sdk_core::SdkErrorRecord::from_code(1206);
        let request_id = "generic-native-device-limit";
        record.message = "device limit fixture".into();
        record.request_id = Some(request_id.into());
        record.details = Some(serde_json::json!({"limit": 7}));
        let expected = PlatformRequestFailure::from(record.clone());
        let error = SdkError::from(CoreSdkError::Platform(Box::new(record)));
        let mut wire = Vec::new();
        <SdkError as uniffi::Lower<crate::UniFfiTag>>::write(error, &mut wire);
        assert!(
            wire.windows(request_id.len())
                .any(|window| window == request_id.as_bytes()),
            "generic UniFFI error omitted the platform request ID",
        );
        let decoded =
            <SdkError as uniffi::Lift<crate::UniFfiTag>>::try_read(&mut wire.as_slice()).unwrap();
        assert!(matches!(decoded, SdkError::ApiError { .. }));
        assert_eq!(decoded.failure(), &expected);
    }

    #[test]
    fn test_error_conversion_from_core() {
        let core_error = CoreSdkError::network("Connection failed");
        let ffi_error = SdkError::from(core_error);

        match ffi_error {
            SdkError::NetworkError { .. } => {
                // Success - error type matches
            }
            _ => panic!("Wrong error type"),
        }
    }

    #[test]
    fn test_error_conversion_to_core() {
        let ffi_error = SdkError::authentication_error();
        let core_error = CoreSdkError::from(ffi_error);

        match core_error {
            mp_sdk_core::SdkError {
                diagnostic: mp_sdk_core::SdkErrorKind::AuthenticationError(msg),
                ..
            } => {
                assert_eq!(msg, "Authentication error");
            }
            _ => panic!("Wrong error type"),
        }
    }

    #[test]
    fn test_convert_result() {
        let core_result: mp_sdk_core::SdkResult<String> = Err(mp_sdk_core::SdkError::timeout());
        let ffi_result = convert_result(core_result);

        assert!(ffi_result.is_err());
        match ffi_result.unwrap_err() {
            SdkError::Timeout { .. } => {}
            _ => panic!("Wrong error type"),
        }
    }
}
