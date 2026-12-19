//! Transport Manager with Automatic Selection
//!
//! This module provides the TransportManager that handles automatic transport
//! selection, connection resilience, and retry logic for both TCP and WebSocket
//! connections across native and WASM platforms.
//!
//! Requirements:
//! - 7.1: Native platforms use TCP transport with im-protocol's native networking
//! - 7.2: Web platforms use WebSocket transport with im-protocol's web compatibility layer
//! - 7.4: Transport failures gracefully fallback and retry using im-protocol's resilience mechanisms

use crate::im::transport;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
#[cfg(target_arch = "wasm32")]
use tokio::sync::oneshot;
use tokio::sync::{mpsc, Mutex, Notify, RwLock};

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_futures::spawn_local;

use tracing::{debug, info, warn};

use crate::errors::{Result, SdkError};
use crate::platform_adapter::{
    get_current_platform, is_transport_supported, PlatformType, TransportType,
};
use crate::time::{sleep, timeout};

const READ_BUFFER_SIZE: usize = 128 * 1024;
const CHANNEL_CAPACITY: usize = 64;

fn normalize_ws_url(url: &str) -> Result<String> {
    if let Ok(parsed) = url::Url::parse(url) {
        let scheme = parsed.scheme().to_string();
        if scheme == "ws" || scheme == "wss" {
            return Ok(url.to_string());
        }
        if scheme == "http" || scheme == "https" {
            let mut updated = parsed.clone();
            let target_scheme = if scheme == "http" { "ws" } else { "wss" };
            if updated.set_scheme(target_scheme).is_err() {
                return Err(SdkError::InvalidInput(format!(
                    "Unsupported WebSocket URL scheme: {}",
                    scheme
                )));
            }
            return Ok(updated.to_string());
        }
        if scheme == "tcp" {
            let host = parsed
                .host_str()
                .ok_or_else(|| SdkError::InvalidInput("TCP URL missing host".to_string()))?;
            let port = parsed
                .port()
                .ok_or_else(|| SdkError::InvalidInput("TCP URL missing port".to_string()))?;
            return Ok(format!("ws://{}:{}", host, port));
        }
        return Err(SdkError::InvalidInput(format!(
            "Unsupported WebSocket URL scheme: {}",
            scheme
        )));
    }
    Ok(format!("ws://{}", url))
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_tcp_target(url: &str) -> Result<String> {
    if let Ok(parsed) = url::Url::parse(url) {
        let host = parsed
            .host_str()
            .ok_or_else(|| SdkError::InvalidInput("TCP URL missing host".to_string()))?;
        let port = parsed.port().or_else(|| match parsed.scheme() {
            "ws" | "http" => Some(80),
            "wss" | "https" => Some(443),
            _ => None,
        });
        let port =
            port.ok_or_else(|| SdkError::InvalidInput("TCP URL missing port".to_string()))?;
        return Ok(format!("{}:{}", host, port));
    }
    Ok(url.to_string())
}

async fn run_io_loop<T>(
    mut io: T,
    mut outgoing_rx: mpsc::Receiver<Vec<u8>>,
    incoming_tx: mpsc::Sender<Vec<u8>>,
    shutdown: Arc<Notify>,
    connected: Arc<AtomicBool>,
) where
    T: AsyncRead + AsyncWrite + Unpin,
{
    let mut read_buffer = vec![0u8; READ_BUFFER_SIZE];

    loop {
        tokio::select! {
            _ = shutdown.notified() => {
                let _ = io.shutdown().await;
                break;
            }
            outbound = outgoing_rx.recv() => {
                match outbound {
                    Some(data) => {
                        if let Err(e) = io.write_all(&data).await {
                            warn!("Transport write error: {}", e);
                            break;
                        }
                        if let Err(e) = io.flush().await {
                            warn!("Transport flush error: {}", e);
                            break;
                        }
                    }
                    None => break,
                }
            }
            read_result = io.read(&mut read_buffer) => {
                match read_result {
                    Ok(0) => break,
                    Ok(n) => {
                        match incoming_tx.try_send(read_buffer[..n].to_vec()) {
                            Ok(()) => {}
                            Err(mpsc::error::TrySendError::Full(_)) => {
                                warn!("Inbound transport buffer full, dropping {} bytes", n);
                            }
                            Err(mpsc::error::TrySendError::Closed(_)) => break,
                        }
                    }
                    Err(e) => {
                        warn!("Transport read error: {}", e);
                        break;
                    }
                }
            }
        }
    }

    connected.store(false, Ordering::SeqCst);
}

#[cfg(not(target_arch = "wasm32"))]
type TransportJoinHandle = tokio::task::JoinHandle<()>;

#[cfg(target_arch = "wasm32")]
type TransportJoinHandle = ();

#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)]
fn spawn_transport_loop<F>(future: F) -> TransportJoinHandle
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    tokio::spawn(future)
}

#[cfg(target_arch = "wasm32")]
#[allow(dead_code)]
fn spawn_transport_loop<F>(future: F) -> TransportJoinHandle
where
    F: std::future::Future<Output = ()> + 'static,
{
    spawn_local(future);
}

/// Transport manager configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransportConfig {
    /// Server URL for connections
    pub server_url: String,

    /// Connection timeout in milliseconds
    pub connection_timeout_ms: u64,

    /// Maximum retry attempts for failed connections
    pub max_retry_attempts: u32,

    /// Initial retry delay in milliseconds (exponential backoff)
    pub initial_retry_delay_ms: u64,

    /// Maximum retry delay in milliseconds
    pub max_retry_delay_ms: u64,

    /// Heartbeat interval in milliseconds
    pub heartbeat_interval_ms: u64,

    /// Enable automatic fallback to alternative transports
    pub enable_fallback: bool,

    /// Preferred transport type (None for automatic selection)
    pub preferred_transport: Option<TransportType>,

    /// Enable debug logging
    pub debug_logging: bool,
}

