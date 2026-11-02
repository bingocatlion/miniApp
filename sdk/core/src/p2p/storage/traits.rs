use super::{
    P2pCallSignalRecord, P2pCallStateRecord, P2pConversationSummary, P2pDevicePeer,
    P2pMailboxCursor, P2pMessageRecord,
};
use crate::errors::Result;
use crate::p2p::{P2pFileSendRecord, P2pFileSendStatus, P2pSyncItem, P2pSyncSpace};
use async_trait::async_trait;
use std::sync::Arc;

/// Stores discoverable or registered P2P peers.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait P2pPeerStore: Send + Sync {
    fn app_id(&self) -> i64;
    async fn upsert_peer(&self, peer: P2pDevicePeer) -> Result<()>;
    async fn list_peers(&self, account_id: i64) -> Result<Vec<P2pDevicePeer>>;
}

/// Stores trusted device records approved for P2P communication.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait P2pTrustedDeviceStore: Send + Sync {
    async fn upsert_trusted_device(&self, peer: P2pDevicePeer) -> Result<()>;
    async fn list_trusted_devices(&self, account_id: i64) -> Result<Vec<P2pDevicePeer>>;
}

/// Stores route decisions. Implemented in later phases.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait P2pRouteStore: Send + Sync {}

/// Stores queued P2P tasks and file send records.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait P2pTaskStore: Send + Sync {
    async fn upsert_file_send_record(&self, record: P2pFileSendRecord) -> Result<()>;
    async fn get_file_send_record(&self, transfer_id: &str) -> Result<Option<P2pFileSendRecord>>;
    async fn list_file_send_records(
        &self,
        account_id: i64,
        device_id: Option<i64>,
        status: Option<P2pFileSendStatus>,
    ) -> Result<Vec<P2pFileSendRecord>>;
    async fn update_file_send_status(
        &self,
        transfer_id: &str,
        status: P2pFileSendStatus,
        transferred_bytes: u64,
        error_message: Option<String>,
        updated_at: u64,
    ) -> Result<Option<P2pFileSendRecord>>;
    async fn clear_file_send_records_before(&self, older_than: u64) -> Result<usize>;
}

/// Stores encrypted P2P messages and dedicated P2P conversation summaries.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait P2pMessageStore: Send + Sync {
    async fn store_p2p_message(&self, record: P2pMessageRecord) -> Result<()>;
    async fn list_p2p_messages_by_conversation(
        &self,
        account_id: i64,
        conversation_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pMessageRecord>>;
    async fn upsert_p2p_conversation(&self, summary: P2pConversationSummary) -> Result<()>;
    async fn list_p2p_conversations(
        &self,
        account_id: i64,
        peer_type: Option<super::P2pPeerType>,
    ) -> Result<Vec<P2pConversationSummary>>;
}

/// Stores mailbox cursors. Implemented in later phases.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait P2pMailboxCursorStore: Send + Sync {
    async fn upsert_mailbox_cursor(&self, cursor: P2pMailboxCursor) -> Result<()>;
    async fn get_mailbox_cursor(
        &self,
        account_id: i64,
        device_id: i64,
    ) -> Result<Option<P2pMailboxCursor>>;
}

/// Minimal storage boundary required by server mailbox pull/ack sync.
#[cfg(not(target_arch = "wasm32"))]
pub trait P2pMailboxStore: P2pMessageStore + P2pMailboxCursorStore + P2pCallStore {}

#[cfg(not(target_arch = "wasm32"))]
impl<T> P2pMailboxStore for T where T: P2pMessageStore + P2pMailboxCursorStore + P2pCallStore {}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl P2pMessageStore for Arc<dyn P2pMailboxStore> {
    async fn store_p2p_message(&self, record: P2pMessageRecord) -> Result<()> {
        self.as_ref().store_p2p_message(record).await
    }

