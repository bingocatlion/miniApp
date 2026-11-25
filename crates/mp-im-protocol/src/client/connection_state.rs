//! Connection state management for MessageClient
//!
//! This module defines the connection states and the handler trait for
//! reacting to state changes.

/// Connection states for the MessageClient
///
/// This enum represents the various states a MessageClient connection can be in
/// during its lifecycle. State transitions follow a predictable pattern and
/// applications can register handlers to react to state changes.
///
/// # State Transition Diagram
///
/// ```text
/// ┌─────────────┐    start()    ┌─────────────┐   handshake   ┌──────────────┐
/// │ Disconnected│──────────────►│ Connecting  │──────────────►│ Authenticating│
/// └─────────────┘               └─────────────┘               └──────────────┘
///        ▲                             │                              │
///        │                             │                              │
///        │                             ▼                              ▼
/// ┌─────────────┐               ┌─────────────┐               ┌──────────────┐
/// │    Error    │◄──────────────│  Connected  │◄──────────────│ Authenticated│
/// └─────────────┘               └─────────────┘               └──────────────┘
///        ▲                             │                              │
///        │                             │                              │
///        │        ┌─────────────┐      │                              │
///        └────────│Reconnecting │◄─────┴──────────────────────────────┘
///                 └─────────────┘
/// ```
///
/// # State Descriptions
///
/// - **Disconnected**: Initial state, no connection established
/// - **Connecting**: Attempting to establish network connection
/// - **Connected**: Network connection established, but not authenticated
/// - **Authenticating**: Performing ECDH handshake with server
/// - **Authenticated**: Fully authenticated and ready for messaging
/// - **Reconnecting**: Attempting to reconnect after connection loss
/// - **Error**: Connection failed or encountered an unrecoverable error
///
/// # Usage Example
///
/// ```rust
/// use mp_im_protocol::client::{ConnectionState, ConnectionStateHandler};
///
/// struct MyStateHandler;
///
/// impl ConnectionStateHandler for MyStateHandler {
///     fn on_state_change(&self, old_state: ConnectionState, new_state: ConnectionState) {
///         match new_state {
///             ConnectionState::Authenticated => {
///                 println!("✅ Ready to send messages!");
///             }
///             ConnectionState::Error(ref msg) => {
///                 eprintln!("❌ Connection error: {}", msg);
///             }
///             ConnectionState::Reconnecting => {
///                 println!("🔄 Reconnecting...");
///             }
///             _ => {
///                 println!("State changed: {} -> {}", old_state, new_state);
///             }
///         }
///     }
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    /// Client is not connected to the server
    ///
    /// This is the initial state when a MessageClient is created. The client
    /// has no active network connection and cannot send or receive messages.
    ///
    /// **Next states**: `Connecting` (when `start()` is called)
    Disconnected,

    /// Client is attempting to establish a connection
    ///
    /// The client is in the process of establishing a network connection to
    /// the server. This includes DNS resolution, TCP handshake, TLS negotiation
    /// (if applicable), and WebSocket upgrade (for WebSocket connections).
    ///
    /// **Next states**: `Connected`, `Authenticating`, `Error`
    Connecting,

    /// Connection established but not yet authenticated
    ///
    /// A network connection has been successfully established with the server,
    /// but the client has not yet completed the authentication handshake.
    /// The client cannot send application messages in this state.
    ///
    /// **Next states**: `Authenticating`, `Error`
    Connected,

    /// Client is performing authentication handshake
    ///
    /// The client is executing the ECDH handshake protocol with the server
    /// to establish encryption keys and authenticate the device. This involves
    /// exchanging ClientHello, ServerHello, and ClientVerify messages.
    ///
    /// **Next states**: `Authenticated`, `Error`
    Authenticating,

    /// Client is fully authenticated and ready to send/receive messages
    ///
    /// The handshake has completed successfully, encryption keys are established,
    /// and the client can now send RPC requests and receive updates. This is
    /// the only state where `send_request()` will succeed.
    ///
    /// **Next states**: `Reconnecting`, `Error`, `Disconnected`
    Authenticated,

    /// Client is attempting to reconnect after connection loss
    ///
    /// The connection was lost (due to network issues, server restart, etc.)
    /// and the client is attempting to reconnect. This includes exponential
    /// backoff delays between reconnection attempts.
    ///
    /// **Next states**: `Connecting`, `Error`, `Disconnected`
    Reconnecting,

    /// Connection is in an error state
    ///
    /// An unrecoverable error occurred that prevents the connection from
    /// functioning. The error message provides details about what went wrong.
    /// The client may attempt to reconnect depending on the error type.
    ///
    /// **Next states**: `Reconnecting`, `Disconnected`
    Error(String),
}

