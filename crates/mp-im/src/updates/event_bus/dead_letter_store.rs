//! Updates dead-letter records and storage contract.

use std::collections::VecDeque;
use std::sync::Mutex;

use crate::updates::types::{UpdatesEvent, UpdatesStorageError};

/// Dead-letter replay lifecycle status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadLetterStatus {
    Pending,
    Retrying,
    Resolved,
    Terminal,
}

/// Persistent dead-letter record.
#[derive(Debug, Clone)]
pub struct DeadLetterRecord {
    pub id: String,
    pub event: UpdatesEvent,
    pub retry_count: usize,
    pub reason: String,
    pub created_at: i64,
    pub status: DeadLetterStatus,
    pub attempt_count: u32,
    pub last_attempt_at: Option<i64>,
    pub next_retry_at: Option<i64>,
    pub resolved_at: Option<i64>,
    pub last_error: Option<String>,
    pub claim_status: Option<String>,
    pub watermark_may_have_advanced: bool,
    pub delivery_seq_may_have_advanced: bool,
    pub replayed_from_event_id: Option<String>,
}

impl DeadLetterRecord {
    pub fn pending(
        id: String,
        event: UpdatesEvent,
        retry_count: usize,
        reason: String,
        created_at: i64,
    ) -> Self {
        let attempt_count = retry_count.min(u32::MAX as usize) as u32;
        Self {
            id,
            event,
            retry_count,
            reason: reason.clone(),
            created_at,
            status: DeadLetterStatus::Pending,
            attempt_count,
            last_attempt_at: None,
            next_retry_at: Some(created_at),
            resolved_at: None,
            last_error: Some(reason),
            claim_status: None,
            watermark_may_have_advanced: false,
            delivery_seq_may_have_advanced: false,
            replayed_from_event_id: None,
        }
    }

    /// Tests pending records and interrupted replays against the same deadline.
    pub(super) fn replay_due(&self, now: i64) -> bool {
        matches!(
            self.status,
            DeadLetterStatus::Pending | DeadLetterStatus::Retrying
        ) && self.next_retry_at.is_some_and(|deadline| deadline <= now)
    }
}

/// Identifies one replay claim, including the deadline for recovering an interrupted worker.
#[derive(Debug)]
pub struct DeadLetterReplayLease {
    pub id: String,
    pub app_id: i64,
    pub created_at: i64,
    pub attempt_count: u32,
    pub expires_at: i64,
}

impl DeadLetterReplayLease {
    /// Builds the candidate lease used by both stores before their conditional write.
    pub fn from_candidate(record: &DeadLetterRecord, now: i64, expires_at: i64) -> Option<Self> {
        (expires_at > now && record.replay_due(now)).then(|| Self {
            id: record.id.clone(),
            app_id: record.event.app_id(),
            created_at: record.created_at,
            attempt_count: record.attempt_count.saturating_add(1),
            expires_at,
        })
    }
}

