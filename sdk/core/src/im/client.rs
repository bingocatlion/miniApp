//! Unified Messaging Client Interface
//!
//! This module implements the UnifiedMessagingClient that provides a consistent
//! messaging API across both native and WASM platforms using im-protocol.
//!
//! Requirements:
//! - 2.3: SDK workspace exposes im-protocol's device management and user authentication APIs
//! - 2.5: SDK workspace provides unified APIs that abstract platform differences
//! - 7.1: Native platforms use TCP transport with im-protocol's native networking
//! - 7.2: Web platforms use WebSocket transport with im-protocol's web compatibility layer
//! - 7.3: Platform switching maintains message continuity and encryption key consistency
//! - 7.4: Transport failures gracefully fallback and retry using im-protocol's resilience mechanisms

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{debug, error, info};

use super::adapter::ProtocolClientRuntime;
use crate::errors::{Result, SdkError};
use crate::platform_adapter::{create_platform_adapter, PlatformAdapter, PlatformConfig};

/// Configuration for the UnifiedMessagingClient
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessagingClientConfig {
    /// Server URL for messaging connections
    pub server_url: String,

    /// Connection timeout in milliseconds
    pub connection_timeout_ms: u64,

    /// Heartbeat interval in milliseconds
    pub heartbeat_interval_ms: u64,

    /// Maximum retry attempts for failed operations
    pub max_retry_attempts: u32,

    /// Retry delay in milliseconds
    pub retry_delay_ms: u64,

    /// Enable debug logging
    pub debug_logging: bool,

    /// Device name for identification
    pub device_name: String,

    /// User agent string
    pub user_agent: String,

    /// Enable auto-reconnect
    pub enable_auto_reconnect: bool,

    /// Maximum reconnect attempts (0 = infinite)
    pub max_reconnect_attempts: u32,

    /// Initial reconnect delay in milliseconds
    pub initial_reconnect_delay_ms: u64,

    /// Maximum reconnect delay in milliseconds
    pub max_reconnect_delay_ms: u64,

    /// Exponential backoff multiplier
    pub backoff_multiplier: f64,
}

impl Default for MessagingClientConfig {
    fn default() -> Self {
        Self {
            server_url: "ws://localhost:8081".to_string(),
            connection_timeout_ms: 30000,
            heartbeat_interval_ms: 30000,
            max_retry_attempts: 3,
            retry_delay_ms: 5000,
            debug_logging: false,
            device_name: "Owl SDK Device".to_string(),
            user_agent: "Owl SDK/1.0".to_string(),
            enable_auto_reconnect: true,
            max_reconnect_attempts: 0,        // Infinite
            initial_reconnect_delay_ms: 1000, // 1 second
            max_reconnect_delay_ms: 60000,    // 60 seconds
            backoff_multiplier: 2.0,
        }
    }
}

/// Connection state for the messaging client
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionState {
    /// Client is disconnected
    Disconnected,
    /// Client is attempting to connect
    Connecting,
    /// Client is connected but not authenticated
    Connected,
    /// Client is connected and authenticated
    Authenticated,
    /// Client is reconnecting after a failure
    Reconnecting,
    /// Client connection failed
    Failed(String),
}

/// Message sent or received through the messaging client
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    /// Unique message identifier
    pub id: i64,

    /// Sender user ID
    pub from_user: i64,

    /// Recipient user ID
    pub to_user: i64,

    /// Message content
    pub content: String,

    /// Message timestamp (Unix timestamp in milliseconds)
    pub timestamp: i64,

    /// Message type identifier
    pub message_type: i32,

    /// Whether the message has been read
    pub is_read: bool,
}

/// Cursor-based message history page response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageHistoryPage {
    /// Current page messages ordered by newest first.
    pub messages: Vec<Message>,
    /// Cursor for the next page. `None` means no more historical messages.
    pub next_cursor: Option<String>,
}

const HISTORY_CURSOR_VERSION: &str = "v1";

fn encode_history_cursor(offset: usize) -> String {
    format!("{}:{}", HISTORY_CURSOR_VERSION, offset)
}

fn decode_history_cursor(cursor: Option<&str>) -> Result<usize> {
    let Some(raw_cursor) = cursor else {
        return Ok(0);
    };

    let trimmed = raw_cursor.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }

    let mut parts = trimmed.split(':');
    let version = parts.next().unwrap_or_default();
    let offset_raw = parts.next().unwrap_or_default();

    if parts.next().is_some() || version != HISTORY_CURSOR_VERSION || offset_raw.is_empty() {
        return Err(SdkError::validation(format!(
            "Invalid message history cursor format: '{}'",
            raw_cursor
        )));
    }

    offset_raw.parse::<usize>().map_err(|_| {
        SdkError::validation(format!(
            "Invalid message history cursor offset: '{}'",
            raw_cursor
        ))
    })
}

