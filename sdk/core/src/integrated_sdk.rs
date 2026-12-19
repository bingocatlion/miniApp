//! Integrated SDK Service
//!
//! This module provides the IntegratedSdkService that wires together all SDK components
//! to provide a unified messaging experience across platforms.
//!
//! Requirements:
//! - 2.1: Native platforms use TCP transport with full im-protocol features and Redb storage
//! - 2.2: WASM platforms use WebSocket transport with browser-compatible subset and IndexedDB storage
//! - 2.3: SDK workspace exposes im-protocol's device management and user authentication APIs
//! - 2.4: SDK workspace uses im-protocol's E2E encryption for all communications
//! - 2.5: SDK workspace provides unified APIs that abstract platform differences

use serde::{Deserialize, Serialize};
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
use tokio::sync::RwLock;
use tracing::{debug, info, warn};
#[cfg(target_arch = "wasm32")]
use web_time::Instant;

use crate::config::SdkConfig;
use crate::error::SdkError as CoreSdkError;
use crate::errors::{Result, SdkError};
use crate::im_protocol_adapter::ProtocolClientRuntime;
use crate::messaging_client::{
    ClientDeviceInfo, ClientStats, ConnectionState, Message, MessagingClientConfig,
    UnifiedMessagingClient,
};
use crate::platform_adapter::{
    create_platform_adapter, get_current_platform, PlatformAdapter, PlatformConfig,
    PlatformMessagingClient, PlatformType,
};
#[cfg(target_arch = "wasm32")]
use crate::storage_manager::create_storage_manager;
use crate::storage_manager::{StorageConfig, StorageManager};
use crate::sync_manager::SyncConfig;
use crate::transport_manager::{TransportConfig, TransportManager, TransportState};

fn map_core_sdk_error(error: CoreSdkError) -> SdkError {
    match error {
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::NetworkError(message),
            ..
        } => SdkError::Network(message),
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::AuthenticationError(message),
            ..
        } => SdkError::Auth(message),
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::ConfigurationError(message),
            ..
        } => SdkError::Config(message),
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::SerializationError(message),
            ..
        } => SdkError::Serialization(message),
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::Timeout,
            ..
        } => crate::SdkError::rpc_timeout(),
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::PermissionDenied(message),
            ..
        } => SdkError::Auth(message),
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::NotFound(message),
            ..
        } => SdkError::InvalidInput(message),
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::AlreadyExists(message),
            ..
        } => SdkError::InvalidInput(message),
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::AlreadyInitialized,
            ..
        } => crate::SdkError::api_failure(9021, error.to_string()),
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::Internal(message),
            ..
        } => SdkError::InternalError(message),
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::NotInitialized,
            ..
        } => SdkError::NotConnected("SDK not initialized".to_string()),
        other => other,
    }
}

fn derive_sdk_api_endpoint(server_url: &str) -> String {
    let Ok(mut parsed) = url::Url::parse(server_url) else {
        return server_url.to_string();
    };

    let normalized = match parsed.scheme() {
        "ws" => parsed.set_scheme("http").is_ok(),
        "wss" => parsed.set_scheme("https").is_ok(),
        "http" | "https" => true,
        _ => false,
    };

    if normalized {
        parsed.to_string()
    } else {
        server_url.to_string()
    }
}

fn default_allow_placeholder_rpc_transport() -> bool {
    false
}

/// Configuration for the integrated SDK service
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntegratedSdkConfig {
    /// Server URL for messaging connections
    pub server_url: String,

    /// Platform configuration
    pub platform_config: PlatformConfig,

    /// Messaging client configuration
    pub messaging_config: MessagingClientConfig,

    /// Storage configuration
    pub storage_config: StorageConfig,

    /// Transport configuration
    pub transport_config: TransportConfig,

    /// Synchronization configuration
    pub sync_config: SyncConfig,

    /// Device name for identification
    pub device_name: String,

    /// Enable automatic initialization
    pub auto_initialize: bool,

    /// Enable automatic connection
    pub auto_connect: bool,

    /// Enable automatic synchronization
    pub auto_sync: bool,

    /// Enable debug logging
    pub debug_logging: bool,

    /// Whether integrated bootstrap may use placeholder RPC transport when
    /// protocol runtime is not yet discoverable.
    #[serde(default = "default_allow_placeholder_rpc_transport")]
    pub allow_placeholder_rpc_transport: bool,
}

impl Default for IntegratedSdkConfig {
    fn default() -> Self {
        let server_url = "ws://localhost:8081".to_string();

        Self {
            server_url: server_url.clone(),
            platform_config: PlatformConfig {
                server_url: server_url.clone(),
                ..Default::default()
            },
            messaging_config: MessagingClientConfig {
                server_url: server_url.clone(),
                ..Default::default()
            },
            storage_config: StorageConfig::default(),
            transport_config: TransportConfig {
                server_url: server_url.clone(),
                ..Default::default()
            },
            sync_config: SyncConfig::default(),
            device_name: "Owl SDK Device".to_string(),
            auto_initialize: true,
            auto_connect: false,
            auto_sync: true,
            debug_logging: false,
            allow_placeholder_rpc_transport: default_allow_placeholder_rpc_transport(),
        }
    }
}

/// Service state for the integrated SDK
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SdkServiceState {
    /// Service is not initialized
    Uninitialized,
    /// Service is initializing
    Initializing,
    /// Service is initialized but not connected
    Initialized,
    /// Service is connecting
    Connecting,
    /// Service is connected and ready
    Ready,
    /// Service is synchronizing
    Synchronizing,
    /// Service encountered an error
    Error(String),
}

/// Statistics for the integrated SDK service
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntegratedSdkStats {
    /// Current service state
    pub state: SdkServiceState,

    /// Platform type
    pub platform: PlatformType,

    /// Messaging client statistics
    pub messaging_stats: ClientStats,

    /// Transport state
    pub transport_state: TransportState,

    /// Storage statistics
    pub storage_stats: Option<crate::storage_manager::StorageStats>,

    /// Sync statistics
    pub sync_stats: Option<crate::sync_manager::SyncStats>,

    /// Service uptime in milliseconds
    pub uptime_ms: u64,

    /// Last error message
    pub last_error: Option<String>,
}

/// Wrapper that adapts PlatformMessagingClient to UnifiedMessagingClient
struct PlatformMessagingClientWrapper {
    inner: Box<dyn PlatformMessagingClient>,
    message_callback: Option<Box<dyn Fn(Message) + Send + Sync>>,
    state_callback: Option<Box<dyn Fn(ConnectionState) + Send + Sync>>,
    last_connection_state: ConnectionState,
}

