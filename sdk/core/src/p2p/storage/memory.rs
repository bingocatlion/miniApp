use super::traits::{
    P2pCallStore, P2pMailboxCursorStore, P2pMessageStore, P2pPeerStore, P2pRouteStore,
    P2pSyncSpaceStore, P2pTaskStore, P2pTrustedDeviceStore,
};
use super::P2pDevicePeer;
use crate::errors::{Result, SdkError};
use crate::lock::Mutex;
use crate::p2p::{
    P2pCallSignalRecord, P2pCallStateRecord, P2pConversationSummary, P2pFileSendRecord,
    P2pFileSendStatus, P2pMessageRecord, P2pSyncItem, P2pSyncItemStatus, P2pSyncSpace,
};
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Arc;

type PeerKey = (i64, i64);
type ConversationKey = (i64, String);
type MailboxCursorKey = (i64, i64);
type SyncSpaceKey = (i64, String);
type SyncItemKey = (i64, String, String);
type CallSignalKey = (String, u64, i64, i64);

/// In-memory P2P storage used by tests, demos, and early SDK integration.
#[derive(Clone)]
pub struct MemoryP2pStorage {
    app_id: i64,
    peers: Arc<Mutex<HashMap<PeerKey, P2pDevicePeer>>>,
    trusted_devices: Arc<Mutex<HashMap<PeerKey, P2pDevicePeer>>>,
    file_send_records: Arc<Mutex<HashMap<String, P2pFileSendRecord>>>,
    messages: Arc<Mutex<HashMap<String, P2pMessageRecord>>>,
    conversations: Arc<Mutex<HashMap<ConversationKey, P2pConversationSummary>>>,
    mailbox_cursors: Arc<Mutex<HashMap<MailboxCursorKey, crate::p2p::P2pMailboxCursor>>>,
    sync_spaces: Arc<Mutex<HashMap<SyncSpaceKey, P2pSyncSpace>>>,
    sync_items: Arc<Mutex<HashMap<SyncItemKey, P2pSyncItem>>>,
    call_states: Arc<Mutex<HashMap<String, P2pCallStateRecord>>>,
    call_signals: Arc<Mutex<HashMap<CallSignalKey, P2pCallSignalRecord>>>,
}

