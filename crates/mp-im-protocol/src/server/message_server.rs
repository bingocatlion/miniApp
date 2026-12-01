//! Message Server Module
//!
//! This module provides the MessageServer for handling client connections,
//! RPC routing, and message broadcasting over the wire2 transport (ADR-0019):
//! Noise_XK_25519_ChaChaPoly_SHA256 handshake, AEAD records, 0xAB57 frames.
//!
//! # Requirements
//! - 3.1: Automatically respond to Ping messages with Pong (wire2 PING/PONG, answered by the session)
//! - 3.2: Process the wire2 handshake (HS_INIT/HS_RESP/HS_FINISH)

use crate::server::{
    ConnectionRole, OnlineDeviceRegistry, OnlineRegistryConfig, RpcServer, ServerKeyManager,
    ServerMessageIdGenerator, ServerStorage,
};
use crate::time::Duration;
use crate::wire2::channel::SecureSink;
use crate::wire2::{uk, Fields, WireMessage};
use std::any::Any;
use std::sync::Arc;

/// Session id of a wire2 channel at the Uk dispatch layer (one logical session per connection).
pub const WIRE2_SESSION_ID: i64 = 1;

/// Configuration for MessageServer.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// Maximum number of concurrent devices per user.
    /// None means unlimited devices.
    pub max_devices_per_user: Option<usize>,

    /// Lifetime of persisted device records (no traffic keys are derived from it; every connection runs a
    /// fresh Noise handshake).
    pub session_key_ttl: Duration,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            max_devices_per_user: None, // Unlimited by default
            session_key_ttl: Duration::from_secs(365 * 24 * 3600), // 1 year
        }
    }
}

/// Message Server for handling client connections and message routing.
///
/// The MessageServer provides:
/// - wire2 handshake and AEAD sessions (via [`ServerKeyManager`] endpoints)
/// - RPC request routing with authentication checking
/// - Message broadcasting to users and devices (sealed PUSH messages)
/// - Online device registry management
///
/// # Example
/// ```
/// use mp_im_protocol::server::{MessageServer, ServerConfig, InMemoryServerStorage};
/// use std::sync::Arc;
///
/// let storage = Arc::new(InMemoryServerStorage::new());
/// let config = ServerConfig::default();
/// let server = MessageServer::new(storage, config);
/// ```
pub struct MessageServer<S: ServerStorage> {
    /// Persistent storage for device records
    storage: Arc<S>,

    /// wire2 static keys and per-connection endpoints
    key_manager: ServerKeyManager,

    /// RPC server for routing API requests
    rpc_server: RpcServer,

    /// Online device registry (combines DeviceRegistry and UserRegistry)
    online_registry: Arc<OnlineDeviceRegistry>,

    /// Server configuration
    config: ServerConfig,

    /// Server-side message ID generator for the L1 delivery ack (`messages.msgsAck`) of pushes.
    message_id_generator: ServerMessageIdGenerator,

    /// wire2 credential verification + resume tokens for [`Self::handle_connection`] (`None` = only
    /// registered device associations authenticate a channel).
    session_auth: Option<Arc<crate::server::session_auth::Wire2SessionAuth>>,
}

impl<S: ServerStorage> MessageServer<S> {
    fn panic_payload_to_string(payload: Box<dyn Any + Send>) -> String {
        if let Some(msg) = payload.downcast_ref::<&str>() {
            (*msg).to_string()
        } else if let Some(msg) = payload.downcast_ref::<String>() {
            msg.clone()
        } else {
            "unknown panic payload".to_string()
        }
    }

    /// Creates a new MessageServer; wire2 keys come from `MP_WIRE2_SERVER_STATIC_KEYS` or, when unset, an
    /// ephemeral development key (see [`ServerKeyManager::default`]).
    pub fn new(storage: Arc<S>, config: ServerConfig) -> Self
    where
        S: Clone,
    {
        Self::with_key_manager(storage, config, ServerKeyManager::default())
    }

    /// Creates a new MessageServer with explicit wire2 keys.
    pub fn with_key_manager(
        storage: Arc<S>,
        config: ServerConfig,
        key_manager: ServerKeyManager,
    ) -> Self {
        let registry_config = OnlineRegistryConfig {
            max_devices_per_user: config.max_devices_per_user,
        };
        Self {
            storage,
            key_manager,
            rpc_server: RpcServer::new(),
            online_registry: Arc::new(OnlineDeviceRegistry::new(registry_config)),
            config,
            message_id_generator: ServerMessageIdGenerator::with_defaults(),
            session_auth: None,
        }
    }

    /// Install the credential verifier used for msg3 `ClientAuth` and `wire.Authenticate` (wire2-spec §11).
    pub fn set_session_authenticator(
        &mut self,
        authenticator: Arc<dyn crate::server::session_auth::SessionAuthenticator>,
    ) {
        self.session_auth = Some(Arc::new(
            crate::server::session_auth::Wire2SessionAuth::new(authenticator),
        ));
    }

    /// The installed session authentication orchestrator, if any.
    pub fn session_auth(&self) -> Option<&Arc<crate::server::session_auth::Wire2SessionAuth>> {
        self.session_auth.as_ref()
    }

    /// Initialize platform-specific server functionality
    ///
    /// This method performs platform-specific initialization:
    /// - Native platforms: Full server functionality available
    /// - WASM platforms: Server functionality not supported (will return error)
    ///
    /// # Returns
    /// * `Ok(())` - Initialization successful
    /// * `Err(ProtocolError)` - Initialization failed or platform not supported
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::{MessageServer, ServerConfig, InMemoryServerStorage};
    /// use std::sync::Arc;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let storage = Arc::new(InMemoryServerStorage::new());
    /// let mut server = MessageServer::new(storage, ServerConfig::default());
    /// server.initialize_platform().await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn initialize_platform(&mut self) -> crate::error::ProtocolResult<()> {
        #[cfg(target_arch = "wasm32")]
        {
            // WASM平台不支持服务器功能
            return Err(crate::error::ProtocolError::InternalError(
                "MessageServer is not supported on WASM platform. Use MessageClient instead."
                    .to_string(),
            ));
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            // Native平台特定初始化
            use crate::platform::initialize_platform;
            initialize_platform().await?;

            // 验证平台功能
            if !crate::platform::supports_server() {
                return Err(crate::error::ProtocolError::InternalError(
                    "Server functionality not available on this platform".to_string(),
                ));
            }

            tracing::info!("MessageServer initialized for Native platform");
            tracing::info!(
                "Server configuration: max_devices_per_user = {:?}, session_key_ttl = {:?}",
                self.config.max_devices_per_user,
                self.config.session_key_ttl
            );
        }

