use crate::p2p::P2pEndpointInfo;
use serde::{Deserialize, Serialize};

/// Device-level peer record stored by the SDK P2P subsystem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pDevicePeer {
    pub app_id: i64,
    pub account_id: i64,
    pub device_id: i64,
    pub endpoint: P2pEndpointInfo,
    pub device_name: String,
    pub platform: String,
}

/// P2P conversation grouping shown as a dedicated session bucket in Apps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum P2pPeerType {
    Private,
    Group,
}

/// Device-level encrypted P2P message record stored by the SDK.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pMessageRecord {
    pub app_id: i64,
    pub conversation_id: String,
    pub peer_type: P2pPeerType,
    pub trace_id: String,
    pub sender_account_id: i64,
    pub sender_device_id: i64,
    pub target_account_id: i64,
    pub target_device_id: i64,
    pub payload_type: i32,
    pub route: i32,
    pub encrypted_payload: Vec<u8>,
    pub encrypted_file_refs: Vec<String>,
    pub created_at: i64,
    pub received_at: i64,
    pub ttl_seconds: i64,
}

/// P2P conversation summary used by the session list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pConversationSummary {
    pub app_id: i64,
    pub account_id: i64,
    pub conversation_id: String,
    pub peer_type: P2pPeerType,
    pub peer_account_id: i64,
    pub latest_trace_id: String,
    pub latest_created_at: i64,
    pub updated_at: i64,
    pub unread_count: u32,
}

/// Latest mailbox pull/ack cursor for one device-level P2P peer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pMailboxCursor {
    pub app_id: i64,
    pub account_id: i64,
    pub device_id: i64,
    pub pulled_count: u64,
    pub acked_count: u64,
    pub updated_at: u64,
}

/// Normalized P2P WebRTC call state stored by SDK Core.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum P2pCallState {
    Unknown,
    Outgoing,
    Ringing,
    Connecting,
    Connected,
    Rejected,
    Ended,
    Failed,
}

/// Normalized WebRTC signal type for P2P call signaling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum P2pCallSignalType {
    Unknown,
    Offer,
    Answer,
    Ice,
    Renegotiate,
    Control,
    Hangup,
}

/// Device target participating in one P2P WebRTC call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pCallTarget {
    pub call_id: String,
    pub app_id: i64,
    pub account_id: i64,
    pub device_id: i64,
    pub route: i32,
}

/// Latest call state and target set for a P2P WebRTC call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pCallStateRecord {
    pub app_id: i64,
    pub call_id: String,
    pub state: P2pCallState,
    pub targets: Vec<P2pCallTarget>,
    pub updated_at: u64,
}

/// Encrypted WebRTC signaling payload received through P2P transport.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pCallSignalRecord {
    pub app_id: i64,
    pub call_id: String,
    pub sender_account_id: i64,
    pub sender_device_id: i64,
    pub target_account_id: i64,
    pub target_device_id: i64,
    pub signal_type: P2pCallSignalType,
    pub encrypted_signal: Vec<u8>,
    pub created_at: u64,
}