/// State to persist when the current replay owner has finished.
pub enum DeadLetterReplayOutcome<'a> {
    Resolved(i64),
    Terminal(&'a str),
    Retry { next_retry_at: i64, error: &'a str },
}

impl<'a> DeadLetterReplayOutcome<'a> {
    /// Derives the state stored by both the in-memory and PostgreSQL implementations.
    pub(super) fn transition(
        self,
        lease: &DeadLetterReplayLease,
    ) -> (
        DeadLetterStatus,
        Option<i64>,
        Option<i64>,
        Option<&'a str>,
        u32,
    ) {
        match self {
            Self::Resolved(at) => (
                DeadLetterStatus::Resolved,
                Some(at),
                None,
                None,
                lease.attempt_count,
            ),
            Self::Terminal(error) => (
                DeadLetterStatus::Terminal,
                None,
                None,
                Some(error),
                lease.attempt_count,
            ),
            Self::Retry {
                next_retry_at,
                error,
            } => (
                DeadLetterStatus::Pending,
                None,
                Some(next_retry_at),
                Some(error),
                lease.attempt_count.saturating_add(1),
            ),
        }
    }
}

/// DLQ storage trait.
pub trait DeadLetterStore: Send + Sync {
    fn save(&self, record: DeadLetterRecord) -> Result<(), UpdatesStorageError>;
    fn list(&self, limit: usize) -> Result<Vec<DeadLetterRecord>, UpdatesStorageError>;
    fn take(&self, id: &str) -> Result<Option<DeadLetterRecord>, UpdatesStorageError>;
    fn purge_older_than(&self, unix_ts: i64) -> Result<usize, UpdatesStorageError>;
    fn len(&self) -> Result<usize, UpdatesStorageError>;
    fn is_empty(&self) -> Result<bool, UpdatesStorageError> {
        Ok(self.len()? == 0)
    }

    /// Lists due pending records and expired replay claims.
    fn list_replay_due(
        &self,
        now: i64,
        limit: usize,
    ) -> Result<Vec<DeadLetterRecord>, UpdatesStorageError> {
        self.list_due(now, limit)
    }

    /// Claims the observed record if its lifecycle state and schedule still match.
    fn claim_replay(
        &self,
        _candidate: &DeadLetterRecord,
        _now: i64,
        _expires_at: i64,
    ) -> Result<Option<DeadLetterReplayLease>, UpdatesStorageError> {
        Err(UpdatesStorageError::Unavailable(
            "atomic dead-letter replay is not implemented for this backend".to_string(),
        ))
    }

    /// Applies the outcome if this lease still owns the record.
    fn finish_replay(
        &self,
        _lease: &DeadLetterReplayLease,
        _outcome: DeadLetterReplayOutcome<'_>,
    ) -> Result<bool, UpdatesStorageError> {
        Err(UpdatesStorageError::Unavailable(
            "atomic dead-letter replay is not implemented for this backend".to_string(),
        ))
    }

    fn list_due(
        &self,
        _now_unix_seconds: i64,
        _limit: usize,
    ) -> Result<Vec<DeadLetterRecord>, UpdatesStorageError> {
        Err(UpdatesStorageError::Unavailable(
            "dead letter lifecycle list_due is not implemented for this backend".to_string(),
        ))
    }

    fn mark_retrying(
        &self,
        _id: &str,
        _attempt: u32,
        _next_retry_at: i64,
    ) -> Result<(), UpdatesStorageError> {
        Err(UpdatesStorageError::Unavailable(
            "dead letter lifecycle mark_retrying is not implemented for this backend".to_string(),
        ))
    }

    fn mark_resolved(&self, _id: &str, _resolved_at: i64) -> Result<(), UpdatesStorageError> {
        Err(UpdatesStorageError::Unavailable(
            "dead letter lifecycle mark_resolved is not implemented for this backend".to_string(),
        ))
    }

    fn mark_terminal(&self, _id: &str, _reason: &str) -> Result<(), UpdatesStorageError> {
        Err(UpdatesStorageError::Unavailable(
            "dead letter lifecycle mark_terminal is not implemented for this backend".to_string(),
        ))
    }

    fn append_attempt(
        &self,
        _id: &str,
        _last_error: &str,
        _next_retry_at: Option<i64>,
    ) -> Result<(), UpdatesStorageError> {
        Err(UpdatesStorageError::Unavailable(
            "dead letter lifecycle append_attempt is not implemented for this backend".to_string(),
        ))
    }
}

/// In-memory DLQ store (default/fallback).
#[derive(Debug)]
pub struct InMemoryDeadLetterStore {
    max_records: usize,
    records: Mutex<VecDeque<DeadLetterRecord>>,
}

impl InMemoryDeadLetterStore {
    pub fn new(max_records: usize) -> Self {
        Self {
            max_records: max_records.max(1),
            records: Mutex::new(VecDeque::new()),
        }
    }
}

impl DeadLetterStore for InMemoryDeadLetterStore {
    fn save(&self, record: DeadLetterRecord) -> Result<(), UpdatesStorageError> {
        let mut guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable("dlq memory lock poisoned".to_string())
        })?;
        guard.push_back(record);
        while guard.len() > self.max_records {
            guard.pop_front();
        }
        Ok(())
    }

    fn list(&self, limit: usize) -> Result<Vec<DeadLetterRecord>, UpdatesStorageError> {
        let guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable("dlq memory lock poisoned".to_string())
        })?;
        let take = limit.max(1);
        Ok(guard.iter().rev().take(take).cloned().collect())
    }

    fn take(&self, id: &str) -> Result<Option<DeadLetterRecord>, UpdatesStorageError> {
        let mut guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable("dlq memory lock poisoned".to_string())
        })?;
        if let Some(index) = guard.iter().position(|r| r.id == id) {
            Ok(guard.remove(index))
        } else {
            Ok(None)
        }
    }

    fn purge_older_than(&self, unix_ts: i64) -> Result<usize, UpdatesStorageError> {
        let mut guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable("dlq memory lock poisoned".to_string())
        })?;
        let before = guard.len();
        guard.retain(|r| r.created_at >= unix_ts);
        Ok(before.saturating_sub(guard.len()))
    }

    fn len(&self) -> Result<usize, UpdatesStorageError> {
        let guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable("dlq memory lock poisoned".to_string())
        })?;
        Ok(guard.len())
    }

    fn list_due(
        &self,
        now_unix_seconds: i64,
        limit: usize,
    ) -> Result<Vec<DeadLetterRecord>, UpdatesStorageError> {
        let guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable("dlq memory lock poisoned".to_string())
        })?;
        Ok(guard
            .iter()
            .filter(|record| {
                record.status == DeadLetterStatus::Pending
                    && record
                        .next_retry_at
                        .is_some_and(|ts| ts <= now_unix_seconds)
            })
            .take(limit.max(1))
            .cloned()
            .collect())
    }

    fn list_replay_due(
        &self,
        now: i64,
        limit: usize,
    ) -> Result<Vec<DeadLetterRecord>, UpdatesStorageError> {
        let guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable("dlq memory lock poisoned".to_string())
        })?;
        Ok(guard
            .iter()
            .filter(|record| record.replay_due(now))
            .take(limit.max(1))
            .cloned()
            .collect())
    }

    fn claim_replay(
        &self,
        candidate: &DeadLetterRecord,
        now: i64,
        expires_at: i64,
    ) -> Result<Option<DeadLetterReplayLease>, UpdatesStorageError> {
        let Some(lease) = DeadLetterReplayLease::from_candidate(candidate, now, expires_at) else {
            return Ok(None);
        };
        let claimed = self.update_replay(&lease, |record| {
            if record.status != candidate.status
                || record.attempt_count != candidate.attempt_count
                || record.next_retry_at != candidate.next_retry_at
            {
                return false;
            }
            record.status = DeadLetterStatus::Retrying;
            record.attempt_count = lease.attempt_count;
            record.retry_count = lease.attempt_count as usize;
            record.last_attempt_at = Some(now);
            record.next_retry_at = Some(lease.expires_at);
            true
        })?;
        Ok(claimed.then_some(lease))
    }

    fn finish_replay(
        &self,
        lease: &DeadLetterReplayLease,
        outcome: DeadLetterReplayOutcome<'_>,
    ) -> Result<bool, UpdatesStorageError> {
        let (status, resolved_at, retry_at, last_error, attempt_count) = outcome.transition(lease);
        self.update_replay(lease, |record| {
            if record.status != DeadLetterStatus::Retrying
                || record.attempt_count != lease.attempt_count
                || record.next_retry_at != Some(lease.expires_at)
            {
                return false;
            }
            record.status = status;
            record.resolved_at = resolved_at;
            record.next_retry_at = retry_at;
            record.attempt_count = attempt_count;
            record.retry_count = attempt_count as usize;
            if let Some(error) = last_error {
                record.last_error = Some(error.to_owned());
            }
            true
        })
    }

    fn mark_retrying(
        &self,
        id: &str,
        attempt: u32,
        next_retry_at: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.update_record(id, |record| {
            record.status = DeadLetterStatus::Retrying;
            record.attempt_count = attempt;
            record.retry_count = attempt as usize;
            record.last_attempt_at = Some(next_retry_at);
            record.next_retry_at = Some(next_retry_at);
        })
    }

    fn mark_resolved(&self, id: &str, resolved_at: i64) -> Result<(), UpdatesStorageError> {
        self.update_record(id, |record| {
            record.status = DeadLetterStatus::Resolved;
            record.resolved_at = Some(resolved_at);
            record.next_retry_at = None;
        })
    }

    fn mark_terminal(&self, id: &str, reason: &str) -> Result<(), UpdatesStorageError> {
        self.update_record(id, |record| {
            record.status = DeadLetterStatus::Terminal;
            record.next_retry_at = None;
            record.last_error = Some(reason.to_string());
        })
    }

    fn append_attempt(
        &self,
        id: &str,
        last_error: &str,
        next_retry_at: Option<i64>,
    ) -> Result<(), UpdatesStorageError> {
        self.update_record(id, |record| {
            record.status = DeadLetterStatus::Pending;
            record.attempt_count = record.attempt_count.saturating_add(1);
            record.retry_count = record.attempt_count as usize;
            record.last_attempt_at = next_retry_at;
            record.next_retry_at = next_retry_at;
            record.last_error = Some(last_error.to_string());
        })
    }
}