        Ok(())
    }

    /// Gets the list of online device IDs for a specific user.
    ///
    /// # Arguments
    /// * `user_id` - The user identifier
    ///
    /// # Returns
    /// A vector of device_ids for the user, or an empty vector if the user has no online devices.
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::{MessageServer, ServerConfig, InMemoryServerStorage};
    /// use std::sync::Arc;
    ///
    /// let storage = Arc::new(InMemoryServerStorage::new());
    /// let server = MessageServer::new(storage, ServerConfig::default());
    ///
    /// let devices = server.get_online_devices(12345);
    /// assert_eq!(devices.len(), 0); // No devices online yet
    /// ```
    pub fn get_online_devices(&self, user_id: i64) -> Vec<i64> {
        self.online_registry.get_user_devices(user_id)
    }

    /// Gets the device context for a specific device.
    ///
    /// # Arguments
    /// * `device_id` - The device identifier
    ///
    /// # Returns
    /// Some(DeviceContext) if the device is online, None otherwise.
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::{MessageServer, ServerConfig, InMemoryServerStorage};
    /// use std::sync::Arc;
    ///
    /// let storage = Arc::new(InMemoryServerStorage::new());
    /// let server = MessageServer::new(storage, ServerConfig::default());
    ///
    /// let context = server.get_device_context(12345);
    /// assert!(context.is_none()); // Device not online
    /// ```
    pub fn get_device_context(&self, device_id: i64) -> Option<crate::server::DeviceContext> {
        self.online_registry.get_device_context(device_id)
    }

    /// Gets a reference to the storage.
    ///
    /// This is useful for testing and advanced use cases.
    pub fn storage(&self) -> &Arc<S> {
        &self.storage
    }

    /// Gets the wire2 key manager (static keys, rotation, endpoints).
    pub fn key_manager(&self) -> &ServerKeyManager {
        &self.key_manager
    }

    /// Gets a mutable reference to the RPC server.
    ///
    /// This allows registering RPC handlers.
    ///
    /// # Example
    /// ```ignore
    /// use mp_im_protocol::server::{MessageServer, ServerConfig, InMemoryServerStorage, GetUserInfoHandler};
    /// use std::sync::Arc;
    ///
    /// let storage = Arc::new(InMemoryServerStorage::new());
    /// let mut server = MessageServer::new(storage, ServerConfig::default());
    ///
    /// // Register an RPC handler
    /// server.rpc_server_mut().register_handler(Box::new(GetUserInfoHandler));
    /// ```
    pub fn rpc_server_mut(&mut self) -> &mut RpcServer {
        &mut self.rpc_server
    }

    /// Gets a reference to the RPC server.
    pub fn rpc_server(&self) -> &RpcServer {
        &self.rpc_server
    }

    /// Gets a reference to the online registry.
    ///
    /// This is useful for testing and advanced use cases.
    pub fn online_registry(&self) -> &Arc<OnlineDeviceRegistry> {
        &self.online_registry
    }

    /// Gets the server configuration.
    pub fn config(&self) -> &ServerConfig {
        &self.config
    }

    /// Gets the number of online devices.
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::{MessageServer, ServerConfig, InMemoryServerStorage};
    /// use std::sync::Arc;
    ///
    /// let storage = Arc::new(InMemoryServerStorage::new());
    /// let server = MessageServer::new(storage, ServerConfig::default());
    ///
    /// assert_eq!(server.online_device_count(), 0);
    /// ```
    pub fn online_device_count(&self) -> usize {
        self.online_registry.device_count()
    }

    /// Gets the number of online users (users with at least one device).
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::{MessageServer, ServerConfig, InMemoryServerStorage};
    /// use std::sync::Arc;
    ///
    /// let storage = Arc::new(InMemoryServerStorage::new());
    /// let server = MessageServer::new(storage, ServerConfig::default());
    ///
    /// assert_eq!(server.online_user_count(), 0);
    /// ```
    pub fn online_user_count(&self) -> usize {
        self.online_registry.user_count()
    }

    /// Executes an RPC handler on an isolated OS thread.
    ///
    /// Some backend handlers bridge async repositories from a synchronous `RpcHandler`
    /// by creating/blocking runtimes internally. Running those handlers directly on the
    /// websocket runtime thread can panic ("Cannot block the current thread from within
    /// a runtime"). Executing them on a dedicated thread avoids that runtime conflict.
    fn execute_rpc_handler(
        &self,
        request: &crate::protocol::ApiRequest,
        context: &crate::rpc_context::RpcContext,
    ) -> crate::error::ProtocolResult<crate::protocol::ApiResponse> {
        let joined = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        self.rpc_server
                            .handle_request_with_context(request, context)
                    }))
                })
                .join()
        });

        match joined {
            Ok(Ok(result)) => result,
            Ok(Err(payload)) => {
                let panic_message = Self::panic_payload_to_string(payload);
                tracing::error!("RPC handler panicked: {}", panic_message);
                Err(crate::error::ProtocolError::InternalError(format!(
                    "RPC handler panicked: {}",
                    panic_message
                )))
            }
            Err(payload) => {
                let panic_message = Self::panic_payload_to_string(payload);
                tracing::error!("RPC handler worker thread panicked: {}", panic_message);
                Err(crate::error::ProtocolError::InternalError(format!(
                    "RPC handler worker thread panicked: {}",
                    panic_message
                )))
            }
        }
    }

    /// Executes an opt-in asynchronous RPC handler with a server-controlled,
    /// cooperative deadline. Synchronous handlers continue through
    /// `execute_rpc_handler` because an outer timeout cannot cancel them.
    async fn execute_async_rpc_handler(
        &self,
        request: &crate::protocol::ApiRequest,
        context: &crate::rpc_context::RpcContext,
    ) -> crate::error::ProtocolResult<crate::protocol::ApiResponse> {
        let timeout = self.rpc_server.handler_timeout(request.method_id).ok_or(
            crate::error::ProtocolError::InvalidConstructorId(request.method_id),
        )?;
        let cancellation = crate::server::rpc::RpcCancellationToken::default();
        let dispatch = self.rpc_server.handle_request_with_context_async(
            request,
            context,
            cancellation.clone(),
        );
        tokio::pin!(dispatch);

        tokio::select! {
            response = &mut dispatch => response,
            _ = tokio::time::sleep(timeout) => {
                cancellation.cancel();
                let _ = tokio::time::timeout(Duration::from_millis(100), &mut dispatch).await;
                let response_time = crate::time::SystemTime::now()
                    .duration_since(crate::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs() as i64;
                Ok(Self::api_error_response(
                    request,
                    response_time,
                    context.app_id().unwrap_or(request.app_id),
                    408,
                    "RPC_DEADLINE_EXCEEDED",
                ))
            }
        }
    }

    fn api_error_response(
        request: &crate::protocol::ApiRequest,
        response_time: i64,
        app_id: i64,
        code: i32,
        message: impl Into<String>,
    ) -> crate::protocol::ApiResponse {
        crate::protocol::ApiResponse {
            request_id: request.request_id,
            method: request.method.clone(),
            response_time,
            success: false,
            app_id,
            result: Some(crate::protocol::api_response::Result::Error(
                crate::protocol::ApiError {
                    code,
                    message: message.into(),
                    details: String::new(),
                },
            )),
        }
    }

    fn ensure_rpc_connection_context(
        &self,
        connection_id: &str,
        device_id: i64,
        session_id: i64,
    ) -> crate::error::ProtocolResult<()> {
        if let Some(context) = self.online_registry.get_connection_context(connection_id) {
            if context.device_id != device_id
                || (context.session_id != 0 && context.session_id != session_id)
            {
                return Err(crate::error::ProtocolError::RpcError {
                    code: 401,
                    message: "CONNECTION_SESSION_MISMATCH".to_string(),
                });
            }
            return Ok(());
        }

        let device_context = self
            .online_registry
            .get_device_context(device_id)
            .ok_or_else(|| {
                crate::error::ProtocolError::InternalError(format!(
                    "Device {} not found in registry",
                    device_id
                ))
            })?;
        self.online_registry().register_connection_context(
            crate::server::ConnectionContext::from_device_context(
                connection_id.to_string(),
                session_id,
                ConnectionRole::Pending,
                &device_context,
            ),
        );
        Ok(())
    }

    /// Bind one transport connection to a server-verified authorization
    /// session. The caller must have already validated the signed token.
    // Established public signature used by callers; bundling args would change the API.
    #[allow(clippy::too_many_arguments)]
    pub fn bind_authenticated_connection(
        &self,
        connection_id: &str,
        device_id: i64,
        session_id: i64,
        user_id: i64,
        app_id: i64,
        auth_session_id: String,
        tenant_id: String,
    ) -> crate::error::ProtocolResult<()> {
        self.online_registry
            .bind_authenticated_connection(
                connection_id,
                device_id,
                session_id,
                user_id,
                app_id,
                auth_session_id,
                tenant_id,
            )
            .map_err(|_| crate::error::ProtocolError::RpcError {
                code: 401,
                message: "AUTHENTICATED_CONNECTION_BINDING_REJECTED".to_string(),
            })?;
        Ok(())
    }

    fn classify_api_request_connection_role(
        &self,
        connection_id: &str,
        request: &crate::protocol::ApiRequest,
    ) -> Result<ConnectionRole, crate::protocol::ApiError> {
        let invoke_mode = match crate::protocol::ApiInvokeModeValue::try_from(request.invoke_mode) {
            Ok(mode) => mode,
            Err(_) => {
                return Err(crate::protocol::ApiError {
                    code: 400,
                    message: format!("INVALID_INVOKE_MODE_{}", request.invoke_mode),
                    details: String::new(),
                });
            }
        };

        let is_file_method =
            crate::file_transfer_methods::is_file_transfer_rpc_method_id(request.method_id);
        let without_updates =
            invoke_mode == crate::protocol::ApiInvokeModeValue::ApiInvokeModeWithoutUpdates;
        let forbidden = |reason: &str| crate::protocol::ApiError {
            code: 403,
            message: reason.to_owned(),
            details: String::new(),
        };

        if is_file_method {
            let requested = if without_updates {
                ConnectionRole::FileTransferOnly
            } else {
                ConnectionRole::Pending
            };
            return match self
                .online_registry
                .select_connection_role(connection_id, requested)
            {
                Some(ConnectionRole::Normal) => {
                    Err(forbidden("NORMAL_CONNECTION_REJECTS_FILE_RPC"))
                }
                _ if !without_updates => {
                    Err(forbidden("FILE_RPC_REQUIRES_WITHOUT_UPDATES_CONNECTION"))
                }
                Some(role) => Ok(role),
                None => Err(forbidden("UNKNOWN_CONNECTION_FOR_FILE_RPC")),
            };
        }

        if without_updates {
            return Err(forbidden("WITHOUT_UPDATES_ONLY_ALLOWS_FILE_RPC"));
        }

        match self
            .online_registry
            .select_connection_role(connection_id, ConnectionRole::Normal)
        {
            Some(ConnectionRole::FileTransferOnly) => {
                Err(forbidden("FILE_TRANSFER_CONNECTION_REJECTS_NON_FILE_RPC"))
            }
            Some(role) => Ok(role),
            None => Err(forbidden("UNKNOWN_CONNECTION_FOR_RPC")),
        }
    }

    /// Dispatches one `ApiRequest` received on an established wire2 channel that is bound to a connection
    /// context (backend gateway path).
    ///
    /// The request arrived inside an AEAD-authenticated REQUEST record, so no decryption happens here. The
    /// method checks the connection binding, the app scope and the connection role, builds the [`RpcContext`]
    /// and invokes the registered handler.
    ///
    /// # Returns
    /// * `Ok(ApiResponse)` - handler response or a business `ApiError`
    /// * `Err(ProtocolError)` - binding violations (e.g. `CONNECTION_SESSION_MISMATCH`, `APP_ID_MISMATCH`)
    ///
    /// [`RpcContext`]: crate::rpc_context::RpcContext
    pub async fn dispatch_api_request(
        &self,
        api_request: crate::protocol::ApiRequest,
        device_id: i64,
        session_id: i64,
        connection_id: String,
    ) -> crate::error::ProtocolResult<crate::protocol::ApiResponse> {
        use crate::protocol::ApiMethodId;
        use crate::rpc_context::RpcContext;

        self.ensure_rpc_connection_context(&connection_id, device_id, session_id)?;

        // Identity comes from the concrete connection, never from a sibling connection of the same device.
        let connection_context = self
            .online_registry
            .get_connection_context(&connection_id)
            .ok_or_else(|| crate::error::ProtocolError::RpcError {
                code: 401,
                message: "CONNECTION_CONTEXT_MISSING".to_string(),
            })?;
        let user_id = connection_context.user_id;
        let session_app_id = connection_context.app_id;
        let message_envelope_v2 = connection_context.message_envelope_v2();
        let delivered_inbox_qts = connection_context.delivered_inbox_qts();
        let envelope_connection_sync = connection_context.envelope_connection_sync();
        let auth_session_id = connection_context.auth_session_id;
        let tenant_id = connection_context.tenant_id;
        let request_app_id = (api_request.app_id > 0).then_some(api_request.app_id);

        // A bound app_id always wins; a different app_id in the request is rejected.
        let app_id = if let Some(bound) = session_app_id {
            if let Some(from_request) = request_app_id {
                if bound != from_request {
                    tracing::warn!(
                        "dispatch_api_request REJECTED: app_id mismatch session_app_id={} request_app_id={} request_id={} device_id={}",
                        bound,
                        from_request,
                        api_request.request_id,
                        device_id
                    );
                    return Err(crate::error::ProtocolError::RpcError {
                        code: 403,
                        message: format!(
                            "APP_ID_MISMATCH: session bound to app_id={}, request sent app_id={}",
                            bound, from_request
                        ),
                    });
                }
            }
            Some(bound)
        } else {
            request_app_id
        };
        let method_name = match ApiMethodId::try_from(api_request.method_id) {
            Ok(method) => method.as_str_name(),
            Err(_) => "API_METHOD_UNKNOWN",
        };
        tracing::info!(
            "dispatch_api_request: request_id={} method_id={} method_name={} device_id={} session_id={} user_id={:?} app_id={:?}",
            api_request.request_id,
            api_request.method_id,
            method_name,
            device_id,
            session_id,
            user_id,
            app_id
        );

        let response_time = crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let response_app_id = app_id.unwrap_or(api_request.app_id);

        let role = match self.classify_api_request_connection_role(&connection_id, &api_request) {
            Ok(role) => role,
            Err(error) => {
                tracing::warn!(
                    "dispatch_api_request rejected request_id={} method_id={} connection_id={}: {}",
                    api_request.request_id,
                    api_request.method_id,
                    connection_id,
                    error.message
                );
                return Ok(Self::api_error_response(
                    &api_request,
                    response_time,
                    response_app_id,
                    error.code,
                    error.message,
                ));
            }
        };
        tracing::debug!(
            "dispatch_api_request classified connection_id={} as {:?} for method_id={}",
            connection_id,
            role,
            api_request.method_id
        );

        let rpc_context = RpcContext::builder()
            .connection_id(connection_id)
            .session_id(session_id)
            .device_id(device_id)
            .user_id(user_id)
            .app_id(app_id)
            .auth_session_id(auth_session_id)
            .tenant_id(tenant_id)
            .message_envelope_v2(message_envelope_v2)
            .delivered_inbox_qts(delivered_inbox_qts)
            .envelope_connection_sync(envelope_connection_sync)
            .request_id(api_request.request_id)
            .method_id(api_request.method_id)
            .timestamp(api_request.request_time)
            .build();

        let api_response = if self
            .rpc_server
            .supports_async_dispatch(api_request.method_id)
        {
            self.execute_async_rpc_handler(&api_request, &rpc_context)
                .await?
        } else {
            self.execute_rpc_handler(&api_request, &rpc_context)?
        };
        tracing::info!(
            "dispatch_api_request response: request_id={} method_name={} success={}",
            api_response.request_id,
            method_name,
            api_response.success
        );
        Ok(api_response)
    }

    /// Dispatches one `ApiRequest` on a channel that may not be registered in the online registry (the
    /// self-contained [`Self::handle_connection`] loop). Binding errors become `ApiError` responses.
    pub async fn dispatch_connection_request(
        &self,
        connection_id: &str,
        device_id: i64,
        session_id: i64,
        api_request: crate::protocol::ApiRequest,
    ) -> crate::protocol::ApiResponse {
        self.dispatch_identified_request(connection_id, device_id, session_id, None, api_request)
            .await
    }

    /// [`Self::dispatch_connection_request`] for a channel whose identity was verified by wire2 session
    /// authentication; registry contexts still win, the verified identity fills in what the registry lacks.
    pub async fn dispatch_identified_request(
        &self,
        connection_id: &str,
        device_id: i64,
        session_id: i64,
        identity: Option<&crate::server::session_auth::AuthenticatedIdentity>,
        api_request: crate::protocol::ApiRequest,
    ) -> crate::protocol::ApiResponse {
        let (rpc_context, early) = self.connection_rpc_context(
            connection_id,
            device_id,
            session_id,
            identity,
            &api_request,
        );
        if let Some(response) = early {
            return response;
        }
        let response_time = crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let response_app_id = rpc_context.app_id().unwrap_or(api_request.app_id);
        let role = self.classify_identified_rpc_role(connection_id, identity, &api_request);
        match role {
            Ok(role) => {
                tracing::debug!(
                    "Connection {} classified as {:?} for method_id={}",
                    connection_id,
                    role,
                    api_request.method_id
                );
                let dispatch = if self
                    .rpc_server
                    .supports_async_dispatch(api_request.method_id)
                {
                    self.execute_async_rpc_handler(&api_request, &rpc_context)
                        .await
                } else {
                    self.execute_rpc_handler(&api_request, &rpc_context)
                };
                dispatch.unwrap_or_else(|e| {
                    tracing::error!(
                        "Connection {} failed to handle ApiRequest method_id={}: {}",
                        connection_id,
                        api_request.method_id,
                        e
                    );
                    Self::api_error_response(
                        &api_request,
                        response_time,
                        response_app_id,
                        e.error_code(),
                        e.to_string(),
                    )
                })
            }
            Err(error) => {
                tracing::warn!(
                    "Connection {} rejected ApiRequest method_id={} request_id={}: {}",
                    connection_id,
                    api_request.method_id,
                    api_request.request_id,
                    error.message
                );
                Self::api_error_response(
                    &api_request,
                    response_time,
                    response_app_id,
                    error.code,
                    error.message,
                )
            }
        }
    }

    /// Open a server stream on a connection (same binding checks as unary dispatch); a refusal is the unary
    /// `ApiResponse` to send instead.
    pub fn open_connection_stream(
        &self,
        connection_id: &str,
        device_id: i64,
        session_id: i64,
        identity: Option<&crate::server::session_auth::AuthenticatedIdentity>,
        api_request: &crate::protocol::ApiRequest,
    ) -> Result<(crate::server::RpcItemStream, i64), crate::protocol::ApiResponse> {
        let (rpc_context, early) = self.connection_rpc_context(
            connection_id,
            device_id,
            session_id,
            identity,
            api_request,
        );
        if let Some(response) = early {
            return Err(response);
        }
        let app_id = rpc_context.app_id().unwrap_or(api_request.app_id);
        if let Err(error) = self.classify_identified_rpc_role(connection_id, identity, api_request)
        {
            let response_time = crate::time::SystemTime::now()
                .duration_since(crate::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64;
            return Err(Self::api_error_response(
                api_request,
                response_time,
                app_id,
                error.code,
                error.message,
            ));
        }
        self.rpc_server
            .open_stream(api_request, &rpc_context)
            .map(|stream| (stream, app_id))
    }

    /// Applies the same connection role admission to unary and streaming dispatch.
    fn classify_identified_rpc_role(
        &self,
        connection_id: &str,
        identity: Option<&crate::server::session_auth::AuthenticatedIdentity>,
        request: &crate::protocol::ApiRequest,
    ) -> Result<ConnectionRole, crate::protocol::ApiError> {
        // The self-contained authenticated wire2 loop has no online registry entry.
        if identity.is_some()
            && self
                .online_registry
                .get_connection_context(connection_id)
                .is_none()
        {
            return Ok(ConnectionRole::Normal);
        }
        self.classify_api_request_connection_role(connection_id, request)
    }

    /// RPC context of a connection request plus an early refusal (binding / app mismatch).
    fn connection_rpc_context(
        &self,
        connection_id: &str,
        device_id: i64,
        session_id: i64,
        identity: Option<&crate::server::session_auth::AuthenticatedIdentity>,
        api_request: &crate::protocol::ApiRequest,
    ) -> (
        crate::rpc_context::RpcContext,
        Option<crate::protocol::ApiResponse>,
    ) {
        let connection_context = self.online_registry.get_connection_context(connection_id);
        let binding_error = connection_context.as_ref().and_then(|context| {
            (context.device_id != device_id
                || (context.session_id != 0 && context.session_id != session_id))
                .then_some((401, "CONNECTION_SESSION_MISMATCH".to_string()))
        });
        let device_context = (device_id > 0)
            .then(|| self.online_registry.get_device_context(device_id))
            .flatten();
        let user_id = connection_context
            .as_ref()
            .and_then(|context| context.user_id)
            .or_else(|| device_context.as_ref().and_then(|context| context.user_id))
            .or_else(|| identity.map(|i| i.user_id));
        let session_app_id = connection_context
            .as_ref()
            .and_then(|context| context.app_id)
            .or_else(|| device_context.as_ref().and_then(|context| context.app_id))
            .or_else(|| identity.map(|i| i.app_id).filter(|id| *id > 0));
        let auth_session_id = connection_context
            .as_ref()
            .and_then(|context| context.auth_session_id.clone())
            .or_else(|| identity.map(|i| i.auth_session_id.clone()));
        let tenant_id = connection_context
            .as_ref()
            .and_then(|context| context.tenant_id.clone())
            .or_else(|| identity.map(|i| i.tenant_id.clone()));
        let platform_identity = identity.filter(|identity| identity.platform_binding.is_some());
        let platform_session = platform_identity.and_then(|identity| {
            let binding = identity.platform_binding?;
            if identity.device_id != device_id
                || user_id != Some(identity.user_id)
                || session_app_id != Some(identity.app_id)
                || tenant_id.as_deref() != Some(identity.tenant_id.as_str())
            {
                return None;
            }
            Some(crate::rpc_context::PlatformRpcSession {
                authorization_id: uuid::Uuid::parse_str(&identity.auth_session_id).ok()?,
                device_session_id: binding.device_auth_session_id,
                expires_at_us: identity.session_expires_at_us,
            })
        });
        let platform_binding_error = (platform_identity.is_some() && platform_session.is_none())
            .then_some((401, "PLATFORM_SESSION_SCOPE_MISMATCH".to_owned()));
        let request_app_id = (api_request.app_id > 0).then_some(api_request.app_id);
        let app_id = session_app_id.or(request_app_id);
        let app_binding_error = match (session_app_id, request_app_id) {
            (Some(bound), Some(from_request)) if bound != from_request => Some((
                403,
                format!(
                    "APP_ID_MISMATCH: session bound to app_id={}, request sent app_id={}",
                    bound, from_request
                ),
            )),
            _ => None,
        };
        let rpc_context = crate::rpc_context::RpcContext::builder()
            .connection_id(connection_id.to_string())
            .session_id(session_id)
            .device_id(device_id)
            .user_id(user_id)
            .app_id(app_id)
            .auth_session_id(auth_session_id)
            .platform_session(platform_session)
            .tenant_id(tenant_id)
            .message_envelope_v2(
                connection_context
                    .as_ref()
                    .is_some_and(|context| context.message_envelope_v2()),
            )
            .delivered_inbox_qts(
                connection_context
                    .as_ref()
                    .and_then(|context| context.delivered_inbox_qts()),
            )
            .envelope_connection_sync(
                connection_context
                    .as_ref()
                    .and_then(|context| context.envelope_connection_sync()),
            )
            .request_id(api_request.request_id)
            .method_id(api_request.method_id)
            .timestamp(api_request.request_time)
            .build();
        let response_time = crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let response_app_id = app_id.unwrap_or(api_request.app_id);
        if let Some((code, message)) = binding_error
            .or(platform_binding_error)
            .or(app_binding_error)
        {
            tracing::warn!(
                "Connection {} rejected ApiRequest method_id={} request_id={}: {}",
                connection_id,
                api_request.method_id,
                api_request.request_id,
                message
            );
            let response = Self::api_error_response(
                api_request,
                response_time,
                response_app_id,
                code,
                message,
            );
            return (rpc_context, Some(response));
        }
        (rpc_context, None)
    }

    /// Registers a device's secure outbound sink (a [`crate::wire2::SealingConnection`] bound to the device's
    /// established wire2 session) so it can receive pushes. Raw bearers cannot be registered.
    pub async fn register_device_connection<C: SecureSink + 'static>(
        &self,
        device_id: i64,
        connection: C,
    ) -> crate::error::ProtocolResult<()> {
        if device_id <= 0 {
            return Err(crate::error::ProtocolError::InternalError(
                "device_id must be positive".to_string(),
            ));
        }
        let message_envelope_v2 =
            connection.has_capability(crate::wire2::control::MESSAGE_ENVELOPE_V2);
        let context = crate::server::DeviceContext::new(device_id, connection);
        tracing::info!(
            "register_device_connection: device_id={} connection_id={}",
            device_id,
            context.connection_id
        );
        self.online_registry
            .register_device_with_envelope_negotiation(context, message_envelope_v2);
        Ok(())
    }

    /// Handles user login by updating the device context with user_id.
    ///
    /// This method should be called after successful login authentication.
    /// It performs the following actions:
    /// 1. Updates the DeviceContext in the OnlineDeviceRegistry with the user_id
    /// 2. Persists the device_id → user_id association to storage
    /// 3. Enforces max devices per user limit if configured
    ///
    /// # Arguments
    /// * `device_id` - The device identifier
    /// * `user_id` - The user identifier to associate with the device
    ///
    /// # Returns
    /// * `Ok(Option<i64>)` - None if successful, Some(disconnected_device_id) if a device was disconnected due to max limit
    /// * `Err(ProtocolError)` - If the device is not found or storage update fails
    ///
    /// # Requirements
    /// Validates: Requirements 13.3, 14.1, 14.2
    ///
    /// # Example
    /// ```no_run
    /// use mp_im_protocol::server::{MessageServer, ServerConfig, InMemoryServerStorage};
    /// use std::sync::Arc;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let storage = Arc::new(InMemoryServerStorage::new());
    /// let mut server = MessageServer::new(storage, ServerConfig::default());
    ///
    /// // After successful login authentication
    /// let device_id = 12345;
    /// let user_id = 67890;
    /// server.handle_user_login(device_id, user_id).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn handle_user_login(
        &self,
        device_id: i64,
        user_id: i64,
    ) -> crate::error::ProtocolResult<Option<i64>> {
        let disconnected_device = self.update_user_id_in_memory(device_id, user_id)?;
        self.persist_device_user_id(device_id, user_id).await?;
        Ok(disconnected_device)
    }

    /// Handles user login and app binding by updating both app_id and user_id in-memory.
    ///
    /// This is used in app-scoped deployments to ensure subsequent RPC routing can resolve
    /// tenant/app context directly from the online registry.
    pub async fn handle_user_login_with_app(
        &self,
        device_id: i64,
        user_id: i64,
        app_id: i64,
    ) -> crate::error::ProtocolResult<Option<i64>> {
        self.update_device_app_id_in_memory(device_id, app_id)?;
        self.handle_user_login(device_id, user_id).await
    }

    /// Updates the device context with user_id in memory only.
    ///
    /// This is useful when the caller cannot await an async storage update but
    /// needs the in-memory authentication state to be visible immediately.
    pub fn update_user_id_in_memory(
        &self,
        device_id: i64,
        user_id: i64,
    ) -> crate::error::ProtocolResult<Option<i64>> {
        self.online_registry
            .update_user_id(device_id, user_id)
            .map_err(|_| {
                crate::error::ProtocolError::InternalError(format!(
                    "Device {} not found in registry",
                    device_id
                ))
            })
    }

    /// Updates the device context with app_id in memory only.
    pub fn update_device_app_id_in_memory(
        &self,
        device_id: i64,
        app_id: i64,
    ) -> crate::error::ProtocolResult<()> {
        self.online_registry
            .update_app_id(device_id, app_id)
            .map_err(|_| {
                crate::error::ProtocolError::InternalError(format!(
                    "Device {} not found in registry",
                    device_id
                ))
            })?;
        Ok(())
    }

    /// Persists the device_id → user_id association to storage.
    pub async fn persist_device_user_id(
        &self,
        device_id: i64,
        user_id: i64,
    ) -> crate::error::ProtocolResult<()> {
        self.storage
            .update_device_user_id(device_id, user_id)
            .await?;
        Ok(())
    }

    /// Sends a UkUpdates payload to a specific device.
    ///
    /// Delivers one sealed wire2 PUSH (body `UkUpdates`) to every normal connection of the device; drops the
    /// update when the device is offline (no queueing — persistent updates are the source of truth).
    ///
    /// # Requirements
    /// - 3.8 / 7.1: Send UkUpdates to a specific user_id and device_id
    /// - 7.3: Drop messages for offline devices (no queueing)
    /// - 7.4: Encrypted per connection (wire2 AEAD session of each connection)
    pub async fn send_update_to_device(
        &self,
        user_id: i64,
        device_id: i64,
        updates: crate::protocol::UkUpdates,
    ) -> crate::error::ProtocolResult<()> {
        self.send_update_to_device_with_msg_id(user_id, device_id, updates)
            .await
            .map(|_| ())
    }

    /// Sends a UkUpdates payload to a specific device and returns the L1 delivery `msg_id` carried in the PUSH
    /// extension `0x81` (acknowledged by the client with `messages.msgsAck`).
    pub async fn send_update_to_device_with_msg_id(
        &self,
        user_id: i64,
        device_id: i64,
        updates: crate::protocol::UkUpdates,
    ) -> crate::error::ProtocolResult<i64> {
        self.send_update_to_device_in_scope(user_id, device_id, None, updates, |_| Ok(()))
            .await
    }

    /// Sends an L1-identifiable PUSH only to this application's account and device connections.
    pub async fn send_update_to_device_for_app_with_msg_id(
        &self,
        user_id: i64,
        app_id: i64,
        device_id: i64,
        updates: crate::protocol::UkUpdates,
    ) -> crate::error::ProtocolResult<i64> {
        self.send_update_to_device_for_app_with_receipt(user_id, app_id, device_id, updates, |_| {
            Ok(())
        })
        .await
    }

    /// Registers a receipt for the encoded PUSH before any eligible connection receives it.
    ///
    /// The registrar runs once after scope validation and encoding. If it fails,
    /// the method returns the same error without sending the frame.
    pub async fn send_update_to_device_for_app_with_receipt(
        &self,
        user_id: i64,
        app_id: i64,
        device_id: i64,
        updates: crate::protocol::UkUpdates,
        register_receipt: impl FnOnce(i64) -> crate::error::ProtocolResult<()>,
    ) -> crate::error::ProtocolResult<i64> {
        self.send_update_to_device_in_scope(
            user_id,
            device_id,
            Some(app_id),
            updates,
            register_receipt,
        )
        .await
    }

    /// Selects eligible connections before allocating the shared per-device delivery ID.
    async fn send_update_to_device_in_scope(
        &self,
        user_id: i64,
        device_id: i64,
        app_id: Option<i64>,
        updates: crate::protocol::UkUpdates,
        register_receipt: impl FnOnce(i64) -> crate::error::ProtocolResult<()>,
    ) -> crate::error::ProtocolResult<i64> {
        let inbox_qts = inbox_push_position(&updates)?;
        if inbox_qts.is_some() && app_id.is_none_or(|app| app <= 0) {
            return Err(inbox_push_scope_required());
        }
        let mut normal_connections = self
            .online_registry
            .normal_connections_for_device(device_id);
        if let Some(app_id) = app_id {
            normal_connections.retain(|context| {
                context.app_id == Some(app_id) && context.user_id == Some(user_id)
            });
        }
        if inbox_qts.is_some() || contains_account_envelope(&updates) {
            normal_connections.retain(|context| context.message_envelope_v2());
        }
        if normal_connections.is_empty() {
            return Err(crate::error::ProtocolError::InternalError(format!(
                "Device {} is offline: no normal update connection",
                device_id
            )));
        }
        if normal_connections
            .iter()
            .any(|context| context.user_id != Some(user_id))
        {
            return Err(crate::error::ProtocolError::InternalError(format!(
                "Device {} does not belong to user {}",
                device_id, user_id
            )));
        }
        let msg_id = self.message_id_generator.next_id(device_id).await;
        let push = uk::push_bytes_with_msg_id(&updates, msg_id)?;
        register_receipt(msg_id)?;
        for context in normal_connections {
            let mut connection = context.connection.lock().await;
            connection.send(&push).await?;
            if let Some(qts) = inbox_qts {
                context.advance_inbox_delivery(qts);
                tracing::debug!(qts, "queued Wire2 device inbox PUSH");
            }
        }
        tracing::info!(
            "Sent UkUpdates PUSH to normal connections for device {} (user {}): {} bytes",
            device_id,
            user_id,
            push.len()
        );
        Ok(msg_id)
    }

    /// Sends a UkUpdates payload to one concrete normal connection (connection-scoped counterpart of
    /// `send_update_to_device`).
    pub async fn send_update_to_connection(
        &self,
        user_id: i64,
        connection_id: &str,
        updates: crate::protocol::UkUpdates,
    ) -> crate::error::ProtocolResult<()> {
        if inbox_push_position(&updates)?.is_some() {
            return Err(inbox_push_scope_required());
        }
        let context = self
            .online_registry
            .get_connection_context(connection_id)
            .ok_or_else(|| {
                crate::error::ProtocolError::InternalError(format!(
                    "Connection {} is offline",
                    connection_id
                ))
            })?;
        if context.user_id != Some(user_id) {
            return Err(crate::error::ProtocolError::InternalError(format!(
                "Connection {} does not belong to user {}",
                connection_id, user_id
            )));
        }
        if !context.accepts_updates() {
            return Err(crate::error::ProtocolError::InternalError(format!(
                "Connection {} is not eligible for updates",
                connection_id
            )));
        }
        if contains_account_envelope(&updates) && !context.message_envelope_v2() {
            return Err(crate::error::ProtocolError::InternalError(
                "account envelope delivery requires a negotiated v2 connection".into(),
            ));
        }
        let push = uk::push_bytes(&updates)?;
        let mut connection = context.connection.lock().await;
        connection.send(&push).await?;
        tracing::info!(
            "Sent UkUpdates PUSH to normal connection {} for device {} (user {})",
            connection_id,
            context.device_id,
            user_id
        );
        Ok(())
    }

    /// Broadcasts a UkUpdates payload to all online devices of a user (one sealed PUSH per device session).
    ///
    /// # Requirements
    /// - 3.9 / 7.2: Send UkUpdates to all connected devices of a user
    /// - 7.3: Drop messages for offline devices (no queueing)
    pub async fn broadcast_update_to_user(
        &self,
        user_id: i64,
        updates: crate::protocol::UkUpdates,
    ) -> crate::error::ProtocolResult<usize> {
        self.broadcast_update_to_user_devices(user_id, None, None, updates)
            .await
    }

    /// Broadcasts within a single application and preserves the delivery ID shared by each device's links.
    pub async fn broadcast_update_to_user_for_app_with_msg_ids(
        &self,
        user_id: i64,
        app_id: i64,
        updates: crate::protocol::UkUpdates,
    ) -> crate::error::ProtocolResult<usize> {
        self.broadcast_update_to_user_devices(user_id, Some(app_id), None, updates)
            .await
    }

    /// Broadcasts to normal connections in one application while omitting the sender device.
    pub async fn broadcast_update_to_user_for_app_except_device(
        &self,
        user_id: i64,
        app_id: i64,
        excluded_device_id: Option<i64>,
        updates: crate::protocol::UkUpdates,
    ) -> crate::error::ProtocolResult<usize> {
        self.broadcast_update_to_user_devices(user_id, Some(app_id), excluded_device_id, updates)
            .await
    }

    /// Broadcasts once per matching device and counts the successful devices.
    async fn broadcast_update_to_user_devices(
        &self,
        user_id: i64,
        app_id: Option<i64>,
        excluded_device_id: Option<i64>,
        updates: crate::protocol::UkUpdates,
    ) -> crate::error::ProtocolResult<usize> {
        use futures::future::join_all;
        use std::collections::HashSet;

        if inbox_push_position(&updates)?.is_some() {
            return Err(inbox_push_scope_required());
        }
        let connections = match app_id {
            Some(app_id) => self
                .online_registry
                .normal_connections_for_user_for_app(user_id, app_id),
            None => self.online_registry.normal_connections_for_user(user_id),
        };
        if connections.is_empty() {
            tracing::debug!("User {} has no normal connections for broadcast", user_id);
            return Ok(0);
        }
        let device_ids: HashSet<i64> = connections
            .into_iter()
            .map(|context| context.device_id)
            .filter(|device_id| Some(*device_id) != excluded_device_id)
            .collect();
        let tasks: Vec<_> = device_ids
            .into_iter()
            .map(|device_id| {
                let updates = updates.clone();
                async move {
                    match self
                        .send_update_to_device_in_scope(user_id, device_id, app_id, updates, |_| {
                            Ok(())
                        })
                        .await
                    {
                        Ok(_) => 1usize,
                        Err(e) => {
                            tracing::warn!(
                                "Failed to send UkUpdates to device {} (user {}): {}",
                                device_id,
                                user_id,
                                e
                            );
                            0
                        }
                    }
                }
            })
            .collect();
        let delivered: usize = join_all(tasks).await.into_iter().sum();
        tracing::info!(
            "Broadcast to user {} reached {} devices",
            user_id,
            delivered
        );
        Ok(delivered)
    }

    /// Broadcasts updates only to normal connections bound to one application.
    ///
    /// Sends per connection rather than per device because one device may host authenticated connections for
    /// different applications.
    pub async fn broadcast_update_to_user_for_app(
        &self,
        user_id: i64,
        app_id: i64,
        updates: crate::protocol::UkUpdates,
    ) -> crate::error::ProtocolResult<usize> {
        if inbox_push_position(&updates)?.is_some() {
            return Err(inbox_push_scope_required());
        }
        if app_id <= 0 {
            return Ok(0);
        }
        let connections = self
            .online_registry
            .normal_connections_for_user_for_app(user_id, app_id);
        let mut successful_sends = 0;
        for connection in connections {
            if self
                .send_update_to_connection(user_id, &connection.connection_id, updates.clone())
                .await
                .is_ok()
            {
                successful_sends += 1;
            }
        }
        Ok(successful_sends)
    }

    /// Tells a device that its authorization session was revoked: an authenticated SESSION(REVOKED) message on
    /// every connection of the device (replaces the retired plaintext `ReauthRequired`).
    pub async fn send_session_revoked(
        &self,
        device_id: i64,
        reason: &str,
    ) -> crate::error::ProtocolResult<()> {
        use crate::wire2::control::{session_state, SessionState, Status};
        use prost::Message as _;
        let device_context = self
            .online_registry
            .get_device_context(device_id)
            .ok_or_else(|| {
                crate::error::ProtocolError::InternalError(format!(
                    "Device {} is offline",
                    device_id
                ))
            })?;
        let mut status = Status::for_reason(crate::wire2::WireReason::SessionRevoked);
        status.safe_message = reason.to_string();
        let body = SessionState {
            reason: Some(status),
            ..Default::default()
        }
        .encode_to_vec();
        let message = WireMessage::new(
            Fields::Session {
                state: session_state::REVOKED,
            },
            body,
        )
        .encode()?;
        tracing::info!(
            "Sending SESSION(REVOKED) to device {}: {}",
            device_id,
            reason
        );
        let mut connection = device_context.connection.lock().await;
        connection.send(&message).await
    }

    /// Handles one client connection end to end (self-contained server loop).
    ///
    /// 1. wire2 handshake (Noise XK) with this server's static keys; MCAV/legacy input is rejected with
    ///    HS_REJECT(WIRE_LEGACY_MCAV) and the connection closed.
    /// 2. The msg3 `ClientAuth` is processed by the installed [`crate::server::session_auth::Wire2SessionAuth`]
    ///    (access token with device binding, or resume token) — or, without an authenticator, a registered device
    ///    association authenticates — and the terminal SESSION (AUTHENTICATED/RESUMED/PENDING_AUTH) is sent; the
    ///    device id is derived from the client's Noise static key. PENDING_AUTH channels only reach the wire
    ///    allowlist (`wire.Authenticate`, im.Login, …); server-stream methods are served inline with END_STREAM.
    /// 3. REQUEST records are dispatched through the registered RPC handlers and answered with RESPONSE
    ///    (credential methods are never compressed); PING is answered by the session.
    /// 4. Any fatal wire error (tamper, replay, nonce exhaustion, oversize) closes the connection.
    ///
    /// Push delivery for this connection needs a separate [`crate::wire2::SealingConnection`] sink registered with
    /// [`Self::register_device_connection`] by the transport owner.
    pub async fn handle_connection<C>(
        &mut self,
        connection: &mut C,
    ) -> crate::error::ProtocolResult<()>
    where
        C: crate::transport::Connection,
    {
        use crate::wire2::channel::{send_frames, server_handshake};
        use crate::wire2::{ServerEvent, TransportKind};

        let connection_id = connection.connection_id();
        tracing::info!(
            "New connection: id={}, remote_addr={:?}",
            connection_id,
            connection.remote_addr()
        );
        let endpoint = self.key_manager.endpoint(TransportKind::Wss);
        let accepted = match handshake_with_timeout(server_handshake(connection, endpoint)).await {
            Ok(accepted) => accepted,
            Err(e) => {
                tracing::warn!("Connection {} wire2 handshake failed: {}", connection_id, e);
                return Ok(());
            }
        };
        let mut endpoint = accepted.endpoint;
        let device_id = accepted.device_id;
        let session = accepted.session.clone();
        tracing::info!(
            "Connection {} wire2 session established, device_id={}",
            connection_id,
            device_id
        );
        let facts_static = accepted.client_static;
        let app_ref = accepted.app_ref.clone();
        let facts = crate::server::session_auth::ChannelFacts {
            connection_id: &connection_id,
            client_static: &facts_static,
            app_ref: &app_ref,
        };
        let mut identity: Option<crate::server::session_auth::AuthenticatedIdentity> = None;
        let frames = match &self.session_auth {
            Some(auth) => {
                let step = auth.on_established(facts, &accepted.auth, &session).await?;
                identity = step.identity;
                step.frames
            }
            None => self.registered_association_session(&connection_id, device_id, &session)?,
        };
        send_frames(connection, frames).await?;

        loop {
            let data = match connection.receive().await {
                Ok(data) => data,
                Err(e) => {
                    tracing::warn!("Connection {} receive error: {}", connection_id, e);
                    break;
                }
            };
            if let Err(e) = crate::wire2::channel::reject_text_control(&data) {
                tracing::warn!("Connection {} closed by wire2: {}", connection_id, e);
                break;
            }
            let (event, outbound) = match endpoint.on_frame(&data, crate::wire2::channel::now_us())
            {
                Ok(step) => step,
                Err(failure) => {
                    tracing::warn!(
                        "Connection {} closed by wire2: {}",
                        connection_id,
                        failure.error
                    );
                    break;
                }
            };
            if send_frames(connection, outbound).await.is_err() {
                break;
            }
            let ServerEvent::Messages(messages) = event else {
                continue;
            };
            for message in messages {
                let frames = match message.fields {
                    Fields::Request { method_id, .. }
                        if method_id == crate::wire2::auth::WIRE_AUTHENTICATE_METHOD_ID =>
                    {
                        self.wire_authenticate(facts, &message, &mut identity, &session)
                            .await
                    }
                    Fields::Request { .. } => {
                        self.serve_request(
                            &connection_id,
                            device_id,
                            identity.as_ref(),
                            &message,
                            &session,
                        )
                        .await
                    }
                    other => {
                        tracing::debug!("Connection {} ignores {:?}", connection_id, other.kind());
                        Ok(Vec::new())
                    }
                };
                match frames {
                    Ok(frames) => {
                        if send_frames(connection, frames).await.is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        tracing::warn!("Connection {} cannot seal response: {}", connection_id, e);
                        break;
                    }
                }
            }
            if session.closed().is_some() {
                break;
            }
        }
        if let Some(auth) = &self.session_auth {
            auth.detach(&connection_id, &session);
        }

        let removed_connection = connection
            .unregister_online_context_on_receive_end()
            .then(|| self.online_registry.unregister_connection(&connection_id))
            .flatten();
        tracing::info!(
            "Connection {} closed for device {}, removed_connection={}",
            connection_id,
            device_id,
            removed_connection.is_some()
        );
        Ok(())
    }
}

