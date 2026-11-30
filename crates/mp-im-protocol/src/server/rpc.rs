//! 服务器端RPC处理模块
//!
//! 提供RPC请求处理功能：
//! - RpcServer: RPC服务器，管理多个RPC处理器
//! - RpcHandler trait: RPC处理器接口

use crate::error::{ProtocolError, ProtocolResult};
use crate::protocol::{invoke_scope, ApiInvokeModeValue, ApiRequest, ApiResponse};
use crate::rpc_context::RpcContext;
use crate::server::auth_checker::{AuthChecker, DefaultAuthChecker};
use crate::time::{Duration, SystemTime, UNIX_EPOCH};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// A cooperative cancellation signal for an opt-in asynchronous RPC handler.
///
/// Cancellation does not make synchronous handlers interruptible. Handlers that
/// opt into async dispatch must observe this signal before committing side
/// effects and return promptly when it is cancelled.
#[derive(Clone, Default)]
pub struct RpcCancellationToken {
    cancelled: Arc<AtomicBool>,
    notified: Arc<tokio::sync::Notify>,
}

impl RpcCancellationToken {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.notified.notify_one();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub async fn cancelled(&self) {
        loop {
            let notified = self.notified.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

/// Future returned by an opt-in asynchronous RPC handler.
pub type RpcHandlerFuture<'a> = Pin<Box<dyn Future<Output = ProtocolResult<Vec<u8>>> + Send + 'a>>;

/// RPC方法处理器特征
///
/// # Requirements
/// - 4.6: Accept RpcContext as a parameter in the handle method
pub trait RpcHandler: Send + Sync {
    /// Handle an RPC request with full context information.
    ///
    /// # Arguments
    /// * `context` - Complete RPC context including connection, session, device, user, and request metadata
    /// * `params` - Request parameters as raw bytes
    ///
    /// # Returns
    /// Result containing response data or an error
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>>;

    /// Whether this handler can be dispatched through the cooperative async path.
    ///
    /// Existing synchronous handlers retain their current isolated-thread path.
    /// An implementation must return true only when `handle_async` observes the
    /// provided cancellation signal before committing side effects.
    fn supports_async_dispatch(&self) -> bool {
        false
    }

    /// Handle an RPC request through the cooperative async path.
    fn handle_async<'a>(
        &'a self,
        _context: &'a RpcContext,
        _params: &'a [u8],
        _cancellation: RpcCancellationToken,
    ) -> RpcHandlerFuture<'a> {
        Box::pin(async {
            Err(ProtocolError::InternalError(
                "handler does not support asynchronous dispatch".to_string(),
            ))
        })
    }

    fn method_id(&self) -> i32;
    fn timeout(&self) -> Duration;
}

/// RPC服务器
pub struct RpcServer {
    handlers: HashMap<i32, Box<dyn RpcHandler>>,
    stream_handlers: HashMap<i32, Arc<dyn crate::server::stream_rpc::StreamRpcHandler>>,
    auth_checker: Arc<dyn AuthChecker>,
}

impl RpcServer {
    fn bad_request_response(
        request: &ApiRequest,
        response_time: i64,
        app_id: i64,
        message: String,
    ) -> ApiResponse {
        ApiResponse {
            request_id: request.request_id,
            method: request.method.clone(),
            response_time,
            success: false,
            app_id,
            result: Some(crate::protocol::api_response::Result::Error(
                crate::protocol::ApiError {
                    code: 400,
                    message,
                    details: String::new(),
                },
            )),
        }
    }

    fn validate_invoke_metadata(request: &ApiRequest) -> Result<ApiInvokeModeValue, String> {
        let mode = ApiInvokeModeValue::try_from(request.invoke_mode)
            .map_err(|_| format!("INVALID_INVOKE_MODE_{}", request.invoke_mode))?;

        if matches!(mode, ApiInvokeModeValue::ApiInvokeModeWithLayer) && request.invoke_layer <= 0 {
            return Err("INVOKE_LAYER_REQUIRED_FOR_WITH_LAYER".to_string());
        }

        if let Some(invoke_scope) = request.invoke_scope.as_ref() {
            let scope = invoke_scope
                .scope
                .as_ref()
                .ok_or_else(|| "INVOKE_SCOPE_REQUIRED".to_string())?;
            match scope {
                invoke_scope::Scope::MessagesRange(range_scope) => {
                    if range_scope.range.is_none() {
                        return Err("INVOKE_SCOPE_MESSAGES_RANGE_REQUIRED".to_string());
                    }
                }
                invoke_scope::Scope::Takeout(takeout_scope) => {
                    if takeout_scope.takeout_id <= 0 {
                        return Err("INVOKE_SCOPE_TAKEOUT_ID_REQUIRED".to_string());
                    }
                }
                invoke_scope::Scope::BusinessConnection(business_scope) => {
                    if business_scope.connection_id.trim().is_empty() {
                        return Err("INVOKE_SCOPE_BUSINESS_CONNECTION_ID_REQUIRED".to_string());
                    }
                }
                invoke_scope::Scope::GooglePlayIntegrity(google_scope) => {
                    if google_scope.nonce.trim().is_empty() || google_scope.token.trim().is_empty()
                    {
                        return Err(
                            "INVOKE_SCOPE_GOOGLE_PLAY_INTEGRITY_NONCE_TOKEN_REQUIRED".to_string()
                        );
                    }
                }
                invoke_scope::Scope::ApnsSecret(apns_scope) => {
                    if apns_scope.nonce.trim().is_empty() || apns_scope.secret.trim().is_empty() {
                        return Err("INVOKE_SCOPE_APNS_NONCE_SECRET_REQUIRED".to_string());
                    }
                }
                invoke_scope::Scope::Recaptcha(recaptcha_scope) => {
                    if recaptcha_scope.token.trim().is_empty() {
                        return Err("INVOKE_SCOPE_RECAPTCHA_TOKEN_REQUIRED".to_string());
                    }
                }
                invoke_scope::Scope::AfterMsgId(msg_id) => {
                    if *msg_id <= 0 {
                        return Err("INVOKE_SCOPE_AFTER_MSG_ID_REQUIRED".to_string());
                    }
                }
                invoke_scope::Scope::AfterMsgs(after_msgs_scope) => {
                    if after_msgs_scope.msg_ids.is_empty()
                        || after_msgs_scope.msg_ids.iter().any(|msg_id| *msg_id <= 0)
                    {
                        return Err("INVOKE_SCOPE_AFTER_MSG_IDS_REQUIRED".to_string());
                    }
                }
            }
        }

        Ok(mode)
    }

