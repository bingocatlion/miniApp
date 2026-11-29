//! 外部推送失败记录存储。
//!
//! 该模块记录 APNS / FCM 等外部 provider 的终态失败，避免只依赖临时日志定位。

use std::collections::VecDeque;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::endpoint::DeviceTokenEndpointKey;
use crate::updates::types::{PushType, UpdatesStorageError};

/// 外部推送失败记录状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalPushFailureStatus {
    Pending,
    Retrying,
    Succeeded,
    Terminal,
}

impl ExternalPushFailureStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Retrying => "retrying",
            Self::Succeeded => "succeeded",
            // Catalog push_outbox vocabulary (ck_external_push_failures_status, S4-C08): a terminal failure is
            // stored as `failed`; `next_retry_at_or_status` keeps its `terminal:<reason>` detail text.
            Self::Terminal => "failed",
        }
    }
}

/// Exact physical endpoint identity captured when a push failure is recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalPushEndpointIdentity {
    pub key: DeviceTokenEndpointKey,
    pub version: u64,
}

impl ExternalPushEndpointIdentity {
    /// Build a fencing identity from the resolved endpoint metadata.
    pub fn new(key: DeviceTokenEndpointKey, version: u64) -> Self {
        Self { key, version }
    }

    /// Match the exact endpoint key and version returned by a fresh resolver read.
    pub fn matches(&self, key: &DeviceTokenEndpointKey, version: u64) -> bool {
        self.key == *key && self.version == version
    }

    /// Adds the stable physical endpoint scope without binding an event to a token version.
    pub fn scope_event_id(&self, event_id: &mut String) {
        use sha2::{Digest, Sha256};
        let key = &self.key;
        let scope = format!("{}:{}:{}", key.token_type, key.app_sandbox, key.token_hash);
        event_id.push_str(&format!(":endpoint:{:x}", Sha256::digest(scope)));
    }
}

/// 外部推送失败记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalPushFailureRecord {
    pub failure_id: String,
    pub app_id: i64,
    pub user_id: i64,
    pub device_ids: Vec<i64>,
    pub device_id: Option<i64>,
    pub push_type: PushType,
    pub provider: String,
    pub endpoint_identity: Option<ExternalPushEndpointIdentity>,
    pub provider_error: String,
    pub event_id_or_msg_id: Option<String>,
    pub attempt_count: u32,
    pub first_failed_at: i64,
    pub last_failed_at: i64,
    pub next_retry_at: Option<i64>,
    pub status: ExternalPushFailureStatus,
    pub last_error: Option<String>,
    pub next_retry_at_or_status: String,
}

impl ExternalPushFailureRecord {
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub fn terminal(
        app_id: i64,
        user_id: i64,
        device_ids: Vec<i64>,
        device_id: Option<i64>,
        push_type: PushType,
        provider: impl Into<String>,
        provider_error: impl Into<String>,
        first_failed_at: i64,
        reason: impl Into<String>,
    ) -> Self {
        let provider = provider.into();
        let provider_error = provider_error.into();
        let reason = reason.into();
        let failure_id = build_failure_id(
            app_id,
            user_id,
            device_id,
            push_type,
            None,
            provider.as_str(),
        );
        Self {
            failure_id,
            app_id,
            user_id,
            device_ids,
            device_id,
            push_type,
            provider,
            endpoint_identity: None,
            provider_error: provider_error.clone(),
            event_id_or_msg_id: None,
            attempt_count: 0,
            first_failed_at,
            last_failed_at: first_failed_at,
            next_retry_at: None,
            status: ExternalPushFailureStatus::Terminal,
            last_error: Some(provider_error),
            next_retry_at_or_status: format!("terminal:{reason}"),
        }
    }

    /// Schedules the first retry under a stable message and endpoint identity.
    pub fn schedule_retry(mut self, mut event_id: String, due: i64) -> Self {
        if let Some(endpoint) = &self.endpoint_identity {
            endpoint.scope_event_id(&mut event_id);
        }
        self.event_id_or_msg_id = Some(event_id);
        self.failure_id = build_failure_id(
            self.app_id,
            self.user_id,
            self.device_id,
            self.push_type,
            self.event_id_or_msg_id.as_deref(),
            &self.provider,
        );
        self.status = ExternalPushFailureStatus::Pending;
        self.next_retry_at = Some(due);
        self.next_retry_at_or_status = format!("pending:{due}");
        self
    }

