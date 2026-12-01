//! Dead letter replay worker.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::watch;

use super::dead_letter_store::{
    now_unix_ts, DeadLetterRecord, DeadLetterReplayOutcome, DeadLetterStore,
};
use super::write_events::{
    POSTGRES_DEVICE_SEQ_PUBLICATION_PREFIX, POSTGRES_DEVICE_SEQ_REPLAY_PREFIX,
};
use crate::runtime::stop_requested;
#[cfg(feature = "postgres")]
use crate::updates::backends::diesel_unified_backend::DieselUpdatesBackend;
use crate::updates::backends::storage::UpdatesTraitBundle;
use crate::updates::traits::event_bus::UpdatesEventProducer;
use crate::updates::types::{UpdateMessage, UpdatePartitionKey, UpdatesEvent, UpdatesStorageError};
use crate::updates::write::seq_deliverer::SeqDeliverer;
use crate::PeriodicTask;

const REPLAY_LEASE_SECONDS: i64 = 120;

/// Dead-letter replay worker runtime loop config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeadLetterReplayRuntimeConfig {
    pub enabled: bool,
    pub interval: Duration,
}

impl Default for DeadLetterReplayRuntimeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interval: Duration::from_secs(30),
        }
    }
}

impl DeadLetterReplayRuntimeConfig {
    pub fn from_env() -> Self {
        let default = Self::default();
        Self {
            enabled: env_bool("DEAD_LETTER_REPLAY_WORKER_ENABLED", default.enabled),
            interval: Duration::from_secs(env_u64(
                "DEAD_LETTER_REPLAY_WORKER_INTERVAL_SECONDS",
                default.interval.as_secs(),
            )),
        }
    }
}

/// Event type allow-list for automatic dead-letter replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadLetterReplayAllowedTypes {
    values: HashSet<String>,
}

impl DeadLetterReplayAllowedTypes {
    pub fn none() -> Self {
        Self {
            values: HashSet::new(),
        }
    }

    pub fn from_csv(raw: &str) -> Self {
        let values = raw
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        Self { values }
    }

    pub fn allows(&self, event_type: &str) -> bool {
        self.values.contains(event_type)
    }
}

impl Default for DeadLetterReplayAllowedTypes {
    fn default() -> Self {
        Self::none()
    }
}

/// Dead-letter replay worker behavior config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadLetterReplayWorkerConfig {
    pub batch_size: usize,
    pub max_attempts: u32,
    pub base_backoff_seconds: i64,
    pub allowed_types: DeadLetterReplayAllowedTypes,
}

impl Default for DeadLetterReplayWorkerConfig {
    fn default() -> Self {
        Self {
            batch_size: 100,
            max_attempts: 3,
            base_backoff_seconds: 60,
            allowed_types: DeadLetterReplayAllowedTypes::none(),
        }
    }
}

impl DeadLetterReplayWorkerConfig {
    pub fn from_env() -> Self {
        let default = Self::default();
        Self {
            batch_size: env_usize("DEAD_LETTER_REPLAY_WORKER_BATCH_SIZE", default.batch_size),
            max_attempts: env_u32(
                "DEAD_LETTER_REPLAY_WORKER_MAX_ATTEMPTS",
                default.max_attempts,
            ),
            base_backoff_seconds: env_i64(
                "DEAD_LETTER_REPLAY_WORKER_BASE_BACKOFF_SECONDS",
                default.base_backoff_seconds,
            ),
            allowed_types: std::env::var("DEAD_LETTER_REPLAY_ALLOWED_TYPES")
                .ok()
                .map(|raw| DeadLetterReplayAllowedTypes::from_csv(&raw))
                .unwrap_or(default.allowed_types),
        }
    }
}

/// Single replay tick report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeadLetterReplayWorkerReport {
    pub due: usize,
    pub retrying: usize,
    pub resolved: usize,
    pub replayed: usize,
    pub rescheduled: usize,
    pub terminal: usize,
    pub error: usize,
}

/// Metrics sink used by runtime wiring and tests.
pub trait DeadLetterReplayMetricsSink: Send + Sync {
    fn record_dead_letter_replay_report(&self, report: DeadLetterReplayWorkerReport);
}

/// Replays due Updates records through the storage and event producer supplied by the host.
pub struct DeadLetterReplayWorker {
    store: Arc<dyn DeadLetterStore>,
    backend: UpdatesTraitBundle,
    event_producer: Option<Arc<dyn UpdatesEventProducer>>,
    #[cfg(feature = "postgres")]
    postgres_device_seq: Option<Arc<DieselUpdatesBackend>>,
    config: DeadLetterReplayWorkerConfig,
    metrics: Option<Arc<dyn DeadLetterReplayMetricsSink>>,
}

impl std::fmt::Debug for DeadLetterReplayWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeadLetterReplayWorker")
            .field("config", &self.config)
            .field("has_event_producer", &self.event_producer.is_some())
            .finish_non_exhaustive()
    }
}

impl DeadLetterReplayWorker {
    /// Creates a worker that can be ticked directly without an event producer.
    pub fn new(
        store: Arc<dyn DeadLetterStore>,
        backend: UpdatesTraitBundle,
        config: DeadLetterReplayWorkerConfig,
    ) -> Self {
        Self::new_with_runtime_parts(store, backend, None, config, None)
    }

    /// Attaches optional device SEQ publishing and runtime metrics.
    pub fn new_with_runtime_parts(
        store: Arc<dyn DeadLetterStore>,
        backend: UpdatesTraitBundle,
        event_producer: Option<Arc<dyn UpdatesEventProducer>>,
        config: DeadLetterReplayWorkerConfig,
        metrics: Option<Arc<dyn DeadLetterReplayMetricsSink>>,
    ) -> Self {
        Self {
            store,
            backend,
            event_producer,
            #[cfg(feature = "postgres")]
            postgres_device_seq: None,
            config,
            metrics,
        }
    }