    pub fn new() -> Self {
        Self {
            handlers: HashMap::new(),
            stream_handlers: HashMap::new(),
            auth_checker: Arc::new(DefaultAuthChecker::new()),
        }
    }

    /// Creates a new RpcServer with a custom authentication checker.
    ///
    /// # Arguments
    /// * `auth_checker` - Custom authentication checker implementation
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::{RpcServer, DefaultAuthChecker};
    /// use std::sync::Arc;
    ///
    /// let auth_checker = Arc::new(DefaultAuthChecker::new());
    /// let server = RpcServer::with_auth_checker(auth_checker);
    /// ```
    pub fn with_auth_checker(auth_checker: Arc<dyn AuthChecker>) -> Self {
        Self {
            handlers: HashMap::new(),
            stream_handlers: HashMap::new(),
            auth_checker,
        }
    }

    /// 注册RPC方法处理器
    pub fn register_handler(&mut self, handler: Box<dyn RpcHandler>) {
        self.handlers.insert(handler.method_id(), handler);
    }

    /// Transfers unary handlers to an outer dispatcher during server assembly.
    pub fn take_unary_handlers(&mut self) -> Vec<Box<dyn RpcHandler>> {
        std::mem::take(&mut self.handlers).into_values().collect()
    }

    /// Register a server-stream handler (wire2 RESPONSE items + END_STREAM).
    pub fn register_stream_handler(
        &mut self,
        handler: Arc<dyn crate::server::stream_rpc::StreamRpcHandler>,
    ) {
        tracing::debug!(method_id = handler.method_id(), "stream handler registered");
        self.stream_handlers.insert(handler.method_id(), handler);
    }

    /// Whether `method_id` is served by a stream handler.
    pub fn has_stream_handler(&self, method_id: i32) -> bool {
        self.stream_handlers.contains_key(&method_id)
    }

    /// Open a server stream: same invoke-metadata and authentication checks as unary dispatch; any refusal is
    /// returned as the `ApiResponse` to send (unary, no stream).
    pub fn open_stream(
        &self,
        request: &ApiRequest,
        context: &RpcContext,
    ) -> Result<crate::server::stream_rpc::RpcItemStream, ApiResponse> {
        use crate::server::stream_rpc::stream_refused_response;
        let app_id = context
            .app_id()
            .filter(|value| *value > 0)
            .unwrap_or(request.app_id);
        let Some(handler) = self.stream_handlers.get(&request.method_id) else {
            return Err(stream_refused_response(
                request,
                app_id,
                404,
                format!("STREAM_METHOD_NOT_FOUND_{}", request.method_id),
            ));
        };
        if let Err(reason) = Self::validate_invoke_metadata(request) {
            return Err(stream_refused_response(request, app_id, 400, reason));
        }
        if !self.auth_checker.is_authorized(request.method_id, context) {
            return Err(stream_refused_response(
                request,
                app_id,
                401,
                "Unauthorized: Authentication required".to_string(),
            ));
        }
        handler.open(context, &request.params).map_err(|e| {
            tracing::warn!(method_id = request.method_id, error = %e, "stream handler refused to open");
            stream_refused_response(request, app_id, e.error_code(), e.to_string())
        })
    }

    /// Returns whether the selected handler can use cooperative async dispatch.
    pub fn supports_async_dispatch(&self, method_id: i32) -> bool {
        self.handlers
            .get(&method_id)
            .is_some_and(|handler| handler.supports_async_dispatch())
    }

    /// Returns the server-controlled deadline for the selected handler.
    pub fn handler_timeout(&self, method_id: i32) -> Option<Duration> {
        self.handlers
            .get(&method_id)
            .map(|handler| handler.timeout())
    }

