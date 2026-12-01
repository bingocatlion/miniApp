//! Updates event idempotency storage.

use std::time::UNIX_EPOCH;

use crate::updates::types::UpdatesStorageError;

/// Retains identifiers for the same interval on immediate and consumer writes.
pub(crate) fn event_dedup_expiry() -> i64 {
    let now = UNIX_EPOCH
        .elapsed()
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0);
    now + 7 * 24 * 60 * 60
}

/// Stores consumed event IDs so duplicate asynchronous deliveries do not re-apply writes.
pub trait EventDedupStore: Send + Sync {
    /// Claims an event ID for processing.
    ///
    /// Returns `true` for the first claim and `false` when the event was already consumed.
    fn claim_event(&self, event_id: &str, expires_at: i64) -> Result<bool, UpdatesStorageError>;

    /// Removes expired event IDs.
    fn delete_expired_events(&self, now_unix_seconds: i64) -> Result<u64, UpdatesStorageError>;
}
