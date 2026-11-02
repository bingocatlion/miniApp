//! Callback interfaces and adapters for FFI layer
//!
//! This module provides enhanced callback interfaces that bridge between
//! the core SDK callbacks and the UniFFI-exposed callback traits.

use crate::auth::AuthEventListener;
use crate::file::{FileOperationListener, ProgressListener};
use crate::helpers::{AuthStatus, AuthToken, FileOperation, SessionInfo};
use crate::messaging::{ConnectionState, ConnectionStateListener, Message, MessageListener};
use std::sync::Arc;

/// Enhanced progress listener with additional callback methods
pub struct EnhancedProgressListener {
    inner: Arc<dyn ProgressListener>,
}

impl EnhancedProgressListener {
    pub fn new(listener: Arc<dyn ProgressListener>) -> Self {
        Self { inner: listener }
    }

    pub fn on_progress(&self, current: u64, total: u64) {
        self.inner.on_progress(current, total);
    }

    pub fn on_progress_with_speed(&self, current: u64, total: u64, speed_bytes_per_sec: f64) {
        self.inner
            .on_progress_with_speed(current, total, speed_bytes_per_sec);
    }

    pub fn on_stage_changed(&self, stage_name: String, stage_description: String) {
        self.inner.on_stage_changed(stage_name, stage_description);
    }

    pub fn on_error(&self, error_message: String) {
        self.inner.on_error(error_message);
    }

    pub fn on_completed(&self) {
        self.inner.on_completed();
    }

    pub fn on_cancelled(&self) {
        self.inner.on_cancelled();
    }
}

/// Enhanced message listener with additional callback methods
pub struct EnhancedMessageListener {
    inner: Arc<dyn MessageListener>,
}

impl EnhancedMessageListener {
    pub fn new(listener: Arc<dyn MessageListener>) -> Self {
        Self { inner: listener }
    }

    pub fn on_message(&self, message: Message) {
        self.inner.on_message(message);
    }

    pub fn on_message_updated(&self, message: Message) {
        self.inner.on_message_updated(message);
    }

    pub fn on_message_deleted(&self, message_id: String) {
        self.inner.on_message_deleted(message_id);
    }

    pub fn on_typing_indicator(&self, user_id: String, is_typing: bool) {
        self.inner.on_typing_indicator(user_id, is_typing);
    }

    pub fn on_message_read_receipt(&self, message_id: String, user_id: String, read_at: u64) {
        self.inner
            .on_message_read_receipt(message_id, user_id, read_at);
    }

    pub fn on_message_delivery_receipt(&self, message_id: String, delivered_at: u64) {
        self.inner
            .on_message_delivery_receipt(message_id, delivered_at);
    }
}

/// Enhanced connection state listener with additional callback methods
pub struct EnhancedConnectionStateListener {
    inner: Arc<dyn ConnectionStateListener>,
}

impl EnhancedConnectionStateListener {
    pub fn new(listener: Arc<dyn ConnectionStateListener>) -> Self {
        Self { inner: listener }
    }

    pub fn on_state_change(&self, state: ConnectionState) {
        self.inner.on_state_change(state);
    }

    pub fn on_connection_error(&self, error_message: String) {
        self.inner.on_connection_error(error_message);
    }

    pub fn on_reconnect_attempt(&self, attempt_number: u32, max_attempts: u32) {
        self.inner
            .on_reconnect_attempt(attempt_number, max_attempts);
    }

    pub fn on_network_quality_changed(&self, quality_score: f64) {
        self.inner.on_network_quality_changed(quality_score);
    }
}

/// Enhanced file operation listener
pub struct EnhancedFileOperationListener {
    inner: Arc<dyn FileOperationListener>,
}

impl EnhancedFileOperationListener {
    pub fn new(listener: Arc<dyn FileOperationListener>) -> Self {
        Self { inner: listener }
    }

    pub fn on_operation_started(&self, operation: FileOperation) {
        self.inner.on_operation_started(operation);
    }

    pub fn on_operation_progress(&self, operation: FileOperation) {
        self.inner.on_operation_progress(operation);
    }

    pub fn on_operation_completed(&self, operation: FileOperation) {
        self.inner.on_operation_completed(operation);
    }

    pub fn on_operation_failed(&self, operation: FileOperation, error_message: String) {
        self.inner.on_operation_failed(operation, error_message);
    }

    pub fn on_operation_cancelled(&self, operation: FileOperation) {
        self.inner.on_operation_cancelled(operation);
    }
}

/// Enhanced auth event listener
pub struct EnhancedAuthEventListener {
    inner: Arc<dyn AuthEventListener>,
}

impl EnhancedAuthEventListener {
    pub fn new(listener: Arc<dyn AuthEventListener>) -> Self {
        Self { inner: listener }
    }

