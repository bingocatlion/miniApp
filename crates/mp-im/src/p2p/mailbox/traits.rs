use super::{P2pMailboxItem, P2pMailboxPullQuery, P2pMailboxState};
use async_trait::async_trait;

/// Backend P2P mailbox result.
pub type P2pMailboxResult<T> = Result<T, P2pMailboxError>;

/// Backend P2P mailbox error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum P2pMailboxError {
    #[error("invalid mailbox item: {0}")]
    InvalidItem(String),
    #[error("mailbox quota exceeded: {0}")]
    QuotaExceeded(String),
    #[error("platform mailbox sender is not active in this app")]
    SenderDenied,
    #[error("platform mailbox sender authority is unavailable")]
    SenderAuthorityUnavailable,
    #[error("mailbox storage error: {0}")]
    Storage(String),
}

#[cfg(feature = "postgres")]
impl From<diesel::result::Error> for P2pMailboxError {
    /// Keeps PostgreSQL transaction failures distinct from a quota decision.
    fn from(error: diesel::result::Error) -> Self {
        Self::Storage(format!("mailbox write transaction: {error}"))
    }
}

/// Store boundary for encrypted P2P mailbox items.
#[async_trait]
pub trait P2pMailboxStore: Clone + Send + Sync + 'static {
    async fn put_batch(&self, items: Vec<P2pMailboxItem>) -> P2pMailboxResult<()>;

    /// Writes a batch from one platform connection after checking its live sender binding.
    async fn put_platform_batch(
        &self,
        _tenant_id: uuid::Uuid,
        _items: Vec<P2pMailboxItem>,
    ) -> P2pMailboxResult<()> {
        Err(P2pMailboxError::SenderAuthorityUnavailable)
    }

    async fn get_state(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
    ) -> P2pMailboxResult<P2pMailboxState>;

    async fn pull(&self, query: P2pMailboxPullQuery) -> P2pMailboxResult<Vec<P2pMailboxItem>>;

    /// Returns the number of items actually deleted by this acknowledgement.
    async fn ack_delete(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
        item_ids: Vec<String>,
    ) -> P2pMailboxResult<usize> {
        Ok(self
            .ack_delete_items(app_id, target_account_id, target_device_id, item_ids)
            .await?
            .len())
    }

    /// Atomically removes the identified items and returns only the IDs removed by this call.
    async fn ack_delete_items(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
        item_ids: Vec<String>,
    ) -> P2pMailboxResult<Vec<String>>;

    async fn clear_expired(&self, now_ms: i64) -> P2pMailboxResult<usize>;

    async fn clear_expired_for_app(&self, app_id: i64, now_ms: i64) -> P2pMailboxResult<usize>;

    async fn count_size(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: Option<i64>,
    ) -> P2pMailboxResult<(usize, u64)>;

    async fn existing_item_ids(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
        item_ids: Vec<String>,
    ) -> P2pMailboxResult<Vec<String>>;
}
