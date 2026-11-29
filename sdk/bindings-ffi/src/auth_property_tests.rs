//! Property-based tests for authentication functionality
//!
//! This module contains property-based tests that validate authentication behavior
//! across different inputs and scenarios using the proptest framework.

use crate::async_property_test::run_property;
use crate::auth::AuthManager;
use crate::helpers::AuthStatus;
use proptest::prelude::*;

/// Generate valid usernames for testing
fn valid_username() -> impl Strategy<Value = String> {
    prop::string::string_regex("[a-zA-Z0-9_]{3,50}").expect("Valid username regex")
}

/// Generate valid passwords for testing
fn valid_password() -> impl Strategy<Value = String> {
    prop::string::string_regex("[a-zA-Z0-9!@#$%^&*()_+\\-=\\[\\]{}|;':\",./<>?]{8,100}")
        .expect("Valid password regex")
}

/// Generate valid API endpoints for testing
fn valid_api_endpoint() -> impl Strategy<Value = String> {
    prop::string::string_regex("https://[a-zA-Z0-9\\-\\.]+\\.[a-zA-Z]{2,}")
        .expect("Valid API endpoint regex")
}

/// Generate valid credentials for testing
fn valid_credentials() -> impl Strategy<Value = (String, String)> {
    (valid_username(), valid_password())
}

/// Generate invalid usernames (empty or whitespace-only)
fn invalid_username() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("".to_string()),
        Just("   ".to_string()),
        Just("\t".to_string()),
        Just("\n".to_string()),
    ]
}

/// Generate invalid passwords (empty only)
fn invalid_password() -> impl Strategy<Value = String> {
    Just("".to_string())
}

/// **Property 1: Authentication state consistency**
/// **Validates: Requirements 1.5**
///
/// Valid credentials alone leave a fresh manager unauthenticated across repeated reads.
#[tokio::test]
async fn test_authentication_state_consistency() {
    run_property(
        || (valid_api_endpoint(), valid_credentials()),
        file!(),
        concat!(module_path!(), "::test_authentication_state_consistency"),
        |(api_endpoint, (username, password))| async move {
            // Create authentication manager
            let auth_manager =
                AuthManager::new(api_endpoint).expect("Failed to create auth manager");

            // Initially should not be authenticated
            prop_assert!(!auth_manager.is_authenticated().await);
            prop_assert_eq!(
                auth_manager.get_auth_status().await,
                AuthStatus::NotAuthenticated
            );
            prop_assert!(auth_manager.get_access_token().await.is_none());

            // Note: Since we don't have a real backend, we can't test actual login
            // but we can test the validation and state consistency logic

            // Test credential validation
            let validation_result =
                auth_manager.validate_credentials(username.clone(), password.clone());
            prop_assert!(
                validation_result.is_ok(),
                "Valid credentials should pass validation"
            );

            // Test that authentication state remains consistent across multiple checks
            for _ in 0..10 {
                prop_assert!(
                    !auth_manager.is_authenticated().await,
                    "Authentication state should remain consistent across multiple checks"
                );
                prop_assert_eq!(
                    auth_manager.get_auth_status().await,
                    AuthStatus::NotAuthenticated,
                    "Auth status should remain NotAuthenticated across multiple checks"
                );
                prop_assert!(
                    auth_manager.get_access_token().await.is_none(),
                    "Access token should remain None across multiple checks"
                );
            }
            Ok(())
        },
    )
    .await;
}

/// **Property 2: Invalid credentials should be rejected consistently**
/// **Validates: Requirements 1.5, 14.1**
///
/// Invalid credentials should always be rejected by validation,
/// regardless of the specific invalid values.
#[tokio::test]
async fn test_invalid_credentials_rejection() {
    run_property(
        || (valid_api_endpoint(), invalid_username(), invalid_password()),
        file!(),
        concat!(module_path!(), "::test_invalid_credentials_rejection"),
        |(api_endpoint, invalid_username, invalid_password)| async move {
            let auth_manager =
                AuthManager::new(api_endpoint).expect("Failed to create auth manager");

            // Test empty username
            let result =
                auth_manager.validate_credentials(invalid_username, "validpass123".to_string());
            prop_assert!(result.is_err(), "Empty username should be rejected");

            // Test empty password
            let result =
                auth_manager.validate_credentials("validuser".to_string(), invalid_password);
            prop_assert!(result.is_err(), "Empty password should be rejected");

            // Authentication state should remain unchanged
            prop_assert!(
                !auth_manager.is_authenticated().await,
                "Authentication state should not change after validation failures"
            );
            Ok(())
        },
    )
    .await;
}