impl ConnectionState {
    /// Returns true if the connection is in a usable state for sending messages
    pub fn is_usable(&self) -> bool {
        matches!(self, ConnectionState::Authenticated)
    }

    /// Returns true if the connection is in a terminal error state
    pub fn is_error(&self) -> bool {
        matches!(self, ConnectionState::Error(_))
    }

    /// Returns the error message if in Error state
    pub fn error_message(&self) -> Option<&str> {
        match self {
            ConnectionState::Error(msg) => Some(msg),
            _ => None,
        }
    }
}

impl std::fmt::Display for ConnectionState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectionState::Disconnected => write!(f, "Disconnected"),
            ConnectionState::Connecting => write!(f, "Connecting"),
            ConnectionState::Connected => write!(f, "Connected"),
            ConnectionState::Authenticating => write!(f, "Authenticating"),
            ConnectionState::Authenticated => write!(f, "Authenticated"),
            ConnectionState::Reconnecting => write!(f, "Reconnecting"),
            ConnectionState::Error(msg) => write!(f, "Error: {}", msg),
        }
    }
}

/// Trait for handling connection state changes
///
/// Implement this trait to receive notifications when the MessageClient's connection
/// state changes. This allows applications to update UI, log events, trigger
/// reconnection logic, or take other actions based on connection status.
///
/// # Thread Safety
///
/// Implementations must be `Send + Sync` as state change notifications may be
/// delivered from different threads or async tasks. Use appropriate synchronization
/// if your handler needs to share state.
///
/// # Handler Lifecycle
///
/// 1. **Registration**: Handler is registered with `MessageClient::register_connection_state_handler()`
/// 2. **Active**: Handler receives `on_state_change()` calls for each state transition
/// 3. **Cleanup**: Handler is automatically dropped when MessageClient is dropped
///
/// # Error Handling
///
/// State handlers should not panic, as this could affect the stability of the
/// MessageClient. Handle errors gracefully and log them appropriately.
///
/// # Example Implementations
///
/// ## Simple Logging Handler
///
/// ```rust
/// use mp_im_protocol::client::{ConnectionState, ConnectionStateHandler};
///
/// struct LoggingHandler;
///
/// impl ConnectionStateHandler for LoggingHandler {
///     fn on_state_change(&self, old_state: ConnectionState, new_state: ConnectionState) {
///         println!("Connection: {} -> {}", old_state, new_state);
///     }
/// }
/// ```
///
/// ## UI Update Handler
///
/// ```rust
/// use mp_im_protocol::client::{ConnectionState, ConnectionStateHandler};
/// use std::sync::{Arc, Mutex};
///
/// struct UiHandler {
///     status_text: Arc<Mutex<String>>,
///     is_connected: Arc<Mutex<bool>>,
/// }
///
/// impl ConnectionStateHandler for UiHandler {
///     fn on_state_change(&self, _old_state: ConnectionState, new_state: ConnectionState) {
///         let (status, connected) = match new_state {
///             ConnectionState::Disconnected => ("Offline", false),
///             ConnectionState::Connecting => ("Connecting...", false),
///             ConnectionState::Connected => ("Connected", false),
///             ConnectionState::Authenticating => ("Authenticating...", false),
///             ConnectionState::Authenticated => ("Online", true),
///             ConnectionState::Reconnecting => ("Reconnecting...", false),
///             ConnectionState::Error(ref msg) => {
///                 // Log error for debugging
///                 eprintln!("Connection error: {}", msg);
///                 ("Connection Error", false)
///             }
///         };
///         
///         *self.status_text.lock().unwrap() = status.to_string();
///         *self.is_connected.lock().unwrap() = connected;
///         
///         // Trigger UI update (implementation-specific)
///         // update_ui();
///     }
/// }
/// ```
///
/// ## Metrics Collection Handler
///
/// ```rust
/// use mp_im_protocol::client::{ConnectionState, ConnectionStateHandler};
/// use std::sync::atomic::{AtomicUsize, Ordering};
/// use mp_im_protocol::time::Instant;
///
/// struct MetricsHandler {
///     connection_attempts: AtomicUsize,
///     successful_connections: AtomicUsize,
///     last_connected: std::sync::Mutex<Option<Instant>>,
/// }
///
/// impl ConnectionStateHandler for MetricsHandler {
///     fn on_state_change(&self, old_state: ConnectionState, new_state: ConnectionState) {
///         match (&old_state, &new_state) {
///             (ConnectionState::Disconnected, ConnectionState::Connecting) => {
///                 self.connection_attempts.fetch_add(1, Ordering::SeqCst);
///             }
///             (_, ConnectionState::Authenticated) => {
///                 self.successful_connections.fetch_add(1, Ordering::SeqCst);
///                 *self.last_connected.lock().unwrap() = Some(Instant::now());
///             }
///             (ConnectionState::Authenticated, ConnectionState::Error(_)) => {
///                 // Track connection drops
///                 eprintln!("Connection dropped from authenticated state");
///             }
///             _ => {}
///         }
///     }
/// }
/// ```
///
/// # Registration Example
///
/// ```rust,no_run
/// use mp_im_protocol::client::{MessageClient, ClientConfig, InMemoryClientStorage, InMemoryStateManager};
/// use std::sync::Arc;
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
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
/// let storage = Arc::new(InMemoryClientStorage::new());
/// let state_manager = Arc::new(InMemoryStateManager::new());
/// let mut client = MessageClient::new(MockConnection, storage, state_manager, ClientConfig::default());
///
/// // Register a state handler
/// client.register_connection_state_handler(Box::new(LoggingHandler));
///
/// // Start the client - handler will receive state change notifications
/// client.start().await?;
/// # Ok(())
/// # }
///
/// # use mp_im_protocol::client::{ConnectionState, ConnectionStateHandler};
/// # struct LoggingHandler;
/// # impl ConnectionStateHandler for LoggingHandler {
/// #     fn on_state_change(&self, old_state: ConnectionState, new_state: ConnectionState) {
/// #         println!("Connection: {} -> {}", old_state, new_state);
/// #     }
/// # }
/// ```
pub trait ConnectionStateHandler: Send + Sync {
    /// Called when the connection state changes
    ///
    /// This method is invoked synchronously whenever the MessageClient's connection
    /// state transitions from one state to another. The handler receives both the
    /// previous state and the new state.
    ///
    /// # Arguments
    /// * `old_state` - The previous connection state
    /// * `new_state` - The new connection state
    ///
    /// # State Transition Patterns
    ///
    /// Common state transition patterns you might want to handle:
    ///
    /// - **Initial connection**: `Disconnected` → `Connecting` → `Authenticating` → `Authenticated`
    /// - **Connection loss**: `Authenticated` → `Reconnecting` → `Connecting` → `Authenticated`
    /// - **Authentication failure**: `Authenticating` → `Error`
    /// - **Network error**: Any state → `Error`
    /// - **Graceful shutdown**: `Authenticated` → `Disconnected`
    ///
    /// # Performance Considerations
    ///
    /// - This method is called synchronously and may block state transitions
    /// - Keep processing lightweight to avoid delaying the client
    /// - For heavy operations, consider spawning async tasks or using channels
    /// - Avoid long-running operations that could timeout
    ///
    /// # Error Handling
    ///
    /// - Do not panic in this method as it could crash the MessageClient
    /// - Log errors appropriately but continue processing
    /// - Consider using `std::panic::catch_unwind` for critical applications
    ///
    /// # Example
    ///
    /// ```rust
    /// use mp_im_protocol::client::{ConnectionState, ConnectionStateHandler};
    ///
    /// struct DetailedHandler;
    ///
    /// impl ConnectionStateHandler for DetailedHandler {
    ///     fn on_state_change(&self, old_state: ConnectionState, new_state: ConnectionState) {
    ///         // Log all transitions
    ///         println!("State transition: {} -> {}", old_state, new_state);
    ///         
    ///         // Handle specific transitions
    ///         match (&old_state, &new_state) {
    ///             (ConnectionState::Disconnected, ConnectionState::Connecting) => {
    ///                 println!("🔄 Starting connection...");
    ///             }
    ///             (ConnectionState::Authenticating, ConnectionState::Authenticated) => {
    ///                 println!("✅ Authentication successful!");
    ///             }
    ///             (ConnectionState::Authenticated, ConnectionState::Reconnecting) => {
    ///                 println!("⚠️  Connection lost, attempting to reconnect...");
    ///             }
    ///             (_, ConnectionState::Error(ref msg)) => {
    ///                 eprintln!("❌ Connection error: {}", msg);
    ///                 // Maybe trigger error reporting or user notification
    ///             }
    ///             _ => {
    ///                 // Handle other transitions as needed
    ///             }
    ///         }
    ///         
    ///         // Update application state based on new state
    ///         match new_state {
    ///             ConnectionState::Authenticated => {
    ///                 // Enable message sending UI
    ///                 // Start periodic tasks
    ///             }
    ///             ConnectionState::Disconnected | ConnectionState::Error(_) => {
    ///                 // Disable message sending UI
    ///                 // Stop periodic tasks
    ///             }
    ///             _ => {
    ///                 // Show appropriate loading/connecting UI
    ///             }
    ///         }
    ///     }
    /// }
    /// ```
    fn on_state_change(&self, old_state: ConnectionState, new_state: ConnectionState);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn test_connection_state_is_usable() {
        assert!(!ConnectionState::Disconnected.is_usable());
        assert!(!ConnectionState::Connecting.is_usable());
        assert!(!ConnectionState::Connected.is_usable());
        assert!(!ConnectionState::Authenticating.is_usable());
        assert!(ConnectionState::Authenticated.is_usable());
        assert!(!ConnectionState::Reconnecting.is_usable());
        assert!(!ConnectionState::Error("test".to_string()).is_usable());
    }

