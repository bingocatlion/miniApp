//! WASM-specific callback implementations
//!
//! This module provides WASM bindings for callback traits defined in the core SDK.

use js_sys::Function;
use mp_sdk_core::callbacks::{ConnectionState, ConnectionStateCallback, MessageCallback};
use mp_sdk_core::messaging_client::Message;
use mp_sdk_core::updates::{LocalDialog, SdkUpdate, UpdateListener};
use mp_sdk_core::ProgressCallback;
use std::sync::{Arc, Mutex};
use wasm_bindgen::prelude::*;

/// WASM implementation of ProgressCallback using JavaScript functions
///
/// This adapter allows JavaScript callback functions to be used as progress
/// callbacks in the Rust SDK. The JavaScript function will be called with
/// two arguments: current (number) and total (number).
///
/// # Example JavaScript Usage
/// ```javascript
/// const callback = (current, total) => {
///     const percentage = (current / total) * 100;
///     console.log(`Progress: ${percentage.toFixed(2)}%`);
/// };
///
/// fileClient.uploadWithProgress(data, filename, callback);
/// ```
pub struct WasmProgressCallback {
    /// The JavaScript function to call for progress updates
    /// Wrapped in Arc<Mutex<>> to allow sharing across threads
    closure: Arc<Mutex<Function>>,
}

impl WasmProgressCallback {
    /// Create a new WasmProgressCallback from a JavaScript function
    ///
    /// # Parameters
    /// * `js_function` - A JavaScript function that accepts two number arguments (current, total)
    ///
    /// # Panics
    /// This function will panic if the JavaScript function cannot be stored
    pub fn new(js_function: Function) -> Self {
        Self {
            closure: Arc::new(Mutex::new(js_function)),
        }
    }
}

impl ProgressCallback for WasmProgressCallback {
    fn on_progress(&self, current: u64, total: u64) {
        // Lock the closure and call it with the progress values
        if let Ok(closure) = self.closure.lock() {
            let this = JsValue::NULL;
            let args = js_sys::Array::new();
            args.push(&JsValue::from(current as f64));
            args.push(&JsValue::from(total as f64));

            // Call the JavaScript function
            // We ignore errors here to prevent panics from JavaScript exceptions
            let _ = closure.apply(&this, &args);
        }
    }
}

// Implement Send and Sync manually since js_sys::Function doesn't implement them
// This is safe because we're using Mutex to protect access
unsafe impl Send for WasmProgressCallback {}
unsafe impl Sync for WasmProgressCallback {}

/// WASM implementation of MessageCallback using JavaScript functions
///
/// This adapter allows JavaScript callback functions to be used as message
/// callbacks in the Rust SDK. The JavaScript function will be called with
/// a single argument: a message object containing all message data.
///
/// # Example JavaScript Usage
/// ```javascript
/// const callback = (message) => {
///     console.log(`Received message from ${message.from_user}: ${message.content}`);
///     console.log(`Timestamp: ${new Date(message.timestamp)}`);
/// };
///
/// messagingClient.setMessageCallback(callback);
/// ```
pub struct WasmMessageCallback {
    /// The JavaScript function to call for message notifications
    /// Wrapped in Arc<Mutex<>> to allow sharing across threads
    closure: Arc<Mutex<Function>>,
}

impl WasmMessageCallback {
    /// Create a new WasmMessageCallback from a JavaScript function
    ///
    /// # Parameters
    /// * `js_function` - A JavaScript function that accepts a message object
    ///
    /// # Panics
    /// This function will panic if the JavaScript function cannot be stored
    pub fn new(js_function: Function) -> Self {
        Self {
            closure: Arc::new(Mutex::new(js_function)),
        }
    }
}

