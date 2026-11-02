use crate::errors::{Result, SdkError};
use crate::p2p::storage::P2pTaskStore;
use crate::p2p::P2pRouteValue;
use serde::{Deserialize, Serialize};

/// Encrypted P2P file descriptor shared through message envelopes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pEncryptedFileManifest {
    pub app_id: i64,
    pub file_id: String,
    pub transfer_id: String,
    pub filename: String,
    pub mime_type: String,
    pub total_bytes: u64,
    pub chunk_size: u32,
    pub chunk_count: u32,
    pub chunk_hashes: Vec<String>,
    pub encrypted_chunk_refs: Vec<String>,
    pub encryption_algorithm: String,
    pub key_id: String,
    pub content_sha256: String,
    pub encrypted_sha256: String,
    pub created_at: u64,
}

/// Device-level P2P file send lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum P2pFileSendStatus {
    Queued,
    Encrypting,
    Sending,
    Paused,
    Cancelled,
    Failed,
    Completed,
}

/// One target-device send record for an encrypted P2P file transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pFileSendRecord {
    pub app_id: i64,
    pub transfer_id: String,
    pub trace_id: String,
    pub sender_account_id: i64,
    pub sender_device_id: i64,
    pub target_account_id: i64,
    pub target_device_id: i64,
    pub route: P2pRouteValue,
    pub manifest: P2pEncryptedFileManifest,
    pub status: P2pFileSendStatus,
    pub transferred_bytes: u64,
    pub error_message: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
}

/// Control surface for device-level P2P file send records.
///
/// This controller owns status transitions only. Real chunk encryption,
/// transport writes, and queue scheduling remain behind later execution-layer
/// integrations.
pub struct P2pFileTransferController<S> {
    store: S,
}

impl<S> P2pFileTransferController<S> {
    /// Create a controller backed by a P2P task store.
    pub fn new(store: S) -> Self {
        Self { store }
    }
}

impl<S> P2pFileTransferController<S>
where
    S: P2pTaskStore,
{
    /// Mark a transfer as sending and update monotonic progress.
    pub async fn update_progress(
        &self,
        transfer_id: &str,
        transferred_bytes: u64,
        updated_at: u64,
    ) -> Result<P2pFileSendRecord> {
        let record = self.load_record(transfer_id).await?;
        ensure_not_terminal(&record)?;
        if transferred_bytes < record.transferred_bytes {
            return Err(SdkError::InvalidInput(
                "p2p file transfer progress cannot move backwards".to_string(),
            ));
        }
        if transferred_bytes > record.manifest.total_bytes {
            return Err(SdkError::InvalidInput(
                "p2p file transfer progress exceeds manifest total bytes".to_string(),
            ));
        }

        let status = if transferred_bytes == record.manifest.total_bytes {
            P2pFileSendStatus::Completed
        } else {
            P2pFileSendStatus::Sending
        };
        self.update_status(transfer_id, status, transferred_bytes, None, updated_at)
            .await
    }

    /// Pause an active or queued transfer without dropping its progress.
    pub async fn pause(&self, transfer_id: &str, updated_at: u64) -> Result<P2pFileSendRecord> {
        let record = self.load_record(transfer_id).await?;
        match record.status {
            P2pFileSendStatus::Queued
            | P2pFileSendStatus::Encrypting
            | P2pFileSendStatus::Sending => {
                self.update_status(
                    transfer_id,
                    P2pFileSendStatus::Paused,
                    record.transferred_bytes,
                    None,
                    updated_at,
                )
                .await
            }
            P2pFileSendStatus::Paused => Ok(record),
            P2pFileSendStatus::Cancelled
            | P2pFileSendStatus::Failed
            | P2pFileSendStatus::Completed => Err(invalid_transition(record.status, "pause")),
        }
    }

    /// Cancel a non-terminal transfer and retain its record for app queries.
    pub async fn cancel(
        &self,
        transfer_id: &str,
        reason: Option<String>,
        updated_at: u64,
    ) -> Result<P2pFileSendRecord> {
        let record = self.load_record(transfer_id).await?;
        match record.status {
            P2pFileSendStatus::Queued
            | P2pFileSendStatus::Encrypting
            | P2pFileSendStatus::Sending
            | P2pFileSendStatus::Paused
            | P2pFileSendStatus::Failed => {
                self.update_status(
                    transfer_id,
                    P2pFileSendStatus::Cancelled,
                    record.transferred_bytes,
                    reason,
                    updated_at,
                )
                .await
            }
            P2pFileSendStatus::Cancelled => Ok(record),
            P2pFileSendStatus::Completed => Err(invalid_transition(record.status, "cancel")),
        }
    }

    /// Retry a failed or paused transfer by moving it back to queued state.
    pub async fn retry(&self, transfer_id: &str, updated_at: u64) -> Result<P2pFileSendRecord> {
        let record = self.load_record(transfer_id).await?;
        match record.status {
            P2pFileSendStatus::Failed | P2pFileSendStatus::Paused => {
                self.update_status(transfer_id, P2pFileSendStatus::Queued, 0, None, updated_at)
                    .await
            }
            P2pFileSendStatus::Queued => Ok(record),
            P2pFileSendStatus::Encrypting
            | P2pFileSendStatus::Sending
            | P2pFileSendStatus::Cancelled
            | P2pFileSendStatus::Completed => Err(invalid_transition(record.status, "retry")),
        }
    }

    async fn load_record(&self, transfer_id: &str) -> Result<P2pFileSendRecord> {
        self.store
            .get_file_send_record(transfer_id)
            .await?
            .ok_or_else(|| {
                SdkError::FileOperationError(format!(
                    "p2p file transfer record not found: {transfer_id}"
                ))
            })
    }

    async fn update_status(
        &self,
        transfer_id: &str,
        status: P2pFileSendStatus,
        transferred_bytes: u64,
        error_message: Option<String>,
        updated_at: u64,
    ) -> Result<P2pFileSendRecord> {
        self.store
            .update_file_send_status(
                transfer_id,
                status,
                transferred_bytes,
                error_message,
                updated_at,
            )
            .await?
            .ok_or_else(|| {
                SdkError::FileOperationError(format!(
                    "p2p file transfer record not found: {transfer_id}"
                ))
            })
    }
}

fn ensure_not_terminal(record: &P2pFileSendRecord) -> Result<()> {
    match record.status {
        P2pFileSendStatus::Cancelled | P2pFileSendStatus::Failed | P2pFileSendStatus::Completed => {
            Err(invalid_transition(record.status, "update progress"))
        }
        P2pFileSendStatus::Queued
        | P2pFileSendStatus::Encrypting
        | P2pFileSendStatus::Sending
        | P2pFileSendStatus::Paused => Ok(()),
    }
}

fn invalid_transition(status: P2pFileSendStatus, action: &str) -> SdkError {
    SdkError::InvalidInput(format!(
        "cannot {action} p2p file transfer in {status:?} state"
    ))
}