/// Reads the update constructors carried directly by an account packet.
fn enclosed_account_updates(updates: &crate::protocol::UkUpdates) -> &[crate::protocol::UkUpdate] {
    use crate::protocol::uk_updates;
    match updates.kind.as_ref() {
        Some(uk_updates::Kind::UpdateShort(packet)) => packet.update.as_slice(),
        Some(uk_updates::Kind::Updates(packet)) => &packet.updates,
        Some(uk_updates::Kind::UpdatesCombined(packet)) => &packet.updates,
        _ => &[],
    }
}

/// Restricts canonical account messages and state updates to links that negotiated v2.
fn contains_account_envelope(updates: &crate::protocol::UkUpdates) -> bool {
    use crate::protocol::uk_update;

    enclosed_account_updates(updates).iter().any(|update| {
        update.is_canonical_read_receipt()
            || matches!(
                &update.kind,
                Some(uk_update::Kind::UpdateMessage(_) | uk_update::Kind::UpdateState(_))
            )
    })
}

/// Validates that every device entry has a position and returns the highest delivered one.
fn inbox_push_position(
    updates: &crate::protocol::UkUpdates,
) -> crate::error::ProtocolResult<Option<i64>> {
    use crate::error::ProtocolError;
    use crate::protocol::uk_update;

    let mut max_qts: Option<i64> = None;
    for update in enclosed_account_updates(updates) {
        if let Some(uk_update::Kind::UpdateQts(update)) = &update.kind {
            let entry = update
                .entry
                .as_ref()
                .filter(|entry| entry.qts > 0 && entry.date_ms >= 0 && entry.kind.is_some())
                .ok_or_else(|| {
                    ProtocolError::InternalError("invalid Wire2 device inbox PUSH".into())
                })?;
            max_qts = Some(max_qts.map_or(entry.qts, |position| position.max(entry.qts)));
        }
    }
    Ok(max_qts)
}