impl MessageCallback for WasmMessageCallback {
    fn on_message(&self, message: Message) {
        // Lock the closure and call it with the message
        if let Ok(closure) = self.closure.lock() {
            let this = JsValue::NULL;

            // Create a JavaScript object for the message
            let js_message = js_sys::Object::new();

            // Set message properties
            let _ = js_sys::Reflect::set(
                &js_message,
                &JsValue::from_str("id"),
                &JsValue::from(message.id as f64),
            );
            let _ = js_sys::Reflect::set(
                &js_message,
                &JsValue::from_str("from_user"),
                &JsValue::from(message.from_user as f64),
            );
            let _ = js_sys::Reflect::set(
                &js_message,
                &JsValue::from_str("to_user"),
                &JsValue::from(message.to_user as f64),
            );
            let _ = js_sys::Reflect::set(
                &js_message,
                &JsValue::from_str("content"),
                &JsValue::from_str(&message.content),
            );
            let _ = js_sys::Reflect::set(
                &js_message,
                &JsValue::from_str("timestamp"),
                &JsValue::from(message.timestamp as f64),
            );
            let _ = js_sys::Reflect::set(
                &js_message,
                &JsValue::from_str("message_type"),
                &JsValue::from(message.message_type),
            );
            let _ = js_sys::Reflect::set(
                &js_message,
                &JsValue::from_str("is_read"),
                &JsValue::from(message.is_read),
            );

            // Call the JavaScript function with the message object
            // We ignore errors here to prevent panics from JavaScript exceptions
            let _ = closure.call1(&this, &js_message);
        }
    }
}

// Implement Send and Sync manually since js_sys::Function doesn't implement them
// This is safe because we're using Mutex to protect access
unsafe impl Send for WasmMessageCallback {}
unsafe impl Sync for WasmMessageCallback {}

/// WASM implementation of ConnectionStateCallback using JavaScript functions
///
/// This adapter allows JavaScript callback functions to be used as connection
/// state callbacks in the Rust SDK. The JavaScript function will be called with
/// a single argument: a string representing the connection state.
///
/// # Example JavaScript Usage
/// ```javascript
/// const callback = (state) => {
///     console.log(`Connection state changed to: ${state}`);
///     if (state === 'Connected') {
///         console.log('Successfully connected to server');
///     } else if (state === 'Disconnected') {
///         console.log('Disconnected from server');
///     }
/// };
///
/// messagingClient.setConnectionStateCallback(callback);
/// ```
pub struct WasmConnectionStateCallback {
    /// The JavaScript function to call for connection state changes
    /// Wrapped in Arc<Mutex<>> to allow sharing across threads
    closure: Arc<Mutex<Function>>,
}

impl WasmConnectionStateCallback {
    /// Create a new WasmConnectionStateCallback from a JavaScript function
    ///
    /// # Parameters
    /// * `js_function` - A JavaScript function that accepts a string argument (state)
    ///
    /// # Panics
    /// This function will panic if the JavaScript function cannot be stored
    pub fn new(js_function: Function) -> Self {
        Self {
            closure: Arc::new(Mutex::new(js_function)),
        }
    }
}

impl ConnectionStateCallback for WasmConnectionStateCallback {
    fn on_state_change(&self, state: ConnectionState) {
        // Lock the closure and call it with the connection state
        if let Ok(closure) = self.closure.lock() {
            let this = JsValue::NULL;

            // Convert ConnectionState to a JavaScript-friendly string
            let state_str = match state {
                ConnectionState::Disconnected => "Disconnected",
                ConnectionState::Connecting => "Connecting",
                ConnectionState::Connected => "Connected",
                ConnectionState::Authenticated => "Authenticated",
                ConnectionState::Reconnecting => "Reconnecting",
                ConnectionState::Failed(ref msg) => {
                    // For failed state, we'll pass an object with type and message
                    let state_obj = js_sys::Object::new();
                    let _ = js_sys::Reflect::set(
                        &state_obj,
                        &JsValue::from_str("type"),
                        &JsValue::from_str("Failed"),
                    );
                    let _ = js_sys::Reflect::set(
                        &state_obj,
                        &JsValue::from_str("message"),
                        &JsValue::from_str(msg),
                    );

                    // Call the JavaScript function with the state object
                    let _ = closure.call1(&this, &state_obj);
                    return;
                }
            };

            // Call the JavaScript function with the state string
            // We ignore errors here to prevent panics from JavaScript exceptions
            let _ = closure.call1(&this, &JsValue::from_str(state_str));
        }
    }
}

