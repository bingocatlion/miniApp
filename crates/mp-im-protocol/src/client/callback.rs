//! Response callback system for RPC requests
//!
//! This module provides traits and types for handling asynchronous RPC responses,
//! including success, error, and timeout scenarios.

use crate::protocol::{ApiError, ApiResponse};

/// Trait for handling asynchronous RPC response callbacks
///
/// This trait enables applications to register custom handlers for RPC request responses,
/// including success responses, error responses, and timeout scenarios. Callbacks are
/// invoked automatically when the corresponding response arrives or when a timeout occurs.
///
/// # Thread Safety
///
/// Implementations must be `Send + Sync` as callbacks may be invoked from different
/// threads or async tasks. Use appropriate synchronization primitives (Arc, Mutex, etc.)
/// if your callback needs to share state.
///
/// # Callback Lifecycle
///
/// 1. **Registration**: Callback is registered with an RPC request
/// 2. **Pending**: Request is sent, callback waits for response
/// 3. **Invocation**: One of the three methods is called based on the outcome:
///    - `on_success()` - Valid response received
///    - `on_error()` - Error response received  
///    - `on_timeout()` - Request timed out without response
/// 4. **Cleanup**: Callback is automatically removed from pending queue
///
/// # Error Handling
///
/// Callbacks should handle errors gracefully and avoid panicking, as this could
/// affect the stability of the RPC client. Log errors appropriately and update
/// application state as needed.
///
/// # Example Implementation
///
/// ```rust
/// use mp_im_protocol::{client::ResponseCallback, protocol::{ApiResponse, ApiError}};
/// use std::sync::{Arc, Mutex};
///
/// struct MyCallback {
///     result: Arc<Mutex<Option<String>>>,
/// }
///
/// impl ResponseCallback for MyCallback {
///     fn on_success(&self, response: &ApiResponse) {
///         println!("Request {} succeeded", response.request_id);
///         if let Some(result_data) = &response.result {
///             // Process successful response
///             *self.result.lock().unwrap() = Some("Success".to_string());
///         }
///     }
///
///     fn on_error(&self, error: &ApiError) {
///         eprintln!("Request failed: {} - {}", error.code, error.message);
///         *self.result.lock().unwrap() = Some(format!("Error: {}", error.message));
///     }
///
///     fn on_timeout(&self) {
///         eprintln!("Request timed out");
///         *self.result.lock().unwrap() = Some("Timeout".to_string());
///     }
/// }
///
/// // Usage with MessageClient
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// # use mp_im_protocol::client::{MessageClient, ClientConfig, InMemoryClientStorage, InMemoryStateManager};
/// # use std::sync::Arc;
/// # let storage = Arc::new(InMemoryClientStorage::new());
/// # let state_manager = Arc::new(InMemoryStateManager::new());
/// # struct MockConnection;
/// # #[async_trait::async_trait]
/// # impl mp_im_protocol::transport::Connection for MockConnection {
/// #     async fn send(&mut self, _: &[u8]) -> mp_im_protocol::ProtocolResult<()> { Ok(()) }
/// #     async fn receive(&mut self) -> mp_im_protocol::ProtocolResult<Vec<u8>> { Ok(vec![]) }
/// #     async fn close(&mut self) -> mp_im_protocol::ProtocolResult<()> { Ok(()) }
/// #     fn is_connected(&self) -> bool { true }
/// #     fn connection_id(&self) -> String { "test".to_string() }
/// #     fn remote_addr(&self) -> Option<String> { None }
/// # }
/// # let mut client = MessageClient::new(MockConnection, storage, state_manager, ClientConfig::default());
/// let callback = MyCallback {
///     result: Arc::new(Mutex::new(None)),
/// };
///
/// let request_id = client.send_request(
///     100,
///     vec![1, 2, 3],
///     Some(Box::new(callback))
/// ).await?;
/// # Ok(())
/// # }
/// ```
pub trait ResponseCallback: Send + Sync {
    /// Called when a successful API response is received
    ///
    /// This method is invoked when the server returns a successful response
    /// to the RPC request. The response contains the result data and metadata.
    ///
    /// # Arguments
    /// * `response` - The successful API response containing result data
    ///
    /// # Response Structure
    ///
    /// The [`ApiResponse`] contains:
    /// - `request_id`: Matches the original request ID
    /// - `method`: The RPC method name that was called
    /// - `response_time`: Server processing time in milliseconds
    /// - `success`: Always `true` for successful responses
    /// - `result`: Optional result data specific to the RPC method
    ///
    /// # Example
    ///
    /// ```ignore
    /// # use mp_im_protocol::{client::ResponseCallback, protocol::{ApiResponse, ApiError}};
    /// # struct MyCallback;
    /// impl ResponseCallback for MyCallback {
    ///     fn on_success(&self, response: &ApiResponse) {
    ///         println!("✅ Request {} completed in {}ms",
    ///                  response.request_id, response.response_time);
    ///         
    ///         // Handle different result types
    ///         if let Some(result) = &response.result {
    ///             match result {
    ///                 mp_im_protocol::protocol::api_response::Result::Data(data) => {
    ///                     println!("Received {} bytes of data", data.len());
    ///                 }
    ///                 mp_im_protocol::protocol::api_response::Result::Message(msg) => {
    ///                     println!("Server message: {}", msg);
    ///                 }
    ///             }
    ///         }
    ///     }
    ///     
    ///     # fn on_error(&self, _: &ApiError) {}
    ///     # fn on_timeout(&self) {}
    /// }
    /// ```
    fn on_success(&self, response: &ApiResponse);