impl Default for TransportConfig {
    fn default() -> Self {
        Self {
            server_url: "ws://localhost:8081".to_string(),
            connection_timeout_ms: 30000,
            max_retry_attempts: 5,
            initial_retry_delay_ms: 1000,
            max_retry_delay_ms: 30000,
            heartbeat_interval_ms: 30000,
            enable_fallback: true,
            preferred_transport: None,
            debug_logging: false,
        }
    }
}

/// Transport connection state
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransportState {
    /// Transport is disconnected
    Disconnected,
    /// Transport is attempting to connect
    Connecting,
    /// Transport is connected and active
    Connected,
    /// Transport is reconnecting after a failure
    Reconnecting { attempt: u32 },
    /// Transport connection failed
    Failed { reason: String },
}

/// Transport statistics
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransportStats {
    /// Current transport type in use
    pub current_transport: Option<TransportType>,

    /// Current connection state
    pub state: TransportState,

    /// Total bytes sent
    pub bytes_sent: u64,

    /// Total bytes received
    pub bytes_received: u64,

    /// Number of successful connections
    pub successful_connections: u32,

    /// Number of failed connection attempts
    pub failed_connections: u32,

    /// Number of reconnection attempts
    pub reconnect_attempts: u32,

    /// Number of transport fallbacks
    pub fallback_count: u32,

    /// Last connection timestamp
    pub last_connected: Option<i64>,

    /// Last error message
    pub last_error: Option<String>,
}

/// Transport interface for platform-specific implementations
#[async_trait]
pub trait Transport: Send + Sync {
    /// Connects to the server
    async fn connect(&mut self, url: &str, timeout_ms: u64) -> Result<()>;

    /// Sends data over the transport
    async fn send(&mut self, data: &[u8]) -> Result<()>;

    /// Receives data from the transport
    async fn receive(&mut self) -> Result<Vec<u8>>;

    /// Attempts to receive data without blocking.
    ///
    /// Returns `Ok(None)` when no data is currently available.
    async fn try_receive(&mut self) -> Result<Option<Vec<u8>>> {
        self.receive().await.map(Some)
    }

    /// Checks if the transport is connected
    fn is_connected(&self) -> bool;

    /// Gets the transport type
    fn transport_type(&self) -> TransportType;

    /// Closes the transport connection
    async fn close(&mut self) -> Result<()>;

    /// Gets connection information for debugging
    fn connection_info(&self) -> String;
}

/// Transport Manager with automatic selection and resilience
///
/// This manager handles:
/// - Automatic transport selection based on platform capabilities
/// - Connection resilience with exponential backoff retry
/// - Automatic fallback to alternative transports
/// - Connection health monitoring and recovery
///
/// # Platform Support
/// - **Native**: Prefers TCP, falls back to WebSocket
/// - **WASM**: Uses WebSocket only (TCP not available in browsers)
///
/// # Example
/// ```rust,no_run
/// use mp_sdk_core::transport_manager::{TransportManager, TransportConfig};
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let config = TransportConfig::default();
/// let mut manager = TransportManager::new(config).await?;
///
/// // Connect with automatic transport selection
/// manager.connect().await?;
///
/// // Send data
/// manager.send(b"Hello, server!").await?;
///
/// // Receive data
/// let data = manager.receive().await?;
///
/// // Get statistics
/// let stats = manager.get_stats().await;
/// println!("Using transport: {:?}", stats.current_transport);
/// # Ok(())
/// # }
/// ```
pub struct TransportManager {
    /// Configuration
    config: TransportConfig,

    /// Current active transport
    current_transport: Arc<RwLock<Option<Box<dyn Transport>>>>,

    /// Transport statistics
    stats: Arc<RwLock<TransportStats>>,

    /// Platform type
    #[allow(dead_code)]
    platform: PlatformType,

    /// Available transport types for this platform
    available_transports: Vec<TransportType>,
}

impl TransportManager {
    /// Creates a new transport manager
    ///
    /// This method automatically detects the platform and determines
    /// available transport types.
    ///
    /// # Arguments
    /// * `config` - Transport configuration
    ///
    /// # Returns
    /// * `Ok(TransportManager)` - Manager created successfully
    /// * `Err(SdkError)` - Manager creation failed
    ///
    /// # Requirements
    /// Validates: Requirements 7.1, 7.2
    pub async fn new(config: TransportConfig) -> Result<Self> {
        let platform = get_current_platform();

        info!("Creating TransportManager for platform: {:?}", platform);

        // Determine available transports for this platform
        let available_transports = Self::get_available_transports(&platform);

        if available_transports.is_empty() {
            return Err(SdkError::InternalError(
                "No transports available for this platform".to_string(),
            ));
        }

        info!("Available transports: {:?}", available_transports);

        let stats = Arc::new(RwLock::new(TransportStats {
            current_transport: None,
            state: TransportState::Disconnected,
            bytes_sent: 0,
            bytes_received: 0,
            successful_connections: 0,
            failed_connections: 0,
            reconnect_attempts: 0,
            fallback_count: 0,
            last_connected: None,
            last_error: None,
        }));

        Ok(Self {
            config,
            current_transport: Arc::new(RwLock::new(None)),
            stats,
            platform,
            available_transports,
        })
    }

    /// Gets available transports for a platform
    fn get_available_transports(platform: &PlatformType) -> Vec<TransportType> {
        match platform {
            PlatformType::Native => {
                // Native supports both TCP and WebSocket
                vec![TransportType::Tcp, TransportType::WebSocket]
            }
            PlatformType::Wasm => {
                // WASM only supports WebSocket
                vec![TransportType::WebSocket]
            }
        }
    }