    /// Build the durable failure idempotency key from the event scope.
    pub fn failure_key(&self) -> String {
        format!(
            "{}:{}:{}:{:?}:{}:{}",
            self.app_id,
            self.user_id,
            self.device_id.unwrap_or_default(),
            self.push_type,
            self.event_id_or_msg_id.as_deref().unwrap_or("none"),
            self.provider
        )
    }
}

fn build_failure_id(
    app_id: i64,
    user_id: i64,
    device_id: Option<i64>,
    push_type: PushType,
    event_id_or_msg_id: Option<&str>,
    provider: &str,
) -> String {
    format!(
        "external-push:{}",
        [
            app_id.to_string(),
            user_id.to_string(),
            device_id.unwrap_or_default().to_string(),
            format!("{:?}", push_type),
            event_id_or_msg_id.unwrap_or("none").to_string(),
            provider.to_string(),
        ]
        .join(":")
    )
}

/// Reserved event namespace for persisted v2 private-message notifications.
#[cfg(any(feature = "external-push", feature = "postgres"))]
pub(crate) const CANONICAL_DM_RETRY_PREFIX: &str = "v2-dm:pts:";

/// State to persist when the worker finishes one claimed attempt.
pub enum ExternalPushRetryOutcome<'a> {
    Succeeded,
    Terminal(&'a str),
    Pending { due: i64, error: &'a str },
}

/// 外部推送失败记录存储 trait。
pub trait ExternalPushFailureStore: Send + Sync + std::fmt::Debug {
    /// 该 store 的 `claim_retrying(...)` 是否具备可用于多 worker 的原子 CAS 语义。
    ///
    /// 默认返回 false，防止新后端仅满足 trait 编译但实际 claim 不是原子条件更新时
    /// 被生产启动装配误启用。支持外推 retry worker 的后端必须显式返回 true。
    fn supports_retry_worker_claim_cas(&self) -> bool {
        false
    }

    fn save_failure(&self, record: ExternalPushFailureRecord) -> Result<(), UpdatesStorageError>;

    /// Adds one retry without resetting an existing job for the same delivery.
    fn enqueue_retry(&self, record: ExternalPushFailureRecord) -> Result<(), UpdatesStorageError> {
        self.save_failure(record)
    }
    fn list_failures(
        &self,
        limit: usize,
    ) -> Result<Vec<ExternalPushFailureRecord>, UpdatesStorageError>;
    fn list_due(
        &self,
        now_unix_seconds: i64,
        limit: usize,
    ) -> Result<Vec<ExternalPushFailureRecord>, UpdatesStorageError>;
    fn mark_retrying(
        &self,
        failure_key: &str,
        attempt: u32,
        next_retry_at: i64,
    ) -> Result<(), UpdatesStorageError>;
    fn claim_retrying(
        &self,
        failure_key: &str,
        expected_attempt: u32,
        attempt: u32,
        next_retry_at: i64,
    ) -> Result<bool, UpdatesStorageError>;
    /// Return an expired retry lease to `Pending` before a replacement worker
    /// attempts a fresh CAS claim. Implementations must fence this transition
    /// by both status and attempt count.
    fn recover_expired_retrying(
        &self,
        failure_key: &str,
        expected_attempt: u32,
        now_unix_seconds: i64,
    ) -> Result<bool, UpdatesStorageError>;
    fn reschedule_pending(
        &self,
        failure_key: &str,
        attempt: u32,
        next_retry_at: i64,
        last_error: &str,
    ) -> Result<(), UpdatesStorageError>;
    fn mark_succeeded(&self, failure_key: &str) -> Result<(), UpdatesStorageError>;
    fn mark_terminal(&self, failure_key: &str, reason: &str) -> Result<(), UpdatesStorageError>;

    /// Persists the result of a claimed attempt. Stores with lease fencing override this.
    fn settle_attempt(
        &self,
        key: &str,
        attempt: u32,
        outcome: ExternalPushRetryOutcome<'_>,
    ) -> Result<bool, UpdatesStorageError> {
        match outcome {
            ExternalPushRetryOutcome::Succeeded => self.mark_succeeded(key)?,
            ExternalPushRetryOutcome::Terminal(reason) => self.mark_terminal(key, reason)?,
            ExternalPushRetryOutcome::Pending { due, error } => {
                self.reschedule_pending(key, attempt, due, error)?;
            }
        }
        Ok(true)
    }

    fn len(&self) -> Result<usize, UpdatesStorageError>;
    fn is_empty(&self) -> Result<bool, UpdatesStorageError> {
        Ok(self.len()? == 0)
    }
}

/// 内存失败记录存储，用于开发、测试和无持久后端时的保底可观测性。
#[derive(Debug)]
pub struct InMemoryExternalPushFailureStore {
    max_records: usize,
    records: Mutex<VecDeque<ExternalPushFailureRecord>>,
}

impl InMemoryExternalPushFailureStore {
    pub fn new(max_records: usize) -> Self {
        Self {
            max_records: max_records.max(1),
            records: Mutex::new(VecDeque::new()),
        }
    }
    /// Inserts a bounded record and checks duplicate queue jobs under the same lock.
    fn insert(
        &self,
        record: ExternalPushFailureRecord,
        once: bool,
    ) -> Result<(), UpdatesStorageError> {
        let mut guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable(
                "external push failure store lock poisoned".to_string(),
            )
        })?;
        if once {
            let key = record.failure_key();
            if guard.iter().any(|existing| existing.failure_key() == key) {
                return Ok(());
            }
        }
        guard.push_back(record);
        while guard.len() > self.max_records {
            guard.pop_front();
        }
        Ok(())
    }
}

