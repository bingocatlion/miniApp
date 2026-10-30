use super::traits::{P2pMailboxError, P2pMailboxResult, P2pMailboxStore};
use super::P2pMailboxItem;

/// Quota limits for P2P mailbox fallback storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct P2pMailboxQuotaPolicy {
    pub max_account_bytes: u64,
    pub max_device_bytes: u64,
    pub max_item_bytes: u64,
    pub max_file_ref_bytes: u64,
}

/// Mailbox quota checker.
#[derive(Clone)]
pub struct P2pMailboxQuotaService<S>
where
    S: P2pMailboxStore,
{
    store: S,
    policy: P2pMailboxQuotaPolicy,
}

impl<S> P2pMailboxQuotaService<S>
where
    S: P2pMailboxStore,
{
    /// Create a quota service using a concrete store and policy.
    pub fn new(store: S, policy: P2pMailboxQuotaPolicy) -> Self {
        Self { store, policy }
    }

    /// Validate whether a batch can be added without exceeding quotas.
    pub async fn check_put_batch(&self, items: &[P2pMailboxItem]) -> P2pMailboxResult<()> {
        for item in items {
            self.check_single_item(item)?;
        }

        for item in items {
            let (_, account_size) = self
                .store
                .count_size(item.app_id, item.target_account_id, None)
                .await?;
            let batch_account_size: u64 = items
                .iter()
                .filter(|other| {
                    other.app_id == item.app_id && other.target_account_id == item.target_account_id
                })
                .map(|other| other.size_bytes)
                .sum();
            if account_size + batch_account_size > self.policy.max_account_bytes {
                return Err(P2pMailboxError::QuotaExceeded(format!(
                    "account quota exceeded: app_id={}, account_id={}, current={}, incoming={}, limit={}",
                    item.app_id,
                    item.target_account_id,
                    account_size,
                    batch_account_size,
                    self.policy.max_account_bytes
                )));
            }

            let (_, device_size) = self
                .store
                .count_size(
                    item.app_id,
                    item.target_account_id,
                    Some(item.target_device_id),
                )
                .await?;
            let batch_device_size: u64 = items
                .iter()
                .filter(|other| {
                    other.app_id == item.app_id
                        && other.target_account_id == item.target_account_id
                        && other.target_device_id == item.target_device_id
                })
                .map(|other| other.size_bytes)
                .sum();
            if device_size + batch_device_size > self.policy.max_device_bytes {
                return Err(P2pMailboxError::QuotaExceeded(format!(
                    "device quota exceeded: app_id={}, account_id={}, device_id={}, current={}, incoming={}, limit={}",
                    item.app_id,
                    item.target_account_id,
                    item.target_device_id,
                    device_size,
                    batch_device_size,
                    self.policy.max_device_bytes
                )));
            }
        }

        Ok(())
    }

    fn check_single_item(&self, item: &P2pMailboxItem) -> P2pMailboxResult<()> {
        if item.size_bytes > self.policy.max_item_bytes {
            return Err(P2pMailboxError::QuotaExceeded(format!(
                "single item quota exceeded: item_id={}, size={}, limit={}",
                item.item_id, item.size_bytes, self.policy.max_item_bytes
            )));
        }

        let refs_size: u64 = item
            .encrypted_file_refs
            .iter()
            .map(|value| value.len() as u64)
            .sum();
        if refs_size > self.policy.max_file_ref_bytes {
            return Err(P2pMailboxError::QuotaExceeded(format!(
                "file ref quota exceeded: item_id={}, size={}, limit={}",
                item.item_id, refs_size, self.policy.max_file_ref_bytes
            )));
        }

        Ok(())
    }
}