    /// Reuses the consumer's native PostgreSQL device batch transaction during recovery.
    #[cfg(feature = "postgres")]
    pub fn with_postgres_device_seq(mut self, postgres: Option<Arc<DieselUpdatesBackend>>) -> Self {
        self.postgres_device_seq = postgres;
        self
    }

    /// Starts the configured loop. Sending or dropping the returned handle stops it.
    pub fn spawn(
        self: Arc<Self>,
        runtime_config: DeadLetterReplayRuntimeConfig,
    ) -> watch::Sender<()> {
        if !runtime_config.enabled {
            return watch::channel(()).0;
        }
        self.spawn_managed(runtime_config.interval).stop_signal()
    }

    /// Starts scheduled replay under a handle that can wait for settlement.
    pub fn spawn_managed(self: Arc<Self>, interval: Duration) -> PeriodicTask {
        PeriodicTask::spawn_blocking_with_stop(
            "dead-letter-replay",
            interval,
            interval,
            move |stop| match self.replay_batch(now_unix_ts(), Some(&stop)) {
                Ok(report) => {
                    if let Some(metrics) = &self.metrics {
                        metrics.record_dead_letter_replay_report(report);
                    }
                }
                Err(error) => {
                    log::warn!("dead letter replay worker tick failed: {error}");
                }
            },
        )
    }

    /// Processes one batch whose retry time has elapsed.
    pub async fn run_once(
        &self,
        now_unix_seconds: i64,
    ) -> Result<DeadLetterReplayWorkerReport, UpdatesStorageError> {
        self.replay_batch(now_unix_seconds, None)
    }

    /// Replays each owned record to completion, checking shutdown before the next claim.
    fn replay_batch(
        &self,
        now_unix_seconds: i64,
        stop: Option<&watch::Receiver<()>>,
    ) -> Result<DeadLetterReplayWorkerReport, UpdatesStorageError> {
        if stop_requested(stop) {
            return Ok(DeadLetterReplayWorkerReport::default());
        }
        let started = Instant::now();
        let due_records = self
            .store
            .list_replay_due(now_unix_seconds, self.config.batch_size)?;
        let mut report = DeadLetterReplayWorkerReport {
            due: due_records.len(),
            ..DeadLetterReplayWorkerReport::default()
        };
        for record in due_records {
            if stop_requested(stop) {
                break;
            }
            let elapsed = i64::try_from(started.elapsed().as_secs()).unwrap_or(i64::MAX);
            self.replay_record(
                record,
                now_unix_seconds.saturating_add(elapsed),
                &mut report,
            )?;
        }
        Ok(report)
    }

    /// Claims, applies and settles the record in the current storage batch.
    fn replay_record(
        &self,
        record: DeadLetterRecord,
        now_unix_seconds: i64,
        report: &mut DeadLetterReplayWorkerReport,
    ) -> Result<(), UpdatesStorageError> {
        let expires_at = now_unix_seconds.saturating_add(REPLAY_LEASE_SECONDS);
        let Some(lease) = self
            .store
            .claim_replay(&record, now_unix_seconds, expires_at)?
        else {
            return Ok(());
        };
        let event_type = event_type_name(&record.event);
        if !self.config.allowed_types.allows(event_type) {
            let finished = self.store.finish_replay(
                &lease,
                DeadLetterReplayOutcome::Terminal("unsupported_replay_event_type"),
            )?;
            report.terminal += usize::from(finished);
            return Ok(());
        }

        report.retrying += 1;

        if record.attempt_count >= self.config.max_attempts {
            let finished = self.store.finish_replay(
                &lease,
                DeadLetterReplayOutcome::Terminal("retry_attempts_exhausted"),
            )?;
            report.terminal += usize::from(finished);
            return Ok(());
        }

        match self.replay_event(&record) {
            Ok(decision) => {
                let finished = self
                    .store
                    .finish_replay(&lease, DeadLetterReplayOutcome::Resolved(now_unix_seconds))?;
                match decision {
                    ReplayDecision::ResolvedExisting => report.resolved += usize::from(finished),
                    ReplayDecision::Replayed => report.replayed += usize::from(finished),
                }
            }
            Err(error) => {
                let next_retry_at = next_retry_at(
                    now_unix_seconds,
                    self.config.base_backoff_seconds,
                    lease.attempt_count,
                );
                let finished = self.store.finish_replay(
                    &lease,
                    DeadLetterReplayOutcome::Retry {
                        next_retry_at,
                        error: &error,
                    },
                )?;
                report.rescheduled += usize::from(finished);
                report.error += 1;
            }
        }
        Ok(())
    }

    fn replay_event(&self, record: &DeadLetterRecord) -> Result<ReplayDecision, String> {
        let publication_only = record
            .reason
            .starts_with(POSTGRES_DEVICE_SEQ_PUBLICATION_PREFIX);
        if publication_only || record.reason.starts_with(POSTGRES_DEVICE_SEQ_REPLAY_PREFIX) {
            #[cfg(feature = "postgres")]
            return self.replay_postgres_device_seq(&record.event, publication_only);
            #[cfg(not(feature = "postgres"))]
            return Err("POSTGRES_DEVICE_SEQ_REPLAY_BACKEND_REQUIRED".into());
        }
        match &record.event {
            UpdatesEvent::WritePts(message) => self.replay_pts(message),
            UpdatesEvent::WriteQts(message) => self.replay_qts(message),
            UpdatesEvent::WriteChannel(message) => self.replay_channel(message),
            UpdatesEvent::WriteDeviceSeqUpdate {
                app_id,
                user_id,
                device_id,
                date,
                updates,
                ..
            } => self.replay_device_seq(*app_id, *user_id, *device_id, *date, updates.clone()),
            _ => Err("unsupported_replay_event_type".to_string()),
        }
    }

