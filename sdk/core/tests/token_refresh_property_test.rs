#![cfg(not(target_arch = "wasm32"))]

//! Property-style tests for current AuthManager/AuthToken behavior.

use mp_sdk_core::{AuthManager, AuthToken};
use std::sync::Arc;
use tokio::time::Duration;

#[test]
fn test_auth_token_expiry_window_property() {
    let token = AuthToken::new(
        "access_token".to_string(),
        Some("refresh_token".to_string()),
        Some(120),
        Some("Bearer".to_string()),
        None,
    )
    .unwrap();

    assert!(!token.is_expired());
    assert!(token.expires_within(Duration::from_secs(180)));
    assert!(!token.expires_within(Duration::from_secs(30)));
}

#[test]
fn test_auth_token_without_expiry_property() {
    let token = AuthToken::new(
        "access_token".to_string(),
        None,
        None,
        Some("Bearer".to_string()),
        None,
    )
    .unwrap();

    assert!(!token.is_expired());
    assert!(!token.expires_within(Duration::from_secs(86_400)));
}

#[tokio::test]
async fn test_auth_manager_initial_state_property() {
    let manager = AuthManager::new("https://api.example.com".to_string())
        .await
        .unwrap();

    assert!(!manager.is_authenticated().await);
    assert!(manager.get_token().await.is_none());
    assert!(manager.get_session_info().await.is_none());
}

#[tokio::test]
async fn test_auth_header_requires_authentication_property() {
    let manager = AuthManager::new("https://api.example.com".to_string())
        .await
        .unwrap();

    let result = manager.get_auth_header().await;
    assert!(result.is_err());
    assert!(matches!(
        result,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::AuthenticationError(_),
            ..
        })
    ));
}

#[tokio::test]
async fn test_concurrent_ensure_valid_token_without_auth_property() {
    let manager = Arc::new(
        AuthManager::new("https://api.example.com".to_string())
            .await
            .unwrap(),
    );

    let mut handles = Vec::new();
    for _ in 0..8 {
        let manager = Arc::clone(&manager);
        handles.push(tokio::spawn(
            async move { manager.ensure_valid_token().await },
        ));
    }

    let results = futures::future::join_all(handles).await;
    for result in results {
        let inner = result.unwrap();
        assert!(matches!(
            inner,
            Err(mp_sdk_core::SdkError {
                diagnostic: mp_sdk_core::SdkErrorKind::AuthenticationError(_),
                ..
            })
        ));
    }
}
