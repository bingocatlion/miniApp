//! Callback traits for SDK operations
//!
//! This module defines callback traits that can be implemented by different
//! binding layers (WASM, UniFFI) to provide progress updates and notifications.

use std::sync::Arc;

/// Core trait for progress reporting during file operations
///
/// This trait is designed to be thread-safe and can be implemented by
/// different binding layers to provide progress updates to the application layer.
///
/// # Thread Safety
/// Implementations must be Send + Sync to allow progress updates from
/// background threads during file uploads/downloads.
pub trait ProgressCallback: Send + Sync {
    /// Called when progress is made during a file operation
    ///
    /// # Parameters
    /// * `current` - Number of bytes processed so far
    /// * `total` - Total number of bytes to process
    ///
    /// # Notes
    /// - This method should not block for long periods
    /// - The callback may be called from any thread
    /// - `current` will always be <= `total`
    /// - The callback is guaranteed to be called at least once with (0, total)
    ///   at the start and (total, total) at completion
    fn on_progress(&self, current: u64, total: u64);
}

/// Progress information with additional metadata
#[derive(Debug, Clone)]
pub struct ProgressInfo {
    /// Current number of bytes processed
    pub current_bytes: u64,
    /// Total number of bytes to process
    pub total_bytes: u64,
    /// Progress percentage (0.0 to 100.0)
    pub percentage: f64,
    /// Transfer speed in bytes per second (if available)
    pub speed_bytes_per_sec: Option<u64>,
    /// Estimated time remaining in seconds (if available)
    pub estimated_time_remaining_secs: Option<u64>,
}

impl ProgressInfo {
    /// Create a new ProgressInfo with basic information
    pub fn new(current: u64, total: u64) -> Self {
        let percentage = if total > 0 {
            (current as f64 / total as f64) * 100.0
        } else {
            0.0
        };

        Self {
            current_bytes: current,
            total_bytes: total,
            percentage,
            speed_bytes_per_sec: None,
            estimated_time_remaining_secs: None,
        }
    }

    /// Create a ProgressInfo with speed and time estimation
    pub fn with_speed(current: u64, total: u64, speed_bytes_per_sec: u64) -> Self {
        let mut info = Self::new(current, total);
        info.speed_bytes_per_sec = Some(speed_bytes_per_sec);

        // Calculate estimated time remaining
        if speed_bytes_per_sec > 0 && total > current {
            let remaining_bytes = total - current;
            info.estimated_time_remaining_secs = Some(remaining_bytes / speed_bytes_per_sec);
        }

        info
    }
}

/// A no-op progress callback for when progress reporting is not needed
pub struct NoOpProgressCallback;

impl ProgressCallback for NoOpProgressCallback {
    fn on_progress(&self, _current: u64, _total: u64) {
        // Do nothing
    }
}

/// Type alias for boxed progress callback
pub type BoxedProgressCallback = Arc<dyn ProgressCallback>;

/// Core trait for message receiving callbacks
///
/// This trait is designed to be thread-safe and can be implemented by
/// different binding layers to receive incoming messages.
///
/// # Thread Safety
/// Implementations must be Send + Sync to allow message callbacks from
/// background threads during message reception.
#[cfg(feature = "im")]
pub trait MessageCallback: Send + Sync {
    /// Called when a new message is received
    ///
    /// # Parameters
    /// * `message` - The received message containing all message data
    ///
    /// # Notes
    /// - This method should not block for long periods
    /// - The callback may be called from any thread
    /// - The message contains complete information: id, content, sender, recipient, timestamp
    fn on_message(&self, message: crate::messaging_client::Message);
}

/// A no-op message callback for when message notifications are not needed
#[cfg(feature = "im")]
pub struct NoOpMessageCallback;

#[cfg(feature = "im")]
impl MessageCallback for NoOpMessageCallback {
    fn on_message(&self, _message: crate::messaging_client::Message) {
        // Do nothing
    }
}

/// Type alias for boxed message callback
#[cfg(feature = "im")]
pub type BoxedMessageCallback = Arc<dyn MessageCallback>;

/// Connection state for the messaging client
///
/// This enum represents the various states a messaging client can be in.
/// It is re-exported from the messaging_client module for convenience.
#[cfg(feature = "im")]
pub use crate::messaging_client::ConnectionState;

