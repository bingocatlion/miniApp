use crate::errors::{Result, SdkError};
use crate::p2p::{P2pSyncItem, P2pSyncItemKind, P2pSyncItemStatus};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Clipboard payload type accepted by P2P sync-space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum P2pClipboardPayloadKind {
    Text,
    Html,
    Rtf,
    Image,
    File,
    FileList,
    CustomBytes,
}

/// Platform clipboard payload after provider-side extraction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pClipboardPayload {
    pub kind: P2pClipboardPayloadKind,
    pub content_type: String,
    pub bytes: Vec<u8>,
    pub file_refs: Vec<String>,
    pub captured_at: u64,
}

/// Manual clipboard sync policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pClipboardSyncPolicy {
    pub max_payload_bytes: usize,
    pub allowed_kinds: Vec<P2pClipboardPayloadKind>,
    pub dedupe_window_seconds: u64,
}

impl P2pClipboardSyncPolicy {
    /// Create a conservative manual-sync policy for SDK Core and demos.
    pub fn manual_default() -> Self {
        Self {
            max_payload_bytes: 1024 * 1024,
            allowed_kinds: vec![
                P2pClipboardPayloadKind::Text,
                P2pClipboardPayloadKind::Html,
                P2pClipboardPayloadKind::Rtf,
                P2pClipboardPayloadKind::Image,
                P2pClipboardPayloadKind::File,
                P2pClipboardPayloadKind::FileList,
                P2pClipboardPayloadKind::CustomBytes,
            ],
            dedupe_window_seconds: 3,
        }
    }

    /// Validate payload size and type without inspecting cleartext content.
    pub fn validate(&self, payload: &P2pClipboardPayload) -> Result<()> {
        if !self.allowed_kinds.contains(&payload.kind) {
            return Err(SdkError::invalid_input(
                "p2p clipboard payload kind is not allowed by policy",
            ));
        }
        if payload.bytes.len() > self.max_payload_bytes {
            return Err(SdkError::invalid_input(
                "p2p clipboard payload exceeds max payload bytes",
            ));
        }
        Ok(())
    }
}

/// Provider boundary implemented by platform layers.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait P2pClipboardProvider: Send + Sync {
    async fn read_clipboard(&self) -> Result<Option<P2pClipboardPayload>>;
    async fn write_clipboard(&self, payload: P2pClipboardPayload) -> Result<()>;
}

/// Provider boundary implemented by platform layers.
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait P2pClipboardProvider {
    async fn read_clipboard(&self) -> Result<Option<P2pClipboardPayload>>;
    async fn write_clipboard(&self, payload: P2pClipboardPayload) -> Result<()>;
}

/// Stateless clipboard dedupe helper. Callers persist the last fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pClipboardFingerprint {
    pub hash_hex: String,
    pub captured_at: u64,
}

/// Build a content fingerprint without logging or storing plaintext.
pub fn fingerprint_clipboard_payload(payload: &P2pClipboardPayload) -> P2pClipboardFingerprint {
    let mut hasher = Sha256::new();
    hasher.update(format!("{:?}", payload.kind).as_bytes());
    hasher.update(payload.content_type.as_bytes());
    hasher.update(&payload.bytes);
    for file_ref in &payload.file_refs {
        hasher.update(file_ref.as_bytes());
    }
    P2pClipboardFingerprint {
        hash_hex: hex::encode(hasher.finalize()),
        captured_at: payload.captured_at,
    }
}

/// Decide whether a clipboard payload is a duplicate in the configured window.
pub fn is_duplicate_clipboard_payload(
    previous: Option<&P2pClipboardFingerprint>,
    current: &P2pClipboardFingerprint,
    policy: &P2pClipboardSyncPolicy,
) -> bool {
    previous
        .map(|prev| {
            prev.hash_hex == current.hash_hex
                && current.captured_at.saturating_sub(prev.captured_at)
                    <= policy.dedupe_window_seconds
        })
        .unwrap_or(false)
}

/// Convert a validated clipboard payload into a sync-space item.
#[expect(
    clippy::too_many_arguments,
    reason = "Preserves the public clipboard conversion signature"
)]
pub fn clipboard_payload_to_sync_item(
    app_id: i64,
    account_id: i64,
    space_id: &str,
    item_id: &str,
    source_device_id: i64,
    target_device_ids: Vec<i64>,
    version: u64,
    payload: P2pClipboardPayload,
) -> Result<P2pSyncItem> {
    if space_id.is_empty() || item_id.is_empty() {
        return Err(SdkError::invalid_input(
            "p2p clipboard sync item space id or item id is empty",
        ));
    }
    Ok(P2pSyncItem {
        app_id,
        account_id,
        space_id: space_id.to_string(),
        item_id: item_id.to_string(),
        kind: clipboard_kind_to_sync_kind(payload.kind),
        status: P2pSyncItemStatus::Pending,
        content_type: payload.content_type,
        encrypted_payload: payload.bytes,
        file_refs: payload.file_refs,
        version,
        source_device_id,
        target_device_ids,
        created_at: payload.captured_at,
        updated_at: payload.captured_at,
    })
}

fn clipboard_kind_to_sync_kind(kind: P2pClipboardPayloadKind) -> P2pSyncItemKind {
    match kind {
        P2pClipboardPayloadKind::Text => P2pSyncItemKind::Text,
        P2pClipboardPayloadKind::Html => P2pSyncItemKind::Html,
        P2pClipboardPayloadKind::Rtf => P2pSyncItemKind::Rtf,
        P2pClipboardPayloadKind::Image => P2pSyncItemKind::Image,
        P2pClipboardPayloadKind::File => P2pSyncItemKind::File,
        P2pClipboardPayloadKind::FileList => P2pSyncItemKind::FileList,
        P2pClipboardPayloadKind::CustomBytes => P2pSyncItemKind::CustomBytes,
    }
}