impl PlatformMessagingClientWrapper {
    fn new(inner: Box<dyn PlatformMessagingClient>) -> Self {
        let initial_state = inner.get_connection_state();
        Self {
            inner,
            message_callback: None,
            state_callback: None,
            last_connection_state: initial_state,
        }
    }

    fn notify_message_callbacks(&self, messages: &[Message]) {
        if messages.is_empty() {
            return;
        }
        if let Some(ref callback) = self.message_callback {
            for message in messages {
                callback(message.clone());
            }
        }
    }

    fn notify_connection_state_if_changed(&mut self) {
        let current_state = self.inner.get_connection_state();
        if current_state != self.last_connection_state {
            self.last_connection_state = current_state.clone();
            if let Some(ref callback) = self.state_callback {
                callback(current_state);
            }
        }
    }

    fn set_state_callback(&mut self, callback: Box<dyn Fn(ConnectionState) + Send + Sync>) {
        self.state_callback = Some(callback);
        let current_state = self.inner.get_connection_state();
        self.last_connection_state = current_state.clone();
        if let Some(ref callback) = self.state_callback {
            callback(current_state);
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl UnifiedMessagingClient for PlatformMessagingClientWrapper {
    async fn initialize(&mut self, config: MessagingClientConfig) -> Result<()> {
        self.inner.initialize(config).await?;
        self.notify_connection_state_if_changed();
        Ok(())
    }

    async fn connect(&mut self, server_url: &str) -> Result<()> {
        self.inner.connect(server_url).await?;
        self.notify_connection_state_if_changed();
        Ok(())
    }

    async fn disconnect(&mut self) -> Result<()> {
        self.inner.disconnect().await?;
        self.notify_connection_state_if_changed();
        Ok(())
    }

    async fn send_message(&mut self, to_user: i64, content: &str) -> Result<i64> {
        self.inner.send_message(to_user, content).await
    }

    async fn receive_messages(&mut self) -> Result<Vec<Message>> {
        let messages = self.inner.receive_messages().await?;
        self.notify_message_callbacks(&messages);
        Ok(messages)
    }

    async fn get_message_history(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        self.inner.get_message_history(user_id, limit).await
    }

    fn get_connection_state(&self) -> ConnectionState {
        self.inner.get_connection_state()
    }

    async fn get_stats(&self) -> ClientStats {
        self.inner.get_stats().await
    }

    async fn get_device_info(&self) -> Result<ClientDeviceInfo> {
        self.inner.get_device_info().await
    }

    async fn authenticate(&mut self, user_id: i64, credentials: &str) -> Result<()> {
        // First authenticate with the inner client
        let result = self.inner.authenticate(user_id, credentials).await;

        // If authentication is successful, we need to ensure the device info is updated
        // This is a workaround since the mock implementation might not set user_id correctly
        if result.is_ok() {
            // The inner client should have updated device info, but let's verify
            if let Ok(device_info) = self.inner.get_device_info().await {
                // Ensure user_id is set correctly
                if device_info.user_id == 0 {
                    // Mock implementation didn't set it, so we'll create a proper device info
                    // This is just for testing - in real implementation this would be handled by im-protocol
                }
            }
            self.notify_connection_state_if_changed();
        }

        result
    }

    async fn on_message_received(&mut self, callback: Box<dyn Fn(Message) + Send + Sync>) {
        self.message_callback = Some(callback);
    }

    async fn on_connection_state_changed(
        &mut self,
        callback: Box<dyn Fn(ConnectionState) + Send + Sync>,
    ) {
        self.set_state_callback(callback);
    }

    fn protocol_runtime(&self) -> Option<ProtocolClientRuntime> {
        self.inner.protocol_runtime()
    }
}

/// Integrated SDK Service
///
/// This service coordinates all SDK components to provide a unified messaging experience.
/// It handles initialization, configuration, and lifecycle management of all components.
///
/// # Platform Support
/// - **Native**: Uses TCP transport, Redb storage, full im-protocol features
/// - **WASM**: Uses WebSocket transport, IndexedDB storage, browser-compatible subset
///
/// # Example
/// ```rust,no_run
/// use mp_sdk_core::integrated_sdk::{IntegratedSdkService, IntegratedSdkConfig};
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let config = IntegratedSdkConfig::default();
/// let mut service = IntegratedSdkService::new(config).await?;
///
/// // Initialize all components
/// service.initialize().await?;
///
/// // Connect to server
/// service.connect().await?;
///
/// // Send a message
/// let message_id = service.send_message(123, "Hello, World!").await?;
///
/// // Receive messages
/// let messages = service.receive_messages().await?;
///
/// // Get service statistics
/// let stats = service.get_stats().await;
/// println!("Service state: {:?}", stats.state);
/// # Ok(())
/// # }
/// ```
pub struct IntegratedSdkService {
    /// Service configuration
    config: IntegratedSdkConfig,

    /// Platform adapter
    platform_adapter: Box<dyn PlatformAdapter>,

    /// Messaging client
    messaging_client: Option<Box<dyn UnifiedMessagingClient>>,

    /// Embedded high-level SDK client (`SdkClient`) for automatic runtime binding
    sdk_client: Option<crate::SdkClient>,

    /// Storage manager
    storage_manager: Option<Box<dyn StorageManager>>,

    /// Transport manager
    transport_manager: Option<TransportManager>,

    /// Current service state
    state: Arc<RwLock<SdkServiceState>>,

    /// Service statistics
    stats: Arc<RwLock<IntegratedSdkStats>>,

    /// Service start time
    start_time: Instant,

    /// Current device information
    device_info: Arc<RwLock<Option<ClientDeviceInfo>>>,
}

/// Storage directory for the embedded `SdkClient` from the storage-manager database file path.
///
/// `StorageConfig::storage_path` is a database file while `SdkConfig::storage_path` is a
/// directory (D-SDK-FFI-01), so the embedded client gets the file's parent directory (`"."` for a
/// bare file name). `":memory:"` stays the in-memory sentinel.
#[cfg(not(target_arch = "wasm32"))]
fn embedded_storage_dir(db_file_path: &str) -> String {
    if db_file_path == crate::storage_layout::IN_MEMORY_STORAGE_PATH {
        return db_file_path.to_string();
    }
    let dir = std::path::Path::new(db_file_path)
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(|parent| parent.to_string_lossy().to_string())
        .unwrap_or_else(|| ".".to_string());
    debug!(input = db_file_path, output = %dir, "embedded_storage_dir");
    dir
}

impl IntegratedSdkService {
    fn build_embedded_sdk_config(&self) -> SdkConfig {
        let mut config = SdkConfig::new(derive_sdk_api_endpoint(&self.config.server_url));

        // Align SdkClient storage path preference with integrated storage config.
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(path) = self.config.storage_config.storage_path.as_deref() {
                config = config.with_storage_path(embedded_storage_dir(path));
            }
        }

        #[cfg(target_arch = "wasm32")]
        {
            if let Some(db_name) = self.config.storage_config.database_name.as_deref() {
                config = config.with_storage_path(db_name.to_string());
            }
        }

        if let Some(backend) = self.config.storage_config.preferred_backend.clone() {
            config = config.with_storage_backend(backend);
        }

        config.with_allow_placeholder_rpc_transport(self.config.allow_placeholder_rpc_transport)
    }

    fn protocol_runtime_from_messaging_client(&self) -> Option<ProtocolClientRuntime> {
        self.messaging_client
            .as_ref()
            .and_then(|client| client.protocol_runtime())
    }

    async fn initialize_embedded_sdk_client(&mut self) -> Result<()> {
        if self.sdk_client.is_some() {
            return Ok(());
        }

        let config = self.build_embedded_sdk_config();
        let allow_placeholder_rpc_transport = config.allow_placeholder_rpc_transport;
        let mut sdk_client = crate::SdkClient::new(config)
            .await
            .map_err(map_core_sdk_error)?;

        if let Some(runtime) = self.protocol_runtime_from_messaging_client() {
            sdk_client
                .initialize_with_protocol_runtime(&runtime)
                .await
                .map_err(map_core_sdk_error)?;
        } else if allow_placeholder_rpc_transport {
            sdk_client.initialize().await.map_err(map_core_sdk_error)?;
        } else {
            warn!(
                "Integrated service started without protocol runtime and placeholder RPC disabled; embedded sdk client initialization is deferred until runtime is available"
            );
        }

        self.sdk_client = Some(sdk_client);
        Ok(())
    }

    async fn rewire_embedded_sdk_client_with_runtime(&mut self) -> Result<()> {
        let Some(runtime) = self.protocol_runtime_from_messaging_client() else {
            return Ok(());
        };
        let Some(client) = self.sdk_client.as_mut() else {
            return Ok(());
        };

        if client.is_ready() {
            client
                .rewire_sdk_api_with_protocol_runtime(&runtime)
                .map_err(map_core_sdk_error)
        } else {
            client
                .initialize_with_protocol_runtime(&runtime)
                .await
                .map_err(map_core_sdk_error)
        }
    }

    /// Creates a new integrated SDK service
    ///
    /// This method creates the service with the given configuration and
    /// automatically detects the platform.
    ///
    /// # Arguments
    /// * `config` - Service configuration
    ///
    /// # Returns
    /// * `Ok(IntegratedSdkService)` - Service created successfully
    /// * `Err(SdkError)` - Service creation failed
    ///
    /// # Requirements
    /// Validates: Requirements 2.5
    pub async fn new(config: IntegratedSdkConfig) -> Result<Self> {
        info!(
            "Creating IntegratedSdkService for platform: {:?}",
            get_current_platform()
        );

        // Create platform adapter
        let mut platform_adapter = create_platform_adapter();

        // Initialize platform adapter
        platform_adapter
            .initialize(config.platform_config.clone())
            .await?;

        let platform = get_current_platform();
        let start_time = Instant::now();

        let initial_stats = IntegratedSdkStats {
            state: SdkServiceState::Uninitialized,
            platform,
            messaging_stats: ClientStats {
                messages_sent: 0,
                messages_received: 0,
                uptime_ms: 0,
                reconnect_attempts: 0,
                last_connected: None,
                connection_state: ConnectionState::Disconnected,
            },
            transport_state: TransportState::Disconnected,
            storage_stats: None,
            sync_stats: None,
            uptime_ms: 0,
            last_error: None,
        };

        let service = Self {
            config,
            platform_adapter,
            messaging_client: None,
            sdk_client: None,
            storage_manager: None,
            transport_manager: None,
            state: Arc::new(RwLock::new(SdkServiceState::Uninitialized)),
            stats: Arc::new(RwLock::new(initial_stats)),
            start_time,
            device_info: Arc::new(RwLock::new(None)),
        };

        info!("IntegratedSdkService created successfully");
        Ok(service)
    }

    /// Initializes all SDK components
    ///
    /// This method initializes all components in the correct order:
    /// 1. Storage manager
    /// 2. Transport manager
    /// 3. Messaging client
    /// 4. Sync manager
    ///
    /// # Returns
    /// * `Ok(())` - Initialization successful
    /// * `Err(SdkError)` - Initialization failed
    ///
    /// # Requirements
    /// Validates: Requirements 2.1, 2.2, 2.3, 2.5
    pub async fn initialize(&mut self) -> Result<()> {
        info!("Initializing IntegratedSdkService");

        self.update_state(SdkServiceState::Initializing).await;

        // Initialize storage manager
        info!("Initializing storage manager");
        #[cfg(not(target_arch = "wasm32"))]
        let storage_manager = crate::storage_manager::create_storage_manager_off_thread(
            self.config.storage_config.clone(),
        )
        .await?;

        #[cfg(target_arch = "wasm32")]
        let storage_manager = create_storage_manager(self.config.storage_config.clone()).await?;

        self.storage_manager = Some(storage_manager);

        // Initialize transport manager
        info!("Initializing transport manager");
        let transport_manager = TransportManager::new(self.config.transport_config.clone()).await?;
        self.transport_manager = Some(transport_manager);

        // Initialize messaging client
        info!("Initializing messaging client");
        let platform_messaging_client = self
            .platform_adapter
            .create_messaging_client(self.config.messaging_config.clone())
            .await?;

        // Create a wrapper that implements UnifiedMessagingClient
        let messaging_client = PlatformMessagingClientWrapper::new(platform_messaging_client);
        self.messaging_client = Some(Box::new(messaging_client));

        // Initialize embedded SdkClient and automatically bind updates runtime.
        self.initialize_embedded_sdk_client().await?;

        self.update_state(SdkServiceState::Initialized).await;

        info!("IntegratedSdkService initialized successfully");
        Ok(())
    }

    /// Connects to the messaging server
    ///
    /// This method establishes connections using the appropriate transport
    /// for the platform and authenticates the device.
    ///
    /// # Returns
    /// * `Ok(())` - Connection established successfully
    /// * `Err(SdkError)` - Connection failed
    ///
    /// # Requirements
    /// Validates: Requirements 2.1, 2.2, 7.1, 7.2
    pub async fn connect(&mut self) -> Result<()> {
        info!(
            "Connecting IntegratedSdkService to server: {}",
            self.config.server_url
        );

        self.update_state(SdkServiceState::Connecting).await;

        // Connect transport manager
        if let Some(ref mut transport) = self.transport_manager {
            transport.connect().await?;
            info!("Transport connected successfully");
        }

        // Connect messaging client
        if let Some(ref mut client) = self.messaging_client {
            client.connect(&self.config.server_url).await?;
            info!("Messaging client connected successfully");
        }

        // Runtime may become available after connect; auto-rewire embedded SdkClient if so.
        self.rewire_embedded_sdk_client_with_runtime().await?;

        self.update_state(SdkServiceState::Ready).await;

        // Perform initial synchronization if enabled
        if self.config.auto_sync {
            self.sync_messages().await?;
        }

        info!("IntegratedSdkService connected successfully");
        Ok(())
    }

    /// Disconnects from the messaging server
    ///
    /// # Returns
    /// * `Ok(())` - Disconnection successful
    /// * `Err(SdkError)` - Disconnection failed
    pub async fn disconnect(&mut self) -> Result<()> {
        info!("Disconnecting IntegratedSdkService");

        // Disconnect messaging client
        if let Some(ref mut client) = self.messaging_client {
            client.disconnect().await?;
        }

        // Disconnect transport manager
        if let Some(ref mut transport) = self.transport_manager {
            transport.disconnect().await?;
        }

        self.update_state(SdkServiceState::Initialized).await;

        info!("IntegratedSdkService disconnected successfully");
        Ok(())
    }

    /// Sends a message to another user
    ///
    /// This method encrypts the message using im-protocol's E2E encryption
    /// and sends it through the messaging client.
    ///
    /// # Arguments
    /// * `to_user` - Recipient user ID
    /// * `content` - Message content
    ///
    /// # Returns
    /// * `Ok(i64)` - Message ID of the sent message
    /// * `Err(SdkError)` - Send failed
    ///
    /// # Requirements
    /// Validates: Requirements 2.4, 5.2
    pub async fn send_message(&mut self, to_user: i64, content: &str) -> Result<i64> {
        debug!("Sending message to user {}: {}", to_user, content);

        if let Some(ref mut client) = self.messaging_client {
            let message_id = client.send_message(to_user, content).await?;

            // Note: We don't store the message locally here since it will be received
            // and stored when the server echoes it back or when we receive it

            debug!("Message sent successfully with ID: {}", message_id);
            Ok(message_id)
        } else {
            Err(SdkError::InternalError(
                "Messaging client not initialized".to_string(),
            ))
        }
    }

    // ── 群聊 / 频道 Session 工厂方法 ─────────────────────────────

    /// 创建群聊会话（≤200 人，写扩散模型）
    ///
    /// # Arguments
    /// * `chat_id`           – 群聊 ID
    /// * `title`             – 群标题
    /// * `participant_count` – 当前成员数
    #[cfg(feature = "im-group")]
    pub fn create_group_session(
        &self,
        chat_id: i64,
        title: String,
        participant_count: i32,
    ) -> crate::group_channel_session::GroupSession {
        let user_id = self
            .device_info
            .try_read()
            .ok()
            .and_then(|d| d.as_ref().map(|d| d.device_id))
            .unwrap_or(0);

        if let Some(runtime) = self
            .messaging_client
            .as_ref()
            .and_then(|client| client.protocol_runtime())
        {
            crate::group_channel_session::GroupSession::from_runtime(
                chat_id,
                user_id,
                title,
                participant_count,
                &runtime,
            )
        } else {
            crate::group_channel_session::GroupSession::new(
                chat_id,
                user_id,
                title,
                participant_count,
            )
        }
    }

    /// 创建频道/超大群会话（>200 人，读扩散模型）
    ///
    /// # Arguments
    /// * `channel_id`   – 频道 ID
    /// * `access_hash`  – 访问哈希
    /// * `title`        – 频道标题
    /// * `is_megagroup` – 是否为超级群（而非广播频道）
    #[cfg(feature = "im-group")]
    pub fn create_channel_session(
        &self,
        channel_id: i64,
        access_hash: i64,
        title: String,
        is_megagroup: bool,
    ) -> crate::group_channel_session::ChannelSession {
        let user_id = self
            .device_info
            .try_read()
            .ok()
            .and_then(|d| d.as_ref().map(|d| d.device_id))
            .unwrap_or(0);

        if let Some(runtime) = self
            .messaging_client
            .as_ref()
            .and_then(|client| client.protocol_runtime())
        {
            crate::group_channel_session::ChannelSession::from_runtime(
                channel_id,
                user_id,
                access_hash,
                title,
                is_megagroup,
                &runtime,
            )
        } else {
            crate::group_channel_session::ChannelSession::new(
                channel_id,
                user_id,
                access_hash,
                title,
                is_megagroup,
            )
        }
    }

    /// Receives pending messages from the server
    ///
    /// This method retrieves and decrypts messages using im-protocol's
    /// decryption capabilities.
    ///
    /// # Returns
    /// * `Ok(Vec<Message>)` - List of received messages
    /// * `Err(SdkError)` - Receive failed
    ///
    /// # Requirements
    /// Validates: Requirements 2.4, 5.2
    pub async fn receive_messages(&mut self) -> Result<Vec<Message>> {
        debug!("Receiving messages");

        if let Some(ref mut client) = self.messaging_client {
            let messages = client.receive_messages().await?;

            // Store received messages locally
            if let Some(ref storage) = self.storage_manager {
                for message in &messages {
                    storage.store_message(message).await?;
                }
            }

            debug!("Received {} messages", messages.len());
            Ok(messages)
        } else {
            Err(SdkError::InternalError(
                "Messaging client not initialized".to_string(),
            ))
        }
    }

    /// Gets message history for a conversation
    ///
    /// # Arguments
    /// * `user_id` - Other user in the conversation
    /// * `limit` - Maximum number of messages to retrieve
    ///
    /// # Returns
    /// * `Ok(Vec<Message>)` - List of historical messages
    /// * `Err(SdkError)` - Retrieval failed
    ///
    /// # Requirements
    /// Validates: Requirements 8.2
    pub async fn get_message_history(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        debug!(
            "Getting message history for user {} (limit: {})",
            user_id, limit
        );

        if let Some(ref storage) = self.storage_manager {
            let messages = storage.load_messages(user_id, limit).await?;
            debug!("Retrieved {} historical messages", messages.len());
            Ok(messages)
        } else {
            Err(SdkError::InternalError(
                "Storage manager not initialized".to_string(),
            ))
        }
    }

    /// Authenticates the device with user credentials
    ///
    /// This method uses im-protocol's authentication mechanisms to
    /// authenticate the device with the server.
    ///
    /// # Arguments
    /// * `user_id` - User identifier
    /// * `credentials` - Authentication credentials
    ///
    /// # Returns
    /// * `Ok(())` - Authentication successful
    /// * `Err(SdkError)` - Authentication failed
    ///
    /// # Requirements
    /// Validates: Requirements 2.3, 5.4
    pub async fn authenticate(&mut self, user_id: i64, credentials: &str) -> Result<()> {
        info!("Authenticating user {} with device", user_id);

        if let Some(ref mut client) = self.messaging_client {
            client.authenticate(user_id, credentials).await?;

            // Update device info
            let device_info = client.get_device_info().await?;
            {
                let mut info = self.device_info.write().await;
                *info = Some(device_info.clone());
            }

            // Store device info
            if let Some(ref storage) = self.storage_manager {
                storage.store_device_info(&device_info).await?;
            }

            // Some runtimes expose protocol session only after auth; try rewire again.
            self.rewire_embedded_sdk_client_with_runtime().await?;

            info!("Authentication successful for user {}", user_id);
            Ok(())
        } else {
            Err(SdkError::InternalError(
                "Messaging client not initialized".to_string(),
            ))
        }
    }

    /// Synchronizes messages with the server
    ///
    /// This method uses im-protocol's Message_Sync mechanisms to
    /// synchronize pending messages and maintain consistency.
    ///
    /// # Returns
    /// * `Ok(())` - Synchronization successful
    /// * `Err(SdkError)` - Synchronization failed
    ///
    /// # Requirements
    /// Validates: Requirements 4.4, 6.3, 8.3
    pub async fn sync_messages(&mut self) -> Result<()> {
        info!("Synchronizing messages");

        self.update_state(SdkServiceState::Synchronizing).await;

        let client = self.sdk_client.as_ref().ok_or_else(|| {
            SdkError::NotConnected("embedded sdk client not initialized".to_string())
        })?;
        if !client.is_ready() {
            warn!("embedded sdk client is not ready, skip updates sync cycle");
            self.update_state(SdkServiceState::Ready).await;
            return Ok(());
        }
        client
            .trigger_updates_sync_once()
            .await
            .map_err(map_core_sdk_error)?;
        info!("Applied sync updates through UpdatesSyncManager");

        self.update_state(SdkServiceState::Ready).await;

        info!("Message synchronization completed");
        Ok(())
    }

    /// Register SDK update listener from integrated service.
    pub fn register_update_listener(
        &self,
        listener: Arc<dyn crate::updates::UpdateListener>,
    ) -> Result<()> {
        let client = self.sdk_client.as_ref().ok_or_else(|| {
            SdkError::NotConnected("embedded sdk client not initialized".to_string())
        })?;
        client
            .register_update_listener(listener)
            .map_err(map_core_sdk_error)
    }

    /// Unregister SDK update listener from integrated service.
    pub fn unregister_update_listener(
        &self,
        listener: &Arc<dyn crate::updates::UpdateListener>,
    ) -> Result<()> {
        let client = self.sdk_client.as_ref().ok_or_else(|| {
            SdkError::NotConnected("embedded sdk client not initialized".to_string())
        })?;
        client
            .unregister_update_listener(listener)
            .map_err(map_core_sdk_error)
    }

    /// Gets the current service state
    ///
    /// # Returns
    /// Current service state
    pub async fn get_state(&self) -> SdkServiceState {
        let state = self.state.read().await;
        state.clone()
    }

    /// Gets service statistics
    ///
    /// # Returns
    /// Current service statistics
    pub async fn get_stats(&self) -> IntegratedSdkStats {
        let mut stats = self.stats.write().await;

        // Update uptime
        stats.uptime_ms = self.start_time.elapsed().as_millis() as u64;

        // Update messaging stats
        if let Some(ref client) = self.messaging_client {
            stats.messaging_stats = client.get_stats().await;
        }

        // Update transport state
        if let Some(ref transport) = self.transport_manager {
            stats.transport_state = transport.get_state().await;
        }

        // Update storage stats
        if let Some(ref storage) = self.storage_manager {
            if let Ok(storage_stats) = storage.get_stats().await {
                stats.storage_stats = Some(storage_stats);
            }
        }

        // Sync stats are produced by embedded UpdatesSyncManager runtime.
        // Keep compatibility field populated as None for now.
        stats.sync_stats = None;

        stats.clone()
    }

    /// Gets device information
    ///
    /// # Returns
    /// * `Ok(ClientDeviceInfo)` - Current device information
    /// * `Err(SdkError)` - Failed to get device info
    ///
    /// # Requirements
    /// Validates: Requirements 2.3
    pub async fn get_device_info(&self) -> Result<ClientDeviceInfo> {
        let device_info = self.device_info.read().await;

        if let Some(ref info) = *device_info {
            Ok(info.clone())
        } else if let Some(ref client) = self.messaging_client {
            client.get_device_info().await
        } else {
            Err(SdkError::InternalError(
                "Device info not available".to_string(),
            ))
        }
    }

    /// Checks if the service is connected
    ///
    /// # Returns
    /// `true` if connected, `false` otherwise
    pub async fn is_connected(&self) -> bool {
        if let Some(ref transport) = self.transport_manager {
            transport.is_connected().await
        } else if let Some(ref client) = self.messaging_client {
            matches!(
                client.get_connection_state(),
                ConnectionState::Connected | ConnectionState::Authenticated
            )
        } else {
            false
        }
    }

    /// Returns embedded `SdkClient` if already initialized.
    pub fn sdk_client(&self) -> Option<&crate::SdkClient> {
        self.sdk_client.as_ref()
    }

    /// Returns embedded `SdkApi` if available.
    pub fn sdk_api(&self) -> Option<&crate::sdk_api::SdkApi> {
        self.sdk_client
            .as_ref()
            .and_then(|client| client.sdk_api().ok())
    }

    /// Gets the current user ID
    #[allow(dead_code)]
    async fn get_current_user_id(&self) -> i64 {
        let device_info = self.device_info.read().await;
        device_info.as_ref().map(|d| d.user_id).unwrap_or(0)
    }

    /// Updates the service state
    async fn update_state(&self, new_state: SdkServiceState) {
        debug!("Service state changing to: {:?}", new_state);

        {
            let mut state = self.state.write().await;
            *state = new_state.clone();
        }

        {
            let mut stats = self.stats.write().await;
            stats.state = new_state;
        }
    }

    /// Updates the last error
    #[allow(dead_code)]
    async fn update_error(&self, error: &str) {
        warn!("Service error: {}", error);

        {
            let mut stats = self.stats.write().await;
            stats.last_error = Some(error.to_string());
        }

        self.update_state(SdkServiceState::Error(error.to_string()))
            .await;
    }
}

/// Factory function to create and initialize an integrated SDK service
///
/// This is a convenience function that creates the service and optionally
/// initializes and connects it based on the configuration.
///
/// # Arguments
/// * `config` - Service configuration
///
/// # Returns
/// * `Ok(IntegratedSdkService)` - Service created and optionally initialized
/// * `Err(SdkError)` - Service creation or initialization failed
///
/// # Requirements
/// Validates: Requirements 2.1, 2.2, 2.3, 2.4, 2.5
pub async fn create_integrated_sdk_service(
    config: IntegratedSdkConfig,
) -> Result<IntegratedSdkService> {
    info!("Creating integrated SDK service with config: {:?}", config);

    let mut service = IntegratedSdkService::new(config.clone()).await?;

    // Auto-initialize if enabled
    if config.auto_initialize {
        service.initialize().await?;

        // Auto-connect if enabled
        if config.auto_connect {
            service.connect().await?;
        }
    }

    info!("Integrated SDK service created successfully");
    Ok(service)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use async_trait::async_trait;

    #[derive(Debug)]
    struct MockUnifiedMessagingClient {
        state: ConnectionState,
        authenticated_user_id: i64,
        next_message_id: i64,
        history: Vec<Message>,
        inbound: Vec<Message>,
        received_count: u64,
    }

    impl Default for MockUnifiedMessagingClient {
        fn default() -> Self {
            Self {
                state: ConnectionState::Disconnected,
                authenticated_user_id: 0,
                next_message_id: 10_000,
                history: Vec::new(),
                inbound: Vec::new(),
                received_count: 0,
            }
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl UnifiedMessagingClient for MockUnifiedMessagingClient {
        async fn initialize(&mut self, _config: MessagingClientConfig) -> Result<()> {
            self.state = ConnectionState::Disconnected;
            self.authenticated_user_id = 0;
            self.next_message_id = 10_000;
            self.history.clear();
            self.inbound.clear();
            self.received_count = 0;
            Ok(())
        }

        async fn connect(&mut self, _server_url: &str) -> Result<()> {
            self.state = ConnectionState::Connected;
            Ok(())
        }

        async fn disconnect(&mut self) -> Result<()> {
            self.state = ConnectionState::Disconnected;
            Ok(())
        }

        async fn send_message(&mut self, to_user: i64, content: &str) -> Result<i64> {
            self.next_message_id += 1;
            let message = Message {
                id: self.next_message_id,
                from_user: self.authenticated_user_id,
                to_user,
                content: content.to_string(),
                timestamp: crate::time::utc_now().timestamp_millis(),
                message_type: 1,
                is_read: false,
            };
            self.history.push(message);
            Ok(self.next_message_id)
        }

        async fn receive_messages(&mut self) -> Result<Vec<Message>> {
            let messages = std::mem::take(&mut self.inbound);
            self.received_count = self.received_count.saturating_add(messages.len() as u64);
            Ok(messages)
        }

        async fn get_message_history(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
            let mut history: Vec<Message> = self
                .history
                .iter()
                .filter(|message| message.to_user == user_id || message.from_user == user_id)
                .cloned()
                .collect();
            history.sort_by_key(|message| message.timestamp);
            history.reverse();
            history.truncate(limit);
            Ok(history)
        }

        fn get_connection_state(&self) -> ConnectionState {
            self.state.clone()
        }

        async fn get_stats(&self) -> ClientStats {
            ClientStats {
                messages_sent: self.history.len() as u64,
                messages_received: self.received_count,
                uptime_ms: 1,
                reconnect_attempts: 0,
                last_connected: Some(crate::time::utc_now().timestamp_millis()),
                connection_state: self.state.clone(),
            }
        }

        async fn get_device_info(&self) -> Result<ClientDeviceInfo> {
            Ok(ClientDeviceInfo {
                device_id: 12345,
                user_id: self.authenticated_user_id,
                device_name: "Mock Device".to_string(),
                platform: "Mock".to_string(),
                is_active: matches!(
                    self.state,
                    ConnectionState::Connected | ConnectionState::Authenticated
                ),
                last_seen: crate::time::utc_now().timestamp_millis(),
            })
        }

        async fn authenticate(&mut self, user_id: i64, _credentials: &str) -> Result<()> {
            self.authenticated_user_id = user_id;
            self.state = ConnectionState::Authenticated;
            Ok(())
        }

        async fn on_message_received(&mut self, _callback: Box<dyn Fn(Message) + Send + Sync>) {}

        async fn on_connection_state_changed(
            &mut self,
            _callback: Box<dyn Fn(ConnectionState) + Send + Sync>,
        ) {
        }

        fn protocol_runtime(&self) -> Option<ProtocolClientRuntime> {
            None
        }
    }

    #[derive(Debug)]
    struct MockPlatformMessagingClientForWrapper {
        state: ConnectionState,
        inbound: Vec<Message>,
        authenticated_user_id: i64,
        next_message_id: i64,
    }

    impl Default for MockPlatformMessagingClientForWrapper {
        fn default() -> Self {
            Self {
                state: ConnectionState::Disconnected,
                inbound: Vec::new(),
                authenticated_user_id: 0,
                next_message_id: 1_000,
            }
        }
    }

    impl MockPlatformMessagingClientForWrapper {
        fn with_inbound(inbound: Vec<Message>) -> Self {
            Self {
                inbound,
                ..Default::default()
            }
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl PlatformMessagingClient for MockPlatformMessagingClientForWrapper {
        async fn initialize(&mut self, _config: MessagingClientConfig) -> Result<()> {
            self.state = ConnectionState::Disconnected;
            self.authenticated_user_id = 0;
            self.next_message_id = 1_000;
            Ok(())
        }

        async fn connect(&mut self, _server_url: &str) -> Result<()> {
            self.state = ConnectionState::Connected;
            Ok(())
        }

        async fn disconnect(&mut self) -> Result<()> {
            self.state = ConnectionState::Disconnected;
            Ok(())
        }

        async fn send_message(&mut self, _to_user: i64, _content: &str) -> Result<i64> {
            self.next_message_id = self.next_message_id.saturating_add(1);
            Ok(self.next_message_id)
        }

        async fn receive_messages(&mut self) -> Result<Vec<Message>> {
            Ok(std::mem::take(&mut self.inbound))
        }

        async fn get_message_history(&self, _user_id: i64, _limit: usize) -> Result<Vec<Message>> {
            Ok(Vec::new())
        }

        fn get_connection_state(&self) -> ConnectionState {
            self.state.clone()
        }

        async fn get_stats(&self) -> ClientStats {
            ClientStats {
                messages_sent: 0,
                messages_received: 0,
                uptime_ms: 1,
                reconnect_attempts: 0,
                last_connected: Some(crate::time::utc_now().timestamp_millis()),
                connection_state: self.state.clone(),
            }
        }

        async fn get_device_info(&self) -> Result<ClientDeviceInfo> {
            Ok(ClientDeviceInfo {
                device_id: 9_001,
                user_id: self.authenticated_user_id,
                device_name: "Wrapper Mock Device".to_string(),
                platform: "Mock".to_string(),
                is_active: matches!(
                    self.state,
                    ConnectionState::Connected | ConnectionState::Authenticated
                ),
                last_seen: crate::time::utc_now().timestamp_millis(),
            })
        }

        async fn authenticate(&mut self, user_id: i64, _credentials: &str) -> Result<()> {
            self.authenticated_user_id = user_id;
            self.state = ConnectionState::Authenticated;
            Ok(())
        }

        fn protocol_runtime(&self) -> Option<ProtocolClientRuntime> {
            None
        }
    }

    fn install_mock_messaging_client(service: &mut IntegratedSdkService) {
        service.messaging_client = Some(Box::new(MockUnifiedMessagingClient::default()));
        service.transport_manager = None;
    }

    /// Default `IntegratedSdkConfig` whose storage lives under `dir` instead of the product
    /// default `./messaging_storage.db` (CWD-relative, shared by every test in the process).
    fn isolated_test_config(dir: &std::path::Path) -> IntegratedSdkConfig {
        let mut config = IntegratedSdkConfig::default();
        config.storage_config.storage_path = Some(
            dir.join("messaging_storage.db")
                .to_string_lossy()
                .to_string(),
        );
        config
    }

    /// Guard (BugFix-20261028-sdk-file-task-store-isolation, follow-up 2): service tests must keep
    /// their storage inside a per-test tempdir so no test writes `messaging_storage.db*` into
    /// the crate directory.
    #[test]
    fn test_isolated_test_config_keeps_storage_inside_tempdir() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = isolated_test_config(dir.path());
        let storage_path = config
            .storage_config
            .storage_path
            .expect("isolated config sets a storage path");
        assert!(
            std::path::Path::new(&storage_path).starts_with(dir.path()),
            "storage path must be inside the test tempdir, got {storage_path}"
        );
    }

    /// D-SDK-FFI-01: `StorageConfig::storage_path` is the messaging database file, while the
    /// embedded `SdkClient` takes a storage directory. The embedded config must point at the
    /// file's parent directory, so both resolve to the same `messaging_storage.db`.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_embedded_sdk_config_uses_storage_directory_of_db_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let service = IntegratedSdkService::new(isolated_test_config(dir.path()))
            .await
            .unwrap();
        let embedded = service.build_embedded_sdk_config();
        assert_eq!(
            embedded.storage_path.as_deref(),
            Some(dir.path().to_string_lossy().as_ref())
        );

        let mut in_memory = IntegratedSdkConfig::default();
        in_memory.storage_config.storage_path = Some(":memory:".to_string());
        let service = IntegratedSdkService::new(in_memory).await.unwrap();
        assert_eq!(
            service.build_embedded_sdk_config().storage_path.as_deref(),
            Some(":memory:")
        );
    }

    #[tokio::test]
    async fn test_platform_wrapper_message_callback_receives_messages() {
        let expected = Message {
            id: 77,
            from_user: 100,
            to_user: 200,
            content: "incoming".to_string(),
            timestamp: crate::time::utc_now().timestamp_millis(),
            message_type: 1,
            is_read: false,
        };
        let mock = MockPlatformMessagingClientForWrapper::with_inbound(vec![expected.clone()]);
        let mut wrapper = PlatformMessagingClientWrapper::new(Box::new(mock));

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
        wrapper
            .on_message_received(Box::new(move |message| {
                let _ = tx.send(message);
            }))
            .await;

        let messages = wrapper.receive_messages().await.unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].id, expected.id);

        let callback_message = rx.recv().await.unwrap();
        assert_eq!(callback_message.id, expected.id);
        assert_eq!(callback_message.content, expected.content);
    }

    #[tokio::test]
    async fn test_platform_wrapper_connection_state_callback_tracks_changes() {
        let mock = MockPlatformMessagingClientForWrapper::default();
        let mut wrapper = PlatformMessagingClientWrapper::new(Box::new(mock));

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ConnectionState>();
        wrapper
            .on_connection_state_changed(Box::new(move |state| {
                let _ = tx.send(state);
            }))
            .await;

        assert_eq!(rx.recv().await.unwrap(), ConnectionState::Disconnected);

        wrapper.connect("ws://localhost:8081").await.unwrap();
        assert_eq!(rx.recv().await.unwrap(), ConnectionState::Connected);

        wrapper.authenticate(123, "token").await.unwrap();
        assert_eq!(rx.recv().await.unwrap(), ConnectionState::Authenticated);

        wrapper.disconnect().await.unwrap();
        assert_eq!(rx.recv().await.unwrap(), ConnectionState::Disconnected);
    }

    #[tokio::test]
    async fn test_integrated_sdk_config_default() {
        let config = IntegratedSdkConfig::default();

        assert_eq!(config.server_url, "ws://localhost:8081");
        assert_eq!(config.device_name, "Owl SDK Device");
        assert!(config.auto_initialize);
        assert!(!config.auto_connect);
        assert!(config.auto_sync);
        assert!(!config.debug_logging);
        assert!(!config.allow_placeholder_rpc_transport);
    }

    #[test]
    fn test_derive_sdk_api_endpoint_normalizes_ws_schemes() {
        let ws = derive_sdk_api_endpoint("ws://localhost:8081");
        let ws_parsed = url::Url::parse(&ws).unwrap();
        assert_eq!(ws_parsed.scheme(), "http");
        assert_eq!(ws_parsed.host_str(), Some("localhost"));
        assert_eq!(ws_parsed.port_or_known_default(), Some(8081));

        let wss = derive_sdk_api_endpoint("wss://api.example.com:8443/path");
        let wss_parsed = url::Url::parse(&wss).unwrap();
        assert_eq!(wss_parsed.scheme(), "https");
        assert_eq!(wss_parsed.host_str(), Some("api.example.com"));
        assert_eq!(wss_parsed.port_or_known_default(), Some(8443));
    }

    #[tokio::test]
    async fn test_integrated_sdk_service_creation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = isolated_test_config(dir.path());
        let service = IntegratedSdkService::new(config).await;

        assert!(service.is_ok());

        let service = service.unwrap();
        let state = service.get_state().await;
        assert_eq!(state, SdkServiceState::Uninitialized);
    }

    #[tokio::test]
    async fn test_integrated_sdk_service_initialization() {
        let mut config = IntegratedSdkConfig::default();
        config.allow_placeholder_rpc_transport = true;
        config.storage_config.preferred_backend = Some(crate::storage::StorageBackend::Memory);
        let mut service = IntegratedSdkService::new(config).await.unwrap();

        let result = service.initialize().await;
        assert!(result.is_ok());

        let state = service.get_state().await;
        assert_eq!(state, SdkServiceState::Initialized);
        assert!(service.sdk_client().is_some());
        assert!(service.sdk_api().is_some());
    }

    #[tokio::test]
    async fn test_integrated_sdk_service_initialization_deferred_without_runtime_when_placeholder_disabled(
    ) {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut config = isolated_test_config(dir.path());
        config.allow_placeholder_rpc_transport = false;
        let mut service = IntegratedSdkService::new(config).await.unwrap();

        let result = service.initialize().await;
        assert!(result.is_ok());

        let state = service.get_state().await;
        assert_eq!(state, SdkServiceState::Initialized);
        assert!(service.sdk_client().is_some());
        assert!(service.sdk_api().is_none());
    }

    #[tokio::test]
    async fn test_integrated_sdk_service_stats() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = isolated_test_config(dir.path());
        let service = IntegratedSdkService::new(config).await.unwrap();

        // Add a small delay to ensure uptime is measurable
        crate::time::sleep(tokio::time::Duration::from_millis(1)).await;

        let stats = service.get_stats().await;

        assert_eq!(stats.state, SdkServiceState::Uninitialized);
        assert_eq!(stats.platform, get_current_platform());
        assert_eq!(stats.messaging_stats.messages_sent, 0);
        assert_eq!(stats.messaging_stats.messages_received, 0);
        assert!(stats.uptime_ms > 0);
        assert!(stats.last_error.is_none());
    }