impl InMemoryDeadLetterStore {
    /// Checks the row identity under the mutex before applying an ownership transition.
    fn update_replay(
        &self,
        lease: &DeadLetterReplayLease,
        update: impl FnOnce(&mut DeadLetterRecord) -> bool,
    ) -> Result<bool, UpdatesStorageError> {
        let mut records = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable("dlq memory lock poisoned".to_string())
        })?;
        Ok(records
            .iter_mut()
            .find(|record| {
                record.id == lease.id
                    && record.created_at == lease.created_at
                    && record.event.app_id() == lease.app_id
            })
            .is_some_and(update))
    }

    fn update_record<F>(&self, id: &str, update: F) -> Result<(), UpdatesStorageError>
    where
        F: FnOnce(&mut DeadLetterRecord),
    {
        let mut guard = self.records.lock().map_err(|_| {
            UpdatesStorageError::Unavailable("dlq memory lock poisoned".to_string())
        })?;
        let Some(record) = guard.iter_mut().find(|record| record.id == id) else {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "dead letter record not found: {id}"
            )));
        };
        update(record);
        Ok(())
    }
}

/// Current Unix time in seconds for dead-letter scheduling.
pub fn now_unix_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::UkUpdate;

    fn write_pts_event(event_id: &str) -> UpdatesEvent {
        UpdatesEvent::WritePts(crate::updates::types::UpdateMessage {
            app_id: 9,
            channel_id: None,
            user_id: 42,
            device_id: 3,
            pts: 1,
            qts: 0,
            seq: 1,
            pts_count: 1,
            qts_count: 0,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
            event_id: Some(event_id.to_string()),
            update: UkUpdate { kind: None },
        })
    }

    fn pending_dead_letter(id: &str, next_retry_at: i64) -> DeadLetterRecord {
        DeadLetterRecord {
            id: id.to_string(),
            event: write_pts_event(id),
            retry_count: 0,
            reason: "PTS_STORE_DOWN".to_string(),
            created_at: 1_000,
            status: DeadLetterStatus::Pending,
            attempt_count: 0,
            last_attempt_at: None,
            next_retry_at: Some(next_retry_at),
            resolved_at: None,
            last_error: Some("PTS_STORE_DOWN".to_string()),
            claim_status: Some("claimed".to_string()),
            watermark_may_have_advanced: true,
            delivery_seq_may_have_advanced: false,
            replayed_from_event_id: None,
        }
    }

    #[test]
    fn memory_dead_letter_store_lists_due_and_marks_states() {
        let store = InMemoryDeadLetterStore::new(10);
        store
            .save(pending_dead_letter("due", 100))
            .expect("save due record");
        store
            .save(pending_dead_letter("future", 900))
            .expect("save future record");

        let due = store.list_due(200, 10).expect("list due");
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, "due");
        assert_eq!(due[0].status, DeadLetterStatus::Pending);
        assert_eq!(due[0].attempt_count, 0);
        assert_eq!(due[0].next_retry_at, Some(100));
        assert_eq!(due[0].claim_status.as_deref(), Some("claimed"));
        assert!(due[0].watermark_may_have_advanced);
        assert!(!due[0].delivery_seq_may_have_advanced);

        store.mark_retrying("due", 1, 300).expect("mark retrying");
        assert!(
            store
                .list_due(400, 10)
                .expect("retrying not due")
                .is_empty(),
            "retrying records must not be returned as due"
        );

        store
            .append_attempt("due", "PTS_STILL_DOWN", Some(450))
            .expect("append attempt");
        let retry_due = store.list_due(500, 10).expect("rescheduled due");
        assert_eq!(retry_due.len(), 1);
        assert_eq!(retry_due[0].id, "due");
        assert_eq!(retry_due[0].status, DeadLetterStatus::Pending);
        assert_eq!(retry_due[0].attempt_count, 2);
        assert_eq!(retry_due[0].last_error.as_deref(), Some("PTS_STILL_DOWN"));
        assert_eq!(
            retry_due[0].reason, "PTS_STORE_DOWN",
            "append_attempt must not overwrite the original reason"
        );

        store.mark_resolved("due", 600).expect("mark resolved");
        let records = store.list(10).expect("list records");
        let resolved = records
            .iter()
            .find(|record| record.id == "due")
            .expect("resolved record exists");
        assert_eq!(resolved.status, DeadLetterStatus::Resolved);
        assert_eq!(resolved.resolved_at, Some(600));
        assert!(store
            .list_due(700, 10)
            .expect("resolved not due")
            .is_empty());

        store
            .mark_terminal("future", "manual_review_required")
            .expect("mark terminal");
        let records = store.list(10).expect("list terminal");
        let terminal = records
            .iter()
            .find(|record| record.id == "future")
            .expect("terminal record exists");
        assert_eq!(terminal.status, DeadLetterStatus::Terminal);
        assert_eq!(
            terminal.last_error.as_deref(),
            Some("manual_review_required")
        );
        assert!(store
            .list_due(800, 10)
            .expect("terminal not due")
            .is_empty());
    }
}
