use super::quota::{charged_payload_bytes, P2pMailboxQuotaPolicy};
use super::traits::{P2pMailboxError, P2pMailboxResult, P2pMailboxStore};
use super::{P2pMailboxItem, P2pMailboxPullQuery, P2pMailboxState};
use async_trait::async_trait;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;

type MailboxKey = (i64, i64, i64, String);

/// In-memory P2P mailbox store for tests and single-process development.
#[derive(Clone, Default)]
pub struct MemoryP2pMailboxStore {
    items: Arc<Mutex<HashMap<MailboxKey, P2pMailboxItem>>>,
}

impl MemoryP2pMailboxStore {
    fn key(item: &P2pMailboxItem) -> MailboxKey {
        (
            item.app_id,
            item.target_account_id,
            item.target_device_id,
            item.item_id.clone(),
        )
    }

    fn validate_item(item: &P2pMailboxItem) -> P2pMailboxResult<()> {
        if item.item_id.trim().is_empty() {
            return Err(P2pMailboxError::InvalidItem(
                "item_id must not be empty".to_string(),
            ));
        }
        if item.expires_at <= item.created_at {
            return Err(P2pMailboxError::InvalidItem(
                "expires_at must be greater than created_at".to_string(),
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl P2pMailboxStore for MemoryP2pMailboxStore {
    /// Uses the authenticated request identity in the non-persistent development store.
    async fn put_platform_batch(
        &self,
        _tenant_id: uuid::Uuid,
        items: Vec<P2pMailboxItem>,
    ) -> P2pMailboxResult<()> {
        self.put_batch(items).await
    }

    /// Checks the final usage under the same lock as the batch write.
    async fn put_batch(&self, items: Vec<P2pMailboxItem>) -> P2pMailboxResult<()> {
        let policy = P2pMailboxQuotaPolicy::default();
        let mut replacements = HashMap::with_capacity(items.len());
        for item in items {
            Self::validate_item(&item)?;
            policy.check_item(&item)?;
            replacements.insert(Self::key(&item), item);
        }
        if replacements.is_empty() {
            return Ok(());
        }
        let mut usage: HashMap<(i64, i64), HashMap<i64, u64>> = HashMap::new();
        for item in replacements.values() {
            let devices = usage
                .entry((item.app_id, item.target_account_id))
                .or_default();
            add_payload_usage(devices, item);
        }
        let mut guard = self.items.lock();
        for (key, item) in guard
            .iter()
            .filter(|(key, _)| !replacements.contains_key(*key))
        {
            if let Some(devices) = usage.get_mut(&(key.0, key.1)) {
                add_payload_usage(devices, item);
            }
        }
        for devices in usage.into_values() {
            policy.check_usage(devices.into_values())?;
        }
        guard.extend(replacements);
        Ok(())
    }

    async fn get_state(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
    ) -> P2pMailboxResult<P2pMailboxState> {
        let (item_count, total_size_bytes) = self
            .count_size(app_id, target_account_id, Some(target_device_id))
            .await?;
        Ok(P2pMailboxState {
            app_id,
            target_account_id,
            target_device_id,
            item_count,
            total_size_bytes,
        })
    }

    async fn pull(&self, query: P2pMailboxPullQuery) -> P2pMailboxResult<Vec<P2pMailboxItem>> {
        let mut items: Vec<P2pMailboxItem> = self
            .items
            .lock()
            .values()
            .filter(|item| {
                item.app_id == query.app_id
                    && item.target_account_id == query.target_account_id
                    && item.target_device_id == query.target_device_id
                    && item.expires_at > query.now_ms
                    && (query.include_call_state
                        || item.payload_type
                            != im_protocol::protocol::P2pPayloadTypeValue::P2pPayloadCallState
                                as i32)
            })
            .cloned()
            .collect();
        items.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.item_id.cmp(&right.item_id))
        });
        items.truncate(query.limit);
        Ok(items)
    }

    /// Removes each requested item under one lock and reports the actual removals.
    async fn ack_delete_items(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
        item_ids: Vec<String>,
    ) -> P2pMailboxResult<Vec<String>> {
        let mut removed = Vec::new();
        let mut guard = self.items.lock();
        for item_id in item_ids {
            let key = (app_id, target_account_id, target_device_id, item_id.clone());
            if guard.remove(&key).is_some() {
                removed.push(item_id);
            }
        }
        Ok(removed)
    }

    async fn clear_expired(&self, now_ms: i64) -> P2pMailboxResult<usize> {
        let mut guard = self.items.lock();
        let before = guard.len();
        guard.retain(|_, item| item.expires_at > now_ms);
        Ok(before - guard.len())
    }

    async fn clear_expired_for_app(&self, app_id: i64, now_ms: i64) -> P2pMailboxResult<usize> {
        let mut guard = self.items.lock();
        let before = guard.len();
        guard.retain(|_, item| item.app_id != app_id || item.expires_at > now_ms);
        Ok(before - guard.len())
    }

    async fn count_size(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: Option<i64>,
    ) -> P2pMailboxResult<(usize, u64)> {
        let guard = self.items.lock();
        let mut count = 0;
        let mut total_size = 0;
        for item in guard.values() {
            if item.app_id != app_id || item.target_account_id != target_account_id {
                continue;
            }
            if let Some(device_id) = target_device_id {
                if item.target_device_id != device_id {
                    continue;
                }
            }
            count += 1;
            total_size += item.size_bytes;
        }
        Ok((count, total_size))
    }

    async fn existing_item_ids(
        &self,
        app_id: i64,
        target_account_id: i64,
        target_device_id: i64,
        item_ids: Vec<String>,
    ) -> P2pMailboxResult<Vec<String>> {
        let guard = self.items.lock();
        Ok(item_ids
            .into_iter()
            .filter(|item_id| {
                guard.contains_key(&(app_id, target_account_id, target_device_id, item_id.clone()))
            })
            .collect())
    }
}

/// Adds the current encrypted payload footprint to a device's projected usage.
fn add_payload_usage(devices: &mut HashMap<i64, u64>, item: &P2pMailboxItem) {
    let used = devices.entry(item.target_device_id).or_default();
    *used = used.saturating_add(charged_payload_bytes(item));
}
