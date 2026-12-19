//! Bounded FIFO state for one application's distribution events.

use std::{collections::VecDeque, path::Path};

use mp_contract::{DistDeviceRegisterRequest, DistEventsBatchRequestEvents};
use serde::{Deserialize, Serialize};

use super::{EVENT_QUEUE_MAX_BYTES, EVENT_QUEUE_MAX_ENTRIES};
use crate::{AppNamespace, SdkError, SdkResult};

mod storage;
use storage::Store;

/// A durable queue scoped to the SDK's host, environment, device and canonical application.
pub struct AppEventQueue {
    store: Store,
    namespace: AppNamespace,
    #[cfg(not(target_arch = "wasm32"))]
    runtime: tokio::runtime::Handle,
}

impl AppEventQueue {
    /// Resolves one application's queue without opening storage or issuing a request.
    pub(crate) fn new(
        root: &Path,
        origin: &str,
        host: &str,
        device: &DistDeviceRegisterRequest,
        namespace: AppNamespace,
        #[cfg(not(target_arch = "wasm32"))] runtime: tokio::runtime::Handle,
    ) -> Self {
        use sha2::{Digest, Sha256};
        let scope = serde_json::to_vec(&[
            origin,
            host,
            &device.device,
            &device.public_key,
            &device.platform,
        ])
        .expect("the device scope contains only strings");
        let name = format!(
            "distribution-events-v1-{}",
            hex::encode(Sha256::digest(&scope))
        );
        let key = format!("evq::v1::{}", namespace.app_id());
        Self {
            store: Store::new(root, &name, key),
            namespace,
            #[cfg(not(target_arch = "wasm32"))]
            runtime,
        }
    }

    /// Durably admits events in order and returns the pending count after FIFO eviction.
    pub async fn enqueue(&self, events: Vec<DistEventsBatchRequestEvents>) -> SdkResult<usize> {
        if events
            .iter()
            .any(|event| event.app_id != self.namespace.app_id())
        {
            return Err(SdkError::InvalidInput(
                "distribution event belongs to another app".into(),
            ));
        }
        self.transact(true, move |pending| pending.append(events))
            .await
    }

    /// Returns the number of pending events in the durable queue.
    pub async fn pending_count(&self) -> SdkResult<usize> {
        self.transact(false, |pending| Ok(pending.records.len()))
            .await
    }

    /// Runs a local state transition on the SDK's executor.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn transact<T: Send + 'static>(
        &self,
        write: bool,
        apply: impl FnOnce(&mut PendingEvents) -> SdkResult<T> + Send + 'static,
    ) -> SdkResult<T> {
        let store = self.store.clone();
        self.runtime
            .spawn_blocking(move || store.transact(write, apply))
            .await
            .map_err(|_| storage::unavailable())?
    }

    /// Runs a local state transition in the browser's IndexedDB transaction.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn transact<T>(
        &self,
        write: bool,
        apply: impl FnOnce(&mut PendingEvents) -> SdkResult<T>,
    ) -> SdkResult<T> {
        self.store.transact(write, apply).await
    }
}

/// The persisted event array in FIFO order and its current delivery fence.
#[derive(Default, Serialize, Deserialize)]
pub(super) struct PendingEvents {
    pub(super) records: VecDeque<DistEventsBatchRequestEvents>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) attempt: Option<Attempt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) retry_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// A bounded lease serializing sends across handles and SDK instances using the same storage.
#[derive(Clone, Copy, Serialize, Deserialize)]
pub(super) struct Attempt {
    pub(super) id: uuid::Uuid,
    pub(super) expires_at: chrono::DateTime<chrono::Utc>,
}

impl PendingEvents {
    /// Adds events and retires the oldest entries that exceed the queue limits.
    pub(super) fn append(&mut self, events: Vec<DistEventsBatchRequestEvents>) -> SdkResult<usize> {
        // Count one separator per entry. The trailing separator is excluded when testing the cap.
        let mut bytes = encoded_len(&self.records)? + usize::from(!self.records.is_empty());
        let mut incoming = Vec::with_capacity(events.len());
        for mut event in events {
            event
                .event_id
                .get_or_insert_with(|| uuid::Uuid::now_v7().to_string());
            let entry_bytes = encoded_len(&event)? + 1;
            if entry_bytes + 1 > EVENT_QUEUE_MAX_BYTES {
                return Err(SdkError::InvalidInput(
                    "distribution event exceeds queue capacity".into(),
                ));
            }
            bytes += entry_bytes;
            incoming.push(event);
        }
        self.records.extend(incoming);
        let mut evicted = 0;
        while self.records.len() > EVENT_QUEUE_MAX_ENTRIES
            || bytes - usize::from(!self.records.is_empty()) > EVENT_QUEUE_MAX_BYTES
        {
            let oldest = self
                .records
                .pop_front()
                .expect("an over-limit queue has an event");
            bytes -= encoded_len(&oldest)? + 1;
            evicted += 1;
        }
        tracing::debug!(
            pending = self.records.len(),
            evicted,
            "bounded distribution event admission"
        );
        Ok(self.records.len())
    }
}