    /// 处理API请求
    ///
    /// Creates an RpcContext from the request and passes it to the handler.
    /// For now, uses placeholder values for connection_id, session_id, device_id, and user_id.
    /// These will be properly populated when integrated with MessageServer.
    ///
    /// # Authentication
    /// This method checks if the requested method requires authentication using the
    /// configured AuthChecker. If authentication is required but the context is not
    /// authenticated, it returns a 401 Unauthorized error.
    pub fn handle_request(&self, request: &ApiRequest) -> ProtocolResult<ApiResponse> {
        // Create RpcContext with placeholder values
        // TODO: These will be properly populated when integrated with MessageServer
        let context = RpcContext::builder()
            .connection_id("placeholder-connection".to_string())
            .session_id(0)
            .device_id(0)
            .user_id(None)
            .app_id((request.app_id > 0).then_some(request.app_id))
            .request_id(request.request_id)
            .method_id(request.method_id)
            .timestamp(request.request_time)
            .build();

        self.handle_request_with_context(request, &context)
    }

    /// 处理API请求（使用提供的上下文）
    ///
    /// This method is intended for use by MessageServer, which provides the actual
    /// connection, session, device, and user context.
    ///
    /// # Authentication
    /// This method checks if the requested method requires authentication using the
    /// configured AuthChecker. If authentication is required but the context is not
    /// authenticated, it returns a 401 Unauthorized error.
    ///
    /// # Arguments
    /// * `request` - The API request to handle
    /// * `context` - The RPC context with actual connection/session/device/user information
    pub fn handle_request_with_context(
        &self,
        request: &ApiRequest,
        context: &RpcContext,
    ) -> ProtocolResult<ApiResponse> {
        let handler = self
            .handlers
            .get(&request.method_id)
            .ok_or(ProtocolError::InvalidConstructorId(request.method_id))?;

        let response_time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let response_app_id = context
            .app_id()
            .filter(|value| *value > 0)
            .unwrap_or(request.app_id);

        if let Err(reason) = Self::validate_invoke_metadata(request) {
            return Ok(Self::bad_request_response(
                request,
                response_time,
                response_app_id,
                reason,
            ));
        }

        // Check authentication (Requirement 5.2, 5.3)
        if !self.auth_checker.is_authorized(request.method_id, context) {
            // Return 401 Unauthorized error
            return Ok(ApiResponse {
                request_id: request.request_id,
                method: request.method.clone(),
                response_time,
                success: false,
                app_id: response_app_id,
                result: Some(crate::protocol::api_response::Result::Error(
                    crate::protocol::ApiError {
                        code: 401,
                        message: "Unauthorized: Authentication required".to_string(),
                        details: String::new(),
                    },
                )),
            });
        }

        match handler.handle(context, &request.params) {
            Ok(data) => Ok(ApiResponse {
                request_id: request.request_id,
                method: request.method.clone(),
                response_time,
                success: true,
                app_id: response_app_id,
                result: Some(crate::protocol::api_response::Result::Data(data)),
            }),
            Err(e) => Ok(ApiResponse {
                request_id: request.request_id,
                method: request.method.clone(),
                response_time,
                success: false,
                app_id: response_app_id,
                result: Some(crate::protocol::api_response::Result::Error(
                    crate::protocol::ApiError {
                        code: e.error_code(),
                        message: e.to_string(),
                        details: e.rpc_details().to_owned(),
                    },
                )),
            }),
        }
    }

    /// Handles an opt-in asynchronous RPC request with the supplied context.
    ///
    /// Callers must check `supports_async_dispatch` before using this path so a
    /// synchronous handler cannot be mistaken for cancellable work.
    pub async fn handle_request_with_context_async(
        &self,
        request: &ApiRequest,
        context: &RpcContext,
        cancellation: RpcCancellationToken,
    ) -> ProtocolResult<ApiResponse> {
        let handler = self
            .handlers
            .get(&request.method_id)
            .ok_or(ProtocolError::InvalidConstructorId(request.method_id))?;
        let response_time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let response_app_id = context
            .app_id()
            .filter(|value| *value > 0)
            .unwrap_or(request.app_id);

        if let Err(reason) = Self::validate_invoke_metadata(request) {
            return Ok(Self::bad_request_response(
                request,
                response_time,
                response_app_id,
                reason,
            ));
        }
        if !self.auth_checker.is_authorized(request.method_id, context) {
            return Ok(ApiResponse {
                request_id: request.request_id,
                method: request.method.clone(),
                response_time,
                success: false,
                app_id: response_app_id,
                result: Some(crate::protocol::api_response::Result::Error(
                    crate::protocol::ApiError {
                        code: 401,
                        message: "Unauthorized: Authentication required".to_string(),
                        details: String::new(),
                    },
                )),
            });
        }
        if !handler.supports_async_dispatch() {
            return Err(ProtocolError::InternalError(
                "asynchronous dispatch requested for a synchronous handler".to_string(),
            ));
        }

        match handler
            .handle_async(context, &request.params, cancellation)
            .await
        {
            Ok(data) => Ok(ApiResponse {
                request_id: request.request_id,
                method: request.method.clone(),
                response_time,
                success: true,
                app_id: response_app_id,
                result: Some(crate::protocol::api_response::Result::Data(data)),
            }),
            Err(error) => Ok(ApiResponse {
                request_id: request.request_id,
                method: request.method.clone(),
                response_time,
                success: false,
                app_id: response_app_id,
                result: Some(crate::protocol::api_response::Result::Error(
                    crate::protocol::ApiError {
                        code: error.error_code(),
                        message: error.to_string(),
                        details: error.rpc_details().to_owned(),
                    },
                )),
            }),
        }
    }

