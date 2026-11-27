use std::collections::HashMap;
use std::env;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use futures_util::future::join_all;
use im_protocol::protocol::{
    uk_update, P2pCallDeviceTarget, P2pCallSignal, P2pCallSignalTypeValue, P2pDeliveryAck,
    P2pDevicePeer, P2pMailboxItemStateValue, P2pPayloadTypeValue, P2pRouteValue,
    UpdateP2pCallSignalCtor, UpdateP2pCallStateCtor,
};
use parking_lot::Mutex;
use prost::Message;
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;

use super::mailbox::{P2pMailboxError, P2pMailboxItem, P2pMailboxService, P2pMailboxStore};

#[cfg(feature = "diesel-backend")]
use crate::db::{DbConnection, DbPool};
#[cfg(feature = "diesel-backend")]
use crate::repository::{
    diesel_impl::{tenant_tx::resolve_app_tenant, TenantTx},
    RepositoryError,
};
#[cfg(feature = "diesel-backend")]
use diesel::r2d2::{ConnectionManager, PooledConnection};
#[cfg(feature = "diesel-backend")]
use diesel::sql_types::{BigInt, Text, Uuid as SqlUuid};
#[cfg(feature = "diesel-backend")]
use diesel::{sql_query, OptionalExtension, QueryableByName, RunQueryDsl};

const DEFAULT_CALL_SIGNAL_TTL_SECONDS: i64 = 60;
const DEFAULT_CALL_STATE_RETENTION_MS: i64 = 24 * 60 * 60 * 1_000;
const DEFAULT_ICE_TTL_SECONDS: i64 = 600;
const DEFAULT_STUN_URL: &str = "stun:stun.l.google.com:19302";
const CALL_STATE_RINGING: &str = "ringing";
const CALL_STATE_CONNECTING: &str = "connecting";
const CALL_STATE_REJECTED: &str = "rejected";
const CALL_STATE_ENDED: &str = "ended";

type CallKey = (i64, String);
#[cfg(feature = "diesel-backend")]
type PooledConn = PooledConnection<ConnectionManager<DbConnection>>;
#[cfg(feature = "diesel-backend")]
type CallStatePayloadSqlType = diesel::sql_types::Bytea;

/// Configurable ICE server response used by SDK WebRTC integrations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pCallIceServerConfig {
    pub stun_urls: Vec<String>,
    pub turn_urls: Vec<String>,
    pub turn_username: String,
    pub turn_credential: String,
    pub ttl_seconds: i64,
}

impl Default for P2pCallIceServerConfig {
    fn default() -> Self {
        Self {
            stun_urls: vec![DEFAULT_STUN_URL.to_string()],
            turn_urls: Vec::new(),
            turn_username: String::new(),
            turn_credential: String::new(),
            ttl_seconds: DEFAULT_ICE_TTL_SECONDS,
        }
    }
}

impl P2pCallIceServerConfig {
    /// Build ICE config from process environment without hardcoding TURN secrets.
    pub fn from_env() -> Self {
        Self {
            stun_urls: env_csv("P2P_CALL_STUN_URLS")
                .unwrap_or_else(|| vec![DEFAULT_STUN_URL.to_string()]),
            turn_urls: env_csv("P2P_CALL_TURN_URLS").unwrap_or_default(),
            turn_username: env::var("P2P_CALL_TURN_USERNAME").unwrap_or_default(),
            turn_credential: env::var("P2P_CALL_TURN_CREDENTIAL").unwrap_or_default(),
            ttl_seconds: env::var("P2P_CALL_ICE_TTL_SECONDS")
                .ok()
                .and_then(|value| value.parse::<i64>().ok())
                .filter(|value| *value > 0)
                .unwrap_or(DEFAULT_ICE_TTL_SECONDS),
        }
    }

    /// Return a copy with empty TURN credentials when no TURN URL is configured.
    pub fn sanitized(&self) -> Self {
        let mut config = self.clone();
        if config.turn_urls.is_empty() {
            config.turn_username.clear();
            config.turn_credential.clear();
        }
        config
    }
}

/// Backend P2P call signaling result.
pub type P2pCallResult<T> = Result<T, P2pCallError>;

/// Backend P2P call signaling error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum P2pCallError {
    #[error("invalid p2p call request: {0}")]
    InvalidRequest(String),
    #[error("p2p call not found: {0}")]
    NotFound(String),
    #[error("p2p call forbidden: {0}")]
    Forbidden(String),
    #[error("p2p call storage error: {0}")]
    Storage(String),
}

#[cfg(feature = "diesel-backend")]
impl From<diesel::result::Error> for P2pCallError {
    /// Preserves the call transaction failure for internal diagnostics.
    fn from(error: diesel::result::Error) -> Self {
        Self::Storage(format!("call terminal transaction: {error}"))
    }
}

/// Server-side call lifecycle record for authenticated control-plane APIs.
#[derive(Debug, Clone, PartialEq)]
pub struct P2pCallStateRecord {
    pub call_id: String,
    pub app_id: i64,
    pub caller_account_id: i64,
    pub caller_device_id: i64,
    pub targets: Vec<P2pCallDeviceTarget>,
    pub state: String,
    pub updated_at: i64,
}

/// Server-authoritative terminal transitions supported by the call RPCs.
#[derive(Clone, Copy)]
pub(crate) enum CallTermination {
    Rejected,
    Ended,
}

impl CallTermination {
    /// Maps a terminal transition to its durable protocol state.
    fn state(self) -> &'static str {
        match self {
            Self::Rejected => CALL_STATE_REJECTED,
            Self::Ended => CALL_STATE_ENDED,
        }
    }
}

/// Store boundary for Backend P2P call lifecycle state.
#[async_trait]
pub trait P2pCallStateStore: Clone + Send + Sync + 'static {
    async fn upsert_call_state(&self, record: P2pCallStateRecord) -> P2pCallResult<()>;

    async fn get_call_state(
        &self,
        app_id: i64,
        call_id: &str,
    ) -> P2pCallResult<Option<P2pCallStateRecord>>;

    async fn transition_call_state(
        &self,
        app_id: i64,
        call_id: &str,
        expected_state: &str,
        next_state: &str,
        now_ms: i64,
    ) -> P2pCallResult<P2pCallStateRecord>;

    /// Atomically advances the verified call revision and stores its device notifications.
    async fn commit_terminal<M: P2pMailboxStore>(
        &self,
        expected: P2pCallStateRecord,
        next: P2pCallStateRecord,
        mailbox: &P2pMailboxService<M>,
        items: Vec<P2pMailboxItem>,
    ) -> P2pCallResult<()>;

    async fn clear_expired_call_states(
        &self,
        app_id: i64,
        updated_before_ms: i64,
    ) -> P2pCallResult<usize>;
}

/// In-memory call lifecycle store for tests and non-persistent deployments.
#[derive(Clone, Default)]
pub struct MemoryP2pCallStateStore {
    calls: Arc<tokio::sync::Mutex<HashMap<CallKey, P2pCallStateRecord>>>,
}

#[async_trait]
impl P2pCallStateStore for MemoryP2pCallStateStore {
    async fn upsert_call_state(&self, record: P2pCallStateRecord) -> P2pCallResult<()> {
        validate_call_state_record(&record)?;
        self.calls.lock().await.insert(call_key(&record), record);
        Ok(())
    }