/// Counts the exact serialized queue payload, independent of filesystem and database overhead.
pub(super) fn encoded_len(value: &impl Serialize) -> SdkResult<usize> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .map_err(|_| SdkError::SerializationError("distribution event".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mini_updates::events::EVENT_QUEUE_MAX_ENTRIES;
    use mp_kernel::ids::PublicIdKind;

    /// Produces a catalog-shaped platform event with a distinct submission reference.
    fn event(index: usize, app_id: &str) -> DistEventsBatchRequestEvents {
        DistEventsBatchRequestEvents {
            app_id: app_id.into(),
            event_id: Some(format!("fixture-{index}")),
            locale: "zh-CN".into(),
            reason: None,
            scene: "1001".into(),
            ts: "2026-11-28T03:00:00Z".into(),
            r#type: "launch".into(),
            version_code: 1,
        }
    }

    /// Enforces the serialized byte boundary before touching existing durable state.
    #[test]
    fn should_evict_fifo_by_bytes_and_preserve_existing_events_for_an_oversized_record() {
        // given
        let app_id = PublicIdKind::MiniApp.encode(432);
        let mut queue = PendingEvents::default();
        let mut oldest = event(1, &app_id);
        oldest.reason = Some("a".repeat(EVENT_QUEUE_MAX_BYTES / 2));
        let mut next = event(2, &app_id);
        next.reason = Some("b".repeat(EVENT_QUEUE_MAX_BYTES / 2));
        let mut oversized = event(3, &app_id);
        oversized.reason = Some("c".repeat(EVENT_QUEUE_MAX_BYTES));

        // when
        queue.append(vec![oldest, next]).unwrap();
        let failure = queue.append(vec![oversized]);

        // then
        assert!(matches!(
            failure,
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::InvalidInput(_),
                ..
            })
        ));
        assert_eq!(queue.records.len(), 1);
        assert_eq!(queue.records[0].event_id.as_deref(), Some("fixture-2"));
        assert!(encoded_len(&queue.records).unwrap() <= EVENT_QUEUE_MAX_BYTES);
    }

    /// Reopening the native database restores pending counts without sharing adjacent applications.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn should_restore_fifo_after_reopening_same_namespace_only() {
        // given
        let root = tempfile::tempdir().unwrap();
        let app_id = PublicIdKind::MiniApp.encode(431);
        let adjacent = PublicIdKind::MiniApp.encode(432);
        let device = DistDeviceRegisterRequest {
            device: "fixture".into(),
            public_key: "fixture-key".into(),
            platform: "ios".into(),
            sdk: "fixture-sdk".into(),
        };
        let open = |id: &str, host: &str| {
            AppEventQueue::new(
                root.path(),
                "https://platform.example.test",
                host,
                &device,
                AppNamespace::new(id).unwrap(),
                tokio::runtime::Handle::current(),
            )
        };
        let queue = open(&app_id, "host-1");
        let mut no_id = event(2, &app_id);
        no_id.event_id = None;

        // when
        queue.enqueue(vec![event(1, &app_id), no_id]).await.unwrap();
        drop(queue);

        // then
        let reopened = open(&app_id, "host-1");
        let records = reopened
            .transact(false, |pending| Ok(pending.records.clone()))
            .await
            .unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].event_id.as_deref(), Some("fixture-1"));
        assert_eq!(
            uuid::Uuid::parse_str(records[1].event_id.as_deref().unwrap())
                .unwrap()
                .get_version_num(),
            7
        );
        assert_eq!(open(&adjacent, "host-1").pending_count().await.unwrap(), 0);
        assert_eq!(open(&app_id, "host-2").pending_count().await.unwrap(), 0);
        assert!(reopened.enqueue(vec![event(3, &adjacent)]).await.is_err());
        assert_eq!(reopened.pending_count().await.unwrap(), 2);
    }

    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

    /// Independent browser handles serialize queue writes in a shared IndexedDB transaction.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn should_keep_all_concurrent_browser_writes_after_reopening() {
        // given
        let root = format!("events-wasm-{}", uuid::Uuid::new_v4());
        let app_id = PublicIdKind::MiniApp.encode(431);
        let adjacent = PublicIdKind::MiniApp.encode(432);
        let device = DistDeviceRegisterRequest {
            device: "fixture".into(),
            public_key: "fixture-key".into(),
            platform: "web".into(),
            sdk: "fixture-sdk".into(),
        };
        let open = |id: &str| {
            AppEventQueue::new(
                Path::new(&root),
                "https://platform.example.test",
                "fixture-host",
                &device,
                AppNamespace::new(id).unwrap(),
            )
        };
        let first = open(&app_id);
        let second = open(&app_id);

        // when
        let (first, second) = tokio::join!(
            first.enqueue(vec![event(1, &app_id), event(2, &app_id)]),
            second.enqueue(vec![event(3, &app_id), event(4, &app_id)]),
        );
        let mut counts = [first.unwrap(), second.unwrap()];
        counts.sort_unstable();

        // then
        assert_eq!(counts, [2, 4]);
        assert_eq!(open(&app_id).pending_count().await.unwrap(), 4);
        assert_eq!(open(&adjacent).pending_count().await.unwrap(), 0);
    }

    /// Adding the 5001st event retires only the oldest entry.
    #[test]
    fn should_evict_the_oldest_event_when_the_queue_exceeds_5000() {
        // given
        let mut queue = PendingEvents::default();
        let app_id = PublicIdKind::MiniApp.encode(431);
        let events = (0..EVENT_QUEUE_MAX_ENTRIES)
            .map(|index| event(index, &app_id))
            .collect();

        // when
        assert_eq!(queue.append(events).unwrap(), 5000);
        assert_eq!(queue.append(vec![event(5000, &app_id)]).unwrap(), 5000);

        // then
        assert_eq!(
            queue.records.front().unwrap().event_id.as_deref(),
            Some("fixture-1")
        );
        assert_eq!(
            queue.records.back().unwrap().event_id.as_deref(),
            Some("fixture-5000")
        );
    }
}
