//! Property-based tests for FFI error handling.
//!
//! These tests verify that error conversions are consistent between the
//! core SDK and the FFI layer.

use crate::error::SdkError;
use mp_sdk_core::error::SdkError as CoreSdkError;
use proptest::prelude::*;

fn short_message() -> impl Strategy<Value = String> {
    prop::string::string_regex("[a-zA-Z0-9 _\\-.,]{0,40}").expect("Valid error message regex")
}

fn core_error_strategy() -> impl Strategy<Value = CoreSdkError> {
    prop_oneof![
        short_message().prop_map(CoreSdkError::NetworkError),
        short_message().prop_map(CoreSdkError::AuthenticationError),
        short_message().prop_map(CoreSdkError::FileOperationError),
        short_message().prop_map(CoreSdkError::InvalidInput),
        Just(CoreSdkError::OperationCancelled),
        short_message().prop_map(CoreSdkError::StorageError),
        Just(CoreSdkError::NotInitialized),
        short_message().prop_map(CoreSdkError::ConfigurationError),
        short_message().prop_map(CoreSdkError::SerializationError),
        Just(CoreSdkError::Timeout),
        short_message().prop_map(CoreSdkError::PermissionDenied),
        short_message().prop_map(CoreSdkError::NotFound),
        short_message().prop_map(CoreSdkError::AlreadyExists),
        short_message().prop_map(CoreSdkError::Internal),
        short_message().prop_map(CoreSdkError::Unknown),
        (0i32..=999i32, short_message())
            .prop_map(|(code, message)| CoreSdkError::Api { code, message }),
    ]
}

fn ffi_error_strategy() -> impl Strategy<Value = SdkError> {
    prop_oneof![
        Just(SdkError::NetworkError),
        Just(SdkError::AuthenticationError),
        Just(SdkError::FileOperationError),
        Just(SdkError::InvalidInput),
        Just(SdkError::OperationCancelled),
        Just(SdkError::StorageError),
        Just(SdkError::NotInitialized),
        Just(SdkError::ConfigurationError),
        Just(SdkError::SerializationError),
        Just(SdkError::Timeout),
        Just(SdkError::PermissionDenied),
        Just(SdkError::NotFound),
        Just(SdkError::AlreadyExists),
        Just(SdkError::Internal),
        Just(SdkError::Unknown),
        Just(SdkError::ApiError),
        Just(SdkError::ApiError501),
        Just(SdkError::RateLimitExceeded),
        Just(SdkError::QuotaExceeded),
        Just(SdkError::ServiceUnavailable),
        Just(SdkError::MaintenanceMode),
        Just(SdkError::VersionMismatch),
        Just(SdkError::FeatureNotSupported),
        Just(SdkError::CryptographicError),
        Just(SdkError::DatabaseError),
        Just(SdkError::NetworkConnectivityError),
        Just(SdkError::CertificateError),
    ]
}

fn expected_roundtrip_variant(error: &SdkError) -> SdkError {
    match error {
        SdkError::RateLimitExceeded => SdkError::NetworkError,
        SdkError::QuotaExceeded => SdkError::PermissionDenied,
        SdkError::ServiceUnavailable => SdkError::NetworkError,
        SdkError::MaintenanceMode => SdkError::NetworkError,
        SdkError::VersionMismatch => SdkError::ConfigurationError,
        SdkError::FeatureNotSupported => SdkError::InvalidInput,
        SdkError::CryptographicError => SdkError::Internal,
        SdkError::DatabaseError => SdkError::StorageError,
        SdkError::NetworkConnectivityError => SdkError::NetworkError,
        SdkError::CertificateError => SdkError::NetworkError,
        SdkError::NetworkError => SdkError::NetworkError,
        SdkError::AuthenticationError => SdkError::AuthenticationError,
        SdkError::FileOperationError => SdkError::FileOperationError,
        SdkError::InvalidInput => SdkError::InvalidInput,
        SdkError::OperationCancelled => SdkError::OperationCancelled,
        SdkError::StorageError => SdkError::StorageError,
        SdkError::NotInitialized => SdkError::NotInitialized,
        SdkError::ConfigurationError => SdkError::ConfigurationError,
        SdkError::SerializationError => SdkError::SerializationError,
        SdkError::Timeout => SdkError::Timeout,
        SdkError::PermissionDenied => SdkError::PermissionDenied,
        SdkError::NotFound => SdkError::NotFound,
        SdkError::AlreadyExists => SdkError::AlreadyExists,
        SdkError::Internal => SdkError::Internal,
        SdkError::Unknown => SdkError::Unknown,
        SdkError::ApiError => SdkError::ApiError,
        SdkError::ApiError501 => SdkError::ApiError501,
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    /// **Property 4: Error handling consistency**
    /// **Validates: Requirements 8.1, 8.2**
    ///
    /// For any core error condition, converting to FFI and back should preserve
    /// the error category (variant).
    #[test]
    fn property_core_error_round_trip_consistency(
        core_error in core_error_strategy(),
    ) {
        let ffi_error = SdkError::from(core_error.clone());
        let round_trip = CoreSdkError::from(ffi_error);

        prop_assert_eq!(
            std::mem::discriminant(&core_error),
            std::mem::discriminant(&round_trip),
            "Core error variant should be preserved after FFI round-trip"
        );
    }

    /// **Property: FFI error round-trip normalization**
    /// **Validates: Requirements 8.1, 8.2**
    ///
    /// Extended FFI error variants map to canonical core errors; the
    /// round-trip should normalize to the expected canonical variant.
    #[test]
    fn property_ffi_error_round_trip_normalization(
        ffi_error in ffi_error_strategy(),
    ) {
        let expected = expected_roundtrip_variant(&ffi_error);
        let core_error = CoreSdkError::from(ffi_error);
        let round_trip = SdkError::from(core_error);

        prop_assert_eq!(
            std::mem::discriminant(&expected),
            std::mem::discriminant(&round_trip),
            "FFI error round-trip should normalize to expected variant"
        );
    }
}