    async fn get_call_state(
        &self,
        app_id: i64,
        call_id: &str,
    ) -> P2pCallResult<Option<P2pCallStateRecord>> {
        Ok(self
            .calls
            .lock()
            .await
            .get(&(app_id, call_id.to_string()))
            .cloned())
    }

    async fn transition_call_state(
        &self,
        app_id: i64,
        call_id: &str,
        expected_state: &str,
        next_state: &str,
        now_ms: i64,
    ) -> P2pCallResult<P2pCallStateRecord> {
        validate_call_state_transition(app_id, call_id, expected_state, next_state)?;
        let mut calls = self.calls.lock().await;
        let key = (app_id, call_id.to_string());
        let Some(record) = calls.get_mut(&key) else {
            return Err(P2pCallError::NotFound(call_id.to_string()));
        };
        if record.state != expected_state {
            return Err(P2pCallError::InvalidRequest(format!(
                "call state changed from expected {expected_state} to {}",
                record.state
            )));
        }
        record.state = next_state.to_string();
        record.updated_at = now_ms;
        validate_call_state_record(record)?;
        Ok(record.clone())
    }

    /// Holds the same call revision through the in-memory mailbox batch write.
    async fn commit_terminal<M: P2pMailboxStore>(
        &self,
        expected: P2pCallStateRecord,
        next: P2pCallStateRecord,
        mailbox: &P2pMailboxService<M>,
        items: Vec<P2pMailboxItem>,
    ) -> P2pCallResult<()> {
        let mut calls = self.calls.lock().await;
        let key = call_key(&expected);
        ensure_call_revision(calls.get(&key), &expected)?;
        mailbox.put_batch(items).await.map_err(map_mailbox_error)?;
        calls.insert(key, next);
        Ok(())
    }

    async fn clear_expired_call_states(
        &self,
        app_id: i64,
        updated_before_ms: i64,
    ) -> P2pCallResult<usize> {
        if app_id == 0 {
            return Err(P2pCallError::InvalidRequest(
                "app_id must be non-zero".to_string(),
            ));
        }
        let mut calls = self.calls.lock().await;
        let before = calls.len();
        calls.retain(|(record_app_id, _), record| {
            *record_app_id != app_id || record.updated_at >= updated_before_ms
        });
        Ok(before - calls.len())
    }
}

/// TTL cleanup service for P2P call lifecycle state.
#[derive(Clone)]
pub struct P2pCallCleanupService<C>
where
    C: P2pCallStateStore,
{
    store: C,
    stats: Arc<Mutex<P2pCallCleanupStats>>,
}

/// Result of one app-scoped P2P call lifecycle cleanup run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pCallCleanupRunSummary {
    pub app_id: i64,
    pub updated_before_ms: i64,
    pub started_at_ms: i64,
    pub removed_count: usize,
}

/// In-process cleanup counters for scheduling and metrics adapters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct P2pCallCleanupStats {
    pub run_count: u64,
    pub error_count: u64,
    pub last_run_at_ms: Option<i64>,
    pub last_removed_count: usize,
    pub last_error: Option<String>,
}

/// Config for one P2P call lifecycle cleanup worker instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pCallCleanupWorkerConfig {
    pub app_ids: Vec<i64>,
    pub retention_ms: i64,
}

impl P2pCallCleanupWorkerConfig {
    /// Reads the shared switch for the leased and app-scoped cleaners.
    pub(crate) fn enabled_from_env() -> bool {
        env::var("P2P_CALL_CLEANUP_ENABLED")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(true)
    }