impl ExternalPushFailureStore for InMemoryExternalPushFailureStore {
    fn supports_retry_worker_claim_cas(&self) -> bool {
        true
    }

    fn save_failure(&self, record: ExternalPushFailureRecord) -> Result<(), UpdatesStorageError> {
        self.insert(record, false)
    }

    /// Keeps the original retry schedule when another event copy queues the same job.
    fn enqueue_retry(&self, record: ExternalPushFailureRecord) -> Result<(), UpdatesStorageError> {
        self.insert(record, true)
    }

    fn list_failures(
        &self,
        limit: usize,
    ) -> Result<Vec<ExternalPushFailureRecord>, UpdatesStorageError> {
        let guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable(
                "external push failure store lock poisoned".to_string(),
            )
        })?;
        Ok(guard.iter().rev().take(limit.max(1)).cloned().collect())
    }

    fn list_due(
        &self,
        now_unix_seconds: i64,
        limit: usize,
    ) -> Result<Vec<ExternalPushFailureRecord>, UpdatesStorageError> {
        let guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable(
                "external push failure store lock poisoned".to_string(),
            )
        })?;
        Ok(guard
            .iter()
            .filter(|record| retry_due_at(record).is_some_and(|ts| ts <= now_unix_seconds))
            .take(limit.max(1))
            .cloned()
            .collect())
    }

    fn mark_retrying(
        &self,
        failure_key: &str,
        attempt: u32,
        next_retry_at: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.update_record(failure_key, |record| {
            record.status = ExternalPushFailureStatus::Retrying;
            record.attempt_count = attempt;
            record.next_retry_at = Some(next_retry_at);
            record.next_retry_at_or_status = format!("retrying:{attempt}:{next_retry_at}");
        })
    }

    fn claim_retrying(
        &self,
        failure_key: &str,
        expected_attempt: u32,
        attempt: u32,
        next_retry_at: i64,
    ) -> Result<bool, UpdatesStorageError> {
        self.claim_record(failure_key, expected_attempt, |record| {
            record.status = ExternalPushFailureStatus::Retrying;
            record.attempt_count = attempt;
            record.next_retry_at = Some(next_retry_at);
            record.next_retry_at_or_status = format!("retrying:{attempt}:{next_retry_at}");
        })
    }

    fn recover_expired_retrying(
        &self,
        failure_key: &str,
        expected_attempt: u32,
        now_unix_seconds: i64,
    ) -> Result<bool, UpdatesStorageError> {
        let mut guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable(
                "external push failure store lock poisoned".to_string(),
            )
        })?;
        let Some(record) = guard
            .iter_mut()
            .rev()
            .find(|record| record.failure_key() == failure_key)
        else {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "external push failure record not found: {failure_key}"
            )));
        };
        if record.status != ExternalPushFailureStatus::Retrying
            || record.attempt_count != expected_attempt
            || record
                .next_retry_at
                .is_none_or(|lease_until| lease_until > now_unix_seconds)
        {
            return Ok(false);
        }
        record.status = ExternalPushFailureStatus::Pending;
        record.next_retry_at = Some(now_unix_seconds);
        record.next_retry_at_or_status = format!("pending:{now_unix_seconds}");
        Ok(true)
    }

    fn reschedule_pending(
        &self,
        failure_key: &str,
        attempt: u32,
        next_retry_at: i64,
        last_error: &str,
    ) -> Result<(), UpdatesStorageError> {
        self.update_record(failure_key, |record| {
            record.status = ExternalPushFailureStatus::Pending;
            record.attempt_count = attempt;
            record.last_failed_at = next_retry_at;
            record.next_retry_at = Some(next_retry_at);
            record.last_error = Some(last_error.to_string());
            record.provider_error = last_error.to_string();
            record.next_retry_at_or_status = format!("pending:{next_retry_at}");
        })
    }

    fn mark_succeeded(&self, failure_key: &str) -> Result<(), UpdatesStorageError> {
        self.update_record(failure_key, |record| {
            record.status = ExternalPushFailureStatus::Succeeded;
            record.next_retry_at = None;
            record.next_retry_at_or_status = "succeeded".to_string();
        })
    }

    fn mark_terminal(&self, failure_key: &str, reason: &str) -> Result<(), UpdatesStorageError> {
        self.update_record(failure_key, |record| {
            record.status = ExternalPushFailureStatus::Terminal;
            record.next_retry_at = None;
            record.last_error = Some(reason.to_string());
            record.next_retry_at_or_status = format!("terminal:{reason}");
        })
    }

    fn len(&self) -> Result<usize, UpdatesStorageError> {
        let guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable(
                "external push failure store lock poisoned".to_string(),
            )
        })?;
        Ok(guard.len())
    }
}

