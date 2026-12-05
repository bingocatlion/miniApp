#![cfg(not(target_arch = "wasm32"))]

//! Tests for enhanced file client with progress callbacks and cancellation

#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use mp_sdk_core::{EnhancedFileClient, ProgressCallback};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    #[derive(Default)]
    struct TestProgressCallback {
        calls: Arc<Mutex<Vec<(u64, u64)>>>,
    }

    impl ProgressCallback for TestProgressCallback {
        fn on_progress(&self, current: u64, total: u64) {
            self.calls.lock().unwrap().push((current, total));
        }
    }

    #[test]
    fn test_cancellation_token_basic() {
        use mp_sdk_core::CancellationToken;

        let token = CancellationToken::new();
        let mut rx = token.subscribe();

        // Should not be cancelled initially
        assert!(rx.try_recv().is_err());

        // Cancel the token
        token.cancel();

        // Should receive cancellation signal
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn test_cancellation_token_multiple_subscribers() {
        use mp_sdk_core::CancellationToken;

        let token = CancellationToken::new();
        let mut rx1 = token.subscribe();
        let mut rx2 = token.subscribe();

        token.cancel();

        // Both subscribers should receive the signal
        assert!(rx1.try_recv().is_ok());
        assert!(rx2.try_recv().is_ok());
    }

    #[test]
    fn test_enhanced_file_client_creation() {
        let client = EnhancedFileClient::new("http://localhost:8080".to_string());
        assert_eq!(client.active_operations_count(), 0);
    }

    #[test]
    fn test_enhanced_file_client_with_auth() {
        let client = EnhancedFileClient::with_auth(
            "http://localhost:8080".to_string(),
            "test_token".to_string(),
        );
        assert_eq!(client.active_operations_count(), 0);
    }

    #[test]
    fn test_cancel_nonexistent_operation() {
        let client = EnhancedFileClient::new("http://localhost:8080".to_string());
        let result = client.cancel_operation("nonexistent-id");

        assert!(result.is_err());
        match result {
            Err(mp_sdk_core::SdkError {
                diagnostic: mp_sdk_core::SdkErrorKind::Validation(msg),
                ..
            }) => {
                assert!(msg.contains("not found"));
            }
            _ => panic!("Expected Validation error"),
        }
    }

    #[test]
    fn test_progress_callback_trait() {
        let callback = TestProgressCallback::default();
        let calls = Arc::clone(&callback.calls);

        callback.on_progress(0, 100);
        callback.on_progress(50, 100);
        callback.on_progress(100, 100);

        let recorded = calls.lock().unwrap();
        assert_eq!(recorded.len(), 3);
        assert_eq!(recorded[0], (0, 100));
        assert_eq!(recorded[1], (50, 100));
        assert_eq!(recorded[2], (100, 100));
    }

    // Note: Full integration tests with actual upload/download would require
    // a running server, so we focus on unit tests for the cancellation mechanism
}