    /// Called when an error response is received from the server
    ///
    /// This method is invoked when the server returns an error response,
    /// indicating that the RPC request could not be processed successfully.
    /// The error contains a code, message, and optional details.
    ///
    /// # Arguments
    /// * `error` - The API error containing error code, message, and details
    ///
    /// # Error Structure
    ///
    /// The [`ApiError`] contains:
    /// - `code`: Numeric error code (e.g., 400, 401, 500)
    /// - `message`: Human-readable error description
    /// - `details`: Optional additional error context
    ///
    /// # Common Error Codes
    ///
    /// - `400` - Bad Request (invalid parameters)
    /// - `401` - Unauthorized (authentication required)
    /// - `404` - Not Found (unknown method or resource)
    /// - `500` - Internal Server Error
    /// - `503` - Service Unavailable
    ///
    /// # Example
    ///
    /// ```rust
    /// # use mp_im_protocol::{client::ResponseCallback, protocol::{ApiResponse, ApiError}};
    /// # struct MyCallback;
    /// impl ResponseCallback for MyCallback {
    ///     fn on_error(&self, error: &ApiError) {
    ///         match error.code {
    ///             401 => {
    ///                 eprintln!("🔒 Authentication required: {}", error.message);
    ///                 // Trigger re-authentication flow
    ///             }
    ///             404 => {
    ///                 eprintln!("❓ Unknown method: {}", error.message);
    ///                 // Handle unknown method
    ///             }
    ///             500..=599 => {
    ///                 eprintln!("🔥 Server error {}: {}", error.code, error.message);
    ///                 // Handle server errors (maybe retry)
    ///             }
    ///             _ => {
    ///                 eprintln!("❌ Request failed {}: {}", error.code, error.message);
    ///             }
    ///         }
    ///         
    ///         if !error.details.is_empty() {
    ///             eprintln!("   Details: {}", error.details);
    ///         }
    ///     }
    ///     
    ///     # fn on_success(&self, _: &ApiResponse) {}
    ///     # fn on_timeout(&self) {}
    /// }
    /// ```
    fn on_error(&self, error: &ApiError);