// Implement Send and Sync manually since js_sys::Function doesn't implement them
// This is safe because we're using Mutex to protect access
unsafe impl Send for WasmConnectionStateCallback {}
unsafe impl Sync for WasmConnectionStateCallback {}

fn sdk_update_kind(update: &SdkUpdate) -> &'static str {
    match update {
        SdkUpdate::NewMessage { .. } => "new_message",
        SdkUpdate::MessageEdited { .. } => "message_edited",
        SdkUpdate::MessagesDeleted { .. } => "messages_deleted",
        SdkUpdate::DialogUpdated { .. } => "dialog_updated",
        SdkUpdate::ContactUpdated { .. } => "contact_updated",
        SdkUpdate::ChatUpdated { .. } => "chat_updated",
        SdkUpdate::UserStatusChanged { .. } => "user_status_changed",
        SdkUpdate::UserTyping { .. } => "user_typing",
        SdkUpdate::ReadHistoryUpdated { .. } => "read_history_updated",
        SdkUpdate::PersistentRequestSuccess { .. } => "persistent_request_success",
        SdkUpdate::PersistentRequestFailed { .. } => "persistent_request_failed",
        SdkUpdate::MessageSentSuccess { .. } => "message_sent_success",
        SdkUpdate::MessageSentFailed { .. } => "message_sent_failed",
        SdkUpdate::DatabaseRebuilt => "database_rebuilt",
        SdkUpdate::HistoryInvalidated { .. } => "history_invalidated",
        SdkUpdate::EncryptedSessionGap { .. } => "encrypted_session_gap",
        SdkUpdate::SyncCompleted { .. } => "sync_completed",
        SdkUpdate::SyncProgress { .. } => "sync_progress",
        SdkUpdate::SyncError { .. } => "sync_error",
        SdkUpdate::ConnectionStateChanged { .. } => "connection_state_changed",
        SdkUpdate::SdkReady => "sdk_ready",
    }
}

/// Carries precise dialog positions alongside the existing JSON dialog snapshot.
pub(crate) fn dialog_updated_payload(dialog: &LocalDialog) -> serde_json::Value {
    serde_json::json!({
        "kind": "dialog_updated",
        "dialog": dialog,
        "positions": {
            "top_message": dialog.top_message.to_string(),
            "read_inbox_max": dialog.read_inbox_max.to_string(),
            "read_outbox_max": dialog.read_outbox_max.to_string(),
        },
    })
}

/// Uses the same sync error payload for native core callbacks and the polling runtime.
pub(crate) fn sync_error_payload(
    reason: mp_sdk_core::updates::SyncErrorReason,
    fatal: bool,
) -> serde_json::Value {
    serde_json::json!({"kind": "sync_error", "reason": reason, "fatal": fatal})
}

