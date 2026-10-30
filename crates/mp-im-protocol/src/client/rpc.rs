//! 客户端RPC模块
//!
//! 提供RPC客户端功能，用于发起API调用

use crate::client::callback::{CallbackWrapper, ResponseCallback};
use crate::error::{ProtocolError, ProtocolResult};
use crate::file_transfer_methods::is_file_transfer_rpc_method_id;
use crate::protocol::{ApiInvokeModeValue, ApiRequest, ApiResponse};
use crate::time::{Duration, SystemTime, UNIX_EPOCH};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// RPC方法处理器trait
pub trait RpcHandler: Send + Sync {
    fn handle(&self, params: &[u8]) -> ProtocolResult<Vec<u8>>;
    fn method_id(&self) -> i32;
    fn timeout(&self) -> Duration;
}

/// 待处理的请求
struct PendingRequest {
    created_at: i64,
    timeout: Duration,
    callback: Option<CallbackWrapper>,
}

/// RPC客户端
pub struct RpcClient {
    methods: HashMap<i32, Box<dyn RpcHandler>>,
    pending_requests: Arc<Mutex<HashMap<i64, PendingRequest>>>,
    next_request_id: Arc<Mutex<i64>>,
    default_app_id: Arc<Mutex<i64>>,
    default_invoke_mode: Arc<Mutex<ApiInvokeModeValue>>,
    default_invoke_layer: Arc<Mutex<i32>>,
    default_timeout: Duration,
}

impl RpcClient {
    pub fn new(default_timeout: Duration) -> Self {
        Self {
            methods: HashMap::new(),
            pending_requests: Arc::new(Mutex::new(HashMap::new())),
            next_request_id: Arc::new(Mutex::new(1)),
            default_app_id: Arc::new(Mutex::new(0)),
            default_invoke_mode: Arc::new(Mutex::new(ApiInvokeModeValue::ApiInvokeModeDefault)),
            default_invoke_layer: Arc::new(Mutex::new(0)),
            default_timeout,
        }
    }

    /// Set the default app_id that will be injected into all outgoing ApiRequest.
    pub fn set_default_app_id(&self, app_id: i64) -> ProtocolResult<()> {
        let mut guard = self
            .default_app_id
            .lock()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        *guard = app_id;
        Ok(())
    }