    /// Returns whether cleanup must have an explicit app allowlist.
    pub(crate) fn requires_explicit_app_ids_from_env() -> bool {
        env::var("P2P_CALL_CLEANUP_REQUIRE_EXPLICIT_APP_IDS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(false)
    }

    /// Returns the idle interval used by both call expiry schedulers.
    pub(crate) fn interval_from_env() -> Duration {
        env::var("P2P_CALL_CLEANUP_INTERVAL_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .map(Duration::from_millis)
            .unwrap_or_else(|| Duration::from_secs(60))
    }

    /// Build cleanup worker config from environment variables.
    ///
    /// `P2P_CALL_CLEANUP_APP_IDS` accepts a comma-separated non-zero i64 list.
    /// `P2P_CALL_CLEANUP_RETENTION_MS` accepts a positive millisecond window.
    pub fn from_env_with_default_app_id(default_app_id: i64) -> Self {
        Self::from_env_with_default_app_ids(vec![default_app_id])
    }

    /// Build cleanup worker config with multiple fallback app scopes.
    pub fn from_env_with_default_app_ids(default_app_ids: Vec<i64>) -> Self {
        let mut app_ids = Self::explicit_app_ids_from_env();
        if app_ids.is_empty() {
            app_ids = Self::dedupe_nonzero_app_ids(default_app_ids);
        }

        let retention_ms = env::var("P2P_CALL_CLEANUP_RETENTION_MS")
            .ok()
            .and_then(|value| value.parse::<i64>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(DEFAULT_CALL_STATE_RETENTION_MS);

        Self {
            app_ids,
            retention_ms,
        }
    }

    /// Return non-zero app ids configured through `P2P_CALL_CLEANUP_APP_IDS`.
    pub fn explicit_app_ids_from_env() -> Vec<i64> {
        Self::dedupe_nonzero_app_ids(
            env_csv("P2P_CALL_CLEANUP_APP_IDS")
                .unwrap_or_default()
                .into_iter()
                .filter_map(|value| value.parse::<i64>().ok()),
        )
    }

    /// Dedupe non-zero app ids while preserving first-seen order.
    pub fn dedupe_nonzero_app_ids<I>(app_ids: I) -> Vec<i64>
    where
        I: IntoIterator<Item = i64>,
    {
        dedupe_nonzero_app_ids(app_ids)
    }

    /// Return true when the cleanup scope was explicitly configured by env.
    pub fn has_explicit_app_ids_env() -> bool {
        env_csv("P2P_CALL_CLEANUP_APP_IDS")
            .map(|values| {
                values
                    .into_iter()
                    .filter_map(|value| value.parse::<i64>().ok())
                    .any(|app_id| app_id != 0)
            })
            .unwrap_or(false)
    }
}

/// Aggregated result of one cleanup worker tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pCallCleanupWorkerReport {
    pub started_at_ms: i64,
    pub updated_before_ms: i64,
    pub app_count: usize,
    pub removed_count: usize,
}

/// App-scoped cleanup worker core without owning a timer or runtime task.
#[derive(Clone)]
pub struct P2pCallCleanupWorker<C>
where
    C: P2pCallStateStore,
{
    cleanup: P2pCallCleanupService<C>,
    config: P2pCallCleanupWorkerConfig,
}

impl<C> P2pCallCleanupService<C>
where
    C: P2pCallStateStore,
{
    /// Create a cleanup service backed by a concrete call state store.
    pub fn new(store: C) -> Self {
        Self {
            store,
            stats: Arc::new(Mutex::new(P2pCallCleanupStats::default())),
        }
    }

    /// Delete expired call states in one app scope and return the number removed.
    pub async fn clear_expired_for_app(
        &self,
        app_id: i64,
        updated_before_ms: i64,
    ) -> P2pCallResult<usize> {
        self.store
            .clear_expired_call_states(app_id, updated_before_ms)
            .await
    }

    /// Run one app-scoped cleanup cycle and record a summary for observability.
    pub async fn run_once_for_app(
        &self,
        app_id: i64,
        updated_before_ms: i64,
        started_at_ms: i64,
    ) -> P2pCallResult<P2pCallCleanupRunSummary> {
        match self.clear_expired_for_app(app_id, updated_before_ms).await {
            Ok(removed_count) => {
                let summary = P2pCallCleanupRunSummary {
                    app_id,
                    updated_before_ms,
                    started_at_ms,
                    removed_count,
                };
                let mut stats = self.stats.lock();
                stats.run_count += 1;
                stats.last_run_at_ms = Some(started_at_ms);
                stats.last_removed_count = removed_count;
                stats.last_error = None;
                Ok(summary)
            }
            Err(err) => {
                let mut stats = self.stats.lock();
                stats.error_count += 1;
                stats.last_run_at_ms = Some(started_at_ms);
                stats.last_removed_count = 0;
                stats.last_error = Some(err.to_string());
                Err(err)
            }
        }
    }

    /// Return a snapshot of cleanup counters.
    pub fn stats(&self) -> P2pCallCleanupStats {
        self.stats.lock().clone()
    }
}

impl<C> P2pCallCleanupWorker<C>
where
    C: P2pCallStateStore,
{
    /// Create a cleanup worker core for a fixed set of app scopes.
    pub fn new(cleanup: P2pCallCleanupService<C>, config: P2pCallCleanupWorkerConfig) -> Self {
        Self { cleanup, config }
    }

    /// Run one cleanup tick across configured app scopes.
    pub async fn run_once(&self, now_ms: i64) -> P2pCallResult<P2pCallCleanupWorkerReport> {
        self.run_once_for_app_ids(now_ms, self.config.app_ids.clone())
            .await
    }

    /// Run one cleanup tick across the provided app scopes.
    pub async fn run_once_for_app_ids(
        &self,
        now_ms: i64,
        app_ids: Vec<i64>,
    ) -> P2pCallResult<P2pCallCleanupWorkerReport> {
        if self.config.retention_ms <= 0 {
            return Err(P2pCallError::InvalidRequest(
                "retention_ms must be positive".to_string(),
            ));
        }
        let app_ids = dedupe_nonzero_app_ids(app_ids);
        let updated_before_ms = now_ms - self.config.retention_ms;
        let mut removed_count = 0usize;
        for app_id in &app_ids {
            let summary = self
                .cleanup
                .run_once_for_app(*app_id, updated_before_ms, now_ms)
                .await?;
            removed_count += summary.removed_count;
        }
        Ok(P2pCallCleanupWorkerReport {
            started_at_ms: now_ms,
            updated_before_ms,
            app_count: app_ids.len(),
            removed_count,
        })
    }

    /// Return current cleanup service counters.
    pub fn stats(&self) -> P2pCallCleanupStats {
        self.cleanup.stats()
    }

    /// Run cleanup ticks until a shutdown signal is received.
    pub async fn run_until_shutdown<F>(
        &self,
        interval_duration: Duration,
        shutdown_rx: broadcast::Receiver<()>,
        observe_stats: F,
    ) -> P2pCallResult<()>
    where
        F: FnMut(P2pCallCleanupStats) + Send,
    {
        self.run_until_shutdown_with_app_ids(
            interval_duration,
            shutdown_rx,
            || self.config.app_ids.clone(),
            observe_stats,
        )
        .await
    }

    /// Run cleanup ticks until shutdown, resolving app scopes for every tick.
    pub async fn run_until_shutdown_with_app_ids<R, F>(
        &self,
        interval_duration: Duration,
        shutdown_rx: broadcast::Receiver<()>,
        mut resolve_app_ids: R,
        observe_stats: F,
    ) -> P2pCallResult<()>
    where
        R: FnMut() -> Vec<i64> + Send,
        F: FnMut(P2pCallCleanupStats) + Send,
    {
        self.run_until_shutdown_with_app_ids_async(
            interval_duration,
            shutdown_rx,
            move || std::future::ready(resolve_app_ids()),
            observe_stats,
        )
        .await
    }

    /// Run cleanup ticks until shutdown, resolving app scopes asynchronously for every tick.
    pub async fn run_until_shutdown_with_app_ids_async<R, Fut, F>(
        &self,
        interval_duration: Duration,
        mut shutdown_rx: broadcast::Receiver<()>,
        mut resolve_app_ids: R,
        mut observe_stats: F,
    ) -> P2pCallResult<()>
    where
        R: FnMut() -> Fut + Send,
        Fut: Future<Output = Vec<i64>> + Send,
        F: FnMut(P2pCallCleanupStats) + Send,
    {
        if interval_duration.is_zero() {
            return Err(P2pCallError::InvalidRequest(
                "interval_duration must be positive".to_string(),
            ));
        }
        if self.config.retention_ms <= 0 {
            return Err(P2pCallError::InvalidRequest(
                "retention_ms must be positive".to_string(),
            ));
        }

        loop {
            let app_ids = dedupe_nonzero_app_ids(resolve_app_ids().await);
            if !app_ids.is_empty() {
                let _ = self
                    .run_once_for_app_ids(current_unix_timestamp_millis(), app_ids)
                    .await;
            }
            observe_stats(self.stats());
            tokio::select! {
                _ = shutdown_rx.recv() => return Ok(()),
                _ = tokio::time::sleep(interval_duration) => {}
            }
        }
    }
}

/// P2P call service that keeps WebRTC media-engine choice outside Backend.
#[derive(Clone)]
pub struct P2pCallService<S, C = MemoryP2pCallStateStore>
where
    S: P2pMailboxStore,
    C: P2pCallStateStore,
{
    mailbox: Arc<P2pMailboxService<S>>,
    ice_config: P2pCallIceServerConfig,
    signal_ttl_seconds: i64,
    call_state_store: C,
    relay: Option<Arc<dyn P2pCallRelay>>,
}

/// Delivers call events to authenticated Wire2 connections for an exact app and device.
#[async_trait]
pub(crate) trait P2pCallRelay: Send + Sync {
    /// Checks whether a target has a connection eligible to receive business updates.
    async fn is_online(&self, app_id: i64, account_id: i64, device_id: i64) -> bool;

    /// Returns true after at least one eligible connection accepts the update.
    async fn send(
        &self,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        expires_at: i64,
        update: uk_update::Kind,
    ) -> bool;
}

impl<S> P2pCallService<S, MemoryP2pCallStateStore>
where
    S: P2pMailboxStore,
{
    /// Create a call service backed by the encrypted P2P mailbox.
    pub fn new(mailbox: Arc<P2pMailboxService<S>>, ice_config: P2pCallIceServerConfig) -> Self {
        Self::with_state_store(mailbox, ice_config, MemoryP2pCallStateStore::default())
    }
}

impl<S, C> P2pCallService<S, C>
where
    S: P2pMailboxStore,
    C: P2pCallStateStore,
{
    /// Create a call service with an explicit lifecycle state store.
    pub fn with_state_store(
        mailbox: Arc<P2pMailboxService<S>>,
        ice_config: P2pCallIceServerConfig,
        call_state_store: C,
    ) -> Self {
        Self {
            mailbox,
            ice_config,
            signal_ttl_seconds: DEFAULT_CALL_SIGNAL_TTL_SECONDS,
            call_state_store,
            relay: None,
        }
    }

    /// Connects the call service to the active Wire2 gateway for live delivery.
    pub(crate) fn with_relay(mut self, relay: Arc<dyn P2pCallRelay>) -> Self {
        self.relay = Some(relay);
        self
    }

    /// Return ICE servers for the requested app/account with a representable expiration.
    pub async fn get_ice_servers(
        &self,
        app_id: i64,
        account_id: i64,
        now_ms: i64,
    ) -> P2pCallResult<IssuedP2pCallIceServers> {
        if app_id == 0 {
            return Err(P2pCallError::InvalidRequest(
                "app_id must be non-zero".to_string(),
            ));
        }
        if account_id <= 0 {
            return Err(P2pCallError::InvalidRequest(
                "account_id must be positive".to_string(),
            ));
        }
        let config = self.ice_config.sanitized();
        let expires_at = config
            .ttl_seconds
            .checked_mul(1_000)
            .and_then(|ttl_ms| now_ms.checked_add(ttl_ms))
            .filter(|expires_at| *expires_at > now_ms)
            .unwrap_or_else(|| now_ms.saturating_add(DEFAULT_ICE_TTL_SECONDS * 1_000));
        Ok(IssuedP2pCallIceServers {
            stun_urls: config.stun_urls,
            turn_urls: config.turn_urls,
            turn_username: config.turn_username,
            turn_credential: config.turn_credential,
            expires_at,
        })
    }

    /// Relays an encrypted signal to the live target or puts it in the offline mailbox.
    pub async fn send_signal(
        &self,
        signal: P2pCallSignal,
        app_id: i64,
        now_ms: i64,
    ) -> P2pCallResult<P2pDeliveryAck> {
        let (signal, item, mut ack) = self.prepare_mailbox_signal(signal, app_id, now_ms)?;
        if self.relay_signal(signal, item.expires_at).await {
            ack.route = P2pRouteValue::P2pRouteRelay as i32;
            return Ok(ack);
        }
        self.mailbox
            .put_batch(vec![item])
            .await
            .map_err(map_mailbox_error)?;
        Ok(ack)
    }

    /// Forwards the already scoped and normalized encrypted signal.
    async fn relay_signal(&self, signal: P2pCallSignal, expires_at: i64) -> bool {
        let Some(relay) = &self.relay else {
            return false;
        };
        let remaining_ms = expires_at.saturating_sub(chrono::Utc::now().timestamp_millis());
        if remaining_ms <= 0 {
            return false;
        }
        tokio::time::timeout(
            Duration::from_millis(remaining_ms as u64),
            relay.send(
                signal.app_id,
                signal.target_account_id,
                signal.target_device_id,
                expires_at,
                uk_update::Kind::UpdateP2pCallSignal(UpdateP2pCallSignalCtor {
                    signal: Some(signal),
                }),
            ),
        )
        .await
        .unwrap_or(false)
    }

    /// Builds an encrypted mailbox item and its prospective receipt with one server expiry.
    fn prepare_mailbox_signal(
        &self,
        mut signal: P2pCallSignal,
        app_id: i64,
        now_ms: i64,
    ) -> P2pCallResult<(P2pCallSignal, P2pMailboxItem, P2pDeliveryAck)> {
        signal.app_id = app_id;
        signal.created_at = now_ms;
        validate_call_signal(&signal)?;
        let expires_at = now_ms
            .checked_add(self.signal_ttl_seconds * 1_000)
            .ok_or_else(|| {
                P2pCallError::InvalidRequest("call signal expiration overflow".into())
            })?;
        let trace_id = call_signal_trace_id(&signal);
        let encrypted_payload = signal.encode_to_vec();
        let size_bytes = encrypted_payload.len() as u64;
        let item = P2pMailboxItem {
            app_id: signal.app_id,
            item_id: call_signal_item_id(&signal),
            sender_account_id: signal.sender_account_id,
            sender_device_id: signal.sender_device_id,
            target_account_id: signal.target_account_id,
            target_device_id: signal.target_device_id,
            payload_type: P2pPayloadTypeValue::P2pPayloadCallSignal as i32,
            encrypted_payload,
            encrypted_file_refs: Vec::new(),
            size_bytes,
            route: P2pRouteValue::P2pRouteMailbox as i32,
            delivery_state: P2pMailboxItemStateValue::P2pMailboxItemPending as i32,
            trace_id: trace_id.clone(),
            created_at: now_ms,
            expires_at,
        };
        let ack = P2pDeliveryAck {
            trace_id,
            app_id: signal.app_id,
            sender_account_id: signal.sender_account_id,
            sender_device_id: signal.sender_device_id,
            target_account_id: signal.target_account_id,
            target_device_id: signal.target_device_id,
            route: P2pRouteValue::P2pRouteMailbox as i32,
            success: true,
            error_code: String::new(),
            acked_at: now_ms,
        };
        Ok((signal, item, ack))
    }

    /// Create a call lifecycle record and deliver the encrypted offer to targets.
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub async fn request_call(
        &self,
        call_id: String,
        app_id: i64,
        caller_account_id: i64,
        caller_device_id: i64,
        targets: Vec<P2pCallDeviceTarget>,
        encrypted_offer: Vec<u8>,
        now_ms: i64,
    ) -> P2pCallResult<(P2pCallStateRecord, Vec<P2pDeliveryAck>)> {
        validate_call_identity(&call_id, app_id, caller_account_id, caller_device_id)?;
        if targets.is_empty() {
            return Err(P2pCallError::InvalidRequest(
                "call targets must not be empty".to_string(),
            ));
        }
        if encrypted_offer.is_empty() {
            return Err(P2pCallError::InvalidRequest(
                "encrypted_offer must not be empty".to_string(),
            ));
        }

        let targets = normalize_targets(&call_id, app_id, targets)?;
        let mut prepared = Vec::with_capacity(targets.len());
        for target in &targets {
            let (target_account_id, target_device_id) = target_identity(target)?;
            let signal = P2pCallSignal {
                call_id: call_id.clone(),
                app_id,
                sender_account_id: caller_account_id,
                sender_device_id: caller_device_id,
                target_account_id,
                target_device_id,
                signal_type: P2pCallSignalTypeValue::P2pCallSignalOffer as i32,
                encrypted_signal: encrypted_offer.clone(),
                created_at: now_ms,
            };
            prepared.push(self.prepare_mailbox_signal(signal, app_id, now_ms)?);
        }
        let online = match &self.relay {
            Some(relay) => {
                join_all(prepared.iter().map(|(_, offer, _)| {
                    relay.is_online(app_id, offer.target_account_id, offer.target_device_id)
                }))
                .await
            }
            None => vec![false; prepared.len()],
        };
        let mut offers = Vec::with_capacity(targets.len());
        let mut online_offers = Vec::new();
        let mut delivery_acks = Vec::with_capacity(targets.len());
        for ((signal, offer, ack), target_online) in prepared.into_iter().zip(online) {
            if target_online {
                online_offers.push((delivery_acks.len(), signal, offer));
            } else {
                offers.push(offer);
            }
            delivery_acks.push(ack);
        }
        if !offers.is_empty() {
            self.mailbox
                .put_batch(offers)
                .await
                .map_err(map_mailbox_error)?;
        }

        let record = P2pCallStateRecord {
            call_id,
            app_id,
            caller_account_id,
            caller_device_id,
            targets,
            state: CALL_STATE_RINGING.to_string(),
            updated_at: now_ms,
        };
        self.call_state_store
            .upsert_call_state(record.clone())
            .await?;
        let mut fallback = Vec::new();
        let mut fallback_indexes = Vec::new();
        let deliveries = join_all(online_offers.into_iter().map(
            |(index, signal, offer)| async move {
                let delivered = self.relay_signal(signal, offer.expires_at).await;
                (index, offer, delivered)
            },
        ))
        .await;
        for (index, offer, delivered) in deliveries {
            if delivered {
                delivery_acks[index].route = P2pRouteValue::P2pRouteRelay as i32;
            } else {
                fallback.push(offer);
                fallback_indexes.push(index);
            }
        }
        if !fallback.is_empty() && self.mailbox.put_batch(fallback).await.is_err() {
            tracing::warn!(
                app_id,
                count = fallback_indexes.len(),
                "call relay fallback failed"
            );
            for index in fallback_indexes {
                delivery_acks[index].success = false;
                delivery_acks[index].error_code = "CALL_SIGNAL_DELIVERY_FAILED".into();
            }
        }
        Ok((record, delivery_acks))
    }

    /// Accept a ringing call and deliver the encrypted answer to the caller.
    pub async fn accept_call(
        &self,
        call_id: &str,
        answer_signal: P2pCallSignal,
        app_id: i64,
        now_ms: i64,
    ) -> P2pCallResult<()> {
        if call_id != answer_signal.call_id {
            return Err(P2pCallError::InvalidRequest(
                "answer_signal.call_id must match request call_id".to_string(),
            ));
        }
        if answer_signal.signal_type != P2pCallSignalTypeValue::P2pCallSignalAnswer as i32 {
            return Err(P2pCallError::InvalidRequest(
                "answer_signal must use answer signal type".to_string(),
            ));
        }
        let record = self
            .require_participant(
                app_id,
                call_id,
                answer_signal.sender_account_id,
                Some(answer_signal.sender_device_id),
            )
            .await?;
        if record.state != CALL_STATE_RINGING {
            return Err(P2pCallError::InvalidRequest(format!(
                "call cannot be accepted from {} state",
                record.state
            )));
        }
        self.send_signal(answer_signal, app_id, now_ms).await?;
        self.transition_state(
            app_id,
            call_id,
            &record.state,
            CALL_STATE_CONNECTING,
            now_ms,
        )
        .await
        .map(|_| ())
    }

    /// Reject a ringing/connecting call by an authenticated participant.
    pub async fn reject_call(
        &self,
        call_id: &str,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        now_ms: i64,
    ) -> P2pCallResult<()> {
        let record = self
            .require_participant(app_id, call_id, account_id, Some(device_id))
            .await?;
        self.finish_call(
            record,
            (account_id, device_id),
            CallTermination::Rejected,
            now_ms,
        )
        .await
    }

    /// Mark a participant-visible call as ended.
    pub async fn hangup_call(
        &self,
        call_id: &str,
        app_id: i64,
        account_id: i64,
        device_id: i64,
        now_ms: i64,
    ) -> P2pCallResult<()> {
        let record = self
            .require_participant(app_id, call_id, account_id, Some(device_id))
            .await?;
        self.finish_call(
            record,
            (account_id, device_id),
            CallTermination::Ended,
            now_ms,
        )
        .await
    }

    /// Commits the terminal state and mailbox notices before notifying online participants.
    pub(crate) async fn finish_call(
        &self,
        record: P2pCallStateRecord,
        sender: (i64, i64),
        termination: CallTermination,
        now_ms: i64,
    ) -> P2pCallResult<()> {
        let state = termination.state();
        if record.state == CALL_STATE_ENDED || record.state == CALL_STATE_REJECTED {
            return Err(P2pCallError::InvalidRequest(format!(
                "call cannot transition from {} to {state}",
                record.state,
            )));
        }
        let app_id = record.app_id;
        let expires_at = now_ms
            .checked_add(self.signal_ttl_seconds * 1_000)
            .ok_or_else(|| P2pCallError::InvalidRequest("call state expiration overflow".into()))?;
        // A request may be received before the state it later observes commits.
        let event_at = now_ms.max(record.updated_at);
        if event_at >= expires_at {
            return Err(P2pCallError::InvalidRequest(
                "terminal notice expired before the current call state".into(),
            ));
        }
        let targets = record
            .targets
            .iter()
            .map(|target| {
                let (account_id, device_id) = target_identity(target)?;
                Ok(P2pCallDeviceTarget {
                    call_id: record.call_id.clone(),
                    peer: Some(P2pDevicePeer {
                        app_id,
                        account_id,
                        device_id,
                        ..Default::default()
                    }),
                    route: target.route,
                })
            })
            .collect::<P2pCallResult<_>>()?;
        let update = UpdateP2pCallStateCtor {
            call_id: record.call_id.clone(),
            state: state.into(),
            targets,
            date: event_at,
        };
        let counterparts = call_counterpart_devices(&record, sender)?;
        let items = terminal_mailbox_items(app_id, sender, &counterparts, &update, expires_at);
        let next = P2pCallStateRecord {
            state: state.into(),
            updated_at: event_at,
            ..record.clone()
        };
        self.call_state_store
            .commit_terminal(record, next, &self.mailbox, items)
            .await?;
        if let Some(relay) = &self.relay {
            let update = uk_update::Kind::UpdateP2pCallState(update);
            join_all(counterparts.into_iter().map(|(account, device)| {
                relay.send(app_id, account, device, expires_at, update.clone())
            }))
            .await;
        }
        Ok(())
    }

    /// Return call lifecycle state for an authenticated participant account.
    pub async fn get_state(
        &self,
        call_id: &str,
        app_id: i64,
        account_id: i64,
    ) -> P2pCallResult<P2pCallStateRecord> {
        self.require_participant(app_id, call_id, account_id, None)
            .await
    }

    /// Clear stale lifecycle records for one app scope.
    pub async fn clear_expired_call_states(
        &self,
        app_id: i64,
        updated_before_ms: i64,
    ) -> P2pCallResult<usize> {
        self.call_state_store
            .clear_expired_call_states(app_id, updated_before_ms)
            .await
    }

    /// Loads the call only for an authenticated account and, when provided, its exact device.
    pub(crate) async fn require_participant(
        &self,
        app_id: i64,
        call_id: &str,
        account_id: i64,
        device_id: Option<i64>,
    ) -> P2pCallResult<P2pCallStateRecord> {
        if account_id <= 0 {
            return Err(P2pCallError::InvalidRequest(
                "account_id must be positive".to_string(),
            ));
        }
        let record = self
            .call_state_store
            .get_call_state(app_id, call_id)
            .await?
            .ok_or_else(|| P2pCallError::NotFound(call_id.to_string()))?;
        if participant_matches(&record, account_id, device_id)? {
            Ok(record)
        } else {
            Err(P2pCallError::Forbidden(
                "account/device is not a call participant".to_string(),
            ))
        }
    }

    async fn transition_state(
        &self,
        app_id: i64,
        call_id: &str,
        expected_state: &str,
        next_state: &str,
        now_ms: i64,
    ) -> P2pCallResult<P2pCallStateRecord> {
        self.call_state_store
            .transition_call_state(app_id, call_id, expected_state, next_state, now_ms)
            .await
    }
}

/// Rejects stale participant and lifecycle snapshots before any terminal side effect.
fn ensure_call_revision(
    current: Option<&P2pCallStateRecord>,
    expected: &P2pCallStateRecord,
) -> P2pCallResult<()> {
    match current {
        Some(record) if record == expected => Ok(()),
        Some(_) => Err(P2pCallError::InvalidRequest(
            "call changed before terminal transition".into(),
        )),
        None => Err(P2pCallError::NotFound(expected.call_id.clone())),
    }
}

/// Prepares one server-generated, device-scoped record per counterpart.
fn terminal_mailbox_items(
    app_id: i64,
    sender: (i64, i64),
    counterparts: &[(i64, i64)],
    update: &UpdateP2pCallStateCtor,
    expires_at: i64,
) -> Vec<P2pMailboxItem> {
    let payload = update.encode_to_vec();
    let item_id = format!("call-state:{:x}", Sha256::digest(&payload));
    counterparts
        .iter()
        .map(|&(target_account_id, target_device_id)| P2pMailboxItem {
            app_id,
            item_id: item_id.clone(),
            sender_account_id: sender.0,
            sender_device_id: sender.1,
            target_account_id,
            target_device_id,
            payload_type: P2pPayloadTypeValue::P2pPayloadCallState as i32,
            encrypted_payload: payload.clone(),
            encrypted_file_refs: Vec::new(),
            size_bytes: payload.len() as u64,
            route: P2pRouteValue::P2pRouteMailbox as i32,
            delivery_state: P2pMailboxItemStateValue::P2pMailboxItemPending as i32,
            trace_id: item_id.clone(),
            created_at: update.date,
            expires_at,
        })
        .collect()
}

/// ICE server config with an absolute server-side expiration timestamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedP2pCallIceServers {
    pub stun_urls: Vec<String>,
    pub turn_urls: Vec<String>,
    pub turn_username: String,
    pub turn_credential: String,
    pub expires_at: i64,
}

#[cfg(feature = "diesel-backend")]
#[derive(Debug, QueryableByName)]
struct CallStateRow {
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = Text)]
    call_id: String,
    #[diesel(sql_type = BigInt)]
    caller_account_id: i64,
    #[diesel(sql_type = BigInt)]
    caller_device_id: i64,
    #[diesel(sql_type = CallStatePayloadSqlType)]
    targets_proto: Vec<u8>,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = BigInt)]
    updated_at: i64,
}