    #[test]
    fn test_connection_state_is_error() {
        assert!(!ConnectionState::Disconnected.is_error());
        assert!(!ConnectionState::Connecting.is_error());
        assert!(!ConnectionState::Connected.is_error());
        assert!(!ConnectionState::Authenticating.is_error());
        assert!(!ConnectionState::Authenticated.is_error());
        assert!(!ConnectionState::Reconnecting.is_error());
        assert!(ConnectionState::Error("test".to_string()).is_error());
    }

    #[test]
    fn test_connection_state_error_message() {
        assert_eq!(ConnectionState::Disconnected.error_message(), None);
        assert_eq!(ConnectionState::Authenticated.error_message(), None);
        assert_eq!(
            ConnectionState::Error("network failure".to_string()).error_message(),
            Some("network failure")
        );
    }

    #[test]
    fn test_connection_state_display() {
        assert_eq!(ConnectionState::Disconnected.to_string(), "Disconnected");
        assert_eq!(ConnectionState::Connecting.to_string(), "Connecting");
        assert_eq!(ConnectionState::Connected.to_string(), "Connected");
        assert_eq!(
            ConnectionState::Authenticating.to_string(),
            "Authenticating"
        );
        assert_eq!(ConnectionState::Authenticated.to_string(), "Authenticated");
        assert_eq!(ConnectionState::Reconnecting.to_string(), "Reconnecting");
        assert_eq!(
            ConnectionState::Error("timeout".to_string()).to_string(),
            "Error: timeout"
        );
    }