/// **Property 3: Authentication manager creation consistency**
/// **Validates: Requirements 1.5**
///
/// Authentication managers should be created consistently with valid endpoints
/// and should have consistent initial state.
#[tokio::test]
async fn test_auth_manager_creation_consistency() {
    run_property(
        valid_api_endpoint,
        file!(),
        concat!(module_path!(), "::test_auth_manager_creation_consistency"),
        |api_endpoint| async move {
            let auth_manager = AuthManager::new(api_endpoint);
            prop_assert!(
                auth_manager.is_ok(),
                "Valid API endpoint should create auth manager"
            );

            let auth_manager = auth_manager.unwrap();

            // Initial state should be consistent
            prop_assert!(
                !auth_manager.is_authenticated().await,
                "New auth manager should not be authenticated"
            );
            prop_assert_eq!(
                auth_manager.get_auth_status().await,
                AuthStatus::NotAuthenticated,
                "New auth manager should have NotAuthenticated status"
            );
            prop_assert!(
                auth_manager.get_access_token().await.is_none(),
                "New auth manager should have no access token"
            );
            prop_assert!(
                auth_manager.get_refresh_token().is_none(),
                "New auth manager should have no refresh token"
            );
            prop_assert!(
                auth_manager.get_token_expiry().is_none(),
                "New auth manager should have no token expiry"
            );
            prop_assert!(
                auth_manager.is_token_expired().await,
                "New auth manager should consider token expired"
            );
            Ok(())
        },
    )
    .await;
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    /// **Property 4: Supported authentication methods consistency**
    /// **Validates: Requirements 1.5**
    ///
    /// The list of supported authentication methods should be consistent
    /// across different auth manager instances.
    #[test]
    fn test_supported_auth_methods_consistency(
        api_endpoints in prop::collection::vec(valid_api_endpoint(), 1..5)
    ) {
        let mut methods_lists = Vec::new();

        for endpoint in api_endpoints {
            let auth_manager = AuthManager::new(endpoint)
                .expect("Failed to create auth manager");
            let methods = auth_manager.get_supported_auth_methods();
            methods_lists.push(methods);
        }

        // All auth managers should support the same methods
        if methods_lists.len() > 1 {
            let first_methods = &methods_lists[0];
            for methods in &methods_lists[1..] {
                prop_assert_eq!(methods, first_methods,
                    "All auth managers should support the same authentication methods");
            }
        }

        // Should support at least password authentication
        for methods in &methods_lists {
            prop_assert!(methods.contains(&"password".to_string()),
                "All auth managers should support password authentication");
        }
    }

    /// **Property 5: Credential validation boundary testing**
    /// **Validates: Requirements 14.1**
    ///
    /// Credential validation should properly handle boundary cases
    /// like maximum length usernames and passwords.
    #[test]
    fn test_credential_validation_boundaries(
        api_endpoint in valid_api_endpoint(),
        username_length in 1usize..300usize,
        password_length in 1usize..1100usize
    ) {
        let auth_manager = AuthManager::new(api_endpoint)
            .expect("Failed to create auth manager");

        let username = "a".repeat(username_length);
        let password = "b".repeat(password_length);

        let result = auth_manager.validate_credentials(username.clone(), password.clone());

        // Should succeed for valid lengths, fail for invalid lengths
        if username.len() <= 255 && password.len() <= 1024 && !username.trim().is_empty() && !password.is_empty() {
            prop_assert!(result.is_ok(),
                "Valid length credentials should pass validation (username: {}, password: {})",
                username.len(), password.len());
        } else {
            prop_assert!(result.is_err(),
                "Invalid length credentials should fail validation (username: {}, password: {})",
                username.len(), password.len());
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn test_auth_manager_creation() {
        futures::executor::LocalPool::new().run_until(async {
            let auth_manager = AuthManager::new("https://api.example.com".to_string());
            assert!(auth_manager.is_ok());

            let auth_manager = auth_manager.unwrap();
            assert!(!auth_manager.is_authenticated().await);
            assert_eq!(
                auth_manager.get_auth_status().await,
                AuthStatus::NotAuthenticated
            );
        });
    }

    #[test]
    fn test_credential_validation() {
        let auth_manager = AuthManager::new("https://api.example.com".to_string())
            .expect("Failed to create auth manager");

        // Valid credentials
        let result =
            auth_manager.validate_credentials("testuser".to_string(), "testpass123".to_string());
        assert!(result.is_ok());

        // Invalid credentials - empty username
        let result = auth_manager.validate_credentials("".to_string(), "testpass123".to_string());
        assert!(result.is_err());

        // Invalid credentials - empty password
        let result = auth_manager.validate_credentials("testuser".to_string(), "".to_string());
        assert!(result.is_err());
    }

    #[test]
    fn test_supported_auth_methods() {
        let auth_manager = AuthManager::new("https://api.example.com".to_string())
            .expect("Failed to create auth manager");

        let methods = auth_manager.get_supported_auth_methods();
        assert!(methods.contains(&"password".to_string()));
        assert!(methods.contains(&"token".to_string()));
    }
}