#[cfg(feature = "diesel-backend")]
impl CallStateRow {
    fn into_record(self) -> P2pCallResult<P2pCallStateRecord> {
        let targets = decode_call_targets(&self.targets_proto)?;
        Ok(P2pCallStateRecord {
            call_id: self.call_id,
            app_id: self.app_id,
            caller_account_id: self.caller_account_id,
            caller_device_id: self.caller_device_id,
            targets,
            state: self.state,
            updated_at: self.updated_at,
        })
    }
}

#[cfg(feature = "diesel-backend")]
/// SQL-backed P2P call lifecycle state store.
#[derive(Clone)]
pub struct DieselP2pCallStateStore {
    pool: DbPool,
}

#[cfg(feature = "diesel-backend")]
impl DieselP2pCallStateStore {
    /// Opens the call-state repository against the IM schema installed by migrations.
    pub fn new(pool: DbPool) -> P2pCallResult<Self> {
        let store = Self { pool };
        sql_query("SELECT 1 FROM ab_im.p2p_call_states LIMIT 0")
            .execute(&mut store.connection()?)
            .map_err(|err| P2pCallError::Storage(format!("check call state migration: {err}")))?;
        Ok(store)
    }

    /// Pins the app's mapped tenant for the entire call-state operation.
    fn run_for_app<T>(
        &self,
        app_id: i64,
        operation: &'static str,
        query: impl FnOnce(&mut DbConnection, uuid::Uuid) -> Result<T, diesel::result::Error>,
    ) -> P2pCallResult<T> {
        let mut conn = self.connection()?;
        TenantTx::run_for_app(&mut conn, app_id, |conn, tenant_id| {
            query(conn, tenant_id).map_err(RepositoryError::from)
        })
        .map_err(|err| P2pCallError::Storage(format!("{operation}: {err}")))
    }

