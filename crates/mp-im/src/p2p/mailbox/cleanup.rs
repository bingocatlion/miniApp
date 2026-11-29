use super::traits::{P2pMailboxResult, P2pMailboxStore};

/// TTL cleanup service for mailbox fallback items.
#[derive(Clone)]
pub struct P2pMailboxCleanupService<S>
where
    S: P2pMailboxStore,
{
    store: S,
}

impl<S> P2pMailboxCleanupService<S>
where
    S: P2pMailboxStore,
{
    /// Create a cleanup service backed by a concrete store.
    pub fn new(store: S) -> Self {
        Self { store }
    }

    /// Delete expired mailbox items and return the number removed.
    pub async fn clear_expired(&self, now_ms: i64) -> P2pMailboxResult<usize> {
        self.store.clear_expired(now_ms).await
    }

    /// Delete expired mailbox items in one app scope.
    pub async fn clear_expired_for_app(&self, app_id: i64, now_ms: i64) -> P2pMailboxResult<usize> {
        self.store.clear_expired_for_app(app_id, now_ms).await
    }
}