    /// Get the current default app_id used for outgoing ApiRequest.
    pub fn default_app_id(&self) -> ProtocolResult<i64> {
        self.default_app_id
            .lock()
            .map(|value| *value)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))
    }

    /// Set the default invoke mode that will be injected into all outgoing ApiRequest.
    pub fn set_default_invoke_mode(&self, mode: ApiInvokeModeValue) -> ProtocolResult<()> {
        let mut guard = self
            .default_invoke_mode
            .lock()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        *guard = mode;
        Ok(())
    }

    /// Get the current default invoke mode used for outgoing ApiRequest.
    pub fn default_invoke_mode(&self) -> ProtocolResult<ApiInvokeModeValue> {
        self.default_invoke_mode
            .lock()
            .map(|value| *value)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))
    }

    /// Set the default invoke layer that will be injected into outgoing ApiRequest.
    pub fn set_default_invoke_layer(&self, layer: i32) -> ProtocolResult<()> {
        let mut guard = self
            .default_invoke_layer
            .lock()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        *guard = layer;
        Ok(())
    }

    /// Get the current default invoke layer used for outgoing ApiRequest.
    pub fn default_invoke_layer(&self) -> ProtocolResult<i32> {
        self.default_invoke_layer
            .lock()
            .map(|value| *value)
            .map_err(|e| ProtocolError::InternalError(e.to_string()))
    }

    /// 注册RPC方法处理器
    pub fn register_method(&mut self, handler: Box<dyn RpcHandler>) {
        self.methods.insert(handler.method_id(), handler);
    }

    /// 检查指定方法是否已注册
    pub fn has_method(&self, method_id: i32) -> bool {
        self.methods.contains_key(&method_id)
    }

    /// 创建API请求
    pub fn create_request(
        &self,
        method_id: i32,
        params: Vec<u8>,
        callback: Option<Box<dyn ResponseCallback>>,
    ) -> ProtocolResult<ApiRequest> {
        let mut request_id = self
            .next_request_id
            .lock()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;
        *request_id += 1;
        let current_request_id = *request_id;
        drop(request_id);

        let request_time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;

        // 获取超时时间
        let timeout = self
            .methods
            .get(&method_id)
            .map(|h| h.timeout())
            .unwrap_or(self.default_timeout);

        self.register_pending_request(current_request_id, timeout, callback, now_ms)?;

        let (invoke_mode, invoke_layer) = if is_file_transfer_rpc_method_id(method_id) {
            (ApiInvokeModeValue::ApiInvokeModeWithoutUpdates as i32, 0)
        } else {
            (
                self.default_invoke_mode()? as i32,
                self.default_invoke_layer()?,
            )
        };

        Ok(ApiRequest {
            request_id: current_request_id,
            method: format!("method_{}", method_id),
            method_id,
            params,
            request_time,
            timeout: timeout.as_secs() as i32,
            app_id: self.default_app_id()?,
            invoke_mode,
            invoke_layer,
            invoke_scope: None,
        })
    }

    /// Register a pending request/callback pair for timeout and response correlation.
    pub fn register_pending_request(
        &self,
        request_id: i64,
        timeout: Duration,
        callback: Option<Box<dyn ResponseCallback>>,
        created_at_ms: i64,
    ) -> ProtocolResult<()> {
        let pending = PendingRequest {
            created_at: created_at_ms,
            timeout,
            callback: callback.map(CallbackWrapper::new),
        };

        self.pending_requests
            .lock()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?
            .insert(request_id, pending);
        Ok(())
    }

    /// 处理API请求
    pub fn handle_request(&self, request: &ApiRequest) -> ProtocolResult<ApiResponse> {
        let handler = self
            .methods
            .get(&request.method_id)
            .ok_or_else(|| ProtocolError::InvalidConstructorId(request.method_id))?;

        let response_time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        match handler.handle(&request.params) {
            Ok(data) => Ok(ApiResponse {
                request_id: request.request_id,
                method: request.method.clone(),
                response_time,
                success: true,
                app_id: request.app_id,
                result: Some(crate::protocol::api_response::Result::Data(data)),
            }),
            Err(e) => Ok(ApiResponse {
                request_id: request.request_id,
                method: request.method.clone(),
                response_time,
                success: false,
                app_id: request.app_id,
                result: Some(crate::protocol::api_response::Result::Error(
                    crate::protocol::ApiError {
                        code: e.error_code(),
                        message: e.to_string(),
                        details: String::new(),
                    },
                )),
            }),
        }
    }

    /// 检查请求是否已超时
    pub fn check_timeout(&self, request_id: i64) -> ProtocolResult<bool> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;

        let mut pending = self
            .pending_requests
            .lock()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

        if let Some(request) = pending.get(&request_id) {
            let elapsed_ms = now - request.created_at;
            let timeout_ms = request.timeout.as_millis() as i64;

            if elapsed_ms > timeout_ms {
                pending.remove(&request_id);
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// 清理已超时的请求
    pub fn cleanup_expired(&self) -> ProtocolResult<usize> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;

        let mut pending = self
            .pending_requests
            .lock()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

        let expired_count = pending
            .iter()
            .filter(|(_, req)| {
                let elapsed = now - req.created_at;
                elapsed > req.timeout.as_millis() as i64
            })
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();

        let count = expired_count.len();
        for id in expired_count {
            pending.remove(&id);
        }

        Ok(count)
    }

    /// 获取待处理请求数
    pub fn pending_count(&self) -> ProtocolResult<usize> {
        self.pending_requests
            .lock()
            .map(|p| p.len())
            .map_err(|e| ProtocolError::InternalError(e.to_string()))
    }

    /// 处理收到的响应，并调用相应的回调
    pub fn handle_response(&self, response: &ApiResponse) -> ProtocolResult<()> {
        let mut pending = self
            .pending_requests
            .lock()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

        if let Some(request) = pending.remove(&response.request_id) {
            if let Some(callback) = request.callback {
                if response.success {
                    callback.invoke_success(response);
                } else if let Some(crate::protocol::api_response::Result::Error(ref error)) =
                    response.result
                {
                    callback.invoke_error(error);
                }
            }
        }

        Ok(())
    }

    /// 取消请求，移除回调但不调用
    pub fn cancel_request(&self, request_id: i64) -> ProtocolResult<bool> {
        let mut pending = self
            .pending_requests
            .lock()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

        Ok(pending.remove(&request_id).is_some())
    }

    /// 检查并调用超时请求的回调
    pub fn check_and_invoke_timeouts(&self) -> ProtocolResult<usize> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;

        let mut pending = self
            .pending_requests
            .lock()
            .map_err(|e| ProtocolError::InternalError(e.to_string()))?;

        let timed_out: Vec<_> = pending
            .iter()
            .filter(|(_, req)| {
                let elapsed_ms = now - req.created_at;
                elapsed_ms > req.timeout.as_millis() as i64
            })
            .map(|(id, _)| *id)
            .collect();

        let count = timed_out.len();

        for request_id in timed_out {
            if let Some(request) = pending.remove(&request_id) {
                if let Some(callback) = request.callback {
                    callback.invoke_timeout();
                }
            }
        }

        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::ApiMethodId;

    struct TestRpcHandler;

    impl RpcHandler for TestRpcHandler {
        fn handle(&self, params: &[u8]) -> ProtocolResult<Vec<u8>> {
            Ok(params.to_vec())
        }

        fn method_id(&self) -> i32 {
            1001
        }

        fn timeout(&self) -> Duration {
            Duration::from_secs(10)
        }
    }

    #[test]
    fn test_rpc_client_creation() {
        let client = RpcClient::new(Duration::from_secs(30));
        assert_eq!(client.pending_count().unwrap(), 0);
    }

    #[test]
    fn test_register_method() {
        let mut client = RpcClient::new(Duration::from_secs(30));
        client.register_method(Box::new(TestRpcHandler));

        let request = client.create_request(1001, vec![1, 2, 3], None).unwrap();
        assert_eq!(request.method_id, 1001);
    }

    #[test]
    fn test_create_request() {
        let client = RpcClient::new(Duration::from_secs(30));
        let request = client
            .create_request(1001, vec![1, 2, 3, 4, 5], None)
            .unwrap();

        assert_eq!(request.method_id, 1001);
        assert_eq!(request.params, vec![1, 2, 3, 4, 5]);
        assert_eq!(client.pending_count().unwrap(), 1);
    }

    #[test]
    fn test_create_request_applies_default_invoke_metadata() {
        let client = RpcClient::new(Duration::from_secs(30));
        client
            .set_default_invoke_mode(ApiInvokeModeValue::ApiInvokeModeWithLayer)
            .unwrap();
        client.set_default_invoke_layer(305).unwrap();
        let request = client.create_request(1001, vec![7, 8, 9], None).unwrap();

        assert_eq!(
            request.invoke_mode,
            ApiInvokeModeValue::ApiInvokeModeWithLayer as i32
        );
        assert_eq!(request.invoke_layer, 305);
    }

    #[test]
    fn file_rpc_create_request_forces_without_updates() {
        let client = RpcClient::new(Duration::from_secs(30));
        client
            .set_default_invoke_mode(ApiInvokeModeValue::ApiInvokeModeWithLayer)
            .unwrap();
        client.set_default_invoke_layer(305).unwrap();

        let file_method_ids = [
            ApiMethodId::ApiFileUpload as i32,
            ApiMethodId::ApiFileDownload as i32,
            ApiMethodId::ApiFileMultipartUploadPart as i32,
            ApiMethodId::ApiFileConfirmMultipart as i32,
            ApiMethodId::ApiUploadSavefilepart as i32,
        ];

        for method_id in file_method_ids {
            let request = client
                .create_request(method_id, vec![1, 2, 3], None)
                .unwrap();

            assert_eq!(
                request.invoke_mode,
                ApiInvokeModeValue::ApiInvokeModeWithoutUpdates as i32
            );
            assert_eq!(request.invoke_layer, 0);
        }
    }

    #[test]
    fn test_file_transfer_method_detection_reuses_shared_whitelist() {
        assert!(is_file_transfer_rpc_method_id(
            ApiMethodId::ApiFileUpload as i32
        ));
        assert!(is_file_transfer_rpc_method_id(
            ApiMethodId::ApiUploadSavefilepart as i32
        ));
        assert!(!is_file_transfer_rpc_method_id(
            ApiMethodId::ApiMessagesSendmessage as i32
        ));
    }

    #[test]
    fn test_handle_request() {
        let mut client = RpcClient::new(Duration::from_secs(30));
        client.register_method(Box::new(TestRpcHandler));

        let request = client.create_request(1001, vec![1, 2, 3], None).unwrap();
        let response = client.handle_request(&request).unwrap();

        assert_eq!(response.request_id, request.request_id);
        assert!(response.success);
    }

    // Property-based tests
    use crate::protocol::ApiError;
    use proptest::prelude::*;

    proptest! {
        /// Feature: message-client-server, Property 7: Response Callback Invocation
        /// Validates: Requirements 2.11, 8.2
        ///
        /// For any request with callback, verify callback is invoked on response
        #[test]
        fn prop_callback_invoked_on_response(
            method_id in 1000i32..2000i32,
            params in prop::collection::vec(any::<u8>(), 0..100),
            success in any::<bool>(),
        ) {
            let client = RpcClient::new(Duration::from_secs(30));

            // Create a test callback that tracks invocations
            let success_count = Arc::new(Mutex::new(0));
            let error_count = Arc::new(Mutex::new(0));

            let success_count_clone = success_count.clone();
            let error_count_clone = error_count.clone();

            struct PropTestCallback {
                success_count: Arc<Mutex<usize>>,
                error_count: Arc<Mutex<usize>>,
            }

            impl ResponseCallback for PropTestCallback {
                fn on_success(&self, _response: &ApiResponse) {
                    *self.success_count.lock().unwrap() += 1;
                }

                fn on_error(&self, _error: &ApiError) {
                    *self.error_count.lock().unwrap() += 1;
                }

                fn on_timeout(&self) {
                    // Not tested in this property
                }
            }

            let callback = Box::new(PropTestCallback {
                success_count: success_count_clone,
                error_count: error_count_clone,
            });

            // Create request with callback
            let request = client.create_request(method_id, params.clone(), Some(callback)).unwrap();

            // Simulate response
            let response = if success {
                ApiResponse {
                    request_id: request.request_id,
                    method: request.method.clone(),
                    response_time: 0,
                    success: true,
                    app_id: 0,
                    result: Some(crate::protocol::api_response::Result::Data(params)),
                }
            } else {
                ApiResponse {
                    request_id: request.request_id,
                    method: request.method.clone(),
                    response_time: 0,
                    success: false,
                    app_id: 0,
                    result: Some(crate::protocol::api_response::Result::Error(
                        crate::protocol::ApiError {
                            code: 500,
                            message: "Test error".to_string(),
                            details: String::new(),
                        }
                    )),
                }
            };

            // Handle response (should invoke callback)
            client.handle_response(&response).unwrap();

            // Verify callback was invoked exactly once
            let success_invoked = *success_count.lock().unwrap();
            let error_invoked = *error_count.lock().unwrap();

            if success {
                prop_assert_eq!(success_invoked, 1, "Success callback should be invoked once");
                prop_assert_eq!(error_invoked, 0, "Error callback should not be invoked");
            } else {
                prop_assert_eq!(success_invoked, 0, "Success callback should not be invoked");
                prop_assert_eq!(error_invoked, 1, "Error callback should be invoked once");
            }
        }

        /// Feature: message-client-server, Property 25: Timeout Invokes Callback
        /// Validates: Requirements 8.3
        ///
        /// For any timed-out request, verify callback receives timeout error
        #[test]
        fn prop_timeout_invokes_callback(
            method_id in 1000i32..2000i32,
            params in prop::collection::vec(any::<u8>(), 0..100),
        ) {
            // Use a very short timeout for testing
            let client = RpcClient::new(Duration::from_millis(1));

            // Create a test callback that tracks timeout invocations
            let timeout_count = Arc::new(Mutex::new(0));
            let timeout_count_clone = timeout_count.clone();

            struct TimeoutTestCallback {
                timeout_count: Arc<Mutex<usize>>,
            }

            impl ResponseCallback for TimeoutTestCallback {
                fn on_success(&self, _response: &ApiResponse) {
                    // Should not be called
                }

                fn on_error(&self, _error: &ApiError) {
                    // Should not be called
                }

                fn on_timeout(&self) {
                    *self.timeout_count.lock().unwrap() += 1;
                }
            }

            let callback = Box::new(TimeoutTestCallback {
                timeout_count: timeout_count_clone,
            });

            // Create request with callback
            let _request = client.create_request(method_id, params, Some(callback)).unwrap();

            // Wait for timeout to occur
            std::thread::sleep(Duration::from_millis(10));

            // Check and invoke timeouts
            let timed_out_count = client.check_and_invoke_timeouts().unwrap();

            // Verify timeout callback was invoked
            let timeout_invoked = *timeout_count.lock().unwrap();
            prop_assert_eq!(timed_out_count, 1, "One request should have timed out");
            prop_assert_eq!(timeout_invoked, 1, "Timeout callback should be invoked once");
        }

        /// Feature: message-client-server, Property 26: Cancelled Request Removes Callback
        /// Validates: Requirements 8.4
        ///
        /// For any cancelled request, verify callback is not invoked
        #[test]
        fn prop_cancelled_request_removes_callback(
            method_id in 1000i32..2000i32,
            params in prop::collection::vec(any::<u8>(), 0..100),
        ) {
            let client = RpcClient::new(Duration::from_secs(30));

            // Create a test callback that tracks all invocations
            let success_count = Arc::new(Mutex::new(0));
            let error_count = Arc::new(Mutex::new(0));
            let timeout_count = Arc::new(Mutex::new(0));

            let success_count_clone = success_count.clone();
            let error_count_clone = error_count.clone();
            let timeout_count_clone = timeout_count.clone();

            struct CancelTestCallback {
                success_count: Arc<Mutex<usize>>,
                error_count: Arc<Mutex<usize>>,
                timeout_count: Arc<Mutex<usize>>,
            }

            impl ResponseCallback for CancelTestCallback {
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

            let callback = Box::new(CancelTestCallback {
                success_count: success_count_clone,
                error_count: error_count_clone,
                timeout_count: timeout_count_clone,
            });

            // Create request with callback
            let request = client.create_request(method_id, params.clone(), Some(callback)).unwrap();

            // Cancel the request
            let was_cancelled = client.cancel_request(request.request_id).unwrap();
            prop_assert!(was_cancelled, "Request should be successfully cancelled");

            // Try to handle a response (should not invoke callback since request was cancelled)
            let response = ApiResponse {
                request_id: request.request_id,
                method: request.method.clone(),
                response_time: 0,
                success: true,
                app_id: 0,
                result: Some(crate::protocol::api_response::Result::Data(params)),
            };

            client.handle_response(&response).unwrap();

            // Verify no callbacks were invoked
            let success_invoked = *success_count.lock().unwrap();
            let error_invoked = *error_count.lock().unwrap();
            let timeout_invoked = *timeout_count.lock().unwrap();

            prop_assert_eq!(success_invoked, 0, "Success callback should not be invoked after cancellation");
            prop_assert_eq!(error_invoked, 0, "Error callback should not be invoked after cancellation");
            prop_assert_eq!(timeout_invoked, 0, "Timeout callback should not be invoked after cancellation");
        }
    }
}