    fn connection(&self) -> P2pCallResult<PooledConn> {
        let mut conn = self
            .pool
            .get()
            .map_err(|err| P2pCallError::Storage(format!("call state pool: {err}")))?;
        let _ = &mut conn;
        Ok(conn)
    }

    async fn run_blocking<T, F>(&self, op: &'static str, f: F) -> P2pCallResult<T>
    where
        T: Send + 'static,
        F: FnOnce(Self) -> P2pCallResult<T> + Send + 'static,
    {
        let store = self.clone();
        tokio::task::spawn_blocking(move || f(store))
            .await
            .map_err(|err| P2pCallError::Storage(format!("{op} join failed: {err}")))?
    }
}

#[cfg(feature = "diesel-backend")]
#[async_trait]
impl P2pCallStateStore for DieselP2pCallStateStore {
    async fn upsert_call_state(&self, record: P2pCallStateRecord) -> P2pCallResult<()> {
        validate_call_state_record(&record)?;
        self.run_blocking("upsert p2p call state", move |store| {
            let targets_proto = encode_call_targets(&record.targets);
            store.run_for_app(record.app_id, "upsert p2p call state", |conn, _| {
                execute_call_state_upsert(conn, &record, &targets_proto).map(|_| ())
            })
        })
        .await
    }

