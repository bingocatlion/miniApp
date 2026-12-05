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
        Just(mp_sdk_core::SdkError::operation_cancelled()),
        short_message().prop_map(CoreSdkError::StorageError),
        Just(mp_sdk_core::SdkError::not_initialized()),
        short_message().prop_map(CoreSdkError::ConfigurationError),
        short_message().prop_map(CoreSdkError::SerializationError),
        Just(mp_sdk_core::SdkError::timeout()),
        short_message().prop_map(CoreSdkError::PermissionDenied),
        short_message().prop_map(CoreSdkError::NotFound),
        short_message().prop_map(CoreSdkError::AlreadyExists),
        short_message().prop_map(CoreSdkError::Internal),
        short_message().prop_map(CoreSdkError::Unknown),
        (0i32..=999i32, short_message())
            .prop_map(|(code, message)| mp_sdk_core::SdkError::api_failure(code, message)),
    ]
}

fn ffi_error_strategy() -> impl Strategy<Value = SdkError> {
    prop_oneof![
        Just(SdkError::network_error()),
        Just(SdkError::authentication_error()),
        Just(SdkError::file_operation_error()),
        Just(SdkError::invalid_input()),
        Just(SdkError::operation_cancelled()),
        Just(SdkError::storage_error()),
        Just(SdkError::not_initialized()),
        Just(SdkError::configuration_error()),
        Just(SdkError::serialization_error()),
        Just(SdkError::timeout()),
        Just(SdkError::permission_denied()),
        Just(SdkError::not_found()),
        Just(SdkError::already_exists()),
        Just(SdkError::internal()),
        Just(SdkError::unknown()),
        Just(SdkError::api_error()),
        Just(SdkError::api_error501()),
        Just(SdkError::rate_limit_exceeded()),
        Just(SdkError::quota_exceeded()),
        Just(SdkError::service_unavailable()),
        Just(SdkError::maintenance_mode()),
        Just(SdkError::version_mismatch()),
        Just(SdkError::feature_not_supported()),
        Just(SdkError::cryptographic_error()),
        Just(SdkError::database_error()),
        Just(SdkError::network_connectivity_error()),
        Just(SdkError::certificate_error()),
    ]
}

fn expected_roundtrip_variant(error: &SdkError) -> SdkError {
    match error {
        SdkError::RateLimitExceeded { .. } => SdkError::network_error(),
        SdkError::QuotaExceeded { .. } => SdkError::permission_denied(),
        SdkError::ServiceUnavailable { .. } => SdkError::network_error(),
        SdkError::MaintenanceMode { .. } => SdkError::network_error(),
        SdkError::VersionMismatch { .. } => SdkError::configuration_error(),
        SdkError::FeatureNotSupported { .. } => SdkError::invalid_input(),
        SdkError::CryptographicError { .. } => SdkError::internal(),
        SdkError::DatabaseError { .. } => SdkError::storage_error(),
        SdkError::NetworkConnectivityError { .. } => SdkError::network_error(),
        SdkError::CertificateError { .. } => SdkError::network_error(),
        SdkError::NetworkError { .. } => SdkError::network_error(),
        SdkError::AuthenticationError { .. } => SdkError::authentication_error(),
        SdkError::FileOperationError { .. } => SdkError::file_operation_error(),
        SdkError::InvalidInput { .. } => SdkError::invalid_input(),
        SdkError::OperationCancelled { .. } => SdkError::operation_cancelled(),
        SdkError::StorageError { .. } => SdkError::storage_error(),
        SdkError::NotInitialized { .. } => SdkError::not_initialized(),
        SdkError::ConfigurationError { .. } => SdkError::configuration_error(),
        SdkError::SerializationError { .. } => SdkError::serialization_error(),
        SdkError::Timeout { .. } => SdkError::timeout(),
        SdkError::PermissionDenied { .. } => SdkError::permission_denied(),
        SdkError::NotFound { .. } => SdkError::not_found(),
        SdkError::AlreadyExists { .. } => SdkError::already_exists(),
        SdkError::Internal { .. } => SdkError::internal(),
        SdkError::Unknown { .. } => SdkError::unknown(),
        SdkError::ApiError { .. } => SdkError::api_error(),
        SdkError::ApiError501 { .. } => SdkError::api_error501(),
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
            std::mem::discriminant(&core_error.diagnostic),
            std::mem::discriminant(&round_trip.diagnostic),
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