fn sdk_update_payload_json(update: &SdkUpdate) -> String {
    let payload = match update {
        SdkUpdate::NewMessage { message } => serde_json::json!({
            "kind": "new_message",
            "message": message,
        }),
        SdkUpdate::MessageEdited { message } => serde_json::json!({
            "kind": "message_edited",
            "message": message,
        }),
        SdkUpdate::MessagesDeleted {
            peer_type,
            peer_id,
            message_ids,
        } => serde_json::json!({
            "kind": "messages_deleted",
            "peer_type": peer_type,
            "peer_id": peer_id,
            "message_ids": message_ids,
        }),
        SdkUpdate::DialogUpdated { dialog } => dialog_updated_payload(dialog),
        SdkUpdate::ContactUpdated { contact } => serde_json::json!({
            "kind": "contact_updated",
            "contact": contact,
        }),
        SdkUpdate::ChatUpdated { chat } => serde_json::json!({
            "kind": "chat_updated",
            "chat": chat,
        }),
        SdkUpdate::UserStatusChanged { user_id, status } => serde_json::json!({
            "kind": "user_status_changed",
            "user_id": user_id,
            "status": status,
        }),
        SdkUpdate::UserTyping {
            peer_type,
            peer_id,
            user_id,
        } => serde_json::json!({
            "kind": "user_typing",
            "peer_type": peer_type,
            "peer_id": peer_id,
            "user_id": user_id,
        }),
        SdkUpdate::ReadHistoryUpdated {
            peer_type,
            peer_id,
            max_id,
            is_outbox,
        } => serde_json::json!({
            "kind": "read_history_updated",
            "peer_type": peer_type,
            "peer_id": peer_id,
            "max_id": max_id,
            "is_outbox": is_outbox,
        }),
        SdkUpdate::PersistentRequestSuccess {
            local_request_id,
            method_id,
            response_data,
        } => serde_json::json!({
            "kind": "persistent_request_success",
            "local_request_id": local_request_id,
            "method_id": method_id,
            "response_data_len": response_data.len(),
        }),
        SdkUpdate::PersistentRequestFailed {
            local_request_id,
            method_id,
            error,
            retry_count,
        } => serde_json::json!({
            "kind": "persistent_request_failed",
            "local_request_id": local_request_id,
            "method_id": method_id,
            "error": error,
            "retry_count": retry_count,
        }),
        SdkUpdate::MessageSentSuccess {
            local_request_id,
            local_message_id,
            server_message,
        } => serde_json::json!({
            "kind": "message_sent_success",
            "local_request_id": local_request_id,
            "local_message_id": local_message_id,
            "server_message": server_message,
        }),
        SdkUpdate::MessageSentFailed {
            local_request_id,
            local_message_id,
            error,
        } => serde_json::json!({
            "kind": "message_sent_failed",
            "local_request_id": local_request_id,
            "local_message_id": local_message_id,
            "error": error,
        }),
        SdkUpdate::DatabaseRebuilt => serde_json::json!({
            "kind": "database_rebuilt",
        }),
        SdkUpdate::HistoryInvalidated {
            peer_type,
            peer_id,
            min_id,
            max_id,
            reason,
        } => serde_json::json!({
            "kind": "history_invalidated",
            "peer_type": peer_type,
            "peer_id": peer_id,
            "min_id": min_id,
            "max_id": max_id,
            "reason": reason,
        }),
        SdkUpdate::EncryptedSessionGap {
            chat_id,
            from_qts,
            to_qts,
            reason,
        } => serde_json::json!({
            "kind": "encrypted_session_gap",
            "chat_id": chat_id,
            "from_qts": from_qts,
            "to_qts": to_qts,
            "reason": reason,
        }),
        SdkUpdate::SyncCompleted { updates_applied } => serde_json::json!({
            "kind": "sync_completed",
            "updates_applied": updates_applied,
        }),
        SdkUpdate::SyncProgress { current, total } => serde_json::json!({
            "kind": "sync_progress",
            "current": current,
            "total": total,
        }),
        SdkUpdate::SyncError { reason, fatal } => sync_error_payload(*reason, *fatal),
        SdkUpdate::ConnectionStateChanged { state } => serde_json::json!({
            "kind": "connection_state_changed",
            "state": state,
        }),
        SdkUpdate::SdkReady => serde_json::json!({
            "kind": "sdk_ready",
        }),
    };
    payload.to_string()
}

/// WASM implementation of UpdateListener using JavaScript functions.
pub struct WasmUpdateListener {
    closure: Arc<Mutex<Function>>,
}

impl WasmUpdateListener {
    /// Create a new WasmUpdateListener from a JavaScript function.
    pub fn new(js_function: Function) -> Self {
        Self {
            closure: Arc::new(Mutex::new(js_function)),
        }
    }
}

impl UpdateListener for WasmUpdateListener {
    fn on_update(&self, update: SdkUpdate) {
        if let Ok(closure) = self.closure.lock() {
            let payload = js_sys::Object::new();
            let _ = js_sys::Reflect::set(
                &payload,
                &JsValue::from_str("kind"),
                &JsValue::from_str(sdk_update_kind(&update)),
            );
            let payload_json = sdk_update_payload_json(&update);
            let _ = js_sys::Reflect::set(
                &payload,
                &JsValue::from_str("payloadJson"),
                &JsValue::from_str(&payload_json),
            );
            let _ = js_sys::Reflect::set(
                &payload,
                &JsValue::from_str("payload_json"),
                &JsValue::from_str(&payload_json),
            );
            let this = JsValue::NULL;
            let _ = closure.call1(&this, &payload);
        }
    }
}