/// Reports a device inbox packet sent outside the app- and device-scoped entry point.
fn inbox_push_scope_required() -> crate::error::ProtocolError {
    crate::error::ProtocolError::InternalError(
        "Wire2 device inbox PUSH requires a specific app and device".into(),
    )
}

impl<S: ServerStorage> MessageServer<S> {
    /// Without an authenticator a device whose static-key id is already bound to a user in the registry (by the
    /// transport owner after control-plane authentication) is authenticated; other channels stay PENDING_AUTH.
    fn registered_association_session(
        &self,
        connection_id: &str,
        device_id: i64,
        session: &crate::wire2::SessionHandle,
    ) -> crate::error::ProtocolResult<Vec<Vec<u8>>> {
        use crate::wire2::control::{session_state, SessionState};
        let device_ref = crate::wire2::auth::device_ref(device_id);
        let bound_connection = self
            .online_registry
            .get_connection_context(connection_id)
            .is_some_and(|c| c.device_id == device_id && c.user_id.is_some());
        let bound_device = self
            .online_registry
            .get_device_context(device_id)
            .is_some_and(|c| c.user_id.is_some());
        let message = if bound_connection || bound_device {
            session.set_authenticated(true);
            crate::wire2::auth::session_message(
                session_state::AUTHENTICATED,
                &SessionState {
                    device_ref,
                    ..Default::default()
                },
            )
        } else {
            crate::wire2::auth::pending_auth_message(&device_ref, None)
        };
        Ok(session.seal(&message)?)
    }

    /// `wire.Authenticate` on the self-contained loop.
    async fn wire_authenticate(
        &self,
        facts: crate::server::session_auth::ChannelFacts<'_>,
        message: &WireMessage,
        identity: &mut Option<crate::server::session_auth::AuthenticatedIdentity>,
        session: &crate::wire2::SessionHandle,
    ) -> crate::error::ProtocolResult<Vec<Vec<u8>>> {
        let Fields::Request { request_id, .. } = message.fields else {
            return Ok(Vec::new());
        };
        let request = match crate::wire2::auth::decode_authenticate_request(message) {
            Ok((_, request)) => request,
            Err(e) => {
                return Ok(session.seal(&crate::wire2::session::request_error(
                    request_id,
                    crate::wire2::auth::WIRE_AUTHENTICATE_METHOD_ID,
                    e.reason,
                    0,
                ))?)
            }
        };
        let Some(auth) = &self.session_auth else {
            let status = crate::wire2::auth::credentials_rejected();
            return Ok(
                session.seal(&crate::wire2::auth::authenticate_error_message(
                    request_id, &status,
                ))?,
            );
        };
        let step = auth
            .on_authenticate_request(facts, request_id, &request, identity.as_ref(), session)
            .await?;
        *identity = step.identity;
        Ok(step.frames)
    }

    /// One Uk REQUEST: unary dispatch, or a server stream served inline (RESPONSE items + END_STREAM).
    async fn serve_request(
        &self,
        connection_id: &str,
        device_id: i64,
        identity: Option<&crate::server::session_auth::AuthenticatedIdentity>,
        message: &WireMessage,
        session: &crate::wire2::SessionHandle,
    ) -> crate::error::ProtocolResult<Vec<Vec<u8>>> {
        use futures::StreamExt;
        let Fields::Request {
            request_id,
            method_id,
            ..
        } = message.fields
        else {
            return Ok(Vec::new());
        };
        let api_request = match uk::decode_request(message) {
            Ok((_, api_request)) => api_request,
            Err(e) => {
                return Ok(session.seal(&crate::wire2::session::request_error(
                    request_id, method_id, e.reason, 0,
                ))?)
            }
        };
        let session_id = identity
            .map(|i| i.session_id)
            .filter(|id| *id > 0)
            .unwrap_or(WIRE2_SESSION_ID);
        if self.rpc_server.has_stream_handler(api_request.method_id) {
            let (mut stream, app_id) = match self.open_connection_stream(
                connection_id,
                device_id,
                session_id,
                identity,
                &api_request,
            ) {
                Ok(opened) => opened,
                Err(refused) => {
                    return Ok(session.seal(&uk::response_message(
                        request_id,
                        api_request.method_id,
                        &refused,
                    ))?)
                }
            };
            session.session.lock().begin_stream(request_id)?;
            let mut frames = Vec::new();
            let mut failure = None;
            while let Some(item) = stream.next().await {
                match item {
                    Ok(data) => {
                        let response = crate::server::stream_rpc::stream_item_response(
                            &api_request,
                            app_id,
                            data,
                        );
                        frames.extend(session.seal(&uk::response_message(
                            request_id,
                            api_request.method_id,
                            &response,
                        ))?);
                    }
                    Err(e) => {
                        failure = Some((e.error_code(), e.to_string()));
                        break;
                    }
                }
            }
            let mut end = uk::response_message(
                request_id,
                api_request.method_id,
                &crate::server::stream_rpc::stream_end_response(&api_request, app_id, failure),
            );
            end.end_stream = true;
            frames.extend(session.seal(&end)?);
            return Ok(frames);
        }
        let response = self
            .dispatch_identified_request(
                connection_id,
                device_id,
                session_id,
                identity,
                api_request.clone(),
            )
            .await;
        let compress = uk::method_allows_compression(api_request.method_id);
        Ok(session.seal_with(
            &uk::response_message(request_id, api_request.method_id, &response),
            compress,
        )?)
    }
}