    /// Selects the best transport type based on configuration and platform
    #[allow(dead_code)]
    fn select_transport_type(&self) -> TransportType {
        // If preferred transport is specified and supported, use it
        if let Some(preferred) = &self.config.preferred_transport {
            if is_transport_supported(preferred.clone()) {
                debug!("Using preferred transport: {:?}", preferred);
                return preferred.clone();
            } else {
                warn!(
                    "Preferred transport {:?} not supported on this platform",
                    preferred
                );
            }
        }

        // Otherwise, use the first available transport (platform default)
        let selected = self.available_transports[0].clone();
        debug!("Auto-selected transport: {:?}", selected);
        selected
    }

    /// Creates a transport instance for the given type
    async fn create_transport(&self, transport_type: TransportType) -> Result<Box<dyn Transport>> {
        debug!("Creating transport: {:?}", transport_type);

        match transport_type {
            TransportType::Tcp => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    Ok(Box::new(TcpTransport::new()))
                }
                #[cfg(target_arch = "wasm32")]
                {
                    Err(SdkError::InternalError(
                        "TCP transport not available on WASM platform".to_string(),
                    ))
                }
            }
            TransportType::WebSocket => Ok(Box::new(WebSocketTransport::new())),
        }
    }

    /// Connects to the server with automatic transport selection
    ///
    /// This method:
    /// 1. Selects the best transport based on platform and configuration
    /// 2. Attempts to connect with retry logic
    /// 3. Falls back to alternative transports if enabled
    ///
    /// # Returns
    /// * `Ok(())` - Connection established successfully
    /// * `Err(SdkError)` - All connection attempts failed
    ///
    /// # Requirements
    /// Validates: Requirements 7.1, 7.2, 7.4
    pub async fn connect(&mut self) -> Result<()> {
        info!("Connecting to server: {}", self.config.server_url);

        // Update state
        self.update_state(TransportState::Connecting).await;

        // Build transport priority list
        let mut transports_to_try = Vec::new();

        // If preferred transport is specified and supported, try it first
        if let Some(preferred) = &self.config.preferred_transport {
            if is_transport_supported(preferred.clone()) {
                transports_to_try.push(preferred.clone());

                // Add other transports for fallback
                for transport in &self.available_transports {
                    if transport != preferred {
                        transports_to_try.push(transport.clone());
                    }
                }
            } else {
                // Preferred not supported, use default order
                transports_to_try = self.available_transports.clone();
            }
        } else {
            // No preference, use default order
            transports_to_try = self.available_transports.clone();
        }

        let enable_fallback = self.config.enable_fallback;

        // Try each transport in priority order
        for (index, transport_type) in transports_to_try.iter().enumerate() {
            debug!("Attempting connection with transport: {:?}", transport_type);

            match self
                .try_connect_with_transport(transport_type.clone())
                .await
            {
                Ok(()) => {
                    info!("Successfully connected using {:?}", transport_type);
                    return Ok(());
                }
                Err(e) => {
                    warn!("Failed to connect with {:?}: {}", transport_type, e);

                    // Update stats
                    {
                        let mut stats = self.stats.write().await;
                        stats.failed_connections += 1;
                        stats.last_error = Some(e.to_string());
                    }

                    // If fallback is disabled or this is the last transport, fail
                    if !enable_fallback || index == transports_to_try.len() - 1 {
                        self.update_state(TransportState::Failed {
                            reason: format!("All transports failed: {}", e),
                        })
                        .await;
                        return Err(e);
                    }

                    // Otherwise, try next transport
                    {
                        let mut stats = self.stats.write().await;
                        stats.fallback_count += 1;
                    }
                    info!("Falling back to next transport");
                }
            }
        }

        Err(SdkError::ConnectionError(
            "Failed to connect with any available transport".to_string(),
        ))
    }

    /// Attempts to connect with a specific transport type with retry logic
    async fn try_connect_with_transport(&mut self, transport_type: TransportType) -> Result<()> {
        let mut retry_delay = self
            .config
            .initial_retry_delay_ms
            .min(self.config.max_retry_delay_ms);

        for attempt in 0..self.config.max_retry_attempts {
            if attempt > 0 {
                debug!("Retry attempt {} for {:?}", attempt + 1, transport_type);
                self.update_state(TransportState::Reconnecting {
                    attempt: attempt + 1,
                })
                .await;

                // Exponential backoff
                sleep(Duration::from_millis(retry_delay)).await;
                retry_delay = retry_delay
                    .saturating_mul(2)
                    .min(self.config.max_retry_delay_ms);

                // Update stats
                {
                    let mut stats = self.stats.write().await;
                    stats.reconnect_attempts += 1;
                }
            }

            // Create transport
            let mut transport = self.create_transport(transport_type.clone()).await?;

            // Attempt connection with timeout
            let connect_result = timeout(
                Duration::from_millis(self.config.connection_timeout_ms),
                transport.connect(&self.config.server_url, self.config.connection_timeout_ms),
            )
            .await;

            match connect_result {
                Ok(Ok(())) => {
                    // Connection successful
                    info!("Transport {:?} connected successfully", transport_type);

                    // Store the transport
                    {
                        let mut current = self.current_transport.write().await;
                        *current = Some(transport);
                    }

                    // Update stats
                    {
                        let mut stats = self.stats.write().await;
                        stats.current_transport = Some(transport_type);
                        stats.state = TransportState::Connected;
                        stats.successful_connections += 1;
                        stats.last_connected = Some(crate::time::utc_now().timestamp_millis());
                        stats.last_error = None;
                    }

                    self.update_state(TransportState::Connected).await;
                    return Ok(());
                }
                Ok(Err(e)) => {
                    warn!("Connection attempt {} failed: {}", attempt + 1, e);
                    if attempt == self.config.max_retry_attempts - 1 {
                        return Err(e);
                    }
                }
                Err(_) => {
                    warn!("Connection attempt {} timed out", attempt + 1);
                    if attempt == self.config.max_retry_attempts - 1 {
                        return Err(SdkError::ConnectionError("Connection timeout".to_string()));
                    }
                }
            }
        }

        Err(SdkError::ConnectionError(format!(
            "Failed to connect after {} attempts",
            self.config.max_retry_attempts
        )))
    }

    /// Sends data over the current transport
    ///
    /// # Arguments
    /// * `data` - Data to send
    ///
    /// # Returns
    /// * `Ok(())` - Data sent successfully
    /// * `Err(SdkError)` - Send failed
    pub async fn send(&mut self, data: &[u8]) -> Result<()> {
        #[cfg(target_arch = "wasm32")]
        info!("tm.send start bytes={}", data.len());
        let mut transport = self.current_transport.write().await;
        #[cfg(target_arch = "wasm32")]
        info!("tm.send got transport lock");

        if let Some(ref mut t) = *transport {
            if !t.is_connected() {
                return Err(SdkError::NotConnected(
                    "Transport not connected".to_string(),
                ));
            }

            #[cfg(target_arch = "wasm32")]
            info!("tm.send calling transport.send");
            let result = t.send(data).await;
            #[cfg(target_arch = "wasm32")]
            info!("tm.send transport.send done: {}", result.is_ok());

            if result.is_ok() {
                // Update stats
                let mut stats = self.stats.write().await;
                stats.bytes_sent += data.len() as u64;
            } else {
                // Connection may have failed
                warn!("Send failed, connection may be lost");
                self.update_state(TransportState::Failed {
                    reason: "Send failed".to_string(),
                })
                .await;
            }

            result
        } else {
            Err(SdkError::NotConnected("No transport available".to_string()))
        }
    }

    /// Receives data from the current transport
    ///
    /// # Returns
    /// * `Ok(Vec<u8>)` - Received data
    /// * `Err(SdkError)` - Receive failed
    pub async fn receive(&mut self) -> Result<Vec<u8>> {
        let mut transport = self.current_transport.write().await;
        #[cfg(target_arch = "wasm32")]
        info!("tm.send got transport lock");

        if let Some(ref mut t) = *transport {
            let result = t.receive().await;

            if let Ok(ref data) = result {
                // Update stats
                let mut stats = self.stats.write().await;
                stats.bytes_received += data.len() as u64;
            } else {
                // Connection may have failed
                warn!("Receive failed, connection may be lost");
                self.update_state(TransportState::Failed {
                    reason: "Receive failed".to_string(),
                })
                .await;
            }

            result
        } else {
            Err(SdkError::NotConnected("No transport available".to_string()))
        }
    }

    /// Attempts to receive data from the current transport without blocking.
    pub async fn try_receive(&mut self) -> Result<Option<Vec<u8>>> {
        let mut transport = self.current_transport.write().await;

        if let Some(ref mut t) = *transport {
            let result = t.try_receive().await;

            match result {
                Ok(Some(data)) => {
                    let mut stats = self.stats.write().await;
                    stats.bytes_received += data.len() as u64;
                    Ok(Some(data))
                }
                Ok(None) => Ok(None),
                Err(e) => {
                    warn!("Receive failed, connection may be lost");
                    self.update_state(TransportState::Failed {
                        reason: "Receive failed".to_string(),
                    })
                    .await;
                    Err(e)
                }
            }
        } else {
            Err(SdkError::NotConnected("No transport available".to_string()))
        }
    }

    /// Disconnects the current transport and resets the state after a failed open.
    ///
    /// # Returns
    /// * `Ok(())` - Disconnection successful
    /// * `Err(SdkError)` - Disconnection failed
    pub async fn disconnect(&mut self) -> Result<()> {
        info!("Disconnecting transport");

        let transport = {
            let mut transport = self.current_transport.write().await;
            let mut stats = self.stats.write().await;
            stats.state = TransportState::Disconnected;
            stats.current_transport = None;
            transport.take()
        };
        match transport {
            Some(mut active) => active.close().await,
            None => Ok(()),
        }
    }

    /// Checks if the transport is connected
    ///
    /// # Returns
    /// `true` if connected, `false` otherwise
    pub async fn is_connected(&self) -> bool {
        let transport = self.current_transport.read().await;

        if let Some(ref t) = *transport {
            t.is_connected()
        } else {
            false
        }
    }

    /// Gets the current transport type
    ///
    /// # Returns
    /// The current transport type, or None if not connected
    pub async fn get_current_transport(&self) -> Option<TransportType> {
        let stats = self.stats.read().await;
        stats.current_transport.clone()
    }

    /// Gets transport statistics
    ///
    /// # Returns
    /// Current transport statistics
    pub async fn get_stats(&self) -> TransportStats {
        let stats = self.stats.read().await;
        stats.clone()
    }

    /// Gets the current transport state
    ///
    /// # Returns
    /// Current transport state
    pub async fn get_state(&self) -> TransportState {
        let stats = self.stats.read().await;
        stats.state.clone()
    }

    /// Returns the configured endpoint for this transport.
    pub(crate) fn server_url(&self) -> &str {
        &self.config.server_url
    }

    /// Updates the transport state
    async fn update_state(&self, new_state: TransportState) {
        let mut stats = self.stats.write().await;
        stats.state = new_state;
    }

    /// Gets connection information for debugging
    ///
    /// # Returns
    /// Connection information string
    pub async fn get_connection_info(&self) -> String {
        let transport = self.current_transport.read().await;

        if let Some(ref t) = *transport {
            t.connection_info()
        } else {
            "No transport connected".to_string()
        }
    }
}

