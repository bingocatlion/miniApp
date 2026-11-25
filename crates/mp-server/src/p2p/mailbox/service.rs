use super::traits::{P2pMailboxResult, P2pMailboxStore};
use super::{P2pMailboxItem, P2pMailboxPullQuery, P2pMailboxState};

/// Mailbox service facade that keeps API handlers independent of store choice.
#[derive(Clone)]
pub struct P2pMailboxService<S>
where
    S: P2pMailboxStore,
{
    store: S,
}

impl<S> P2pMailboxService<S>
where
    S: P2pMailboxStore,
{
    /// Create a mailbox service backed by a concrete store.
    pub fn new(store: S) -> Self {
        Self { store }
    }

    /// Store a batch of encrypted mailbox items.
    pub async fn put_batch(&self, items: Vec<P2pMailboxItem>) -> P2pMailboxResult<()> {
        self.store.put_batch(items).await
    }

    /// Stores a platform batch under the sender's current binding and tenant policy.
    pub async fn put_platform_batch(
        &self,
        tenant_id: uuid::Uuid,
        items: Vec<P2pMailboxItem>,
    ) -> P2pMailboxResult<()> {
        self.store.put_platform_batch(tenant_id, items).await
    }

    /// Return mailbox state for one target device.
    pub async fn get_state(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
    ) -> P2pMailboxResult<P2pMailboxState> {
        self.store
            .get_state(app_id, target_account_id, target_device_id)
            .await
    }

    /// Pull non-expired encrypted items for one target device.
    pub async fn pull(&self, query: P2pMailboxPullQuery) -> P2pMailboxResult<Vec<P2pMailboxItem>> {
        self.store.pull(query).await
    }

    /// Delete successfully persisted mailbox items. Missing ids are ignored.
    pub async fn ack_delete(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
        item_ids: Vec<String>,
    ) -> P2pMailboxResult<usize> {
        self.store
            .ack_delete(app_id, target_account_id, target_device_id, item_ids)
            .await
    }

    /// Returns the IDs actually removed in one acknowledgement.
    pub async fn ack_delete_items(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
        item_ids: Vec<String>,
    ) -> P2pMailboxResult<Vec<String>> {
        self.store
            .ack_delete_items(app_id, target_account_id, target_device_id, item_ids)
            .await
    }

    /// Delete expired mailbox items in one app scope.
    pub async fn clear_expired_for_app(&self, app_id: i64, now_ms: i64) -> P2pMailboxResult<usize> {
        self.store.clear_expired_for_app(app_id, now_ms).await
    }

    /// Return item ids that still exist for one target device.
    pub async fn existing_item_ids(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
        item_ids: Vec<String>,
    ) -> P2pMailboxResult<Vec<String>> {
        self.store
            .existing_item_ids(app_id, target_account_id, target_device_id, item_ids)
            .await
    }
}