impl MemoryP2pStorage {
    /// Create memory storage scoped to one SDK app id.
    pub fn new(app_id: i64) -> Self {
        Self {
            app_id: app_id.max(0),
            peers: Arc::new(Mutex::new(HashMap::new())),
            trusted_devices: Arc::new(Mutex::new(HashMap::new())),
            file_send_records: Arc::new(Mutex::new(HashMap::new())),
            messages: Arc::new(Mutex::new(HashMap::new())),
            conversations: Arc::new(Mutex::new(HashMap::new())),
            mailbox_cursors: Arc::new(Mutex::new(HashMap::new())),
            sync_spaces: Arc::new(Mutex::new(HashMap::new())),
            sync_items: Arc::new(Mutex::new(HashMap::new())),
            call_states: Arc::new(Mutex::new(HashMap::new())),
            call_signals: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn peer_key(peer: &P2pDevicePeer) -> PeerKey {
        (peer.account_id, peer.device_id)
    }

    fn sync_space_key(account_id: i64, space_id: &str) -> SyncSpaceKey {
        (account_id, space_id.to_string())
    }

    fn conversation_key(account_id: i64, conversation_id: &str) -> ConversationKey {
        (account_id, conversation_id.to_string())
    }

    fn mailbox_cursor_key(account_id: i64, device_id: i64) -> MailboxCursorKey {
        (account_id, device_id)
    }

    fn sync_item_key(account_id: i64, space_id: &str, item_id: &str) -> SyncItemKey {
        (account_id, space_id.to_string(), item_id.to_string())
    }

    fn call_signal_key(signal: &P2pCallSignalRecord) -> CallSignalKey {
        (
            signal.call_id.clone(),
            signal.created_at,
            signal.sender_account_id,
            signal.sender_device_id,
        )
    }

    /// Return the app scope for this storage instance.
    pub fn app_id(&self) -> i64 {
        self.app_id
    }

    /// Store or replace a peer record.
    pub async fn upsert_peer(&self, peer: P2pDevicePeer) -> Result<()> {
        <Self as P2pPeerStore>::upsert_peer(self, peer).await
    }

    /// List peer records for an account in stable device order.
    pub async fn list_peers(&self, account_id: i64) -> Result<Vec<P2pDevicePeer>> {
        <Self as P2pPeerStore>::list_peers(self, account_id).await
    }

    /// Store or replace a trusted device record.
    pub async fn upsert_trusted_device(&self, peer: P2pDevicePeer) -> Result<()> {
        <Self as P2pTrustedDeviceStore>::upsert_trusted_device(self, peer).await
    }

    /// List trusted devices for an account in stable device order.
    pub async fn list_trusted_devices(&self, account_id: i64) -> Result<Vec<P2pDevicePeer>> {
        <Self as P2pTrustedDeviceStore>::list_trusted_devices(self, account_id).await
    }

    /// Store or replace one device-level encrypted file send record.
    pub async fn upsert_file_send_record(&self, record: P2pFileSendRecord) -> Result<()> {
        <Self as P2pTaskStore>::upsert_file_send_record(self, record).await
    }

    /// Get a file send record by transfer id.
    pub async fn get_file_send_record(
        &self,
        transfer_id: &str,
    ) -> Result<Option<P2pFileSendRecord>> {
        <Self as P2pTaskStore>::get_file_send_record(self, transfer_id).await
    }

    /// List file send records for one account and optional device/status filters.
    pub async fn list_file_send_records(
        &self,
        account_id: i64,
        device_id: Option<i64>,
        status: Option<P2pFileSendStatus>,
    ) -> Result<Vec<P2pFileSendRecord>> {
        <Self as P2pTaskStore>::list_file_send_records(self, account_id, device_id, status).await
    }

    /// Update a file send record's progress state.
    pub async fn update_file_send_status(
        &self,
        transfer_id: &str,
        status: P2pFileSendStatus,
        transferred_bytes: u64,
        error_message: Option<String>,
        updated_at: u64,
    ) -> Result<Option<P2pFileSendRecord>> {
        <Self as P2pTaskStore>::update_file_send_status(
            self,
            transfer_id,
            status,
            transferred_bytes,
            error_message,
            updated_at,
        )
        .await
    }

    /// Remove old file send records before the configured cache cutoff.
    pub async fn clear_file_send_records_before(&self, older_than: u64) -> Result<usize> {
        <Self as P2pTaskStore>::clear_file_send_records_before(self, older_than).await
    }

    /// Store an encrypted P2P message record.
    pub async fn store_p2p_message(&self, record: P2pMessageRecord) -> Result<()> {
        <Self as P2pMessageStore>::store_p2p_message(self, record).await
    }

    /// List encrypted P2P messages for a conversation.
    pub async fn list_p2p_messages_by_conversation(
        &self,
        account_id: i64,
        conversation_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pMessageRecord>> {
        <Self as P2pMessageStore>::list_p2p_messages_by_conversation(
            self,
            account_id,
            conversation_id,
            limit,
        )
        .await
    }

    /// Store or refresh a P2P conversation summary.
    pub async fn upsert_p2p_conversation(&self, summary: P2pConversationSummary) -> Result<()> {
        <Self as P2pMessageStore>::upsert_p2p_conversation(self, summary).await
    }

    /// List P2P conversation summaries for an account.
    pub async fn list_p2p_conversations(
        &self,
        account_id: i64,
        peer_type: Option<crate::p2p::P2pPeerType>,
    ) -> Result<Vec<P2pConversationSummary>> {
        <Self as P2pMessageStore>::list_p2p_conversations(self, account_id, peer_type).await
    }

    /// Store or replace a device-level mailbox sync cursor.
    pub async fn upsert_mailbox_cursor(&self, cursor: crate::p2p::P2pMailboxCursor) -> Result<()> {
        <Self as P2pMailboxCursorStore>::upsert_mailbox_cursor(self, cursor).await
    }

    /// Get the latest mailbox cursor for one account/device pair.
    pub async fn get_mailbox_cursor(
        &self,
        account_id: i64,
        device_id: i64,
    ) -> Result<Option<crate::p2p::P2pMailboxCursor>> {
        <Self as P2pMailboxCursorStore>::get_mailbox_cursor(self, account_id, device_id).await
    }

    /// Store or replace a same-account sync space.
    pub async fn upsert_sync_space(&self, space: P2pSyncSpace) -> Result<()> {
        <Self as P2pSyncSpaceStore>::upsert_sync_space(self, space).await
    }

    /// List sync spaces for an account.
    pub async fn list_sync_spaces(&self, account_id: i64) -> Result<Vec<P2pSyncSpace>> {
        <Self as P2pSyncSpaceStore>::list_sync_spaces(self, account_id).await
    }

    /// Delete a sync space and all items inside it.
    pub async fn delete_sync_space(&self, account_id: i64, space_id: &str) -> Result<bool> {
        <Self as P2pSyncSpaceStore>::delete_sync_space(self, account_id, space_id).await
    }

    /// Remove all items inside a sync space without deleting the space.
    pub async fn clear_sync_space(&self, account_id: i64, space_id: &str) -> Result<usize> {
        <Self as P2pSyncSpaceStore>::clear_sync_space(self, account_id, space_id).await
    }

    /// Store or replace one sync-space item.
    pub async fn upsert_sync_item(&self, item: P2pSyncItem) -> Result<()> {
        <Self as P2pSyncSpaceStore>::upsert_sync_item(self, item).await
    }

    /// Pull sync-space items after a known version.
    pub async fn pull_sync_items(
        &self,
        account_id: i64,
        space_id: &str,
        after_version: u64,
        limit: usize,
    ) -> Result<Vec<P2pSyncItem>> {
        <Self as P2pSyncSpaceStore>::pull_sync_items(
            self,
            account_id,
            space_id,
            after_version,
            limit,
        )
        .await
    }

    /// Mark one sync item deleted and bump its version timestamp.
    pub async fn delete_sync_item(
        &self,
        account_id: i64,
        space_id: &str,
        item_id: &str,
        updated_at: u64,
    ) -> Result<Option<P2pSyncItem>> {
        <Self as P2pSyncSpaceStore>::delete_sync_item(
            self, account_id, space_id, item_id, updated_at,
        )
        .await
    }

    /// Store or replace the latest WebRTC call state.
    pub async fn upsert_call_state(&self, record: P2pCallStateRecord) -> Result<()> {
        <Self as P2pCallStore>::upsert_call_state(self, record).await
    }

    /// Get the latest WebRTC call state by call id.
    pub async fn get_call_state(&self, call_id: &str) -> Result<Option<P2pCallStateRecord>> {
        <Self as P2pCallStore>::get_call_state(self, call_id).await
    }

    /// Store an encrypted WebRTC signaling payload.
    pub async fn store_call_signal(&self, record: P2pCallSignalRecord) -> Result<()> {
        <Self as P2pCallStore>::store_call_signal(self, record).await
    }

    /// List encrypted WebRTC signaling payloads for one call.
    pub async fn list_call_signals(
        &self,
        call_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pCallSignalRecord>> {
        <Self as P2pCallStore>::list_call_signals(self, call_id, limit).await
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl P2pPeerStore for MemoryP2pStorage {
    fn app_id(&self) -> i64 {
        self.app_id
    }

    async fn upsert_peer(&self, peer: P2pDevicePeer) -> Result<()> {
        if peer.app_id == self.app_id {
            self.peers.lock().insert(Self::peer_key(&peer), peer);
        }
        Ok(())
    }

    async fn list_peers(&self, account_id: i64) -> Result<Vec<P2pDevicePeer>> {
        let mut peers: Vec<P2pDevicePeer> = self
            .peers
            .lock()
            .values()
            .filter(|peer| peer.app_id == self.app_id && peer.account_id == account_id)
            .cloned()
            .collect();
        peers.sort_by_key(|peer| peer.device_id);
        Ok(peers)
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl P2pTrustedDeviceStore for MemoryP2pStorage {
    async fn upsert_trusted_device(&self, peer: P2pDevicePeer) -> Result<()> {
        if peer.app_id == self.app_id {
            self.trusted_devices
                .lock()
                .insert(Self::peer_key(&peer), peer);
        }
        Ok(())
    }

    async fn list_trusted_devices(&self, account_id: i64) -> Result<Vec<P2pDevicePeer>> {
        let mut peers: Vec<P2pDevicePeer> = self
            .trusted_devices
            .lock()
            .values()
            .filter(|peer| peer.app_id == self.app_id && peer.account_id == account_id)
            .cloned()
            .collect();
        peers.sort_by_key(|peer| peer.device_id);
        Ok(peers)
    }
}

impl P2pRouteStore for MemoryP2pStorage {}
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl P2pTaskStore for MemoryP2pStorage {
    async fn upsert_file_send_record(&self, record: P2pFileSendRecord) -> Result<()> {
        validate_file_send_record(self.app_id, &record)?;
        self.file_send_records
            .lock()
            .insert(record.transfer_id.clone(), record);
        Ok(())
    }

    async fn get_file_send_record(&self, transfer_id: &str) -> Result<Option<P2pFileSendRecord>> {
        Ok(self.file_send_records.lock().get(transfer_id).cloned())
    }

    async fn list_file_send_records(
        &self,
        account_id: i64,
        device_id: Option<i64>,
        status: Option<P2pFileSendStatus>,
    ) -> Result<Vec<P2pFileSendRecord>> {
        let mut records: Vec<P2pFileSendRecord> = self
            .file_send_records
            .lock()
            .values()
            .filter(|record| {
                record.app_id == self.app_id
                    && record.sender_account_id == account_id
                    && device_id
                        .map(|id| record.target_device_id == id || record.sender_device_id == id)
                        .unwrap_or(true)
                    && status.map(|value| record.status == value).unwrap_or(true)
            })
            .cloned()
            .collect();
        records.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.transfer_id.cmp(&right.transfer_id))
        });
        Ok(records)
    }

    async fn update_file_send_status(
        &self,
        transfer_id: &str,
        status: P2pFileSendStatus,
        transferred_bytes: u64,
        error_message: Option<String>,
        updated_at: u64,
    ) -> Result<Option<P2pFileSendRecord>> {
        let mut records = self.file_send_records.lock();
        let Some(record) = records.get_mut(transfer_id) else {
            return Ok(None);
        };
        if transferred_bytes > record.manifest.total_bytes {
            return Err(SdkError::invalid_input(
                "p2p file transferred bytes exceed manifest total bytes",
            ));
        }
        record.status = status;
        record.transferred_bytes = transferred_bytes;
        record.error_message = error_message;
        record.updated_at = updated_at;
        Ok(Some(record.clone()))
    }

    async fn clear_file_send_records_before(&self, older_than: u64) -> Result<usize> {
        let mut records = self.file_send_records.lock();
        let before = records.len();
        records.retain(|_, record| record.updated_at >= older_than);
        Ok(before.saturating_sub(records.len()))
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl P2pMessageStore for MemoryP2pStorage {
    async fn store_p2p_message(&self, record: P2pMessageRecord) -> Result<()> {
        validate_p2p_message_record(self.app_id, &record)?;
        self.messages.lock().insert(record.trace_id.clone(), record);
        Ok(())
    }

    async fn list_p2p_messages_by_conversation(
        &self,
        account_id: i64,
        conversation_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pMessageRecord>> {
        let mut messages: Vec<P2pMessageRecord> = self
            .messages
            .lock()
            .values()
            .filter(|record| {
                record.app_id == self.app_id
                    && record.conversation_id == conversation_id
                    && (record.sender_account_id == account_id
                        || record.target_account_id == account_id)
            })
            .cloned()
            .collect();
        messages.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| right.trace_id.cmp(&left.trace_id))
        });
        if limit > 0 && messages.len() > limit {
            messages.truncate(limit);
        }
        Ok(messages)
    }

    async fn upsert_p2p_conversation(&self, summary: P2pConversationSummary) -> Result<()> {
        validate_p2p_conversation_summary(self.app_id, &summary)?;
        let key = Self::conversation_key(summary.account_id, &summary.conversation_id);
        let mut conversations = self.conversations.lock();
        let next = if let Some(existing) = conversations.get(&key) {
            P2pConversationSummary {
                unread_count: existing.unread_count.saturating_add(summary.unread_count),
                ..summary
            }
        } else {
            summary
        };
        conversations.insert(key, next);
        Ok(())
    }

    async fn list_p2p_conversations(
        &self,
        account_id: i64,
        peer_type: Option<crate::p2p::P2pPeerType>,
    ) -> Result<Vec<P2pConversationSummary>> {
        let mut conversations: Vec<P2pConversationSummary> = self
            .conversations
            .lock()
            .values()
            .filter(|summary| {
                summary.app_id == self.app_id
                    && summary.account_id == account_id
                    && peer_type
                        .map(|expected| summary.peer_type == expected)
                        .unwrap_or(true)
            })
            .cloned()
            .collect();
        conversations.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.latest_trace_id.cmp(&left.latest_trace_id))
        });
        Ok(conversations)
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl P2pMailboxCursorStore for MemoryP2pStorage {
    async fn upsert_mailbox_cursor(&self, cursor: crate::p2p::P2pMailboxCursor) -> Result<()> {
        validate_mailbox_cursor(self.app_id, &cursor)?;
        self.mailbox_cursors.lock().insert(
            Self::mailbox_cursor_key(cursor.account_id, cursor.device_id),
            cursor,
        );
        Ok(())
    }

    async fn get_mailbox_cursor(
        &self,
        account_id: i64,
        device_id: i64,
    ) -> Result<Option<crate::p2p::P2pMailboxCursor>> {
        Ok(self
            .mailbox_cursors
            .lock()
            .get(&Self::mailbox_cursor_key(account_id, device_id))
            .filter(|cursor| cursor.app_id == self.app_id)
            .cloned())
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl P2pSyncSpaceStore for MemoryP2pStorage {
    async fn upsert_sync_space(&self, space: P2pSyncSpace) -> Result<()> {
        validate_sync_space(self.app_id, &space)?;
        self.sync_spaces.lock().insert(
            Self::sync_space_key(space.account_id, &space.space_id),
            space,
        );
        Ok(())
    }

    async fn list_sync_spaces(&self, account_id: i64) -> Result<Vec<P2pSyncSpace>> {
        let mut spaces: Vec<P2pSyncSpace> = self
            .sync_spaces
            .lock()
            .values()
            .filter(|space| space.app_id == self.app_id && space.account_id == account_id)
            .cloned()
            .collect();
        spaces.sort_by(|left, right| {
            left.updated_at
                .cmp(&right.updated_at)
                .then_with(|| left.space_id.cmp(&right.space_id))
        });
        Ok(spaces)
    }

    async fn delete_sync_space(&self, account_id: i64, space_id: &str) -> Result<bool> {
        let removed = self
            .sync_spaces
            .lock()
            .remove(&Self::sync_space_key(account_id, space_id))
            .is_some();
        if removed {
            self.sync_items
                .lock()
                .retain(|(item_account_id, item_space_id, _), _| {
                    *item_account_id != account_id || item_space_id != space_id
                });
        }
        Ok(removed)
    }

    async fn clear_sync_space(&self, account_id: i64, space_id: &str) -> Result<usize> {
        let mut items = self.sync_items.lock();
        let before = items.len();
        items.retain(|(item_account_id, item_space_id, _), _| {
            *item_account_id != account_id || item_space_id != space_id
        });
        Ok(before.saturating_sub(items.len()))
    }

    async fn upsert_sync_item(&self, item: P2pSyncItem) -> Result<()> {
        validate_sync_item(self.app_id, &item)?;
        if !self
            .sync_spaces
            .lock()
            .contains_key(&Self::sync_space_key(item.account_id, &item.space_id))
        {
            return Err(SdkError::invalid_input(
                "p2p sync item references missing sync space",
            ));
        }
        self.sync_items.lock().insert(
            Self::sync_item_key(item.account_id, &item.space_id, &item.item_id),
            item,
        );
        Ok(())
    }

    async fn pull_sync_items(
        &self,
        account_id: i64,
        space_id: &str,
        after_version: u64,
        limit: usize,
    ) -> Result<Vec<P2pSyncItem>> {
        let mut items: Vec<P2pSyncItem> = self
            .sync_items
            .lock()
            .values()
            .filter(|item| {
                item.app_id == self.app_id
                    && item.account_id == account_id
                    && item.space_id == space_id
                    && item.version > after_version
            })
            .cloned()
            .collect();
        items.sort_by(|left, right| {
            left.version
                .cmp(&right.version)
                .then_with(|| left.item_id.cmp(&right.item_id))
        });
        if limit > 0 && items.len() > limit {
            items.truncate(limit);
        }
        Ok(items)
    }

    async fn delete_sync_item(
        &self,
        account_id: i64,
        space_id: &str,
        item_id: &str,
        updated_at: u64,
    ) -> Result<Option<P2pSyncItem>> {
        let mut items = self.sync_items.lock();
        let Some(item) = items.get_mut(&Self::sync_item_key(account_id, space_id, item_id)) else {
            return Ok(None);
        };
        item.status = P2pSyncItemStatus::Deleted;
        item.version = item.version.saturating_add(1);
        item.updated_at = updated_at;
        Ok(Some(item.clone()))
    }
}
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl P2pCallStore for MemoryP2pStorage {
    async fn upsert_call_state(&self, record: P2pCallStateRecord) -> Result<()> {
        validate_call_state_record(self.app_id, &record)?;
        self.call_states
            .lock()
            .insert(record.call_id.clone(), record);
        Ok(())
    }

    async fn get_call_state(&self, call_id: &str) -> Result<Option<P2pCallStateRecord>> {
        Ok(self.call_states.lock().get(call_id).cloned())
    }

    async fn store_call_signal(&self, record: P2pCallSignalRecord) -> Result<()> {
        validate_call_signal_record(self.app_id, &record)?;
        self.call_signals
            .lock()
            .insert(Self::call_signal_key(&record), record);
        Ok(())
    }

    async fn list_call_signals(
        &self,
        call_id: &str,
        limit: usize,
    ) -> Result<Vec<P2pCallSignalRecord>> {
        let mut signals: Vec<P2pCallSignalRecord> = self
            .call_signals
            .lock()
            .values()
            .filter(|signal| signal.app_id == self.app_id && signal.call_id == call_id)
            .cloned()
            .collect();
        signals.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.sender_account_id.cmp(&right.sender_account_id))
                .then_with(|| left.sender_device_id.cmp(&right.sender_device_id))
        });
        if limit > 0 && signals.len() > limit {
            signals.truncate(limit);
        }
        Ok(signals)
    }
}

fn validate_file_send_record(app_id: i64, record: &P2pFileSendRecord) -> Result<()> {
    if record.app_id != app_id || record.manifest.app_id != app_id {
        return Err(SdkError::invalid_input(
            "p2p file send record app id does not match storage scope",
        ));
    }
    if record.transfer_id.is_empty() || record.manifest.transfer_id != record.transfer_id {
        return Err(SdkError::invalid_input(
            "p2p file send record transfer id is empty or mismatched",
        ));
    }
    if record.manifest.file_id.is_empty() {
        return Err(SdkError::invalid_input(
            "p2p file send record manifest file id is empty",
        ));
    }
    if record.manifest.chunk_size == 0 || record.manifest.chunk_count == 0 {
        return Err(SdkError::invalid_input(
            "p2p file send record manifest chunk metadata is invalid",
        ));
    }
    if record.manifest.chunk_hashes.len() != record.manifest.chunk_count as usize
        || record.manifest.encrypted_chunk_refs.len() != record.manifest.chunk_count as usize
    {
        return Err(SdkError::invalid_input(
            "p2p file send record manifest chunk list length is invalid",
        ));
    }
    if record.transferred_bytes > record.manifest.total_bytes {
        return Err(SdkError::invalid_input(
            "p2p file send record progress exceeds manifest total bytes",
        ));
    }
    Ok(())
}

fn validate_p2p_message_record(app_id: i64, record: &P2pMessageRecord) -> Result<()> {
    if record.app_id != app_id {
        return Err(SdkError::invalid_input(
            "p2p message record app id does not match storage scope",
        ));
    }
    if record.conversation_id.is_empty() || record.trace_id.is_empty() {
        return Err(SdkError::invalid_input(
            "p2p message record conversation id or trace id is empty",
        ));
    }
    if record.sender_account_id <= 0
        || record.sender_device_id <= 0
        || record.target_account_id <= 0
        || record.target_device_id <= 0
    {
        return Err(SdkError::invalid_input(
            "p2p message record account or device scope is invalid",
        ));
    }
    Ok(())
}

fn validate_p2p_conversation_summary(app_id: i64, summary: &P2pConversationSummary) -> Result<()> {
    if summary.app_id != app_id {
        return Err(SdkError::invalid_input(
            "p2p conversation summary app id does not match storage scope",
        ));
    }
    if summary.account_id <= 0
        || summary.peer_account_id <= 0
        || summary.conversation_id.is_empty()
        || summary.latest_trace_id.is_empty()
    {
        return Err(SdkError::invalid_input(
            "p2p conversation summary scope or latest trace is invalid",
        ));
    }
    Ok(())
}

fn validate_mailbox_cursor(app_id: i64, cursor: &crate::p2p::P2pMailboxCursor) -> Result<()> {
    if cursor.app_id != app_id {
        return Err(SdkError::invalid_input(
            "p2p mailbox cursor app id does not match storage scope",
        ));
    }
    if cursor.account_id <= 0 || cursor.device_id <= 0 {
        return Err(SdkError::invalid_input(
            "p2p mailbox cursor account or device scope is invalid",
        ));
    }
    if cursor.acked_count > cursor.pulled_count {
        return Err(SdkError::invalid_input(
            "p2p mailbox cursor acked count exceeds pulled count",
        ));
    }
    Ok(())
}

fn validate_sync_space(app_id: i64, space: &P2pSyncSpace) -> Result<()> {
    if space.app_id != app_id {
        return Err(SdkError::invalid_input(
            "p2p sync space app id does not match storage scope",
        ));
    }
    if space.account_id <= 0 || space.space_id.is_empty() {
        return Err(SdkError::invalid_input(
            "p2p sync space account id or space id is invalid",
        ));
    }
    Ok(())
}

fn validate_sync_item(app_id: i64, item: &P2pSyncItem) -> Result<()> {
    if item.app_id != app_id || item.space_id.is_empty() || item.item_id.is_empty() {
        return Err(SdkError::invalid_input(
            "p2p sync item scope or identity is invalid",
        ));
    }
    if item.account_id <= 0 || item.source_device_id <= 0 {
        return Err(SdkError::invalid_input(
            "p2p sync item account or source device is invalid",
        ));
    }
    if item.version == 0 {
        return Err(SdkError::invalid_input(
            "p2p sync item version must be greater than zero",
        ));
    }
    Ok(())
}

fn validate_call_state_record(app_id: i64, record: &P2pCallStateRecord) -> Result<()> {
    if record.app_id != app_id || record.call_id.is_empty() {
        return Err(SdkError::invalid_input(
            "p2p call state app scope or call id is invalid",
        ));
    }
    for target in &record.targets {
        if target.app_id != app_id
            || target.call_id != record.call_id
            || target.account_id <= 0
            || target.device_id <= 0
        {
            return Err(SdkError::invalid_input(
                "p2p call state target scope is invalid",
            ));
        }
    }
    Ok(())
}

fn validate_call_signal_record(app_id: i64, record: &P2pCallSignalRecord) -> Result<()> {
    if record.app_id != app_id || record.call_id.is_empty() {
        return Err(SdkError::invalid_input(
            "p2p call signal app scope or call id is invalid",
        ));
    }
    if record.sender_account_id <= 0
        || record.sender_device_id <= 0
        || record.target_account_id <= 0
        || record.target_device_id <= 0
        || record.encrypted_signal.is_empty()
    {
        return Err(SdkError::invalid_input(
            "p2p call signal endpoint scope or payload is invalid",
        ));
    }
    Ok(())
}