unsafe impl Send for WasmUpdateListener {}
unsafe impl Sync for WasmUpdateListener {}

/// Adapter to convert ProgressCallback to ProgressHandler
///
/// This adapter allows using ProgressCallback implementations (like WasmProgressCallback)
/// as ProgressHandler for FileManager operations.
pub struct ProgressHandlerAdapter {
    callback: Arc<dyn ProgressCallback>,
}

impl ProgressHandlerAdapter {
    /// Create a new ProgressHandlerAdapter
    pub fn new(callback: Arc<dyn ProgressCallback>) -> Self {
        Self { callback }
    }
}

impl mp_sdk_core::ProgressHandler for ProgressHandlerAdapter {
    fn on_progress(&self, current: u64, total: u64) {
        self.callback.on_progress(current, total);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    fn test_wasm_progress_callback_creation() {
        // Create a simple JavaScript function
        let js_func = Function::new_no_args("return 42;");
        let callback = WasmProgressCallback::new(js_func);

        // Test that we can call on_progress without panicking
        callback.on_progress(50, 100);
    }

    #[wasm_bindgen_test]
    fn test_wasm_progress_callback_multiple_calls() {
        let js_func = Function::new_no_args("return 42;");
        let callback = WasmProgressCallback::new(js_func);

        // Multiple calls should work
        callback.on_progress(0, 100);
        callback.on_progress(25, 100);
        callback.on_progress(50, 100);
        callback.on_progress(75, 100);
        callback.on_progress(100, 100);
    }

    #[wasm_bindgen_test]
    fn test_wasm_message_callback_creation() {
        // Create a simple JavaScript function
        let js_func = Function::new_no_args("return 42;");
        let callback = WasmMessageCallback::new(js_func);

        // Test that we can call on_message without panicking
        let message = Message {
            id: 1,
            from_user: 123,
            to_user: 456,
            content: "Test message".to_string(),
            timestamp: 1234567890,
            message_type: 1,
            is_read: false,
        };

        callback.on_message(message);
    }

    #[wasm_bindgen_test]
    fn test_wasm_message_callback_multiple_calls() {
        let js_func = Function::new_no_args("return 42;");
        let callback = WasmMessageCallback::new(js_func);

        // Multiple calls should work
        for i in 0..5 {
            let message = Message {
                id: i,
                from_user: 123,
                to_user: 456,
                content: format!("Test message {}", i),
                timestamp: 1234567890 + i,
                message_type: 1,
                is_read: false,
            };
            callback.on_message(message);
        }
    }

    #[wasm_bindgen_test]
    fn test_wasm_connection_state_callback_creation() {
        // Create a simple JavaScript function
        let js_func = Function::new_no_args("return 42;");
        let callback = WasmConnectionStateCallback::new(js_func);

        // Test that we can call on_state_change without panicking
        callback.on_state_change(ConnectionState::Disconnected);
    }

    #[wasm_bindgen_test]
    fn test_wasm_connection_state_callback_all_states() {
        let js_func = Function::new_no_args("return 42;");
        let callback = WasmConnectionStateCallback::new(js_func);

        // Test all connection states
        callback.on_state_change(ConnectionState::Disconnected);
        callback.on_state_change(ConnectionState::Connecting);
        callback.on_state_change(ConnectionState::Connected);
        callback.on_state_change(ConnectionState::Authenticated);
        callback.on_state_change(ConnectionState::Reconnecting);
        callback.on_state_change(ConnectionState::Failed("Test error".to_string()));
    }

    #[wasm_bindgen_test]
    fn test_wasm_connection_state_callback_multiple_calls() {
        let js_func = Function::new_no_args("return 42;");
        let callback = WasmConnectionStateCallback::new(js_func);

        // Multiple calls should work
        for _ in 0..10 {
            callback.on_state_change(ConnectionState::Connecting);
            callback.on_state_change(ConnectionState::Connected);
            callback.on_state_change(ConnectionState::Disconnected);
        }
    }
}