/// Core trait for connection state change callbacks
///
/// This trait is designed to be thread-safe and can be implemented by
/// different binding layers to receive connection state change notifications.
///
/// # Thread Safety
/// Implementations must be Send + Sync to allow state change callbacks from
/// background threads during connection management.
#[cfg(feature = "im")]
pub trait ConnectionStateCallback: Send + Sync {
    /// Called when the connection state changes
    ///
    /// # Parameters
    /// * `state` - The new connection state
    ///
    /// # Notes
    /// - This method should not block for long periods
    /// - The callback may be called from any thread
    /// - The state parameter indicates the new connection state:
    ///   - Disconnected: Client is not connected
    ///   - Connecting: Client is attempting to connect
    ///   - Connected: Client is connected but not authenticated
    ///   - Authenticated: Client is connected and authenticated
    ///   - Reconnecting: Client is reconnecting after a failure
    ///   - Failed: Client connection failed with an error message
    fn on_state_change(&self, state: ConnectionState);
}

/// A no-op connection state callback for when state notifications are not needed
#[cfg(feature = "im")]
pub struct NoOpConnectionStateCallback;

#[cfg(feature = "im")]
impl ConnectionStateCallback for NoOpConnectionStateCallback {
    fn on_state_change(&self, _state: ConnectionState) {
        // Do nothing
    }
}

/// Type alias for boxed connection state callback
#[cfg(feature = "im")]
pub type BoxedConnectionStateCallback = Arc<dyn ConnectionStateCallback>;

// Re-export UpdateListener from updates module
#[cfg(feature = "im")]
pub use crate::updates::types::NoOpUpdateListener;
#[cfg(feature = "im")]
pub use crate::updates::types::UpdateListener;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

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
    fn test_progress_info_creation() {
        let info = ProgressInfo::new(50, 100);
        assert_eq!(info.current_bytes, 50);
        assert_eq!(info.total_bytes, 100);
        assert_eq!(info.percentage, 50.0);
        assert!(info.speed_bytes_per_sec.is_none());
        assert!(info.estimated_time_remaining_secs.is_none());
    }

    #[test]
    fn test_progress_info_with_speed() {
        let info = ProgressInfo::with_speed(50, 100, 10);
        assert_eq!(info.current_bytes, 50);
        assert_eq!(info.total_bytes, 100);
        assert_eq!(info.percentage, 50.0);
        assert_eq!(info.speed_bytes_per_sec, Some(10));
        assert_eq!(info.estimated_time_remaining_secs, Some(5)); // (100-50)/10 = 5
    }

    #[test]
    fn test_progress_info_zero_total() {
        let info = ProgressInfo::new(0, 0);
        assert_eq!(info.percentage, 0.0);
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

    #[test]
    fn test_no_op_callback() {
        let callback = NoOpProgressCallback;
        // Should not panic
        callback.on_progress(0, 100);
        callback.on_progress(50, 100);
        callback.on_progress(100, 100);
    }

    #[test]
    #[cfg(feature = "im")]
    fn test_no_op_message_callback() {
        use crate::messaging_client::Message;

        let callback = NoOpMessageCallback;
        let message = Message {
            id: 1,
            from_user: 123,
            to_user: 456,
            content: "Test message".to_string(),
            timestamp: 1234567890,
            message_type: 1,
            is_read: false,
        };

        // Should not panic
        callback.on_message(message);
    }

    #[test]
    #[cfg(feature = "im")]
    fn test_connection_state_callback_trait() {
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        struct TestConnectionStateCallback {
            calls: Arc<Mutex<Vec<ConnectionState>>>,
        }

        impl ConnectionStateCallback for TestConnectionStateCallback {
            fn on_state_change(&self, state: ConnectionState) {
                self.calls.lock().unwrap().push(state);
            }
        }

        let callback = TestConnectionStateCallback::default();
        let calls = Arc::clone(&callback.calls);

        callback.on_state_change(ConnectionState::Disconnected);
        callback.on_state_change(ConnectionState::Connecting);
        callback.on_state_change(ConnectionState::Connected);
        callback.on_state_change(ConnectionState::Authenticated);

        let recorded = calls.lock().unwrap();
        assert_eq!(recorded.len(), 4);
        assert_eq!(recorded[0], ConnectionState::Disconnected);
        assert_eq!(recorded[1], ConnectionState::Connecting);
        assert_eq!(recorded[2], ConnectionState::Connected);
        assert_eq!(recorded[3], ConnectionState::Authenticated);
    }

    #[test]
    #[cfg(feature = "im")]
    fn test_no_op_connection_state_callback() {
        let callback = NoOpConnectionStateCallback;

        // Should not panic
        callback.on_state_change(ConnectionState::Disconnected);
        callback.on_state_change(ConnectionState::Connecting);
        callback.on_state_change(ConnectionState::Connected);
        callback.on_state_change(ConnectionState::Authenticated);
        callback.on_state_change(ConnectionState::Reconnecting);
        callback.on_state_change(ConnectionState::Failed("Test error".to_string()));
    }
}