    /// 获取已注册的处理器数量
    pub fn handler_count(&self) -> usize {
        self.handlers.len()
    }

    /// 检查指定方法是否已有处理器
    pub fn has_handler(&self, method_id: i32) -> bool {
        self.handlers.contains_key(&method_id)
    }
}

impl Default for RpcServer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod cancellation_tests {
    use super::RpcCancellationToken;

    #[tokio::test]
    async fn cancellation_is_observable_when_it_happens_before_the_handler_waits() {
        let cancellation = RpcCancellationToken::default();
        cancellation.cancel();
        tokio::time::timeout(
            std::time::Duration::from_millis(10),
            cancellation.cancelled(),
        )
        .await
        .expect("cancelled future must complete after an earlier cancellation");
    }
}

/// 示例RPC处理器 - 获取用户信息
pub struct GetUserInfoHandler;

impl RpcHandler for GetUserInfoHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        // 简单示例：直接回显参数
        Ok(params.to_vec())
    }

    fn method_id(&self) -> i32 {
        1001
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// 示例RPC处理器 - 发送消息
pub struct SendMessageHandler;

impl RpcHandler for SendMessageHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        if params.len() < 8 {
            return Err(ProtocolError::InvalidMessageFormat);
        }

        // 返回消息ID（演示用）
        Ok(vec![1, 2, 3, 4, 5, 6, 7, 8])
    }

    fn method_id(&self) -> i32 {
        1002
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(15)
    }
}

/// User Login RPC Handler
///
/// This handler implements user login functionality that integrates with MessageServer.
/// It performs the following actions:
/// 1. Validates user credentials (simplified for this example)
/// 2. Updates the DeviceContext with user_id after successful login
/// 3. Persists the device_id → user_id association to storage
/// 4. Updates the user registry mapping
///
/// For this example implementation:
/// - The params contain the user_id as an i64 (8 bytes) - in real app, would contain credentials
/// - We return success if the user_id is valid (> 0)
/// - The actual device context update is handled by MessageServer.handle_user_login()
///
/// # Requirements
/// Validates: Requirements 13.3, 14.1, 14.2
pub struct LoginHandler<S: crate::server::ServerStorage> {
    message_server: std::sync::Arc<crate::server::MessageServer<S>>,
}

impl<S: crate::server::ServerStorage> LoginHandler<S> {
    /// Creates a new LoginHandler with a reference to the MessageServer.
    ///
    /// # Arguments
    /// * `message_server` - Arc reference to the MessageServer for device context updates
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::{LoginHandler, MessageServer, ServerConfig, InMemoryServerStorage};
    /// use std::sync::Arc;
    ///
    /// let storage = Arc::new(InMemoryServerStorage::new());
    /// let server = Arc::new(MessageServer::new(storage, ServerConfig::default()));
    /// let login_handler = LoginHandler::new(Arc::clone(&server));
    /// ```
    pub fn new(message_server: std::sync::Arc<crate::server::MessageServer<S>>) -> Self {
        Self { message_server }
    }
}