    async fn get_call_state(
        &self,
        app_id: i64,
        call_id: &str,
    ) -> P2pCallResult<Option<P2pCallStateRecord>> {
        let call_id = call_id.to_string();
        self.run_blocking("get p2p call state", move |store| {
            store
                .run_for_app(app_id, "get p2p call state", |conn, tenant| {
                    load_call_state_row(conn, app_id, &call_id, tenant)
                })?
                .map(CallStateRow::into_record)
                .transpose()
        })
        .await
    }

    async fn transition_call_state(
        &self,
        app_id: i64,
        call_id: &str,
        expected_state: &str,
        next_state: &str,
        now_ms: i64,
    ) -> P2pCallResult<P2pCallStateRecord> {
        validate_call_state_transition(app_id, call_id, expected_state, next_state)?;
        let call_id = call_id.to_string();
        let expected_state = expected_state.to_string();
        let next_state = next_state.to_string();
        self.run_blocking("transition p2p call state", move |store| {
            let (updated, row) =
                store.run_for_app(app_id, "transition p2p call state", |conn, tenant| {
                    if let Some(row) = execute_call_state_transition(
                        conn,
                        app_id,
                        &call_id,
                        &expected_state,
                        &next_state,
                        now_ms,
                        tenant,
                    )? {
                        Ok((true, Some(row)))
                    } else {
                        Ok((false, load_call_state_row(conn, app_id, &call_id, tenant)?))
                    }
                })?;
            let Some(row) = row else {
                return Err(P2pCallError::NotFound(call_id));
            };
            let record = row.into_record()?;
            if !updated {
                return Err(P2pCallError::InvalidRequest(format!(
                    "call state changed from expected {expected_state} to {}",
                    record.state
                )));
            }
            Ok(record)
        })
        .await
    }

