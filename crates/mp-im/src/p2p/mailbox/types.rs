use serde::{Deserialize, Serialize};

/// Mailbox item with device ciphertext or server-generated terminal-state metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pMailboxItem {
    pub app_id: i64,
    pub item_id: String,
    pub sender_account_id: i64,
    pub sender_device_id: i64,
    pub target_account_id: i64,
    pub target_device_id: i64,
    pub payload_type: i32,
    pub encrypted_payload: Vec<u8>,
    pub encrypted_file_refs: Vec<String>,
    pub size_bytes: u64,
    pub route: i32,
    pub delivery_state: i32,
    pub trace_id: String,
    pub created_at: i64,
    pub expires_at: i64,
}

/// Pull query scoped by app/account/device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct P2pMailboxPullQuery {
    pub app_id: i64,
    pub target_account_id: i64,
    pub target_device_id: i64,
    pub limit: usize,
    pub now_ms: i64,
    /// Whether the client can apply server-generated terminal state notices.
    pub include_call_state: bool,
}

/// Mailbox state for one target device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct P2pMailboxState {
    pub app_id: i64,
    pub target_account_id: i64,
    pub target_device_id: i64,
    pub item_count: usize,
    pub total_size_bytes: u64,
}