impl<S: crate::server::ServerStorage + 'static> RpcHandler for LoginHandler<S> {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        // Parse user_id from params (simplified - in real app, would validate credentials)
        if params.len() < 8 {
            return Err(ProtocolError::InvalidMessageFormat);
        }

        let user_id = i64::from_be_bytes([
            params[0], params[1], params[2], params[3], params[4], params[5], params[6], params[7],
        ]);

        // Validate user_id (simplified validation)
        if user_id <= 0 {
            return Err(ProtocolError::InvalidMessageFormat);
        }

        // Get device_id from context
        let device_id = context.device_id();

        // Update device context with user_id using MessageServer
        // Note: This is a synchronous handler, but handle_user_login is async.
        // In a real implementation, you would use an async RPC handler trait.
        // For this example, we'll use tokio::runtime::Handle to run the async operation.
        let rt = tokio::runtime::Handle::current();
        let server = Arc::clone(&self.message_server);

        let result = rt.block_on(async move { server.handle_user_login(device_id, user_id).await });

        match result {
            Ok(disconnected_device) => {
                // Create success response
                let mut response = user_id.to_be_bytes().to_vec();

                // If a device was disconnected due to max limit, include that info
                if let Some(disconnected_id) = disconnected_device {
                    // Append disconnected device ID to response (optional)
                    response.extend_from_slice(&disconnected_id.to_be_bytes());
                }

                Ok(response)
            }
            Err(e) => Err(e),
        }
    }

    fn method_id(&self) -> i32 {
        1003 // Login method ID
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Simple Login Handler (for backward compatibility)
///
/// This is a simplified version that doesn't integrate with MessageServer.
/// Use LoginHandler<S> for full functionality.
///
/// # Requirements
/// Validates: Requirements 13.3, 14.1, 14.2
pub struct SimpleLoginHandler;

impl RpcHandler for SimpleLoginHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        // Parse user_id from params (simplified - in real app, would validate credentials)
        if params.len() < 8 {
            return Err(ProtocolError::InvalidMessageFormat);
        }

        let user_id = i64::from_be_bytes([
            params[0], params[1], params[2], params[3], params[4], params[5], params[6], params[7],
        ]);

        // Validate user_id (simplified validation)
        if user_id <= 0 {
            return Err(ProtocolError::InvalidMessageFormat);
        }

        // Return success response with user_id
        Ok(user_id.to_be_bytes().to_vec())
    }

    fn method_id(&self) -> i32 {
        1003 // Login method ID
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rpc_server_creation() {
        let server = RpcServer::new();
        assert_eq!(server.handler_count(), 0);
    }

    #[test]
    fn test_register_handler() {
        let mut server = RpcServer::new();
        server.register_handler(Box::new(GetUserInfoHandler));
        assert_eq!(server.handler_count(), 1);

        server.register_handler(Box::new(SendMessageHandler));
        assert_eq!(server.handler_count(), 2);
    }

    #[test]
    fn test_handle_request() {
        let mut server = RpcServer::new();
        server.register_handler(Box::new(SendMessageHandler));

        // Create an authenticated context for the protected method
        let context = RpcContext::builder()
            .connection_id("test-conn".to_string())
            .session_id(100)
            .device_id(200)
            .user_id(Some(1001)) // Authenticated
            .request_id(1)
            .method_id(1002)
            .timestamp(0)
            .build();

        let request = ApiRequest {
            request_id: 1,
            method: "send_message".to_string(),
            method_id: 1002,
            params: vec![1, 2, 3, 4, 5, 6, 7, 8],
            request_time: 0,
            timeout: 15,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        let response = server
            .handle_request_with_context(&request, &context)
            .unwrap();
        assert_eq!(response.request_id, 1);
        assert!(response.success);
    }

    #[test]
    fn test_handle_request_unauthenticated() {
        let mut server = RpcServer::new();
        server.register_handler(Box::new(SendMessageHandler));

        // Create an unauthenticated context for a protected method
        let context = RpcContext::builder()
            .connection_id("test-conn".to_string())
            .session_id(100)
            .device_id(200)
            .user_id(None) // Not authenticated
            .request_id(1)
            .method_id(1002)
            .timestamp(0)
            .build();

        let request = ApiRequest {
            request_id: 1,
            method: "send_message".to_string(),
            method_id: 1002,
            params: vec![1, 2, 3, 4, 5, 6, 7, 8],
            request_time: 0,
            timeout: 15,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        let response = server
            .handle_request_with_context(&request, &context)
            .unwrap();
        assert_eq!(response.request_id, 1);
        assert!(!response.success);

        // Verify it's a 401 error
        match response.result {
            Some(crate::protocol::api_response::Result::Error(error)) => {
                assert_eq!(error.code, 401);
            }
            _ => panic!("Expected error result"),
        }
    }

    #[test]
    fn test_handle_unknown_method() {
        let server = RpcServer::new();

        let request = ApiRequest {
            request_id: 1,
            method: "unknown_method".to_string(),
            method_id: 9999,
            params: vec![],
            request_time: 0,
            timeout: 10,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        let result = server.handle_request(&request);
        assert!(result.is_err());
        match result {
            Err(ProtocolError::InvalidConstructorId(id)) => assert_eq!(id, 9999),
            _ => panic!("Expected InvalidConstructorId error"),
        }
    }

    #[test]
    fn test_invoke_with_layer_requires_positive_layer() {
        let mut server = RpcServer::new();
        server.register_handler(Box::new(GetUserInfoHandler));

        let context = RpcContext::builder()
            .connection_id("test-conn".to_string())
            .session_id(100)
            .device_id(200)
            .user_id(Some(1001))
            .request_id(1)
            .method_id(1001)
            .timestamp(0)
            .build();

        let request = ApiRequest {
            request_id: 1,
            method: "get_user_info".to_string(),
            method_id: 1001,
            params: vec![],
            request_time: 0,
            timeout: 10,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeWithLayer as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        let response = server
            .handle_request_with_context(&request, &context)
            .expect("request should return response");
        assert!(!response.success);
        match response.result {
            Some(crate::protocol::api_response::Result::Error(error)) => {
                assert_eq!(error.code, 400);
                assert_eq!(error.message, "INVOKE_LAYER_REQUIRED_FOR_WITH_LAYER");
            }
            _ => panic!("Expected error result"),
        }
    }

    #[test]
    fn test_invalid_invoke_mode_returns_bad_request() {
        let mut server = RpcServer::new();
        server.register_handler(Box::new(GetUserInfoHandler));

        let context = RpcContext::builder()
            .connection_id("test-conn".to_string())
            .session_id(100)
            .device_id(200)
            .user_id(Some(1001))
            .request_id(1)
            .method_id(1001)
            .timestamp(0)
            .build();

        let request = ApiRequest {
            request_id: 1,
            method: "get_user_info".to_string(),
            method_id: 1001,
            params: vec![],
            request_time: 0,
            timeout: 10,
            app_id: 0,
            invoke_mode: 99,
            invoke_layer: 0,
            invoke_scope: None,
        };

        let response = server
            .handle_request_with_context(&request, &context)
            .expect("request should return response");
        assert!(!response.success);
        match response.result {
            Some(crate::protocol::api_response::Result::Error(error)) => {
                assert_eq!(error.code, 400);
                assert_eq!(error.message, "INVALID_INVOKE_MODE_99");
            }
            _ => panic!("Expected error result"),
        }
    }

    #[test]
    fn test_invoke_scope_messages_range_requires_range() {
        let mut server = RpcServer::new();
        server.register_handler(Box::new(GetUserInfoHandler));

        let context = RpcContext::builder()
            .connection_id("test-conn".to_string())
            .session_id(100)
            .device_id(200)
            .user_id(Some(1001))
            .request_id(1)
            .method_id(1001)
            .timestamp(0)
            .build();

        let request = ApiRequest {
            request_id: 1,
            method: "get_user_info".to_string(),
            method_id: 1001,
            params: vec![],
            request_time: 0,
            timeout: 10,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: Some(crate::protocol::InvokeScope {
                scope: Some(invoke_scope::Scope::MessagesRange(
                    crate::protocol::InvokeScopeMessagesRange { range: None },
                )),
            }),
        };

        let response = server
            .handle_request_with_context(&request, &context)
            .expect("request should return response");
        assert!(!response.success);
        match response.result {
            Some(crate::protocol::api_response::Result::Error(error)) => {
                assert_eq!(error.code, 400);
                assert_eq!(error.message, "INVOKE_SCOPE_MESSAGES_RANGE_REQUIRED");
            }
            _ => panic!("Expected error result"),
        }
    }

    #[test]
    fn test_invoke_scope_after_msg_id_requires_positive_value() {
        let mut server = RpcServer::new();
        server.register_handler(Box::new(GetUserInfoHandler));

        let context = RpcContext::builder()
            .connection_id("test-conn".to_string())
            .session_id(100)
            .device_id(200)
            .user_id(Some(1001))
            .request_id(1)
            .method_id(1001)
            .timestamp(0)
            .build();

        let request = ApiRequest {
            request_id: 1,
            method: "get_user_info".to_string(),
            method_id: 1001,
            params: vec![],
            request_time: 0,
            timeout: 10,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: Some(crate::protocol::InvokeScope {
                scope: Some(invoke_scope::Scope::AfterMsgId(0)),
            }),
        };

        let response = server
            .handle_request_with_context(&request, &context)
            .expect("request should return response");
        assert!(!response.success);
        match response.result {
            Some(crate::protocol::api_response::Result::Error(error)) => {
                assert_eq!(error.code, 400);
                assert_eq!(error.message, "INVOKE_SCOPE_AFTER_MSG_ID_REQUIRED");
            }
            _ => panic!("Expected error result"),
        }
    }

    #[test]
    fn test_invoke_scope_after_msgs_requires_non_empty_positive_ids() {
        let mut server = RpcServer::new();
        server.register_handler(Box::new(GetUserInfoHandler));

        let context = RpcContext::builder()
            .connection_id("test-conn".to_string())
            .session_id(100)
            .device_id(200)
            .user_id(Some(1001))
            .request_id(1)
            .method_id(1001)
            .timestamp(0)
            .build();

        let request = ApiRequest {
            request_id: 1,
            method: "get_user_info".to_string(),
            method_id: 1001,
            params: vec![],
            request_time: 0,
            timeout: 10,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: Some(crate::protocol::InvokeScope {
                scope: Some(invoke_scope::Scope::AfterMsgs(
                    crate::protocol::InvokeScopeAfterMsgs { msg_ids: vec![] },
                )),
            }),
        };

        let response = server
            .handle_request_with_context(&request, &context)
            .expect("request should return response");
        assert!(!response.success);
        match response.result {
            Some(crate::protocol::api_response::Result::Error(error)) => {
                assert_eq!(error.code, 400);
                assert_eq!(error.message, "INVOKE_SCOPE_AFTER_MSG_IDS_REQUIRED");
            }
            _ => panic!("Expected error result"),
        }
    }

    #[test]
    fn test_simple_login_handler() {
        let handler = SimpleLoginHandler;

        // Test valid login
        let user_id = 12345i64;
        let params = user_id.to_be_bytes().to_vec();
        let context = RpcContext::builder()
            .connection_id("test-conn".to_string())
            .session_id(100)
            .device_id(200)
            .user_id(None)
            .request_id(1)
            .method_id(1003)
            .timestamp(0)
            .build();

        let result = handler.handle(&context, &params);
        assert!(result.is_ok());

        let response_data = result.unwrap();
        let response_user_id = i64::from_be_bytes([
            response_data[0],
            response_data[1],
            response_data[2],
            response_data[3],
            response_data[4],
            response_data[5],
            response_data[6],
            response_data[7],
        ]);
        assert_eq!(response_user_id, user_id);
    }

    #[test]
    fn test_simple_login_handler_invalid_params() {
        let handler = SimpleLoginHandler;

        // Test with insufficient params
        let params = vec![1, 2, 3]; // Too short
        let context = RpcContext::builder()
            .connection_id("test-conn".to_string())
            .session_id(100)
            .device_id(200)
            .user_id(None)
            .request_id(1)
            .method_id(1003)
            .timestamp(0)
            .build();

        let result = handler.handle(&context, &params);
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ProtocolError::InvalidMessageFormat
        ));
    }

    #[test]
    fn test_simple_login_handler_invalid_user_id() {
        let handler = SimpleLoginHandler;

        // Test with invalid user_id (0)
        let user_id = 0i64;
        let params = user_id.to_be_bytes().to_vec();
        let context = RpcContext::builder()
            .connection_id("test-conn".to_string())
            .session_id(100)
            .device_id(200)
            .user_id(None)
            .request_id(1)
            .method_id(1003)
            .timestamp(0)
            .build();

        let result = handler.handle(&context, &params);
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            ProtocolError::InvalidMessageFormat
        ));
    }
}

