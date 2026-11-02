use serde::{Deserialize, Serialize};

/// Sync-space item content type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum P2pSyncItemKind {
    Text,
    Html,
    Rtf,
    Image,
    File,
    FileList,
    CustomBytes,
}

/// Local lifecycle state for a sync-space item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum P2pSyncItemStatus {
    Pending,
    Synced,
    Deleted,
    Failed,
}

/// Same-account device sync space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pSyncSpace {
    pub app_id: i64,
    pub account_id: i64,
    pub space_id: String,
    pub name: String,
    pub version: u64,
    pub created_at: u64,
    pub updated_at: u64,
}

/// One encrypted or locally staged item inside a P2P sync space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pSyncItem {
    pub app_id: i64,
    pub account_id: i64,
    pub space_id: String,
    pub item_id: String,
    pub kind: P2pSyncItemKind,
    pub status: P2pSyncItemStatus,
    pub content_type: String,
    pub encrypted_payload: Vec<u8>,
    pub file_refs: Vec<String>,
    pub version: u64,
    pub source_device_id: i64,
    pub target_device_ids: Vec<i64>,
    pub created_at: u64,
    pub updated_at: u64,
}