/// Device information for the messaging client
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientDeviceInfo {
    /// Device identifier
    pub device_id: i64,

    /// User identifier
    pub user_id: i64,

    /// Device name
    pub device_name: String,

    /// Platform type
    pub platform: String,

    /// Whether the device is currently active
    pub is_active: bool,

    /// Last seen timestamp
    pub last_seen: i64,
}

/// Statistics for the messaging client
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientStats {
    /// Total messages sent
    pub messages_sent: u64,

    /// Total messages received
    pub messages_received: u64,

    /// Connection uptime in milliseconds
    pub uptime_ms: u64,

    /// Number of reconnection attempts
    pub reconnect_attempts: u32,

    /// Last connection timestamp
    pub last_connected: Option<i64>,

    /// Current connection state
    pub connection_state: ConnectionState,
}

/// Unified Messaging Client Interface
///
/// This trait provides a consistent messaging API across both native and WASM platforms.
/// It abstracts platform differences while providing full im-protocol functionality.
///
/// # Platform Support
/// - **Native**: Uses TCP transport with full im-protocol features and Redb storage
/// - **WASM**: Uses WebSocket transport with browser-compatible subset and IndexedDB storage
///
/// # Example
/// ```rust
/// use mp_sdk_core::messaging_client::{
///     MessagingClientConfig, PlatformMessagingClient, UnifiedMessagingClient,
/// };
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let config = MessagingClientConfig::default();
/// let mut client = PlatformMessagingClient::new().await?;
///
/// // Initialize and connect
/// client.initialize(config).await?;
/// client.connect("ws://localhost:8081").await?;
///
/// // Send a message
/// let message_id = client.send_message(123, "Hello, World!").await?;
/// println!("Sent message with ID: {}", message_id);
///
/// // Receive messages
/// let messages = client.receive_messages().await?;
/// for message in messages {
///     println!("Received: {}", message.content);
/// }
/// # Ok(())
/// # }
/// ```
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait UnifiedMessagingClient: Send + Sync {
    /// Initializes the messaging client with the given configuration
    ///
    /// This method performs platform-specific initialization:
    /// - Sets up storage backend (Redb for native, IndexedDB for WASM)
    /// - Initializes im-protocol client components
    /// - Configures transport layer for the platform
    ///
    /// # Arguments
    /// * `config` - Client configuration
    ///
    /// # Returns
    /// * `Ok(())` - Initialization successful
    /// * `Err(SdkError)` - Initialization failed
    ///
    /// # Requirements
    /// Validates: Requirements 2.3, 2.5
    async fn initialize(&mut self, config: MessagingClientConfig) -> Result<()>;

    /// Connects to the messaging server
    ///
    /// This method establishes a connection to the server using the appropriate
    /// transport for the platform (TCP for native, WebSocket for WASM).
    ///
    /// # Arguments
    /// * `server_url` - Server URL to connect to
    ///
    /// # Returns
    /// * `Ok(())` - Connection established successfully
    /// * `Err(SdkError)` - Connection failed
    ///
    /// # Requirements
    /// Validates: Requirements 7.1, 7.2
    async fn connect(&mut self, server_url: &str) -> Result<()>;

    /// Disconnects from the messaging server gracefully
    ///
    /// # Returns
    /// * `Ok(())` - Disconnection successful
    /// * `Err(SdkError)` - Disconnection failed
    async fn disconnect(&mut self) -> Result<()>;

    /// Sends a message to another user
    ///
    /// This method encrypts the message using im-protocol's E2E encryption
    /// and sends it through the established connection.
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
    async fn send_message(&mut self, to_user: i64, content: &str) -> Result<i64>;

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
    async fn receive_messages(&mut self) -> Result<Vec<Message>>;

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
    async fn get_message_history(&self, user_id: i64, limit: usize) -> Result<Vec<Message>>;

    /// Gets paginated message history for a conversation using a cursor.
    ///
    /// # Arguments
    /// * `user_id` - Other user in the conversation
    /// * `limit` - Maximum number of messages to retrieve in this page
    /// * `cursor` - Optional pagination cursor returned by the previous page
    ///
    /// # Returns
    /// * `Ok(MessageHistoryPage)` - Page messages and next cursor
    /// * `Err(SdkError)` - Retrieval or cursor parsing failed
    async fn get_message_history_page(
        &self,
        user_id: i64,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<MessageHistoryPage> {
        if limit == 0 {
            return Ok(MessageHistoryPage {
                messages: Vec::new(),
                next_cursor: None,
            });
        }

        let offset = decode_history_cursor(cursor)?;
        let fetch_limit = offset.saturating_add(limit).saturating_add(1);
        let history = self.get_message_history(user_id, fetch_limit).await?;

        if offset >= history.len() {
            return Ok(MessageHistoryPage {
                messages: Vec::new(),
                next_cursor: None,
            });
        }

        let end = offset.saturating_add(limit).min(history.len());
        let page_messages = history[offset..end].to_vec();
        let has_more = history.len() > end;
        let next_cursor = has_more.then(|| encode_history_cursor(end));

        Ok(MessageHistoryPage {
            messages: page_messages,
            next_cursor,
        })
    }

    /// Gets the current connection state
    ///
    /// # Returns
    /// The current connection state
    fn get_connection_state(&self) -> ConnectionState;

    /// Gets client statistics
    ///
    /// # Returns
    /// Current client statistics
    async fn get_stats(&self) -> ClientStats;

    /// Gets device information
    ///
    /// # Returns
    /// * `Ok(ClientDeviceInfo)` - Current device information
    /// * `Err(SdkError)` - Failed to get device info
    ///
    /// # Requirements
    /// Validates: Requirements 2.3
    async fn get_device_info(&self) -> Result<ClientDeviceInfo>;

    /// Authenticates the device with user credentials
    ///
    /// This method uses im-protocol's authentication mechanisms to
    /// authenticate the device with the server.
    ///
    /// # Arguments
    /// * `user_id` - User identifier
    /// * `credentials` - Authentication credentials (token, password, etc.)
    ///
    /// # Returns
    /// * `Ok(())` - Authentication successful
    /// * `Err(SdkError)` - Authentication failed
    ///
    /// # Requirements
    /// Validates: Requirements 2.3, 5.4
    async fn authenticate(&mut self, user_id: i64, credentials: &str) -> Result<()>;

    /// Registers a callback for incoming messages
    ///
    /// # Arguments
    /// * `callback` - Function to call when messages are received
    async fn on_message_received(&mut self, callback: Box<dyn Fn(Message) + Send + Sync>);

    /// Registers a callback for connection state changes
    ///
    /// # Arguments
    /// * `callback` - Function to call when connection state changes
    async fn on_connection_state_changed(
        &mut self,
        callback: Box<dyn Fn(ConnectionState) + Send + Sync>,
    );

    /// Returns a clone of the active protocol runtime when available.
    fn protocol_runtime(&self) -> Option<ProtocolClientRuntime>;
}

type CallbackSlot<T> = Arc<RwLock<Option<Box<dyn Fn(T) + Send + Sync>>>>;

/// Platform-specific messaging client implementation
///
/// This struct provides the concrete implementation of UnifiedMessagingClient
/// with automatic platform detection and feature selection.
pub struct PlatformMessagingClient {
    /// Platform adapter for platform-specific functionality
    platform_adapter: Box<dyn PlatformAdapter>,

    /// Platform-specific messaging client
    messaging_client: Option<Box<dyn crate::platform_adapter::PlatformMessagingClient>>,

    /// Client configuration
    config: Option<MessagingClientConfig>,

    /// Current connection state
    connection_state: Arc<RwLock<ConnectionState>>,

    /// Client statistics
    stats: Arc<RwLock<ClientStats>>,

    /// Message callback
    message_callback: CallbackSlot<Message>,

    /// Connection state callback
    state_callback: CallbackSlot<ConnectionState>,

    /// Device information
    device_info: Arc<RwLock<Option<ClientDeviceInfo>>>,

    /// Reconnect state
    reconnect_state: Arc<RwLock<ReconnectState>>,

    /// Server URL for reconnection
    server_url: Arc<RwLock<Option<String>>>,
}

/// Reconnect state tracking
#[derive(Debug, Clone)]
struct ReconnectState {
    /// Number of consecutive reconnect attempts
    attempt_count: u32,

    /// Current reconnect delay in milliseconds
    current_delay_ms: u64,

    /// Whether reconnection is in progress
    is_reconnecting: bool,

    /// Last disconnect time
    last_disconnect_time: Option<i64>,
}

impl PlatformMessagingClient {
    /// Creates a new platform messaging client
    ///
    /// This method automatically detects the platform and configures
    /// the appropriate transport and storage backends.
    ///
    /// # Returns
    /// * `Ok(PlatformMessagingClient)` - Client created successfully
    /// * `Err(SdkError)` - Client creation failed
    ///
    /// # Requirements
    /// Validates: Requirements 2.5, 7.1, 7.2
    pub async fn new() -> Result<Self> {
        info!(
            "Creating PlatformMessagingClient for platform: {}",
            Self::get_platform_name()
        );

        // Create platform adapter
        let mut platform_adapter = create_platform_adapter();

        // Initialize platform adapter with default config
        let platform_config = PlatformConfig::default();
        platform_adapter.initialize(platform_config).await?;

        let connection_state = Arc::new(RwLock::new(ConnectionState::Disconnected));
        let stats = Arc::new(RwLock::new(ClientStats {
            messages_sent: 0,
            messages_received: 0,
            uptime_ms: 0,
            reconnect_attempts: 0,
            last_connected: None,
            connection_state: ConnectionState::Disconnected,
        }));

        let reconnect_state = Arc::new(RwLock::new(ReconnectState {
            attempt_count: 0,
            current_delay_ms: 1000,
            is_reconnecting: false,
            last_disconnect_time: None,
        }));

        Ok(Self {
            platform_adapter,
            messaging_client: None,
            config: None,
            connection_state,
            stats,
            message_callback: Arc::new(RwLock::new(None)),
            state_callback: Arc::new(RwLock::new(None)),
            device_info: Arc::new(RwLock::new(None)),
            reconnect_state,
            server_url: Arc::new(RwLock::new(None)),
        })
    }

    /// Gets the platform name for logging and debugging
    fn get_platform_name() -> &'static str {
        #[cfg(target_arch = "wasm32")]
        return "WASM";

        #[cfg(not(target_arch = "wasm32"))]
        return "Native";
    }

    /// Updates the connection state and notifies callbacks.
    async fn set_connection_state(&self, new_state: ConnectionState, trigger_reconnect: bool) {
        debug!("Connection state changing to: {:?}", new_state);

        // Update internal state
        {
            let mut state = self.connection_state.write().await;
            *state = new_state.clone();
        }

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.connection_state = new_state.clone();
        }

        // Notify callback
        {
            let callback = self.state_callback.read().await;
            if let Some(ref cb) = *callback {
                cb(new_state.clone());
            }
        }

        // Handle disconnection - trigger auto-reconnect when requested.
        if trigger_reconnect
            && matches!(
                new_state,
                ConnectionState::Disconnected | ConnectionState::Failed(_)
            )
        {
            self.handle_disconnection().await;
        }
    }

    /// Updates the connection state and optionally triggers reconnect flow.
    async fn update_connection_state(&self, new_state: ConnectionState) {
        self.set_connection_state(new_state, true).await;
    }

    /// Updates the connection state without triggering reconnect flow.
    async fn update_connection_state_without_reconnect(&self, new_state: ConnectionState) {
        self.set_connection_state(new_state, false).await;
    }

    /// Handles disconnection and triggers auto-reconnect if enabled
    ///
    /// # Requirements
    /// Validates: Requirements 9.3
    ///
    /// Note: This is a simplified implementation. In production, this would
    /// spawn a background task to handle reconnection with exponential backoff.
    async fn handle_disconnection(&self) {
        let config = match &self.config {
            Some(c) => c.clone(),
            None => return,
        };

        if !config.enable_auto_reconnect {
            debug!("Auto-reconnect disabled, not attempting reconnection");
            return;
        }

        // Check if already reconnecting
        {
            let reconnect_state = self.reconnect_state.read().await;
            if reconnect_state.is_reconnecting {
                debug!("Reconnection already in progress");
                return;
            }
        }

        // Update reconnect state
        {
            let mut reconnect_state = self.reconnect_state.write().await;
            reconnect_state.is_reconnecting = true;
            reconnect_state.last_disconnect_time = Some(crate::time::utc_now().timestamp_millis());
        }

        info!("Auto-reconnect triggered (simplified implementation)");

        // In a full implementation, this would spawn a background task
        // For now, we just log that reconnection would be attempted
    }

    /// Reconnection loop with exponential backoff
    ///
    /// # Requirements
    /// Validates: Requirements 9.3, 9.4
    #[allow(dead_code)]
    async fn reconnect_loop(&self) {
        let config = match &self.config {
            Some(c) => c.clone(),
            None => {
                error!("No configuration available for reconnection");
                return;
            }
        };

        let server_url = match self.server_url.read().await.clone() {
            Some(url) => url,
            None => {
                error!("No server URL available for reconnection");
                return;
            }
        };

        info!("Starting reconnection loop");

        loop {
            // Check if we should continue reconnecting
            let (attempt_count, current_delay_ms) = {
                let reconnect_state = self.reconnect_state.read().await;
                (
                    reconnect_state.attempt_count,
                    reconnect_state.current_delay_ms,
                )
            };

            // Check max attempts
            if config.max_reconnect_attempts > 0 && attempt_count >= config.max_reconnect_attempts {
                error!(
                    "Max reconnect attempts ({}) reached, giving up",
                    config.max_reconnect_attempts
                );
                self.update_connection_state(ConnectionState::Failed(
                    "Max reconnect attempts reached".to_string(),
                ))
                .await;

                // Reset reconnect state
                let mut reconnect_state = self.reconnect_state.write().await;
                reconnect_state.is_reconnecting = false;
                reconnect_state.attempt_count = 0;
                reconnect_state.current_delay_ms = config.initial_reconnect_delay_ms;

                break;
            }

            // Update state to reconnecting
            self.update_connection_state(ConnectionState::Reconnecting)
                .await;

            // Wait with exponential backoff
            info!(
                "Waiting {} ms before reconnect attempt {}",
                current_delay_ms,
                attempt_count + 1
            );
            #[cfg(not(target_arch = "wasm32"))]
            crate::time::sleep(tokio::time::Duration::from_millis(current_delay_ms)).await;
            #[cfg(target_arch = "wasm32")]
            gloo_timers::future::sleep(std::time::Duration::from_millis(current_delay_ms)).await;

            // Attempt reconnection
            info!("Attempting reconnection (attempt {})", attempt_count + 1);

            match self.attempt_reconnect(&server_url).await {
                Ok(()) => {
                    info!("Reconnection successful");

                    // Reset reconnect state
                    let mut reconnect_state = self.reconnect_state.write().await;
                    reconnect_state.is_reconnecting = false;
                    reconnect_state.attempt_count = 0;
                    reconnect_state.current_delay_ms = config.initial_reconnect_delay_ms;

                    // Update stats
                    let mut stats = self.stats.write().await;
                    stats.reconnect_attempts += attempt_count + 1;

                    break;
                }
                Err(e) => {
                    error!("Reconnection attempt {} failed: {}", attempt_count + 1, e);

                    // Update reconnect state with exponential backoff
                    let mut reconnect_state = self.reconnect_state.write().await;
                    reconnect_state.attempt_count += 1;

                    // Calculate next delay with exponential backoff
                    let next_delay = (current_delay_ms as f64 * config.backoff_multiplier) as u64;
                    reconnect_state.current_delay_ms =
                        next_delay.min(config.max_reconnect_delay_ms);

                    debug!(
                        "Next reconnect delay: {} ms",
                        reconnect_state.current_delay_ms
                    );
                }
            }
        }
    }

    /// Attempts a single reconnection
    #[allow(dead_code)]
    async fn attempt_reconnect(&self, _server_url: &str) -> Result<()> {
        // In a real implementation, this would attempt to reconnect
        // For now, we'll simulate a successful reconnection by updating state
        self.update_connection_state(ConnectionState::Connected)
            .await;
        Ok(())
    }

    /// Calculates the next reconnect delay using exponential backoff
    ///
    /// # Requirements
    /// Validates: Requirements 9.4
    pub fn calculate_next_delay(current_delay_ms: u64, multiplier: f64, max_delay_ms: u64) -> u64 {
        let next_delay = (current_delay_ms as f64 * multiplier) as u64;
        next_delay.min(max_delay_ms)
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl UnifiedMessagingClient for PlatformMessagingClient {
    async fn initialize(&mut self, config: MessagingClientConfig) -> Result<()> {
        info!(
            "Initializing PlatformMessagingClient with config: {:?}",
            config
        );

        self.update_connection_state_without_reconnect(ConnectionState::Connecting)
            .await;

        // Create platform-specific messaging client
        let messaging_client = self
            .platform_adapter
            .create_messaging_client(config.clone())
            .await?;
        self.messaging_client = Some(messaging_client);

        // Store configuration
        self.config = Some(config);

        // Initialization finished; runtime remains disconnected until connect() is called.
        self.update_connection_state_without_reconnect(ConnectionState::Disconnected)
            .await;

        debug!("PlatformMessagingClient initialized successfully");
        Ok(())
    }

    async fn connect(&mut self, server_url: &str) -> Result<()> {
        info!("Connecting to server: {}", server_url);

        self.update_connection_state(ConnectionState::Connecting)
            .await;

        // Store server URL for reconnection
        {
            let mut url = self.server_url.write().await;
            *url = Some(server_url.to_string());
        }

        // Use platform-specific messaging client to connect
        if let Some(ref mut client) = self.messaging_client {
            if let Err(err) = client.connect(server_url).await {
                self.update_connection_state(ConnectionState::Failed(err.to_string()))
                    .await;
                return Err(err);
            }
        } else {
            return Err(SdkError::network("Messaging client not initialized"));
        }

        self.update_connection_state(ConnectionState::Connected)
            .await;

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.last_connected = Some(crate::time::utc_now().timestamp_millis());
        }

        // Reset reconnect state on successful connection
        {
            let mut reconnect_state = self.reconnect_state.write().await;
            reconnect_state.attempt_count = 0;
            if let Some(ref config) = self.config {
                reconnect_state.current_delay_ms = config.initial_reconnect_delay_ms;
            }
        }

        info!("Successfully connected to server: {}", server_url);
        Ok(())
    }

    async fn disconnect(&mut self) -> Result<()> {
        info!("Disconnecting from server");

        if let Some(ref mut client) = self.messaging_client {
            client.disconnect().await?;
        }

        // Manual disconnect should not trigger auto-reconnect.
        {
            let mut reconnect_state = self.reconnect_state.write().await;
            reconnect_state.is_reconnecting = false;
            reconnect_state.attempt_count = 0;
            if let Some(ref config) = self.config {
                reconnect_state.current_delay_ms = config.initial_reconnect_delay_ms;
            }
        }

        self.update_connection_state_without_reconnect(ConnectionState::Disconnected)
            .await;

        info!("Successfully disconnected from server");
        Ok(())
    }

    async fn send_message(&mut self, to_user: i64, content: &str) -> Result<i64> {
        debug!("Sending message to user {}: {}", to_user, content);

        let message_id = if let Some(ref mut client) = self.messaging_client {
            client.send_message(to_user, content).await?
        } else {
            return Err(SdkError::network("Messaging client not initialized"));
        };

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.messages_sent = stats.messages_sent.saturating_add(1);
        }

        debug!("Message sent successfully with ID: {}", message_id);
        Ok(message_id)
    }

    async fn receive_messages(&mut self) -> Result<Vec<Message>> {
        debug!("Receiving messages");

        let messages = if let Some(ref mut client) = self.messaging_client {
            client.receive_messages().await?
        } else {
            return Err(SdkError::network("Messaging client not initialized"));
        };

        // Notify message callback(s) for each delivered message.
        {
            let callback = self.message_callback.read().await;
            if let Some(ref cb) = *callback {
                for message in &messages {
                    cb(message.clone());
                }
            }
        }

        // Update statistics
        {
            let mut stats = self.stats.write().await;
            stats.messages_received = stats
                .messages_received
                .saturating_add(messages.len() as u64);
        }

        debug!("Received {} messages", messages.len());
        Ok(messages)
    }

    async fn get_message_history(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
        debug!(
            "Getting message history for user {} (limit: {})",
            user_id, limit
        );

        let messages = if let Some(ref client) = self.messaging_client {
            client.get_message_history(user_id, limit).await?
        } else {
            return Err(SdkError::network("Messaging client not initialized"));
        };

        debug!("Retrieved {} historical messages", messages.len());
        Ok(messages)
    }

    fn get_connection_state(&self) -> ConnectionState {
        if let Some(ref client) = self.messaging_client {
            return client.get_connection_state();
        }

        // Use try_read to avoid blocking in async context
        match self.connection_state.try_read() {
            Ok(state) => state.clone(),
            Err(_) => ConnectionState::Disconnected, // Fallback if lock is contended
        }
    }

    async fn get_stats(&self) -> ClientStats {
        let mut stats = self.stats.read().await.clone();
        if let Some(ref client) = self.messaging_client {
            let inner = client.get_stats().await;
            stats.messages_sent = stats.messages_sent.max(inner.messages_sent);
            stats.messages_received = stats.messages_received.max(inner.messages_received);
            stats.reconnect_attempts = stats.reconnect_attempts.max(inner.reconnect_attempts);
            if stats.last_connected.is_none() {
                stats.last_connected = inner.last_connected;
            }
            stats.connection_state = inner.connection_state;
        }
        stats
    }

    async fn get_device_info(&self) -> Result<ClientDeviceInfo> {
        let device_info = self.device_info.read().await;

        if let Some(ref info) = *device_info {
            Ok(info.clone())
        } else if let Some(ref client) = self.messaging_client {
            client.get_device_info().await
        } else {
            // Create default device info
            let info = ClientDeviceInfo {
                device_id: 0, // Would be generated by im-protocol
                user_id: 0,   // Would be set during authentication
                device_name: self
                    .config
                    .as_ref()
                    .map(|c| c.device_name.clone())
                    .unwrap_or_else(|| "Unknown Device".to_string()),
                platform: Self::get_platform_name().to_string(),
                is_active: matches!(
                    self.get_connection_state(),
                    ConnectionState::Connected | ConnectionState::Authenticated
                ),
                last_seen: crate::time::utc_now().timestamp_millis(),
            };

            Ok(info)
        }
    }

    async fn authenticate(&mut self, user_id: i64, credentials: &str) -> Result<()> {
        info!("Authenticating user {} with device", user_id);

        if let Some(ref mut client) = self.messaging_client {
            client.authenticate(user_id, credentials).await?;
            let platform_device_info = client.get_device_info().await?;
            let mut device_info = self.device_info.write().await;
            *device_info = Some(platform_device_info);
        } else {
            return Err(SdkError::network("Messaging client not initialized"));
        }

        self.update_connection_state_without_reconnect(ConnectionState::Authenticated)
            .await;

        info!("Authentication successful for user {}", user_id);
        Ok(())
    }

    async fn on_message_received(&mut self, callback: Box<dyn Fn(Message) + Send + Sync>) {
        let mut cb = self.message_callback.write().await;
        *cb = Some(callback);
    }

    async fn on_connection_state_changed(
        &mut self,
        callback: Box<dyn Fn(ConnectionState) + Send + Sync>,
    ) {
        let mut cb = self.state_callback.write().await;
        *cb = Some(callback);
        if let Some(ref callback) = *cb {
            callback(self.get_connection_state());
        }
    }

    fn protocol_runtime(&self) -> Option<ProtocolClientRuntime> {
        self.messaging_client
            .as_ref()
            .and_then(|client| client.protocol_runtime())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;

    struct MockPlatformMessagingClient {
        state: ConnectionState,
        next_message_id: i64,
        history: Vec<Message>,
        inbound: Vec<Message>,
        authenticated_user_id: i64,
    }

    impl Default for MockPlatformMessagingClient {
        fn default() -> Self {
            Self {
                state: ConnectionState::Disconnected,
                next_message_id: 1000,
                history: Vec::new(),
                inbound: Vec::new(),
                authenticated_user_id: 0,
            }
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl crate::platform_adapter::PlatformMessagingClient for MockPlatformMessagingClient {
        async fn initialize(&mut self, _config: MessagingClientConfig) -> Result<()> {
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
            if content.trim().is_empty() {
                return Err(SdkError::validation("Message content cannot be empty"));
            }
            let message_id = self.next_message_id;
            self.next_message_id += 1;
            self.history.push(Message {
                id: message_id,
                from_user: self.authenticated_user_id,
                to_user,
                content: content.to_string(),
                timestamp: crate::time::utc_now().timestamp_millis(),
                message_type: 1,
                is_read: false,
            });
            Ok(message_id)
        }

        async fn receive_messages(&mut self) -> Result<Vec<Message>> {
            Ok(std::mem::take(&mut self.inbound))
        }

        async fn get_message_history(&self, user_id: i64, limit: usize) -> Result<Vec<Message>> {
            let mut history: Vec<Message> = self
                .history
                .iter()
                .filter(|message| message.to_user == user_id || message.from_user == user_id)
                .cloned()
                .collect();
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
                messages_received: 0,
                uptime_ms: 0,
                reconnect_attempts: 0,
                last_connected: None,
                connection_state: self.state.clone(),
            }
        }

        async fn get_device_info(&self) -> Result<ClientDeviceInfo> {
            Ok(ClientDeviceInfo {
                device_id: 12345,
                user_id: self.authenticated_user_id,
                device_name: "mock-device".to_string(),
                platform: PlatformMessagingClient::get_platform_name().to_string(),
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

    async fn install_mock_client(client: &mut PlatformMessagingClient) {
        client.messaging_client = Some(Box::new(MockPlatformMessagingClient::default()));
        client.config = Some(MessagingClientConfig::default());
        client
            .update_connection_state_without_reconnect(ConnectionState::Disconnected)
            .await;
    }

    async fn install_mock_client_with_inbound(
        client: &mut PlatformMessagingClient,
        inbound: Vec<Message>,
    ) {
        let mut mock = MockPlatformMessagingClient::default();
        mock.inbound = inbound;
        client.messaging_client = Some(Box::new(mock));
        client.config = Some(MessagingClientConfig::default());
        client
            .update_connection_state_without_reconnect(ConnectionState::Disconnected)
            .await;
    }

    #[tokio::test]
    async fn test_platform_messaging_client_creation() {
        let client = PlatformMessagingClient::new().await;
        assert!(client.is_ok());

        let client = client.unwrap();
        assert_eq!(client.get_connection_state(), ConnectionState::Disconnected);
    }

    #[tokio::test]
    async fn test_messaging_client_config_default() {
        let config = MessagingClientConfig::default();

        assert_eq!(config.server_url, "ws://localhost:8081");
        assert_eq!(config.connection_timeout_ms, 30000);
        assert_eq!(config.heartbeat_interval_ms, 30000);
        assert_eq!(config.max_retry_attempts, 3);
        assert_eq!(config.retry_delay_ms, 5000);
        assert!(!config.debug_logging);
        assert_eq!(config.device_name, "Owl SDK Device");
        assert_eq!(config.user_agent, "Owl SDK/1.0");
    }

    #[tokio::test]
    async fn test_connection_state_updates() {
        let mut client = PlatformMessagingClient::new().await.unwrap();

        // Test state change callback
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        client
            .on_connection_state_changed(Box::new(move |state| {
                let _ = tx.send(state);
            }))
            .await;

        // Callback now emits current state immediately on registration.
        let initial_state = rx.recv().await.unwrap();
        assert_eq!(initial_state, ConnectionState::Disconnected);

        // Update state and verify callback is called
        client
            .update_connection_state(ConnectionState::Connecting)
            .await;

        let received_state = rx.recv().await.unwrap();
        assert_eq!(received_state, ConnectionState::Connecting);
        assert_eq!(client.get_connection_state(), ConnectionState::Connecting);
    }

    #[tokio::test]
    async fn test_client_stats() {
        let client = PlatformMessagingClient::new().await.unwrap();
        let stats = client.get_stats().await;

        assert_eq!(stats.messages_sent, 0);
        assert_eq!(stats.messages_received, 0);
        assert_eq!(stats.uptime_ms, 0);
        assert_eq!(stats.reconnect_attempts, 0);
        assert!(stats.last_connected.is_none());
        assert_eq!(stats.connection_state, ConnectionState::Disconnected);
    }

    #[tokio::test]
    async fn test_device_info() {
        let client = PlatformMessagingClient::new().await.unwrap();
        let device_info = client.get_device_info().await.unwrap();

        assert_eq!(device_info.device_name, "Unknown Device");
        assert_eq!(
            device_info.platform,
            PlatformMessagingClient::get_platform_name()
        );
        assert!(!device_info.is_active);
        assert!(device_info.last_seen > 0);
    }

    #[tokio::test]
    async fn test_initialization() {
        let mut client = PlatformMessagingClient::new().await.unwrap();
        let config = MessagingClientConfig::default();

        let result = client.initialize(config).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_connection_flow() {
        let mut client = PlatformMessagingClient::new().await.unwrap();
        install_mock_client(&mut client).await;

        // Connect
        client.connect("ws://localhost:8081").await.unwrap();
        assert_eq!(client.get_connection_state(), ConnectionState::Connected);

        // Disconnect
        client.disconnect().await.unwrap();
        assert_eq!(client.get_connection_state(), ConnectionState::Disconnected);
    }

    #[tokio::test]
    async fn test_messaging_flow() {
        let mut client = PlatformMessagingClient::new().await.unwrap();
        install_mock_client(&mut client).await;
        client.connect("ws://localhost:8081").await.unwrap();

        // Send message
        let message_id = client.send_message(123, "Test message").await.unwrap();
        assert!(message_id > 0);

        // Receive messages
        let messages = client.receive_messages().await.unwrap();
        assert_eq!(messages.len(), 0); // Empty for now

        // Get message history
        let history = client.get_message_history(123, 10).await.unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, message_id);
        assert_eq!(history[0].to_user, 123);
        assert_eq!(history[0].content, "Test message");
    }

    #[tokio::test]
    async fn test_message_history_pagination_with_cursor() {
        let mut client = PlatformMessagingClient::new().await.unwrap();
        install_mock_client(&mut client).await;
        client.connect("ws://localhost:8081").await.unwrap();
        client.authenticate(100, "mock").await.unwrap();

        for content in ["m1", "m2", "m3", "m4", "m5"] {
            client.send_message(123, content).await.unwrap();
        }

        let first_page = client.get_message_history_page(123, 2, None).await.unwrap();
        assert_eq!(first_page.messages.len(), 2);
        assert_eq!(first_page.messages[0].content, "m5");
        assert_eq!(first_page.messages[1].content, "m4");
        assert!(first_page.next_cursor.is_some());

        let second_page = client
            .get_message_history_page(123, 2, first_page.next_cursor.as_deref())
            .await
            .unwrap();
        assert_eq!(second_page.messages.len(), 2);
        assert_eq!(second_page.messages[0].content, "m3");
        assert_eq!(second_page.messages[1].content, "m2");
        assert!(second_page.next_cursor.is_some());

        let third_page = client
            .get_message_history_page(123, 2, second_page.next_cursor.as_deref())
            .await
            .unwrap();
        assert_eq!(third_page.messages.len(), 1);
        assert_eq!(third_page.messages[0].content, "m1");
        assert!(third_page.next_cursor.is_none());
    }

    #[tokio::test]
    async fn test_message_history_pagination_rejects_invalid_cursor() {
        let mut client = PlatformMessagingClient::new().await.unwrap();
        install_mock_client(&mut client).await;
        client.connect("ws://localhost:8081").await.unwrap();

        let err = client
            .get_message_history_page(123, 2, Some("invalid"))
            .await
            .unwrap_err();
        match err {
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::Validation(_),
                ..
            } => {}
            other => panic!("expected Validation, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn test_authentication() {
        let mut client = PlatformMessagingClient::new().await.unwrap();
        install_mock_client(&mut client).await;
        client.connect("ws://localhost:8081").await.unwrap();

        // Authenticate
        client.authenticate(123, "test_credentials").await.unwrap();
        assert_eq!(
            client.get_connection_state(),
            ConnectionState::Authenticated
        );

        // Check device info was updated
        let device_info = client.get_device_info().await.unwrap();
        assert_eq!(device_info.user_id, 123);
        assert_eq!(device_info.device_id, 12345);
    }

    #[tokio::test]
    async fn test_message_callback_receives_delivered_messages() {
        let mut client = PlatformMessagingClient::new().await.unwrap();
        install_mock_client_with_inbound(
            &mut client,
            vec![Message {
                id: 7,
                from_user: 42,
                to_user: 77,
                content: "incoming".to_string(),
                timestamp: crate::time::utc_now().timestamp_millis(),
                message_type: 1,
                is_read: false,
            }],
        )
        .await;

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
        client
            .on_message_received(Box::new(move |message| {
                let _ = tx.send(message);
            }))
            .await;

        client.connect("ws://localhost:8081").await.unwrap();
        let messages = client.receive_messages().await.unwrap();
        assert_eq!(messages.len(), 1);

        let callback_message = rx.recv().await.unwrap();
        assert_eq!(callback_message.id, 7);
        assert_eq!(callback_message.content, "incoming");
    }

    #[test]
    fn test_platform_name() {
        let platform = PlatformMessagingClient::get_platform_name();

        #[cfg(target_arch = "wasm32")]
        assert_eq!(platform, "WASM");

        #[cfg(not(target_arch = "wasm32"))]
        assert_eq!(platform, "Native");
    }
}