#[cfg(test)]
mod property_tests {
    use super::*;
    use crate::protocol::ApiMethodId;
    use proptest::prelude::*;
    use std::sync::{Arc, Mutex};

    /// Test handler that captures the context for verification
    struct ContextCapturingHandler {
        method_id: i32,
        captured_context: Arc<Mutex<Option<RpcContext>>>,
    }

    impl ContextCapturingHandler {
        fn new(method_id: i32, captured_context: Arc<Mutex<Option<RpcContext>>>) -> Self {
            Self {
                method_id,
                captured_context,
            }
        }
    }

    impl RpcHandler for ContextCapturingHandler {
        fn handle(&self, context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
            *self.captured_context.lock().unwrap() = Some(context.clone());
            Ok(vec![])
        }

        fn method_id(&self) -> i32 {
            self.method_id
        }

        fn timeout(&self) -> Duration {
            Duration::from_secs(10)
        }
    }

    proptest! {
        /// **Feature: message-client-server, Property 12: RPC Handler Context Completeness**
        /// **Validates: Requirements 4.1, 4.2, 4.3, 4.5**
        ///
        /// For any RPC call, verify RpcContext contains all required fields:
        /// - connection_id (non-empty)
        /// - session_id
        /// - device_id
        /// - request_id
        /// - method_id
        /// - timestamp
        #[test]
        fn prop_rpc_context_completeness(
            request_id in 1i64..1000000i64,
            method_id in 1000i32..2000i32,
            params in prop::collection::vec(any::<u8>(), 0..100),
            request_time in 0i64..2000000000i64,
            user_id in 1i64..1000000i64,
        ) {
            // Create a server with a context-capturing handler
            let mut server = RpcServer::new();
            let captured_context = Arc::new(Mutex::new(None));
            let handler = ContextCapturingHandler::new(method_id, Arc::clone(&captured_context));
            server.register_handler(Box::new(handler));

            // Create an authenticated context so the handler will be invoked
            let context = RpcContext::builder()
                .connection_id("test-connection".to_string())
                .session_id(100)
                .device_id(200)
                .user_id(Some(user_id))  // Authenticated
                .request_id(request_id)
                .method_id(method_id)
                .timestamp(request_time)
                .build();

            // Create and handle a request
            let request = ApiRequest {
                request_id,
                method: format!("method_{}", method_id),
                method_id,
                params,
                request_time,
                timeout: 10,
                app_id: 0,
                invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
                invoke_layer: 0,
            invoke_scope: None,
            };

            let result = server.handle_request_with_context(&request, &context);
            prop_assert!(result.is_ok(), "Request handling should succeed");

            // Verify the context was captured and contains all required fields
            let captured = captured_context.lock().unwrap().clone();
            prop_assert!(captured.is_some(), "Context should be captured");

            let captured_ctx = captured.unwrap();

            // Requirement 4.1: connection_id must be present and non-empty
            prop_assert!(!captured_ctx.connection_id().is_empty(),
                "connection_id must be non-empty");

            // Requirement 4.2: session_id must be present
            // (We check it exists by accessing it - no panic means it's there)
            let _ = captured_ctx.session_id();

            // Requirement 4.3: device_id must be present
            let _ = captured_ctx.device_id();

            // Requirement 4.5: request_id must match the request
            prop_assert_eq!(captured_ctx.request_id(), request_id,
                "request_id in context must match request");

            // Requirement 4.5: method_id must match the request
            prop_assert_eq!(captured_ctx.method_id(), method_id,
                "method_id in context must match request");

            // Requirement 4.5: timestamp must be present and valid
            prop_assert!(captured_ctx.timestamp() >= 0,
                "timestamp must be non-negative");
        }

        /// **Feature: message-client-server, Property 15: Protected Method Requires Authentication**
        /// **Validates: Requirements 3.7, 5.2**
        ///
        /// For any protected method called without authentication, verify 401 error is returned.
        #[test]
        fn prop_protected_method_requires_authentication(
            request_id in 1i64..1000000i64,
            // Use method IDs that are NOT handshake methods (protected methods)
            method_id in prop::sample::select(vec![
                1001i32, 1002, 1003, 2001, 2002, 3001, 3002, 4001, 5001
            ]),
            params in prop::collection::vec(any::<u8>(), 0..100),
            request_time in 0i64..2000000000i64,
            device_id in 1i64..1000000i64,
            session_id in 1i64..1000000i64,
        ) {
            // Create a server with default auth checker
            let mut server = RpcServer::new();

            // Register a handler for the method
            let captured_context = Arc::new(Mutex::new(None));
            let handler = ContextCapturingHandler::new(method_id, Arc::clone(&captured_context));
            server.register_handler(Box::new(handler));

            // Create an unauthenticated context (user_id = None)
            let unauthenticated_context = RpcContext::builder()
                .connection_id(format!("conn-{}", device_id))
                .session_id(session_id)
                .device_id(device_id)
                .user_id(None)  // No user_id = unauthenticated
                .request_id(request_id)
                .method_id(method_id)
                .timestamp(request_time)
                .build();

            // Create a request
            let request = ApiRequest {
                request_id,
                method: format!("method_{}", method_id),
                method_id,
                params,
                request_time,
                timeout: 10,
                app_id: 0,
                invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
                invoke_layer: 0,
            invoke_scope: None,
            };

            // Handle the request with unauthenticated context
            let response = server.handle_request_with_context(&request, &unauthenticated_context)?;

            // Verify 401 error is returned
            prop_assert!(!response.success, "Response should indicate failure");
            prop_assert_eq!(response.request_id, request_id, "Response should have matching request_id");

            // Check that the error is a 401 Unauthorized
            match response.result {
                Some(crate::protocol::api_response::Result::Error(error)) => {
                    prop_assert_eq!(error.code, 401, "Error code should be 401 Unauthorized");
                    prop_assert!(error.message.contains("Unauthorized") || error.message.contains("Authentication"),
                        "Error message should indicate authentication is required");
                }
                _ => {
                    return Err(proptest::test_runner::TestCaseError::fail(
                        "Expected error result, got data or no result"
                    ));
                }
            }

            // Verify the handler was NOT invoked (context should not be captured)
            let captured = captured_context.lock().unwrap().clone();
            prop_assert!(captured.is_none(), "Handler should not be invoked for unauthenticated protected method");
        }

        /// **Feature: message-client-server, Property 16: Public Method Allows Unauthenticated Access**
        /// **Validates: Requirements 5.3**
        ///
        /// For any public method called without authentication, verify request is processed normally.
        #[test]
        fn prop_public_method_allows_unauthenticated_access(
            request_id in 1i64..1000000i64,
            // The default public method (the wire2 handshake is not an RPC any more)
            method_id in prop::sample::select(vec![
                ApiMethodId::ApiAuthImportwebtokenauthorization as i32,
            ]),
            params in prop::collection::vec(any::<u8>(), 0..100),
            request_time in 0i64..2000000000i64,
            device_id in 1i64..1000000i64,
            session_id in 1i64..1000000i64,
        ) {
            // Create a server with default auth checker
            let mut server = RpcServer::new();

            // Register a handler for the method
            let captured_context = Arc::new(Mutex::new(None));
            let handler = ContextCapturingHandler::new(method_id, Arc::clone(&captured_context));
            server.register_handler(Box::new(handler));

            // Create an unauthenticated context (user_id = None)
            let unauthenticated_context = RpcContext::builder()
                .connection_id(format!("conn-{}", device_id))
                .session_id(session_id)
                .device_id(device_id)
                .user_id(None)  // No user_id = unauthenticated
                .request_id(request_id)
                .method_id(method_id)
                .timestamp(request_time)
                .build();

            // Create a request
            let request = ApiRequest {
                request_id,
                method: format!("method_{}", method_id),
                method_id,
                params,
                request_time,
                timeout: 10,
                app_id: 0,
                invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
                invoke_layer: 0,
            invoke_scope: None,
            };

            // Handle the request with unauthenticated context
            let response = server.handle_request_with_context(&request, &unauthenticated_context)?;

            // Verify request is processed normally (success)
            prop_assert!(response.success, "Public method should be processed successfully without authentication");
            prop_assert_eq!(response.request_id, request_id, "Response should have matching request_id");

            // Verify the result is data (not an error)
            match response.result {
                Some(crate::protocol::api_response::Result::Data(_)) => {
                    // Success - this is what we expect
                }
                Some(crate::protocol::api_response::Result::Error(error)) => {
                    return Err(proptest::test_runner::TestCaseError::fail(
                        format!("Expected successful response, got error: {} - {}", error.code, error.message)
                    ));
                }
                None => {
                    return Err(proptest::test_runner::TestCaseError::fail(
                        "Expected data result, got no result"
                    ));
                }
            }

            // Verify the handler WAS invoked (context should be captured)
            let captured = captured_context.lock().unwrap().clone();
            prop_assert!(captured.is_some(), "Handler should be invoked for public method");
        }
    }
}
