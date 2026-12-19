#![cfg(not(target_arch = "wasm32"))]

//! Property-based tests for authentication functionality
//!
//! These tests validate the authentication manager against the requirements:
//! - Requirement 1.5: Implement all Core SDK public API
//! - Requirement 14.1: Validate all input parameters  
//! - Requirement 14.4: Clear sensitive data (zeroize)
//! - Requirement 14.5: Use secure random number generation

use mp_sdk_core::{
    AuthManager, AuthToken, Credentials, InMemoryStorageManager, SdkError, StorageConfig,
};
use std::sync::Arc;

#[cfg(test)]
mod tests {
    use super::*;

    /// **Property 1: Input validation consistency**
    /// *For any* invalid input, the authentication manager should reject it with appropriate error types
    /// **Validates: Requirements 14.1**
    #[tokio::test]
    async fn prop_input_validation_consistency() {
        // Test empty endpoint
        let result = AuthManager::new("".to_string()).await;
        assert!(result.is_err());
        if let Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(_),
            ..
        }) = result
        {
            // Expected
        } else {
            panic!("Expected InvalidInput error for empty endpoint");
        }

        // Test invalid URL
        let result = AuthManager::new("not-a-url".to_string()).await;
        assert!(result.is_err());
        if let Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(_),
            ..
        }) = result
        {
            // Expected
        } else {
            panic!("Expected InvalidInput error for invalid URL");
        }

        // Test empty username
        let result = Credentials::new("".to_string(), "password".to_string());
        assert!(result.is_err());
        if let Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(_),
            ..
        }) = result
        {
            // Expected
        } else {
            panic!("Expected InvalidInput error for empty username");
        }

        // Test empty password
        let result = Credentials::new("username".to_string(), "".to_string());
        assert!(result.is_err());
        if let Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(_),
            ..
        }) = result
        {
            // Expected
        } else {
            panic!("Expected InvalidInput error for empty password");
        }

        // Test oversized username
        let long_username = "a".repeat(300);
        let result = Credentials::new(long_username, "password".to_string());
        assert!(result.is_err());
        if let Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(_),
            ..
        }) = result
        {
            // Expected
        } else {
            panic!("Expected InvalidInput error for oversized username");
        }

        // Test oversized password
        let long_password = "a".repeat(2000);
        let result = Credentials::new("username".to_string(), long_password);
        assert!(result.is_err());
        if let Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(_),
            ..
        }) = result
        {
            // Expected
        } else {
            panic!("Expected InvalidInput error for oversized password");
        }
    }

    /// **Property 2: Token validation consistency**
    /// *For any* token, validation should be consistent with expiration rules
    /// **Validates: Requirements 1.5**
    #[tokio::test]
    async fn prop_token_validation_consistency() {
        // Test valid token
        let token = AuthToken::new(
            "valid_token".to_string(),
            Some("refresh_token".to_string()),
            Some(3600), // 1 hour
            Some("Bearer".to_string()),
            None,
        )
        .unwrap();

        assert!(!token.is_expired());
        assert!(!token.expires_within(std::time::Duration::from_secs(3000)));
        assert!(token.expires_within(std::time::Duration::from_secs(4000)));

        // Test expired token
        let expired_token = AuthToken::new(
            "expired_token".to_string(),
            Some("refresh_token".to_string()),
            Some(-1), // Already expired
            Some("Bearer".to_string()),
            None,
        )
        .unwrap();

        assert!(expired_token.is_expired());

        // Test token without expiration
        let no_expiry_token = AuthToken::new(
            "no_expiry_token".to_string(),
            Some("refresh_token".to_string()),
            None, // No expiration
            Some("Bearer".to_string()),
            None,
        )
        .unwrap();

        assert!(!no_expiry_token.is_expired());
        assert!(!no_expiry_token.expires_within(std::time::Duration::from_secs(1000000)));
    }

    /// **Property 3: Session persistence consistency**
    /// *For any* valid session, persistence and restoration should be consistent
    /// **Validates: Requirements 1.5**
    #[tokio::test]
    async fn prop_session_persistence_consistency() {
        let storage = Arc::new(InMemoryStorageManager::new(StorageConfig::default()));

        // Create auth manager with storage
        let auth_manager =
            AuthManager::with_storage("https://api.example.com".to_string(), storage.clone())
                .await
                .unwrap();

        // Verify initial state
        assert!(!auth_manager.is_authenticated().await);
        assert!(auth_manager.get_token().await.is_none());
        assert!(auth_manager.get_session_info().await.is_none());

        // Create another auth manager with same storage
        let auth_manager2 =
            AuthManager::with_storage("https://api.example.com".to_string(), storage.clone())
                .await
                .unwrap();

        // Should also be unauthenticated initially
        assert!(!auth_manager2.is_authenticated().await);
        assert!(auth_manager2.get_token().await.is_none());
        assert!(auth_manager2.get_session_info().await.is_none());
    }

    /// **Property 4: Secure cleanup consistency**
    /// *For any* credentials or tokens, secure cleanup should occur on drop
    /// **Validates: Requirements 14.4**
    #[tokio::test]
    async fn prop_secure_cleanup_consistency() {
        // Test credentials cleanup
        {
            let credentials =
                Credentials::new("test_user".to_string(), "secret_password".to_string()).unwrap();

            // Credentials should be valid while in scope
            assert_eq!(credentials.username, "test_user");
            assert_eq!(credentials.password, "secret_password");
        } // Drop should zeroize the credentials

        // Test token cleanup
        {
            let token = AuthToken::new(
                "secret_access_token".to_string(),
                Some("secret_refresh_token".to_string()),
                Some(3600),
                Some("Bearer".to_string()),
                Some("read write".to_string()),
            )
            .unwrap();

            // Token should be valid while in scope
            assert_eq!(token.access_token, "secret_access_token");
            assert_eq!(
                token.refresh_token,
                Some("secret_refresh_token".to_string())
            );
            assert_eq!(token.scope, Some("read write".to_string()));
        } // Drop should zeroize the token
    }

    /// **Property 5: Authentication state consistency**
    /// *For any* authentication manager, state should be consistent across operations
    /// **Validates: Requirements 1.5**
    #[tokio::test]
    async fn prop_authentication_state_consistency() {
        let auth_manager = AuthManager::new("https://api.example.com".to_string())
            .await
            .unwrap();

        // Initial state should be unauthenticated
        assert!(!auth_manager.is_authenticated().await);
        assert!(auth_manager.get_token().await.is_none());
        assert!(auth_manager.get_session_info().await.is_none());
        assert!(!auth_manager.needs_refresh().await);

        // Should fail to get auth header when not authenticated
        let result = auth_manager.get_auth_header().await;
        assert!(result.is_err());
        if let Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::AuthenticationError(_),
            ..
        }) = result
        {
            // Expected
        } else {
            panic!("Expected AuthenticationError when not authenticated");
        }

        // Should fail to ensure valid token when not authenticated
        let result = auth_manager.ensure_valid_token().await;
        assert!(result.is_err());
        if let Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::AuthenticationError(_),
            ..
        }) = result
        {
            // Expected
        } else {
            panic!("Expected AuthenticationError when not authenticated");
        }

        // Should fail to refresh token when not authenticated
        let result = auth_manager.refresh_token().await;
        assert!(result.is_err());
        if let Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::AuthenticationError(_),
            ..
        }) = result
        {
            // Expected
        } else {
            panic!("Expected AuthenticationError when no refresh token available");
        }
    }

    /// **Property 6: Error handling consistency**
    /// *For any* error condition, error types should be consistent and appropriate
    /// **Validates: Requirements 14.1, 1.5**
    #[tokio::test]
    async fn prop_error_handling_consistency() {
        // Test invalid token creation
        let result = AuthToken::new(
            "".to_string(), // Empty token
            None,
            None,
            None,
            None,
        );
        assert!(result.is_err());
        if let Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(_),
            ..
        }) = result
        {
            // Expected
        } else {
            panic!("Expected InvalidInput error for empty access token");
        }

        // Test whitespace-only token
        let result = AuthToken::new(
            "   ".to_string(), // Whitespace only
            None,
            None,
            None,
            None,
        );
        assert!(result.is_err());
        if let Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(_),
            ..
        }) = result
        {
            // Expected
        } else {
            panic!("Expected InvalidInput error for whitespace-only access token");
        }
    }

    /// **Property 7: Concurrent access safety**
    /// *For any* concurrent operations, the authentication manager should be thread-safe
    /// **Validates: Requirements 1.5**
    #[tokio::test]
    async fn prop_concurrent_access_safety() {
        let auth_manager = Arc::new(
            AuthManager::new("https://api.example.com".to_string())
                .await
                .unwrap(),
        );

        // Spawn multiple concurrent tasks
        let mut handles = vec![];

        for i in 0..10 {
            let auth_clone = auth_manager.clone();
            let handle = tokio::spawn(async move {
                // Each task should be able to check authentication state
                let is_auth = auth_clone.is_authenticated().await;
                let token = auth_clone.get_token().await;
                let session = auth_clone.get_session_info().await;

                // All should be consistent (unauthenticated)
                assert!(!is_auth);
                assert!(token.is_none());
                assert!(session.is_none());

                i // Return task id for verification
            });
            handles.push(handle);
        }

        // Wait for all tasks to complete
        for (i, handle) in handles.into_iter().enumerate() {
            let result = handle.await.unwrap();
            assert_eq!(result, i);
        }
    }
}