    async fn list_p2p_messages_by_conversation(
        &self,
        account_id: i64,
        conversation_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pMessageRecord>> {
        self.as_ref()
            .list_p2p_messages_by_conversation(account_id, conversation_id, limit)
            .await
    }

    async fn upsert_p2p_conversation(&self, summary: P2pConversationSummary) -> Result<()> {
        self.as_ref().upsert_p2p_conversation(summary).await
    }

    async fn list_p2p_conversations(
        &self,
        account_id: i64,
        peer_type: Option<super::P2pPeerType>,
    ) -> Result<Vec<P2pConversationSummary>> {
        self.as_ref()
            .list_p2p_conversations(account_id, peer_type)
            .await
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl P2pMailboxCursorStore for Arc<dyn P2pMailboxStore> {
    async fn upsert_mailbox_cursor(&self, cursor: P2pMailboxCursor) -> Result<()> {
        self.as_ref().upsert_mailbox_cursor(cursor).await
    }

    async fn get_mailbox_cursor(
        &self,
        account_id: i64,
        device_id: i64,
    ) -> Result<Option<P2pMailboxCursor>> {
        self.as_ref()
            .get_mailbox_cursor(account_id, device_id)
            .await
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl P2pCallStore for Arc<dyn P2pMailboxStore> {
    async fn upsert_call_state(&self, record: P2pCallStateRecord) -> Result<()> {
        self.as_ref().upsert_call_state(record).await
    }

    async fn get_call_state(&self, call_id: &str) -> Result<Option<P2pCallStateRecord>> {
        self.as_ref().get_call_state(call_id).await
    }

    async fn store_call_signal(&self, record: P2pCallSignalRecord) -> Result<()> {
        self.as_ref().store_call_signal(record).await
    }

    async fn list_call_signals(
        &self,
        call_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pCallSignalRecord>> {
        self.as_ref().list_call_signals(call_id, limit).await
    }
}

/// Stores same-account sync-space records and items.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait P2pSyncSpaceStore: Send + Sync {
    async fn upsert_sync_space(&self, space: P2pSyncSpace) -> Result<()>;
    async fn list_sync_spaces(&self, account_id: i64) -> Result<Vec<P2pSyncSpace>>;
    async fn delete_sync_space(&self, account_id: i64, space_id: &str) -> Result<bool>;
    async fn clear_sync_space(&self, account_id: i64, space_id: &str) -> Result<usize>;
    async fn upsert_sync_item(&self, item: P2pSyncItem) -> Result<()>;
    async fn pull_sync_items(
        &self,
        account_id: i64,
        space_id: &str,
        after_version: u64,
        limit: usize,
    ) -> Result<Vec<P2pSyncItem>>;
    async fn delete_sync_item(
        &self,
        account_id: i64,
        space_id: &str,
        item_id: &str,
        updated_at: u64,
    ) -> Result<Option<P2pSyncItem>>;
}

/// Stores WebRTC call signaling state. Implemented in later phases.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait P2pCallStore: Send + Sync {
    async fn upsert_call_state(&self, record: P2pCallStateRecord) -> Result<()>;
    async fn get_call_state(&self, call_id: &str) -> Result<Option<P2pCallStateRecord>>;
    async fn store_call_signal(&self, record: P2pCallSignalRecord) -> Result<()>;
    async fn list_call_signals(
        &self,
        call_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pCallSignalRecord>>;
}

/// Combined SDK P2P storage boundary.
#[cfg(not(target_arch = "wasm32"))]
pub trait P2pStorage:
    P2pPeerStore
    + P2pTrustedDeviceStore
    + P2pRouteStore
    + P2pTaskStore
    + P2pMessageStore
    + P2pMailboxCursorStore
    + P2pSyncSpaceStore
    + P2pCallStore
{
}

#[cfg(not(target_arch = "wasm32"))]
impl<T> P2pStorage for T where
    T: P2pPeerStore
        + P2pTrustedDeviceStore
        + P2pRouteStore
        + P2pTaskStore
        + P2pMessageStore
        + P2pMailboxCursorStore
        + P2pSyncSpaceStore
        + P2pCallStore
{
}

/// Stores discoverable or registered P2P peers.
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait P2pPeerStore {
    fn app_id(&self) -> i64;
    async fn upsert_peer(&self, peer: P2pDevicePeer) -> Result<()>;
    async fn list_peers(&self, account_id: i64) -> Result<Vec<P2pDevicePeer>>;
}

/// Stores trusted device records approved for P2P communication.
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait P2pTrustedDeviceStore {
    async fn upsert_trusted_device(&self, peer: P2pDevicePeer) -> Result<()>;
    async fn list_trusted_devices(&self, account_id: i64) -> Result<Vec<P2pDevicePeer>>;
}

/// Stores route decisions. Implemented in later phases.
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait P2pRouteStore {}

/// Stores queued P2P tasks and file send records.
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait P2pTaskStore {
    async fn upsert_file_send_record(&self, record: P2pFileSendRecord) -> Result<()>;
    async fn get_file_send_record(&self, transfer_id: &str) -> Result<Option<P2pFileSendRecord>>;
    async fn list_file_send_records(
        &self,
        account_id: i64,
        device_id: Option<i64>,
        status: Option<P2pFileSendStatus>,
    ) -> Result<Vec<P2pFileSendRecord>>;
    async fn update_file_send_status(
        &self,
        transfer_id: &str,
        status: P2pFileSendStatus,
        transferred_bytes: u64,
        error_message: Option<String>,
        updated_at: u64,
    ) -> Result<Option<P2pFileSendRecord>>;
    async fn clear_file_send_records_before(&self, older_than: u64) -> Result<usize>;
}

/// Stores encrypted P2P messages and dedicated P2P conversation summaries.
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait P2pMessageStore {
    async fn store_p2p_message(&self, record: P2pMessageRecord) -> Result<()>;
    async fn list_p2p_messages_by_conversation(
        &self,
        account_id: i64,
        conversation_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pMessageRecord>>;
    async fn upsert_p2p_conversation(&self, summary: P2pConversationSummary) -> Result<()>;
    async fn list_p2p_conversations(
        &self,
        account_id: i64,
        peer_type: Option<super::P2pPeerType>,
    ) -> Result<Vec<P2pConversationSummary>>;
}

/// Stores mailbox cursors. Implemented in later phases.
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait P2pMailboxCursorStore {
    async fn upsert_mailbox_cursor(&self, cursor: P2pMailboxCursor) -> Result<()>;
    async fn get_mailbox_cursor(
        &self,
        account_id: i64,
        device_id: i64,
    ) -> Result<Option<P2pMailboxCursor>>;
}

/// Minimal storage boundary required by server mailbox pull/ack sync.
#[cfg(target_arch = "wasm32")]
pub trait P2pMailboxStore: P2pMessageStore + P2pMailboxCursorStore + P2pCallStore {}

#[cfg(target_arch = "wasm32")]
impl<T> P2pMailboxStore for T where T: P2pMessageStore + P2pMailboxCursorStore + P2pCallStore {}

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
impl P2pMessageStore for Arc<dyn P2pMailboxStore> {
    async fn store_p2p_message(&self, record: P2pMessageRecord) -> Result<()> {
        self.as_ref().store_p2p_message(record).await
    }

    async fn list_p2p_messages_by_conversation(
        &self,
        account_id: i64,
        conversation_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pMessageRecord>> {
        self.as_ref()
            .list_p2p_messages_by_conversation(account_id, conversation_id, limit)
            .await
    }

    async fn upsert_p2p_conversation(&self, summary: P2pConversationSummary) -> Result<()> {
        self.as_ref().upsert_p2p_conversation(summary).await
    }

    async fn list_p2p_conversations(
        &self,
        account_id: i64,
        peer_type: Option<super::P2pPeerType>,
    ) -> Result<Vec<P2pConversationSummary>> {
        self.as_ref()
            .list_p2p_conversations(account_id, peer_type)
            .await
    }
}

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
impl P2pMailboxCursorStore for Arc<dyn P2pMailboxStore> {
    async fn upsert_mailbox_cursor(&self, cursor: P2pMailboxCursor) -> Result<()> {
        self.as_ref().upsert_mailbox_cursor(cursor).await
    }

    async fn get_mailbox_cursor(
        &self,
        account_id: i64,
        device_id: i64,
    ) -> Result<Option<P2pMailboxCursor>> {
        self.as_ref()
            .get_mailbox_cursor(account_id, device_id)
            .await
    }
}

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
impl P2pCallStore for Arc<dyn P2pMailboxStore> {
    async fn upsert_call_state(&self, record: P2pCallStateRecord) -> Result<()> {
        self.as_ref().upsert_call_state(record).await
    }

    async fn get_call_state(&self, call_id: &str) -> Result<Option<P2pCallStateRecord>> {
        self.as_ref().get_call_state(call_id).await
    }

    async fn store_call_signal(&self, record: P2pCallSignalRecord) -> Result<()> {
        self.as_ref().store_call_signal(record).await
    }

    async fn list_call_signals(
        &self,
        call_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pCallSignalRecord>> {
        self.as_ref().list_call_signals(call_id, limit).await
    }
}

/// Stores same-account sync-space records and items.
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait P2pSyncSpaceStore {
    async fn upsert_sync_space(&self, space: P2pSyncSpace) -> Result<()>;
    async fn list_sync_spaces(&self, account_id: i64) -> Result<Vec<P2pSyncSpace>>;
    async fn delete_sync_space(&self, account_id: i64, space_id: &str) -> Result<bool>;
    async fn clear_sync_space(&self, account_id: i64, space_id: &str) -> Result<usize>;
    async fn upsert_sync_item(&self, item: P2pSyncItem) -> Result<()>;
    async fn pull_sync_items(
        &self,
        account_id: i64,
        space_id: &str,
        after_version: u64,
        limit: usize,
    ) -> Result<Vec<P2pSyncItem>>;
    async fn delete_sync_item(
        &self,
        account_id: i64,
        space_id: &str,
        item_id: &str,
        updated_at: u64,
    ) -> Result<Option<P2pSyncItem>>;
}

/// Stores WebRTC call signaling state. Implemented in later phases.
#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait P2pCallStore {
    async fn upsert_call_state(&self, record: P2pCallStateRecord) -> Result<()>;
    async fn get_call_state(&self, call_id: &str) -> Result<Option<P2pCallStateRecord>>;
    async fn store_call_signal(&self, record: P2pCallSignalRecord) -> Result<()>;
    async fn list_call_signals(
        &self,
        call_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pCallSignalRecord>>;
}

/// Combined SDK P2P storage boundary.
#[cfg(target_arch = "wasm32")]
pub trait P2pStorage:
    P2pPeerStore
    + P2pTrustedDeviceStore
    + P2pRouteStore
    + P2pTaskStore
    + P2pMessageStore
    + P2pMailboxCursorStore
    + P2pSyncSpaceStore
    + P2pCallStore
{
}

#[cfg(target_arch = "wasm32")]
impl<T> P2pStorage for T where
    T: P2pPeerStore
        + P2pTrustedDeviceStore
        + P2pRouteStore
        + P2pTaskStore
        + P2pMessageStore
        + P2pMailboxCursorStore
        + P2pSyncSpaceStore
        + P2pCallStore
{
}
