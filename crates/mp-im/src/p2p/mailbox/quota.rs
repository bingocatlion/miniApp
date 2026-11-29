use super::traits::{P2pMailboxError, P2pMailboxResult, P2pMailboxStore};
use super::P2pMailboxItem;

/// Default quota for accounts, devices, items and their encrypted file references.
pub const DEFAULT_MAILBOX_QUOTA_BYTES: u64 = 100 * 1024 * 1024;

/// Quota limits for P2P mailbox fallback storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct P2pMailboxQuotaPolicy {
    pub max_account_bytes: u64,
    pub max_device_bytes: u64,
    pub max_item_bytes: u64,
    pub max_file_ref_bytes: u64,
}

impl Default for P2pMailboxQuotaPolicy {
    /// Applies the default account ceiling to device and individual storage limits.
    fn default() -> Self {
        Self {
            max_account_bytes: DEFAULT_MAILBOX_QUOTA_BYTES,
            max_device_bytes: DEFAULT_MAILBOX_QUOTA_BYTES,
            max_item_bytes: DEFAULT_MAILBOX_QUOTA_BYTES,
            max_file_ref_bytes: DEFAULT_MAILBOX_QUOTA_BYTES,
        }
    }
}

impl P2pMailboxQuotaPolicy {
    /// Checks one item's stored payload and encrypted file references.
    pub fn check_item(&self, item: &P2pMailboxItem) -> P2pMailboxResult<()> {
        let payload_bytes = charged_payload_bytes(item);
        if payload_bytes > self.max_item_bytes {
            return Err(P2pMailboxError::QuotaExceeded(
                "single item quota exceeded".into(),
            ));
        }
        let refs_bytes = item.encrypted_file_refs.iter().fold(0_u64, |total, value| {
            total.saturating_add(value.len() as u64)
        });
        if refs_bytes > self.max_file_ref_bytes {
            return Err(P2pMailboxError::QuotaExceeded(
                "file ref quota exceeded".into(),
            ));
        }
        Ok(())
    }

    /// Checks the projected total for one account and its individual devices.
    pub fn check_usage(&self, device_usage: impl IntoIterator<Item = u64>) -> P2pMailboxResult<()> {
        let mut account = 0_u64;
        let mut largest_device = 0_u64;
        for used in device_usage {
            account = account.saturating_add(used);
            largest_device = largest_device.max(used);
        }
        if account > self.max_account_bytes {
            return Err(P2pMailboxError::QuotaExceeded(
                "account quota exceeded".into(),
            ));
        }
        if largest_device > self.max_device_bytes {
            return Err(P2pMailboxError::QuotaExceeded(
                "device quota exceeded".into(),
            ));
        }
        Ok(())
    }
}

/// Charges actual payload bytes even when a historical record understated them.
pub(super) fn charged_payload_bytes(item: &P2pMailboxItem) -> u64 {
    item.size_bytes.max(item.encrypted_payload.len() as u64)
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
            self.policy.check_item(item)?;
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
                .map(charged_payload_bytes)
                .fold(0_u64, u64::saturating_add);
            if account_size.saturating_add(batch_account_size) > self.policy.max_account_bytes {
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
                .map(charged_payload_bytes)
                .fold(0_u64, u64::saturating_add);
            if device_size.saturating_add(batch_device_size) > self.policy.max_device_bytes {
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
}