/// Applies the 10 s handshake timeout (HS_TIMEOUT) on native targets.
async fn handshake_with_timeout<F, T>(fut: F) -> crate::error::ProtocolResult<T>
where
    F: std::future::Future<Output = crate::error::ProtocolResult<T>>,
{
    #[cfg(not(target_arch = "wasm32"))]
    {
        let limit = Duration::from_millis(u64::from(
            crate::wire2::session::defaults::HANDSHAKE_TIMEOUT_MS,
        ));
        match tokio::time::timeout(limit, fut).await {
            Ok(r) => r,
            Err(_) => Err(crate::wire2::WireError::new(
                crate::wire2::WireReason::HsTimeout,
                "handshake not finished in 10 s",
            )
            .into()),
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        fut.await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::api;
    use crate::protocol::api_response;
    use crate::server::InMemoryServerStorage;
    use crate::transport::Connection;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    struct MockConnection {
        id: String,
        remote: Option<String>,
        connected: bool,
        incoming: VecDeque<Vec<u8>>,
        sent: Arc<Mutex<Vec<Vec<u8>>>>,
    }

    impl MockConnection {
        fn new(incoming: Vec<Vec<u8>>) -> Self {
            Self::with_id("mock-conn", incoming)
        }

        fn with_id(id: &str, incoming: Vec<Vec<u8>>) -> Self {
            Self {
                id: id.to_string(),
                remote: Some("127.0.0.1:12345".to_string()),
                connected: true,
                incoming: incoming.into(),
                sent: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn sent_frames(&self) -> Arc<Mutex<Vec<Vec<u8>>>> {
            Arc::clone(&self.sent)
        }
    }

    #[async_trait::async_trait]
    impl Connection for MockConnection {
        async fn send(&mut self, data: &[u8]) -> crate::error::ProtocolResult<()> {
            if !self.connected {
                return Err(crate::error::ProtocolError::InternalError(
                    "mock connection is closed".into(),
                ));
            }
            self.sent.lock().unwrap().push(data.to_vec());
            Ok(())
        }

        async fn receive(&mut self) -> crate::error::ProtocolResult<Vec<u8>> {
            match self.incoming.pop_front() {
                Some(data) => Ok(data),
                None => Err(crate::error::ProtocolError::InternalError(
                    "mock connection drained".to_string(),
                )),
            }
        }

        async fn close(&mut self) -> crate::error::ProtocolResult<()> {
            self.connected = false;
            Ok(())
        }

        fn is_connected(&self) -> bool {
            self.connected
        }

        fn connection_id(&self) -> String {
            self.id.clone()
        }

        fn remote_addr(&self) -> Option<String> {
            self.remote.clone()
        }
    }

    /// Test capture sink: records the serialized wire2 messages handed to the registry.
    impl crate::wire2::channel::SecureSink for MockConnection {}

    const HARNESS_SERVER_KEY: [u8; 32] = [0x31; 32];
    const HARNESS_CLIENT_KEY: [u8; 32] = [0x5a; 32];

    /// Device id the server derives for the harness client (from its Noise static key).
    fn harness_device_id() -> i64 {
        crate::wire2::device_id_for_static_key(&crate::wire2::keys::x25519_public(
            &HARNESS_CLIENT_KEY,
        ))
    }

    fn harness_server() -> MessageServer<InMemoryServerStorage> {
        let storage = Arc::new(InMemoryServerStorage::new());
        let keys = crate::wire2::ServerKeySet::single_active(
            HARNESS_SERVER_KEY,
            crate::wire2::channel::now_us() - 1,
        );
        MessageServer::with_key_manager(
            storage,
            ServerConfig::default(),
            crate::server::ServerKeyManager::new(keys),
        )
    }

    /// RPC capability follows the authenticated wire2 connection, including same-device links.
    #[tokio::test]
    async fn rpc_context_uses_only_the_authenticated_connection_envelope_negotiation() {
        use crate::wire2::control::{ClientAuth, ClientOffer, MESSAGE_ENVELOPE_V2};
        use crate::wire2::session::DefaultAcceptPolicy;
        use crate::wire2::{
            ClientEndpoint, ClientHandshakeConfig, SealingConnection, TransportKind,
        };

        let server = harness_server();
        let key_manager = server.key_manager();
        key_manager.set_accept_policy(Arc::new(DefaultAcceptPolicy {
            capabilities: vec![MESSAGE_ENVELOPE_V2.to_owned()],
            ..Default::default()
        }));
        let device_id = harness_device_id();
        let request = crate::protocol::ApiRequest {
            request_id: 11,
            method_id: crate::protocol::ApiMethodId::ApiUpdatesGetstate as i32,
            app_id: 900,
            ..Default::default()
        };

        let mut push_frames = Vec::new();
        for (connection_id, session_id, offered) in
            [("v2-link", 1, true), ("legacy-link", 2, false)]
        {
            let config = ClientHandshakeConfig {
                server_key: key_manager.pinned_key().unwrap(),
                app_ref: "app_test".to_owned(),
                client_build: "envelope-negotiation-test".to_owned(),
                transport: TransportKind::Wss,
                client_static_private: HARNESS_CLIENT_KEY,
                offer: ClientOffer {
                    capabilities: if offered {
                        vec![MESSAGE_ENVELOPE_V2.to_owned()]
                    } else {
                        vec![]
                    },
                    ..Default::default()
                },
                rekey: Default::default(),
            };
            let (mut client, init) =
                ClientEndpoint::connect(config, ClientAuth::default()).unwrap();
            let mut endpoint = key_manager.endpoint(TransportKind::Wss);
            let now = crate::wire2::channel::now_us();
            let (_, response) = endpoint.on_frame(&init, now).unwrap();
            let (_, finish) = client.on_frame(&response[0]).unwrap();
            endpoint.on_frame(&finish[0], now).unwrap();
            let connection = MockConnection::with_id(connection_id, Vec::new());
            push_frames.push(connection.sent_frames());
            let sink = SealingConnection::new(connection, endpoint.session().unwrap());
            server
                .register_device_connection(device_id, sink)
                .await
                .unwrap();

            let (pending, _) =
                server.connection_rpc_context(connection_id, device_id, session_id, None, &request);
            assert!(!pending.message_envelope_v2());
            server
                .bind_authenticated_connection(
                    connection_id,
                    device_id,
                    session_id,
                    700,
                    900,
                    "auth-test".to_owned(),
                    "tenant-test".to_owned(),
                )
                .unwrap();
            let (authenticated, refusal) =
                server.connection_rpc_context(connection_id, device_id, session_id, None, &request);
            assert!(refusal.is_none());
            assert_eq!(authenticated.message_envelope_v2(), offered);
            assert_eq!(authenticated.delivered_inbox_qts(), None);

            if offered {
                let registry = server.online_registry();
                registry
                    .mark_connection_role(connection_id, ConnectionRole::Normal)
                    .unwrap();
                let connection = registry.get_connection_context(connection_id).unwrap();
                assert!(connection.initialize_inbox_delivery((1_i64 << 32) + 17));
            }
        }
        let (first, _) = server.connection_rpc_context("v2-link", device_id, 1, None, &request);
        assert!(first.message_envelope_v2());
        assert_eq!(first.delivered_inbox_qts(), Some((1_i64 << 32) + 17));

        use crate::protocol::{
            qts_entry, uk_update, uk_updates, ConversationKind, ConversationRef, DeviceUpdate,
            QtsEntry, StateEntry, UkUpdate, UkUpdates, UpdateQtsCtor, UpdateReadHistoryInboxCtor,
            UpdateReadHistoryOutboxCtor, UpdateStateCtor, UpdatesCtor,
        };
        let push = |kind| UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![UkUpdate { kind: Some(kind) }],
                ..Default::default()
            })),
        };
        let conversation = ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: 500,
            user_hi: 700,
            ..Default::default()
        };
        let inbox_packet = |qts| {
            push(uk_update::Kind::UpdateQts(UpdateQtsCtor {
                entry: Some(QtsEntry {
                    qts,
                    kind: Some(qts_entry::Kind::DeviceUpdate(DeviceUpdate {
                        r#type: "device.future".into(),
                        ..Default::default()
                    })),
                    ..Default::default()
                }),
            }))
        };
        let qts = (1_i64 << 53) + 17;
        assert!(server
            .send_update_to_device_for_app_with_msg_id(700, 900, device_id, inbox_packet(qts))
            .await
            .is_err());

        let canonical_pushes = [
            push(uk_update::Kind::UpdateState(UpdateStateCtor {
                entry: Some(StateEntry {
                    seq: (1_i64 << 32) + 1,
                    entity_key: "pointer".into(),
                    ..Default::default()
                }),
            })),
            push(uk_update::Kind::UpdateReadHistoryInbox(
                UpdateReadHistoryInboxCtor {
                    conversation: Some(conversation.clone()),
                    max_conv_seq: (1_i64 << 53) + 1,
                    pts: (1_i64 << 32) + 1,
                    pts_count: 1,
                    ..Default::default()
                },
            )),
            push(uk_update::Kind::UpdateReadHistoryOutbox(
                UpdateReadHistoryOutboxCtor {
                    conversation: Some(conversation),
                    max_conv_seq: (1_i64 << 53) + 1,
                    pts: (1_i64 << 32) + 2,
                    pts_count: 1,
                    ..Default::default()
                },
            )),
        ];
        for packet in &canonical_pushes {
            assert!(server
                .send_update_to_connection(700, "v2-link", packet.clone())
                .await
                .is_err());
        }
        first.open_envelope_sync_gate().unwrap();
        server
            .online_registry()
            .mark_connection_role("legacy-link", ConnectionRole::Normal)
            .unwrap();
        for packet in canonical_pushes {
            server
                .send_update_to_connection(700, "v2-link", packet.clone())
                .await
                .unwrap();
            assert!(server
                .send_update_to_connection(700, "legacy-link", packet.clone())
                .await
                .is_err());
            assert_eq!(
                server
                    .broadcast_update_to_user_for_app(700, 900, packet)
                    .await
                    .unwrap(),
                1
            );
        }
        assert_eq!(push_frames[0].lock().unwrap().len(), 6);
        assert!(push_frames[1].lock().unwrap().is_empty());
        assert!(server
            .broadcast_update_to_user_for_app(700, 900, inbox_packet(qts))
            .await
            .is_err());
        assert!(server
            .broadcast_update_to_user_for_app_with_msg_ids(700, 900, inbox_packet(qts))
            .await
            .is_err());
        assert!(server
            .send_update_to_connection(700, "v2-link", inbox_packet(qts))
            .await
            .is_err());
        assert!(server
            .send_update_to_device(700, device_id, inbox_packet(qts))
            .await
            .is_err());
        assert!(server
            .send_update_to_device_for_app_with_msg_id(700, 901, device_id, inbox_packet(qts))
            .await
            .is_err());
        assert!(server
            .send_update_to_device_for_app_with_msg_id(700, 900, device_id, inbox_packet(0))
            .await
            .is_err());
        assert_eq!(push_frames[0].lock().unwrap().len(), 6);
        assert!(push_frames[1].lock().unwrap().is_empty());

        server
            .send_update_to_device_for_app_with_msg_id(700, 900, device_id, inbox_packet(qts))
            .await
            .unwrap();
        assert_eq!(push_frames[0].lock().unwrap().len(), 7);
        assert!(push_frames[1].lock().unwrap().is_empty());
        let v2_connection = server
            .online_registry()
            .get_connection_context("v2-link")
            .unwrap();
        assert_eq!(v2_connection.delivered_inbox_qts(), Some(qts));
        v2_connection.connection.lock().await.close().await.unwrap();
        assert!(server
            .send_update_to_device_for_app_with_msg_id(700, 900, device_id, inbox_packet(qts + 1))
            .await
            .is_err());
        assert_eq!(v2_connection.delivered_inbox_qts(), Some(qts));
        server
            .send_update_to_connection(
                700,
                "legacy-link",
                push(uk_update::Kind::UpdateReadHistoryInbox(
                    UpdateReadHistoryInboxCtor {
                        max_id: 5,
                        pts: 13,
                        pts_count: 1,
                        ..Default::default()
                    },
                )),
            )
            .await
            .unwrap();
        assert_eq!(push_frames[1].lock().unwrap().len(), 1);
    }

    /// A request queued on a [`MockConnection`]; [`drive`] sends it inside a wire2 REQUEST record.
    fn api_request_wire(
        _device_id: i64,
        _session_id: i64,
        request: crate::protocol::ApiRequest,
    ) -> Vec<u8> {
        use prost::Message as _;
        request.encode_to_vec()
    }

    /// In-memory bearer for the server side of [`drive`].
    struct PipeEnd {
        id: String,
        tx: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
        rx: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    }

    #[async_trait::async_trait]
    impl Connection for PipeEnd {
        async fn send(&mut self, data: &[u8]) -> crate::error::ProtocolResult<()> {
            self.tx
                .send(data.to_vec())
                .map_err(|_| crate::error::ProtocolError::InternalError("pipe closed".into()))
        }
        async fn receive(&mut self) -> crate::error::ProtocolResult<Vec<u8>> {
            self.rx
                .recv()
                .await
                .ok_or_else(|| crate::error::ProtocolError::InternalError("pipe closed".into()))
        }
        async fn close(&mut self) -> crate::error::ProtocolResult<()> {
            Ok(())
        }
        fn is_connected(&self) -> bool {
            true
        }
        fn connection_id(&self) -> String {
            self.id.clone()
        }
        fn remote_addr(&self) -> Option<String> {
            None
        }
    }

    /// Runs `server.handle_connection` against a real wire2 client (Noise XK with the harness keys) that sends
    /// the requests queued on `conn` one by one; every ApiResponse is recorded (encoded) in `conn.sent`.
    async fn drive(
        server: &mut MessageServer<InMemoryServerStorage>,
        conn: &mut MockConnection,
    ) -> crate::error::ProtocolResult<()> {
        use crate::wire2::control::{ClientAuth, ClientOffer};
        use crate::wire2::{ClientEndpoint, ClientEvent};
        use prost::Message as _;
        let (c2s_tx, c2s_rx) = tokio::sync::mpsc::unbounded_channel();
        let (s2c_tx, mut s2c_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        let mut server_end = PipeEnd {
            id: conn.id.clone(),
            tx: s2c_tx,
            rx: c2s_rx,
        };
        let requests: Vec<Vec<u8>> = conn.incoming.drain(..).collect();
        let sent = Arc::clone(&conn.sent);
        let client = async move {
            let cfg = crate::wire2::ClientHandshakeConfig {
                server_key: crate::wire2::PinnedServerKey::from_public(
                    crate::wire2::keys::x25519_public(&HARNESS_SERVER_KEY),
                ),
                app_ref: "app_test".into(),
                client_build: "harness".into(),
                transport: crate::wire2::TransportKind::Wss,
                client_static_private: HARNESS_CLIENT_KEY,
                offer: ClientOffer::default(),
                rekey: Default::default(),
            };
            let (mut endpoint, init) = ClientEndpoint::connect(cfg, ClientAuth::default())
                .expect("client handshake start");
            c2s_tx.send(init).unwrap();
            let resp = s2c_rx.recv().await.expect("HS_RESP");
            let (_, frames) = endpoint.on_frame(&resp).expect("HS_RESP accepted");
            for f in frames {
                c2s_tx.send(f).unwrap();
            }
            let handle = endpoint.session().expect("established");
            for bytes in requests {
                let request = crate::protocol::ApiRequest::decode(bytes.as_slice()).unwrap();
                let id = handle.session.lock().next_request_id();
                for f in handle
                    .seal(&crate::wire2::uk::request_message(id, &request, 10_000))
                    .unwrap()
                {
                    c2s_tx.send(f).unwrap();
                }
                'wait: while let Some(frame) = s2c_rx.recv().await {
                    if let (ClientEvent::Messages(messages), _) =
                        endpoint.on_frame(&frame).expect("server record")
                    {
                        for m in messages {
                            match m.fields {
                                crate::wire2::Fields::Response { .. } => {
                                    let response = crate::wire2::uk::decode_response(&m).unwrap();
                                    sent.lock().unwrap().push(response.encode_to_vec());
                                    break 'wait;
                                }
                                crate::wire2::Fields::Error { request_id, .. } => {
                                    // wire-level refusal (e.g. REQ_AUTH_REQUIRED) recorded as a failed ApiResponse
                                    let status =
                                        crate::wire2::uk::decode_status(&m).unwrap_or_default();
                                    let response = crate::wire2::uk::response_from_status(
                                        request_id as i64,
                                        &status,
                                    );
                                    sent.lock().unwrap().push(response.encode_to_vec());
                                    break 'wait;
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            drop(c2s_tx);
        };
        let (result, ()) = tokio::join!(server.handle_connection(&mut server_end), client);
        result
    }

    /// Wraps a recorded ApiResponse in the legacy container shape used by the assertions below.
    fn decode_response_container(
        bytes: &[u8],
    ) -> crate::error::ProtocolResult<crate::protocol::MessageContainer> {
        use prost::Message as _;
        let response = crate::protocol::ApiResponse::decode(bytes)
            .map_err(|e| crate::error::ProtocolError::DecodingError(e.to_string()))?;
        Ok(crate::protocol::MessageContainer {
            messages: vec![crate::protocol::Message {
                constructor_id: api::API_RESPONSE,
                payload: Some(crate::protocol::message::Payload::ApiResponse(response)),
                ..Default::default()
            }],
            message_count: 1,
            ..Default::default()
        })
    }

    fn response_from_sent(sent: &[Vec<u8>]) -> crate::protocol::ApiResponse {
        use prost::Message as _;
        assert_eq!(sent.len(), 1);
        crate::protocol::ApiResponse::decode(sent[0].as_slice())
            .expect("decode recorded ApiResponse")
    }

    /// Decode a serialized (unsequenced) PUSH recorded by a capture sink.
    fn recorded_push(bytes: &[u8]) -> crate::wire2::WireMessage {
        let mut probe = bytes.to_vec();
        probe[4..12].copy_from_slice(&1u64.to_be_bytes());
        crate::wire2::WireMessage::decode(
            &probe,
            &crate::wire2::message::MessageLimits::AUTHENTICATED,
        )
        .expect("recorded PUSH")
        .message
    }

    #[test]
    fn test_message_server_creation() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let config = ServerConfig::default();
        let _server = MessageServer::new(storage, config);
    }

    #[test]
    fn test_message_server_with_custom_config() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let config = ServerConfig {
            max_devices_per_user: Some(5),
            session_key_ttl: Duration::from_secs(3600),
        };
        let server = MessageServer::new(storage, config);

        assert_eq!(server.config().max_devices_per_user, Some(5));
        assert_eq!(server.config().session_key_ttl, Duration::from_secs(3600));
    }

    #[test]
    fn test_message_server_get_online_devices_empty() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(storage, ServerConfig::default());

        let devices = server.get_online_devices(12345);
        assert_eq!(devices.len(), 0);
    }

    #[test]
    fn test_message_server_get_device_context_not_found() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(storage, ServerConfig::default());

        let context = server.get_device_context(12345);
        assert!(context.is_none());
    }

    #[test]
    fn test_message_server_online_counts() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(storage, ServerConfig::default());

        assert_eq!(server.online_device_count(), 0);
        assert_eq!(server.online_user_count(), 0);
    }

    #[test]
    fn test_message_server_storage_access() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(Arc::clone(&storage), ServerConfig::default());

        // Verify we can access the storage
        let _storage_ref = server.storage();
    }

    #[test]
    fn test_message_server_key_manager_pins_an_active_key() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(storage, ServerConfig::default());

        // Verify we can access the authenticator
        assert!(
            server.key_manager().pinned_key().is_some(),
            "an active wire2 key is always available"
        );
    }

    #[test]
    fn test_message_server_key_manager_access() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(storage, ServerConfig::default());

        // Verify we can access the key manager
        let _key_mgr = server.key_manager();
    }

    #[test]
    fn test_message_server_rpc_server_access() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let mut server = harness_server();
        let _ = storage;

        // Verify we can access the RPC server
        let _rpc = server.rpc_server();
        let _rpc_mut = server.rpc_server_mut();
    }

    #[test]
    fn test_message_server_online_registry_access() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(storage, ServerConfig::default());

        // Verify we can access the online registry
        let _registry = server.online_registry();
    }

    #[test]
    fn test_message_server_register_rpc_handler() {
        use crate::server::rpc::{GetUserInfoHandler, SendMessageHandler};

        let storage = Arc::new(InMemoryServerStorage::new());
        let mut server = harness_server();
        let _ = storage;

        // Register handlers
        server
            .rpc_server_mut()
            .register_handler(Box::new(GetUserInfoHandler));
        server
            .rpc_server_mut()
            .register_handler(Box::new(SendMessageHandler));

        assert_eq!(server.rpc_server().handler_count(), 2);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_execute_rpc_handler_isolates_runtime_blocking_handlers() {
        use crate::server::rpc::RpcHandler;

        struct RuntimeBlockingHandler;

        impl RpcHandler for RuntimeBlockingHandler {
            fn handle(
                &self,
                _context: &crate::rpc_context::RpcContext,
                _params: &[u8],
            ) -> crate::error::ProtocolResult<Vec<u8>> {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| {
                        crate::error::ProtocolError::InternalError(format!(
                            "runtime build failed: {}",
                            e
                        ))
                    })?;
                let value = runtime.block_on(async { 7u8 });
                Ok(vec![value])
            }

            fn method_id(&self) -> i32 {
                424242
            }

            fn timeout(&self) -> Duration {
                Duration::from_secs(5)
            }
        }

        let storage = Arc::new(InMemoryServerStorage::new());
        let mut server = harness_server();
        let _ = storage;
        server
            .rpc_server_mut()
            .register_handler(Box::new(RuntimeBlockingHandler));

        let request = crate::protocol::ApiRequest {
            request_id: 11,
            method: "runtime.blocking".to_string(),
            method_id: 424242,
            params: vec![],
            request_time: 0,
            timeout: 5,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };
        let context = crate::rpc_context::RpcContext::builder()
            .connection_id("conn-test".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(Some(1))
            .request_id(11)
            .method_id(424242)
            .timestamp(0)
            .build();

        let response = server
            .execute_rpc_handler(&request, &context)
            .expect("runtime-blocking handler should succeed");

        assert!(response.success);
        match response.result {
            Some(api_response::Result::Data(data)) => assert_eq!(data, vec![7]),
            other => panic!("expected data result, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn execute_async_rpc_handler_cancels_work_when_the_server_deadline_expires() {
        use crate::server::rpc::RpcHandler;
        use std::sync::atomic::{AtomicBool, Ordering};

        struct NeverCompletesHandler {
            cancelled: Arc<AtomicBool>,
        }

        impl RpcHandler for NeverCompletesHandler {
            fn handle(
                &self,
                _context: &crate::rpc_context::RpcContext,
                _params: &[u8],
            ) -> crate::error::ProtocolResult<Vec<u8>> {
                panic!("async contract must not call the synchronous fallback")
            }

            fn method_id(&self) -> i32 {
                424243
            }

            fn timeout(&self) -> Duration {
                Duration::from_millis(1)
            }

            fn supports_async_dispatch(&self) -> bool {
                true
            }

            fn handle_async<'a>(
                &'a self,
                _context: &'a crate::rpc_context::RpcContext,
                _params: &'a [u8],
                cancellation: crate::server::rpc::RpcCancellationToken,
            ) -> crate::server::rpc::RpcHandlerFuture<'a> {
                let cancelled = Arc::clone(&self.cancelled);
                Box::pin(async move {
                    cancellation.cancelled().await;
                    cancelled.store(true, Ordering::SeqCst);
                    Err(crate::error::ProtocolError::RpcError {
                        code: 408,
                        message: "RPC_DEADLINE_EXCEEDED".to_string(),
                    })
                })
            }
        }

        let cancelled = Arc::new(AtomicBool::new(false));
        let storage = Arc::new(InMemoryServerStorage::new());
        let mut server = harness_server();
        let _ = storage;
        server
            .rpc_server_mut()
            .register_handler(Box::new(NeverCompletesHandler {
                cancelled: Arc::clone(&cancelled),
            }));
        let request = crate::protocol::ApiRequest {
            request_id: 12,
            method: "runtime.async_deadline".to_string(),
            method_id: 424243,
            params: vec![],
            request_time: 0,
            timeout: 60,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };
        let context = crate::rpc_context::RpcContext::builder()
            .connection_id("conn-async-deadline".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(Some(1))
            .request_id(12)
            .method_id(424243)
            .timestamp(0)
            .build();

        let response = server
            .execute_async_rpc_handler(&request, &context)
            .await
            .expect("deadline response should be encoded");

        assert!(!response.success);
        assert!(cancelled.load(Ordering::SeqCst));
        match response.result {
            Some(api_response::Result::Error(error)) => assert_eq!(error.code, 408),
            other => panic!("expected deadline error, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn test_send_update_to_device_offline() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(storage, ServerConfig::default());

        // Create a test update
        let update = crate::message::UpdateBuilder::new(1, 100, 1)
            .build_new_message(1001, 101, 201, "Test message".to_string())
            .expect("should build update");

        // Try to send to offline device
        let result = server.send_update_to_device(67890, 12345, update).await;

        // Should fail because device is offline
        assert!(result.is_err());
        match result {
            Err(crate::error::ProtocolError::InternalError(msg)) => {
                assert!(msg.contains("offline") || msg.contains("not found"));
            }
            _ => panic!("Expected InternalError for offline device"),
        }
    }

    #[tokio::test]
    async fn test_broadcast_update_to_user_no_devices() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(storage, ServerConfig::default());

        // Create a test update
        let update = crate::message::UpdateBuilder::new(1, 100, 1)
            .build_new_message(1001, 101, 201, "Broadcast message".to_string())
            .expect("should build update");

        // Try to broadcast to user with no devices
        let result = server.broadcast_update_to_user(67890, update).await;

        // Should succeed but reach 0 devices
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), 0);
    }

    #[tokio::test]
    async fn broadcast_update_skips_file_and_pending_connections_same_device() {
        use crate::server::{ConnectionContext, DeviceContext};

        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(storage, ServerConfig::default());
        let user_id = 7001;
        let device_id = 8001;

        let normal_conn = MockConnection::with_id("conn-normal", vec![]);
        let normal_sent = normal_conn.sent_frames();
        let device_ctx = DeviceContext::new(device_id, normal_conn);
        server.online_registry().register_device(device_ctx.clone());
        server
            .online_registry()
            .update_user_id(device_id, user_id)
            .expect("device should exist");
        server
            .online_registry()
            .mark_connection_role("conn-normal", ConnectionRole::Normal)
            .expect("normal connection should exist");

        let file_conn = MockConnection::with_id("conn-file", vec![]);
        let file_sent = file_conn.sent_frames();
        let file_ctx = DeviceContext::new(device_id, file_conn);
        server.online_registry().register_connection_context(
            ConnectionContext::from_device_context(
                "conn-file".to_string(),
                2,
                ConnectionRole::FileTransferOnly,
                &file_ctx,
            ),
        );
        server
            .online_registry()
            .update_user_id(device_id, user_id)
            .expect("device should exist");

        let pending_conn = MockConnection::with_id("conn-pending", vec![]);
        let pending_sent = pending_conn.sent_frames();
        let pending_ctx = DeviceContext::new(device_id, pending_conn);
        server.online_registry().register_connection_context(
            ConnectionContext::from_device_context(
                "conn-pending".to_string(),
                3,
                ConnectionRole::Pending,
                &pending_ctx,
            ),
        );
        server
            .online_registry()
            .update_user_id(device_id, user_id)
            .expect("device should exist");

        let update = crate::message::UpdateBuilder::new(1, 100, 1)
            .build_new_message(1001, 101, 201, "normal only".to_string())
            .expect("should build update");

        let reached = server
            .broadcast_update_to_user(user_id, update)
            .await
            .expect("broadcast should succeed");

        assert_eq!(reached, 1);
        assert_eq!(normal_sent.lock().unwrap().len(), 1);
        assert_eq!(file_sent.lock().unwrap().len(), 0);
        assert_eq!(pending_sent.lock().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn broadcast_update_to_user_for_app_excludes_other_application_connections() {
        use crate::server::{ConnectionContext, DeviceContext};

        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(storage, ServerConfig::default());
        let user_id = 7011;
        let device_id = 8011;

        let app_a_connection = MockConnection::with_id("conn-app-a", vec![]);
        let app_a_sent = app_a_connection.sent_frames();
        let app_a_context = DeviceContext::new(device_id, app_a_connection);
        server
            .online_registry()
            .register_device(app_a_context.clone());
        server
            .online_registry()
            .mark_connection_role("conn-app-a", ConnectionRole::Normal)
            .expect("first app connection should exist");

        let app_b_connection = MockConnection::with_id("conn-app-b", vec![]);
        let app_b_sent = app_b_connection.sent_frames();
        let app_b_context = DeviceContext::new(device_id, app_b_connection);
        server.online_registry().register_connection_context(
            ConnectionContext::from_device_context(
                "conn-app-b".to_string(),
                2,
                ConnectionRole::Normal,
                &app_b_context,
            ),
        );

        server
            .bind_authenticated_connection(
                "conn-app-a",
                device_id,
                1,
                user_id,
                900,
                "auth-session-a".to_string(),
                "tenant-a".to_string(),
            )
            .expect("first app connection should bind");
        server
            .bind_authenticated_connection(
                "conn-app-b",
                device_id,
                2,
                user_id,
                901,
                "auth-session-b".to_string(),
                "tenant-b".to_string(),
            )
            .expect("second app connection should bind");

        let update = crate::message::UpdateBuilder::new(1, 100, 1)
            .build_new_message(1001, 101, 201, "app a only".to_string())
            .expect("should build update");
        let reached = server
            .broadcast_update_to_user_for_app(user_id, 900, update)
            .await
            .expect("app-scoped broadcast should succeed");

        assert_eq!(reached, 1);
        assert_eq!(app_a_sent.lock().unwrap().len(), 1);
        assert_eq!(app_b_sent.lock().unwrap().len(), 0);
    }

    /// Realtime fan-out selects live application sessions and omits the initiating device.
    #[tokio::test]
    async fn account_realtime_broadcast_omits_sender_device_and_other_application() {
        use crate::server::{ConnectionContext, DeviceContext};

        let server = MessageServer::new(
            Arc::new(InMemoryServerStorage::new()),
            ServerConfig::default(),
        );
        let mut receivers = Vec::new();
        for (connection_id, app_id, device_id) in [
            ("typing-receive", 900, 8011),
            ("typing-excluded", 900, 8012),
            ("typing-foreign-app", 901, 8013),
        ] {
            let connection = MockConnection::with_id(connection_id, vec![]);
            receivers.push(connection.sent_frames());
            let context = DeviceContext::new(device_id, connection);
            server.online_registry().register_connection_context(
                ConnectionContext::from_device_context(
                    connection_id.to_owned(),
                    device_id,
                    ConnectionRole::Normal,
                    &context,
                ),
            );
            server
                .bind_authenticated_connection(
                    connection_id,
                    device_id,
                    device_id,
                    7011,
                    app_id,
                    format!("session-{connection_id}"),
                    format!("tenant-{app_id}"),
                )
                .expect("authenticated connection must be registered");
        }

        let update = crate::message::UpdateBuilder::new(1, 100, 1)
            .build_new_message(1001, 101, 201, "scoped realtime packet".into())
            .unwrap();
        let delivered = server
            .broadcast_update_to_user_for_app_except_device(7011, 900, Some(8012), update)
            .await
            .expect("realtime broadcast must succeed");

        assert_eq!(delivered, 1);
        let send_counts: Vec<_> = receivers
            .iter()
            .map(|sent| sent.lock().unwrap().len())
            .collect();
        assert_eq!(send_counts, [1, 0, 0]);
    }

    #[tokio::test]
    async fn send_update_to_device_skips_multiple_file_connections_same_device() {
        use crate::server::{ConnectionContext, DeviceContext};

        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(storage, ServerConfig::default());
        let user_id = 7051;
        let device_id = 8051;

        let normal_conn = MockConnection::with_id("conn-normal", vec![]);
        let normal_sent = normal_conn.sent_frames();
        let normal_ctx = DeviceContext::new(device_id, normal_conn);
        server.online_registry().register_device(normal_ctx);
        server
            .online_registry()
            .update_user_id(device_id, user_id)
            .expect("device should exist");
        server
            .online_registry()
            .mark_connection_role("conn-normal", ConnectionRole::Normal)
            .expect("normal connection should exist");

        let mut file_sent_frames = Vec::new();
        for index in 0..3 {
            let connection_id = format!("conn-file-{index}");
            let file_conn = MockConnection::with_id(&connection_id, vec![]);
            file_sent_frames.push(file_conn.sent_frames());
            let file_ctx = DeviceContext::new(device_id, file_conn);
            server.online_registry().register_connection_context(
                ConnectionContext::from_device_context(
                    connection_id,
                    2 + index,
                    ConnectionRole::FileTransferOnly,
                    &file_ctx,
                ),
            );
            server
                .online_registry()
                .update_user_id(device_id, user_id)
                .expect("device should exist");
        }

        let update = crate::message::UpdateBuilder::new(1, 100, 1)
            .build_new_message(1001, 101, 201, "device normal only".to_string())
            .expect("should build update");

        server
            .send_update_to_device(user_id, device_id, update)
            .await
            .expect("device update should reach the normal connection");

        assert_eq!(normal_sent.lock().unwrap().len(), 1);
        for sent in file_sent_frames {
            assert_eq!(sent.lock().unwrap().len(), 0);
        }
    }

    #[tokio::test]
    async fn send_update_to_device_with_msg_id_returns_server_message_id_in_frame() {
        use crate::server::DeviceContext;

        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(storage, ServerConfig::default());
        let user_id = 7061;
        let device_id = 8061;

        let normal_conn = MockConnection::with_id("conn-normal", vec![]);
        let normal_sent = normal_conn.sent_frames();
        let normal_ctx = DeviceContext::new(device_id, normal_conn);
        server.online_registry().register_device(normal_ctx);
        server
            .online_registry()
            .update_user_id(device_id, user_id)
            .expect("device should exist");
        server
            .online_registry()
            .mark_connection_role("conn-normal", ConnectionRole::Normal)
            .expect("normal connection should exist");

        let update = crate::message::UpdateBuilder::new(1, 100, 1)
            .build_new_message(1001, 101, 201, "message id".to_string())
            .expect("should build update");

        let msg_id = server
            .send_update_to_device_with_msg_id(user_id, device_id, update)
            .await
            .expect("device update should return server message id");

        assert!(msg_id > 0);
        assert_eq!(
            msg_id & 3,
            0,
            "server message id must end with two zero bits"
        );
        let sent = normal_sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        let push = recorded_push(&sent[0]);
        assert_eq!(push.kind(), crate::wire2::MessageKind::Push);
        assert_eq!(
            crate::wire2::uk::push_msg_id(&push),
            Some(msg_id),
            "L1 msg_id travels in PUSH ext 0x81"
        );
    }

    #[tokio::test]
    async fn send_update_to_connection_requires_matching_normal_connection() {
        use crate::server::{ConnectionContext, DeviceContext};

        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(storage, ServerConfig::default());
        let user_id = 7101;
        let device_id = 8101;

        let normal_conn = MockConnection::with_id("conn-normal", vec![]);
        let normal_sent = normal_conn.sent_frames();
        let normal_ctx = DeviceContext::new(device_id, normal_conn);
        server.online_registry().register_device(normal_ctx.clone());
        server
            .online_registry()
            .update_user_id(device_id, user_id)
            .expect("device should exist");
        server
            .online_registry()
            .mark_connection_role("conn-normal", ConnectionRole::Normal)
            .expect("normal connection should exist");

        let file_conn = MockConnection::with_id("conn-file", vec![]);
        let file_sent = file_conn.sent_frames();
        let file_ctx = DeviceContext::new(device_id, file_conn);
        server.online_registry().register_connection_context(
            ConnectionContext::from_device_context(
                "conn-file".to_string(),
                2,
                ConnectionRole::FileTransferOnly,
                &file_ctx,
            ),
        );
        server
            .online_registry()
            .update_user_id(device_id, user_id)
            .expect("device should exist");

        let update = crate::message::UpdateBuilder::new(1, 100, 1)
            .build_new_message(1001, 101, 201, "direct normal only".to_string())
            .expect("should build update");

        server
            .send_update_to_connection(user_id, "conn-normal", update.clone())
            .await
            .expect("normal connection should accept direct update");
        assert_eq!(normal_sent.lock().unwrap().len(), 1);
        assert_eq!(file_sent.lock().unwrap().len(), 0);

        let file_result = server
            .send_update_to_connection(user_id, "conn-file", update.clone())
            .await;
        assert!(file_result.is_err());
        assert_eq!(file_sent.lock().unwrap().len(), 0);

        let wrong_user_result = server
            .send_update_to_connection(user_id + 1, "conn-normal", update)
            .await;
        assert!(wrong_user_result.is_err());
        assert_eq!(normal_sent.lock().unwrap().len(), 1);
    }

    #[test]
    fn test_server_config_default() {
        let config = ServerConfig::default();
        assert_eq!(config.max_devices_per_user, None);
        assert_eq!(config.session_key_ttl, Duration::from_secs(365 * 24 * 3600));
    }

    #[tokio::test]
    async fn test_handle_connection_processes_api_request_and_returns_api_response() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let mut server = harness_server();
        let _ = storage;
        server
            .rpc_server_mut()
            .register_handler(Box::new(crate::server::rpc::GetUserInfoHandler));

        let device_id = harness_device_id();
        let user_id = 9900i64;
        let device_ctx = crate::server::DeviceContext::new(device_id, MockConnection::new(vec![]));
        server.online_registry().register_device(device_ctx);
        server
            .online_registry()
            .update_user_id(device_id, user_id)
            .expect("device should exist");

        let request_payload = vec![1u8, 2, 3, 4];
        let api_request = crate::protocol::ApiRequest {
            request_id: 12345,
            method: "getUserInfo".to_string(),
            method_id: 1001,
            params: request_payload.clone(),
            request_time: 111,
            timeout: 10,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        let wire = api_request_wire(device_id, 0, api_request);

        let mut conn = MockConnection::new(vec![wire]);
        drive(&mut server, &mut conn)
            .await
            .expect("handle_connection should finish gracefully");

        let sent = conn.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        let response_container =
            decode_response_container(&sent[0]).expect("decode response container");
        assert_eq!(response_container.message_count, 1);
        let response_message = &response_container.messages[0];
        assert_eq!(response_message.constructor_id, api::API_RESPONSE);

        match &response_message.payload {
            Some(crate::protocol::message::Payload::ApiResponse(resp)) => {
                assert_eq!(resp.request_id, 12345);
                assert!(resp.success);
                match &resp.result {
                    Some(api_response::Result::Data(data)) => {
                        assert_eq!(data, &request_payload);
                    }
                    other => panic!("expected data result, got {:?}", other),
                }
            }
            other => panic!("expected ApiResponse payload, got {:?}", other),
        }

        assert!(
            server
                .online_registry()
                .get_connection_context("mock-conn")
                .is_none(),
            "a completed transport connection must release its online context"
        );
    }

    #[tokio::test]
    async fn test_handle_connection_api_request_propagates_app_id_to_rpc_context() {
        use crate::server::rpc::RpcHandler;

        struct AppIdEchoHandler;

        impl RpcHandler for AppIdEchoHandler {
            fn handle(
                &self,
                context: &crate::rpc_context::RpcContext,
                _params: &[u8],
            ) -> crate::error::ProtocolResult<Vec<u8>> {
                Ok(context.app_id().unwrap_or_default().to_be_bytes().to_vec())
            }

            fn method_id(&self) -> i32 {
                424244
            }

            fn timeout(&self) -> Duration {
                Duration::from_secs(5)
            }
        }

        let storage = Arc::new(InMemoryServerStorage::new());
        let mut server = harness_server();
        let _ = storage;
        server
            .rpc_server_mut()
            .register_handler(Box::new(AppIdEchoHandler));

        let device_id = harness_device_id();
        let user_id = 9901i64;
        let app_id = 5001i64;
        let device_ctx = crate::server::DeviceContext::new(device_id, MockConnection::new(vec![]));
        server.online_registry().register_device(device_ctx);
        server
            .online_registry()
            .update_app_id(device_id, app_id)
            .expect("device should exist");
        server
            .online_registry()
            .update_user_id(device_id, user_id)
            .expect("device should exist");

        let api_request = crate::protocol::ApiRequest {
            request_id: 54321,
            method: "appIdEcho".to_string(),
            method_id: 424244,
            params: vec![],
            request_time: 222,
            timeout: 10,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        let wire = api_request_wire(device_id, 0, api_request);

        let mut conn = MockConnection::new(vec![wire]);
        drive(&mut server, &mut conn)
            .await
            .expect("handle_connection should finish gracefully");

        let sent = conn.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        let response_container =
            decode_response_container(&sent[0]).expect("decode response container");
        let response_message = &response_container.messages[0];

        match &response_message.payload {
            Some(crate::protocol::message::Payload::ApiResponse(resp)) => {
                assert!(resp.success);
                match &resp.result {
                    Some(api_response::Result::Data(data)) => {
                        let observed = i64::from_be_bytes(
                            data.clone()
                                .try_into()
                                .expect("app_id response payload should be 8 bytes"),
                        );
                        assert_eq!(observed, app_id);
                    }
                    other => panic!("expected data result, got {:?}", other),
                }
            }
            other => panic!("expected ApiResponse payload, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn should_propagate_authenticated_connection_scope_to_rpc_handler() {
        use crate::server::rpc::RpcHandler;

        struct AuthenticatedScopeEchoHandler {
            seen: Arc<Mutex<Option<(i64, i64, i64, String, String)>>>,
        }

        impl RpcHandler for AuthenticatedScopeEchoHandler {
            fn handle(
                &self,
                context: &crate::rpc_context::RpcContext,
                _params: &[u8],
            ) -> crate::error::ProtocolResult<Vec<u8>> {
                *self.seen.lock().unwrap() = Some((
                    context.app_id().expect("authenticated app scope"),
                    context.user_id().expect("authenticated user scope"),
                    context.device_id(),
                    context
                        .auth_session_id()
                        .expect("authenticated session scope")
                        .to_string(),
                    context
                        .tenant_id()
                        .expect("authenticated tenant scope")
                        .to_string(),
                ));
                Ok(b"trusted-scope".to_vec())
            }

            fn method_id(&self) -> i32 {
                424_245
            }

            fn timeout(&self) -> Duration {
                Duration::from_secs(5)
            }
        }

        // given
        let storage = Arc::new(InMemoryServerStorage::new());
        let mut server = harness_server();
        let _ = storage;
        let seen = Arc::new(Mutex::new(None));
        server
            .rpc_server_mut()
            .register_handler(Box::new(AuthenticatedScopeEchoHandler {
                seen: Arc::clone(&seen),
            }));

        let device_id = harness_device_id();
        let user_id = 9_901i64;
        let app_id = 5_001i64;
        let session_id = WIRE2_SESSION_ID;
        let auth_session_id = "auth-session-5001";
        let tenant_id = "00000000-0000-0000-0000-000000000001";
        let device_context =
            crate::server::DeviceContext::new(device_id, MockConnection::new(vec![]));
        server
            .online_registry()
            .register_device(device_context.clone());
        server.online_registry().register_connection_context(
            crate::server::ConnectionContext::from_device_context(
                "authenticated-scope-conn".to_string(),
                session_id,
                ConnectionRole::Normal,
                &device_context,
            ),
        );
        server
            .bind_authenticated_connection(
                "authenticated-scope-conn",
                device_id,
                session_id,
                user_id,
                app_id,
                auth_session_id.to_string(),
                tenant_id.to_string(),
            )
            .expect("server-verified connection scope should bind");
        let api_request = crate::protocol::ApiRequest {
            request_id: 54_321,
            method: "authenticatedScopeEcho".to_string(),
            method_id: 424_245,
            params: vec![],
            request_time: 222,
            timeout: 10,
            app_id,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };
        let mut connection = MockConnection::with_id(
            "authenticated-scope-conn",
            vec![api_request_wire(device_id, session_id, api_request)],
        );

        // when
        drive(&mut server, &mut connection)
            .await
            .expect("authenticated request should dispatch");

        // then
        assert_eq!(
            *seen.lock().unwrap(),
            Some((
                app_id,
                user_id,
                device_id,
                auth_session_id.to_string(),
                tenant_id.to_string(),
            ))
        );
        let response = response_from_sent(&connection.sent.lock().unwrap());
        assert!(response.success);
        assert_eq!(response.app_id, app_id);
        assert_eq!(
            response.result,
            Some(api_response::Result::Data(b"trusted-scope".to_vec()))
        );
    }

    #[tokio::test]
    async fn test_handle_connection_api_request_rejects_invalid_invoke_mode() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let mut server = harness_server();
        let _ = storage;
        server
            .rpc_server_mut()
            .register_handler(Box::new(crate::server::rpc::GetUserInfoHandler));

        let device_id = harness_device_id();
        let user_id = 9002i64;
        let device_ctx = crate::server::DeviceContext::new(device_id, MockConnection::new(vec![]));
        server.online_registry().register_device(device_ctx);
        server
            .online_registry()
            .update_user_id(device_id, user_id)
            .expect("device should exist");

        let api_request = crate::protocol::ApiRequest {
            request_id: 60001,
            method: "getUserInfo".to_string(),
            method_id: 1001,
            params: vec![1u8, 2, 3],
            request_time: 333,
            timeout: 10,
            app_id: 0,
            invoke_mode: 99,
            invoke_layer: 0,
            invoke_scope: None,
        };

        let wire = api_request_wire(device_id, 0, api_request);
        let mut conn = MockConnection::new(vec![wire]);
        drive(&mut server, &mut conn)
            .await
            .expect("handle_connection should finish gracefully");

        let sent = conn.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        let response_container =
            decode_response_container(&sent[0]).expect("decode response container");
        let response_message = &response_container.messages[0];
        match &response_message.payload {
            Some(crate::protocol::message::Payload::ApiResponse(resp)) => {
                assert_eq!(resp.request_id, 60001);
                assert!(!resp.success);
                match &resp.result {
                    Some(api_response::Result::Error(error)) => {
                        assert_eq!(error.code, 400);
                        assert_eq!(error.message, "INVALID_INVOKE_MODE_99");
                    }
                    other => panic!("expected error result, got {:?}", other),
                }
            }
            other => panic!("expected ApiResponse payload, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn test_handle_connection_api_request_rejects_with_layer_without_layer_value() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let mut server = harness_server();
        let _ = storage;
        server
            .rpc_server_mut()
            .register_handler(Box::new(crate::server::rpc::GetUserInfoHandler));

        let device_id = harness_device_id();
        let user_id = 9012i64;
        let device_ctx = crate::server::DeviceContext::new(device_id, MockConnection::new(vec![]));
        server.online_registry().register_device(device_ctx);
        server
            .online_registry()
            .update_user_id(device_id, user_id)
            .expect("device should exist");

        let api_request = crate::protocol::ApiRequest {
            request_id: 60002,
            method: "getUserInfo".to_string(),
            method_id: 1001,
            params: vec![4u8, 5, 6],
            request_time: 444,
            timeout: 10,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeWithLayer as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        let wire = api_request_wire(device_id, 0, api_request);
        let mut conn = MockConnection::new(vec![wire]);
        drive(&mut server, &mut conn)
            .await
            .expect("handle_connection should finish gracefully");

        let sent = conn.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        let response_container =
            decode_response_container(&sent[0]).expect("decode response container");
        let response_message = &response_container.messages[0];
        match &response_message.payload {
            Some(crate::protocol::message::Payload::ApiResponse(resp)) => {
                assert_eq!(resp.request_id, 60002);
                assert!(!resp.success);
                match &resp.result {
                    Some(api_response::Result::Error(error)) => {
                        assert_eq!(error.code, 400);
                        assert_eq!(error.message, "INVOKE_LAYER_REQUIRED_FOR_WITH_LAYER");
                    }
                    other => panic!("expected error result, got {:?}", other),
                }
            }
            other => panic!("expected ApiResponse payload, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn file_transfer_connection_rejects_followup_non_file_rpc() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let mut server = harness_server();
        let _ = storage;
        server
            .rpc_server_mut()
            .register_handler(Box::new(crate::server::rpc::GetUserInfoHandler));

        let device_id = harness_device_id();
        let user_id = 9022i64;
        let device_ctx = crate::server::DeviceContext::new(
            device_id,
            MockConnection::with_id("mock-conn", vec![]),
        );
        server.online_registry().register_device(device_ctx);
        server
            .online_registry()
            .update_user_id(device_id, user_id)
            .expect("device should exist");

        let file_request = crate::protocol::ApiRequest {
            request_id: 61001,
            method: "file.upload".to_string(),
            method_id: crate::protocol::ApiMethodId::ApiFileUpload as i32,
            params: vec![],
            request_time: 555,
            timeout: 10,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeWithoutUpdates as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };
        let normal_request = crate::protocol::ApiRequest {
            request_id: 61002,
            method: "getUserInfo".to_string(),
            method_id: 1001,
            params: vec![1, 2, 3],
            request_time: 556,
            timeout: 10,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        let mut conn = MockConnection::with_id(
            "mock-conn",
            vec![
                api_request_wire(device_id, 103, file_request),
                api_request_wire(device_id, 103, normal_request),
            ],
        );
        drive(&mut server, &mut conn)
            .await
            .expect("handle_connection should finish gracefully");

        let sent = conn.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);

        let first_response = response_from_sent(&sent[0..1]);
        assert!(!first_response.success);
        match first_response.result {
            Some(api_response::Result::Error(error)) => {
                assert_eq!(error.code, 1005);
            }
            other => panic!("expected missing handler error, got {:?}", other),
        }

        let second_response = response_from_sent(&sent[1..2]);
        assert!(!second_response.success);
        match second_response.result {
            Some(api_response::Result::Error(error)) => {
                assert_eq!(error.code, 403);
                assert_eq!(
                    error.message,
                    "FILE_TRANSFER_CONNECTION_REJECTS_NON_FILE_RPC"
                );
            }
            other => panic!("expected role gate error, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn pending_connection_first_file_rpc_marks_file_transfer_only() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(storage, ServerConfig::default());

        let device_id = 9031i64;
        let user_id = 9032i64;
        let device_ctx = crate::server::DeviceContext::new(
            device_id,
            MockConnection::with_id("mock-conn", vec![]),
        );
        server.online_registry().register_device(device_ctx);
        server
            .online_registry()
            .update_user_id(device_id, user_id)
            .expect("device should exist");

        let file_request = crate::protocol::ApiRequest {
            request_id: 62001,
            method: "file.download".to_string(),
            method_id: crate::protocol::ApiMethodId::ApiFileDownload as i32,
            params: vec![],
            request_time: 555,
            timeout: 10,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeWithoutUpdates as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        let role = server
            .classify_api_request_connection_role("mock-conn", &file_request)
            .expect("pending file request should classify the connection");
        assert_eq!(role, ConnectionRole::FileTransferOnly);

        assert_eq!(
            server
                .online_registry()
                .get_connection_context("mock-conn")
                .map(|context| context.role),
            Some(ConnectionRole::FileTransferOnly)
        );
    }

    #[tokio::test]
    async fn normal_connection_rejects_file_rpc() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(storage, ServerConfig::default());

        let device_id = 9041i64;
        let user_id = 9042i64;
        let device_ctx = crate::server::DeviceContext::new(
            device_id,
            MockConnection::with_id("mock-conn", vec![]),
        );
        server.online_registry().register_device(device_ctx);
        server
            .online_registry()
            .update_user_id(device_id, user_id)
            .expect("device should exist");

        let normal_request = crate::protocol::ApiRequest {
            request_id: 63001,
            method: "getUserInfo".to_string(),
            method_id: 1001,
            params: vec![1, 2, 3],
            request_time: 556,
            timeout: 10,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };
        let file_request = crate::protocol::ApiRequest {
            request_id: 63002,
            method: "file.upload".to_string(),
            method_id: crate::protocol::ApiMethodId::ApiFileUpload as i32,
            params: vec![],
            request_time: 557,
            timeout: 10,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeWithoutUpdates as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        let role = server
            .classify_api_request_connection_role("mock-conn", &normal_request)
            .expect("pending non-file request should classify the connection");
        assert_eq!(role, ConnectionRole::Normal);

        let error = server
            .classify_api_request_connection_role("mock-conn", &file_request)
            .expect_err("normal connection must reject file RPC");
        assert_eq!(error.code, 403);
        assert_eq!(error.message, "NORMAL_CONNECTION_REJECTS_FILE_RPC");

        assert_eq!(
            server
                .online_registry()
                .get_connection_context("mock-conn")
                .map(|context| context.role),
            Some(ConnectionRole::Normal)
        );
    }

    #[tokio::test]
    async fn wire2_dispatch_normal_connection_rejects_file_rpc() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(storage, ServerConfig::default());

        let device_id = 9051i64;
        let user_id = 9052i64;
        let session_id = 1i64;
        let device_ctx = crate::server::DeviceContext::new(
            device_id,
            MockConnection::with_id("mock-encrypted-normal", vec![]),
        );
        server.online_registry().register_device(device_ctx);
        server
            .online_registry()
            .update_user_id(device_id, user_id)
            .expect("device should exist");
        server
            .online_registry()
            .mark_connection_role("mock-encrypted-normal", ConnectionRole::Normal)
            .expect("connection should exist");

        let request = crate::protocol::ApiRequest {
            request_id: 64002,
            method: "file.upload".to_string(),
            method_id: crate::protocol::ApiMethodId::ApiFileUpload as i32,
            params: vec![],
            request_time: 557,
            timeout: 10,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeWithoutUpdates as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        let response = server
            .dispatch_api_request(
                request.clone(),
                device_id,
                session_id,
                "mock-encrypted-normal".to_string(),
            )
            .await
            .expect("dispatch returns an ApiResponse");
        assert!(!response.success);
        let error = match response.result.expect("response result") {
            crate::protocol::api_response::Result::Error(error) => error,
            other => panic!("expected ApiError, got {:?}", other),
        };
        assert_eq!(error.code, 403);
        assert_eq!(error.message, "NORMAL_CONNECTION_REJECTS_FILE_RPC");
    }

    #[tokio::test]
    async fn wire2_dispatch_first_file_rpc_registers_sibling_connection_as_file_only() {
        let storage = Arc::new(InMemoryServerStorage::new());
        let server = MessageServer::new(storage, ServerConfig::default());

        let device_id = 9061i64;
        let user_id = 9062i64;
        let session_id = 1i64;
        let device_ctx = crate::server::DeviceContext::new(
            device_id,
            MockConnection::with_id("mock-encrypted-normal-main", vec![]),
        );
        server.online_registry().register_device(device_ctx);
        server
            .online_registry()
            .update_user_id(device_id, user_id)
            .expect("device should exist");
        server
            .online_registry()
            .mark_connection_role("mock-encrypted-normal-main", ConnectionRole::Normal)
            .expect("connection should exist");

        let request = crate::protocol::ApiRequest {
            request_id: 64003,
            method: "file.getFsConfig".to_string(),
            method_id: crate::protocol::ApiMethodId::ApiFileGetFsConfig as i32,
            params: vec![],
            request_time: 558,
            timeout: 10,
            app_id: 0,
            invoke_mode: crate::protocol::ApiInvokeModeValue::ApiInvokeModeWithoutUpdates as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        let result = server
            .dispatch_api_request(
                request.clone(),
                device_id,
                session_id,
                "mock-encrypted-file-sibling".to_string(),
            )
            .await;
        match result {
            Ok(_) => {}
            Err(crate::error::ProtocolError::InvalidConstructorId(id)) => {
                assert_eq!(id, request.method_id);
            }
            Err(error) => panic!("unexpected file response error: {error}"),
        }

        assert_eq!(
            server
                .online_registry()
                .get_connection_context("mock-encrypted-file-sibling")
                .map(|context| context.role),
            Some(ConnectionRole::FileTransferOnly)
        );
    }

    #[tokio::test]
    async fn handle_connection_rejects_legacy_mcav_with_hs_reject_and_never_dispatches() {
        let mut server = harness_server();
        let (c2s_tx, c2s_rx) = tokio::sync::mpsc::unbounded_channel();
        let (s2c_tx, mut s2c_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut end = PipeEnd {
            id: "legacy".into(),
            tx: s2c_tx,
            rx: c2s_rx,
        };
        // a well-formed legacy MCAV v1 header (the retired ECDH/AES-IGE layer)
        c2s_tx
            .send(hex::decode("4d4341560001000000000004000000040000000100000000").unwrap())
            .unwrap();
        drop(c2s_tx);
        server
            .handle_connection(&mut end)
            .await
            .expect("closes gracefully");
        drop(end);
        let reject = s2c_rx.recv().await.expect("HS_REJECT before close");
        let frame = crate::wire2::frame::decode_frame(&reject, &Default::default()).unwrap();
        assert_eq!(frame.frame_type, crate::wire2::frame::FrameType::HsReject);
        assert_eq!(
            crate::wire2::frame::decode_reject(&frame.body)
                .unwrap()
                .reason,
            Some(crate::wire2::WireReason::WireLegacyMcav)
        );
        assert!(s2c_rx.recv().await.is_none(), "nothing else is sent");
    }

    #[tokio::test]
    async fn handle_connection_answers_requests_only_inside_aead_records() {
        let mut server = harness_server();
        server
            .rpc_server_mut()
            .register_handler(Box::new(crate::server::rpc::GetUserInfoHandler));
        let device_ctx = crate::server::DeviceContext::new(
            harness_device_id(),
            MockConnection::with_id("aead", vec![]),
        );
        server.online_registry().register_device(device_ctx);
        server
            .online_registry()
            .update_user_id(harness_device_id(), 77)
            .expect("device should exist");
        let request = crate::protocol::ApiRequest {
            request_id: 5,
            method_id: 1001,
            params: vec![9],
            ..Default::default()
        };
        let mut conn = MockConnection::with_id("aead", vec![api_request_wire(0, 0, request)]);
        drive(&mut server, &mut conn).await.unwrap();
        let response = response_from_sent(&conn.sent.lock().unwrap());
        assert_eq!(response.request_id, 5);
        assert!(response.success, "{response:?}");
    }

    // --- P2-WIRE: msg3 / wire.Authenticate authentication, allowlist and server streams in handle_connection ---

    /// TEST-ONLY verifier: `tok:<user>:<device>`.
    struct HarnessTokens;

    impl crate::server::session_auth::SessionAuthenticator for HarnessTokens {
        fn verify_access_token<'a>(
            &'a self,
            token: &'a str,
        ) -> crate::server::session_auth::AuthFuture<'a, crate::server::AuthenticatedIdentity>
        {
            Box::pin(async move {
                let parts: Vec<&str> = token.split(':').collect();
                match parts.as_slice() {
                    ["tok", user, device] => Ok(crate::server::AuthenticatedIdentity {
                        user_id: user.parse().unwrap(),
                        device_id: device.parse().unwrap(),
                        platform_binding: None,
                        session_id: 1,
                        app_id: 1,
                        auth_session_id: "as-harness".into(),
                        tenant_id: "t-harness".into(),
                        account_ref: format!("acct_{user}"),
                        session_expires_at_us: 0,
                    }),
                    _ => Err(crate::wire2::auth::credentials_rejected()),
                }
            })
        }
    }

    fn harness_token(user: i64) -> String {
        format!("tok:{user}:{}", harness_device_id())
    }

    /// Drives `handle_connection` with msg3 `auth`; sends each `(message, is_stream)` and waits until it is
    /// complete (ERROR, unary RESPONSE, or END_STREAM). Returns every message the client received.
    async fn drive_messages(
        server: &mut MessageServer<InMemoryServerStorage>,
        auth: crate::wire2::control::ClientAuth,
        requests: Vec<(crate::wire2::WireMessage, bool)>,
    ) -> Vec<crate::wire2::WireMessage> {
        use crate::wire2::{ClientEndpoint, ClientEvent, Fields};
        let (c2s_tx, c2s_rx) = tokio::sync::mpsc::unbounded_channel();
        let (s2c_tx, mut s2c_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        let mut server_end = PipeEnd {
            id: "auth-conn".into(),
            tx: s2c_tx,
            rx: c2s_rx,
        };
        let client = async move {
            let cfg = crate::wire2::ClientHandshakeConfig {
                server_key: crate::wire2::PinnedServerKey::from_public(
                    crate::wire2::keys::x25519_public(&HARNESS_SERVER_KEY),
                ),
                app_ref: "app_test".into(),
                client_build: "harness".into(),
                transport: crate::wire2::TransportKind::Wss,
                client_static_private: HARNESS_CLIENT_KEY,
                offer: crate::wire2::control::ClientOffer::default(),
                rekey: Default::default(),
            };
            let (mut endpoint, init) =
                ClientEndpoint::connect(cfg, auth).expect("client handshake start");
            c2s_tx.send(init).unwrap();
            let resp = s2c_rx.recv().await.expect("HS_RESP");
            let (_, frames) = endpoint.on_frame(&resp).expect("HS_RESP accepted");
            for f in frames {
                c2s_tx.send(f).unwrap();
            }
            let handle = endpoint.session().expect("established");
            let mut received = Vec::new();
            // the terminal SESSION always precedes request handling
            'session: while let Some(frame) = s2c_rx.recv().await {
                if let (ClientEvent::Messages(ms), _) =
                    endpoint.on_frame(&frame).expect("server record")
                {
                    let done = ms.iter().any(|m| matches!(m.fields, Fields::Session { state } if state != crate::wire2::control::session_state::RESUME_REJECTED));
                    received.extend(ms);
                    if done {
                        break 'session;
                    }
                }
            }
            for (message, is_stream) in requests {
                let Fields::Request { request_id, .. } = message.fields else {
                    panic!("requests only")
                };
                for f in handle.seal(&message).unwrap() {
                    c2s_tx.send(f).unwrap();
                }
                'wait: while let Some(frame) = s2c_rx.recv().await {
                    if let (ClientEvent::Messages(ms), out) =
                        endpoint.on_frame(&frame).expect("server record")
                    {
                        for f in out {
                            c2s_tx.send(f).unwrap();
                        }
                        for m in ms {
                            let complete = match m.fields {
                                Fields::Error { request_id: id, .. } => id == request_id,
                                Fields::Response { request_id: id, .. } => {
                                    id == request_id && (!is_stream || m.end_stream)
                                }
                                _ => false,
                            };
                            received.push(m);
                            if complete {
                                break 'wait;
                            }
                        }
                    }
                }
            }
            drop(c2s_tx);
            received
        };
        let joined = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(server.handle_connection(&mut server_end), client)
        });
        let (result, received) = joined.await.expect("connection script finished within 5 s");
        result.expect("handle_connection ends gracefully");
        received
    }

    fn uk_request(id: u64, method_id: i32, params: Vec<u8>) -> crate::wire2::WireMessage {
        let request = crate::protocol::ApiRequest {
            request_id: id as i64 + 1000,
            method_id,
            params,
            ..Default::default()
        };
        crate::wire2::uk::request_message(id, &request, 10_000)
    }

    fn session_states(messages: &[crate::wire2::WireMessage]) -> Vec<u8> {
        messages
            .iter()
            .filter_map(crate::wire2::auth::decode_session_state)
            .map(|(s, _)| s)
            .collect()
    }

    #[tokio::test]
    async fn handle_connection_authenticates_a_msg3_token_and_dispatches_with_its_identity() {
        let mut server = harness_server();
        server.set_session_authenticator(Arc::new(HarnessTokens));
        server
            .rpc_server_mut()
            .register_handler(Box::new(crate::server::rpc::GetUserInfoHandler));
        let auth = crate::wire2::control::ClientAuth {
            access_token: harness_token(4242),
            ..Default::default()
        };
        let got = drive_messages(
            &mut server,
            auth,
            vec![(uk_request(1, 1001, vec![7]), false)],
        )
        .await;
        assert_eq!(
            session_states(&got),
            vec![crate::wire2::control::session_state::AUTHENTICATED]
        );
        let response = got
            .iter()
            .find(|m| matches!(m.fields, crate::wire2::Fields::Response { .. }))
            .expect("RESPONSE");
        let response = crate::wire2::uk::decode_response(response).unwrap();
        assert!(
            response.success,
            "dispatched with the verified identity: {response:?}"
        );
        assert_eq!(response.result, Some(api_response::Result::Data(vec![7])));
    }

    #[tokio::test]
    async fn handle_connection_keeps_unauthenticated_channels_on_the_wire_allowlist() {
        let mut server = harness_server();
        server.set_session_authenticator(Arc::new(HarnessTokens));
        server
            .rpc_server_mut()
            .register_handler(Box::new(crate::server::rpc::GetUserInfoHandler));
        let got = drive_messages(
            &mut server,
            Default::default(),
            vec![(uk_request(1, 1001, vec![7]), false)],
        )
        .await;
        assert_eq!(
            session_states(&got),
            vec![crate::wire2::control::session_state::PENDING_AUTH]
        );
        let error = got
            .iter()
            .find(|m| matches!(m.fields, crate::wire2::Fields::Error { .. }))
            .expect("ERROR");
        let status = crate::wire2::uk::decode_status(error).unwrap();
        assert_eq!(
            (status.code, status.safe_message.as_str()),
            (
                crate::wire2::control::error_code::AUTH_REQUIRED,
                "REQ_AUTH_REQUIRED"
            )
        );
        assert!(
            !got.iter()
                .any(|m| matches!(m.fields, crate::wire2::Fields::Response { .. })),
            "never dispatched"
        );
    }

    #[tokio::test]
    async fn handle_connection_refuses_a_token_bound_to_another_device() {
        let mut server = harness_server();
        server.set_session_authenticator(Arc::new(HarnessTokens));
        server
            .rpc_server_mut()
            .register_handler(Box::new(crate::server::rpc::GetUserInfoHandler));
        let other_device = harness_device_id() ^ 0x10;
        let auth = crate::wire2::control::ClientAuth {
            access_token: format!("tok:4242:{other_device}"),
            ..Default::default()
        };
        let got = drive_messages(
            &mut server,
            auth,
            vec![(uk_request(1, 1001, vec![7]), false)],
        )
        .await;
        let (state, body) = got
            .iter()
            .find_map(crate::wire2::auth::decode_session_state)
            .unwrap();
        assert_eq!(state, crate::wire2::control::session_state::PENDING_AUTH);
        assert_eq!(
            body.reason.unwrap().safe_message,
            crate::wire2::auth::DEVICE_KEY_MISMATCH
        );
        assert!(
            got.iter()
                .any(|m| matches!(m.fields, crate::wire2::Fields::Error { .. })),
            "business call refused"
        );
    }

    #[tokio::test]
    async fn handle_connection_upgrades_with_wire_authenticate() {
        let mut server = harness_server();
        server.set_session_authenticator(Arc::new(HarnessTokens));
        server
            .rpc_server_mut()
            .register_handler(Box::new(crate::server::rpc::GetUserInfoHandler));
        let authenticate =
            crate::wire2::auth::authenticate_request_message(1, &harness_token(4242), "", 5_000);
        let got = drive_messages(
            &mut server,
            Default::default(),
            vec![(authenticate, false), (uk_request(2, 1001, vec![9]), false)],
        )
        .await;
        assert_eq!(
            session_states(&got),
            vec![
                crate::wire2::control::session_state::PENDING_AUTH,
                crate::wire2::control::session_state::AUTHENTICATED
            ]
        );
        let responses: Vec<_> = got
            .iter()
            .filter(|m| matches!(m.fields, crate::wire2::Fields::Response { .. }))
            .collect();
        assert_eq!(
            responses[0].fields,
            crate::wire2::Fields::Response {
                request_id: 1,
                method_id: crate::wire2::auth::WIRE_AUTHENTICATE_METHOD_ID
            }
        );
        assert!(
            crate::wire2::uk::decode_response(responses[1])
                .unwrap()
                .success
        );
    }

    #[tokio::test]
    async fn handle_connection_treats_a_registered_device_association_as_authenticated() {
        let mut server = harness_server();
        server
            .rpc_server_mut()
            .register_handler(Box::new(crate::server::rpc::GetUserInfoHandler));
        server
            .online_registry()
            .register_device(crate::server::DeviceContext::new(
                harness_device_id(),
                MockConnection::with_id("auth-conn", vec![]),
            ));
        server
            .online_registry()
            .update_user_id(harness_device_id(), 77)
            .expect("device should exist");
        let got = drive_messages(
            &mut server,
            Default::default(),
            vec![(uk_request(1, 1001, vec![1]), false)],
        )
        .await;
        assert_eq!(
            session_states(&got),
            vec![crate::wire2::control::session_state::AUTHENTICATED]
        );
        assert!(got
            .iter()
            .any(|m| matches!(m.fields, crate::wire2::Fields::Response { .. })));
    }

    /// TEST-ONLY model-call style stream handler: one chunk per params byte.
    struct ChunkStream;

    impl crate::server::stream_rpc::StreamRpcHandler for ChunkStream {
        fn method_id(&self) -> i32 {
            0x0040_0003
        }
        fn open(
            &self,
            _c: &crate::rpc_context::RpcContext,
            params: &[u8],
        ) -> crate::error::ProtocolResult<crate::server::RpcItemStream> {
            let items: Vec<crate::error::ProtocolResult<Vec<u8>>> =
                params.iter().map(|b| Ok(vec![*b])).collect();
            Ok(Box::pin(futures::stream::iter(items)))
        }
    }

    #[tokio::test]
    async fn handle_connection_serves_server_streams_with_end_stream() {
        let mut server = harness_server();
        server.set_session_authenticator(Arc::new(HarnessTokens));
        server
            .rpc_server_mut()
            .register_stream_handler(Arc::new(ChunkStream));
        let auth = crate::wire2::control::ClientAuth {
            access_token: harness_token(4242),
            ..Default::default()
        };
        let got = drive_messages(
            &mut server,
            auth,
            vec![(uk_request(1, 0x0040_0003, vec![5, 6]), true)],
        )
        .await;
        let items: Vec<_> = got
            .iter()
            .filter(|m| matches!(m.fields, crate::wire2::Fields::Response { .. }))
            .collect();
        assert_eq!(items.len(), 3, "two items + END_STREAM");
        assert_eq!(
            items.iter().map(|m| m.end_stream).collect::<Vec<_>>(),
            vec![false, false, true]
        );
        let data: Vec<_> = items
            .iter()
            .map(|m| crate::wire2::uk::decode_response(m).unwrap().result)
            .collect();
        assert_eq!(
            data,
            vec![
                Some(api_response::Result::Data(vec![5])),
                Some(api_response::Result::Data(vec![6])),
                None
            ]
        );
    }
}