// ============================================================================
// Transport Implementations (built from client-style TCP/WS streams)
// ============================================================================

struct ChannelTransport {
    connected: Arc<AtomicBool>,
    connection_info: String,
    outgoing_tx: Option<mpsc::Sender<Vec<u8>>>,
    incoming_rx: Option<Arc<Mutex<mpsc::Receiver<Vec<u8>>>>>,
    shutdown: Option<Arc<Notify>>,
    join_handle: Option<TransportJoinHandle>,
}

impl ChannelTransport {
    fn new() -> Self {
        Self {
            connected: Arc::new(AtomicBool::new(false)),
            connection_info: String::new(),
            outgoing_tx: None,
            incoming_rx: None,
            shutdown: None,
            join_handle: None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[allow(dead_code)]
    async fn start<T>(&mut self, stream: T, info: String)
    where
        T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        self.start_inner(stream, info).await;
    }

    #[cfg(target_arch = "wasm32")]
    #[allow(dead_code)]
    async fn start<T>(&mut self, stream: T, info: String)
    where
        T: AsyncRead + AsyncWrite + Unpin + 'static,
    {
        self.start_inner(stream, info).await;
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[allow(dead_code)]
    async fn start_inner<T>(&mut self, stream: T, info: String)
    where
        T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (outgoing_tx, outgoing_rx) = mpsc::channel(CHANNEL_CAPACITY);
        let (incoming_tx, incoming_rx) = mpsc::channel(CHANNEL_CAPACITY);
        let shutdown = Arc::new(Notify::new());

        let connected = self.connected.clone();
        connected.store(true, Ordering::SeqCst);

        let loop_task = run_io_loop(
            stream,
            outgoing_rx,
            incoming_tx,
            shutdown.clone(),
            connected.clone(),
        );
        let join_handle = spawn_transport_loop(loop_task);

        self.outgoing_tx = Some(outgoing_tx);
        self.incoming_rx = Some(Arc::new(Mutex::new(incoming_rx)));
        self.shutdown = Some(shutdown);
        self.join_handle = Some(join_handle);
        self.connection_info = info;
    }

    #[cfg(target_arch = "wasm32")]
    #[allow(dead_code)]
    async fn start_inner<T>(&mut self, stream: T, info: String)
    where
        T: AsyncRead + AsyncWrite + Unpin + 'static,
    {
        let (outgoing_tx, outgoing_rx) = mpsc::channel(CHANNEL_CAPACITY);
        let (incoming_tx, incoming_rx) = mpsc::channel(CHANNEL_CAPACITY);
        let shutdown = Arc::new(Notify::new());

        let connected = self.connected.clone();
        connected.store(true, Ordering::SeqCst);

        let loop_task = run_io_loop(
            stream,
            outgoing_rx,
            incoming_tx,
            shutdown.clone(),
            connected.clone(),
        );
        let join_handle = spawn_transport_loop(loop_task);

        self.outgoing_tx = Some(outgoing_tx);
        self.incoming_rx = Some(Arc::new(Mutex::new(incoming_rx)));
        self.shutdown = Some(shutdown);
        self.join_handle = Some(join_handle);
        self.connection_info = info;
    }

    #[cfg(target_arch = "wasm32")]
    async fn start_wasm_websocket(&mut self, ws_url: String, info: String) -> Result<()> {
        let (outgoing_tx, outgoing_rx) = mpsc::channel(CHANNEL_CAPACITY);
        let (incoming_tx, incoming_rx) = mpsc::channel(CHANNEL_CAPACITY);
        let shutdown = Arc::new(Notify::new());
        let (mut ready_tx, ready_rx) = oneshot::channel::<Result<()>>();

        let connected = self.connected.clone();
        connected.store(false, Ordering::SeqCst);

        let shutdown_for_loop = shutdown.clone();
        let connected_for_loop = connected.clone();

        spawn_local(async move {
            let opening = tokio::select! {
                biased;
                // A timeout or caller cancellation drops the receiver. Dropping the
                // handshake future also closes the underlying browser socket.
                _ = ready_tx.closed() => return,
                result = transport::WasmWsNetStream::connect(ws_url.as_str()) => result,
            };
            match opening {
                Ok(stream) => {
                    if ready_tx.send(Ok(())).is_err() {
                        return;
                    }
                    connected_for_loop.store(true, Ordering::SeqCst);
                    run_io_loop(
                        stream,
                        outgoing_rx,
                        incoming_tx,
                        shutdown_for_loop,
                        connected_for_loop,
                    )
                    .await;
                }
                Err(err) => {
                    connected_for_loop.store(false, Ordering::SeqCst);
                    let _ = ready_tx.send(Err(err));
                }
            }
        });

        match ready_rx.await {
            Ok(Ok(())) => {
                self.outgoing_tx = Some(outgoing_tx);
                self.incoming_rx = Some(Arc::new(Mutex::new(incoming_rx)));
                self.shutdown = Some(shutdown);
                self.join_handle = None;
                self.connection_info = info;
                Ok(())
            }
            Ok(Err(err)) => Err(err),
            Err(_) => Err(SdkError::ConnectionError(
                "WASM WebSocket connect task cancelled".to_string(),
            )),
        }
    }

    async fn send(&mut self, data: &[u8]) -> Result<()> {
        #[cfg(target_arch = "wasm32")]
        info!("channel.send start bytes={}", data.len());
        if !self.connected.load(Ordering::SeqCst) {
            return Err(SdkError::NotConnected(
                "Transport not connected".to_string(),
            ));
        }

        let tx = self
            .outgoing_tx
            .as_ref()
            .ok_or_else(|| SdkError::NotConnected("Transport not connected".to_string()))?;

        tx.send(data.to_vec()).await.map_err(|_| {
            self.connected.store(false, Ordering::SeqCst);
            SdkError::ConnectionError("Send channel closed".to_string())
        })
    }

    async fn receive(&mut self) -> Result<Vec<u8>> {
        // The peer can close after queuing a final response. Drain the channel first.
        let rx = self
            .incoming_rx
            .as_ref()
            .ok_or_else(|| SdkError::NotConnected("Transport not connected".to_string()))?;
        let mut guard = rx.lock().await;
        match guard.recv().await {
            Some(data) => Ok(data),
            None => {
                self.connected.store(false, Ordering::SeqCst);
                Err(SdkError::ConnectionError("Connection closed".to_string()))
            }
        }
    }

    async fn try_receive(&mut self) -> Result<Option<Vec<u8>>> {
        let rx = self
            .incoming_rx
            .as_ref()
            .ok_or_else(|| SdkError::NotConnected("Transport not connected".to_string()))?;
        let mut guard = rx.lock().await;
        match guard.try_recv() {
            Ok(data) => Ok(Some(data)),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty) => Ok(None),
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                self.connected.store(false, Ordering::SeqCst);
                Err(SdkError::ConnectionError("Connection closed".to_string()))
            }
        }
    }

    async fn close(&mut self) {
        self.connected.store(false, Ordering::SeqCst);
        if let Some(shutdown) = &self.shutdown {
            shutdown.notify_waiters();
        }
        self.outgoing_tx = None;
        self.incoming_rx = None;
        self.shutdown = None;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.await;
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.join_handle = None;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub struct TcpTransport {
    inner: ChannelTransport,
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for TcpTransport {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl TcpTransport {
    pub fn new() -> Self {
        Self {
            inner: ChannelTransport::new(),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl Transport for TcpTransport {
    async fn connect(&mut self, url: &str, _timeout_ms: u64) -> Result<()> {
        let target = parse_tcp_target(url)?;
        let stream = transport::TcpNetStream::connect(target.as_str()).await?;
        self.inner
            .start(stream, format!("TCP connection to {}", target))
            .await;
        Ok(())
    }

    async fn send(&mut self, data: &[u8]) -> Result<()> {
        self.inner.send(data).await
    }

    async fn receive(&mut self) -> Result<Vec<u8>> {
        self.inner.receive().await
    }

    async fn try_receive(&mut self) -> Result<Option<Vec<u8>>> {
        self.inner.try_receive().await
    }

    fn is_connected(&self) -> bool {
        self.inner.connected.load(Ordering::SeqCst)
    }

    fn transport_type(&self) -> TransportType {
        TransportType::Tcp
    }

    async fn close(&mut self) -> Result<()> {
        self.inner.close().await;
        Ok(())
    }

    fn connection_info(&self) -> String {
        self.inner.connection_info.clone()
    }
}

/// WebSocket bearer of wire2 frames (credentials travel in the wire2 msg3, never in text frames).
pub struct WebSocketTransport {
    inner: ChannelTransport,
}

impl Default for WebSocketTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl WebSocketTransport {
    pub fn new() -> Self {
        Self {
            inner: ChannelTransport::new(),
        }
    }
}

#[async_trait]
impl Transport for WebSocketTransport {
    async fn connect(&mut self, url: &str, _timeout_ms: u64) -> Result<()> {
        let ws_url = normalize_ws_url(url)?;

        #[cfg(not(target_arch = "wasm32"))]
        let stream = {
            let stream = transport::WsNativeNetStream::connect(ws_url.as_str()).await?;
            stream
        };

        #[cfg(target_arch = "wasm32")]
        self.inner
            .start_wasm_websocket(
                ws_url.clone(),
                format!("WebSocket connection to {}", ws_url),
            )
            .await?;

        #[cfg(not(target_arch = "wasm32"))]
        self.inner
            .start(stream, format!("WebSocket connection to {}", ws_url))
            .await;
        Ok(())
    }

    async fn send(&mut self, data: &[u8]) -> Result<()> {
        self.inner.send(data).await
    }

    async fn receive(&mut self) -> Result<Vec<u8>> {
        self.inner.receive().await
    }

    async fn try_receive(&mut self) -> Result<Option<Vec<u8>>> {
        self.inner.try_receive().await
    }

    fn is_connected(&self) -> bool {
        self.inner.connected.load(Ordering::SeqCst)
    }

    fn transport_type(&self) -> TransportType {
        TransportType::WebSocket
    }

    async fn close(&mut self) -> Result<()> {
        self.inner.close().await;
        Ok(())
    }

    fn connection_info(&self) -> String {
        self.inner.connection_info.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    use tokio::net::TcpListener;

    #[cfg(not(target_arch = "wasm32"))]
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[cfg(not(target_arch = "wasm32"))]
    use tokio_tungstenite::accept_async;

    #[cfg(not(target_arch = "wasm32"))]
    use tokio_tungstenite::tungstenite::Message;

    #[cfg(not(target_arch = "wasm32"))]
    use futures::{SinkExt, StreamExt};

    #[cfg(not(target_arch = "wasm32"))]
    async fn start_tcp_echo_server() -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                loop {
                    match stream.read(&mut buf).await {
                        Ok(0) => break,
                        Ok(n) => {
                            let _ = stream.write_all(&buf[..n]).await;
                        }
                        Err(_) => break,
                    }
                }
            }
        });
        (addr, handle)
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn start_ws_echo_server() -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("ws://{}", addr);
        let handle = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                let mut ws = accept_async(stream).await.unwrap();
                while let Some(msg) = ws.next().await {
                    match msg {
                        Ok(Message::Binary(data)) => {
                            let _ = ws.send(Message::Binary(data)).await;
                        }
                        Ok(Message::Text(text)) => {
                            let _ = ws.send(Message::Text(text)).await;
                        }
                        Ok(Message::Close(_)) => break,
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
            }
        });
        (url, handle)
    }

    #[tokio::test]
    async fn test_transport_config_default() {
        let config = TransportConfig::default();

        assert_eq!(config.server_url, "ws://localhost:8081");
        assert_eq!(config.connection_timeout_ms, 30000);
        assert_eq!(config.max_retry_attempts, 5);
        assert_eq!(config.initial_retry_delay_ms, 1000);
        assert_eq!(config.max_retry_delay_ms, 30000);
        assert_eq!(config.heartbeat_interval_ms, 30000);
        assert!(config.enable_fallback);
        assert!(config.preferred_transport.is_none());
        assert!(!config.debug_logging);
    }

    /// Reads every queued frame from a peer that closed before the next poll.
    #[tokio::test]
    async fn receives_buffered_frames_after_peer_close() {
        let mut manager = TransportManager::new(TransportConfig::default())
            .await
            .unwrap();
        let mut websocket = WebSocketTransport::new();
        let (tx, rx) = mpsc::channel(2);
        tx.send(vec![1]).await.unwrap();
        tx.send(vec![2]).await.unwrap();
        drop(tx);
        websocket.inner.incoming_rx = Some(Arc::new(Mutex::new(rx)));
        assert!(!websocket.is_connected());
        *manager.current_transport.write().await = Some(Box::new(websocket));

        assert_eq!(manager.try_receive().await.unwrap(), Some(vec![1]));
        assert_eq!(manager.receive().await.unwrap(), vec![2]);
        assert!(manager.try_receive().await.is_err());
        assert_eq!(manager.get_stats().await.bytes_received, 2);
    }

    #[tokio::test]
    async fn test_transport_manager_creation() {
        let config = TransportConfig::default();
        let manager = TransportManager::new(config).await;

        assert!(manager.is_ok());

        let manager = manager.unwrap();

        #[cfg(target_arch = "wasm32")]
        {
            assert_eq!(manager.platform, PlatformType::Wasm);
            assert_eq!(manager.available_transports.len(), 1);
            assert_eq!(manager.available_transports[0], TransportType::WebSocket);
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            assert_eq!(manager.platform, PlatformType::Native);
            assert_eq!(manager.available_transports.len(), 2);
            assert_eq!(manager.available_transports[0], TransportType::Tcp);
            assert_eq!(manager.available_transports[1], TransportType::WebSocket);
        }
    }

    #[tokio::test]
    async fn test_transport_manager_initial_state() {
        let config = TransportConfig::default();
        let manager = TransportManager::new(config).await.unwrap();

        let state = manager.get_state().await;
        assert_eq!(state, TransportState::Disconnected);

        let is_connected = manager.is_connected().await;
        assert!(!is_connected);

        let current_transport = manager.get_current_transport().await;
        assert!(current_transport.is_none());
    }

    #[tokio::test]
    async fn test_transport_manager_stats() {
        let config = TransportConfig::default();
        let manager = TransportManager::new(config).await.unwrap();

        let stats = manager.get_stats().await;

        assert!(stats.current_transport.is_none());
        assert_eq!(stats.state, TransportState::Disconnected);
        assert_eq!(stats.bytes_sent, 0);
        assert_eq!(stats.bytes_received, 0);
        assert_eq!(stats.successful_connections, 0);
        assert_eq!(stats.failed_connections, 0);
        assert_eq!(stats.reconnect_attempts, 0);
        assert_eq!(stats.fallback_count, 0);
        assert!(stats.last_connected.is_none());
        assert!(stats.last_error.is_none());
    }

    #[tokio::test]
    async fn test_transport_selection_with_preference() {
        let mut config = TransportConfig::default();
        config.preferred_transport = Some(TransportType::WebSocket);

        let manager = TransportManager::new(config).await.unwrap();
        let selected = manager.select_transport_type();

        assert_eq!(selected, TransportType::WebSocket);
    }

    #[tokio::test]
    async fn test_transport_selection_auto() {
        let config = TransportConfig::default();
        let manager = TransportManager::new(config).await.unwrap();
        let selected = manager.select_transport_type();

        // Should select the first available transport
        #[cfg(target_arch = "wasm32")]
        assert_eq!(selected, TransportType::WebSocket);

        #[cfg(not(target_arch = "wasm32"))]
        assert_eq!(selected, TransportType::Tcp);
    }

    #[tokio::test]
    async fn test_websocket_transport_creation() {
        let transport = WebSocketTransport::new();

        assert!(!transport.is_connected());
        assert_eq!(transport.transport_type(), TransportType::WebSocket);
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn test_websocket_transport_connect() {
        let mut transport = WebSocketTransport::new();

        let (url, _handle) = start_ws_echo_server().await;
        let result = transport.connect(url.as_str(), 30000).await;
        assert!(result.is_ok());
        assert!(transport.is_connected());

        let info = transport.connection_info();
        assert!(info.contains("WebSocket"));
        assert!(info.contains("ws://"));
    }

    #[tokio::test]
    async fn test_websocket_transport_send_without_connect() {
        let mut transport = WebSocketTransport::new();

        let result = transport.send(b"test data").await;
        assert!(result.is_err());

        match result {
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::NotConnected(_),
                ..
            }) => {}
            _ => panic!("Expected NotConnected error"),
        }
    }

    #[tokio::test]
    async fn test_websocket_transport_receive_without_connect() {
        let mut transport = WebSocketTransport::new();

        let result = transport.receive().await;
        assert!(result.is_err());

        match result {
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::NotConnected(_),
                ..
            }) => {}
            _ => panic!("Expected NotConnected error"),
        }
    }

    #[tokio::test]
    async fn test_channel_transport_try_receive_empty_returns_none() {
        let mut transport = ChannelTransport::new();
        transport.connected.store(true, Ordering::SeqCst);
        let (_tx, rx) = mpsc::channel(CHANNEL_CAPACITY);
        transport.incoming_rx = Some(Arc::new(Mutex::new(rx)));

        let result = transport.try_receive().await.unwrap();
        assert!(result.is_none());
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn test_websocket_transport_close() {
        let mut transport = WebSocketTransport::new();

        let (url, _handle) = start_ws_echo_server().await;
        transport.connect(url.as_str(), 30000).await.unwrap();
        assert!(transport.is_connected());

        let result = transport.close().await;
        assert!(result.is_ok());
        assert!(!transport.is_connected());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_tcp_transport_creation() {
        let transport = TcpTransport::new();

        assert!(!transport.is_connected());
        assert_eq!(transport.transport_type(), TransportType::Tcp);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_tcp_transport_connect() {
        let mut transport = TcpTransport::new();

        let (addr, _handle) = start_tcp_echo_server().await;
        let result = transport.connect(&format!("tcp://{}", addr), 30000).await;
        assert!(result.is_ok());
        assert!(transport.is_connected());

        let info = transport.connection_info();
        assert!(info.contains("TCP"));
        assert!(info.contains(&addr.to_string()));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_tcp_transport_send_without_connect() {
        let mut transport = TcpTransport::new();

        let result = transport.send(b"test data").await;
        assert!(result.is_err());

        match result {
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::NotConnected(_),
                ..
            }) => {}
            _ => panic!("Expected NotConnected error"),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_tcp_transport_close() {
        let mut transport = TcpTransport::new();

        let (addr, _handle) = start_tcp_echo_server().await;
        transport
            .connect(&format!("tcp://{}", addr), 30000)
            .await
            .unwrap();
        assert!(transport.is_connected());

        let result = transport.close().await;
        assert!(result.is_ok());
        assert!(!transport.is_connected());
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn test_transport_manager_connect() {
        let (addr, _handle) = start_tcp_echo_server().await;
        let mut config = TransportConfig::default();
        config.server_url = format!("tcp://{}", addr);
        config.preferred_transport = Some(TransportType::Tcp);
        let mut manager = TransportManager::new(config).await.unwrap();

        let result = manager.connect().await;
        assert!(result.is_ok());

        assert!(manager.is_connected().await);

        let state = manager.get_state().await;
        assert_eq!(state, TransportState::Connected);

        let current_transport = manager.get_current_transport().await;
        assert!(current_transport.is_some());
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn test_transport_manager_disconnect() {
        let (addr, _handle) = start_tcp_echo_server().await;
        let mut config = TransportConfig::default();
        config.server_url = format!("tcp://{}", addr);
        config.preferred_transport = Some(TransportType::Tcp);
        let mut manager = TransportManager::new(config).await.unwrap();

        manager.connect().await.unwrap();
        assert!(manager.is_connected().await);

        let result = manager.disconnect().await;
        assert!(result.is_ok());

        assert!(!manager.is_connected().await);

        let state = manager.get_state().await;
        assert_eq!(state, TransportState::Disconnected);
    }

    #[tokio::test]
    async fn test_transport_manager_send_without_connect() {
        let config = TransportConfig::default();
        let mut manager = TransportManager::new(config).await.unwrap();

        let result = manager.send(b"test data").await;
        assert!(result.is_err());

        match result {
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::NotConnected(_),
                ..
            }) => {}
            _ => panic!("Expected NotConnected error"),
        }
    }

    #[tokio::test]
    async fn test_transport_manager_receive_without_connect() {
        let config = TransportConfig::default();
        let mut manager = TransportManager::new(config).await.unwrap();

        let result = manager.receive().await;
        assert!(result.is_err());

        match result {
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::NotConnected(_),
                ..
            }) => {}
            _ => panic!("Expected NotConnected error"),
        }
    }

    #[tokio::test]
    async fn test_transport_manager_try_receive_without_connect() {
        let config = TransportConfig::default();
        let mut manager = TransportManager::new(config).await.unwrap();

        let result = manager.try_receive().await;
        assert!(result.is_err());

        match result {
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::NotConnected(_),
                ..
            }) => {}
            _ => panic!("Expected NotConnected error"),
        }
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn test_transport_manager_send_after_connect() {
        let (addr, _handle) = start_tcp_echo_server().await;
        let mut config = TransportConfig::default();
        config.server_url = format!("tcp://{}", addr);
        config.preferred_transport = Some(TransportType::Tcp);
        let mut manager = TransportManager::new(config).await.unwrap();

        manager.connect().await.unwrap();

        let result = manager.send(b"test data").await;
        assert!(result.is_ok());

        // Check stats updated
        let stats = manager.get_stats().await;
        assert_eq!(stats.bytes_sent, 9); // "test data" is 9 bytes
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn test_transport_manager_connection_info() {
        let (addr, _handle) = start_tcp_echo_server().await;
        let mut config = TransportConfig::default();
        config.server_url = format!("tcp://{}", addr);
        config.preferred_transport = Some(TransportType::Tcp);
        let mut manager = TransportManager::new(config).await.unwrap();

        let info_before = manager.get_connection_info().await;
        assert_eq!(info_before, "No transport connected");

        manager.connect().await.unwrap();

        let info_after = manager.get_connection_info().await;
        assert!(info_after.contains("connection"));
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn test_transport_state_transitions() {
        let (addr, _handle) = start_tcp_echo_server().await;
        let mut config = TransportConfig::default();
        config.server_url = format!("tcp://{}", addr);
        config.preferred_transport = Some(TransportType::Tcp);
        let mut manager = TransportManager::new(config).await.unwrap();

        // Initial state
        assert_eq!(manager.get_state().await, TransportState::Disconnected);

        // Connect
        manager.connect().await.unwrap();
        assert_eq!(manager.get_state().await, TransportState::Connected);

        // Disconnect
        manager.disconnect().await.unwrap();
        assert_eq!(manager.get_state().await, TransportState::Disconnected);
    }
}