    /// Shares one tenant transaction between the exact call revision and its mailbox rows.
    async fn commit_terminal<M: P2pMailboxStore>(
        &self,
        expected: P2pCallStateRecord,
        next: P2pCallStateRecord,
        _mailbox: &P2pMailboxService<M>,
        mut items: Vec<P2pMailboxItem>,
    ) -> P2pCallResult<()> {
        self.run_blocking("commit terminal call", move |store| {
            let app_id = expected.app_id;
            let mut conn = store.connection()?;
            let tenant = resolve_app_tenant(&mut conn, app_id)
                .map_err(|err| P2pCallError::Storage(err.to_string()))?
                .ok_or_else(|| P2pCallError::Storage("call app is not bound to a tenant".into()))?;
            TenantTx::run_with(&mut conn, tenant, |conn| {
                let current = sql_query(format!("{} FOR UPDATE", select_call_state_sql()))
                    .bind::<BigInt, _>(app_id)
                    .bind::<Text, _>(&expected.call_id)
                    .bind::<SqlUuid, _>(tenant)
                    .get_result::<CallStateRow>(conn)
                    .optional()?
                    .map(CallStateRow::into_record)
                    .transpose()?;
                ensure_call_revision(current.as_ref(), &expected)?;
                super::mailbox::diesel::write_terminal_batch(conn, tenant, app_id, &mut items)
                    .map_err(map_mailbox_error)?;
                execute_call_state_transition(
                    conn,
                    app_id,
                    &expected.call_id,
                    &expected.state,
                    &next.state,
                    next.updated_at,
                    tenant,
                )?
                .ok_or_else(|| P2pCallError::InvalidRequest("call changed before write".into()))?;
                Ok(())
            })
        })
        .await
    }

    async fn clear_expired_call_states(
        &self,
        app_id: i64,
        updated_before_ms: i64,
    ) -> P2pCallResult<usize> {
        if app_id == 0 {
            return Err(P2pCallError::InvalidRequest(
                "app_id must be non-zero".to_string(),
            ));
        }
        self.run_blocking("clear expired p2p call states", move |store| {
            store.run_for_app(app_id, "clear expired p2p call states", |conn, tenant| {
                sql_query(delete_expired_call_states_sql())
                    .bind::<BigInt, _>(app_id)
                    .bind::<BigInt, _>(updated_before_ms)
                    .bind::<SqlUuid, _>(tenant)
                    .execute(conn)
            })
        })
        .await
    }
}

#[cfg(feature = "diesel-backend")]
/// Finds one call in its mapped app and tenant.
fn load_call_state_row(
    conn: &mut DbConnection,
    app_id: i64,
    call_id: &str,
    tenant: uuid::Uuid,
) -> Result<Option<CallStateRow>, diesel::result::Error> {
    sql_query(select_call_state_sql())
        .bind::<BigInt, _>(app_id)
        .bind::<Text, _>(call_id)
        .bind::<SqlUuid, _>(tenant)
        .get_result::<CallStateRow>(conn)
        .optional()
}

#[cfg(feature = "diesel-backend")]
fn execute_call_state_upsert(
    conn: &mut DbConnection,
    record: &P2pCallStateRecord,
    targets_proto: &[u8],
) -> Result<usize, diesel::result::Error> {
    #[cfg(feature = "diesel-backend")]
    {
        sql_query(
            "INSERT INTO ab_im.p2p_call_states (\
                app_id, call_id, caller_account_id, caller_device_id,\
                targets_proto, state, updated_at\
            ) VALUES ($1,$2,$3,$4,$5,$6,$7)\
            ON CONFLICT (app_id, call_id) DO UPDATE SET \
                caller_account_id = EXCLUDED.caller_account_id,\
                caller_device_id = EXCLUDED.caller_device_id,\
                targets_proto = EXCLUDED.targets_proto,\
                state = EXCLUDED.state,\
                updated_at = EXCLUDED.updated_at",
        )
        .bind::<BigInt, _>(record.app_id)
        .bind::<Text, _>(&record.call_id)
        .bind::<BigInt, _>(record.caller_account_id)
        .bind::<BigInt, _>(record.caller_device_id)
        .bind::<CallStatePayloadSqlType, _>(targets_proto)
        .bind::<Text, _>(&record.state)
        .bind::<BigInt, _>(record.updated_at)
        .execute(conn)
    }
}

#[cfg(feature = "diesel-backend")]
/// Changes only the expected state and returns the exact row written by that statement.
fn execute_call_state_transition(
    conn: &mut DbConnection,
    app_id: i64,
    call_id: &str,
    expected_state: &str,
    next_state: &str,
    now_ms: i64,
    tenant: uuid::Uuid,
) -> Result<Option<CallStateRow>, diesel::result::Error> {
    #[cfg(feature = "diesel-backend")]
    {
        sql_query(
            "UPDATE ab_im.p2p_call_states SET state = $1, updated_at = $2 \
            WHERE app_id = $3 AND call_id = $4 AND state = $5 AND tenant_id = $6 \
            RETURNING app_id, call_id, caller_account_id, caller_device_id, targets_proto, state, updated_at",
        )
        .bind::<Text, _>(next_state)
        .bind::<BigInt, _>(now_ms)
        .bind::<BigInt, _>(app_id)
        .bind::<Text, _>(call_id)
        .bind::<Text, _>(expected_state)
        .bind::<SqlUuid, _>(tenant)
        .get_result::<CallStateRow>(conn)
        .optional()
    }
}

#[cfg(feature = "diesel-backend")]
fn select_call_state_sql() -> &'static str {
    #[cfg(feature = "diesel-backend")]
    {
        "SELECT app_id, call_id, caller_account_id, caller_device_id,\
            targets_proto, state, updated_at FROM ab_im.p2p_call_states \
            WHERE app_id = $1 AND call_id = $2 AND tenant_id = $3"
    }
}

#[cfg(feature = "diesel-backend")]
fn delete_expired_call_states_sql() -> &'static str {
    #[cfg(feature = "diesel-backend")]
    {
        "DELETE FROM ab_im.p2p_call_states WHERE app_id = $1 AND updated_at < $2 AND tenant_id = $3"
    }
}

fn encode_call_targets(targets: &[P2pCallDeviceTarget]) -> Vec<u8> {
    let mut encoded = Vec::new();
    for target in targets {
        let target_bytes = target.encode_to_vec();
        encoded.extend_from_slice(&(target_bytes.len() as u32).to_le_bytes());
        encoded.extend_from_slice(&target_bytes);
    }
    encoded
}

fn decode_call_targets(bytes: &[u8]) -> P2pCallResult<Vec<P2pCallDeviceTarget>> {
    let mut offset = 0;
    let mut targets = Vec::new();
    while offset < bytes.len() {
        let Some(length_bytes) = bytes.get(offset..offset + 4) else {
            return Err(P2pCallError::Storage(
                "decode call targets: truncated length".to_string(),
            ));
        };
        let length = u32::from_le_bytes(
            length_bytes
                .try_into()
                .map_err(|_| P2pCallError::Storage("decode call targets length".to_string()))?,
        ) as usize;
        offset += 4;
        let Some(target_bytes) = bytes.get(offset..offset + length) else {
            return Err(P2pCallError::Storage(
                "decode call targets: truncated target".to_string(),
            ));
        };
        let target = P2pCallDeviceTarget::decode(target_bytes)
            .map_err(|err| P2pCallError::Storage(format!("decode call target: {err}")))?;
        targets.push(target);
        offset += length;
    }
    Ok(targets)
}