    /// Called when an RPC request times out without receiving a response
    ///
    /// This method is invoked when the configured timeout period expires
    /// without receiving either a success or error response from the server.
    /// This typically indicates network issues, server overload, or the
    /// request being lost in transit.
    ///
    /// # Timeout Behavior
    ///
    /// - Timeout duration is configurable per request or uses client default
    /// - After timeout, the request is removed from the pending queue
    /// - No further callbacks will be invoked for this request
    /// - The connection remains active (timeout doesn't close the connection)
    ///
    /// # Recommended Actions
    ///
    /// - Log the timeout for monitoring/debugging
    /// - Update UI to show the request failed
    /// - Consider implementing retry logic with exponential backoff
    /// - Check network connectivity if timeouts are frequent
    ///
    /// # Example
    ///
    /// ```rust
    /// # use mp_im_protocol::{client::ResponseCallback, protocol::{ApiResponse, ApiError}};
    /// use std::sync::atomic::{AtomicUsize, Ordering};
    ///
    /// struct RetryCallback {
    ///     retry_count: AtomicUsize,
    ///     max_retries: usize,
    /// }
    ///
    /// impl ResponseCallback for RetryCallback {
    ///     fn on_timeout(&self) {
    ///         let current_retries = self.retry_count.load(Ordering::SeqCst);
    ///         
    ///         if current_retries < self.max_retries {
    ///             eprintln!("⏰ Request timed out, retrying ({}/{})",
    ///                      current_retries + 1, self.max_retries);
    ///             self.retry_count.store(current_retries + 1, Ordering::SeqCst);
    ///             // Implement retry logic here
    ///         } else {
    ///             eprintln!("💀 Request failed after {} retries", self.max_retries);
    ///             // Give up and notify user
    ///         }
    ///     }
    ///     
    ///     # fn on_success(&self, _: &ApiResponse) {}
    ///     # fn on_error(&self, _: &ApiError) {}
    /// }
    /// ```
    fn on_timeout(&self);
}

/// Wrapper for boxed callbacks to enable cloning
pub struct CallbackWrapper {
    callback: Box<dyn ResponseCallback>,
}

impl CallbackWrapper {
    pub fn new(callback: Box<dyn ResponseCallback>) -> Self {
        Self { callback }
    }

    pub fn invoke_success(&self, response: &ApiResponse) {
        self.callback.on_success(response);
    }

    pub fn invoke_error(&self, error: &ApiError) {
        self.callback.on_error(error);
    }

    pub fn invoke_timeout(&self) {
        self.callback.on_timeout();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct TestCallback {
        success_count: Arc<Mutex<usize>>,
        error_count: Arc<Mutex<usize>>,
        timeout_count: Arc<Mutex<usize>>,
    }

    impl TestCallback {
        fn new() -> Self {
            Self {
                success_count: Arc::new(Mutex::new(0)),
                error_count: Arc::new(Mutex::new(0)),
                timeout_count: Arc::new(Mutex::new(0)),
            }
        }

        fn get_success_count(&self) -> usize {
            *self.success_count.lock().unwrap()
        }

        fn get_error_count(&self) -> usize {
            *self.error_count.lock().unwrap()
        }

        fn get_timeout_count(&self) -> usize {
            *self.timeout_count.lock().unwrap()
        }
    }

    impl ResponseCallback for TestCallback {
        fn on_success(&self, _response: &ApiResponse) {
            *self.success_count.lock().unwrap() += 1;
        }

        fn on_error(&self, _error: &ApiError) {
            *self.error_count.lock().unwrap() += 1;
        }

        fn on_timeout(&self) {
            *self.timeout_count.lock().unwrap() += 1;
        }
    }

    #[test]
    fn test_callback_on_success() {
        let callback = TestCallback::new();
        let wrapper = CallbackWrapper::new(Box::new(callback.clone()));

        let response = ApiResponse {
            request_id: 1,
            method: "test".to_string(),
            response_time: 0,
            success: true,
            app_id: 0,
            result: None,
        };

        wrapper.invoke_success(&response);
        assert_eq!(callback.get_success_count(), 1);
        assert_eq!(callback.get_error_count(), 0);
        assert_eq!(callback.get_timeout_count(), 0);
    }

    #[test]
    fn test_callback_on_error() {
        let callback = TestCallback::new();
        let wrapper = CallbackWrapper::new(Box::new(callback.clone()));

        let error = ApiError {
            code: 500,
            message: "Test error".to_string(),
            details: String::new(),
        };

        wrapper.invoke_error(&error);
        assert_eq!(callback.get_success_count(), 0);
        assert_eq!(callback.get_error_count(), 1);
        assert_eq!(callback.get_timeout_count(), 0);
    }

    #[test]
    fn test_callback_on_timeout() {
        let callback = TestCallback::new();
        let wrapper = CallbackWrapper::new(Box::new(callback.clone()));

        wrapper.invoke_timeout();
        assert_eq!(callback.get_success_count(), 0);
        assert_eq!(callback.get_error_count(), 0);
        assert_eq!(callback.get_timeout_count(), 1);
    }
}