    /// Replays exactly the failed source event, independently of older rows or acknowledgements.
    #[cfg(feature = "postgres")]
    fn replay_postgres_device_seq(
        &self,
        event: &UpdatesEvent,
        publication_only: bool,
    ) -> Result<ReplayDecision, String> {
        let UpdatesEvent::WriteDeviceSeqUpdate {
            app_id,
            user_id,
            device_id,
            date,
            event_id: Some(event_id),
            updates,
        } = event
        else {
            return Err("POSTGRES_DEVICE_SEQ_REPLAY_EVENT_REQUIRED".into());
        };
        let postgres = self
            .postgres_device_seq
            .as_ref()
            .ok_or_else(|| "POSTGRES_DEVICE_SEQ_REPLAY_BACKEND_REQUIRED".to_string())?;
        let producer = self
            .event_producer
            .as_ref()
            .ok_or_else(|| "EVENT_PRODUCER_REQUIRED_FOR_DEVICE_SEQ_REPLAY".to_string())?;
        let key = UpdatePartitionKey::Device {
            app_id: *app_id,
            user_id: *user_id,
            device_id: *device_id,
        };
        let committed = !publication_only
            && postgres
                .persist_device_seq(key, *date, Some(event_id), updates)
                .map_err(|error| error.to_string())?
                .is_some();
        let published = super::device_seq_notifications::notify_inline(
            postgres,
            producer.as_ref(),
            key,
            event_id,
        )
        .map_err(|error| error.to_string())?;
        Ok(if committed || published {
            ReplayDecision::Replayed
        } else {
            ReplayDecision::ResolvedExisting
        })
    }

    fn replay_pts(&self, message: &UpdateMessage) -> Result<ReplayDecision, String> {
        if message.pts <= 0 {
            return Err("PTS_INVALID".to_string());
        }
        let key = UpdatePartitionKey::User {
            app_id: message.app_id,
            user_id: message.user_id,
        };
        let existing = self
            .backend
            .pts_message_store
            .get_pts_range(key, message.pts, message.pts)
            .map_err(|e| e.to_string())?;
        if !existing.is_empty() {
            return Ok(ReplayDecision::ResolvedExisting);
        }
        self.backend
            .pts_counter
            .advance_pts_to(key, message.pts)
            .map_err(|e| e.to_string())?;
        self.backend
            .pts_message_store
            .append_pts_message(key, message.clone())
            .map_err(|e| e.to_string())?;
        Ok(ReplayDecision::Replayed)
    }

    fn replay_qts(&self, message: &UpdateMessage) -> Result<ReplayDecision, String> {
        if message.qts < 0 {
            return Err("QTS_INVALID".to_string());
        }
        let key = UpdatePartitionKey::Device {
            app_id: message.app_id,
            user_id: message.user_id,
            device_id: message.device_id,
        };
        let existing = self
            .backend
            .qts_message_store
            .get_qts_range(key, message.qts, message.qts)
            .map_err(|e| e.to_string())?;
        if !existing.is_empty() {
            return Ok(ReplayDecision::ResolvedExisting);
        }
        self.backend
            .qts_counter
            .advance_qts_to(key, message.qts)
            .map_err(|e| e.to_string())?;
        self.backend
            .qts_message_store
            .append_qts_message(key, message.clone())
            .map_err(|e| e.to_string())?;
        Ok(ReplayDecision::Replayed)
    }

    fn replay_channel(&self, message: &UpdateMessage) -> Result<ReplayDecision, String> {
        let channel_id = message
            .channel_id
            .ok_or_else(|| "CHANNEL_ID_REQUIRED".to_string())?;
        if message.pts <= 0 {
            return Err("PTS_INVALID".to_string());
        }
        let key = UpdatePartitionKey::Channel {
            app_id: message.app_id,
            channel_id,
        };
        let existing = self
            .backend
            .channel_message_store
            .get_channel_range(key, message.pts, message.pts)
            .map_err(|e| e.to_string())?;
        if !existing.is_empty() {
            return Ok(ReplayDecision::ResolvedExisting);
        }
        self.backend
            .pts_counter
            .advance_pts_to(key, message.pts)
            .map_err(|e| e.to_string())?;
        self.backend
            .channel_message_store
            .append_channel_message(key, message.clone())
            .map_err(|e| e.to_string())?;
        Ok(ReplayDecision::Replayed)
    }