    pub fn on_auth_status_changed(&self, status: AuthStatus) {
        self.inner.on_auth_status_changed(status);
    }

    pub fn on_token_refreshed(&self, token: AuthToken) {
        self.inner.on_token_refreshed(token);
    }

    pub fn on_token_expired(&self) {
        self.inner.on_token_expired();
    }

    pub fn on_login_success(&self, session: SessionInfo) {
        self.inner.on_login_success(session);
    }

    pub fn on_login_failed(&self, error_message: String) {
        self.inner.on_login_failed(error_message);
    }

    pub fn on_logout(&self) {
        self.inner.on_logout();
    }
}

/// Callback manager for coordinating all callback types
pub struct CallbackManager {
    progress_listeners: Vec<Arc<EnhancedProgressListener>>,
    message_listeners: Vec<Arc<EnhancedMessageListener>>,
    connection_listeners: Vec<Arc<EnhancedConnectionStateListener>>,
    file_operation_listeners: Vec<Arc<EnhancedFileOperationListener>>,
    auth_event_listeners: Vec<Arc<EnhancedAuthEventListener>>,
}

impl CallbackManager {
    pub fn new() -> Self {
        Self {
            progress_listeners: Vec::new(),
            message_listeners: Vec::new(),
            connection_listeners: Vec::new(),
            file_operation_listeners: Vec::new(),
            auth_event_listeners: Vec::new(),
        }
    }

    pub fn add_progress_listener(&mut self, listener: Arc<dyn ProgressListener>) {
        let enhanced = Arc::new(EnhancedProgressListener::new(listener));
        self.progress_listeners.push(enhanced);
    }

    pub fn add_message_listener(&mut self, listener: Arc<dyn MessageListener>) {
        let enhanced = Arc::new(EnhancedMessageListener::new(listener));
        self.message_listeners.push(enhanced);
    }

    pub fn add_connection_listener(&mut self, listener: Arc<dyn ConnectionStateListener>) {
        let enhanced = Arc::new(EnhancedConnectionStateListener::new(listener));
        self.connection_listeners.push(enhanced);
    }

    pub fn add_file_operation_listener(&mut self, listener: Arc<dyn FileOperationListener>) {
        let enhanced = Arc::new(EnhancedFileOperationListener::new(listener));
        self.file_operation_listeners.push(enhanced);
    }

    pub fn add_auth_event_listener(&mut self, listener: Arc<dyn AuthEventListener>) {
        let enhanced = Arc::new(EnhancedAuthEventListener::new(listener));
        self.auth_event_listeners.push(enhanced);
    }

    pub fn clear_all_listeners(&mut self) {
        self.progress_listeners.clear();
        self.message_listeners.clear();
        self.connection_listeners.clear();
        self.file_operation_listeners.clear();
        self.auth_event_listeners.clear();
    }

    pub fn get_listener_counts(&self) -> (usize, usize, usize, usize, usize) {
        (
            self.progress_listeners.len(),
            self.message_listeners.len(),
            self.connection_listeners.len(),
            self.file_operation_listeners.len(),
            self.auth_event_listeners.len(),
        )
    }
}

impl Default for CallbackManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct MockProgressListener {
        called: AtomicBool,
    }

    impl MockProgressListener {
        fn new() -> Self {
            Self {
                called: AtomicBool::new(false),
            }
        }

        fn was_called(&self) -> bool {
            self.called.load(Ordering::Relaxed)
        }
    }

    impl ProgressListener for MockProgressListener {
        fn on_progress(&self, _current: u64, _total: u64) {
            self.called.store(true, Ordering::Relaxed);
        }

        fn on_progress_with_speed(&self, _current: u64, _total: u64, _speed_bytes_per_sec: f64) {}
        fn on_stage_changed(&self, _stage_name: String, _stage_description: String) {}
        fn on_error(&self, _error_message: String) {}
        fn on_completed(&self) {}
        fn on_cancelled(&self) {}
    }

    #[test]
    fn test_enhanced_progress_listener() {
        let mock = Arc::new(MockProgressListener::new());
        let enhanced = EnhancedProgressListener::new(mock.clone());

        enhanced.on_progress(50, 100);
        assert!(mock.was_called());
    }

    #[test]
    fn test_callback_manager() {
        let mut manager = CallbackManager::new();

        let mock_progress = Arc::new(MockProgressListener::new());
        manager.add_progress_listener(mock_progress);

        let (progress_count, _, _, _, _) = manager.get_listener_counts();
        assert_eq!(progress_count, 1);

        manager.clear_all_listeners();
        let (progress_count, _, _, _, _) = manager.get_listener_counts();
        assert_eq!(progress_count, 0);
    }
}