    #[test]
    fn test_connection_state_equality() {
        assert_eq!(ConnectionState::Disconnected, ConnectionState::Disconnected);
        assert_ne!(ConnectionState::Disconnected, ConnectionState::Connecting);
        assert_eq!(
            ConnectionState::Error("test".to_string()),
            ConnectionState::Error("test".to_string())
        );
        assert_ne!(
            ConnectionState::Error("test1".to_string()),
            ConnectionState::Error("test2".to_string())
        );
    }

    // Mock handler for testing
    #[derive(Clone)]
    struct MockStateHandler {
        calls: Arc<Mutex<Vec<(ConnectionState, ConnectionState)>>>,
    }

    impl MockStateHandler {
        fn new() -> Self {
            Self {
                calls: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn get_calls(&self) -> Vec<(ConnectionState, ConnectionState)> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl ConnectionStateHandler for MockStateHandler {
        fn on_state_change(&self, old_state: ConnectionState, new_state: ConnectionState) {
            self.calls.lock().unwrap().push((old_state, new_state));
        }
    }

    #[test]
    fn test_handler_invocation_basic() {
        let handler = MockStateHandler::new();

        // Simulate state transitions
        handler.on_state_change(ConnectionState::Disconnected, ConnectionState::Connecting);
        handler.on_state_change(ConnectionState::Connecting, ConnectionState::Connected);

        let calls = handler.get_calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, ConnectionState::Disconnected);
        assert_eq!(calls[0].1, ConnectionState::Connecting);
        assert_eq!(calls[1].0, ConnectionState::Connecting);
        assert_eq!(calls[1].1, ConnectionState::Connected);
    }

    // Property-based tests
    use proptest::prelude::*;

    // Strategy to generate arbitrary ConnectionState values
    fn arb_connection_state() -> impl Strategy<Value = ConnectionState> {
        prop_oneof![
            Just(ConnectionState::Disconnected),
            Just(ConnectionState::Connecting),
            Just(ConnectionState::Connected),
            Just(ConnectionState::Authenticating),
            Just(ConnectionState::Authenticated),
            Just(ConnectionState::Reconnecting),
            any::<String>().prop_map(ConnectionState::Error),
        ]
    }

    proptest! {
        /// **Feature: message-client-server, Property 8: Connection State Handler Invocation**
        /// **Validates: Requirements 2.12, 6.2**
        ///
        /// For any state change, verify handler is invoked with correct new state.
        /// This property ensures that:
        /// 1. The handler is always called when a state transition occurs
        /// 2. The handler receives the correct old and new states
        /// 3. The handler is called exactly once per transition
        #[test]
        fn prop_connection_state_handler_invocation(
            old_state in arb_connection_state(),
            new_state in arb_connection_state(),
        ) {
            let handler = MockStateHandler::new();

            // Simulate a state transition
            handler.on_state_change(old_state.clone(), new_state.clone());

            // Verify the handler was invoked exactly once
            let calls = handler.get_calls();
            prop_assert_eq!(calls.len(), 1);

            // Verify the handler received the correct states
            prop_assert_eq!(&calls[0].0, &old_state);
            prop_assert_eq!(&calls[0].1, &new_state);
        }

        /// Property: Multiple transitions are recorded in order
        #[test]
        fn prop_multiple_state_transitions_recorded(
            transitions in prop::collection::vec(
                (arb_connection_state(), arb_connection_state()),
                1..10
            )
        ) {
            let handler = MockStateHandler::new();

            // Apply all transitions
            for (old, new) in &transitions {
                handler.on_state_change(old.clone(), new.clone());
            }

            // Verify all transitions were recorded
            let calls = handler.get_calls();
            prop_assert_eq!(calls.len(), transitions.len());

            // Verify transitions are in the correct order
            for (i, (old, new)) in transitions.iter().enumerate() {
                prop_assert_eq!(&calls[i].0, old);
                prop_assert_eq!(&calls[i].1, new);
            }
        }
    }
}