fn env_csv(name: &str) -> Option<Vec<String>> {
    let values = env::var(name).ok()?;
    let parsed = values
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    if parsed.is_empty() {
        None
    } else {
        Some(parsed)
    }
}

fn dedupe_nonzero_app_ids<I>(app_ids: I) -> Vec<i64>
where
    I: IntoIterator<Item = i64>,
{
    app_ids.into_iter().fold(Vec::new(), |mut ids, app_id| {
        if app_id != 0 && !ids.contains(&app_id) {
            ids.push(app_id);
        }
        ids
    })
}

fn current_unix_timestamp_millis() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_millis().min(i64::MAX as u128) as i64,
        Err(_) => 0,
    }
}

fn validate_call_signal(signal: &P2pCallSignal) -> P2pCallResult<()> {
    if signal.app_id == 0 {
        return Err(P2pCallError::InvalidRequest(
            "app_id must be non-zero".to_string(),
        ));
    }
    if signal.call_id.trim().is_empty() {
        return Err(P2pCallError::InvalidRequest(
            "call_id must not be empty".to_string(),
        ));
    }
    if signal.sender_account_id <= 0
        || signal.sender_device_id <= 0
        || signal.target_account_id <= 0
        || signal.target_device_id <= 0
    {
        return Err(P2pCallError::InvalidRequest(
            "sender and target account/device ids must be positive".to_string(),
        ));
    }
    if signal.encrypted_signal.is_empty() {
        return Err(P2pCallError::InvalidRequest(
            "encrypted_signal must not be empty".to_string(),
        ));
    }
    if signal.signal_type == P2pCallSignalTypeValue::P2pCallSignalUnknown as i32 {
        return Err(P2pCallError::InvalidRequest(
            "signal_type must be known".to_string(),
        ));
    }
    Ok(())
}

fn validate_call_state_record(record: &P2pCallStateRecord) -> P2pCallResult<()> {
    validate_call_identity(
        &record.call_id,
        record.app_id,
        record.caller_account_id,
        record.caller_device_id,
    )?;
    if record.targets.is_empty() {
        return Err(P2pCallError::InvalidRequest(
            "call targets must not be empty".to_string(),
        ));
    }
    if record.state.trim().is_empty() {
        return Err(P2pCallError::InvalidRequest(
            "call state must not be empty".to_string(),
        ));
    }
    Ok(())
}

fn validate_call_state_transition(
    app_id: i64,
    call_id: &str,
    expected_state: &str,
    next_state: &str,
) -> P2pCallResult<()> {
    if app_id == 0 {
        return Err(P2pCallError::InvalidRequest(
            "app_id must be non-zero".to_string(),
        ));
    }
    if call_id.trim().is_empty() {
        return Err(P2pCallError::InvalidRequest(
            "call_id must not be empty".to_string(),
        ));
    }
    if expected_state.trim().is_empty() || next_state.trim().is_empty() {
        return Err(P2pCallError::InvalidRequest(
            "call state transition states must not be empty".to_string(),
        ));
    }
    Ok(())
}

fn validate_call_identity(
    call_id: &str,
    app_id: i64,
    account_id: i64,
    device_id: i64,
) -> P2pCallResult<()> {
    if app_id == 0 {
        return Err(P2pCallError::InvalidRequest(
            "app_id must be non-zero".to_string(),
        ));
    }
    if call_id.trim().is_empty() {
        return Err(P2pCallError::InvalidRequest(
            "call_id must not be empty".to_string(),
        ));
    }
    if account_id <= 0 || device_id <= 0 {
        return Err(P2pCallError::InvalidRequest(
            "account_id and device_id must be positive".to_string(),
        ));
    }
    Ok(())
}

fn normalize_targets(
    call_id: &str,
    app_id: i64,
    targets: Vec<P2pCallDeviceTarget>,
) -> P2pCallResult<Vec<P2pCallDeviceTarget>> {
    targets
        .into_iter()
        .map(|mut target| {
            if !target.call_id.is_empty() && target.call_id != call_id {
                return Err(P2pCallError::InvalidRequest(
                    "target call_id must match request call_id".to_string(),
                ));
            }
            target.call_id = call_id.to_string();
            if target.route == P2pRouteValue::P2pRouteUnknown as i32 {
                target.route = P2pRouteValue::P2pRouteMailbox as i32;
            }
            let Some(peer) = target.peer.as_mut() else {
                return Err(P2pCallError::InvalidRequest(
                    "target peer is required".to_string(),
                ));
            };
            if peer.app_id != app_id {
                return Err(P2pCallError::InvalidRequest(
                    "target peer app_id must match call app_id".to_string(),
                ));
            }
            if peer.account_id <= 0 || peer.device_id <= 0 {
                return Err(P2pCallError::InvalidRequest(
                    "target peer account/device ids must be positive".to_string(),
                ));
            }
            Ok(target)
        })
        .collect()
}

/// Returns the account and device represented by a call target.
pub(crate) fn target_identity(target: &P2pCallDeviceTarget) -> P2pCallResult<(i64, i64)> {
    let peer = target
        .peer
        .as_ref()
        .ok_or_else(|| P2pCallError::InvalidRequest("target peer is required".to_string()))?;
    Ok((peer.account_id, peer.device_id))
}

/// Filters out the actor and returns each other participating device at most once.
pub(crate) fn call_counterpart_devices(
    record: &P2pCallStateRecord,
    sender: (i64, i64),
) -> P2pCallResult<Vec<(i64, i64)>> {
    let mut seen = std::collections::HashSet::from([sender]);
    let caller = (record.caller_account_id, record.caller_device_id);
    let mut devices = Vec::new();
    if seen.insert(caller) {
        devices.push(caller);
    }
    for target in &record.targets {
        let device = target_identity(target)?;
        if seen.insert(device) {
            devices.push(device);
        }
    }
    Ok(devices)
}

fn participant_matches(
    record: &P2pCallStateRecord,
    account_id: i64,
    device_id: Option<i64>,
) -> P2pCallResult<bool> {
    if record.caller_account_id == account_id
        && device_id.is_none_or(|value| value == record.caller_device_id)
    {
        return Ok(true);
    }
    for target in &record.targets {
        let (target_account_id, target_device_id) = target_identity(target)?;
        if target_account_id == account_id
            && device_id.is_none_or(|value| value == target_device_id)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn call_key(record: &P2pCallStateRecord) -> CallKey {
    (record.app_id, record.call_id.clone())
}

fn call_signal_item_id(signal: &P2pCallSignal) -> String {
    format!(
        "call:{}:{}:{}:{}:{}:{}",
        signal.call_id,
        signal.sender_account_id,
        signal.sender_device_id,
        signal.target_account_id,
        signal.target_device_id,
        signal.signal_type
    )
}

fn call_signal_trace_id(signal: &P2pCallSignal) -> String {
    format!("call:{}:{}", signal.call_id, signal.signal_type)
}

fn map_mailbox_error(error: P2pMailboxError) -> P2pCallError {
    match error {
        P2pMailboxError::InvalidItem(message) | P2pMailboxError::QuotaExceeded(message) => {
            P2pCallError::InvalidRequest(message)
        }
        P2pMailboxError::SenderDenied => P2pCallError::Forbidden(error.to_string()),
        P2pMailboxError::SenderAuthorityUnavailable => P2pCallError::Storage(error.to_string()),
        P2pMailboxError::Storage(message) => P2pCallError::Storage(message),
    }
}