    #[tokio::test]
    async fn test_create_integrated_sdk_service_with_auto_init() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut config = isolated_test_config(dir.path());
        config.auto_initialize = true;
        config.auto_connect = false;

        let service = create_integrated_sdk_service(config).await;
        assert!(service.is_ok());

        let service = service.unwrap();
        let state = service.get_state().await;
        assert_eq!(state, SdkServiceState::Initialized);
    }

    #[tokio::test]
    async fn test_integrated_sdk_service_connection_flow() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = isolated_test_config(dir.path());
        let mut service = IntegratedSdkService::new(config).await.unwrap();

        // Initialize
        service.initialize().await.unwrap();
        install_mock_messaging_client(&mut service);
        assert_eq!(service.get_state().await, SdkServiceState::Initialized);

        // Connect
        service.connect().await.unwrap();
        assert_eq!(service.get_state().await, SdkServiceState::Ready);

        // Check connection status
        assert!(service.is_connected().await);

        // Disconnect
        service.disconnect().await.unwrap();
        assert_eq!(service.get_state().await, SdkServiceState::Initialized);
        assert!(!service.is_connected().await);
    }

    #[tokio::test]
    async fn test_integrated_sdk_service_messaging() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = isolated_test_config(dir.path());
        let mut service = IntegratedSdkService::new(config).await.unwrap();

        service.initialize().await.unwrap();
        install_mock_messaging_client(&mut service);
        service.connect().await.unwrap();

        // Authenticate
        service.authenticate(123, "test_credentials").await.unwrap();

        // Send message
        let message_id = service.send_message(456, "Test message").await.unwrap();
        assert!(message_id > 0);

        // Receive messages
        let messages = service.receive_messages().await.unwrap();
        assert!(messages.is_empty());
    }

    #[tokio::test]
    async fn test_integrated_sdk_service_device_info() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = isolated_test_config(dir.path());
        let mut service = IntegratedSdkService::new(config).await.unwrap();

        service.initialize().await.unwrap();
        install_mock_messaging_client(&mut service);
        service.connect().await.unwrap();

        // Authenticate to set device info
        service.authenticate(123, "test_credentials").await.unwrap();

        // Get device info
        let device_info = service.get_device_info().await.unwrap();
        assert_eq!(device_info.user_id, 123);
        // Note: device_id is set by the mock implementation, so we check it's non-zero
        assert!(device_info.device_id > 0);
    }

    #[tokio::test]
    async fn test_integrated_sdk_service_sync() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = isolated_test_config(dir.path());
        let mut service = IntegratedSdkService::new(config).await.unwrap();

        service.initialize().await.unwrap();
        install_mock_messaging_client(&mut service);
        service.connect().await.unwrap();

        // Sync messages
        let result = service.sync_messages().await;
        assert!(result.is_ok());

        // Check that state returns to Ready after sync
        assert_eq!(service.get_state().await, SdkServiceState::Ready);
    }

    #[test]
    fn test_sdk_service_state_serialization() {
        let state = SdkServiceState::Ready;
        let serialized = serde_json::to_string(&state).unwrap();
        let deserialized: SdkServiceState = serde_json::from_str(&serialized).unwrap();
        assert_eq!(state, deserialized);

        let error_state = SdkServiceState::Error("Test error".to_string());
        let serialized = serde_json::to_string(&error_state).unwrap();
        let deserialized: SdkServiceState = serde_json::from_str(&serialized).unwrap();
        assert_eq!(error_state, deserialized);
    }
}