    fn replay_device_seq(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        date: i64,
        updates: Vec<im_protocol::protocol::UkUpdate>,
    ) -> Result<ReplayDecision, String> {
        let key = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        if self
            .backend
            .device_push_progress
            .get_last_pushed_seq(key)
            .map_err(|e| e.to_string())?
            > 0
        {
            return Ok(ReplayDecision::ResolvedExisting);
        }
        if self
            .backend
            .seq_queue_store
            .count(key)
            .map_err(|e| e.to_string())?
            > 0
        {
            return Ok(ReplayDecision::ResolvedExisting);
        }
        let Some(event_producer) = &self.event_producer else {
            return Err("EVENT_PRODUCER_REQUIRED_FOR_DEVICE_SEQ_REPLAY".to_string());
        };
        SeqDeliverer::new(
            Arc::clone(&self.backend.delivery_seq_counter),
            Arc::clone(&self.backend.seq_queue_store),
            Arc::clone(event_producer),
        )
        .deliver(app_id, user_id, device_id, date, updates)
        .map_err(|e| e.to_string())?;
        Ok(ReplayDecision::Replayed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReplayDecision {
    ResolvedExisting,
    Replayed,
}

fn event_type_name(event: &UpdatesEvent) -> &'static str {
    match event {
        UpdatesEvent::WritePts(_) => "WritePts",
        UpdatesEvent::WriteQts(_) => "WriteQts",
        UpdatesEvent::WriteChannel(_) => "WriteChannel",
        UpdatesEvent::WriteDeviceSeqUpdate { .. } => "WriteDeviceSeqUpdate",
        UpdatesEvent::PushNotification(_) => "PushNotification",
        UpdatesEvent::TracedPushNotification { .. } => "PushNotification",
        UpdatesEvent::DeviceOnline { .. } => "DeviceOnline",
        UpdatesEvent::DeviceOffline { .. } => "DeviceOffline",
        UpdatesEvent::DeviceLogout { .. } => "DeviceLogout",
        UpdatesEvent::AdminDisconnectUserConnections { .. } => "AdminDisconnectUserConnections",
        UpdatesEvent::AuthorizationSessionRevoked { .. } => "AuthorizationSessionRevoked",
        UpdatesEvent::AuthorizationPolicyChanged { .. } => "AuthorizationPolicyChanged",
        UpdatesEvent::ModerationReportCreated { .. } => "ModerationReportCreated",
        UpdatesEvent::QtsConfirmed { .. } => "QtsConfirmed",
    }
}

fn next_retry_at(now_unix_seconds: i64, base_backoff_seconds: i64, attempt: u32) -> i64 {
    let exponent = attempt.saturating_sub(1).min(10);
    let multiplier = 2_i64.saturating_pow(exponent);
    now_unix_seconds.saturating_add(base_backoff_seconds.max(1).saturating_mul(multiplier))
}

fn env_bool(key: &str, default: bool) -> bool {
    std::env::var(key)
        .ok()
        .map(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes" | "on"))
        .unwrap_or(default)
}

fn env_u64(key: &str, default: u64) -> u64 {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

fn env_usize(key: &str, default: usize) -> usize {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

fn env_u32(key: &str, default: u32) -> u32 {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

fn env_i64(key: &str, default: i64) -> i64 {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use im_protocol::protocol::UkUpdate;

    use super::*;
    use crate::push::external_push_failure_store::InMemoryExternalPushFailureStore;
    use crate::updates::backends::memory::{
        MemoryChannelMessageStore, MemoryCleanupTaskStore, MemoryDeliveryMsgIdMapStore,
        MemoryDevicePushProgress, MemoryEventDedupStore, MemoryPtsCounter, MemoryPtsMessageStore,
        MemoryQtsCounter, MemoryQtsMessageStore, MemorySeqCounter, MemorySeqQueueStore,
    };
    use crate::updates::backends::storage::UpdatesTraitBundle;
    use crate::updates::event_bus::dead_letter_store::{
        DeadLetterRecord, DeadLetterStatus, DeadLetterStore, InMemoryDeadLetterStore,
    };
    use crate::updates::traits::cleanup::CleanupTaskStore;
    use crate::updates::traits::counters::{
        AccountSeqCounter, DeliverySeqCounter, PtsCounter, QtsCounter, SeqCounter,
    };
    use crate::updates::traits::delivery_msg_id_map::DeliveryMsgIdMapStore;
    use crate::updates::traits::event_dedup::EventDedupStore;
    use crate::updates::traits::message_stores::{
        ChannelMessageStore, PtsMessageStore, QtsMessageStore,
    };
    use crate::updates::traits::push_progress::DevicePushProgress;
    use crate::updates::traits::seq_queue::SeqQueueStore;
    use crate::updates::types::{
        PushNotification, PushType, UpdateMessage, UpdatePartitionKey, UpdatesEvent,
    };

    fn shared_memory_bundle() -> UpdatesTraitBundle {
        UpdatesTraitBundle {
            pts_counter: Arc::new(MemoryPtsCounter::default()) as Arc<dyn PtsCounter>,
            seq_counter: Arc::new(MemorySeqCounter::default()) as Arc<dyn SeqCounter>,
            account_seq_counter: Arc::new(MemorySeqCounter::default())
                as Arc<dyn AccountSeqCounter>,
            delivery_seq_counter: Arc::new(MemorySeqCounter::default())
                as Arc<dyn DeliverySeqCounter>,
            qts_counter: Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            pts_message_store: Arc::new(MemoryPtsMessageStore::default())
                as Arc<dyn PtsMessageStore>,
            qts_message_store: Arc::new(MemoryQtsMessageStore::default())
                as Arc<dyn QtsMessageStore>,
            channel_message_store: Arc::new(MemoryChannelMessageStore::default())
                as Arc<dyn ChannelMessageStore>,
            seq_queue_store: Arc::new(MemorySeqQueueStore::default()) as Arc<dyn SeqQueueStore>,
            cleanup_task_store: Arc::new(MemoryCleanupTaskStore::default())
                as Arc<dyn CleanupTaskStore>,
            device_push_progress: Arc::new(MemoryDevicePushProgress::default())
                as Arc<dyn DevicePushProgress>,
            delivery_msg_id_map_store: Arc::new(MemoryDeliveryMsgIdMapStore::default())
                as Arc<dyn DeliveryMsgIdMapStore>,
            event_dedup_store: Arc::new(MemoryEventDedupStore::default())
                as Arc<dyn EventDedupStore>,
            external_push_failure_store: Some(Arc::new(InMemoryExternalPushFailureStore::new(100))
                as Arc<dyn crate::push::external_push_failure_store::ExternalPushFailureStore>),
        }
    }

    fn update_message(event_id: &str) -> UpdateMessage {
        UpdateMessage {
            app_id: 9,
            channel_id: None,
            user_id: 42,
            device_id: 7,
            pts: 3,
            qts: 5,
            seq: 11,
            pts_count: 1,
            qts_count: 1,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
            event_id: Some(event_id.to_string()),
            update: UkUpdate { kind: None },
        }
    }

    fn dead_letter(id: &str, event: UpdatesEvent, created_at: i64) -> DeadLetterRecord {
        let mut record = DeadLetterRecord::pending(
            id.to_string(),
            event,
            0,
            "original failure".to_string(),
            created_at,
        );
        record.claim_status = Some("claimed".to_string());
        record.watermark_may_have_advanced = true;
        record.delivery_seq_may_have_advanced = true;
        record
    }

    fn worker(
        store: Arc<dyn crate::updates::event_bus::dead_letter_store::DeadLetterStore>,
        backend: UpdatesTraitBundle,
    ) -> DeadLetterReplayWorker {
        DeadLetterReplayWorker::new(
            store,
            backend,
            DeadLetterReplayWorkerConfig {
                batch_size: 10,
                max_attempts: 3,
                base_backoff_seconds: 60,
                allowed_types: DeadLetterReplayAllowedTypes::from_csv(
                    "WritePts,WriteQts,WriteChannel,WriteDeviceSeqUpdate",
                ),
            },
        )
    }

    struct BlockingReplayProducer {
        started: tokio::sync::Notify,
        release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl UpdatesEventProducer for BlockingReplayProducer {
        /// Holds the first replay between queue append and durable replay settlement.
        fn publish(&self, event: UpdatesEvent) -> Result<(), UpdatesStorageError> {
            assert!(
                matches!(event, UpdatesEvent::PushNotification(push) if push.device_ids == [7])
            );
            self.started.notify_one();
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            Ok(())
        }
    }

    /// A stop request settles the replay in flight without taking the next due record.
    #[tokio::test]
    async fn dead_letter_shutdown_settles_the_claimed_replay_only() {
        let store = Arc::new(InMemoryDeadLetterStore::new(10));
        for (id, device_id, due) in [("active", 7, 0), ("next", 8, 1)] {
            store
                .save(dead_letter(
                    id,
                    UpdatesEvent::WriteDeviceSeqUpdate {
                        app_id: 9,
                        user_id: 42,
                        device_id,
                        date: 100,
                        event_id: Some(id.into()),
                        updates: vec![UkUpdate { kind: None }],
                    },
                    due,
                ))
                .unwrap();
        }
        let (release, held) = std::sync::mpsc::channel();
        let producer = Arc::new(BlockingReplayProducer {
            started: tokio::sync::Notify::new(),
            release: std::sync::Mutex::new(held),
        });
        let worker = DeadLetterReplayWorker::new_with_runtime_parts(
            store.clone(),
            shared_memory_bundle(),
            Some(producer.clone()),
            DeadLetterReplayWorkerConfig {
                allowed_types: DeadLetterReplayAllowedTypes::from_csv("WriteDeviceSeqUpdate"),
                ..Default::default()
            },
            None,
        );
        let task = Arc::new(worker).spawn_managed(Duration::from_millis(1));
        tokio::time::timeout(Duration::from_secs(2), producer.started.notified())
            .await
            .expect("replay claims and queues the first event");
        let waiting = tokio::select! {
            biased;
            () = task.shutdown() => false,
            () = std::future::ready(()) => true,
        };
        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), task.shutdown())
            .await
            .expect("replay shutdown follows settlement");

        assert!(waiting, "shutdown must wait for the claimed replay");
        let records = store.list(10).unwrap();
        assert!(records.iter().any(|record| {
            record.id == "active" && record.status == DeadLetterStatus::Resolved
        }));
        assert!(records.iter().any(|record| {
            record.id == "next"
                && record.status == DeadLetterStatus::Pending
                && record.attempt_count == 0
        }));
    }

    /// Both workers observe the same due snapshot before either commits its result.
    #[tokio::test]
    async fn dead_letter_replay_worker_rejects_a_second_worker_with_a_stale_snapshot() {
        let store = Arc::new(InMemoryDeadLetterStore::new(10));
        let mut message = update_message("concurrent-replay");
        message.pts = 1;
        let key = UpdatePartitionKey::User {
            app_id: message.app_id,
            user_id: message.user_id,
        };
        store
            .save(dead_letter("shared", UpdatesEvent::WritePts(message), 100))
            .unwrap();

        let observed_by_first = store.list_due(100, 10).unwrap().pop().unwrap();
        let observed_by_second = store.list_due(100, 10).unwrap().pop().unwrap();
        let first_backend = shared_memory_bundle();
        let second_backend = shared_memory_bundle();
        let first_worker = worker(store.clone(), first_backend.clone());
        let second_worker = worker(store.clone(), second_backend.clone());
        let mut first = DeadLetterReplayWorkerReport::default();
        let mut second = DeadLetterReplayWorkerReport::default();
        first_worker
            .replay_record(observed_by_first, 100, &mut first)
            .unwrap();
        second_worker
            .replay_record(observed_by_second, 100, &mut second)
            .unwrap();

        assert_eq!(first.replayed, 1);
        assert_eq!(second.replayed, 0, "a stale snapshot cannot replay again");
        assert_eq!(first_backend.pts_message_store.count_pts(key).unwrap(), 1);
        assert_eq!(second_backend.pts_message_store.count_pts(key).unwrap(), 0);
        assert_eq!(
            store.list(10).unwrap()[0].status,
            DeadLetterStatus::Resolved
        );
    }

    #[tokio::test]
    async fn dead_letter_replay_worker_resolves_existing_pts_without_duplicate_write() {
        let store = Arc::new(InMemoryDeadLetterStore::new(10));
        let backend = shared_memory_bundle();
        let mut message = update_message("event-pts-1");
        message.pts = 3;
        let key = UpdatePartitionKey::User {
            app_id: message.app_id,
            user_id: message.user_id,
        };
        backend
            .pts_message_store
            .append_pts_message(key, message.clone())
            .unwrap();
        store
            .save(dead_letter("dlq-pts", UpdatesEvent::WritePts(message), 100))
            .unwrap();

        let report = worker(store.clone(), backend.clone())
            .run_once(100)
            .await
            .unwrap();

        assert_eq!(report.due, 1);
        assert_eq!(report.resolved, 1);
        let records = store.list(10).unwrap();
        assert_eq!(records[0].status, DeadLetterStatus::Resolved);
        assert_eq!(
            backend
                .pts_message_store
                .get_pts_range(key, 3, 3)
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn dead_letter_replay_worker_resolves_existing_qts_without_duplicate_write() {
        let store = Arc::new(InMemoryDeadLetterStore::new(10));
        let backend = shared_memory_bundle();
        let mut message = update_message("event-qts-1");
        message.qts = 5;
        let key = UpdatePartitionKey::Device {
            app_id: message.app_id,
            user_id: message.user_id,
            device_id: message.device_id,
        };
        backend
            .qts_message_store
            .append_qts_message(key, message.clone())
            .unwrap();
        store
            .save(dead_letter("dlq-qts", UpdatesEvent::WriteQts(message), 100))
            .unwrap();

        let report = worker(store.clone(), backend.clone())
            .run_once(100)
            .await
            .unwrap();

        assert_eq!(report.resolved, 1);
        assert_eq!(
            store.list(10).unwrap()[0].status,
            DeadLetterStatus::Resolved
        );
        assert_eq!(
            backend
                .qts_message_store
                .get_qts_range(key, 5, 5)
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn dead_letter_replay_worker_resolves_existing_channel_without_duplicate_write() {
        let store = Arc::new(InMemoryDeadLetterStore::new(10));
        let backend = shared_memory_bundle();
        let mut message = update_message("event-channel-1");
        message.channel_id = Some(777);
        message.pts = 9;
        let key = UpdatePartitionKey::Channel {
            app_id: message.app_id,
            channel_id: 777,
        };
        backend
            .channel_message_store
            .append_channel_message(key, message.clone())
            .unwrap();
        store
            .save(dead_letter(
                "dlq-channel",
                UpdatesEvent::WriteChannel(message),
                100,
            ))
            .unwrap();

        let report = worker(store.clone(), backend.clone())
            .run_once(100)
            .await
            .unwrap();

        assert_eq!(report.resolved, 1);
        assert_eq!(
            store.list(10).unwrap()[0].status,
            DeadLetterStatus::Resolved
        );
        assert_eq!(
            backend
                .channel_message_store
                .get_channel_range(key, 9, 9)
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn dead_letter_replay_worker_resolves_existing_l1_or_acked_delivery_without_duplicate_write(
    ) {
        let store = Arc::new(InMemoryDeadLetterStore::new(10));
        let backend = shared_memory_bundle();
        let event = UpdatesEvent::WriteDeviceSeqUpdate {
            app_id: 9,
            user_id: 42,
            device_id: 7,
            date: 100,
            event_id: Some("event-l1-1".to_string()),
            updates: vec![UkUpdate { kind: None }],
        };
        let key = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 7,
        };
        backend
            .device_push_progress
            .set_last_pushed_seq(key, 1)
            .unwrap();
        store.save(dead_letter("dlq-l1", event, 100)).unwrap();

        let report = worker(store.clone(), backend.clone())
            .run_once(100)
            .await
            .unwrap();

        assert_eq!(report.resolved, 1);
        assert_eq!(backend.seq_queue_store.count(key).unwrap(), 0);
        assert_eq!(
            store.list(10).unwrap()[0].status,
            DeadLetterStatus::Resolved
        );
    }

    #[tokio::test]
    #[cfg(feature = "postgres")]
    #[ignore = "requires the dedicated local PostgreSQL replay fixture"]
    async fn should_replay_failed_postgres_device_batch_with_other_pending_rows() {
        use crate::updates::backends::storage::UpdatesStorage;
        use crate::updates::config::{CounterMode, UpdatesConfig, UpdatesStorageBackend};
        use crate::updates::event_bus::write_events::{WriteEventApplier, WriteEventStorage};
        use crate::updates::event_bus::InMemoryBasuEventBus;
        use crate::updates::traits::event_bus::UpdatesEventConsumer;
        use diesel::connection::SimpleConnection;
        use diesel::Connection;

        // given
        let Ok(url) = std::env::var("MP_TEST_NATIVE_SEQ_REPLAY_DATABASE") else {
            return;
        };
        assert_eq!(std::env::var("DATABASE_URL").as_deref(), Ok(url.as_str()));
        let runtime = UpdatesStorage::new(UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Diesel,
            counter_mode: CounterMode::FollowStorage,
            ..Default::default()
        });
        let postgres = runtime.postgres_fixed_writes().unwrap();
        let backend = runtime.build_trait_bundle().unwrap();
        let store = Arc::new(InMemoryDeadLetterStore::new(10));
        let bus = Arc::new(InMemoryBasuEventBus::new());
        let producer: Arc<dyn UpdatesEventProducer> = bus.clone();
        let mut conn = diesel::PgConnection::establish(&url).unwrap();
        let key = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 7,
        };
        let updates = [UkUpdate::default(), UkUpdate::default()];
        postgres
            .persist_device_seq(key, 100, None, &updates[..1])
            .unwrap()
            .unwrap();
        backend
            .device_push_progress
            .set_last_pushed_seq(key, 1)
            .unwrap();
        conn.batch_execute(
            "ALTER TABLE seq_queue ADD CONSTRAINT test_dlq_seq_block CHECK (seq <> 3)",
        )
        .unwrap();
        let reason = WriteEventApplier::new(
            WriteEventStorage::Repository(&backend),
            Some(&producer),
            &|_| {},
        )
        .with_postgres_fixed_writes(Some(&postgres))
        .write_device_seq(9, 42, 7, 100, Some("retryable"), &updates)
        .unwrap_err();
        assert_eq!(
            backend
                .delivery_seq_counter
                .current_delivery_seq(key)
                .unwrap(),
            1
        );
        conn.batch_execute("ALTER TABLE seq_queue DROP CONSTRAINT test_dlq_seq_block")
            .unwrap();
        let event = UpdatesEvent::WriteDeviceSeqUpdate {
            app_id: 9,
            user_id: 42,
            device_id: 7,
            date: 100,
            event_id: Some("retryable".into()),
            updates: updates.to_vec(),
        };
        for id in ["dlq-first", "dlq-duplicate"] {
            store
                .save(DeadLetterRecord::pending(
                    id.into(),
                    event.clone(),
                    0,
                    reason.clone(),
                    100,
                ))
                .unwrap();
        }
        let worker = DeadLetterReplayWorker::new_with_runtime_parts(
            store.clone(),
            backend.clone(),
            Some(producer),
            DeadLetterReplayWorkerConfig {
                allowed_types: DeadLetterReplayAllowedTypes::from_csv("WriteDeviceSeqUpdate"),
                ..Default::default()
            },
            None,
        );

        // when
        let report = worker.run_once(100).await.unwrap();

        assert_eq!((report.rescheduled, report.resolved), (2, 0));
        let worker = worker.with_postgres_device_seq(Some(postgres));
        let report = worker.run_once(160).await.unwrap();

        // then
        assert_eq!((report.replayed, report.resolved), (1, 1));
        let delivery = backend.seq_queue_store.get_after(key, 0, 10).unwrap();
        assert_eq!(
            delivery.iter().map(|row| row.seq).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        let events = bus.poll_batch(10).unwrap();
        let [UpdatesEvent::PushNotification(notice)] = events.as_slice() else {
            panic!("only the newly committed batch should be notified");
        };
        assert_eq!(notice.seq, Some(3));
        assert_eq!(notice.update_message.as_ref().unwrap().seq, 2);
        assert!(store
            .list(10)
            .unwrap()
            .iter()
            .all(|row| row.status == DeadLetterStatus::Resolved));

        // A separate batch commits, but its online notification fails before publication.
        struct UnavailableProducer;
        impl UpdatesEventProducer for UnavailableProducer {
            /// Rejects the notification after PostgreSQL commits the queue rows.
            fn publish(&self, _: UpdatesEvent) -> Result<(), UpdatesStorageError> {
                Err(UpdatesStorageError::Unavailable(
                    "injected publish failure".into(),
                ))
            }
        }
        let event_id = "post-commit-notify";
        let unavailable: Arc<dyn UpdatesEventProducer> = Arc::new(UnavailableProducer);
        let reason = WriteEventApplier::new(
            WriteEventStorage::Repository(&backend),
            Some(&unavailable),
            &|_| {},
        )
        .with_postgres_fixed_writes(runtime.postgres_fixed_writes().as_deref())
        .write_device_seq(9, 42, 7, 101, Some(event_id), &updates)
        .unwrap_err();
        assert_eq!(
            backend
                .delivery_seq_counter
                .current_delivery_seq(key)
                .unwrap(),
            5
        );
        let event = UpdatesEvent::WriteDeviceSeqUpdate {
            app_id: 9,
            user_id: 42,
            device_id: 7,
            date: 101,
            event_id: Some(event_id.into()),
            updates: updates.to_vec(),
        };
        for id in ["dlq-publish-first", "dlq-publish-duplicate"] {
            store
                .save(DeadLetterRecord::pending(
                    id.into(),
                    event.clone(),
                    0,
                    reason.clone(),
                    200,
                ))
                .unwrap();
        }

        let report = worker.run_once(200).await.unwrap();

        assert_eq!((report.replayed, report.resolved), (1, 1));
        assert_eq!(
            backend
                .delivery_seq_counter
                .current_delivery_seq(key)
                .unwrap(),
            5
        );
        let events = bus.poll_batch(10).unwrap();
        let [UpdatesEvent::PushNotification(notice)] = events.as_slice() else {
            panic!("only the original committed batch should be notified");
        };
        assert_eq!(notice.seq, Some(5));
        assert_eq!(notice.update_message.as_ref().unwrap().seq, 4);

        // The production broker path must wait for real confirmation and survive a worker restart.
        struct ConfirmingProducer {
            bus: Arc<InMemoryBasuEventBus>,
            attempted: tokio::sync::Notify,
            reject: bool,
        }
        #[async_trait::async_trait]
        impl UpdatesEventProducer for ConfirmingProducer {
            /// Prevents the test from passing through the best-effort path.
            fn publish(&self, _: UpdatesEvent) -> Result<(), UpdatesStorageError> {
                panic!("must wait for confirmation");
            }

            /// The write cannot observe the result of a regular asynchronous publication.
            fn publishes_immediately(&self) -> bool {
                false
            }

            /// Rejects or confirms the exact event received by this worker instance.
            async fn publish_confirmed(
                &self,
                event: UpdatesEvent,
            ) -> Result<(), UpdatesStorageError> {
                self.attempted.notify_one();
                if self.reject {
                    return Err(UpdatesStorageError::Unavailable(
                        "injected broker failure".into(),
                    ));
                }
                self.bus.publish(event)
            }
        }
        let producer = |reject| {
            Arc::new(ConfirmingProducer {
                bus: bus.clone(),
                attempted: tokio::sync::Notify::new(),
                reject,
            })
        };
        let postgres = runtime.postgres_fixed_writes().unwrap();
        let unavailable = producer(true);
        let deferred: Arc<dyn UpdatesEventProducer> = unavailable.clone();
        let writes = WriteEventApplier::new(
            WriteEventStorage::Repository(&backend),
            Some(&deferred),
            &|_| {},
        )
        .with_postgres_fixed_writes(Some(&postgres));
        writes
            .write_device_seq(9, 42, 7, 102, Some("confirmed-retry"), &updates)
            .unwrap();
        assert!(bus.poll_batch(10).unwrap().is_empty());
        let failed_dispatch =
            super::super::device_seq_notifications::spawn_device_seq_notifications(
                postgres.clone(),
                unavailable.clone(),
            );
        tokio::time::timeout(Duration::from_secs(5), unavailable.attempted.notified())
            .await
            .unwrap();
        failed_dispatch.shutdown().await;
        assert!(bus.poll_batch(10).unwrap().is_empty());
        assert_eq!(
            backend
                .delivery_seq_counter
                .current_delivery_seq(key)
                .unwrap(),
            7
        );

        // One position was acknowledged while the original notice was waiting. Neither an older
        // row nor a later batch can expand the original batch's covered range.
        assert_eq!(backend.seq_queue_store.delete_before(key, 7).unwrap(), 6);
        postgres
            .persist_device_seq(key, 103, None, &updates[..1])
            .unwrap()
            .unwrap();
        let recovered = producer(false);
        let first = super::super::device_seq_notifications::spawn_device_seq_notifications(
            postgres.clone(),
            recovered.clone(),
        );
        let second = super::super::device_seq_notifications::spawn_device_seq_notifications(
            postgres,
            recovered.clone(),
        );
        tokio::time::timeout(Duration::from_secs(5), recovered.attempted.notified())
            .await
            .unwrap();
        first.shutdown().await;
        second.shutdown().await;
        let events = bus.poll_batch(10).unwrap();
        let [UpdatesEvent::PushNotification(notice)] = events.as_slice() else {
            panic!("concurrent dispatchers must publish the remaining position only once");
        };
        assert_eq!(notice.seq, Some(7));
        assert_eq!(notice.update_message.as_ref().unwrap().seq, 7);
        assert_eq!(
            backend
                .delivery_seq_counter
                .current_delivery_seq(key)
                .unwrap(),
            8
        );
    }

    #[tokio::test]
    async fn dead_letter_replay_worker_does_not_store_l0_realtime_event() {
        let store = Arc::new(InMemoryDeadLetterStore::new(10));
        let backend = shared_memory_bundle();
        let event = UpdatesEvent::PushNotification(PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![7],
            push_type: PushType::Realtime,
            update_message: None,
            seq: None,
        });
        store.save(dead_letter("dlq-l0", event, 100)).unwrap();

        let report = worker(store.clone(), backend).run_once(100).await.unwrap();

        assert_eq!(report.terminal, 1);
        let record = &store.list(10).unwrap()[0];
        assert_eq!(record.status, DeadLetterStatus::Terminal);
        assert_eq!(
            record.last_error.as_deref(),
            Some("unsupported_replay_event_type")
        );
    }

    #[tokio::test]
    async fn dead_letter_replay_worker_appends_attempt_without_overwriting_original_reason() {
        let store = Arc::new(InMemoryDeadLetterStore::new(10));
        let backend = shared_memory_bundle();
        let mut message = update_message("event-pts-fail");
        message.pts = 0;
        store
            .save(dead_letter(
                "dlq-fail",
                UpdatesEvent::WritePts(message),
                100,
            ))
            .unwrap();

        let report = worker(store.clone(), backend).run_once(100).await.unwrap();

        assert_eq!(report.rescheduled, 1);
        let record = &store.list(10).unwrap()[0];
        assert_eq!(record.reason, "original failure");
        assert_eq!(record.status, DeadLetterStatus::Pending);
        assert_eq!(record.attempt_count, 2);
        assert_eq!(record.last_error.as_deref(), Some("PTS_INVALID"));
    }

    #[tokio::test]
    async fn dead_letter_replay_worker_marks_terminal_after_max_attempts() {
        let store = Arc::new(InMemoryDeadLetterStore::new(10));
        let backend = shared_memory_bundle();
        let mut message = update_message("event-pts-terminal");
        message.pts = 0;
        let mut record = dead_letter("dlq-terminal", UpdatesEvent::WritePts(message), 100);
        record.attempt_count = 3;
        record.retry_count = 3;
        store.save(record).unwrap();

        let report = worker(store.clone(), backend).run_once(100).await.unwrap();

        assert_eq!(report.terminal, 1);
        let record = &store.list(10).unwrap()[0];
        assert_eq!(record.status, DeadLetterStatus::Terminal);
        assert_eq!(
            record.last_error.as_deref(),
            Some("retry_attempts_exhausted")
        );
    }

    #[test]
    fn dead_letter_replay_runtime_config_loads_env() {
        std::env::set_var("DEAD_LETTER_REPLAY_WORKER_ENABLED", "true");
        std::env::set_var("DEAD_LETTER_REPLAY_WORKER_INTERVAL_SECONDS", "7");
        std::env::set_var("DEAD_LETTER_REPLAY_WORKER_BATCH_SIZE", "13");
        std::env::set_var("DEAD_LETTER_REPLAY_WORKER_MAX_ATTEMPTS", "5");
        std::env::set_var("DEAD_LETTER_REPLAY_WORKER_BASE_BACKOFF_SECONDS", "11");
        std::env::set_var("DEAD_LETTER_REPLAY_ALLOWED_TYPES", "WritePts,WriteQts");

        let runtime = DeadLetterReplayRuntimeConfig::from_env();
        let worker = DeadLetterReplayWorkerConfig::from_env();

        assert!(runtime.enabled);
        assert_eq!(runtime.interval.as_secs(), 7);
        assert_eq!(worker.batch_size, 13);
        assert_eq!(worker.max_attempts, 5);
        assert_eq!(worker.base_backoff_seconds, 11);
        assert!(worker.allowed_types.allows("WritePts"));
        assert!(worker.allowed_types.allows("WriteQts"));
        assert!(!worker.allowed_types.allows("WriteChannel"));

        std::env::remove_var("DEAD_LETTER_REPLAY_WORKER_ENABLED");
        std::env::remove_var("DEAD_LETTER_REPLAY_WORKER_INTERVAL_SECONDS");
        std::env::remove_var("DEAD_LETTER_REPLAY_WORKER_BATCH_SIZE");
        std::env::remove_var("DEAD_LETTER_REPLAY_WORKER_MAX_ATTEMPTS");
        std::env::remove_var("DEAD_LETTER_REPLAY_WORKER_BASE_BACKOFF_SECONDS");
        std::env::remove_var("DEAD_LETTER_REPLAY_ALLOWED_TYPES");
    }
}