impl InMemoryExternalPushFailureStore {
    fn update_record<F>(&self, failure_key: &str, update: F) -> Result<(), UpdatesStorageError>
    where
        F: FnOnce(&mut ExternalPushFailureRecord),
    {
        let mut guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable(
                "external push failure store lock poisoned".to_string(),
            )
        })?;
        let Some(record) = guard
            .iter_mut()
            .rev()
            .find(|record| record.failure_key() == failure_key)
        else {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "external push failure record not found: {failure_key}"
            )));
        };
        update(record);
        Ok(())
    }

    fn claim_record<F>(
        &self,
        failure_key: &str,
        expected_attempt: u32,
        update: F,
    ) -> Result<bool, UpdatesStorageError>
    where
        F: FnOnce(&mut ExternalPushFailureRecord),
    {
        let mut guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable(
                "external push failure store lock poisoned".to_string(),
            )
        })?;
        let Some(record) = guard
            .iter_mut()
            .rev()
            .find(|record| record.failure_key() == failure_key)
        else {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "external push failure record not found: {failure_key}"
            )));
        };
        if record.status != ExternalPushFailureStatus::Pending
            || record.attempt_count != expected_attempt
        {
            return Ok(false);
        }
        update(record);
        Ok(true)
    }
}

fn retry_due_at(record: &ExternalPushFailureRecord) -> Option<i64> {
    if !matches!(
        record.status,
        ExternalPushFailureStatus::Pending | ExternalPushFailureStatus::Retrying
    ) {
        return None;
    }
    let prefix = match record.status {
        ExternalPushFailureStatus::Pending => "pending:",
        ExternalPushFailureStatus::Retrying => "retrying:",
        ExternalPushFailureStatus::Succeeded | ExternalPushFailureStatus::Terminal => return None,
    };
    record.next_retry_at.or_else(|| {
        record
            .next_retry_at_or_status
            .strip_prefix(prefix)
            .and_then(|value| value.rsplit(':').next())
            .and_then(|value| value.parse::<i64>().ok())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(device_id: i64) -> ExternalPushFailureRecord {
        ExternalPushFailureRecord::terminal(
            9,
            42,
            vec![device_id],
            Some(device_id),
            PushType::PtsUpdate,
            "fcm",
            "FCM_DOWN",
            1_700_000_000,
            "provider_unavailable",
        )
    }

    fn pending_record(device_id: i64, next_retry_at: i64) -> ExternalPushFailureRecord {
        let mut record = record(device_id);
        record.status = ExternalPushFailureStatus::Pending;
        record.next_retry_at = Some(next_retry_at);
        record.next_retry_at_or_status = format!("pending:{next_retry_at}");
        record
    }

    #[test]
    fn in_memory_external_push_failure_store_caps_and_lists_newest_first() {
        let store = InMemoryExternalPushFailureStore::new(2);
        store.save_failure(record(1)).unwrap();
        store.save_failure(record(2)).unwrap();
        store.save_failure(record(3)).unwrap();

        assert_eq!(store.len().unwrap(), 2);
        let records = store.list_failures(10).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].device_id, Some(3));
        assert_eq!(records[1].device_id, Some(2));
    }

    #[test]
    fn external_push_failure_store_lifecycle_lists_due_and_marks_states() {
        let store = InMemoryExternalPushFailureStore::new(10);
        store.save_failure(pending_record(1, 100)).unwrap();

        let due = store.list_due(150, 10).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].device_id, Some(1));

        store
            .mark_retrying(&due[0].failure_key(), 2, 250)
            .expect("mark retrying");
        assert!(store.list_due(249, 10).unwrap().is_empty());

        store
            .reschedule_pending(&due[0].failure_key(), 2, 300, "FCM_TRANSIENT")
            .expect("reschedule pending");
        let due_again = store.list_due(300, 10).unwrap();
        assert_eq!(due_again.len(), 1);
        assert_eq!(due_again[0].status, ExternalPushFailureStatus::Pending);
        assert_eq!(due_again[0].attempt_count, 2);
        assert_eq!(due_again[0].last_error.as_deref(), Some("FCM_TRANSIENT"));

        store
            .mark_succeeded(&due[0].failure_key())
            .expect("mark succeeded");
        assert!(store.list_due(1_000, 10).unwrap().is_empty());

        let latest = store.list_failures(10).unwrap();
        assert_eq!(latest[0].next_retry_at_or_status, "succeeded");
    }

    #[test]
    fn external_push_failure_store_claim_retrying_rejects_stale_due_snapshot() {
        let store = InMemoryExternalPushFailureStore::new(10);
        let record = pending_record(1, 100);
        let failure_key = record.failure_key();
        store.save_failure(record).unwrap();

        assert!(store.claim_retrying(&failure_key, 0, 1, 160).unwrap());
        assert!(!store.claim_retrying(&failure_key, 0, 1, 160).unwrap());
        assert!(!store.claim_retrying(&failure_key, 1, 2, 220).unwrap());
    }

    #[test]
    fn external_push_failure_store_succeeded_and_terminal_records_are_not_due() {
        let store = InMemoryExternalPushFailureStore::new(10);
        let pending = pending_record(1, 100);
        let pending_key = pending.failure_key();
        store.save_failure(pending).unwrap();
        store.mark_succeeded(&pending_key).unwrap();

        let terminal = pending_record(2, 100);
        let terminal_key = terminal.failure_key();
        store.save_failure(terminal).unwrap();
        store
            .mark_terminal(&terminal_key, "provider_disabled")
            .unwrap();

        assert!(store.list_due(1_000, 10).unwrap().is_empty());
        let latest = store.list_failures(10).unwrap();
        assert_eq!(
            latest[0].next_retry_at_or_status,
            "terminal:provider_disabled"
        );
        assert_eq!(latest[1].next_retry_at_or_status, "succeeded");
    }

    #[test]
    fn external_push_failure_record_has_explicit_retry_fields_and_event_scoped_key() {
        let mut record = pending_record(9, 300);
        record.event_id_or_msg_id = Some("event-9".to_string());
        record.attempt_count = 2;
        record.last_failed_at = 1_700_000_100;
        record.next_retry_at = Some(300);
        record.status = ExternalPushFailureStatus::Pending;
        record.last_error = Some("FCM_DOWN".to_string());

        assert!(record.failure_id.starts_with("external-push:"));
        assert!(record.failure_key().contains("event-9"));
        assert_eq!(record.event_id_or_msg_id.as_deref(), Some("event-9"));
        assert_eq!(record.attempt_count, 2);
        assert_eq!(record.next_retry_at, Some(300));
        assert_eq!(record.status, ExternalPushFailureStatus::Pending);
        assert_eq!(record.last_error.as_deref(), Some("FCM_DOWN"));
    }
}
