//! UpdatesSyncManager — 核心协调器（§5）
//!
//! 组合 UpdateStateMachine（复用）+ UpdatesStorage + RPC（复用 SessionRpcTransport）。
//! 处理 Updates 接收、getDifference、TooLong 重建、事件通知。

use super::config::UpdatesConfig;
use super::dialog_pin;
use super::dialog_snapshot;
use super::dialog_unread;
use super::envelope_history::{require_ready_generation, HistoryBatch, HistoryQuery};
use super::envelope_reset::{InvalidateCache, ResetInboxPosition, SaveBaseline};
use super::envelope_sync;
use super::pending_queue::PendingUpdateQueue;
use super::storage::{
    commit_owned_batch, commit_owned_batch_then, UpdatesStorage, UpdatesWriteBatch,
};
use super::types::*;
use super::update_applier;
use crate::errors::SdkError;
use crate::group_channel_session::{AccountSession, SessionRpcTransport};
use crate::im_protocol_adapter::AccountWakeupHandler;
use crate::lock::Mutex;
use crate::messaging_client::ConnectionState;
use crate::update_state::{UpdateApplyOutcome, UpdateStateMachine, UpdatesStateSnapshot};
use crate::wire2_config::EnvelopeSyncScope;
#[cfg(target_arch = "wasm32")]
use im_protocol::protocol::encrypted_message;
use im_protocol::protocol::{
    channel_messages_filter, input_channel, uk_update, uk_updates, updates_difference, ApiMethodId,
    ChannelMessagesFilter, ChannelMessagesFilterEmptyCtor, InputChannel, InputChannelCtor,
    MessagesAckInboxRequest, MessagesAckInboxResponse, MessagesGetDialogsRequest,
    MessagesGetDialogsResponse, MessagesGetHistoryRequest, MessagesGetHistoryResponse,
    MessagesGetInboxRequest, MessagesGetInboxResponse, MessagesReadHistoryRequest,
    MessagesReadHistoryResponse, MessagesReceivedQueueRequest, StateEntry, UkUpdate, UkUpdates,
    UpdateShortChatMessageCtor, UpdateShortMessageCtor, UpdatesDifference,
    UpdatesGetChannelDifferenceRequest, UpdatesGetChannelDifferenceResponse,
    UpdatesGetDifferenceRequest, UpdatesGetDifferenceResponse, UpdatesGetStateRequest,
    UpdatesGetStateResponse,
};
use im_protocol::wire2::control::MESSAGE_ENVELOPE_V2;
use im_protocol::wire2::SessionHandle;
use prost::Message;
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
use tracing::{debug, warn};
#[cfg(target_arch = "wasm32")]
use web_time::Instant;

/// RPC 超时检测器抽象（§需求 2.9.3）
pub trait RpcTimeoutChecker: Send + Sync {
    fn check_and_invoke_timeouts(&self) -> std::result::Result<usize, SdkError>;
}

/// 单次 getDifference 同步结果摘要。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DifferenceSyncSummary {
    /// 实际执行的 getDifference 递归轮数。
    pub iterations: u32,
    /// 本轮应用到本地存储并发出的事件数量。
    pub events_applied: usize,
    /// 本轮新增的普通消息数量；这些消息会在 storage 层关闭对应普通空洞。
    pub new_messages_applied: usize,
    /// 本轮由 getDifference 新消息实际关闭的普通消息空洞数量。
    pub closed_message_holes: usize,
    /// 本轮新增普通消息的 `(peer_type, peer_id, message_id)` 坐标。
    pub new_message_coords: BTreeSet<(i32, i64, i64)>,
}

/// E2EE 同步指标快照。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct E2eeMetricsSnapshot {
    /// E2EE/QTS 更新本地提交成功并发送确认的次数。
    pub e2ee_sync_batch_total: u64,
    /// 新 E2EE 更新因解密/验签/落库失败回滚的次数。
    pub e2ee_sync_rollback_total: u64,
    /// 新 E2EE 解密失败次数。
    pub decrypt_failure_total: u64,
}

#[derive(Debug, Default)]
struct E2eeMetrics {
    e2ee_sync_batch_total: AtomicU64,
    e2ee_sync_rollback_total: AtomicU64,
    decrypt_failure_total: AtomicU64,
}

impl E2eeMetrics {
    fn snapshot(&self) -> E2eeMetricsSnapshot {
        E2eeMetricsSnapshot {
            e2ee_sync_batch_total: self.e2ee_sync_batch_total.load(Ordering::Relaxed),
            e2ee_sync_rollback_total: self.e2ee_sync_rollback_total.load(Ordering::Relaxed),
            decrypt_failure_total: self.decrypt_failure_total.load(Ordering::Relaxed),
        }
    }

    fn record_sync_batch(&self) {
        self.e2ee_sync_batch_total.fetch_add(1, Ordering::Relaxed);
    }

    #[allow(dead_code)]
    fn record_rollback(&self) {
        self.e2ee_sync_rollback_total
            .fetch_add(1, Ordering::Relaxed);
    }

    #[allow(dead_code)]
    fn record_decrypt_failure(&self) {
        self.decrypt_failure_total.fetch_add(1, Ordering::Relaxed);
    }
}

/// Restores the full-width account coordinates from the selected storage record.
fn snapshot_from_local(state: LocalUpdatesState) -> UpdatesStateSnapshot {
    UpdatesStateSnapshot {
        pts: state.pts,
        qts: state.qts,
        date: state.date,
        seq: state.seq,
    }
}

enum DialogPageResult {
    Pending,
    Complete,
    Suspended,
    Retry,
}

#[derive(Clone, Copy)]
enum DialogPageMode<'a> {
    First,
    Continue(&'a Arc<EnvelopeSyncScope>),
}

/// Committed device work still awaiting a successful receipt on its receiving link.
struct PendingInboxConfirmation {
    scope: EnvelopeSyncScope,
    session: SessionHandle,
    max_qts: i64,
    items: usize,
    due_at: Instant,
    retry_allowed: bool,
}

/// Positions made durable by a completed difference or a live inbox write.
struct CommittedInboxBatch {
    max_qts: i64,
    items: usize,
    first_commit: Instant,
}

enum InboxBatchSource {
    Difference,
    Live,
}

enum InboxResetSource {
    Difference,
    LiveRead,
    Acknowledgment,
}

/// Tracks the one allowed correction and any subsequent halt on the same Wire2 link.
struct InboxPositionRecovery {
    link: Arc<futures::lock::Mutex<()>>,
    halted: bool,
}

/// Authorizes direct inbox application only on the link with a completed first difference.
struct LiveInboxLink {
    scope: EnvelopeSyncScope,
    link: Arc<futures::lock::Mutex<()>>,
    /// Readers require the initial dialog baseline as well as the difference cursor.
    history_ready: bool,
    /// Open device entries with no local payload effect need only their ordered positions.
    buffered_positions: BTreeSet<i64>,
    reading_inbox: bool,
}

impl LiveInboxLink {
    /// Matches the current account and the specific authenticated connection.
    fn matches(&self, scope: &EnvelopeSyncScope, session: &SessionHandle) -> bool {
        self.scope == *scope && Arc::ptr_eq(&self.link, &session.send_lock)
    }
}

/// Highest account positions observed on the wire, including PUSH still waiting for storage.
struct ObservedDialogPositions {
    scope: EnvelopeSyncScope,
    link: Arc<futures::lock::Mutex<()>>,
    pts: i64,
    seq: i64,
}

/// The first hold deadline and highest uncovered device PUSH on one link.
struct PendingInboxGap {
    scope: EnvelopeSyncScope,
    session: SessionHandle,
    target_qts: i64,
    due_at: Instant,
    retry_index: usize,
}

impl PendingInboxGap {
    /// Checks the identity and physical link that observed the gap.
    fn matches(&self, scope: &EnvelopeSyncScope, session: &SessionHandle) -> bool {
        self.scope == *scope && Arc::ptr_eq(&self.session.send_lock, &session.send_lock)
    }
}

/// Remembers delivery guard failures for one link without retaining its session keys.
struct InboxDeliveryRejection {
    link: Arc<futures::lock::Mutex<()>>,
    confirmations_paused: bool,
}

/// Updates 同步管理器 — SDK Updates 系统核心
#[allow(dead_code)]
pub struct UpdatesSyncManager {
    /// 复用现有状态机（不修改 update_state.rs）
    state_machine: Arc<Mutex<UpdateStateMachine>>,

    /// Updates 本地存储
    storage: Arc<dyn UpdatesStorage>,

    /// Serializes account cursor validation and commit for push and difference application.
    account_commit: Arc<tokio::sync::Mutex<()>>,

    /// Scope of the account cursor currently loaded in the state machine.
    loaded_envelope_scope: Arc<Mutex<Option<EnvelopeSyncScope>>>,

    /// 复用现有 RPC 机制
    rpc: Arc<dyn SessionRpcTransport>,

    /// Serializes difference runs, including a wakeup received during a foreground run.
    difference_run: tokio::sync::Mutex<()>,

    /// Shared network slot for account state, difference, and device inbox reads.
    account_sync_rpc: tokio::sync::Mutex<()>,

    /// Published after a final difference and cleared when leaving the live session.
    dialog_continuation_scope: Mutex<Option<Arc<EnvelopeSyncScope>>>,

    /// Scoped to the receiving link so reconnecting cannot inherit an old page floor.
    observed_dialog_positions: Arc<Mutex<Option<ObservedDialogPositions>>>,

    /// Serializes threshold and timed confirmations without delaying the wire reader.
    inbox_confirmation_run: tokio::sync::Mutex<()>,

    /// One pending confirmation, replaced when a new authenticated link completes its difference.
    pending_inbox_confirmation: Arc<Mutex<Option<PendingInboxConfirmation>>>,

    /// A second delivery guard failure pauses confirmation for this link.
    inbox_delivery_rejection: Mutex<Option<InboxDeliveryRejection>>,

    /// The authenticated link whose baseline and first difference are committed.
    live_inbox_link: Arc<Mutex<Option<LiveInboxLink>>>,

    /// Coalesces live QTS gaps on the authenticated device without blocking PTS or SEQ.
    pending_inbox_gap: Arc<Mutex<Option<PendingInboxGap>>>,

    /// The recovery status of the link that has already corrected its device position.
    inbox_position_recovery: Arc<Mutex<Option<InboxPositionRecovery>>>,

    /// 是否正在执行 TooLong 重建
    is_rebuilding: Arc<AtomicBool>,

    /// 空洞等待队列（内存）
    pending_queue: Arc<Mutex<PendingUpdateQueue>>,

    /// random_id -> local_request_id 去重映射（§2.2.10）
    pending_random_ids: Arc<Mutex<HashMap<i64, i64>>>,

    /// 事件侦听器
    listeners: Arc<RwLock<Vec<Arc<dyn UpdateListener>>>>,

    /// 连接状态（用于 getDifference 执行门控）
    connection_state: Arc<RwLock<ConnectionState>>,

    /// 非 Authenticated 阶段累计的差量同步需求标记
    need_get_diff: Arc<AtomicBool>,

    /// RPC 超时检测器（可选）
    rpc_timeout_checker: Arc<RwLock<Option<Arc<dyn RpcTimeoutChecker>>>>,

    /// 防止重复启动超时检测循环
    timeout_checker_started: Arc<AtomicBool>,

    /// 配置
    config: UpdatesConfig,

    /// E2EE/QTS 同步可观测指标。
    e2ee_metrics: Arc<E2eeMetrics>,
}

#[async_trait::async_trait(?Send)]
impl AccountWakeupHandler for UpdatesSyncManager {
    /// Records PTS and SEQ before the RPC callback can release an in-flight page.
    fn observe_envelope_push(
        &self,
        scope: &EnvelopeSyncScope,
        session: &SessionHandle,
        updates: &UkUpdates,
    ) {
        let (pts, seq) = envelope_sync::observed_dialog_positions(updates);
        if pts == 0 && seq == 0 {
            return;
        }
        let mut observed = self.observed_dialog_positions.lock();
        match observed.as_mut() {
            Some(previous)
                if previous.scope == *scope && Arc::ptr_eq(&previous.link, &session.send_lock) =>
            {
                previous.pts = previous.pts.max(pts);
                previous.seq = previous.seq.max(seq);
            }
            _ => {
                *observed = Some(ObservedDialogPositions {
                    scope: scope.clone(),
                    link: session.send_lock.clone(),
                    pts,
                    seq,
                });
            }
        }
    }

    /// Pulls durable updates in response to a negotiated connection's wakeup.
    async fn catch_up(&self) {
        let run = self.difference_run.lock().await;
        if let Err(error) = self.run_difference(run).await {
            warn!(%error, "wire2 wakeup catch-up failed");
        }
    }

    /// Waits for the oldest committed work, then rechecks the deadline and connection.
    async fn continue_inbox_confirmation(&self) {
        let Some(due_at) = self
            .pending_inbox_confirmation
            .lock()
            .as_ref()
            .map(|pending| pending.due_at)
        else {
            return;
        };
        crate::time::sleep(due_at.saturating_duration_since(Instant::now())).await;
        let run = self.inbox_confirmation_run.lock().await;
        let Some(pending) = self.pending_inbox_confirmation.lock().take() else {
            return;
        };
        if pending.due_at > Instant::now() {
            self.defer_inbox_confirmation(pending);
        } else {
            let updates = self.confirm_or_retry_inbox(pending).await;
            drop(run);
            for update in updates {
                self.emit_update(update);
            }
        }
    }

    /// Performs the device-only recovery after the hold expires if the gap remains open.
    async fn fill_inbox_gap(&self) {
        let Some(due_at) = self.pending_inbox_gap.lock().as_ref().map(|gap| gap.due_at) else {
            return;
        };
        crate::time::sleep(due_at.saturating_duration_since(Instant::now())).await;
        let Some(mut pending) = self.pending_inbox_gap.lock().take() else {
            return;
        };
        if pending.due_at > Instant::now() {
            self.schedule_inbox_gap(pending);
            return;
        }
        let previous_qts = self.state_machine.lock().state().qts;
        match self.read_live_inbox(&pending).await {
            Ok(Some(head)) => {
                pending.target_qts = head;
                pending.due_at = Instant::now();
                pending.retry_index = 0;
                self.schedule_inbox_gap(pending);
            }
            Ok(None) => {}
            Err(error) => {
                let retryable = matches!(
                    &error,
                    crate::SdkError {
                        diagnostic: crate::SdkErrorKind::Network(_),
                        ..
                    } | crate::SdkError {
                        diagnostic: crate::SdkErrorKind::Api {
                            code: 408 | 429 | 500 | 502..=504,
                            ..
                        },
                        ..
                    }
                );
                warn!(%error, retryable, "could not fill the Wire2 device inbox gap");
                if retryable {
                    if self.state_machine.lock().state().qts > previous_qts {
                        pending.retry_index = 0;
                    }
                    self.retry_inbox_gap(pending);
                }
            }
        }
    }

    /// Loads one additional page, rescheduling only when the committed cursor has a successor.
    async fn continue_dialog_snapshot(&self) {
        let Some(scope) = self.dialog_continuation_scope.lock().clone() else {
            return;
        };
        let Some(owner_id) = self.config.current_user_id else {
            return;
        };
        for attempt in 0..3 {
            match self
                .commit_next_dialog_page(&scope, owner_id, DialogPageMode::Continue(&scope))
                .await
            {
                Ok(DialogPageResult::Pending) => {
                    self.rpc.schedule_dialog_snapshot();
                    return;
                }
                Ok(DialogPageResult::Complete | DialogPageResult::Suspended) => return,
                Ok(DialogPageResult::Retry) => {}
                Err(error) => {
                    if attempt == 2
                        || !matches!(
                            error,
                            crate::SdkError {
                                diagnostic: crate::SdkErrorKind::Network(_),
                                ..
                            } | crate::SdkError {
                                diagnostic: crate::SdkErrorKind::Api {
                                    code: 429 | 502..=504,
                                    ..
                                },
                                ..
                            }
                        )
                    {
                        warn!(%error, app_id = scope.app_id, "Wire2 dialog continuation paused");
                        return;
                    }
                }
            }
            if attempt < 2 {
                crate::time::sleep(std::time::Duration::from_millis(100 << attempt)).await;
            }
        }
        debug!(
            app_id = scope.app_id,
            "Wire2 dialog continuation repeatedly raced PTS"
        );
    }

    /// Applies contiguous account updates and repairs gaps from the persistent queues.
    async fn apply_envelope_push(&self, scope: &EnvelopeSyncScope, updates: &UkUpdates) {
        match self.commit_envelope_push(scope, updates).await {
            Ok(true) => return,
            Ok(false) => debug!("account envelope requires a difference"),
            Err(error) => warn!(%error, "account envelope application failed"),
        }
        if self.check_transport_scope(Some(scope)).is_ok() {
            self.catch_up().await;
        }
    }
}

impl UpdatesSyncManager {
    /// 创建新的同步管理器
    pub fn new(
        storage: Arc<dyn UpdatesStorage>,
        rpc: Arc<dyn SessionRpcTransport>,
        config: UpdatesConfig,
    ) -> Self {
        Self {
            state_machine: Arc::new(Mutex::new(UpdateStateMachine::new())),
            storage,
            account_commit: Arc::new(tokio::sync::Mutex::new(())),
            loaded_envelope_scope: Arc::new(Mutex::new(None)),
            rpc,
            difference_run: tokio::sync::Mutex::new(()),
            account_sync_rpc: tokio::sync::Mutex::new(()),
            dialog_continuation_scope: Mutex::new(None),
            inbox_confirmation_run: tokio::sync::Mutex::new(()),
            pending_inbox_confirmation: Arc::new(Mutex::new(None)),
            inbox_delivery_rejection: Mutex::new(None),
            live_inbox_link: Arc::new(Mutex::new(None)),
            observed_dialog_positions: Arc::new(Mutex::new(None)),
            pending_inbox_gap: Arc::new(Mutex::new(None)),
            inbox_position_recovery: Arc::new(Mutex::new(None)),
            is_rebuilding: Arc::new(AtomicBool::new(false)),
            pending_queue: Arc::new(Mutex::new(PendingUpdateQueue::with_limit(
                config.max_pending_updates,
            ))),
            pending_random_ids: Arc::new(Mutex::new(HashMap::new())),
            listeners: Arc::new(RwLock::new(Vec::new())),
            connection_state: Arc::new(RwLock::new(ConnectionState::Authenticated)),
            need_get_diff: Arc::new(AtomicBool::new(false)),
            rpc_timeout_checker: Arc::new(RwLock::new(None)),
            timeout_checker_started: Arc::new(AtomicBool::new(false)),
            config,
            e2ee_metrics: Arc::new(E2eeMetrics::default()),
        }
    }

    /// 注入 im-protocol RPC 超时检测器（§需求 2.9.3）
    pub fn set_rpc_timeout_checker(&self, checker: Arc<dyn RpcTimeoutChecker>) {
        {
            let mut guard = match self.rpc_timeout_checker.write() {
                Ok(lock) => lock,
                Err(poisoned) => poisoned.into_inner(),
            };
            *guard = Some(checker);
        }
        self.start_timeout_checker();
    }

    /// 读取 E2EE/QTS 同步指标快照。
    pub fn e2ee_metrics_snapshot(&self) -> E2eeMetricsSnapshot {
        self.e2ee_metrics.snapshot()
    }

    /// 是否存在待补拉的 getDifference 任务（仅调试/测试）
    pub fn needs_get_difference(&self) -> bool {
        self.need_get_diff.load(Ordering::Acquire)
    }

    /// Reports whether this Wire2 link has committed the initial difference and dialog baseline.
    #[cfg(all(feature = "im", feature = "updates"))]
    pub(crate) fn envelope_caught_up(&self) -> bool {
        self.rpc
            .envelope_sync_scope()
            .zip(self.rpc.wire2_sync_session())
            .is_some_and(|(scope, link)| {
                let ready = self
                    .live_inbox_link
                    .lock()
                    .as_ref()
                    .is_some_and(|live| live.matches(&scope, &link) && live.history_ready);
                ready && self.is_wire2_session_current(&link) && !self.wire2_sync_halted()
            })
    }

    /// 当前连接状态快照
    pub fn connection_state(&self) -> ConnectionState {
        match self.connection_state.read() {
            Ok(state) => state.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// 注册待确认 random_id 映射（发送阶段）
    pub fn register_pending_random_id(&self, random_id: i64, local_request_id: i64) {
        if random_id <= 0 || local_request_id <= 0 {
            return;
        }
        self.pending_random_ids
            .lock()
            .insert(random_id, local_request_id);
    }

    /// 查询 pending random_id 映射数量（仅调试/测试）
    pub fn pending_random_id_count(&self) -> usize {
        self.pending_random_ids.lock().len()
    }

    /// 连接状态变化处理（§需求 10）
    pub async fn handle_connection_state_changed(
        &self,
        state: ConnectionState,
    ) -> std::result::Result<(), SdkError> {
        {
            let _commit = self.account_commit.lock().await;
            let mut guard = match self.connection_state.write() {
                Ok(lock) => lock,
                Err(poisoned) => poisoned.into_inner(),
            };
            *guard = state.clone();
            if state != ConnectionState::Authenticated {
                *self.dialog_continuation_scope.lock() = None;
                *self.live_inbox_link.lock() = None;
                *self.pending_inbox_gap.lock() = None;
                *self.inbox_position_recovery.lock() = None;
            }
        }
        self.emit_update(SdkUpdate::ConnectionStateChanged {
            state: state.clone(),
        });

        match state {
            ConnectionState::Authenticated => {
                let should_trigger = self.need_get_diff.swap(false, Ordering::AcqRel)
                    || self.config.reconnect_get_difference;
                if should_trigger {
                    self.trigger_get_difference().await?;
                }
            }
            ConnectionState::Disconnected
            | ConnectionState::Reconnecting
            | ConnectionState::Failed(_) => {
                self.need_get_diff.store(true, Ordering::Release);
            }
            ConnectionState::Connecting | ConnectionState::Connected => {}
        }

        Ok(())
    }

    fn start_timeout_checker(&self) {
        if self
            .timeout_checker_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }

        let checker = {
            let guard = match self.rpc_timeout_checker.read() {
                Ok(lock) => lock,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.clone()
        };

        let Some(checker) = checker else {
            self.timeout_checker_started.store(false, Ordering::Release);
            return;
        };

        let interval_ms = self.config.rpc_timeout_check_interval_ms.max(1);

        #[cfg(not(target_arch = "wasm32"))]
        {
            tokio::spawn(async move {
                let mut ticker =
                    tokio::time::interval(std::time::Duration::from_millis(interval_ms));
                loop {
                    ticker.tick().await;
                    match checker.check_and_invoke_timeouts() {
                        Ok(timed_out) => {
                            if timed_out > 0 {
                                debug!(timed_out, "rpc timeout checker invoked callbacks");
                            }
                        }
                        Err(err) => warn!(error = %err, "rpc timeout checker tick failed"),
                    }
                }
            });
        }

        #[cfg(target_arch = "wasm32")]
        {
            wasm_bindgen_futures::spawn_local(async move {
                let interval_ms = interval_ms.min(u32::MAX as u64) as u32;
                loop {
                    gloo_timers::future::TimeoutFuture::new(interval_ms).await;
                    match checker.check_and_invoke_timeouts() {
                        Ok(timed_out) => {
                            if timed_out > 0 {
                                debug!(timed_out, "rpc timeout checker invoked callbacks");
                            }
                        }
                        Err(err) => warn!(error = %err, "rpc timeout checker tick failed"),
                    }
                }
            });
        }
    }

    /// 初始化（登录后或恢复时调用, §5.3）
    pub async fn initialize(&self) -> std::result::Result<(), SdkError> {
        self.storage.migrate_to_latest().await?;
        self.start_timeout_checker();

        {
            let _account_commit = self.account_commit.lock().await;
            self.restore_transport_cursor(self.transport_envelope_scope()?)
                .await?;
        }

        if self.config.reconnect_get_difference {
            self.trigger_get_difference().await?;
        }

        self.emit_update(SdkUpdate::SdkReady);
        debug!("updates sync manager initialized");
        Ok(())
    }

    /// Loads the selected cursor and binds it to the state machine under the account commit lock.
    async fn restore_transport_cursor(
        &self,
        scope: Option<EnvelopeSyncScope>,
    ) -> Result<(), SdkError> {
        if let Some(scope) = scope.as_ref() {
            self.initialize_envelope_cursor(scope).await?;
        } else {
            self.initialize_legacy_cursor().await?;
        }
        *self.loaded_envelope_scope.lock() = scope;
        Ok(())
    }

    /// Initializes the cursor for a preauthenticated transport before its first difference.
    async fn ensure_transport_cursor(&self) -> Result<(), SdkError> {
        let _account_commit = self.account_commit.lock().await;
        let scope = self.transport_envelope_scope()?;
        if *self.loaded_envelope_scope.lock() != scope {
            self.storage.migrate_to_latest().await?;
            self.restore_transport_cursor(scope).await?;
        }
        Ok(())
    }

    /// Loads the established baseline or last committed position for the authenticated device.
    async fn initialize_envelope_cursor(&self, scope: &EnvelopeSyncScope) -> Result<(), SdkError> {
        let saved = self.storage.get_envelope_sync_state(scope).await?;
        let progress = self
            .storage
            .get_envelope_dialog_record(scope, dialog_snapshot::PROGRESS_KEY)
            .await?;
        let waiting = progress
            .filter(|record| record.phase == EnvelopeSnapshotPhase::AwaitingBaseline as i32);
        let cursor = match (saved, waiting) {
            (Some(state), None) => snapshot_from_local(state),
            (saved, waiting) => {
                let baseline = envelope_sync::decode_baseline(self.request_updates_state().await?)?;
                self.check_transport_scope(Some(scope))?;
                let mut state = self.account_state_for_storage(baseline);
                if let Some(waiting) = waiting {
                    state.qts = saved
                        .ok_or_else(|| {
                            SdkError::StorageError("missing Wire2 rebuild cursor".into())
                        })?
                        .qts;
                    let batch = SaveBaseline {
                        scope: scope.clone(),
                        generation: waiting.generation,
                        cursor: state,
                    };
                    if !self.storage.try_commit_owned_batch(Box::new(batch)).await? {
                        return Err(SdkError::Config(
                            "Wire2 cache recovery requires atomic storage".into(),
                        ));
                    }
                } else {
                    self.storage.save_envelope_sync_state(scope, &state).await?;
                }
                snapshot_from_local(state)
            }
        };
        self.check_transport_scope(Some(scope))?;
        self.state_machine.lock().restore_account_state(cursor);
        debug!(
            app_id = scope.app_id,
            pts = cursor.pts,
            "loaded negotiated account cursor"
        );
        Ok(())
    }

    /// Invalidates stale plain rows and reestablishes a baseline after a durable reset.
    async fn restart_envelope_sync(
        &self,
        scope: &EnvelopeSyncScope,
        requested: UpdatesStateSnapshot,
    ) -> Result<bool, SdkError> {
        {
            let commit = Arc::new(self.account_commit.clone().lock_owned().await);
            if self.active_envelope_scope()?.as_ref() != Some(scope) {
                return Err(crate::SdkError::operation_cancelled());
            }
            if has_new_account_positions(requested, self.state_machine.lock().state()) {
                return Ok(false);
            }
            let loaded_scope = self.loaded_envelope_scope.clone();
            let observed_positions = self.observed_dialog_positions.clone();
            let live_inbox_link = self.live_inbox_link.clone();
            let reset_scope = scope.clone();
            let worker_commit = commit.clone();
            let on_commit = move || {
                *loaded_scope.lock() = None;
                *observed_positions.lock() = None;
                if let Some(live) = live_inbox_link
                    .lock()
                    .as_mut()
                    .filter(|live| live.scope == reset_scope)
                {
                    live.history_ready = false;
                }
                drop(worker_commit);
            };
            if commit_owned_batch_then(
                self.storage.as_ref(),
                InvalidateCache {
                    scope: scope.clone(),
                },
                on_commit,
            )
            .await?
            .is_none()
            {
                return Err(SdkError::Config(
                    "Wire2 cache recovery requires atomic storage".into(),
                ));
            }
        }
        debug!(app_id = scope.app_id, "invalidated scoped Wire2 history");
        self.emit_update(SdkUpdate::HistoryInvalidated {
            peer_type: dialog_pin::USER_PEER_TYPE,
            peer_id: 0,
            min_id: 0,
            max_id: i64::MAX,
            reason: "wire2_plain_cache_reset".to_string(),
        });
        self.emit_update(SdkUpdate::HistoryInvalidated {
            peer_type: super::types::CHAT_PEER_TYPE,
            peer_id: 0,
            min_id: 1,
            max_id: i64::MAX,
            reason: "wire2_plain_cache_reset".to_string(),
        });
        self.ensure_transport_cursor().await?;
        Ok(true)
    }

    /// Restores the app's legacy position or aligns an empty local cursor with the server.
    async fn initialize_legacy_cursor(&self) -> Result<(), SdkError> {
        let cursor = snapshot_from_local(self.storage.get_updates_state().await?);
        let mut next_state = self.state_machine.lock().clone();
        next_state.restore_account_state(cursor);
        if cursor == UpdatesStateSnapshot::default() {
            let response = self.request_updates_state().await?;
            if let Some(state) = response.result {
                next_state.apply_state(Some(&state));
            }
        }
        self.check_transport_scope(None)?;
        self.storage
            .save_updates_state(&self.account_state_for_storage(next_state.state()))
            .await?;
        *self.state_machine.lock() = next_state;
        Ok(())
    }

    /// Validates the negotiated session's storage identity.
    fn transport_envelope_scope(&self) -> Result<Option<EnvelopeSyncScope>, SdkError> {
        if !self.rpc.has_negotiated_capability(MESSAGE_ENVELOPE_V2) {
            return Ok(None);
        }
        let scope = self.rpc.envelope_sync_scope().ok_or_else(|| {
            SdkError::Config(
                "envelope v2 session lacks authenticated account and device references".into(),
            )
        })?;
        scope.validate(self.storage.app_id())?;
        Ok(Some(scope))
    }

    /// Rejects network work whose connection identity changed while the request was outstanding.
    fn check_transport_scope(&self, expected: Option<&EnvelopeSyncScope>) -> Result<(), SdkError> {
        if self.transport_envelope_scope()?.as_ref() != expected {
            return Err(SdkError::Config(
                "account sync session scope changed".into(),
            ));
        }
        Ok(())
    }

    /// Verifies the local state machine is loaded for the currently authenticated transport.
    fn active_envelope_scope(&self) -> Result<Option<EnvelopeSyncScope>, SdkError> {
        let scope = self.transport_envelope_scope()?;
        if self.loaded_envelope_scope.lock().as_ref() != scope.as_ref() {
            return Err(SdkError::Config(
                "initialize account sync for the current session scope".into(),
            ));
        }
        Ok(scope)
    }

    /// Sends an explicit read position through the currently authenticated account transport.
    pub(crate) async fn mark_envelope_history_read(
        &self,
        request: MessagesReadHistoryRequest,
    ) -> Result<MessagesReadHistoryResponse, SdkError> {
        let owner_id = self
            .config
            .current_user_id
            .filter(|&id| id > 0)
            .ok_or_else(|| {
                SdkError::Config("canonical read history requires an account user ID".into())
            })?;
        let scope = self.rpc.envelope_history_scope().ok_or_else(|| {
            SdkError::Config("canonical read history requires an authorized Wire2 account".into())
        })?;
        let active = self.transport_envelope_scope()?.ok_or_else(|| {
            SdkError::NotConnected(
                "marking Wire2 history requires an authenticated connection".into(),
            )
        })?;
        if active != scope || self.loaded_envelope_scope.lock().as_ref() != Some(&scope) {
            return Err(SdkError::Config(
                "initialize Wire2 account sync before marking history read".into(),
            ));
        }
        let response = AccountSession::with_transport(owner_id, self.rpc.clone())
            .messages_read_history(request)
            .await?;
        self.check_transport_scope(Some(&scope))?;
        Ok(response)
    }

    /// Reads private history from verified coverage and group history through fresh authorization.
    pub(crate) async fn read_envelope_history(
        &self,
        request: &MessagesGetHistoryRequest,
    ) -> Result<MessagesGetHistoryResponse, SdkError> {
        let Some(owner_id) = self.config.current_user_id.filter(|&id| id > 0) else {
            return Err(SdkError::Config(
                "canonical history requires an account user ID".into(),
            ));
        };
        let scope = self.rpc.envelope_history_scope().ok_or_else(|| {
            SdkError::Config("canonical history requires an authorized Wire2 account".into())
        })?;
        scope.validate(self.storage.app_id())?;
        let query = HistoryQuery::new(request, owner_id)?;
        if let Some(group_id) = query.group_id() {
            return self
                .read_group_history(&scope, group_id, &query, request)
                .await;
        }
        if !self.storage.supports_envelope_history() {
            return Err(SdkError::Config(
                "storage does not support envelope history".into(),
            ));
        }
        let revision = {
            let _commit = self.account_commit.lock().await;
            self.check_cache_scope(&scope)?;
            let generation = self.ready_history_generation(&scope).await?;
            let cached = query.read(self.storage.as_ref(), &scope).await?;
            self.check_cache_scope(&scope)?;
            require_ready_generation(self.storage.as_ref(), &scope, generation).await?;
            if let Some(page) = cached {
                debug!(
                    app_id = scope.app_id,
                    count = page.messages.len(),
                    "read cached Wire2 private history"
                );
                return Ok(page);
            }
            if self.transport_envelope_scope()?.is_none() {
                return Err(SdkError::NotConnected(
                    "requested Wire2 history needs an authenticated connection".into(),
                ));
            }
            let revision = query
                .revision(self.storage.as_ref(), &scope, generation)
                .await?;
            self.check_transport_scope(Some(&scope))?;
            revision
        };

        let page = self.fetch_history_page(request).await?;
        let batch = HistoryBatch::new(&scope, &query, page, revision)?;
        let _commit = self.account_commit.lock().await;
        self.check_cache_scope(&scope)?;
        self.check_transport_scope(Some(&scope))?;
        let batch = commit_owned_batch(self.storage.as_ref(), batch)
            .await?
            .ok_or_else(|| {
                SdkError::InternalError("Wire2 history requires atomic updates storage".into())
            })?;
        self.check_transport_scope(Some(&scope))?;
        self.check_cache_scope(&scope)?;
        require_ready_generation(self.storage.as_ref(), &scope, revision.generation).await?;
        debug!(
            app_id = scope.app_id,
            count = batch.page.messages.len(),
            "committed Wire2 private history"
        );
        Ok(batch.page)
    }

    /// Uses the gateway's membership intervals on every request and fences a stale response.
    async fn read_group_history(
        &self,
        scope: &EnvelopeSyncScope,
        group_id: i64,
        query: &HistoryQuery<'_>,
        request: &MessagesGetHistoryRequest,
    ) -> Result<MessagesGetHistoryResponse, SdkError> {
        let key = format!("chat:{group_id}");
        let (generation, membership_before, link) = {
            let _commit = self.account_commit.lock().await;
            self.check_cache_scope(scope)?;
            if self.transport_envelope_scope()?.is_none() {
                return Err(SdkError::NotConnected(
                    "group history requires an authenticated Wire2 connection".into(),
                ));
            }
            if self.active_envelope_scope()?.as_ref() != Some(scope) {
                return Err(SdkError::operation_cancelled());
            }
            let generation = self.ready_history_generation(scope).await?;
            let membership = self.storage.get_envelope_state_entry(scope, &key).await?;
            self.check_transport_scope(Some(scope))?;
            (
                generation,
                membership.map(|entry| entry.seq),
                self.rpc.wire2_sync_session(),
            )
        };

        let response = self.fetch_history_page(request).await;
        let _commit = self.account_commit.lock().await;
        require_ready_generation(self.storage.as_ref(), scope, generation).await?;
        let membership_after = self.storage.get_envelope_state_entry(scope, &key).await?;
        self.check_cache_scope(scope)?;
        self.check_transport_scope(Some(scope))?;
        if membership_after.map(|entry| entry.seq) != membership_before
            || link
                .as_ref()
                .is_some_and(|link| !self.is_wire2_session_current(link))
        {
            return Err(SdkError::operation_cancelled());
        }
        let page = response?;
        query.verify_group_page(&page)?;
        debug!(
            app_id = scope.app_id,
            group_id,
            count = page.messages.len(),
            "read authorized Wire2 group history"
        );
        Ok(page)
    }

    /// Reads the account's ready snapshot generation under the caller's commit lock.
    async fn ready_history_generation(&self, scope: &EnvelopeSyncScope) -> Result<u64, SdkError> {
        self.storage
            .get_envelope_dialog_record(scope, dialog_snapshot::PROGRESS_KEY)
            .await?
            .filter(|progress| progress.ready_cursor().is_some())
            .map(|progress| progress.generation)
            .ok_or_else(|| {
                SdkError::Config("initialize Wire2 account sync before reading history".into())
            })
    }

    /// Sends a canonical history request with the exact anchors negotiated by Wire2.
    async fn fetch_history_page(
        &self,
        request: &MessagesGetHistoryRequest,
    ) -> Result<MessagesGetHistoryResponse, SdkError> {
        let bytes = self
            .rpc
            .call_with_response(
                ApiMethodId::ApiMessagesGethistory as i32,
                request.encode_to_vec(),
            )
            .await?;
        MessagesGetHistoryResponse::decode(bytes.as_slice())
            .map_err(|error| SdkError::Serialization(error.to_string()))
    }

    /// Rejects a local read or network result if cache authorization changed during the operation.
    fn check_cache_scope(&self, scope: &EnvelopeSyncScope) -> Result<(), SdkError> {
        if self.rpc.envelope_history_scope().as_ref() != Some(scope) {
            return Err(SdkError::Config("Wire2 cache authorization changed".into()));
        }
        Ok(())
    }

    /// Projects the authenticated device's Wire2 state over its cached conversation.
    pub(crate) async fn read_dialog(
        &self,
        peer_type: i32,
        peer_id: i64,
    ) -> Result<Option<LocalDialog>, SdkError> {
        if !matches!(
            peer_type,
            dialog_pin::USER_PEER_TYPE | super::types::CHAT_PEER_TYPE
        ) {
            return self.storage.get_dialog(peer_type, peer_id).await;
        }
        let Some((scope, owner_id)) = self.envelope_dialog_owner()? else {
            return self.storage.get_dialog(peer_type, peer_id).await;
        };
        let _account_commit = self.account_commit.lock().await;
        let generation = self.dialog_cache_generation(&scope).await?;
        let dialog = if peer_type == dialog_pin::USER_PEER_TYPE {
            dialog_pin::read_dm_dialog(self.storage.as_ref(), &scope, owner_id, peer_id).await?
        } else {
            let mut dialog = self.storage.get_dialog(peer_type, peer_id).await?;
            if let Some(item) = dialog.as_mut() {
                dialog_pin::project_after(self.storage.as_ref(), &scope, owner_id, item, 0).await?;
                dialog_unread::project_after(self.storage.as_ref(), &scope, owner_id, item, 0)
                    .await?;
            }
            dialog
        };
        self.check_dialog_cache_generation(&scope, generation)
            .await?;
        debug!(
            app_id = scope.app_id,
            found = dialog.is_some(),
            "read cached Wire2 private dialog"
        );
        Ok(dialog)
    }

    /// Applies the current device's pin order before computing the requested folder page.
    pub(crate) async fn read_dialogs_page(
        &self,
        folder_id: i32,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<LocalDialog>, SdkError> {
        let Some((scope, owner_id)) = self.envelope_dialog_owner()? else {
            return self.storage.get_dialogs(folder_id, limit, offset).await;
        };
        let _account_commit = self.account_commit.lock().await;
        let generation = self.dialog_cache_generation(&scope).await?;
        let mut pins = self
            .storage
            .get_envelope_dialog_pin_entries(&scope)
            .await?
            .iter()
            .filter_map(|entry| {
                dialog_pin::decode_pin(owner_id, entry)
                    .map(|(target, pin)| (target, (entry.seq, pin)))
            })
            .collect::<HashMap<_, _>>();
        let records = self.storage.list_envelope_dialog_records(&scope).await?;
        if pins.is_empty() && records.is_empty() {
            let mut dialogs = self.storage.get_dialogs(folder_id, limit, offset).await?;
            for dialog in &mut dialogs {
                dialog_unread::project_after(self.storage.as_ref(), &scope, owner_id, dialog, 0)
                    .await?;
            }
            self.check_dialog_cache_generation(&scope, generation)
                .await?;
            return Ok(dialogs);
        }
        // Legacy rows covered by a canonical dialog or moved by a pin can fall out of the page.
        let prefix = offset
            .saturating_add(limit)
            .saturating_add(pins.len())
            .saturating_add(records.len());
        let prefix = prefix.min(usize::try_from(i64::MAX).unwrap_or(usize::MAX));
        let mut dialogs = self.storage.get_dialogs(folder_id, prefix, 0).await?;
        let mut canonical_peers = HashMap::with_capacity(records.len());
        let mut canonical_dialogs = Vec::new();
        for record in records {
            if let Some(mut dialog) = dialog_snapshot::local_dialog(&record, &scope, owner_id) {
                canonical_peers.insert(dialog.peer_id, record.seq);
                if let Some((seq, pin)) = pins.remove(&(dialog.peer_type, dialog.peer_id)) {
                    if seq > record.seq {
                        dialog_pin::apply_pin(&mut dialog, &pin);
                    }
                }
                if dialog.folder_id == folder_id {
                    canonical_dialogs.push(dialog);
                }
            }
        }
        dialogs.retain(|dialog| {
            dialog.peer_type != dialog_pin::USER_PEER_TYPE
                || !canonical_peers.contains_key(&dialog.peer_id)
        });
        for dialog in &mut dialogs {
            if let Some((_, pin)) = pins.remove(&(dialog.peer_type, dialog.peer_id)) {
                dialog_pin::apply_pin(dialog, &pin);
            }
        }
        for ((peer_type, peer_id), (_, pin)) in pins {
            let dialog = self.storage.get_dialog(peer_type, peer_id).await?;
            if let Some(mut dialog) = dialog.filter(|dialog| dialog.folder_id == folder_id) {
                dialog_pin::apply_pin(&mut dialog, &pin);
                dialogs.push(dialog);
            }
        }
        dialogs.extend(canonical_dialogs);
        dialogs.sort_by(dialog_pin::compare_dialogs);
        let mut page: Vec<_> = dialogs.into_iter().skip(offset).take(limit).collect();
        for dialog in &mut page {
            let snapshot_seq = if dialog.peer_type == dialog_pin::USER_PEER_TYPE {
                canonical_peers.get(&dialog.peer_id).copied().unwrap_or(0)
            } else {
                0
            };
            dialog_unread::project_after(
                self.storage.as_ref(),
                &scope,
                owner_id,
                dialog,
                snapshot_seq,
            )
            .await?;
        }
        self.check_dialog_cache_generation(&scope, generation)
            .await?;
        debug!(
            app_id = scope.app_id,
            folder_id,
            limit,
            offset,
            count = page.len(),
            "read cached Wire2 dialog page"
        );
        Ok(page)
    }

    /// Selects the authorized local cache, including through a transient socket loss.
    fn envelope_dialog_owner(&self) -> Result<Option<(EnvelopeSyncScope, i64)>, SdkError> {
        let (Some(owner_id), Some(scope)) = (
            self.config.current_user_id.filter(|&id| id > 0),
            self.rpc.envelope_history_scope(),
        ) else {
            return Ok(None);
        };
        scope.validate(self.storage.app_id())?;
        Ok(Some((scope, owner_id)))
    }

    /// Requires a committed snapshot for offline access and rejects reads during a persisted rebuild.
    async fn dialog_cache_generation(
        &self,
        scope: &EnvelopeSyncScope,
    ) -> Result<Option<u64>, SdkError> {
        self.check_cache_scope(scope)?;
        let progress = self
            .storage
            .get_envelope_dialog_record(scope, dialog_snapshot::PROGRESS_KEY)
            .await?;
        match progress {
            Some(record) if record.ready_cursor().is_some() => Ok(Some(record.generation)),
            // Existing online queries can read already applied state during first sync.
            None if self.rpc.has_negotiated_capability(MESSAGE_ENVELOPE_V2) => Ok(None),
            _ => Err(SdkError::Config(
                "Wire2 dialog snapshot is not ready".into(),
            )),
        }
    }

    /// Cancels a read if another synchronizer replaced the cache while its rows were loaded.
    async fn check_dialog_cache_generation(
        &self,
        scope: &EnvelopeSyncScope,
        expected: Option<u64>,
    ) -> Result<(), SdkError> {
        if self.dialog_cache_generation(scope).await? != expected {
            return Err(crate::SdkError::operation_cancelled());
        }
        self.check_cache_scope(scope)
    }

    /// 处理 im-protocol 推送的 UkUpdates（§2.2.8 processUpdates）
    pub async fn handle_updates(&self, updates: &UkUpdates) -> std::result::Result<(), SdkError> {
        let account_commit = Arc::new(self.account_commit.clone().lock_owned().await);
        if self.active_envelope_scope()?.is_some() {
            return Err(SdkError::Serialization(
                "envelope v2 push requires envelope-aware receive processing".into(),
            ));
        }
        if matches!(
            updates.kind.as_ref(),
            Some(uk_updates::Kind::UpdatesTooLong(_))
        ) {
            drop(account_commit);
            return self.handle_too_long().await;
        }

        let mut next_state_machine = self.state_machine.lock().clone();
        let Some(filtered) = discard_covered_message_updates(updates, next_state_machine.state())
        else {
            debug!("skipped covered account message push");
            return Ok(());
        };
        let updates = filtered.as_ref();
        let outcome = next_state_machine.apply_live_updates(updates);

        match outcome {
            UpdateApplyOutcome::Applied => {
                self.commit_live_updates(updates, next_state_machine, account_commit.clone())
                    .await?;
            }
            UpdateApplyOutcome::NeedDifference | UpdateApplyOutcome::GapDetected => {
                self.capture_pending_updates(updates);
                drop(account_commit);
                self.trigger_get_difference().await?;
            }
            UpdateApplyOutcome::NeedChannelDifference => {
                drop(account_commit);
                for channel_id in collect_channel_ids_from_uk_updates(updates) {
                    let _ = self.trigger_get_channel_difference(channel_id).await;
                }
            }
        }

        for random_id in collect_message_id_ack_random_ids_from_updates(updates) {
            self.pending_random_ids.lock().remove(&random_id);
        }

        Ok(())
    }

    /// 触发 getDifference（§2.2.6）
    pub async fn trigger_get_difference(&self) -> std::result::Result<(), SdkError> {
        self.trigger_get_difference_with_summary().await.map(|_| ())
    }

    /// 触发 getDifference 并返回本轮同步摘要（§2.2.6）。
    pub async fn trigger_get_difference_with_summary(
        &self,
    ) -> std::result::Result<DifferenceSyncSummary, SdkError> {
        let Ok(run) = self.difference_run.try_lock() else {
            debug!("getDifference already in progress, skipping duplicate trigger");
            return Ok(DifferenceSyncSummary::default());
        };
        self.run_difference(run).await
    }

    /// Synchronizes from the cursor available after acquiring the difference slot.
    async fn run_difference(
        &self,
        run: tokio::sync::MutexGuard<'_, ()>,
    ) -> Result<DifferenceSyncSummary, SdkError> {
        if self.wire2_sync_halted() {
            return Ok(DifferenceSyncSummary::default());
        }
        {
            let _commit = self.account_commit.lock().await;
            *self.dialog_continuation_scope.lock() = None;
        }
        if self.connection_state() != ConnectionState::Authenticated {
            self.need_get_diff.store(true, Ordering::Release);
            debug!(
                state = ?self.connection_state(),
                "skip getDifference because connection is not authenticated"
            );
            return Ok(DifferenceSyncSummary::default());
        }
        self.need_get_diff.store(false, Ordering::Release);

        let mut iterations = 0u32;
        let mut summary = DifferenceSyncSummary::default();
        let max_iterations = self.config.max_difference_recursion.max(1) as u32;
        let mut recovered_from_invalid_timestamp = false;
        let mut established_envelope_baseline = false;
        let mut rebuilt_from_too_long = false;
        let mut inbox_continuation = None;
        let mut inbox_confirmation_items = 0_usize;
        let mut first_inbox_commit = None;
        let result = async {
            self.ensure_transport_cursor().await?;
            let inbox_session = self.rpc.wire2_sync_session();
            loop {
                if iterations >= max_iterations {
                    warn!(max_iterations, "getDifference reached recursion cap");
                    break;
                }
                iterations += 1;

                let (envelope_scope, snapshot, from_state) = {
                    let _account_commit = self.account_commit.lock().await;
                    let scope = self.active_envelope_scope()?;
                    let snapshot = self.state_machine.lock().state();
                    let from_state = if let Some(scope) = scope.as_ref() {
                        let mut from = envelope_sync::encode_cursor(snapshot);
                        from.qts = match inbox_continuation {
                            Some(qts) => qts,
                            None => self.storage.get_envelope_acked_qts(scope).await?.unwrap_or(snapshot.qts),
                        };
                        if !(0..=snapshot.qts).contains(&from.qts) {
                            return Err(SdkError::StorageError("invalid Wire2 inbox continuation".into()));
                        }
                        Some(from)
                    } else {
                        None
                    };
                    (scope, snapshot, from_state)
                };
                let request = UpdatesGetDifferenceRequest {
                    pts_limit: Some(self.config.get_difference_pts_limit_wifi.max(1)),
                    from_state,
                    ..snapshot.legacy_difference_request()
                };

                let payload = request.encode_to_vec();
                let reply = {
                    let _slot = self.account_sync_rpc.lock().await;
                    self.check_transport_scope(envelope_scope.as_ref())?;
                    if self.wire2_sync_halted() {
                        return Err(crate::SdkError::operation_cancelled());
                    }
                    self.rpc.call_with_response(ApiMethodId::ApiUpdatesGetdifference as i32, payload).await
                };
                if let (Err(error), Some(scope), Some(from), Some(session)) = (
                    &reply, envelope_scope.as_ref(), request.from_state.as_ref(), inbox_session.as_ref(),
                ) {
                    if let Some(server_qts) = envelope_sync::inbox_position_ahead(error, from.qts) {
                        if self.reset_inbox_position(scope, session, server_qts, InboxResetSource::Difference).await? {
                            inbox_continuation = None;
                            inbox_confirmation_items = 0;
                            first_inbox_commit = None;
                            iterations -= 1;
                            continue;
                        }
                    }
                }
                let response_data = match (reply, envelope_scope.as_ref()) {
                    (Ok(response_data), _) => response_data,
                    (Err(err), Some(scope)) if !rebuilt_from_too_long && envelope_sync::plain_position_ahead(&err) =>
                    {
                        rebuilt_from_too_long = self.restart_envelope_sync(scope, snapshot).await?;
                        if rebuilt_from_too_long {
                            inbox_continuation = None;
                            inbox_confirmation_items = 0;
                            first_inbox_commit = None;
                            iterations -= 1;
                        }
                        continue;
                    }
                    (Err(crate::SdkError { diagnostic: crate::SdkErrorKind::Api { code: 428, message }, .. }), Some(scope))
                        if !established_envelope_baseline
                            && message == "SYNC_BASELINE_REQUIRED" =>
                    {
                        self.check_transport_scope(Some(scope))?;
                        envelope_sync::decode_baseline(self.request_updates_state().await?)?;
                        self.check_transport_scope(Some(scope))?;
                        // The new authorization can now read from the locally committed position.
                        established_envelope_baseline = true;
                        inbox_continuation = None;
                        inbox_confirmation_items = 0;
                        first_inbox_commit = None;
                        iterations -= 1;
                        debug!("established envelope sync baseline for the current authorization");
                        continue;
                    }
                    (Err(err), None)
                        if !recovered_from_invalid_timestamp
                            && is_persistent_timestamp_invalid(&err) =>
                    {
                        let _account_commit = self.account_commit.lock().await;
                        self.check_transport_scope(None)?;
                        warn!(
                            error = %err,
                            "getDifference rejected by server with invalid timestamp, refreshing state and retrying once"
                        );
                        self.refresh_state_from_server().await?;
                        self.persist_state().await?;
                        recovered_from_invalid_timestamp = true;
                        continue;
                    }
                    (Err(err), _) => return Err(err),
                };
                let response = UpdatesGetDifferenceResponse::decode(response_data.as_slice())
                    .map_err(|err| {
                        SdkError::Serialization(format!(
                            "decode UpdatesGetDifferenceResponse failed: {}",
                            err
                        ))
                    })?;
                let difference = response.result.ok_or_else(|| {
                    SdkError::Serialization("missing UpdatesDifference in response".into())
                })?;
                if let (Some(scope), Some(updates_difference::Kind::UpdatesDifferenceTooLong(reset))) =
                    (envelope_scope.as_ref(), difference.kind.as_ref())
                {
                    envelope_sync::validate_plain_reset(reset, response.sync_state.as_ref())?;
                    if rebuilt_from_too_long {
                        return Err(SdkError::Config("Wire2 positions expired again after rebuilding".into()));
                    }
                    rebuilt_from_too_long = self.restart_envelope_sync(scope, snapshot).await?;
                    if rebuilt_from_too_long {
                        inbox_continuation = None;
                        inbox_confirmation_items = 0;
                        first_inbox_commit = None;
                        iterations -= 1;
                    }
                    continue;
                }
                let envelope_page = request.from_state.as_ref().map(|from| {
                    envelope_sync::decode_difference_page(
                        from, &difference, response.sync_state,
                        self.storage.app_id(), self.config.current_user_id,
                        snapshot.qts,
                    )
                }).transpose()?;
                #[cfg(target_arch = "wasm32")]
                self.validate_wasm_new_e2ee_difference_before_commit(&difference)?;

                let account_commit = Arc::new(self.account_commit.clone().lock_owned().await);
                if self.active_envelope_scope()? != envelope_scope {
                    return Err(SdkError::Config("account sync session scope changed".into()));
                }
                if self.wire2_sync_halted() {
                    return Err(crate::SdkError::operation_cancelled());
                }
                let difference_too_long = is_difference_too_long(&difference);
                let mut next_state_machine = self.state_machine.lock().clone();
                let current = next_state_machine.state();
                let outcome = if let Some(page) = &envelope_page {
                    next_state_machine.restore_account_state(UpdatesStateSnapshot {
                        qts: page.cursor.qts.max(current.qts),
                        ..page.cursor
                    });
                    if page.has_more {
                        UpdateApplyOutcome::NeedDifference
                    } else {
                        UpdateApplyOutcome::Applied
                    }
                } else {
                    next_state_machine.apply_difference(&difference)
                };
                let covered = next_state_machine.state();
                if has_new_account_positions(snapshot, current)
                    && (difference_too_long || has_new_account_positions(covered, current))
                {
                    debug!(
                        requested_pts = snapshot.pts,
                        current_pts = current.pts,
                        covered_pts = covered.pts,
                        "retrying difference after a newer account cursor was committed"
                    );
                    continue;
                }

                if difference_too_long {
                    self.rebuild_local_history_for_too_long().await?;
                    rebuilt_from_too_long = true;
                }

                let context = update_applier::DifferenceApplyContext {
                    current_user_id: self.config.current_user_id,
                };
                let requires_atomic_storage = envelope_page.is_some();
                let page_qts = envelope_page.as_ref().map(|page| page.cursor.qts);
                let next_inbox_page = envelope_page.as_ref().filter(|page| page.has_more).map(|page| page.cursor.qts);
                let page_inbox_items = envelope_page.as_ref().map_or(0, |page| page.inbox_confirmation_items);
                let confirmable_updates = collect_confirmable_qts_updates_from_difference(&difference);
                let committed = if !difference_too_long && confirmable_updates.is_empty() {
                    let on_commit = self.publish_state_on_commit(account_commit.clone(), next_state_machine.clone());
                    update_applier::try_apply_difference_page_atomically(
                        self.storage.as_ref(),
                        &difference,
                        context,
                        self.account_state_for_storage(covered),
                        envelope_scope.as_ref(),
                        envelope_page.map(|page| (page, current)),
                        on_commit,
                    ).await?
                } else {
                    None
                };
                let cursor_saved = committed.is_some();
                if requires_atomic_storage && !cursor_saved {
                    return Err(SdkError::InternalError(
                        "envelope v2 difference requires atomic updates storage".into(),
                    ));
                }
                let apply_report = match committed {
                    Some(report) => report,
                    None => update_applier::apply_difference_data_with_context_and_report(
                        self.storage.as_ref(), &difference, context,
                    ).await?,
                };
                let storage_events = apply_report.events;
                inbox_continuation = next_inbox_page;
                if page_inbox_items > 0 {
                    inbox_confirmation_items = inbox_confirmation_items.saturating_add(page_inbox_items);
                    first_inbox_commit.get_or_insert_with(Instant::now);
                }
                for update in confirmable_updates {
                    self.confirm_qts_for_applied_update(update).await?;
                }
                if !cursor_saved {
                    *self.state_machine.lock() = next_state_machine;
                }
                let emitted_events = storage_events.len();
                summary.events_applied += emitted_events;
                summary.closed_message_holes += apply_report.closed_message_holes;
                summary.new_messages_applied += storage_events
                    .iter()
                    .filter(|event| matches!(event, SdkUpdate::NewMessage { .. }))
                    .count();
                for event in &storage_events {
                    if let SdkUpdate::NewMessage { message } = event {
                        summary.new_message_coords.insert((
                            message.peer_type,
                            message.peer_id,
                            message.message_id,
                        ));
                    }
                }
                for event in storage_events {
                    self.emit_update(event);
                }

                if !cursor_saved {
                    self.persist_state().await?;
                }
                drop(account_commit);
                debug!(
                    iterations,
                    emitted_events, "difference data applied to storage"
                );

                for channel_id in collect_channel_ids_from_difference(&difference) {
                    let _ = self.trigger_get_channel_difference(channel_id).await;
                }
                for random_id in collect_message_id_ack_random_ids_from_difference(&difference) {
                    self.pending_random_ids.lock().remove(&random_id);
                }

                match outcome {
                    UpdateApplyOutcome::Applied => {
                        if let Some(scope) = envelope_scope.as_ref() {
                            if let Some(session) = inbox_session.as_ref().filter(|session| self.is_wire2_session_current(session)) {
                                let qts = self.state_machine.lock().state().qts;
                                let mut live = self.live_inbox_link.lock();
                                if let Some(active) = live.as_mut().filter(|active| active.matches(scope, session)) {
                                    active.buffered_positions.retain(|&position| position > qts);
                                } else {
                                    *live = Some(LiveInboxLink {
                                        scope: scope.clone(),
                                        link: Arc::clone(&session.send_lock),
                                        history_ready: false,
                                        buffered_positions: BTreeSet::new(),
                                        reading_inbox: false,
                                    });
                                }
                            }
                            if let (Some(qts), Some(first_commit)) = (page_qts, first_inbox_commit) {
                                self.confirm_committed_inbox_batch(
                                    scope, inbox_session.as_ref(), CommittedInboxBatch {
                                        max_qts: qts,
                                        items: inbox_confirmation_items,
                                        first_commit,
                                    },
                                    InboxBatchSource::Difference,
                                ).await;
                            }
                            let has_more_dialogs = self.bootstrap_dialog_snapshot(scope).await?;
                            let _commit = self.account_commit.lock().await;
                            self.check_transport_scope(Some(scope))?;
                            if self.connection_state() == ConnectionState::Authenticated {
                                if has_more_dialogs {
                                    *self.dialog_continuation_scope.lock() = Some(Arc::new(scope.clone()));
                                }
                                if let Some(session) = inbox_session.as_ref().filter(|session| self.is_wire2_session_current(session)) {
                                    if let Some(live) = self.live_inbox_link.lock().as_mut().filter(|live| live.matches(scope, session)) {
                                        live.history_ready = true;
                                    }
                                }
                            }
                        }
                        break;
                    }
                    UpdateApplyOutcome::NeedDifference | UpdateApplyOutcome::GapDetected => {
                        let snapshot = self.state_machine.lock().state();
                        if !requires_atomic_storage && !difference_too_long && snapshot.qts > 0 {
                            self.emit_update(SdkUpdate::EncryptedSessionGap {
                                chat_id: 0,
                                from_qts: i64::from(request.qts),
                                to_qts: snapshot.qts,
                                reason: "get_difference_qts_gap".to_string(),
                            });
                        }
                        continue
                    }
                    UpdateApplyOutcome::NeedChannelDifference => break,
                }
            }

            summary.iterations = iterations;
            if rebuilt_from_too_long {
                self.emit_update(SdkUpdate::DatabaseRebuilt);
            }
            Ok(summary)
        }
        .await;

        drop(run);
        if result.is_ok() && !self.wire2_sync_halted() {
            self.emit_update(SdkUpdate::SyncCompleted {
                updates_applied: iterations,
            });
            if self.dialog_continuation_scope.lock().is_some() {
                self.rpc.schedule_dialog_snapshot();
            }
        }
        result
    }

    /// Schedules or confirms committed inbox work, counting replays only once across batches.
    async fn confirm_committed_inbox_batch(
        &self,
        scope: &EnvelopeSyncScope,
        session: Option<&SessionHandle>,
        batch: CommittedInboxBatch,
        source: InboxBatchSource,
    ) {
        let run = self.inbox_confirmation_run.lock().await;
        let batch_size = self.config.qts_confirm_batch_size.max(1);
        let Some(session) = session else {
            if batch.items >= batch_size {
                if let Err(error) = self
                    .confirm_wire2_device_inbox(scope, None, batch.max_qts)
                    .await
                {
                    warn!(%error, "could not confirm the committed Wire2 device inbox");
                }
            }
            return;
        };
        if !self.can_confirm_inbox(session) {
            return;
        }
        let mut pending = PendingInboxConfirmation {
            scope: scope.clone(),
            session: session.clone(),
            max_qts: batch.max_qts,
            items: batch.items,
            due_at: batch.first_commit + self.inbox_confirmation_interval(),
            retry_allowed: true,
        };
        if let Some(previous) = self.pending_inbox_confirmation.lock().take() {
            if previous.scope == *scope && Arc::ptr_eq(&previous.session.session, &session.session)
            {
                pending.due_at = pending.due_at.min(previous.due_at);
                pending.max_qts = pending.max_qts.max(previous.max_qts);
                pending.items = match source {
                    InboxBatchSource::Difference => pending.items.max(previous.items),
                    InboxBatchSource::Live => pending.items.saturating_add(previous.items),
                };
                pending.retry_allowed = previous.retry_allowed || batch.max_qts > previous.max_qts;
            }
        }
        if pending.items >= batch_size || pending.due_at <= Instant::now() {
            let updates = self.confirm_or_retry_inbox(pending).await;
            drop(run);
            for update in updates {
                self.emit_update(update);
            }
        } else {
            self.defer_inbox_confirmation(pending);
        }
    }

    /// Uses an interval supported by both native timers and WASM's millisecond timer.
    fn inbox_confirmation_interval(&self) -> Duration {
        Duration::from_secs(
            self.config
                .qts_confirm_interval_secs
                .clamp(1, u64::from(u32::MAX) / 1000),
        )
    }

    /// Publishes the pending work before waking the runtime.
    fn defer_inbox_confirmation(&self, pending: PendingInboxConfirmation) {
        *self.pending_inbox_confirmation.lock() = Some(pending);
        self.rpc.schedule_inbox_confirmation();
    }

    /// Retries transient confirmation failures or reports a device correction made during recovery.
    async fn confirm_or_retry_inbox(
        &self,
        mut pending: PendingInboxConfirmation,
    ) -> Vec<SdkUpdate> {
        if !self.can_confirm_inbox(&pending.session) {
            return Vec::new();
        }
        if let Err(error) = self
            .confirm_wire2_device_inbox(&pending.scope, Some(&pending.session), pending.max_qts)
            .await
        {
            if envelope_sync::inbox_ack_beyond_delivered(&error) {
                return self.recover_inbox_delivery(&pending).await;
            }
            warn!(%error, "could not confirm the committed Wire2 device inbox");
            if pending.retry_allowed
                && matches!(
                    error,
                    crate::SdkError {
                        diagnostic: crate::SdkErrorKind::Network(_),
                        ..
                    } | crate::SdkError {
                        diagnostic: crate::SdkErrorKind::Api {
                            code: 429 | 502..=504,
                            ..
                        },
                        ..
                    }
                )
                && self.is_wire2_session_current(&pending.session)
            {
                pending.retry_allowed = false;
                pending.due_at = Instant::now() + self.inbox_confirmation_interval();
                self.defer_inbox_confirmation(pending);
            }
        }
        Vec::new()
    }

    /// Applies the first correction or reports that this link has stopped syncing.
    async fn reset_inbox_position(
        &self,
        scope: &EnvelopeSyncScope,
        session: &SessionHandle,
        server_qts: i64,
        source: InboxResetSource,
    ) -> Result<bool, SdkError> {
        let update = {
            let _confirmation = self.inbox_confirmation_run.lock().await;
            self.write_inbox_position_reset(scope, session, server_qts, source)
                .await?
        };
        if let Some(update) = update {
            let corrected = matches!(update, SdkUpdate::EncryptedSessionGap { .. });
            self.emit_update(update);
            return Ok(corrected);
        }
        Ok(false)
    }

    /// Corrects the device position once or halts the link after a second verified report.
    async fn write_inbox_position_reset(
        &self,
        scope: &EnvelopeSyncScope,
        session: &SessionHandle,
        server_qts: i64,
        source: InboxResetSource,
    ) -> Result<Option<SdkUpdate>, SdkError> {
        let account_commit = Arc::new(self.account_commit.clone().lock_owned().await);
        self.check_transport_scope(Some(scope))?;
        if !self.is_wire2_session_current(session) {
            return Ok(None);
        }
        {
            let mut recovery = self.inbox_position_recovery.lock();
            if let Some(state) = recovery
                .as_mut()
                .filter(|state| Arc::ptr_eq(&state.link, &session.send_lock))
            {
                if state.halted {
                    return Ok(None);
                }
                state.halted = true;
                drop(recovery);
                *self.live_inbox_link.lock() = None;
                *self.pending_inbox_gap.lock() = None;
                *self.pending_inbox_confirmation.lock() = None;
                *self.dialog_continuation_scope.lock() = None;
                warn!(
                    app_id = scope.app_id,
                    server_qts, "Wire2 sync halted after a repeat QTS position error"
                );
                return Ok(Some(SdkUpdate::SyncError {
                    reason: SyncErrorReason::PositionAhead {
                        queue: SyncPositionQueue::Qts,
                    },
                    fatal: true,
                }));
            }
        }
        let before = self.state_machine.lock().state();
        if !(0..before.qts).contains(&server_qts) {
            return Ok(None);
        }
        let cursor = UpdatesStateSnapshot {
            qts: server_qts,
            ..before
        };
        let reset = ResetInboxPosition {
            scope: scope.clone(),
            cursor: self.account_state_for_storage(cursor),
        };
        let state_machine = self.state_machine.clone();
        let recovery = self.inbox_position_recovery.clone();
        let pending_confirmation = self.pending_inbox_confirmation.clone();
        let pending_gap = self.pending_inbox_gap.clone();
        let live_link = self.live_inbox_link.clone();
        let scope = scope.clone();
        let session = session.clone();
        let worker_commit = account_commit.clone();
        let on_commit = move || {
            state_machine.lock().restore_account_state(cursor);
            *recovery.lock() = Some(InboxPositionRecovery {
                link: Arc::clone(&session.send_lock),
                halted: false,
            });
            {
                let mut pending = pending_confirmation.lock();
                if pending.as_ref().is_some_and(|pending| {
                    pending.scope == scope
                        && Arc::ptr_eq(&pending.session.send_lock, &session.send_lock)
                }) {
                    *pending = None;
                }
            }
            {
                let mut gap = pending_gap.lock();
                if gap
                    .as_ref()
                    .is_some_and(|gap| gap.matches(&scope, &session))
                {
                    *gap = None;
                }
            }
            if let Some(live) = live_link
                .lock()
                .as_mut()
                .filter(|live| live.matches(&scope, &session))
            {
                live.buffered_positions.clear();
                live.reading_inbox = matches!(source, InboxResetSource::LiveRead);
            }
            drop(worker_commit);
        };
        if commit_owned_batch_then(self.storage.as_ref(), reset, on_commit)
            .await?
            .is_none()
        {
            return Err(SdkError::StorageError(
                "Wire2 inbox reset requires atomic updates storage".into(),
            ));
        }
        debug!(
            previous_qts = before.qts,
            server_qts, "reset scoped Wire2 inbox position"
        );
        drop(account_commit);
        Ok(Some(SdkUpdate::EncryptedSessionGap {
            chat_id: 0,
            from_qts: server_qts,
            to_qts: before.qts,
            reason: "position_reset".into(),
        }))
    }

    /// Reissues a live device request after committing an authoritative position correction.
    async fn request_live_inbox_page(
        &self,
        gap: &PendingInboxGap,
        mut after_qts: i64,
    ) -> Result<MessagesGetInboxResponse, SdkError> {
        loop {
            let error = match self
                .request_wire2_inbox_page(&gap.scope, &gap.session, after_qts)
                .await
            {
                Ok(page) => return Ok(page),
                Err(error) => error,
            };
            let Some(server_qts) = envelope_sync::inbox_position_ahead(&error, after_qts) else {
                return Err(error);
            };
            if !self
                .reset_inbox_position(
                    &gap.scope,
                    &gap.session,
                    server_qts,
                    InboxResetSource::LiveRead,
                )
                .await?
            {
                return Err(error);
            }
            after_qts = server_qts;
        }
    }

    /// Enforces the delivery guard pause for one authenticated link.
    fn can_confirm_inbox(&self, session: &SessionHandle) -> bool {
        self.is_wire2_session_current(session)
            && !self.wire2_sync_halted()
            && !self
                .inbox_delivery_rejection
                .lock()
                .as_ref()
                .is_some_and(|state| {
                    state.confirmations_paused && Arc::ptr_eq(&state.link, &session.send_lock)
                })
    }

    /// Allows one recovery on this link and pauses confirmation on the next guard error.
    fn record_inbox_delivery_rejection(&self, session: &SessionHandle) -> bool {
        if !self.is_wire2_session_current(session) {
            return false;
        }
        let mut rejection = self.inbox_delivery_rejection.lock();
        let retry_allowed = !rejection
            .as_ref()
            .is_some_and(|state| Arc::ptr_eq(&state.link, &session.send_lock));
        *rejection = Some(InboxDeliveryRejection {
            link: Arc::clone(&session.send_lock),
            confirmations_paused: !retry_allowed,
        });
        warn!(
            retry_allowed,
            "Wire2 inbox acknowledgement exceeded delivered position"
        );
        retry_allowed
    }

    /// Replays delivered coverage, applying a verified device correction under the confirmation lock.
    async fn recover_inbox_delivery(&self, pending: &PendingInboxConfirmation) -> Vec<SdkUpdate> {
        if !self.record_inbox_delivery_rejection(&pending.session) {
            return Vec::new();
        }
        self.emit_update(SdkUpdate::SyncError {
            reason: SyncErrorReason::AckBeyondDelivered,
            fatal: false,
        });
        let mut position_updates = Vec::new();
        let result = async {
            let Some(mut after_qts) = self.storage.get_envelope_acked_qts(&pending.scope).await?
            else {
                return Ok(());
            };
            let page = loop {
                let error = match self
                    .request_wire2_inbox_page(&pending.scope, &pending.session, after_qts)
                    .await
                {
                    Ok(page) => break page,
                    Err(error) => error,
                };
                let Some(server_qts) = envelope_sync::inbox_position_ahead(&error, after_qts)
                else {
                    return Err(error);
                };
                let Some(update) = self
                    .write_inbox_position_reset(
                        &pending.scope,
                        &pending.session,
                        server_qts,
                        InboxResetSource::Acknowledgment,
                    )
                    .await?
                else {
                    return Err(error);
                };
                let corrected = matches!(update, SdkUpdate::EncryptedSessionGap { .. });
                position_updates.push(update);
                if !corrected {
                    return Err(error);
                }
                after_qts = server_qts;
            };
            if !position_updates.is_empty() {
                if page.head_qts > after_qts {
                    self.schedule_inbox_gap(PendingInboxGap {
                        scope: pending.scope.clone(),
                        session: pending.session.clone(),
                        target_qts: page.head_qts,
                        due_at: Instant::now(),
                        retry_index: 0,
                    });
                }
                return Ok(());
            }
            let max_qts = page.covered_qts.min(pending.max_qts);
            self.confirm_wire2_device_inbox(&pending.scope, Some(&pending.session), max_qts)
                .await
        }
        .await;
        if let Err(error) = result {
            if envelope_sync::inbox_ack_beyond_delivered(&error) {
                self.record_inbox_delivery_rejection(&pending.session);
            }
            warn!(%error, "could not restore the Wire2 inbox delivery watermark");
        }
        position_updates
    }

    /// Requests a validated device inbox page on the account sync network slot.
    async fn request_wire2_inbox_page(
        &self,
        scope: &EnvelopeSyncScope,
        session: &SessionHandle,
        after_qts: i64,
    ) -> Result<MessagesGetInboxResponse, SdkError> {
        const LIMIT: i32 = 100;
        let request = MessagesGetInboxRequest {
            after_qts,
            limit: LIMIT,
        };
        let bytes = {
            let _slot = self.account_sync_rpc.lock().await;
            self.check_transport_scope(Some(scope))?;
            if !self.is_wire2_session_current(session) {
                return Err(SdkError::NotConnected("Wire2 inbox link changed".into()));
            }
            self.rpc
                .call_with_response(
                    ApiMethodId::ApiMessagesGetInbox as i32,
                    request.encode_to_vec(),
                )
                .await?
        };
        self.check_transport_scope(Some(scope))?;
        if !self.is_wire2_session_current(session) {
            return Err(SdkError::NotConnected("Wire2 inbox link changed".into()));
        }
        let page = MessagesGetInboxResponse::decode(bytes.as_slice()).map_err(|error| {
            SdkError::Serialization(format!("invalid Wire2 inbox page: {error}"))
        })?;
        let mut previous = after_qts;
        if page.covered_qts < after_qts
            || page.covered_qts > page.head_qts
            || page.has_more != (page.covered_qts < page.head_qts)
            || (page.has_more && page.covered_qts == after_qts)
            || page.entries.len() > LIMIT as usize
            || page.entries.iter().any(|entry| {
                let invalid = entry.qts <= previous || entry.qts > page.covered_qts;
                previous = entry.qts;
                invalid
            })
        {
            return Err(SdkError::Serialization(
                "invalid Wire2 inbox page coverage".into(),
            ));
        }
        Ok(page)
    }

    /// Keeps the initial hold or scheduled retry and merges the highest pending coverage.
    fn schedule_inbox_gap(&self, mut gap: PendingInboxGap) {
        if !self.is_live_inbox_link(&gap.scope, &gap.session) {
            return;
        }
        let mut pending = self.pending_inbox_gap.lock();
        if let Some(previous) = pending.as_ref().filter(|previous| {
            previous.scope == gap.scope
                && Arc::ptr_eq(&previous.session.send_lock, &gap.session.send_lock)
        }) {
            if gap.retry_index == 0 {
                if previous.retry_index > 0 {
                    gap.retry_index = previous.retry_index;
                    gap.due_at = previous.due_at;
                } else {
                    gap.due_at = gap.due_at.min(previous.due_at);
                }
            }
            gap.target_qts = gap.target_qts.max(previous.target_qts);
        }
        debug!(
            target_qts = gap.target_qts,
            "holding Wire2 device inbox gap"
        );
        *pending = Some(gap);
        drop(pending);
        self.rpc.schedule_inbox_gap();
    }

    /// Retries on the same link using the account sync backoff, capped at its final delay.
    fn retry_inbox_gap(&self, mut gap: PendingInboxGap) {
        let delays = &self.config.get_difference_retry_delays_secs;
        let seconds = delays
            .get(gap.retry_index)
            .or_else(|| delays.last())
            .copied()
            .unwrap_or(1)
            .clamp(1, u64::from(u32::MAX) / 1000);
        gap.retry_index = gap.retry_index.saturating_add(1);
        gap.due_at = Instant::now() + Duration::from_secs(seconds);
        debug!(
            retry_index = gap.retry_index,
            delay_secs = seconds,
            "retrying Wire2 device inbox read"
        );
        self.schedule_inbox_gap(gap);
    }

    /// Verifies that this connection has already completed its first account difference.
    fn is_live_inbox_link(&self, scope: &EnvelopeSyncScope, session: &SessionHandle) -> bool {
        self.is_wire2_session_current(session)
            && self
                .live_inbox_link
                .lock()
                .as_ref()
                .is_some_and(|live| live.matches(scope, session))
    }

    /// Merges validated open entries and extends the staged cursor through contiguous positions.
    fn replay_buffered_inbox_positions(
        &self,
        scope: &EnvelopeSyncScope,
        session: &SessionHandle,
        push: &mut envelope_sync::EnvelopePush,
    ) -> Option<BTreeSet<i64>> {
        let (mut buffered, reading_inbox) = {
            let link = self.live_inbox_link.lock();
            let live = link.as_ref().filter(|live| live.matches(scope, session))?;
            (live.buffered_positions.clone(), live.reading_inbox)
        };
        buffered.extend(push.held_inbox_positions.iter().copied());
        buffered.retain(|&position| position > push.cursor.qts);
        if !reading_inbox {
            push.inbox_confirmation_items +=
                Self::drain_contiguous_inbox_positions(&mut buffered, &mut push.cursor.qts);
        }
        Some(buffered)
    }

    /// Consumes each consecutively buffered position immediately after the supplied cursor.
    fn drain_contiguous_inbox_positions(buffered: &mut BTreeSet<i64>, qts: &mut i64) -> usize {
        let mut items = 0;
        while let Some(next) = qts.checked_add(1) {
            if !buffered.remove(&next) {
                break;
            }
            *qts = next;
            items += 1;
        }
        items
    }

    /// Publishes the remaining positions only after any staged cursor change has committed.
    fn save_live_inbox_buffer(
        &self,
        scope: &EnvelopeSyncScope,
        session: &SessionHandle,
        buffered: BTreeSet<i64>,
        covered_qts: i64,
        observed_at: Instant,
    ) {
        let target = buffered.last().copied();
        {
            let mut live = self.live_inbox_link.lock();
            let Some(live) = live.as_mut().filter(|live| live.matches(scope, session)) else {
                return;
            };
            live.buffered_positions = buffered;
        }
        if let Some(target_qts) = target {
            let interval =
                Duration::from_millis(self.config.gap_wait_timeout_ms.min(u64::from(u32::MAX)));
            self.schedule_inbox_gap(PendingInboxGap {
                scope: scope.clone(),
                session: session.clone(),
                target_qts,
                due_at: observed_at + interval,
                retry_index: 0,
            });
        } else {
            self.clear_covered_inbox_gap(scope, session, Some(covered_qts));
        }
    }

    /// Clears the hold once its target is applied, or when overflow requires a fresh difference.
    fn clear_covered_inbox_gap(
        &self,
        scope: &EnvelopeSyncScope,
        session: &SessionHandle,
        covered_qts: Option<i64>,
    ) {
        let mut gap = self.pending_inbox_gap.lock();
        if gap.as_ref().is_some_and(|pending| {
            pending.matches(scope, session)
                && covered_qts.is_none_or(|covered| pending.target_qts <= covered)
        }) {
            *gap = None;
        }
    }

    /// Uses the current applied QTS for a live device read, unless the gap has already closed.
    async fn read_live_inbox(&self, gap: &PendingInboxGap) -> Result<Option<i64>, SdkError> {
        let _run = self.difference_run.lock().await;
        let mut after_qts = {
            let _commit = self.account_commit.lock().await;
            if !self.is_live_inbox_link(&gap.scope, &gap.session) {
                return Ok(None);
            }
            self.check_transport_scope(Some(&gap.scope))?;
            let qts = self.state_machine.lock().state().qts;
            if let Some(live) = self
                .live_inbox_link
                .lock()
                .as_mut()
                .filter(|live| live.matches(&gap.scope, &gap.session))
            {
                live.reading_inbox = qts < gap.target_qts;
            }
            qts
        };
        if after_qts >= gap.target_qts {
            self.finish_live_inbox_read(gap, true).await?;
            return Ok(None);
        }

        let result = async {
            let mut head = gap.target_qts;
            for _ in 0..self.config.max_difference_recursion.max(1) {
                let page = self.request_live_inbox_page(gap, after_qts).await?;
                self.commit_live_inbox_page(gap, &page).await?;
                if !page.has_more {
                    return Ok(None);
                }
                after_qts = page.covered_qts;
                head = page.head_qts;
            }
            Ok(Some(head))
        }
        .await;
        if !matches!(&result, Ok(Some(_))) {
            self.finish_live_inbox_read(gap, result.is_ok()).await?;
        }
        result
    }

    /// Releases the read gate and commits the contiguous buffered tail after the last page.
    async fn finish_live_inbox_read(
        &self,
        gap: &PendingInboxGap,
        replay: bool,
    ) -> Result<(), SdkError> {
        let account_commit = Arc::new(self.account_commit.clone().lock_owned().await);
        if !self.is_live_inbox_link(&gap.scope, &gap.session) {
            return Ok(());
        }
        self.check_transport_scope(Some(&gap.scope))?;
        let mut buffered = {
            let mut link = self.live_inbox_link.lock();
            let Some(live) = link
                .as_mut()
                .filter(|live| live.matches(&gap.scope, &gap.session))
            else {
                return Ok(());
            };
            live.reading_inbox = false;
            if !replay {
                return Ok(());
            }
            live.buffered_positions.clone()
        };
        let before = self.state_machine.lock().state();
        let mut qts = before.qts;
        buffered.retain(|&position| position > qts);
        let items = Self::drain_contiguous_inbox_positions(&mut buffered, &mut qts);
        if items == 0 {
            return Ok(());
        }
        let first_commit = self
            .store_live_inbox_position(&gap.scope, before, qts, &account_commit)
            .await?;
        self.save_live_inbox_buffer(&gap.scope, &gap.session, buffered, qts, first_commit);
        drop(account_commit);
        self.confirm_committed_inbox_batch(
            &gap.scope,
            Some(&gap.session),
            CommittedInboxBatch {
                max_qts: qts,
                items,
                first_commit,
            },
            InboxBatchSource::Live,
        )
        .await;
        Ok(())
    }

    /// Commits the newly covered prefix and preserves the account queues' current positions.
    async fn commit_live_inbox_page(
        &self,
        gap: &PendingInboxGap,
        page: &MessagesGetInboxResponse,
    ) -> Result<(), SdkError> {
        let account_commit = Arc::new(self.account_commit.clone().lock_owned().await);
        self.check_transport_scope(Some(&gap.scope))?;
        if !self.is_live_inbox_link(&gap.scope, &gap.session) {
            return Err(SdkError::NotConnected("Wire2 inbox link changed".into()));
        }
        let before = self.state_machine.lock().state();
        if page.covered_qts <= before.qts {
            return Ok(());
        }
        let first_new = page
            .entries
            .partition_point(|entry| entry.qts <= before.qts);
        let items = envelope_sync::inbox_confirmation_count(
            &page.entries[first_new..],
            before.qts,
            page.covered_qts,
            before.qts,
        )
        .ok_or_else(|| SdkError::Serialization("unsupported Wire2 device inbox entry".into()))?;
        let qts = page.covered_qts;
        let first_commit = self
            .store_live_inbox_position(&gap.scope, before, qts, &account_commit)
            .await?;
        if let Some(live) = self
            .live_inbox_link
            .lock()
            .as_mut()
            .filter(|live| live.matches(&gap.scope, &gap.session))
        {
            live.buffered_positions.retain(|&position| position > qts);
        }
        self.clear_covered_inbox_gap(&gap.scope, &gap.session, Some(qts));
        debug!(
            after_qts = before.qts,
            covered_qts = qts,
            items,
            "committed Wire2 device inbox page"
        );
        drop(account_commit);
        self.confirm_committed_inbox_batch(
            &gap.scope,
            Some(&gap.session),
            CommittedInboxBatch {
                max_qts: qts,
                items,
                first_commit,
            },
            InboxBatchSource::Live,
        )
        .await;
        Ok(())
    }

    /// Advances the scoped QTS and its acknowledgment baseline within the account commit lock.
    async fn store_live_inbox_position(
        &self,
        scope: &EnvelopeSyncScope,
        before: UpdatesStateSnapshot,
        qts: i64,
        account_commit: &Arc<tokio::sync::OwnedMutexGuard<()>>,
    ) -> Result<Instant, SdkError> {
        let cursor = UpdatesStateSnapshot { qts, ..before };
        let batch = EnvelopePushBatch {
            account_updates: Vec::new(),
            state_entries: Vec::new(),
            scope: scope.clone(),
            owner_id: None,
            cursor: self.account_state_for_storage(cursor),
            inbox_ack_baseline: Some(before.qts),
            events: None,
        };
        let mut next = self.state_machine.lock().clone();
        next.restore_account_state(cursor);
        let on_commit = self.publish_state_on_commit(account_commit.clone(), next);
        if commit_owned_batch_then(self.storage.as_ref(), batch, on_commit)
            .await?
            .is_none()
        {
            return Err(SdkError::InternalError(
                "Wire2 device inbox requires atomic updates storage".into(),
            ));
        }
        Ok(Instant::now())
    }

    /// Verifies that even a reconnected session with the same account and device is distinct.
    fn is_wire2_session_current(&self, expected: &SessionHandle) -> bool {
        self.rpc
            .wire2_sync_session()
            .is_some_and(|current| Arc::ptr_eq(&current.session, &expected.session))
    }

    /// Stops sync work only on the physical connection that received a fatal position error.
    fn wire2_sync_halted(&self) -> bool {
        self.rpc.wire2_sync_session().is_some_and(|session| {
            self.inbox_position_recovery
                .lock()
                .as_ref()
                .is_some_and(|state| state.halted && Arc::ptr_eq(&state.link, &session.send_lock))
        })
    }

    /// Confirms a committed and delivered inbox position, then persists the successful receipt.
    async fn confirm_wire2_device_inbox(
        &self,
        scope: &EnvelopeSyncScope,
        session: Option<&SessionHandle>,
        max_qts: i64,
    ) -> Result<(), SdkError> {
        {
            let _commit = self.account_commit.lock().await;
            self.check_transport_scope(Some(scope))?;
            let Some(acked) = self.storage.get_envelope_acked_qts(scope).await? else {
                return Ok(());
            };
            if max_qts <= acked {
                return Ok(());
            }
            if max_qts > self.state_machine.lock().state().qts {
                return Err(SdkError::StorageError(
                    "Wire2 inbox confirmation precedes local commit".into(),
                ));
            }
        }
        if session.is_some_and(|session| !self.is_wire2_session_current(session)) {
            return Ok(());
        }
        let request = MessagesAckInboxRequest { max_qts };
        let bytes = self
            .rpc
            .call_with_response(
                ApiMethodId::ApiMessagesAckInbox as i32,
                request.encode_to_vec(),
            )
            .await?;
        let response = MessagesAckInboxResponse::decode(bytes.as_slice()).map_err(|error| {
            SdkError::Serialization(format!("invalid Wire2 inbox confirmation: {error}"))
        })?;
        if response.acked < 0 {
            return Err(SdkError::Serialization(
                "negative Wire2 inbox confirmation count".into(),
            ));
        }
        let _commit = self.account_commit.lock().await;
        self.check_transport_scope(Some(scope))?;
        if session.is_some_and(|session| !self.is_wire2_session_current(session)) {
            return Ok(());
        }
        self.storage.save_envelope_acked_qts(scope, max_qts).await?;
        debug!(
            app_id = scope.app_id,
            qts = max_qts,
            removed_count = response.acked,
            "confirmed committed Wire2 device inbox"
        );
        Ok(())
    }

    /// Commits the first page after the final difference and reports any unfinished continuation.
    async fn bootstrap_dialog_snapshot(&self, scope: &EnvelopeSyncScope) -> Result<bool, SdkError> {
        let Some(owner_id) = self.config.current_user_id.filter(|id| *id > 0) else {
            return Ok(false);
        };
        if !self.storage.supports_envelope_dialogs() {
            return Ok(false);
        }
        for _ in 0..3 {
            match self
                .commit_next_dialog_page(scope, owner_id, DialogPageMode::First)
                .await?
            {
                DialogPageResult::Pending => return Ok(true),
                DialogPageResult::Complete | DialogPageResult::Suspended => return Ok(false),
                DialogPageResult::Retry => {}
            }
        }
        Err(SdkError::InternalError(
            "Wire2 dialog snapshot repeatedly raced a new account position".into(),
        ))
    }

    /// Checks the live phase under the account commit lock, including same-scope reconnects.
    fn dialog_page_is_current(&self, mode: DialogPageMode<'_>) -> bool {
        if self.wire2_sync_halted() {
            return false;
        }
        match mode {
            DialogPageMode::First => self.connection_state() == ConnectionState::Authenticated,
            DialogPageMode::Continue(live) => self
                .dialog_continuation_scope
                .lock()
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, live)),
        }
    }

    /// Requests one page and retries if its account position became stale.
    async fn commit_next_dialog_page(
        &self,
        scope: &EnvelopeSyncScope,
        owner_id: i64,
        mode: DialogPageMode<'_>,
    ) -> Result<DialogPageResult, SdkError> {
        use im_protocol::wire2::control::BASIC_GROUP_DIALOGS_V1;

        let (request, progress, baseline, session) = {
            let _commit = self.account_commit.lock().await;
            if !self.dialog_page_is_current(mode) {
                return Ok(DialogPageResult::Suspended);
            }
            self.check_transport_scope(Some(scope))?;
            let session = self.rpc.wire2_sync_session();
            let include_basic_groups = session.as_ref().map_or_else(
                || self.rpc.has_negotiated_capability(BASIC_GROUP_DIALOGS_V1),
                |session| session.has_capability(BASIC_GROUP_DIALOGS_V1),
            );
            let progress = self
                .storage
                .get_envelope_dialog_record(scope, dialog_snapshot::PROGRESS_KEY)
                .await?;
            let requested_cursor = progress
                .as_ref()
                .and_then(|record| record.cursor_for_snapshot(include_basic_groups));
            match requested_cursor {
                Some("") => return Ok(DialogPageResult::Complete),
                Some(_) if matches!(mode, DialogPageMode::First) => {
                    return Ok(DialogPageResult::Pending)
                }
                None if matches!(mode, DialogPageMode::Continue(_)) => {
                    return Ok(DialogPageResult::Complete)
                }
                _ => {}
            }
            (
                MessagesGetDialogsRequest {
                    limit: dialog_snapshot::PAGE_SIZE,
                    cursor: requested_cursor.unwrap_or_default().to_owned(),
                    include_basic_groups,
                    ..Default::default()
                },
                progress,
                self.state_machine.lock().state(),
                session,
            )
        };
        let bytes = self
            .rpc
            .call_with_response(
                ApiMethodId::ApiMessagesGetdialogs as i32,
                request.encode_to_vec(),
            )
            .await?;
        let page = MessagesGetDialogsResponse::decode(bytes.as_slice())
            .map_err(|error| SdkError::Serialization(error.to_string()))?;
        let state = page.state.as_ref().ok_or_else(|| {
            SdkError::Serialization("missing Wire2 dialog snapshot position".into())
        })?;
        if state.pts < baseline.pts
            || state.seq < baseline.seq
            || page.has_more == page.next_cursor.is_empty()
            || (page.has_more && (page.items.is_empty() || page.next_cursor == request.cursor))
            || page.items.len() > dialog_snapshot::PAGE_SIZE as usize
        {
            return Err(SdkError::Serialization(
                "invalid Wire2 dialog snapshot page or position".into(),
            ));
        }
        let _commit = self.account_commit.lock().await;
        if !self.dialog_page_is_current(mode) {
            return Ok(DialogPageResult::Suspended);
        }
        self.check_transport_scope(Some(scope))?;
        if let Some(session) = &session {
            if !self.is_wire2_session_current(session) {
                return Ok(DialogPageResult::Suspended);
            }
            // Waiting for the PUSH queue here could deadlock the account worker's own bootstrap.
            if self
                .observed_dialog_positions
                .lock()
                .as_ref()
                .is_some_and(|observed| {
                    observed.scope == *scope
                        && Arc::ptr_eq(&observed.link, &session.send_lock)
                        && (observed.pts > state.pts || observed.seq > state.seq)
                })
            {
                debug!(
                    app_id = scope.app_id,
                    "retrying Wire2 dialog snapshot behind received PUSH"
                );
                return Ok(DialogPageResult::Retry);
            }
        }
        let batch = dialog_snapshot::SnapshotBatch {
            scope: scope.clone(),
            owner_id,
            previous: progress,
            include_basic_groups: request.include_basic_groups,
            page,
            events: Vec::new(),
            retry: false,
        };
        let batch = commit_owned_batch(self.storage.as_ref(), batch)
            .await?
            .ok_or_else(|| {
                SdkError::InternalError("dialog snapshot requires atomic updates storage".into())
            })?;
        if !self.dialog_page_is_current(mode)
            || session
                .as_ref()
                .is_some_and(|session| !self.is_wire2_session_current(session))
        {
            return Ok(DialogPageResult::Suspended);
        }
        self.check_transport_scope(Some(scope))?;
        if batch.retry {
            debug!(
                app_id = scope.app_id,
                "retrying Wire2 dialog snapshot after the local checkpoint advanced"
            );
            return Ok(DialogPageResult::Retry);
        }
        debug!(
            app_id = scope.app_id,
            dialog_count = batch.events.len(),
            "committed Wire2 dialog snapshot page"
        );
        for event in batch.events {
            self.emit_update(event);
        }
        Ok(if batch.page.has_more {
            DialogPageResult::Pending
        } else {
            DialogPageResult::Complete
        })
    }

    /// Reads the baseline response on the current transport.
    async fn request_updates_state(&self) -> Result<UpdatesGetStateResponse, SdkError> {
        let _slot = self.account_sync_rpc.lock().await;
        let response_data = self
            .rpc
            .call_with_response(
                ApiMethodId::ApiUpdatesGetstate as i32,
                UpdatesGetStateRequest {}.encode_to_vec(),
            )
            .await?;
        UpdatesGetStateResponse::decode(response_data.as_slice()).map_err(|err| {
            SdkError::Serialization(format!("decode UpdatesGetStateResponse failed: {}", err))
        })
    }

    /// Uses getState to reset the legacy cursor during initialization or timestamp recovery.
    async fn refresh_state_from_server(&self) -> Result<(), SdkError> {
        let response = self.request_updates_state().await?;
        self.check_transport_scope(None)?;
        if let Some(state) = response.result {
            self.state_machine.lock().apply_state(Some(&state));
        }
        Ok(())
    }

    /// 触发 getChannelDifference（§2.2.7）
    pub async fn trigger_get_channel_difference(
        &self,
        channel_id: i64,
    ) -> std::result::Result<(), SdkError> {
        if self.connection_state() != ConnectionState::Authenticated {
            self.need_get_diff.store(true, Ordering::Release);
            debug!(
                channel_id,
                state = ?self.connection_state(),
                "skip getChannelDifference because connection is not authenticated"
            );
            return Ok(());
        }

        if channel_id <= 0 {
            return Err(SdkError::invalid_input(
                "channel_id must be positive for getChannelDifference",
            ));
        }

        let mut iterations = 0u32;
        let max_iterations = self.config.max_difference_recursion.max(1) as u32;
        loop {
            if iterations >= max_iterations {
                warn!(
                    channel_id,
                    max_iterations, "getChannelDifference reached recursion cap"
                );
                break;
            }
            iterations += 1;

            let pts = self
                .storage
                .get_channel_pts(channel_id)
                .await
                .unwrap_or(0)
                .max(0);
            let request = UpdatesGetChannelDifferenceRequest {
                force: Some(true),
                channel: Some(InputChannel {
                    kind: Some(input_channel::Kind::InputChannel(InputChannelCtor {
                        channel_id,
                        access_hash: 0,
                        app_id: None,
                    })),
                }),
                filter: Some(ChannelMessagesFilter {
                    kind: Some(channel_messages_filter::Kind::ChannelMessagesFilterEmpty(
                        ChannelMessagesFilterEmptyCtor {},
                    )),
                }),
                pts,
                limit: self.config.get_channel_difference_limit.max(1),
            };

            let response_data = self
                .rpc
                .call_with_response(
                    ApiMethodId::ApiUpdatesGetchanneldifference as i32,
                    request.encode_to_vec(),
                )
                .await?;
            let response = UpdatesGetChannelDifferenceResponse::decode(response_data.as_slice())
                .map_err(|err| {
                    SdkError::Serialization(format!(
                        "decode UpdatesGetChannelDifferenceResponse failed: {}",
                        err
                    ))
                })?;
            let difference = response.result.ok_or_else(|| {
                SdkError::Serialization("missing UpdatesChannelDifference in response".into())
            })?;

            let outcome = {
                let _account_commit = self.account_commit.lock().await;
                let mut state_machine = self.state_machine.lock();
                state_machine.apply_channel_difference(channel_id, &difference)
            };
            let storage_events =
                update_applier::apply_channel_difference_data(self.storage.as_ref(), &difference)
                    .await?;
            let emitted_events = storage_events.len();
            for event in storage_events {
                self.emit_update(event);
            }
            let current_pts = self.state_machine.lock().channel_pts(channel_id);
            self.storage
                .save_channel_pts(channel_id, current_pts)
                .await?;
            debug!(
                channel_id,
                emitted_events, current_pts, "channel difference data applied to storage"
            );

            if outcome != UpdateApplyOutcome::NeedChannelDifference {
                break;
            }
        }
        Ok(())
    }

    /// updatesTooLong 处理（§2.4.1）
    pub async fn handle_too_long(&self) -> std::result::Result<(), SdkError> {
        if self
            .is_rebuilding
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            debug!("tooLong rebuild already in progress, skipping duplicate trigger");
            return Ok(());
        }

        let result = async {
            {
                let _account_commit = self.account_commit.lock().await;
                if self.active_envelope_scope()?.is_some() {
                    return Err(SdkError::Serialization(
                        "envelope v2 history recovery requires envelope-aware processing".into(),
                    ));
                }
                self.rebuild_local_history_for_too_long().await?;
            }
            self.trigger_get_difference().await?;
            self.emit_update(SdkUpdate::DatabaseRebuilt);
            Ok(())
        }
        .await;

        self.is_rebuilding.store(false, Ordering::Release);
        result
    }

    async fn rebuild_local_history_for_too_long(&self) -> std::result::Result<(), SdkError> {
        self.storage.cleanup_for_too_long().await?;
        {
            let mut queue = self.pending_queue.lock();
            queue.clear(PendingUpdateType::Pts);
            queue.clear(PendingUpdateType::Qts);
            queue.clear(PendingUpdateType::Seq);
            queue.clear(PendingUpdateType::ChannelPts);
        }
        self.emit_update(SdkUpdate::HistoryInvalidated {
            peer_type: 0,
            peer_id: 0,
            min_id: 0,
            max_id: i64::MAX,
            reason: "updates_too_long_rebuild".to_string(),
        });
        Ok(())
    }

    /// 注册更新侦听器
    pub fn register_listener(&self, listener: Arc<dyn UpdateListener>) {
        let mut listeners = match self.listeners.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if listeners
            .iter()
            .any(|current| Arc::ptr_eq(current, &listener))
        {
            return;
        }
        listeners.push(listener);
    }

    /// 移除更新侦听器
    pub fn unregister_listener(&self, listener: &Arc<dyn UpdateListener>) {
        let mut listeners = match self.listeners.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        listeners.retain(|current| !Arc::ptr_eq(current, listener));
    }

    /// 获取当前状态快照
    pub fn state_snapshot(&self) -> UpdatesStateSnapshot {
        self.state_machine.lock().state()
    }

    // ===== 内部方法 =====

    /// Atomically commits the packet and its account positions for the authenticated device.
    async fn commit_envelope_push(
        &self,
        scope: &EnvelopeSyncScope,
        updates: &UkUpdates,
    ) -> Result<bool, SdkError> {
        self.check_transport_scope(Some(scope))?;
        if self.wire2_sync_halted() {
            return Ok(true);
        }
        if let Some(typing) = realtime_typing_push(updates, scope.app_id) {
            let events = update_applier::apply_realtime_update(typing).await?;
            self.check_transport_scope(Some(scope))?;
            for event in events {
                self.emit_update(event);
            }
            return Ok(true);
        }
        self.ensure_transport_cursor().await?;
        let account_commit = Arc::new(self.account_commit.clone().lock_owned().await);
        if self.wire2_sync_halted() {
            return Ok(true);
        }
        if self.active_envelope_scope()?.as_ref() != Some(scope) {
            return Err(SdkError::Config(
                "account PUSH session scope changed".into(),
            ));
        }
        let before = self.state_machine.lock().state();
        let inbox_session = self
            .rpc
            .wire2_sync_session()
            .filter(|session| self.is_live_inbox_link(scope, session));
        let inbox_mode = inbox_session
            .as_ref()
            .and_then(|session| {
                self.live_inbox_link
                    .lock()
                    .as_ref()
                    .filter(|live| live.matches(scope, session))
                    .map(|live| {
                        if live.reading_inbox {
                            envelope_sync::InboxPushMode::Buffer
                        } else {
                            envelope_sync::InboxPushMode::Apply
                        }
                    })
            })
            .unwrap_or(envelope_sync::InboxPushMode::AwaitDifference);
        let Some(mut push) = envelope_sync::decode_push(
            updates,
            before,
            scope.app_id,
            self.config.current_user_id,
            inbox_mode,
        ) else {
            return Ok(false);
        };
        let observed_at = Instant::now();
        let buffered = if let Some(session) = inbox_session
            .as_ref()
            .filter(|_| push.inbox_confirmation_items > 0 || !push.held_inbox_positions.is_empty())
        {
            let buffered = self
                .replay_buffered_inbox_positions(scope, session, &mut push)
                .ok_or_else(|| SdkError::NotConnected("Wire2 inbox link changed".into()))?;
            if buffered.len() > self.config.max_pending_updates {
                self.save_live_inbox_buffer(
                    scope,
                    session,
                    BTreeSet::new(),
                    before.qts,
                    observed_at,
                );
                self.clear_covered_inbox_gap(scope, session, None);
                debug!("Wire2 device inbox buffer overflowed, requesting account difference");
                return Ok(false);
            }
            Some((session, buffered))
        } else {
            None
        };
        if push.account_updates.is_empty()
            && push.state_entries.is_empty()
            && push.inbox_confirmation_items == 0
        {
            if let Some((session, buffered)) = buffered {
                self.save_live_inbox_buffer(scope, session, buffered, push.cursor.qts, observed_at);
            }
            return Ok(true);
        }
        let account_update_count = push.account_updates.len();
        let state_entry_count = push.state_entries.len();
        let batch = EnvelopePushBatch {
            account_updates: push.account_updates,
            state_entries: push.state_entries,
            scope: scope.clone(),
            owner_id: self.config.current_user_id,
            cursor: self.account_state_for_storage(push.cursor),
            inbox_ack_baseline: (push.inbox_confirmation_items > 0).then_some(before.qts),
            events: None,
        };
        let mut next = self.state_machine.lock().clone();
        next.restore_account_state(push.cursor);
        let on_commit = self.publish_state_on_commit(account_commit.clone(), next);
        let batch = commit_owned_batch_then(self.storage.as_ref(), batch, on_commit)
            .await?
            .ok_or_else(|| {
                SdkError::InternalError("account envelope requires atomic updates storage".into())
            })?;
        let events = batch.events.ok_or_else(|| {
            SdkError::InternalError("storage committed an account PUSH without applying it".into())
        })?;
        let first_commit = Instant::now();
        if let Some((session, buffered)) = buffered {
            self.save_live_inbox_buffer(scope, session, buffered, push.cursor.qts, observed_at);
        }
        debug!(
            before_pts = before.pts,
            committed_pts = push.cursor.pts,
            before_seq = before.seq,
            committed_seq = push.cursor.seq,
            before_qts = before.qts,
            committed_qts = push.cursor.qts,
            account_update_count,
            state_entry_count,
            "committed account envelope PUSH"
        );
        for event in events {
            self.emit_update(event);
        }
        drop(account_commit);
        if push.inbox_confirmation_items > 0 {
            self.confirm_committed_inbox_batch(
                scope,
                inbox_session.as_ref(),
                CommittedInboxBatch {
                    max_qts: push.cursor.qts,
                    items: push.inbox_confirmation_items,
                    first_commit,
                },
                InboxBatchSource::Live,
            )
            .await;
        }
        Ok(true)
    }

    /// Commits ordinary live updates before publishing their events and runtime cursor.
    async fn commit_live_updates(
        &self,
        updates: &UkUpdates,
        next: UpdateStateMachine,
        account_commit: Arc<tokio::sync::OwnedMutexGuard<()>>,
    ) -> std::result::Result<(), SdkError> {
        let cursor = self.account_state_for_storage(next.state());
        let update_list = extract_update_list(updates);
        if update_list
            .iter()
            .any(|update| qts_from_confirmable_update(update).is_some())
        {
            self.apply_live_updates_with_qts_confirmation(updates, update_list)
                .await?;
            self.storage.save_updates_state(&cursor).await?;
            *self.state_machine.lock() = next;
            return Ok(());
        }

        let batch = LiveUpdatesBatch {
            updates: updates.clone(),
            cursor,
            events: None,
        };
        let on_commit = self.publish_state_on_commit(account_commit, next.clone());
        let events = if let Some(batch) =
            commit_owned_batch_then(self.storage.as_ref(), batch, on_commit).await?
        {
            batch.events.ok_or_else(|| {
                SdkError::InternalError(
                    "storage committed a live update batch without applying it".into(),
                )
            })?
        } else {
            let events = apply_live_update_data(self.storage.as_ref(), updates).await?;
            self.storage.save_updates_state(&cursor).await?;
            *self.state_machine.lock() = next;
            events
        };
        debug!(
            pts = cursor.pts,
            seq = cursor.seq,
            events = events.len(),
            "committed live updates"
        );
        for event in events {
            self.emit_update(event);
        }
        Ok(())
    }

    /// Holds the account lock until the storage job has published its committed runtime state.
    fn publish_state_on_commit(
        &self,
        account_commit: Arc<tokio::sync::OwnedMutexGuard<()>>,
        next: UpdateStateMachine,
    ) -> impl FnOnce() + Send + 'static {
        let state_machine = self.state_machine.clone();
        move || {
            *state_machine.lock() = next;
            drop(account_commit);
        }
    }

    /// Applies legacy QTS updates in wire order and confirms each eligible item after writing it.
    async fn apply_live_updates_with_qts_confirmation(
        &self,
        updates: &UkUpdates,
        update_list: &[UkUpdate],
    ) -> std::result::Result<(), SdkError> {
        update_applier::apply_updates_peer_data(self.storage.as_ref(), updates).await?;
        for update in update_list {
            #[cfg(target_arch = "wasm32")]
            self.validate_wasm_new_e2ee_update_before_commit(update)?;
            let events = update_applier::apply_typed_update(self.storage.as_ref(), update).await?;
            self.confirm_qts_for_applied_update(update).await?;
            for event in events {
                self.emit_update(event);
            }
        }
        Ok(())
    }

    /// 持久化当前状态
    #[allow(dead_code)]
    async fn persist_state(&self) -> std::result::Result<(), SdkError> {
        let snapshot = self.state_machine.lock().state();
        self.storage
            .save_updates_state(&self.account_state_for_storage(snapshot))
            .await
    }

    /// Converts the runtime account cursor into the local store's application scope.
    fn account_state_for_storage(&self, snapshot: UpdatesStateSnapshot) -> LocalUpdatesState {
        LocalUpdatesState {
            app_id: self.storage.app_id(),
            pts: snapshot.pts,
            qts: snapshot.qts,
            date: snapshot.date,
            seq: snapshot.seq,
        }
    }

    /// 通知所有侦听器
    #[allow(dead_code)]
    fn emit_update(&self, update: SdkUpdate) {
        let listeners = match self.listeners.read() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        for listener in listeners.iter() {
            listener.on_update(update.clone());
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn validate_wasm_new_e2ee_difference_before_commit(
        &self,
        difference: &UpdatesDifference,
    ) -> std::result::Result<(), SdkError> {
        for encrypted in encrypted_messages_from_difference(difference) {
            if let Some((chat_id, ciphertext)) = encrypted_message_payload(encrypted) {
                validate_wasm_new_e2ee_ciphertext_shape(
                    self.e2ee_metrics.as_ref(),
                    chat_id,
                    ciphertext,
                )?;
            }
        }
        for update in collect_confirmable_qts_updates_from_difference(difference) {
            self.validate_wasm_new_e2ee_update_before_commit(update)?;
        }
        Ok(())
    }

    #[cfg(target_arch = "wasm32")]
    fn validate_wasm_new_e2ee_update_before_commit(
        &self,
        update: &UkUpdate,
    ) -> std::result::Result<(), SdkError> {
        let Some(uk_update::Kind::UpdateNewEncryptedMessage(value)) = update.kind.as_ref() else {
            return Ok(());
        };
        let Some(message) = value.message.as_ref() else {
            return Ok(());
        };
        if let Some((chat_id, ciphertext)) = encrypted_message_payload(message) {
            validate_wasm_new_e2ee_ciphertext_shape(
                self.e2ee_metrics.as_ref(),
                chat_id,
                ciphertext,
            )?;
        }
        Ok(())
    }

    async fn confirm_qts_for_applied_update(
        &self,
        update: &UkUpdate,
    ) -> std::result::Result<(), SdkError> {
        let Some(qts) = qts_from_confirmable_update(update) else {
            return Ok(());
        };
        if qts <= 0 {
            return Ok(());
        }

        let payload = MessagesReceivedQueueRequest { max_qts: qts }.encode_to_vec();
        self.rpc
            .call_with_response(ApiMethodId::ApiMessagesReceivedqueue as i32, payload)
            .await?;
        self.e2ee_metrics.record_sync_batch();
        debug!(qts, "confirmed qts after local encrypted update commit");
        Ok(())
    }

    fn capture_pending_updates(&self, updates: &UkUpdates) {
        let received_at = now_seconds();
        let ttl_secs = self.config.pending_update_ttl_secs.min(i64::MAX as u64) as i64;
        let expires_at = received_at.saturating_add(ttl_secs);
        let entries = pending_updates_from_uk_updates(updates, received_at, expires_at);
        if entries.is_empty() {
            return;
        }

        let mut queue = self.pending_queue.lock();
        for entry in entries {
            let _ = queue.enqueue(entry);
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn encrypted_messages_from_difference(
    difference: &UpdatesDifference,
) -> Vec<&im_protocol::protocol::EncryptedMessage> {
    let mut messages = Vec::new();
    match difference.kind.as_ref() {
        Some(updates_difference::Kind::UpdatesDifference(value)) => {
            messages.extend(value.new_encrypted_messages.iter());
        }
        Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
            messages.extend(value.new_encrypted_messages.iter());
        }
        _ => {}
    }
    messages
}

#[cfg(target_arch = "wasm32")]
fn validate_wasm_new_e2ee_ciphertext_shape(
    metrics: &E2eeMetrics,
    chat_id: i64,
    ciphertext: &[u8],
) -> std::result::Result<(), SdkError> {
    if ciphertext.first().copied() != Some(0xE2) {
        return Ok(());
    }
    if ciphertext.len() >= 7 {
        return Ok(());
    }
    metrics.record_rollback();
    metrics.record_decrypt_failure();
    Err(SdkError::Crypto(format!(
        "private e2ee ciphertext too short for chat_id={chat_id}: {} bytes",
        ciphertext.len()
    )))
}

#[cfg(target_arch = "wasm32")]
fn encrypted_message_payload(
    message: &im_protocol::protocol::EncryptedMessage,
) -> Option<(i64, &[u8])> {
    match message.kind.as_ref()? {
        encrypted_message::Kind::EncryptedMessage(inner) => {
            Some((i64::from(inner.chat_id), inner.bytes.as_slice()))
        }
        encrypted_message::Kind::EncryptedMessageService(inner) => {
            Some((i64::from(inner.chat_id), inner.bytes.as_slice()))
        }
    }
}

/// A live packet and the cursor covered by its local writes.
struct LiveUpdatesBatch {
    updates: UkUpdates,
    cursor: LocalUpdatesState,
    events: Option<Vec<SdkUpdate>>,
}

/// The effects and positions covered by one account and device PUSH.
struct EnvelopePushBatch {
    account_updates: Vec<envelope_sync::CanonicalAccountUpdate>,
    state_entries: Vec<StateEntry>,
    scope: EnvelopeSyncScope,
    owner_id: Option<i64>,
    cursor: LocalUpdatesState,
    inbox_ack_baseline: Option<i64>,
    events: Option<Vec<SdkUpdate>>,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl UpdatesWriteBatch for EnvelopePushBatch {
    /// Persists all packet effects and its scoped cursor before publishing any SDK event.
    async fn apply(&mut self, storage: &dyn UpdatesStorage) -> Result<(), SdkError> {
        let mut events = Vec::new();
        for update in &self.account_updates {
            match update {
                envelope_sync::CanonicalAccountUpdate::Message(message) => {
                    if message.rewrites_existing() {
                        events.push(
                            dialog_snapshot::apply_message_revision(
                                storage,
                                &self.scope,
                                self.owner_id,
                                message,
                            )
                            .await?,
                        );
                        continue;
                    }
                    events.extend(
                        update_applier::apply_single_update(storage, &message.local).await?,
                    );
                    if self.owner_id.is_some() {
                        dialog_snapshot::apply_message(
                            storage,
                            &self.scope,
                            &message.local,
                            &message.stored,
                            message.pts,
                        )
                        .await?;
                    }
                }
                envelope_sync::CanonicalAccountUpdate::Read(receipt) => {
                    if let Some(owner_id) = self.owner_id {
                        events.extend(
                            dialog_snapshot::apply_read_receipt(
                                storage,
                                &self.scope,
                                owner_id,
                                receipt,
                            )
                            .await?,
                        );
                    }
                }
            }
        }
        dialog_pin::save_entries_and_project_dialog_events(
            storage,
            &self.scope,
            self.owner_id,
            self.state_entries.iter(),
            &mut events,
        )
        .await?;
        if let Some(baseline) = self.inbox_ack_baseline {
            if storage.get_envelope_acked_qts(&self.scope).await?.is_none() {
                storage
                    .save_envelope_acked_qts(&self.scope, baseline)
                    .await?;
            }
        }
        storage
            .save_envelope_sync_state(&self.scope, &self.cursor)
            .await?;
        self.events = Some(events);
        Ok(())
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl UpdatesWriteBatch for LiveUpdatesBatch {
    /// Applies the packet and saves the covered cursor in the same transaction.
    async fn apply(&mut self, storage: &dyn UpdatesStorage) -> Result<(), SdkError> {
        let events = apply_live_update_data(storage, &self.updates).await?;
        storage.save_updates_state(&self.cursor).await?;
        self.events = Some(events);
        Ok(())
    }
}

/// Applies local effects in packet order, collecting events for publication after commit.
async fn apply_live_update_data(
    storage: &dyn UpdatesStorage,
    updates: &UkUpdates,
) -> Result<Vec<SdkUpdate>, SdkError> {
    let short_message = match updates.kind.as_ref() {
        Some(uk_updates::Kind::UpdateShortMessage(value)) => {
            local_message_from_short_message(value)
        }
        Some(uk_updates::Kind::UpdateShortChatMessage(value)) => {
            local_message_from_short_chat_message(value)
        }
        // The send RPC handles this acknowledgment because the push has no peer or random ID.
        Some(uk_updates::Kind::UpdateShortSentMessage(_)) => return Ok(Vec::new()),
        _ => {
            update_applier::apply_updates_peer_data(storage, updates).await?;
            let mut events = Vec::new();
            for update in extract_update_list(updates) {
                events.extend(update_applier::apply_typed_update(storage, update).await?);
            }
            return Ok(events);
        }
    };
    match short_message {
        Some(message) => update_applier::apply_single_update(storage, &message).await,
        None => Ok(Vec::new()),
    }
}

fn local_message_from_short_message(update: &UpdateShortMessageCtor) -> Option<LocalMessage> {
    if update.id <= 0 || update.user_id <= 0 {
        return None;
    }

    Some(LocalMessage {
        app_id: 0,
        message_id: i64::from(update.id),
        peer_type: 1,
        peer_id: update.user_id,
        from_id_type: 1,
        from_id: update.user_id,
        date: i64::from(update.date),
        message_text: (!update.message.is_empty()).then_some(update.message.clone()),
        media_type: 0,
        media_data: None,
        reply_to_msg_id: None,
        reply_to_peer_id: None,
        reply_to_type: None,
        fwd_from_data: update.fwd_from.as_ref().map(Message::encode_to_vec),
        entities_data: encode_entities_to_bytes(update.entities.as_slice()),
        reply_markup_data: None,
        is_outgoing: update.out.unwrap_or(false),
        is_mentioned: update.mentioned.unwrap_or(false),
        is_media_unread: update.media_unread.unwrap_or(false),
        is_silent: update.silent.unwrap_or(false),
        is_post: false,
        is_pinned: false,
        is_e2e: false,
        is_pending: false,
        is_service: false,
        edit_date: None,
        views: None,
        forwards: None,
        grouped_id: None,
        post_author: None,
        via_bot_id: update.via_bot_id,
        ttl_period: update.ttl_period,
        reactions_data: None,
        replies_data: None,
        action_type: None,
        action_data: None,
        local_request_id: None,
        pending_request_status: None,
        raw_data: Some(update.encode_to_vec()),
        created_at: now_seconds(),
    })
}

fn local_message_from_short_chat_message(
    update: &UpdateShortChatMessageCtor,
) -> Option<LocalMessage> {
    if update.id <= 0 || update.chat_id <= 0 {
        return None;
    }

    Some(LocalMessage {
        app_id: 0,
        message_id: i64::from(update.id),
        peer_type: 2,
        peer_id: update.chat_id,
        from_id_type: 1,
        from_id: update.from_id,
        date: i64::from(update.date),
        message_text: (!update.message.is_empty()).then_some(update.message.clone()),
        media_type: 0,
        media_data: None,
        reply_to_msg_id: None,
        reply_to_peer_id: None,
        reply_to_type: None,
        fwd_from_data: update.fwd_from.as_ref().map(Message::encode_to_vec),
        entities_data: encode_entities_to_bytes(update.entities.as_slice()),
        reply_markup_data: None,
        is_outgoing: update.out.unwrap_or(false),
        is_mentioned: update.mentioned.unwrap_or(false),
        is_media_unread: update.media_unread.unwrap_or(false),
        is_silent: update.silent.unwrap_or(false),
        is_post: false,
        is_pinned: false,
        is_e2e: false,
        is_pending: false,
        is_service: false,
        edit_date: None,
        views: None,
        forwards: None,
        grouped_id: None,
        post_author: None,
        via_bot_id: update.via_bot_id,
        ttl_period: update.ttl_period,
        reactions_data: None,
        replies_data: None,
        action_type: None,
        action_data: None,
        local_request_id: None,
        pending_request_status: None,
        raw_data: Some(update.encode_to_vec()),
        created_at: now_seconds(),
    })
}

fn encode_entities_to_bytes<T: Message>(entities: &[T]) -> Option<Vec<u8>> {
    if entities.is_empty() {
        return None;
    }
    let mut output = Vec::new();
    for entity in entities {
        output.extend(entity.encode_to_vec());
    }
    Some(output)
}

fn now_seconds() -> i64 {
    (crate::utils::current_timestamp_ms() / 1000) as i64
}

fn pending_updates_from_uk_updates(
    updates: &UkUpdates,
    received_at: i64,
    expires_at: i64,
) -> Vec<PendingUpdate> {
    let mut entries = Vec::new();
    match updates.kind.as_ref() {
        Some(uk_updates::Kind::UpdateShortMessage(value)) => {
            entries.push(PendingUpdate {
                update_type: PendingUpdateType::Pts,
                sequence_value: i64::from(value.pts),
                pts_count: value.pts_count,
                channel_id: None,
                raw_data: updates.encode_to_vec(),
                received_at,
                expires_at,
            });
        }
        Some(uk_updates::Kind::UpdateShortChatMessage(value)) => {
            entries.push(PendingUpdate {
                update_type: PendingUpdateType::Pts,
                sequence_value: i64::from(value.pts),
                pts_count: value.pts_count,
                channel_id: None,
                raw_data: updates.encode_to_vec(),
                received_at,
                expires_at,
            });
        }
        Some(uk_updates::Kind::UpdateShortSentMessage(value)) => {
            entries.push(PendingUpdate {
                update_type: PendingUpdateType::Pts,
                sequence_value: i64::from(value.pts),
                pts_count: value.pts_count,
                channel_id: None,
                raw_data: updates.encode_to_vec(),
                received_at,
                expires_at,
            });
        }
        Some(uk_updates::Kind::UpdateShort(value)) => {
            if let Some(update) = value.update.as_ref() {
                if let Some(entry) = pending_update_from_uk_update(
                    update,
                    i64::from(value.date),
                    received_at,
                    expires_at,
                ) {
                    entries.push(entry);
                }
            }
        }
        Some(uk_updates::Kind::Updates(value)) => {
            for update in &value.updates {
                if let Some(entry) = pending_update_from_uk_update(
                    update,
                    i64::from(value.seq),
                    received_at,
                    expires_at,
                ) {
                    entries.push(entry);
                }
            }
            if entries.is_empty() {
                entries.push(PendingUpdate {
                    update_type: PendingUpdateType::Seq,
                    sequence_value: i64::from(value.seq),
                    pts_count: 0,
                    channel_id: None,
                    raw_data: updates.encode_to_vec(),
                    received_at,
                    expires_at,
                });
            }
        }
        Some(uk_updates::Kind::UpdatesCombined(value)) => {
            for update in &value.updates {
                if let Some(entry) = pending_update_from_uk_update(
                    update,
                    i64::from(value.seq),
                    received_at,
                    expires_at,
                ) {
                    entries.push(entry);
                }
            }
            if entries.is_empty() {
                entries.push(PendingUpdate {
                    update_type: PendingUpdateType::Seq,
                    sequence_value: i64::from(value.seq),
                    pts_count: 0,
                    channel_id: None,
                    raw_data: updates.encode_to_vec(),
                    received_at,
                    expires_at,
                });
            }
        }
        Some(uk_updates::Kind::UpdatesTooLong(_)) | None => {}
    }
    entries
}

fn qts_from_confirmable_update(update: &UkUpdate) -> Option<i32> {
    match update.kind.as_ref()? {
        uk_update::Kind::UpdateNewEncryptedMessage(value) => Some(value.qts),
        uk_update::Kind::UpdateBotNewBusinessMessage(value) => Some(value.qts),
        _ => None,
    }
}

fn pending_update_from_uk_update(
    update: &UkUpdate,
    fallback_sequence: i64,
    received_at: i64,
    expires_at: i64,
) -> Option<PendingUpdate> {
    let (update_type, sequence_value, pts_count, channel_id) = match update.kind.as_ref() {
        Some(uk_update::Kind::UpdateNewMessage(value)) => (
            PendingUpdateType::Pts,
            i64::from(value.pts),
            value.pts_count,
            None,
        ),
        Some(uk_update::Kind::UpdateReadHistoryInbox(value)) => {
            (PendingUpdateType::Pts, value.pts, value.pts_count, None)
        }
        Some(uk_update::Kind::UpdateReadHistoryOutbox(value)) => {
            (PendingUpdateType::Pts, value.pts, value.pts_count, None)
        }
        Some(uk_update::Kind::UpdateReadMessagesContents(value)) => (
            PendingUpdateType::Pts,
            i64::from(value.pts),
            value.pts_count,
            None,
        ),
        Some(uk_update::Kind::UpdateDialogState(value)) => {
            (PendingUpdateType::Pts, i64::from(value.pts), 1, None)
        }
        Some(uk_update::Kind::UpdateReadChannelInbox(value)) => (
            PendingUpdateType::ChannelPts,
            i64::from(value.pts),
            0,
            Some(value.channel_id),
        ),
        Some(uk_update::Kind::UpdateChannelTooLong(value)) => (
            PendingUpdateType::ChannelPts,
            i64::from(value.pts.unwrap_or_default()),
            0,
            Some(value.channel_id),
        ),
        Some(uk_update::Kind::UpdateNewEncryptedMessage(value)) => {
            (PendingUpdateType::Qts, i64::from(value.qts), 1, None)
        }
        Some(uk_update::Kind::UpdateEncryptedMessagesRead(value)) => {
            (PendingUpdateType::Qts, i64::from(value.date), 1, None)
        }
        Some(uk_update::Kind::UpdatePtsChanged(_)) => {
            (PendingUpdateType::Seq, fallback_sequence, 0, None)
        }
        _ => return None,
    };

    Some(PendingUpdate {
        update_type,
        sequence_value,
        pts_count,
        channel_id,
        raw_data: update.encode_to_vec(),
        received_at,
        expires_at,
    })
}

/// Removes message updates covered by the account PTS while retaining any newer packet sequence.
fn discard_covered_message_updates(
    updates: &UkUpdates,
    committed: UpdatesStateSnapshot,
) -> Option<Cow<'_, UkUpdates>> {
    // Distinct server positions can share the saturated legacy wire value.
    let covered = |update: &UkUpdate| {
        matches!(
            update.kind.as_ref(),
            Some(uk_update::Kind::UpdateNewMessage(message))
                if (1..i32::MAX).contains(&message.pts) && i64::from(message.pts) <= committed.pts
        )
    };
    let updates_list = extract_update_list(updates);
    if !updates_list.iter().any(covered) {
        return Some(Cow::Borrowed(updates));
    }
    let seq = match updates.kind.as_ref() {
        Some(uk_updates::Kind::Updates(value)) => value.seq,
        Some(uk_updates::Kind::UpdatesCombined(value)) => value.seq,
        _ => 0,
    };
    if i64::from(seq) <= committed.seq && updates_list.iter().all(covered) {
        return None;
    }
    let mut remaining = updates.clone();
    let list = match &mut remaining.kind {
        Some(uk_updates::Kind::Updates(value)) => &mut value.updates,
        Some(uk_updates::Kind::UpdatesCombined(value)) => &mut value.updates,
        _ => unreachable!("only a container can mix covered and fresh updates"),
    };
    list.retain(|update| !covered(update));
    Some(Cow::Owned(remaining))
}

fn collect_channel_ids_from_uk_updates(updates: &UkUpdates) -> Vec<i64> {
    let mut channel_ids = HashSet::new();
    for update in extract_update_list(updates) {
        collect_channel_ids_from_update(update, &mut channel_ids);
    }
    let mut ids: Vec<i64> = channel_ids.into_iter().collect();
    ids.sort_unstable();
    ids
}

fn collect_message_id_ack_random_ids_from_updates(updates: &UkUpdates) -> Vec<i64> {
    let mut random_ids = Vec::new();
    for update in extract_update_list(updates) {
        if let Some(uk_update::Kind::UpdateMessageId(value)) = update.kind.as_ref() {
            if value.random_id > 0 {
                random_ids.push(value.random_id);
            }
        }
    }
    random_ids.sort_unstable();
    random_ids.dedup();
    random_ids
}

fn collect_channel_ids_from_difference(difference: &UpdatesDifference) -> Vec<i64> {
    let mut channel_ids = HashSet::new();
    match difference.kind.as_ref() {
        Some(updates_difference::Kind::UpdatesDifference(diff)) => {
            for update in &diff.other_updates {
                collect_channel_ids_from_update(update, &mut channel_ids);
            }
        }
        Some(updates_difference::Kind::UpdatesDifferenceSlice(diff)) => {
            for update in &diff.other_updates {
                collect_channel_ids_from_update(update, &mut channel_ids);
            }
        }
        _ => {}
    }
    let mut ids: Vec<i64> = channel_ids.into_iter().collect();
    ids.sort_unstable();
    ids
}

fn collect_confirmable_qts_updates_from_difference(
    difference: &UpdatesDifference,
) -> Vec<&UkUpdate> {
    let mut updates = Vec::new();
    match difference.kind.as_ref() {
        Some(updates_difference::Kind::UpdatesDifference(diff)) => {
            updates.extend(diff.other_updates.iter().filter(|update| {
                qts_from_confirmable_update(update)
                    .map(|qts| qts > 0)
                    .unwrap_or(false)
            }));
        }
        Some(updates_difference::Kind::UpdatesDifferenceSlice(diff)) => {
            updates.extend(diff.other_updates.iter().filter(|update| {
                qts_from_confirmable_update(update)
                    .map(|qts| qts > 0)
                    .unwrap_or(false)
            }));
        }
        _ => {}
    }
    updates
}

fn is_difference_too_long(difference: &UpdatesDifference) -> bool {
    matches!(
        difference.kind.as_ref(),
        Some(updates_difference::Kind::UpdatesDifferenceTooLong(_))
    )
}

fn collect_message_id_ack_random_ids_from_difference(difference: &UpdatesDifference) -> Vec<i64> {
    let mut random_ids = Vec::new();
    let mut collect_from_updates = |updates: &[UkUpdate]| {
        for update in updates {
            if let Some(uk_update::Kind::UpdateMessageId(value)) = update.kind.as_ref() {
                if value.random_id > 0 {
                    random_ids.push(value.random_id);
                }
            }
        }
    };

    match difference.kind.as_ref() {
        Some(updates_difference::Kind::UpdatesDifference(diff)) => {
            collect_from_updates(diff.other_updates.as_slice());
        }
        Some(updates_difference::Kind::UpdatesDifferenceSlice(diff)) => {
            collect_from_updates(diff.other_updates.as_slice());
        }
        _ => {}
    }

    random_ids.sort_unstable();
    random_ids.dedup();
    random_ids
}

fn collect_channel_ids_from_update(update: &UkUpdate, target: &mut HashSet<i64>) {
    match update.kind.as_ref() {
        Some(uk_update::Kind::UpdateReadChannelInbox(value)) => {
            if value.channel_id > 0 {
                target.insert(value.channel_id);
            }
        }
        Some(uk_update::Kind::UpdateChannelReadMessagesContents(value)) => {
            if value.channel_id > 0 {
                target.insert(value.channel_id);
            }
        }
        Some(uk_update::Kind::UpdateChannelTooLong(value)) if value.channel_id > 0 => {
            target.insert(value.channel_id);
        }
        _ => {}
    }
}

/// Compares queue positions independently of the legacy date watermark.
fn has_new_account_positions(before: UpdatesStateSnapshot, after: UpdatesStateSnapshot) -> bool {
    after.pts > before.pts || after.qts > before.qts || after.seq > before.seq
}

fn is_persistent_timestamp_invalid(err: &SdkError) -> bool {
    matches!(
        err,
        crate::SdkError { diagnostic: crate::SdkErrorKind::Api { code: 400, message }, .. } if message.contains("PERSISTENT_TIMESTAMP_INVALID")
    )
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) mod tests {
    use super::{discard_covered_message_updates, RpcTimeoutChecker, UpdatesSyncManager};
    use crate::errors::{Result as SdkResult, SdkError};
    use crate::group_channel_session::SessionRpcTransport;
    use crate::im_protocol_adapter::AccountWakeupHandler;
    use crate::messaging_client::ConnectionState;
    use crate::update_state::UpdatesStateSnapshot;
    use crate::updates::native_storage::RusqliteUpdatesStorage;
    use crate::updates::storage::UpdatesStorage;
    use crate::updates::types::{
        LocalDialog, LocalMessage, LocalUpdatesState, PendingUpdateType, SdkUpdate, UpdateListener,
    };
    use crate::updates::UpdatesConfig;
    use crate::wire2_config::EnvelopeSyncScope;
    use async_trait::async_trait;
    use im_protocol::protocol::{
        dialog, encrypted_chat, encrypted_message, peer, uk_message, uk_update, uk_updates,
        updates_channel_difference, updates_difference, updates_state, ApiMethodId, Dialog,
        DialogCtor, EncryptedChat, EncryptedChatEmptyCtor, EncryptedMessage, EncryptedMessageCtor,
        MessageCtor, Peer, PeerChannelCtor, PeerUserCtor, SyncState, UkMessage, UkUpdate,
        UkUpdates, UpdateDialogStateCtor, UpdateEncryptionCtor, UpdateMessageIdCtor,
        UpdateNewEncryptedMessageCtor, UpdateNewMessageCtor, UpdateShortChatMessageCtor,
        UpdateShortMessageCtor, UpdatesChannelDifference, UpdatesChannelDifferenceCtor,
        UpdatesChannelDifferenceTooLongCtor, UpdatesCtor, UpdatesDifference, UpdatesDifferenceCtor,
        UpdatesDifferenceSliceCtor, UpdatesDifferenceTooLongCtor,
        UpdatesGetChannelDifferenceResponse, UpdatesGetDifferenceRequest,
        UpdatesGetDifferenceResponse, UpdatesGetStateResponse, UpdatesState, UpdatesStateCtor,
        UpdatesTooLongCtor,
    };
    use prost::Message;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use tempfile::tempdir;
    use tokio::sync::oneshot;

    enum MockRpcResponse {
        Success(Vec<u8>),
        Error(SdkError),
        Deferred {
            started: oneshot::Sender<()>,
            response: oneshot::Receiver<Vec<u8>>,
        },
    }

    pub(in crate::im::sync::updates) struct MockRpcTransport {
        responses: Mutex<VecDeque<MockRpcResponse>>,
        call_with_response_methods: Mutex<Vec<i32>>,
        call_with_response_payloads: Mutex<Vec<(i32, Vec<u8>)>>,
        envelope_v2: bool,
        basic_group_dialogs: bool,
    }

    impl MockRpcTransport {
        fn with_response(response: Vec<u8>) -> Self {
            Self::with_responses(vec![response])
        }

        pub(in crate::im::sync::updates) fn with_responses(responses: Vec<Vec<u8>>) -> Self {
            let responses = responses
                .into_iter()
                .map(MockRpcResponse::Success)
                .collect::<Vec<_>>();
            Self::with_mock_responses(responses)
        }

        fn with_mock_responses(responses: Vec<MockRpcResponse>) -> Self {
            Self {
                responses: Mutex::new(responses.into()),
                call_with_response_methods: Mutex::new(Vec::new()),
                call_with_response_payloads: Mutex::new(Vec::new()),
                envelope_v2: false,
                basic_group_dialogs: false,
            }
        }

        fn method_call_count(&self, method_id: i32) -> usize {
            self.call_with_response_methods
                .lock()
                .expect("rpc call methods lock")
                .iter()
                .filter(|current| **current == method_id)
                .count()
        }

        fn method_payloads(&self, method_id: i32) -> Vec<Vec<u8>> {
            self.call_with_response_payloads
                .lock()
                .expect("rpc call payloads lock")
                .iter()
                .filter(|(current_method_id, _)| *current_method_id == method_id)
                .map(|(_, payload)| payload.clone())
                .collect()
        }
    }

    #[async_trait(?Send)]
    impl SessionRpcTransport for MockRpcTransport {
        /// Reports the capability selected by the test connection.
        fn has_negotiated_capability(&self, name: &str) -> bool {
            use im_protocol::wire2::control::{BASIC_GROUP_DIALOGS_V1, MESSAGE_ENVELOPE_V2};
            self.envelope_v2
                && (name == MESSAGE_ENVELOPE_V2
                    || (self.basic_group_dialogs && name == BASIC_GROUP_DIALOGS_V1))
        }

        /// Supplies the authenticated device identity used by the mock transport.
        fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
            self.envelope_v2.then(|| EnvelopeSyncScope {
                app_id: 91,
                account_ref: "mock-account".into(),
                device_ref: "mock-device".into(),
            })
        }

        async fn call(&self, _method_id: i32, _payload: Vec<u8>) -> SdkResult<i64> {
            Ok(1)
        }

        async fn call_with_response(&self, method_id: i32, payload: Vec<u8>) -> SdkResult<Vec<u8>> {
            self.call_with_response_methods
                .lock()
                .expect("rpc call methods lock")
                .push(method_id);
            self.call_with_response_payloads
                .lock()
                .expect("rpc call payloads lock")
                .push((method_id, payload));
            let response = self
                .responses
                .lock()
                .expect("rpc responses lock")
                .pop_front()
                .ok_or_else(|| {
                    SdkError::network(format!(
                        "mock call_with_response missing response for method {}",
                        method_id
                    ))
                })?;
            match response {
                MockRpcResponse::Success(response) => Ok(response),
                MockRpcResponse::Error(err) => Err(err),
                MockRpcResponse::Deferred { started, response } => {
                    started.send(()).expect("test must watch the request");
                    Ok(response.await.expect("test must release the response"))
                }
            }
        }
    }

    #[derive(Default)]
    struct RecordingListener {
        updates: Mutex<Vec<SdkUpdate>>,
    }

    impl RecordingListener {
        fn has_new_message(&self, peer_type: i32, peer_id: i64, message_id: i64) -> bool {
            self.updates
                .lock()
                .expect("listener updates lock")
                .iter()
                .any(|update| match update {
                    SdkUpdate::NewMessage { message } => {
                        message.peer_type == peer_type
                            && message.peer_id == peer_id
                            && message.message_id == message_id
                    }
                    _ => false,
                })
        }

        fn has_dialog_updated(&self, peer_type: i32, peer_id: i64, top_message: i64) -> bool {
            self.updates
                .lock()
                .expect("listener updates lock")
                .iter()
                .any(|update| match update {
                    SdkUpdate::DialogUpdated { dialog } => {
                        dialog.peer_type == peer_type
                            && dialog.peer_id == peer_id
                            && dialog.top_message == top_message
                    }
                    _ => false,
                })
        }

        fn has_database_rebuilt(&self) -> bool {
            self.updates
                .lock()
                .expect("listener updates lock")
                .iter()
                .any(|update| matches!(update, SdkUpdate::DatabaseRebuilt))
        }

        fn has_history_invalidated(&self, expected_reason: &str) -> bool {
            self.updates
                .lock()
                .expect("listener updates lock")
                .iter()
                .any(|update| {
                    matches!(
                        update,
                        SdkUpdate::HistoryInvalidated { reason, .. }
                            if reason == expected_reason
                    )
                })
        }

        fn has_encrypted_session_gap(&self, expected_from_qts: i64, expected_to_qts: i64) -> bool {
            self.updates
                .lock()
                .expect("listener updates lock")
                .iter()
                .any(|update| {
                    matches!(
                        update,
                        SdkUpdate::EncryptedSessionGap {
                            from_qts,
                            to_qts,
                            reason,
                            ..
                        } if *from_qts == expected_from_qts
                            && *to_qts == expected_to_qts
                            && reason == "get_difference_qts_gap"
                    )
                })
        }

        fn has_sync_completed_with_iterations(&self, expected_updates_applied: u32) -> bool {
            self.updates
                .lock()
                .expect("listener updates lock")
                .iter()
                .any(|update| {
                    matches!(
                    update,
                    SdkUpdate::SyncCompleted { updates_applied }
                        if *updates_applied == expected_updates_applied
                    )
                })
        }

        fn has_connection_state(&self, expected: ConnectionState) -> bool {
            self.updates
                .lock()
                .expect("listener updates lock")
                .iter()
                .any(|update| {
                    matches!(
                        update,
                        SdkUpdate::ConnectionStateChanged { state } if state == &expected
                    )
                })
        }
    }

    impl UpdateListener for RecordingListener {
        fn on_update(&self, update: SdkUpdate) {
            self.updates
                .lock()
                .expect("listener updates lock")
                .push(update);
        }
    }

    fn encode_channel_difference_response(channel_id: i64, message_id: i32) -> Vec<u8> {
        UpdatesGetChannelDifferenceResponse {
            result: Some(UpdatesChannelDifference {
                kind: Some(updates_channel_difference::Kind::UpdatesChannelDifference(
                    UpdatesChannelDifferenceCtor {
                        r#final: Some(true),
                        pts: 9,
                        timeout: None,
                        new_messages: vec![im_protocol::protocol::UkMessage {
                            kind: Some(uk_message::Kind::Message(MessageCtor {
                                id: message_id,
                                peer_id: Some(Peer {
                                    kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                                        channel_id,
                                        app_id: None,
                                    })),
                                }),
                                from_id: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: 7,
                                        app_id: None,
                                    })),
                                }),
                                date: 1_700_000_200,
                                message: "channel diff message".to_string(),
                                ..Default::default()
                            })),
                        }],
                        other_updates: vec![],
                        chats: vec![],
                        users: vec![],
                    },
                )),
            }),
        }
        .encode_to_vec()
    }

    fn encode_difference_too_long_response(pts: i32) -> Vec<u8> {
        UpdatesGetDifferenceResponse {
            result: Some(UpdatesDifference {
                kind: Some(updates_difference::Kind::UpdatesDifferenceTooLong(
                    UpdatesDifferenceTooLongCtor {
                        pts,
                        ..Default::default()
                    },
                )),
            }),
            ..Default::default()
        }
        .encode_to_vec()
    }

    fn encode_channel_difference_too_long_response(
        channel_id: i64,
        pts: i32,
        message_id: i32,
    ) -> Vec<u8> {
        UpdatesGetChannelDifferenceResponse {
            result: Some(UpdatesChannelDifference {
                kind: Some(
                    updates_channel_difference::Kind::UpdatesChannelDifferenceTooLong(
                        UpdatesChannelDifferenceTooLongCtor {
                            r#final: Some(true),
                            timeout: None,
                            dialog: Some(Dialog {
                                kind: Some(dialog::Kind::Dialog(DialogCtor {
                                    peer: Some(Peer {
                                        kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                                            channel_id,
                                            app_id: None,
                                        })),
                                    }),
                                    pts: Some(pts),
                                    ..Default::default()
                                })),
                            }),
                            messages: vec![UkMessage {
                                kind: Some(uk_message::Kind::Message(MessageCtor {
                                    id: message_id,
                                    peer_id: Some(Peer {
                                        kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                                            channel_id,
                                            app_id: None,
                                        })),
                                    }),
                                    from_id: Some(Peer {
                                        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                            user_id: 7,
                                            app_id: None,
                                        })),
                                    }),
                                    date: 1_700_000_300,
                                    message: "channel too long recovered".to_string(),
                                    ..Default::default()
                                })),
                            }],
                            chats: vec![],
                            users: vec![],
                        },
                    ),
                ),
            }),
        }
        .encode_to_vec()
    }

    fn user_peer(user_id: i64) -> Peer {
        Peer {
            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                user_id,
                app_id: None,
            })),
        }
    }

    fn difference_state(pts: i32, qts: i32, date: i32, seq: i32) -> UpdatesState {
        UpdatesState {
            kind: Some(updates_state::Kind::UpdatesState(UpdatesStateCtor {
                pts,
                qts,
                date,
                seq,
                unread_count: 0,
                ..Default::default()
            })),
        }
    }

    fn encode_get_state_response(pts: i32, qts: i32, date: i32, seq: i32) -> Vec<u8> {
        UpdatesGetStateResponse {
            result: Some(difference_state(pts, qts, date, seq)),
            ..Default::default()
        }
        .encode_to_vec()
    }

    pub(in crate::im::sync::updates) fn short_message_update(
        user_id: i64,
        message_id: i32,
        text: &str,
        pts: i32,
        pts_count: i32,
        date: i32,
    ) -> UkUpdates {
        UkUpdates {
            kind: Some(uk_updates::Kind::UpdateShortMessage(
                UpdateShortMessageCtor {
                    out: Some(false),
                    mentioned: Some(false),
                    media_unread: Some(false),
                    silent: Some(false),
                    id: message_id,
                    user_id,
                    message: text.to_string(),
                    pts,
                    pts_count,
                    date,
                    fwd_from: None,
                    via_bot_id: None,
                    reply_to: None,
                    entities: vec![],
                    ttl_period: None,
                },
            )),
        }
    }

    fn short_chat_message_update(
        chat_id: i64,
        from_id: i64,
        message_id: i32,
        text: &str,
        pts: i32,
        pts_count: i32,
        date: i32,
    ) -> UkUpdates {
        UkUpdates {
            kind: Some(uk_updates::Kind::UpdateShortChatMessage(
                UpdateShortChatMessageCtor {
                    out: Some(false),
                    mentioned: Some(false),
                    media_unread: Some(false),
                    silent: Some(false),
                    id: message_id,
                    from_id,
                    chat_id,
                    message: text.to_string(),
                    pts,
                    pts_count,
                    date,
                    fwd_from: None,
                    via_bot_id: None,
                    reply_to: None,
                    entities: vec![],
                    ttl_period: None,
                },
            )),
        }
    }

    pub(in crate::im::sync::updates) fn encode_difference_response_with_message(
        peer_user_id: i64,
        message_id: i32,
        text: &str,
        pts: i32,
        qts: i32,
        date: i32,
        seq: i32,
    ) -> Vec<u8> {
        UpdatesGetDifferenceResponse {
            result: Some(UpdatesDifference {
                kind: Some(updates_difference::Kind::UpdatesDifference(
                    UpdatesDifferenceCtor {
                        new_messages: vec![UkMessage {
                            kind: Some(uk_message::Kind::Message(MessageCtor {
                                id: message_id,
                                peer_id: Some(user_peer(peer_user_id)),
                                from_id: Some(user_peer(peer_user_id)),
                                date,
                                message: text.to_string(),
                                ..Default::default()
                            })),
                        }],
                        new_encrypted_messages: vec![],
                        other_updates: vec![],
                        chats: vec![],
                        users: vec![],
                        state: Some(difference_state(pts, qts, date, seq)),
                        ..Default::default()
                    },
                )),
            }),
            ..Default::default()
        }
        .encode_to_vec()
    }

    fn encode_difference_response_with_message_id_ack(
        random_id: i64,
        pts: i32,
        qts: i32,
        date: i32,
        seq: i32,
    ) -> Vec<u8> {
        UpdatesGetDifferenceResponse {
            result: Some(UpdatesDifference {
                kind: Some(updates_difference::Kind::UpdatesDifference(
                    UpdatesDifferenceCtor {
                        new_messages: vec![],
                        new_encrypted_messages: vec![],
                        other_updates: vec![UkUpdate {
                            kind: Some(uk_update::Kind::UpdateMessageId(UpdateMessageIdCtor {
                                id: 100,
                                random_id,
                            })),
                        }],
                        chats: vec![],
                        users: vec![],
                        state: Some(difference_state(pts, qts, date, seq)),
                        ..Default::default()
                    },
                )),
            }),
            ..Default::default()
        }
        .encode_to_vec()
    }

    fn encode_difference_response_with_update_encryption(
        chat_id: i32,
        pts: i32,
        qts: i32,
        date: i32,
        seq: i32,
    ) -> Vec<u8> {
        UpdatesGetDifferenceResponse {
            result: Some(UpdatesDifference {
                kind: Some(updates_difference::Kind::UpdatesDifference(
                    UpdatesDifferenceCtor {
                        new_messages: vec![],
                        new_encrypted_messages: vec![],
                        other_updates: vec![UkUpdate {
                            kind: Some(uk_update::Kind::UpdateEncryption(UpdateEncryptionCtor {
                                chat: Some(EncryptedChat {
                                    kind: Some(encrypted_chat::Kind::EncryptedChatEmpty(
                                        EncryptedChatEmptyCtor { id: chat_id },
                                    )),
                                }),
                                date,
                            })),
                        }],
                        chats: vec![],
                        users: vec![],
                        state: Some(difference_state(pts, qts, date, seq)),
                        ..Default::default()
                    },
                )),
            }),
            ..Default::default()
        }
        .encode_to_vec()
    }

    fn encode_difference_response_with_bulk_messages(
        peer_user_id: i64,
        count: i32,
        pts: i32,
        qts: i32,
        date: i32,
        seq: i32,
    ) -> Vec<u8> {
        let mut messages = Vec::with_capacity(count.max(0) as usize);
        for index in 0..count.max(0) {
            let message_id = index + 1;
            messages.push(UkMessage {
                kind: Some(uk_message::Kind::Message(MessageCtor {
                    id: message_id,
                    peer_id: Some(user_peer(peer_user_id)),
                    from_id: Some(user_peer(peer_user_id)),
                    date,
                    message: format!("bulk-diff-message-{message_id}"),
                    ..Default::default()
                })),
            });
        }

        UpdatesGetDifferenceResponse {
            result: Some(UpdatesDifference {
                kind: Some(updates_difference::Kind::UpdatesDifference(
                    UpdatesDifferenceCtor {
                        new_messages: messages,
                        new_encrypted_messages: vec![],
                        other_updates: vec![],
                        chats: vec![],
                        users: vec![],
                        state: Some(difference_state(pts, qts, date, seq)),
                        ..Default::default()
                    },
                )),
            }),
            ..Default::default()
        }
        .encode_to_vec()
    }

    fn encode_difference_slice_response(pts: i32, qts: i32, date: i32, seq: i32) -> Vec<u8> {
        UpdatesGetDifferenceResponse {
            result: Some(UpdatesDifference {
                kind: Some(updates_difference::Kind::UpdatesDifferenceSlice(
                    UpdatesDifferenceSliceCtor {
                        new_messages: vec![],
                        new_encrypted_messages: vec![],
                        other_updates: vec![],
                        chats: vec![],
                        users: vec![],
                        intermediate_state: Some(difference_state(pts, qts, date, seq)),
                        ..Default::default()
                    },
                )),
            }),
            ..Default::default()
        }
        .encode_to_vec()
    }

    fn sample_non_e2e_message(peer_type: i32, peer_id: i64, message_id: i64) -> LocalMessage {
        LocalMessage {
            app_id: 0,
            message_id,
            peer_type,
            peer_id,
            from_id_type: 1,
            from_id: peer_id,
            date: 1_700_000_000,
            message_text: Some("seed old message".to_string()),
            media_type: 0,
            media_data: None,
            reply_to_msg_id: None,
            reply_to_peer_id: None,
            reply_to_type: None,
            fwd_from_data: None,
            entities_data: None,
            reply_markup_data: None,
            is_outgoing: false,
            is_mentioned: false,
            is_media_unread: false,
            is_silent: false,
            is_post: false,
            is_pinned: false,
            is_e2e: false,
            is_pending: false,
            is_service: false,
            edit_date: None,
            views: None,
            forwards: None,
            grouped_id: None,
            post_author: None,
            via_bot_id: None,
            ttl_period: None,
            reactions_data: None,
            replies_data: None,
            action_type: None,
            action_data: None,
            local_request_id: None,
            pending_request_status: None,
            raw_data: None,
            created_at: 1_700_000_000,
        }
    }

    fn sample_dialog(
        peer_type: i32,
        peer_id: i64,
        top_message: i64,
        updated_at: i64,
    ) -> LocalDialog {
        LocalDialog {
            app_id: 0,
            peer_type,
            peer_id,
            top_message,
            read_inbox_max: top_message.saturating_sub(3),
            read_outbox_max: 0,
            unread_count: 3,
            unread_mentions: 0,
            unread_reactions: 0,
            pts: 0,
            folder_id: 0,
            ttl_period: None,
            has_draft: false,
            pinned_order: 0,
            is_pinned: false,
            is_unread_mark: false,
            notify_mute_until: None,
            notify_settings: None,
            updated_at,
        }
    }

    #[derive(Default)]
    struct CountingTimeoutChecker {
        ticks: AtomicUsize,
    }

    impl CountingTimeoutChecker {
        fn tick_count(&self) -> usize {
            self.ticks.load(Ordering::Acquire)
        }
    }

    impl RpcTimeoutChecker for CountingTimeoutChecker {
        fn check_and_invoke_timeouts(&self) -> std::result::Result<usize, SdkError> {
            self.ticks.fetch_add(1, Ordering::AcqRel);
            Ok(0)
        }
    }

    #[tokio::test]
    async fn trigger_get_channel_difference_applies_new_messages_to_storage() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;

        let channel_id = 9301;
        let message_id = 501;
        let rpc: Arc<dyn SessionRpcTransport> = Arc::new(MockRpcTransport::with_response(
            encode_channel_difference_response(channel_id, message_id),
        ));
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, UpdatesConfig::default());

        let listener = Arc::new(RecordingListener::default());
        let listener_trait: Arc<dyn UpdateListener> = listener.clone();
        manager.register_listener(listener_trait);

        manager
            .trigger_get_channel_difference(channel_id)
            .await
            .expect("trigger channel difference");

        assert!(storage
            .message_exists(3, channel_id, i64::from(message_id))
            .await
            .expect("channel message should be stored"));
        assert_eq!(
            storage
                .get_channel_pts(channel_id)
                .await
                .expect("channel pts saved"),
            9
        );
        assert!(listener.has_new_message(3, channel_id, i64::from(message_id)));
    }

    #[tokio::test]
    async fn trigger_get_channel_difference_rejects_invalid_channel_id() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;
        let rpc: Arc<dyn SessionRpcTransport> =
            Arc::new(MockRpcTransport::with_response(Vec::new()));
        let manager = UpdatesSyncManager::new(storage, rpc, UpdatesConfig::default());

        let err = manager
            .trigger_get_channel_difference(0)
            .await
            .expect_err("invalid channel_id should fail");
        assert!(matches!(
            err,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::InvalidInput(_),
                ..
            }
        ));
    }

    #[tokio::test]
    async fn trigger_get_channel_difference_too_long_cleans_channel_history_and_restores_pts() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;

        storage
            .upsert_message(&sample_non_e2e_message(3, 9810, 101))
            .await
            .expect("seed channel message");
        storage
            .save_channel_pts(9810, 12)
            .await
            .expect("seed channel pts");

        let rpc: Arc<dyn SessionRpcTransport> = Arc::new(MockRpcTransport::with_response(
            encode_channel_difference_too_long_response(9810, 77, 202),
        ));
        let mut config = UpdatesConfig::default();
        config.max_difference_recursion = 1;
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, config);

        manager
            .trigger_get_channel_difference(9810)
            .await
            .expect("channel too long should recover");

        assert!(!storage
            .message_exists(3, 9810, 101)
            .await
            .expect("old channel message should be cleaned"));
        assert!(storage
            .message_exists(3, 9810, 202)
            .await
            .expect("recovered channel message should be saved"));
        assert_eq!(
            storage
                .get_channel_pts(9810)
                .await
                .expect("channel pts should be restored"),
            77
        );
    }

    #[tokio::test]
    async fn handle_updates_realtime_path_persists_message_and_notifies_listener() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;
        let rpc_impl = Arc::new(MockRpcTransport::with_responses(Vec::new()));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, UpdatesConfig::default());

        let listener = Arc::new(RecordingListener::default());
        let listener_trait: Arc<dyn UpdateListener> = listener.clone();
        manager.register_listener(listener_trait);

        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![UkUpdate {
                    kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                        message: Some(UkMessage {
                            kind: Some(uk_message::Kind::Message(MessageCtor {
                                id: 777,
                                peer_id: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: 9901,
                                        app_id: None,
                                    })),
                                }),
                                from_id: Some(Peer {
                                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                        user_id: 9901,
                                        app_id: None,
                                    })),
                                }),
                                date: 1_700_300_123,
                                message: "realtime update message".to_string(),
                                ..Default::default()
                            })),
                        }),
                        pts: 1,
                        pts_count: 1,
                    })),
                }],
                users: vec![],
                chats: vec![],
                date: 1_700_300_123,
                seq: 1,
            })),
        };

        manager
            .handle_updates(&updates)
            .await
            .expect("handle updates should succeed");

        assert!(storage
            .message_exists(1, 9901, 777)
            .await
            .expect("new message should be persisted"));
        assert!(listener.has_new_message(1, 9901, 777));

        let state = storage
            .get_updates_state()
            .await
            .expect("updates state should persist");
        assert_eq!(state.seq, 1);
        assert_eq!(state.date, 1_700_300_123);

        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiUpdatesGetdifference as i32),
            0,
            "applied realtime updates should not trigger getDifference"
        );
    }

    /// A cursor write error must roll back the whole push before a replay can apply it once.
    #[tokio::test]
    async fn should_rollback_a_live_packet_when_its_cursor_cannot_be_saved() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("updates.db");
        let storage = Arc::new(RusqliteUpdatesStorage::open(path.to_str().unwrap()).unwrap());
        storage
            .save_updates_state(&LocalUpdatesState {
                pts: 1,
                seq: 6,
                date: 122,
                ..Default::default()
            })
            .await
            .unwrap();
        storage.create_first_holes(1, 8801, 603).await.unwrap();
        let rpc = Arc::new(MockRpcTransport::with_responses(Vec::new()));
        let manager = UpdatesSyncManager::new(
            storage.clone(),
            rpc.clone(),
            UpdatesConfig {
                reconnect_get_difference: false,
                ..Default::default()
            },
        );
        manager.initialize().await.unwrap();
        let listener = Arc::new(RecordingListener::default());
        manager.register_listener(listener.clone());
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: [(601, 2), (602, 3)]
                    .into_iter()
                    .map(|(id, pts)| UkUpdate {
                        kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                            message: Some(UkMessage {
                                kind: Some(uk_message::Kind::Message(MessageCtor {
                                    id,
                                    peer_id: Some(user_peer(8801)),
                                    from_id: Some(user_peer(8801)),
                                    date: 123,
                                    message: "welcome".into(),
                                    ..Default::default()
                                })),
                            }),
                            pts,
                            pts_count: 1,
                        })),
                    })
                    .collect(),
                date: 123,
                ..Default::default()
            })),
        };
        let control = rusqlite::Connection::open(&path).unwrap();
        control
            .execute_batch(
                "CREATE TRIGGER reject_live_cursor BEFORE UPDATE ON updates_state
            WHEN NEW.pts = 3 BEGIN SELECT RAISE(ABORT, 'injected live cursor failure'); END;",
            )
            .unwrap();

        let error = manager.handle_updates(&updates).await.unwrap_err();
        assert!(
            error.to_string().contains("injected live cursor failure"),
            "{error}"
        );
        assert!(!storage.message_exists(1, 8801, 601).await.unwrap());
        assert!(!storage.message_exists(1, 8801, 602).await.unwrap());
        assert!(storage.get_dialog(1, 8801).await.unwrap().is_none());
        assert_eq!(storage.get_holes(1, 8801).await.unwrap()[0].hole_end, 602);
        assert_eq!(storage.get_updates_state().await.unwrap().pts, 1);
        assert_eq!(manager.state_snapshot().pts, 1);
        assert!(listener.updates.lock().unwrap().is_empty());

        control
            .execute_batch("DROP TRIGGER reject_live_cursor")
            .unwrap();
        manager.handle_updates(&updates).await.unwrap();
        manager.handle_updates(&updates).await.unwrap();
        assert!(storage.message_exists(1, 8801, 601).await.unwrap());
        assert!(storage.message_exists(1, 8801, 602).await.unwrap());
        assert_eq!(storage.get_holes(1, 8801).await.unwrap()[0].hole_end, 600);
        let dialog = storage.get_dialog(1, 8801).await.unwrap().unwrap();
        assert_eq!((dialog.top_message, dialog.unread_count), (602, 2));
        let state = storage.get_updates_state().await.unwrap();
        assert_eq!((state.pts, state.seq, state.date), (3, 6, 123));
        assert_eq!(manager.state_snapshot().pts, 3);
        let announcements = listener
            .updates
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                SdkUpdate::NewMessage { message } => Some(message.message_id),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(announcements, [601, 602]);
        assert_eq!(
            rpc.method_call_count(ApiMethodId::ApiUpdatesGetdifference as i32),
            0
        );
    }

    /// A delayed server page must not replace a more recent cursor committed by live packets.
    #[tokio::test]
    async fn should_retry_a_late_difference_from_the_position_committed_by_pushes() {
        assert_pushes_survive_an_obsolete_difference(encode_difference_response_with_message(
            8801, 601, "welcome", 2, 0, 123, 6,
        ))
        .await;
    }

    /// Rechecks a delayed TooLong at the current cursor before rebuilding local history.
    #[tokio::test]
    async fn should_retry_a_late_too_long_when_live_pushes_have_advanced() {
        assert_pushes_survive_an_obsolete_difference(encode_difference_too_long_response(3)).await;
    }

    /// An overflow seen during an outstanding difference needs its own catch-up after that page.
    #[tokio::test]
    async fn should_run_wakeup_catch_up_after_an_in_flight_difference_commits() {
        let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
        let baseline = LocalUpdatesState {
            app_id: 91,
            pts: i64::from(i32::MAX) + 1,
            qts: (1_i64 << 53) + 1,
            seq: 6,
            date: 122,
        };
        let page = |id, step| {
            let legacy = encode_difference_response_with_message(
                8801,
                id,
                "recovered",
                i32::MAX,
                i32::MAX,
                122 + step as i32,
                6,
            );
            let mut response = UpdatesGetDifferenceResponse::decode(legacy.as_slice()).unwrap();
            response.sync_state = Some(SyncState {
                pts: baseline.pts + step,
                qts: baseline.qts,
                seq: baseline.seq,
                date: baseline.date + step,
            });
            response.encode_to_vec()
        };
        let (started, in_flight) = oneshot::channel();
        let (reply, response) = oneshot::channel();
        let mut rpc = MockRpcTransport::with_mock_responses(vec![
            MockRpcResponse::Deferred { started, response },
            MockRpcResponse::Success(page(602, 2)),
        ]);
        rpc.envelope_v2 = true;
        let scope = rpc.envelope_sync_scope().unwrap();
        let rpc = Arc::new(rpc);
        storage
            .save_envelope_sync_state(&scope, &baseline)
            .await
            .unwrap();
        let manager = UpdatesSyncManager::new(
            storage.clone(),
            rpc.clone(),
            UpdatesConfig {
                reconnect_get_difference: false,
                ..Default::default()
            },
        );
        manager.initialize().await.unwrap();

        let wakeup = async {
            in_flight.await.unwrap();
            let catch_up = manager.catch_up();
            tokio::pin!(catch_up);
            let pending = futures::poll!(catch_up.as_mut()).is_pending();
            reply.send(page(601, 1)).unwrap();
            if pending {
                catch_up.await;
            }
        };
        let (manual, ()) = tokio::join!(manager.trigger_get_difference(), wakeup);
        manual.unwrap();

        let positions = rpc
            .method_payloads(ApiMethodId::ApiUpdatesGetdifference as i32)
            .iter()
            .map(|payload| {
                UpdatesGetDifferenceRequest::decode(payload.as_slice())
                    .unwrap()
                    .from_state
                    .unwrap()
                    .pts
            })
            .collect::<Vec<_>>();
        assert_eq!(positions, [baseline.pts, baseline.pts + 1]);
        assert!(storage.message_exists(1, 8801, 602).await.unwrap());
        assert_eq!(
            storage
                .get_envelope_sync_state(&scope)
                .await
                .unwrap()
                .unwrap()
                .pts,
            baseline.pts + 2
        );
    }

    /// Drives the same independent push commits while a test RPC delays its first response.
    async fn assert_pushes_survive_an_obsolete_difference(first_response: Vec<u8>) {
        let dir = tempdir().unwrap();
        let path = dir.path().join("updates.db");
        let storage = Arc::new(RusqliteUpdatesStorage::open(path.to_str().unwrap()).unwrap());
        storage
            .save_updates_state(&LocalUpdatesState {
                pts: 1,
                seq: 6,
                date: 122,
                ..Default::default()
            })
            .await
            .unwrap();
        let (started, requested) = oneshot::channel();
        let (reply, response) = oneshot::channel();
        let rpc = Arc::new(MockRpcTransport::with_mock_responses(vec![
            MockRpcResponse::Deferred { started, response },
            MockRpcResponse::Success(encode_difference_response_with_message(
                8801, 602, "next", 3, 0, 125, 6,
            )),
        ]));
        let manager = UpdatesSyncManager::new(
            storage.clone(),
            rpc.clone(),
            UpdatesConfig {
                reconnect_get_difference: false,
                ..Default::default()
            },
        );
        manager.initialize().await.unwrap();
        let listener = Arc::new(RecordingListener::default());
        manager.register_listener(listener.clone());

        let pushes = async {
            requested.await.unwrap();
            manager
                .handle_updates(&short_message_update(8801, 601, "welcome", 2, 1, 123))
                .await
                .unwrap();
            manager
                .handle_updates(&short_message_update(8801, 602, "next", 3, 1, 124))
                .await
                .unwrap();
            assert_eq!(storage.get_updates_state().await.unwrap().pts, 3);
            reply.send(first_response).unwrap();
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(manager.trigger_get_difference_with_summary(), pushes)
        })
        .await
        .expect("pushes must finish while difference waits for an RPC response");

        let summary = result.unwrap();
        assert_eq!(storage.get_updates_state().await.unwrap().pts, 3);
        assert_eq!(manager.state_snapshot().pts, 3);
        assert!(storage.message_exists(1, 8801, 601).await.unwrap());
        assert!(storage.message_exists(1, 8801, 602).await.unwrap());
        assert_eq!(summary.new_messages_applied, 0);
        assert!(!listener.has_database_rebuilt());
        assert!(!listener.has_history_invalidated("updates_too_long_rebuild"));
        let requested_pts = rpc
            .method_payloads(ApiMethodId::ApiUpdatesGetdifference as i32)
            .iter()
            .map(|payload| {
                UpdatesGetDifferenceRequest::decode(payload.as_slice())
                    .unwrap()
                    .pts
            })
            .collect::<Vec<_>>();
        assert_eq!(requested_pts, [1, 3]);
        let announced = listener
            .updates
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                SdkUpdate::NewMessage { message } => Some(message.message_id),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(announced, [601, 602]);
    }

    /// A dropped waiter after SQLite commits must leave the runtime ready for the next push.
    #[tokio::test]
    async fn should_publish_the_durable_live_cursor_before_the_waiter_resumes() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("updates.db");
        let storage = Arc::new(RusqliteUpdatesStorage::open(path.to_str().unwrap()).unwrap());
        let rpc = Arc::new(MockRpcTransport::with_responses(Vec::new()));
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, UpdatesConfig::default());
        let writer = rusqlite::Connection::open(path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (release, wait) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _ = wait.recv_timeout(Duration::from_secs(2));
            writer.execute_batch("ROLLBACK").unwrap();
        });

        let push = short_message_update(8808, 345, "first", 1, 1, 1_700_400_001);
        let mut apply = Box::pin(manager.handle_updates(&push));
        assert!(
            futures::poll!(apply.as_mut()).is_pending(),
            "live push commit waited for SQLite on the async executor"
        );
        release.send(()).unwrap();
        let durable = storage.get_updates_state().await.unwrap();
        holder.join().unwrap();
        assert_eq!(durable.pts, 1);
        drop(apply);
        assert_eq!(manager.state_machine.lock().state().pts, durable.pts);

        let next = short_message_update(8808, 346, "second", 2, 1, 1_700_400_002);
        manager.handle_updates(&next).await.unwrap();
        assert_eq!(storage.get_updates_state().await.unwrap().pts, 2);
        assert!(storage.message_exists(1, 8808, 346).await.unwrap());
    }

    #[tokio::test]
    async fn handle_updates_short_message_persists_message_and_notifies_listener() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;
        let rpc: Arc<dyn SessionRpcTransport> =
            Arc::new(MockRpcTransport::with_responses(Vec::new()));
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, UpdatesConfig::default());

        let listener = Arc::new(RecordingListener::default());
        let listener_trait: Arc<dyn UpdateListener> = listener.clone();
        manager.register_listener(listener_trait);

        manager
            .handle_updates(&short_message_update(
                8808,
                345,
                "short update",
                1,
                1,
                1_700_400_001,
            ))
            .await
            .expect("handle short message");

        assert!(storage
            .message_exists(1, 8808, 345)
            .await
            .expect("short message should persist"));
        assert!(listener.has_new_message(1, 8808, 345));
        assert!(listener.has_dialog_updated(1, 8808, 345));
    }

    #[tokio::test]
    async fn handle_updates_short_chat_message_persists_message_and_notifies_listener() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;
        let rpc: Arc<dyn SessionRpcTransport> =
            Arc::new(MockRpcTransport::with_responses(Vec::new()));
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, UpdatesConfig::default());

        let listener = Arc::new(RecordingListener::default());
        let listener_trait: Arc<dyn UpdateListener> = listener.clone();
        manager.register_listener(listener_trait);

        manager
            .handle_updates(&short_chat_message_update(
                9909,
                1201,
                456,
                "short chat update",
                1,
                1,
                1_700_400_101,
            ))
            .await
            .expect("handle short chat message");

        assert!(storage
            .message_exists(2, 9909, 456)
            .await
            .expect("short chat message should persist"));
        assert!(listener.has_new_message(2, 9909, 456));
        assert!(listener.has_dialog_updated(2, 9909, 456));
    }

    /// Publishes inbox QTS and preserves its ack baseline if the storage waiter is cancelled.
    #[tokio::test]
    async fn should_publish_the_committed_wire2_inbox_position_before_the_waiter_resumes() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("updates.db");
        let storage =
            Arc::new(RusqliteUpdatesStorage::open_with_app_id(path.to_str().unwrap(), 91).unwrap());
        let mut rpc = MockRpcTransport::with_responses(Vec::new());
        rpc.envelope_v2 = true;
        let scope = rpc.envelope_sync_scope().unwrap();
        let manager =
            UpdatesSyncManager::new(storage.clone(), Arc::new(rpc), UpdatesConfig::default());
        storage
            .save_envelope_sync_state(
                &scope,
                &LocalUpdatesState {
                    app_id: 91,
                    pts: 8,
                    seq: 3,
                    date: 123,
                    qts: 2,
                },
            )
            .await
            .unwrap();
        manager.ensure_transport_cursor().await.unwrap();
        let before = manager.state_snapshot();
        let writer = rusqlite::Connection::open(path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (release, wait) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _ = wait.recv_timeout(Duration::from_secs(2));
            writer.execute_batch("ROLLBACK").unwrap();
        });

        let permit = Arc::new(manager.account_commit.clone().lock_owned().await);
        let mut write = Box::pin(manager.store_live_inbox_position(&scope, before, 6, &permit));
        assert!(
            futures::poll!(write.as_mut()).is_pending(),
            "inbox cursor write waited for SQLite on the async executor"
        );
        release.send(()).unwrap();
        let durable = storage
            .get_envelope_sync_state(&scope)
            .await
            .unwrap()
            .unwrap();
        holder.join().unwrap();
        assert_eq!((durable.pts, durable.seq, durable.qts), (8, 3, 6));
        drop(write);
        drop(permit);
        assert_eq!(manager.state_snapshot().qts, 6);
        assert_eq!(
            storage.get_envelope_acked_qts(&scope).await.unwrap(),
            Some(2)
        );
    }

    /// A durable cache reset must leave the next sync ready to establish a new baseline.
    #[tokio::test]
    async fn should_reload_the_wire2_baseline_after_a_committed_reset_is_abandoned() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("updates.db");
        let storage =
            Arc::new(RusqliteUpdatesStorage::open_with_app_id(path.to_str().unwrap(), 91).unwrap());
        let mut rpc = MockRpcTransport::with_response(
            UpdatesGetStateResponse {
                result: Some(UpdatesState {
                    kind: Some(updates_state::Kind::UpdatesState(UpdatesStateCtor {
                        has_im_state: true,
                        ..Default::default()
                    })),
                }),
                sync_state: Some(SyncState {
                    pts: 12,
                    seq: 6,
                    date: 124,
                    qts: 4,
                    ..Default::default()
                }),
                ..Default::default()
            }
            .encode_to_vec(),
        );
        rpc.envelope_v2 = true;
        let scope = rpc.envelope_sync_scope().unwrap();
        let manager =
            UpdatesSyncManager::new(storage.clone(), Arc::new(rpc), UpdatesConfig::default());
        storage
            .save_envelope_sync_state(
                &scope,
                &LocalUpdatesState {
                    app_id: 91,
                    pts: 8,
                    seq: 3,
                    date: 123,
                    qts: 2,
                },
            )
            .await
            .unwrap();
        manager.ensure_transport_cursor().await.unwrap();
        let before = manager.state_snapshot();
        *manager.observed_dialog_positions.lock() = Some(super::ObservedDialogPositions {
            scope: scope.clone(),
            link: Arc::new(futures::lock::Mutex::new(())),
            pts: 8,
            seq: 3,
        });

        let writer = rusqlite::Connection::open(path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (release, wait) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _ = wait.recv_timeout(Duration::from_secs(2));
            writer.execute_batch("ROLLBACK").unwrap();
        });
        let mut reset = Box::pin(manager.restart_envelope_sync(&scope, before));
        assert!(
            futures::poll!(reset.as_mut()).is_pending(),
            "cache reset waited for SQLite on the async executor"
        );
        release.send(()).unwrap();
        let progress = storage
            .get_envelope_dialog_record(&scope, super::dialog_snapshot::PROGRESS_KEY)
            .await
            .unwrap()
            .unwrap();
        holder.join().unwrap();
        assert_eq!(
            progress.phase,
            super::EnvelopeSnapshotPhase::AwaitingBaseline as i32
        );
        drop(reset);
        assert!(manager.loaded_envelope_scope.lock().is_none());
        assert!(manager.observed_dialog_positions.lock().is_none());

        manager.ensure_transport_cursor().await.unwrap();
        let cursor = manager.state_snapshot();
        assert_eq!((cursor.pts, cursor.seq, cursor.qts), (12, 6, 2));
        let progress = storage
            .get_envelope_dialog_record(&scope, super::dialog_snapshot::PROGRESS_KEY)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            progress.phase,
            super::EnvelopeSnapshotPhase::AwaitingSnapshot as i32
        );
        assert_eq!(progress.generation, 1);
    }

    /// The next difference must start at the durable cursor even if the prior waiter dropped.
    #[tokio::test]
    async fn should_publish_the_durable_difference_cursor_before_the_waiter_resumes() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("updates.db");
        let storage = Arc::new(RusqliteUpdatesStorage::open(path.to_str().unwrap()).unwrap());
        let first = encode_difference_response_with_message(8801, 601, "first", 1, 0, 123, 1);
        let second = encode_difference_response_with_message(8801, 602, "second", 2, 0, 124, 2);
        let rpc = Arc::new(MockRpcTransport::with_responses(vec![first, second]));
        let manager =
            UpdatesSyncManager::new(storage.clone(), rpc.clone(), UpdatesConfig::default());
        let writer = rusqlite::Connection::open(path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (release, wait) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _ = wait.recv_timeout(Duration::from_secs(2));
            writer.execute_batch("ROLLBACK").unwrap();
        });

        let mut apply = Box::pin(manager.trigger_get_difference());
        assert!(
            futures::poll!(apply.as_mut()).is_pending(),
            "difference commit waited for SQLite on the async executor"
        );
        release.send(()).unwrap();
        let durable = storage.get_updates_state().await.unwrap();
        holder.join().unwrap();
        assert_eq!(durable.pts, 1);
        drop(apply);
        assert_eq!(manager.state_snapshot().pts, durable.pts);

        manager.trigger_get_difference().await.unwrap();
        assert_eq!(storage.get_updates_state().await.unwrap().pts, 2);
        let requests = rpc.method_payloads(ApiMethodId::ApiUpdatesGetdifference as i32);
        let resumed = UpdatesGetDifferenceRequest::decode(requests[1].as_slice()).unwrap();
        assert_eq!(resumed.pts, 1);
    }

    #[tokio::test]
    async fn trigger_get_difference_applies_messages_and_emits_sync_completed() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;
        let rpc_impl = Arc::new(MockRpcTransport::with_response(
            encode_difference_response_with_message(8801, 601, "difference msg", 31, 7, 123, 9),
        ));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, UpdatesConfig::default());

        let listener = Arc::new(RecordingListener::default());
        let listener_trait: Arc<dyn UpdateListener> = listener.clone();
        manager.register_listener(listener_trait);

        manager
            .trigger_get_difference()
            .await
            .expect("trigger difference should succeed");

        assert!(storage
            .message_exists(1, 8801, 601)
            .await
            .expect("difference message should be persisted"));
        let state = storage
            .get_updates_state()
            .await
            .expect("updates state should persist");
        assert_eq!(state.pts, 31);
        assert_eq!(state.qts, 7);
        assert_eq!(state.date, 123);
        assert_eq!(state.seq, 9);
        assert!(listener.has_new_message(1, 8801, 601));
        assert!(listener.has_sync_completed_with_iterations(1));
        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiUpdatesGetdifference as i32),
            1
        );
    }

    /// Verifies delayed welcome delivery and a mixed live packet against native SQLite.
    #[tokio::test]
    async fn should_discard_a_covered_welcome_push_and_apply_the_fresh_update_in_a_mixed_packet() {
        let dir = tempdir().expect("temporary SDK store");
        let db = dir.path().join("updates.db");
        let storage = Arc::new(RusqliteUpdatesStorage::open(db.to_str().unwrap()).unwrap());
        storage
            .save_updates_state(&LocalUpdatesState {
                pts: 1,
                seq: 6,
                date: 122,
                ..Default::default()
            })
            .await
            .expect("seed the stored welcome baseline");
        let welcome = encode_difference_response_with_message(8801, 601, "welcome", 2, 0, 123, 7);
        let message_from_difference = |bytes: &[u8]| {
            let response = UpdatesGetDifferenceResponse::decode(bytes).unwrap();
            let Some(updates_difference::Kind::UpdatesDifference(page)) =
                response.result.unwrap().kind
            else {
                panic!("expected an account difference page");
            };
            page.new_messages.into_iter().next().unwrap()
        };
        let message_update = |message, pts| UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                message: Some(message),
                pts,
                pts_count: 1,
            })),
        };
        let replay = message_update(message_from_difference(&welcome), 2);
        let fresh = message_update(
            message_from_difference(&encode_difference_response_with_message(
                8801, 602, "fresh", 3, 0, 124, 7,
            )),
            3,
        );
        let packet = |seq, date, updates| UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                seq,
                date,
                updates,
                ..Default::default()
            })),
        };
        let rpc = Arc::new(MockRpcTransport::with_response(welcome));
        let manager =
            UpdatesSyncManager::new(storage.clone(), rpc.clone(), UpdatesConfig::default());
        let listener = Arc::new(RecordingListener::default());
        manager.register_listener(listener.clone());

        // The difference commits before the delayed copy of its live push arrives.
        manager.initialize().await.unwrap();
        manager
            .handle_updates(&packet(7, 100, vec![replay.clone()]))
            .await
            .expect("a covered welcome push must not request another difference");
        assert_eq!(manager.state_snapshot().date, 123);
        manager
            .handle_updates(&packet(0, 124, vec![replay.clone(), fresh]))
            .await
            .expect("the fresh message must survive replay filtering in an unsequenced packet");
        let state = storage.get_updates_state().await.unwrap();
        assert_eq!((state.pts, state.seq, state.date), (3, 7, 124));
        manager
            .handle_updates(&packet(8, 125, vec![replay]))
            .await
            .expect("a current packet sequence must survive filtering its covered message");

        let requests = rpc.method_payloads(ApiMethodId::ApiUpdatesGetdifference as i32);
        assert_eq!(requests.len(), 1);
        let request = UpdatesGetDifferenceRequest::decode(requests[0].as_slice()).unwrap();
        assert_eq!((request.pts, request.seq, request.date), (1, 6, 122));
        let state = storage.get_updates_state().await.unwrap();
        assert_eq!((state.pts, state.seq, state.date), (3, 8, 125));
        let messages = storage.get_messages_forward(1, 8801, 0, 10).await.unwrap();
        assert_eq!(
            messages
                .iter()
                .map(|message| message.message_id)
                .collect::<Vec<_>>(),
            [601, 602]
        );
        let events = listener.updates.lock().unwrap();
        let announced = events
            .iter()
            .filter_map(|event| match event {
                SdkUpdate::NewMessage { message } => Some(message.message_id),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(announced, [601, 602]);
    }

    /// Legacy servers can send several distinct messages at the saturated wire PTS.
    #[test]
    fn should_keep_messages_at_the_saturated_legacy_pts() {
        let packet = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![UkUpdate {
                    kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                        pts: i32::MAX,
                        pts_count: 1,
                        ..Default::default()
                    })),
                }],
                ..Default::default()
            })),
        };
        let committed = UpdatesStateSnapshot {
            pts: i64::from(i32::MAX),
            ..Default::default()
        };

        assert!(discard_covered_message_updates(&packet, committed).is_some());
    }

    /// Restores persisted positions into the runtime without narrowing them to the old wire format.
    #[tokio::test]
    async fn should_keep_full_width_positions_when_initializing_the_sync_manager() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("updates.db");
        let storage =
            Arc::new(RusqliteUpdatesStorage::open_with_app_id(db.to_str().unwrap(), 91).unwrap());
        let saved = LocalUpdatesState {
            app_id: 91,
            pts: i64::from(i32::MAX) + 7,
            qts: (1_i64 << 53) + 1,
            date: i64::from(i32::MAX) + 19,
            seq: i64::MAX - 1,
        };
        storage.save_updates_state(&saved).await.unwrap();
        let rpc = Arc::new(MockRpcTransport::with_response(Vec::new()));
        let config = UpdatesConfig {
            reconnect_get_difference: false,
            ..Default::default()
        };
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, config);

        manager.initialize().await.unwrap();

        let snapshot = manager.state_snapshot();
        assert_eq!(
            snapshot,
            UpdatesStateSnapshot {
                pts: saved.pts,
                qts: saved.qts,
                date: saved.date,
                seq: saved.seq
            }
        );
        let stored = storage.get_updates_state().await.unwrap();
        assert_eq!(
            (stored.pts, stored.qts, stored.date, stored.seq),
            (saved.pts, saved.qts, saved.date, saved.seq)
        );
        let legacy_request = snapshot.legacy_difference_request();
        assert_eq!(
            (
                legacy_request.pts,
                legacy_request.qts,
                legacy_request.date,
                legacy_request.seq
            ),
            (i32::MAX, i32::MAX, i32::MAX, saved.seq)
        );
        assert!(legacy_request.from_state.is_none());
    }

    /// Builds a PLAIN account update as sent by the gateway for both live and offline recipients.
    fn plain_account_message(
        conversation: im_protocol::protocol::ConversationRef,
        author: i64,
        out: bool,
        conv_seq: i64,
        pts: i64,
        text: &str,
    ) -> UkUpdate {
        use im_protocol::protocol::{
            message_content, message_envelope, MessageContent, MessageEnvelope, MessageKey,
            StoredMessage, TextContent, UpdateMessageCtor,
        };

        UkUpdate {
            kind: Some(uk_update::Kind::UpdateMessage(UpdateMessageCtor {
                pts,
                pts_count: 1,
                message: Some(StoredMessage {
                    key: Some(MessageKey {
                        conv_seq,
                        author_user_id: author,
                        random_id: -pts,
                    }),
                    envelope: Some(MessageEnvelope {
                        version: 1,
                        conversation: Some(conversation),
                        sender_user_id: author,
                        random_id: -pts,
                        payload: Some(message_envelope::Payload::Plain(MessageContent {
                            kind: Some(message_content::Kind::Text(TextContent {
                                text: text.into(),
                                ..Default::default()
                            })),
                            ..Default::default()
                        })),
                        ..Default::default()
                    }),
                    date_ms: 1_800_000_000_000 + 1_000 * (pts % 10),
                    out,
                    ..Default::default()
                }),
            })),
        }
    }

    /// Requests current group entitlement for every page, including after a warm read and rejoin.
    #[tokio::test]
    async fn should_read_group_history_only_with_current_gateway_entitlement() {
        use im_protocol::protocol::{
            ConversationKind, ConversationRef, MessagesGetHistoryRequest,
            MessagesGetHistoryResponse,
        };

        let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
        let group_id = 8801;
        let owner = 30;
        let first = (1_i64 << 53) + 1;
        let group = ConversationRef {
            kind: ConversationKind::Chat as i32,
            id: group_id,
            ..Default::default()
        };
        let message = |seq, text| {
            let Some(uk_update::Kind::UpdateMessage(update)) =
                plain_account_message(group.clone(), 31, false, seq, 7, text).kind
            else {
                panic!("fixture must provide a plain account update");
            };
            update.message.unwrap()
        };
        let early = message(first, "离群前");
        let latest = message(first + 4, "重新加入后");
        let mut wrong_group = latest.clone();
        wrong_group
            .envelope
            .as_mut()
            .unwrap()
            .conversation
            .as_mut()
            .unwrap()
            .id += 1;
        let (started, in_flight) = oneshot::channel();
        let (reply, response) = oneshot::channel();
        let mut rpc = MockRpcTransport::with_mock_responses(vec![
            MockRpcResponse::Success(
                MessagesGetHistoryResponse {
                    messages: vec![early.clone()],
                    top_conv_seq: first,
                    ..Default::default()
                }
                .encode_to_vec(),
            ),
            MockRpcResponse::Error(SdkError::api_failure(
                404,
                "GROUP_HISTORY_NOT_AVAILABLE".into(),
            )),
            MockRpcResponse::Success(
                MessagesGetHistoryResponse {
                    messages: vec![latest.clone(), early.clone()],
                    top_conv_seq: first + 4,
                    ..Default::default()
                }
                .encode_to_vec(),
            ),
            MockRpcResponse::Success(
                MessagesGetHistoryResponse {
                    messages: vec![latest.clone()],
                    top_conv_seq: first + 4,
                    ..Default::default()
                }
                .encode_to_vec(),
            ),
            MockRpcResponse::Success(
                MessagesGetHistoryResponse {
                    messages: vec![wrong_group],
                    top_conv_seq: first + 4,
                    ..Default::default()
                }
                .encode_to_vec(),
            ),
            MockRpcResponse::Deferred { started, response },
        ]);
        rpc.envelope_v2 = true;
        let scope = rpc.envelope_sync_scope().unwrap();
        let rpc = Arc::new(rpc);
        storage
            .save_envelope_sync_state(
                &scope,
                &LocalUpdatesState {
                    app_id: 91,
                    pts: 7,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        storage
            .save_envelope_dialog_record(&scope, 0, &Default::default())
            .await
            .unwrap();
        let manager = UpdatesSyncManager::new(
            storage.clone(),
            rpc.clone(),
            UpdatesConfig {
                current_user_id: Some(owner),
                reconnect_get_difference: false,
                ..Default::default()
            },
        );
        manager.initialize().await.unwrap();

        let request = MessagesGetHistoryRequest {
            conversation: Some(group),
            limit: 3,
            ..Default::default()
        };
        let page = manager
            .read_envelope_history(&request)
            .await
            .expect("current group history");
        assert_eq!(
            (page.top_conv_seq, page.messages),
            (first, vec![early.clone()])
        );
        assert!(matches!(
            manager.read_envelope_history(&request).await,
            Err(SdkError {
                diagnostic: crate::SdkErrorKind::Api { code: 404, .. },
                ..
            })
        ));

        let rejoined = manager.read_envelope_history(&request).await.unwrap();
        assert_eq!(
            (rejoined.top_conv_seq, rejoined.messages),
            (first + 4, vec![latest.clone(), early])
        );
        let after = MessagesGetHistoryRequest {
            after_conv_seq: first,
            ..request.clone()
        };
        let next = manager.read_envelope_history(&after).await.unwrap();
        assert_eq!(next.messages, [latest.clone()]);
        assert!(matches!(
            manager.read_envelope_history(&after).await,
            Err(SdkError {
                diagnostic: crate::SdkErrorKind::Serialization(_),
                ..
            })
        ));

        let remove_during_request = async {
            in_flight.await.unwrap();
            let removal = UkUpdates {
                kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                    updates: vec![UkUpdate {
                        kind: Some(uk_update::Kind::UpdateState(
                            im_protocol::protocol::UpdateStateCtor {
                                entry: Some(im_protocol::protocol::StateEntry {
                                    entity_key: format!("chat:{group_id}"),
                                    seq: 1,
                                    rev: 2,
                                    removed: true,
                                    ..Default::default()
                                }),
                            },
                        )),
                    }],
                    ..Default::default()
                })),
            };
            assert!(manager
                .commit_envelope_push(&scope, &removal)
                .await
                .unwrap());
            reply
                .send(
                    MessagesGetHistoryResponse {
                        messages: vec![latest],
                        top_conv_seq: first + 4,
                        ..Default::default()
                    }
                    .encode_to_vec(),
                )
                .unwrap();
        };
        let (stale, ()) =
            tokio::join!(manager.read_envelope_history(&after), remove_during_request);
        assert!(matches!(
            stale,
            Err(SdkError {
                diagnostic: crate::SdkErrorKind::OperationCancelled,
                ..
            })
        ));

        let sent = rpc.method_payloads(ApiMethodId::ApiMessagesGethistory as i32);
        assert_eq!(sent.len(), 6);
        assert_eq!(
            MessagesGetHistoryRequest::decode(sent[3].as_slice()).unwrap(),
            after
        );
        assert_eq!(manager.state_snapshot().pts, 7);
        assert!(storage
            .read_envelope_history_records(&scope, -group_id, 0..=i64::MAX, 5, true)
            .await
            .unwrap()
            .is_empty());
    }

    /// A committed invitation creates the empty basic-group dialog before any message arrives.
    #[tokio::test]
    async fn should_list_an_invited_basic_group_before_the_first_message() {
        use im_protocol::protocol::{
            chat, chat_full, chat_participant, chat_participants, messages_chat_full, Chat,
            ChatCtor, ChatFull, ChatFullCtor, ChatParticipant, ChatParticipantCtor,
            ChatParticipants, ChatParticipantsCtor, MessagesChatFull, MessagesChatFullCtor,
            StateEntry, UpdateStateCtor,
        };
        let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
        let owner = 30;
        let group = (1_i64 << 53) + 1;
        let mut rpc = MockRpcTransport::with_responses(vec![]);
        rpc.envelope_v2 = true;
        let scope = rpc.envelope_sync_scope().unwrap();
        storage
            .save_envelope_sync_state(
                &scope,
                &LocalUpdatesState {
                    app_id: 91,
                    pts: 12,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let manager = UpdatesSyncManager::new(
            storage.clone(),
            Arc::new(rpc),
            UpdatesConfig {
                current_user_id: Some(owner),
                reconnect_get_difference: false,
                ..Default::default()
            },
        );
        let listener = Arc::new(RecordingListener::default());
        manager.register_listener(listener.clone());
        manager.initialize().await.unwrap();
        let snapshot = |group_id, user_id| {
            MessagesChatFull {
                kind: Some(messages_chat_full::Kind::MessagesChatFull(
                    MessagesChatFullCtor {
                        full_chat: Some(ChatFull {
                            kind: Some(chat_full::Kind::ChatFull(ChatFullCtor {
                                id: group_id,
                                participants: Some(ChatParticipants {
                                    kind: Some(chat_participants::Kind::ChatParticipants(
                                        ChatParticipantsCtor {
                                            chat_id: group_id,
                                            participants: vec![ChatParticipant {
                                                kind: Some(
                                                    chat_participant::Kind::ChatParticipant(
                                                        ChatParticipantCtor {
                                                            user_id,
                                                            inviter_id: 31,
                                                            date: 1_800_000_000,
                                                        },
                                                    ),
                                                ),
                                            }],
                                            ..Default::default()
                                        },
                                    )),
                                }),
                                ..Default::default()
                            })),
                        }),
                        chats: vec![Chat {
                            kind: Some(chat::Kind::Chat(ChatCtor {
                                id: group_id,
                                app_id: Some(91),
                                title: "研发群".into(),
                                date: 1_800_000_000,
                                participants_count: 1,
                                ..Default::default()
                            })),
                        }],
                        ..Default::default()
                    },
                )),
            }
            .encode_to_vec()
        };
        let state = |id, seq, data| UkUpdate {
            kind: Some(uk_update::Kind::UpdateState(UpdateStateCtor {
                entry: Some(StateEntry {
                    entity_key: format!("chat:{id}"),
                    seq,
                    rev: 1,
                    data: Some(data),
                    removed: false,
                }),
            })),
        };
        let push = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![
                    state(group, 1, snapshot(group, owner)),
                    state(group + 1, 2, snapshot(group + 1, 32)),
                ],
                ..Default::default()
            })),
        };

        assert!(manager.commit_envelope_push(&scope, &push).await.unwrap());
        let dialogs = manager.read_dialogs_page(0, 20, 0).await.unwrap();
        assert_eq!(
            dialogs
                .iter()
                .map(|dialog| (dialog.peer_type, dialog.peer_id, dialog.top_message))
                .collect::<Vec<_>>(),
            [(2, group, 0)]
        );
        assert!(listener.has_dialog_updated(2, group, 0));
        assert!(!listener.has_dialog_updated(2, group + 1, 0));
        assert_eq!(manager.state_snapshot().seq, 2);
    }

    /// Backfills completed and partial legacy checkpoints, then resumes the mixed scan on disk.
    #[tokio::test]
    async fn should_backfill_legacy_dialog_checkpoint_and_resume_after_reopening_sqlite() {
        use crate::updates::types::EnvelopeDialogRecord;
        use im_protocol::protocol::{
            ConversationKind, ConversationPolicy, ConversationRef, DialogItem,
            MessagesGetDialogsRequest, MessagesGetDialogsResponse,
        };

        let owner = 30;
        let first_group = (1_i64 << 53) + 1;
        let second_group = first_group + 1;
        let dialogs_method = ApiMethodId::ApiMessagesGetdialogs as i32;
        let config = UpdatesConfig {
            current_user_id: Some(owner),
            reconnect_get_difference: false,
            ..Default::default()
        };
        let state = SyncState {
            pts: 10,
            seq: 7,
            ..Default::default()
        };
        let difference = UpdatesGetDifferenceResponse {
            result: Some(UpdatesDifference {
                kind: Some(updates_difference::Kind::UpdatesDifference(
                    UpdatesDifferenceCtor::default(),
                )),
            }),
            sync_state: Some(state.clone()),
            ..Default::default()
        }
        .encode_to_vec();
        let page = |id, next_cursor: &str| {
            MessagesGetDialogsResponse {
                items: vec![DialogItem {
                    conversation: Some(ConversationRef {
                        kind: ConversationKind::Chat as i32,
                        id,
                        ..Default::default()
                    }),
                    policy: ConversationPolicy::Plain as i32,
                    top_date_ms: 1_800_000_000_000,
                    ..Default::default()
                }],
                state: Some(state.clone()),
                has_more: !next_cursor.is_empty(),
                next_cursor: next_cursor.into(),
                ..Default::default()
            }
            .encode_to_vec()
        };
        let requests = |rpc: &MockRpcTransport| {
            rpc.method_payloads(dialogs_method)
                .into_iter()
                .map(|payload| MessagesGetDialogsRequest::decode(payload.as_slice()).unwrap())
                .map(|request| (request.cursor, request.include_basic_groups))
                .collect::<Vec<_>>()
        };

        for legacy_cursor in ["", "private-only-cursor"] {
            let dir = tempdir().unwrap();
            let path = dir.path().join("updates.sqlite");
            let mut rpc = MockRpcTransport::with_responses(vec![difference.clone()]);
            rpc.envelope_v2 = true;
            let scope = rpc.envelope_sync_scope().unwrap();
            let rpc = Arc::new(rpc);
            let path = path.to_str().unwrap();
            let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(path, 91).unwrap());
            storage
                .save_envelope_sync_state(
                    &scope,
                    &LocalUpdatesState {
                        app_id: 91,
                        pts: state.pts,
                        seq: state.seq,
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            let checkpoint = EnvelopeDialogRecord {
                next_cursor: legacy_cursor.into(),
                generation: 3,
                ..Default::default()
            };
            storage
                .save_envelope_dialog_record(&scope, 0, &checkpoint)
                .await
                .unwrap();
            let private = EnvelopeDialogRecord {
                item: Some(DialogItem {
                    conversation: Some(ConversationRef {
                        kind: ConversationKind::Dm as i32,
                        user_lo: owner,
                        user_hi: first_group,
                        ..Default::default()
                    }),
                    policy: ConversationPolicy::Plain as i32,
                    ..Default::default()
                }),
                ..Default::default()
            };
            storage
                .save_envelope_dialog_record(&scope, first_group, &private)
                .await
                .unwrap();

            let manager = UpdatesSyncManager::new(storage.clone(), rpc.clone(), config.clone());
            manager.initialize().await.unwrap();
            manager.trigger_get_difference().await.unwrap();
            assert!(
                requests(&rpc).is_empty(),
                "old gateway must keep its legacy checkpoint"
            );
            drop(manager);

            let mut rpc = MockRpcTransport::with_responses(vec![
                difference.clone(),
                page(first_group, "mixed-cursor"),
            ]);
            rpc.envelope_v2 = true;
            rpc.basic_group_dialogs = true;
            let rpc = Arc::new(rpc);
            let manager = UpdatesSyncManager::new(storage.clone(), rpc.clone(), config.clone());
            manager.initialize().await.unwrap();
            manager.trigger_get_difference().await.unwrap();
            assert_eq!(
                requests(&rpc),
                [(String::new(), true)],
                "upgraded device must start the mixed scan at page one"
            );
            assert!(storage.get_dialog(2, first_group).await.unwrap().is_some());
            assert_eq!(
                storage
                    .get_envelope_dialog_record(&scope, first_group)
                    .await
                    .unwrap(),
                Some(private.clone())
            );
            drop(manager);
            drop(storage);

            let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(path, 91).unwrap());
            let mut rpc = MockRpcTransport::with_responses(vec![
                difference.clone(),
                page(second_group, ""),
                difference.clone(),
            ]);
            rpc.envelope_v2 = true;
            rpc.basic_group_dialogs = true;
            let rpc = Arc::new(rpc);
            let manager = UpdatesSyncManager::new(storage.clone(), rpc.clone(), config.clone());
            manager.initialize().await.unwrap();
            manager.trigger_get_difference().await.unwrap();
            assert!(
                requests(&rpc).is_empty(),
                "reconnect schedules the stored continuation"
            );
            manager.continue_dialog_snapshot().await;
            manager.trigger_get_difference().await.unwrap();
            manager.continue_dialog_snapshot().await;
            assert_eq!(requests(&rpc), [("mixed-cursor".into(), true)]);
            assert!(storage.get_dialog(2, first_group).await.unwrap().is_some());
            assert!(storage.get_dialog(2, second_group).await.unwrap().is_some());
            let saved = storage
                .get_envelope_dialog_record(&scope, 0)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(saved.generation, 3);
            assert!(saved.next_cursor.is_empty());
            assert_eq!(
                storage
                    .get_envelope_dialog_record(&scope, first_group)
                    .await
                    .unwrap(),
                Some(private)
            );
            assert_eq!(
                (manager.state_snapshot().pts, manager.state_snapshot().seq),
                (10, 7)
            );
        }
    }

    /// Independent gateways send private typing as one zero-SEQ packet with no account positions.
    #[tokio::test]
    async fn should_dispatch_wire2_private_typing_without_durable_changes() {
        use im_protocol::protocol::{
            send_message_action::Kind, SendMessageAction, SendMessageCancelActionCtor,
            SendMessageTypingActionCtor, UpdateUserTypingCtor,
        };

        const PEER: i64 = 9_007_199_254_740_993;
        let mut rpc = MockRpcTransport::with_responses(Vec::new());
        rpc.envelope_v2 = true;
        let scope = rpc.envelope_sync_scope().unwrap();
        let rpc = Arc::new(rpc);
        let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
        let stored = LocalUpdatesState {
            app_id: 91,
            pts: 42,
            seq: 7,
            ..Default::default()
        };
        storage
            .save_envelope_sync_state(&scope, &stored)
            .await
            .unwrap();
        let manager = UpdatesSyncManager::new(
            storage.clone(),
            rpc.clone(),
            UpdatesConfig {
                current_user_id: Some(30),
                reconnect_get_difference: false,
                ..Default::default()
            },
        );
        manager.initialize().await.unwrap();
        let listener = Arc::new(RecordingListener::default());
        manager.register_listener(listener.clone());
        let wrong_link = EnvelopeSyncScope {
            device_ref: "other-device".into(),
            ..scope.clone()
        };

        for action in [
            Kind::SendMessageTypingAction(SendMessageTypingActionCtor {}),
            Kind::SendMessageCancelAction(SendMessageCancelActionCtor {}),
        ] {
            let push = UkUpdates {
                kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                    updates: vec![UkUpdate {
                        kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                            user_id: PEER,
                            top_msg_id: None,
                            action: Some(SendMessageAction { kind: Some(action) }),
                        })),
                    }],
                    ..Default::default()
                })),
            };
            assert!(manager
                .commit_envelope_push(&wrong_link, &push)
                .await
                .is_err());
            assert!(
                manager.commit_envelope_push(&scope, &push).await.unwrap(),
                "typing required durable recovery"
            );
        }

        let events = listener.updates.lock().expect("listener updates lock");
        assert!(
            matches!(
                events.as_slice(),
                [
                    SdkUpdate::UserTyping {
                        peer_type: 1,
                        peer_id: PEER,
                        user_id: PEER,
                        is_typing: Some(true)
                    },
                    SdkUpdate::UserTyping {
                        peer_type: 1,
                        peer_id: PEER,
                        user_id: PEER,
                        is_typing: Some(false)
                    }
                ]
            ),
            "unexpected real-time listener events: {events:?}"
        );
        drop(events);
        let after = storage
            .get_envelope_sync_state(&scope)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (after.pts, after.seq, after.qts),
            (stored.pts, stored.seq, stored.qts)
        );
        assert!(storage.get_dialog(1, PEER).await.unwrap().is_none());
        assert!(rpc.call_with_response_methods.lock().unwrap().is_empty());
    }

    /// An edit changes a live private or group message without inserting a row or making it unread again.
    #[tokio::test]
    async fn should_apply_text_edits_via_live_pts_and_difference_without_an_unread_increment() {
        use im_protocol::protocol::{
            message_content, ConversationKind, ConversationRef, MessageAnnotations, MessageContent,
            TextContent,
        };

        for peer_type in [1, 2] {
            let storage =
                Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
            let owner = 30;
            let peer_id = 31;
            let sequence = (1_i64 << 53) + 37;
            let pts = (1_i64 << 53) + 91;
            let conversation = if peer_type == 1 {
                ConversationRef {
                    kind: ConversationKind::Dm as i32,
                    user_lo: owner,
                    user_hi: peer_id,
                    ..Default::default()
                }
            } else {
                ConversationRef {
                    kind: ConversationKind::Chat as i32,
                    id: peer_id,
                    ..Default::default()
                }
            };
            let original =
                plain_account_message(conversation, peer_id, false, sequence, pts + 1, "原文");
            let revision = |position, revision, text: &str| {
                let mut effect = original.clone();
                let Some(uk_update::Kind::UpdateMessage(update)) = effect.kind.as_mut() else {
                    unreachable!()
                };
                update.pts = position;
                let message = update.message.as_mut().unwrap();
                message.annotations = Some(MessageAnnotations {
                    edited_content: Some(MessageContent {
                        kind: Some(message_content::Kind::Text(TextContent {
                            text: text.into(),
                            ..Default::default()
                        })),
                        ..Default::default()
                    }),
                    revision,
                    edit_date_ms: message.date_ms + 5_000 * i64::from(revision),
                    as_of_conv_seq: sequence + i64::from(revision),
                    ..Default::default()
                });
                effect
            };
            let push = UkUpdates {
                kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                    updates: vec![original.clone(), revision(pts + 2, 1, "在线修订")],
                    ..Default::default()
                })),
            };
            let difference = UpdatesGetDifferenceResponse {
                result: Some(UpdatesDifference {
                    kind: Some(updates_difference::Kind::UpdatesDifference(
                        UpdatesDifferenceCtor {
                            other_updates: vec![revision(pts + 3, 2, "离线修订")],
                            ..Default::default()
                        },
                    )),
                }),
                sync_state: Some(SyncState {
                    pts: pts + 3,
                    ..Default::default()
                }),
                ..Default::default()
            };
            let snapshot = im_protocol::protocol::MessagesGetDialogsResponse {
                state: difference.sync_state.clone(),
                ..Default::default()
            };
            let mut rpc = MockRpcTransport::with_responses(vec![
                difference.encode_to_vec(),
                snapshot.encode_to_vec(),
            ]);
            rpc.envelope_v2 = true;
            let scope = rpc.envelope_sync_scope().unwrap();
            storage
                .save_envelope_sync_state(
                    &scope,
                    &LocalUpdatesState {
                        app_id: 91,
                        pts,
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            let manager = UpdatesSyncManager::new(
                storage.clone(),
                Arc::new(rpc),
                UpdatesConfig {
                    current_user_id: Some(owner),
                    reconnect_get_difference: false,
                    ..Default::default()
                },
            );
            let listener = Arc::new(RecordingListener::default());
            manager.register_listener(listener.clone());
            manager.initialize().await.unwrap();

            assert!(manager.commit_envelope_push(&scope, &push).await.unwrap());
            assert!(manager.commit_envelope_push(&scope, &push).await.unwrap());
            let rows = storage
                .get_messages_forward(peer_type, peer_id, 0, 10)
                .await
                .unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].message_text.as_deref(), Some("在线修订"));
            manager
                .trigger_get_difference()
                .await
                .expect("offline edit");
            let rows = storage
                .get_messages_forward(peer_type, peer_id, 0, 10)
                .await
                .unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].message_text.as_deref(), Some("离线修订"));
            assert_eq!(rows[0].message_id, sequence);
            assert_eq!(manager.state_snapshot().pts, pts + 3);
            assert_eq!(
                storage
                    .get_dialog(peer_type, peer_id)
                    .await
                    .unwrap()
                    .unwrap()
                    .unread_count,
                1
            );
            let events = listener.updates.lock().unwrap();
            assert_eq!(
                events
                    .iter()
                    .filter(|event| matches!(event, SdkUpdate::MessageEdited { .. }))
                    .count(),
                2
            );
        }
    }

    /// A group must keep full-width positions and remain distinct from a same-numbered DM on
    /// the real SQLite push/difference path, including after a duplicate push.
    #[tokio::test]
    async fn should_apply_group_envelope_push_and_difference_in_the_same_typed_timeline() {
        use im_protocol::protocol::{ConversationKind, ConversationRef};

        let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
        let pts = (1_i64 << 53) + 9;
        let first = (1_i64 << 53) + 37;
        let owner = 30;
        let peer_or_group = 8801;
        let group = ConversationRef {
            kind: ConversationKind::Chat as i32,
            id: peer_or_group,
            ..Default::default()
        };
        let dm = ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: owner,
            user_hi: peer_or_group,
            ..Default::default()
        };
        let push = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![
                    plain_account_message(dm, peer_or_group, false, first, pts + 1, "私聊"),
                    plain_account_message(group.clone(), 31, false, first, pts + 2, "群聊在线"),
                ],
                ..Default::default()
            })),
        };
        let page = UpdatesGetDifferenceResponse {
            result: Some(UpdatesDifference {
                kind: Some(updates_difference::Kind::UpdatesDifference(
                    UpdatesDifferenceCtor {
                        other_updates: vec![plain_account_message(
                            group,
                            owner,
                            true,
                            first + 1,
                            pts + 3,
                            "群聊补拉",
                        )],
                        ..Default::default()
                    },
                )),
            }),
            sync_state: Some(SyncState {
                pts: pts + 3,
                ..Default::default()
            }),
            ..Default::default()
        };
        let dialog_snapshot = im_protocol::protocol::MessagesGetDialogsResponse {
            state: page.sync_state.clone(),
            ..Default::default()
        };
        let mut rpc = MockRpcTransport::with_responses(vec![
            page.encode_to_vec(),
            dialog_snapshot.encode_to_vec(),
        ]);
        rpc.envelope_v2 = true;
        let scope = rpc.envelope_sync_scope().unwrap();
        let rpc = Arc::new(rpc);
        storage
            .save_envelope_sync_state(
                &scope,
                &LocalUpdatesState {
                    app_id: 91,
                    pts,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let manager = UpdatesSyncManager::new(
            storage.clone(),
            rpc.clone(),
            UpdatesConfig {
                current_user_id: Some(owner),
                reconnect_get_difference: false,
                ..Default::default()
            },
        );
        let listener = Arc::new(RecordingListener::default());
        manager.register_listener(listener.clone());
        manager.initialize().await.unwrap();
        assert!(
            manager.commit_envelope_push(&scope, &push).await.unwrap(),
            "a contiguous live group update must not require a difference"
        );
        assert_eq!(manager.state_snapshot().pts, pts + 2);
        assert!(storage
            .message_exists(2, peer_or_group, first)
            .await
            .unwrap());

        manager
            .trigger_get_difference()
            .await
            .expect("offline group update");
        assert!(manager.commit_envelope_push(&scope, &push).await.unwrap());

        let messages = storage
            .get_messages_forward(2, peer_or_group, 0, 10)
            .await
            .unwrap();
        let observed: Vec<_> = messages
            .iter()
            .map(|message| {
                (
                    message.message_id,
                    message.from_id,
                    message.is_outgoing,
                    message.message_text.as_deref().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            observed,
            [
                (first, 31, false, "群聊在线"),
                (first + 1, owner, true, "群聊补拉")
            ]
        );
        let direct = storage
            .get_messages_forward(1, peer_or_group, 0, 10)
            .await
            .unwrap();
        assert_eq!(direct.len(), 1);
        assert_eq!(direct[0].message_text.as_deref(), Some("私聊"));
        let group_dialog = storage.get_dialog(2, peer_or_group).await.unwrap().unwrap();
        assert_eq!(
            (group_dialog.top_message, group_dialog.unread_count),
            (first + 1, 1)
        );
        let row = storage
            .read_envelope_history_records(&scope, -peer_or_group, first..=first, 1, true)
            .await
            .unwrap();
        let exact = im_protocol::protocol::StoredMessage::decode(row[0].as_slice()).unwrap();
        let key = exact.key.unwrap();
        assert_eq!((key.conv_seq, key.random_id), (first, -(pts + 2)));
        assert_eq!(
            storage
                .read_envelope_history_records(&scope, peer_or_group, first..=first, 1, true)
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            storage
                .get_envelope_sync_state(&scope)
                .await
                .unwrap()
                .unwrap()
                .pts,
            pts + 3
        );
        let requests = rpc.method_payloads(ApiMethodId::ApiUpdatesGetdifference as i32);
        assert_eq!(requests.len(), 1);
        let request = UpdatesGetDifferenceRequest::decode(requests[0].as_slice()).unwrap();
        assert_eq!(request.from_state.unwrap().pts, pts + 2);

        let removal = UkUpdate {
            kind: Some(uk_update::Kind::UpdateState(
                im_protocol::protocol::UpdateStateCtor {
                    entry: Some(im_protocol::protocol::StateEntry {
                        entity_key: format!("chat:{peer_or_group}"),
                        seq: 1,
                        rev: 2,
                        removed: true,
                        ..Default::default()
                    }),
                },
            )),
        };
        assert!(manager
            .commit_envelope_push(
                &scope,
                &UkUpdates {
                    kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                        updates: vec![removal],
                        ..Default::default()
                    })),
                }
            )
            .await
            .expect("group membership tombstone"));
        assert_eq!(manager.state_snapshot().seq, 1);
        assert!(storage
            .get_messages_forward(2, peer_or_group, 0, 10)
            .await
            .unwrap()
            .is_empty());
        assert!(storage
            .read_envelope_history_records(&scope, -peer_or_group, 0..=i64::MAX, 10, true)
            .await
            .unwrap()
            .is_empty());
        assert!(storage
            .message_exists(1, peer_or_group, first)
            .await
            .unwrap());
        assert!(listener.has_history_invalidated("group_membership_removed"));
        assert!(listener.has_dialog_updated(2, peer_or_group, 0));

        let delayed = plain_account_message(
            ConversationRef {
                kind: ConversationKind::Chat as i32,
                id: peer_or_group,
                ..Default::default()
            },
            31,
            false,
            first + 2,
            pts + 4,
            "离群后才到达",
        );
        assert!(manager
            .commit_envelope_push(
                &scope,
                &UkUpdates {
                    kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                        updates: vec![delayed],
                        ..Default::default()
                    })),
                }
            )
            .await
            .expect("account PTS remains continuous after removal"));
        assert_eq!(manager.state_snapshot().pts, pts + 4);
        assert!(!storage
            .message_exists(2, peer_or_group, first + 2)
            .await
            .unwrap());
        assert!(!listener.updates.lock().unwrap().iter().any(|event| matches!(
            event, SdkUpdate::NewMessage { message } if message.peer_type == 2 && message.message_id == first + 2
        )));

        let another = peer_or_group + 1;
        let active = plain_account_message(
            ConversationRef {
                kind: ConversationKind::Chat as i32,
                id: another,
                ..Default::default()
            },
            31,
            false,
            first,
            pts + 5,
            "补拉重置前",
        );
        assert!(manager
            .commit_envelope_push(
                &scope,
                &UkUpdates {
                    kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                        updates: vec![active],
                        ..Default::default()
                    })),
                }
            )
            .await
            .expect("unrelated active group"));
        assert!(storage.message_exists(2, another, first).await.unwrap());
        assert!(storage
            .try_commit_owned_batch(Box::new(super::InvalidateCache {
                scope: scope.clone(),
            }))
            .await
            .unwrap());
        assert!(!storage.message_exists(2, another, first).await.unwrap());
        assert!(storage
            .message_exists(1, peer_or_group, first)
            .await
            .unwrap());
        assert!(storage
            .envelope_group_history_ids(&scope)
            .await
            .unwrap()
            .is_empty());
    }

    /// A legacy push at the saturated wire PTS cannot be applied to a negotiated full-width cursor.
    #[tokio::test]
    async fn should_keep_the_full_width_cursor_when_a_v2_connection_delivers_a_legacy_push() {
        let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
        let pts = i64::from(i32::MAX) + 4;
        let mut rpc = MockRpcTransport::with_responses(Vec::new());
        rpc.envelope_v2 = true;
        let scope = rpc.envelope_sync_scope().unwrap();
        storage
            .save_envelope_sync_state(
                &scope,
                &LocalUpdatesState {
                    app_id: 91,
                    pts,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let manager = UpdatesSyncManager::new(
            storage.clone(),
            Arc::new(rpc),
            UpdatesConfig {
                reconnect_get_difference: false,
                ..Default::default()
            },
        );
        manager.initialize().await.unwrap();
        let push = short_message_update(8801, 601, "ambiguous legacy position", i32::MAX, 1, 123);

        let result = manager.handle_updates(&push).await;

        assert_eq!(
            storage
                .get_envelope_sync_state(&scope)
                .await
                .unwrap()
                .unwrap()
                .pts,
            pts
        );
        assert_eq!(manager.state_snapshot().pts, pts);
        assert!(!storage.message_exists(1, 8801, 601).await.unwrap());
        assert!(result.is_err());
    }

    /// A failed cursor write rolls back the entire incoming plain message application.
    #[tokio::test]
    async fn should_rollback_a_plain_difference_when_its_cursor_cannot_be_saved() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("updates.db");
        let storage = Arc::new(RusqliteUpdatesStorage::open(db.to_str().unwrap()).unwrap());
        storage
            .save_updates_state(&LocalUpdatesState {
                pts: 1,
                seq: 6,
                date: 122,
                ..Default::default()
            })
            .await
            .unwrap();
        storage.create_first_holes(1, 8801, 602).await.unwrap();
        let page = encode_difference_response_with_message(8801, 601, "welcome", 2, 0, 123, 7);
        let rpc = Arc::new(MockRpcTransport::with_responses(vec![page.clone(), page]));
        let config = UpdatesConfig {
            reconnect_get_difference: false,
            ..Default::default()
        };
        let manager = UpdatesSyncManager::new(storage.clone(), rpc.clone(), config);
        manager.initialize().await.unwrap();
        let listener = Arc::new(RecordingListener::default());
        manager.register_listener(listener.clone());
        let control = rusqlite::Connection::open(&db).unwrap();
        control
            .execute_batch(
                "CREATE TRIGGER reject_cursor BEFORE UPDATE ON updates_state
             WHEN NEW.pts = 2 BEGIN SELECT RAISE(ABORT, 'injected cursor failure'); END;",
            )
            .unwrap();

        let err = manager.trigger_get_difference().await.unwrap_err();
        assert!(err.to_string().contains("injected cursor failure"), "{err}");
        assert!(!storage.message_exists(1, 8801, 601).await.unwrap());
        assert!(storage.get_dialog(1, 8801).await.unwrap().is_none());
        assert_eq!(storage.get_holes(1, 8801).await.unwrap()[0].hole_end, 601);
        assert_eq!(storage.get_updates_state().await.unwrap().pts, 1);
        assert_eq!(manager.state_snapshot().pts, 1);
        assert!(listener.updates.lock().unwrap().is_empty());

        control.execute_batch("DROP TRIGGER reject_cursor").unwrap();
        manager.trigger_get_difference().await.unwrap();
        assert!(storage.message_exists(1, 8801, 601).await.unwrap());
        assert_eq!(storage.get_updates_state().await.unwrap().pts, 2);
        assert_eq!(manager.state_snapshot().pts, 2);
        let dialog = storage.get_dialog(1, 8801).await.unwrap().unwrap();
        assert_eq!((dialog.top_message, dialog.unread_count), (601, 1));
        assert_eq!(storage.get_holes(1, 8801).await.unwrap()[0].hole_end, 600);
        let announced = listener
            .updates
            .lock()
            .unwrap()
            .iter()
            .filter(|event| matches!(event, SdkUpdate::NewMessage { .. }))
            .count();
        assert_eq!(announced, 1);
        let requests = rpc.method_payloads(ApiMethodId::ApiUpdatesGetdifference as i32);
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0], requests[1]);
    }

    #[tokio::test]
    async fn trigger_get_difference_uses_qts_state_and_never_pulls_mailbox() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;
        storage
            .save_updates_state(&LocalUpdatesState {
                app_id: 0,
                pts: 11,
                qts: 5,
                date: 123,
                seq: 9,
            })
            .await
            .expect("seed qts state");
        let rpc_impl = Arc::new(MockRpcTransport::with_response(
            UpdatesGetDifferenceResponse {
                result: Some(UpdatesDifference {
                    kind: Some(updates_difference::Kind::UpdatesDifference(
                        UpdatesDifferenceCtor {
                            new_messages: vec![],
                            new_encrypted_messages: vec![],
                            other_updates: vec![],
                            chats: vec![],
                            users: vec![],
                            state: Some(difference_state(11, 5, 123, 9)),
                            ..Default::default()
                        },
                    )),
                }),
                ..Default::default()
            }
            .encode_to_vec(),
        ));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
        let mut config = UpdatesConfig::default();
        config.reconnect_get_difference = false;
        let manager = UpdatesSyncManager::new(storage, rpc, config);

        manager
            .initialize()
            .await
            .expect("initialize from local qts state");

        manager
            .trigger_get_difference()
            .await
            .expect("qts difference should succeed");

        let payloads = rpc_impl.method_payloads(ApiMethodId::ApiUpdatesGetdifference as i32);
        assert_eq!(payloads.len(), 1);
        let request =
            UpdatesGetDifferenceRequest::decode(payloads[0].as_slice()).expect("decode request");
        assert_eq!(request.pts, 11);
        assert_eq!(request.qts, 5);
        assert_eq!(request.date, 123);
        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiP2pMailboxpull as i32),
            0,
            "Encrypted QTS recovery must not use P2P mailbox pull"
        );
        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiP2pMailboxackdelete as i32),
            0,
            "Encrypted QTS recovery must not use P2P mailbox ack-delete"
        );
    }

    #[tokio::test]
    async fn trigger_get_difference_emits_encrypted_session_gap_for_qts_slice() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;
        storage
            .save_updates_state(&LocalUpdatesState {
                app_id: 0,
                pts: 11,
                qts: 5,
                date: 123,
                seq: 9,
            })
            .await
            .expect("seed qts state");

        let rpc_impl = Arc::new(MockRpcTransport::with_responses(vec![
            UpdatesGetDifferenceResponse {
                result: Some(UpdatesDifference {
                    kind: Some(updates_difference::Kind::UpdatesDifferenceSlice(
                        UpdatesDifferenceSliceCtor {
                            new_messages: vec![],
                            new_encrypted_messages: vec![],
                            other_updates: vec![],
                            chats: vec![],
                            users: vec![],
                            intermediate_state: Some(difference_state(11, 8, 124, 10)),
                            ..Default::default()
                        },
                    )),
                }),
                ..Default::default()
            }
            .encode_to_vec(),
            UpdatesGetDifferenceResponse {
                result: Some(UpdatesDifference {
                    kind: Some(updates_difference::Kind::UpdatesDifference(
                        UpdatesDifferenceCtor {
                            new_messages: vec![],
                            new_encrypted_messages: vec![],
                            other_updates: vec![],
                            chats: vec![],
                            users: vec![],
                            state: Some(difference_state(11, 8, 124, 10)),
                            ..Default::default()
                        },
                    )),
                }),
                ..Default::default()
            }
            .encode_to_vec(),
        ]));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
        let mut config = UpdatesConfig::default();
        config.reconnect_get_difference = false;
        let manager = UpdatesSyncManager::new(storage, rpc, config);
        let listener = Arc::new(RecordingListener::default());
        let listener_trait: Arc<dyn UpdateListener> = listener.clone();
        manager.register_listener(listener_trait);

        manager
            .initialize()
            .await
            .expect("initialize from local qts state");

        manager
            .trigger_get_difference()
            .await
            .expect("qts slice difference should succeed");

        assert!(listener.has_encrypted_session_gap(5, 8));
        assert!(listener.has_sync_completed_with_iterations(2));
        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiUpdatesGetdifference as i32),
            2
        );
    }

    #[tokio::test]
    async fn sdk_applies_update_encryption_difference_without_false_qts_gap() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;
        storage
            .save_updates_state(&LocalUpdatesState {
                app_id: 0,
                pts: 11,
                qts: 5,
                date: 123,
                seq: 9,
            })
            .await
            .expect("seed qts state");

        let rpc_impl = Arc::new(MockRpcTransport::with_response(
            encode_difference_response_with_update_encryption(9905, 11, 6, 124, 10),
        ));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
        let mut config = UpdatesConfig::default();
        config.reconnect_get_difference = false;
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, config);
        let listener = Arc::new(RecordingListener::default());
        let listener_trait: Arc<dyn UpdateListener> = listener.clone();
        manager.register_listener(listener_trait);

        manager
            .initialize()
            .await
            .expect("initialize from local qts state");

        manager
            .trigger_get_difference()
            .await
            .expect("UpdateEncryption difference should apply without a false qts gap");

        let state = storage
            .get_updates_state()
            .await
            .expect("updates state should persist");
        assert_eq!(state.qts, 6);
        assert_eq!(manager.state_snapshot().qts, 6);
        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiUpdatesGetdifference as i32),
            1,
            "UpdateEncryption must not trigger a follow-up getDifference qts gap loop"
        );
        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiMessagesReceivedqueue as i32),
            0,
            "UpdateEncryption qts_count=0 metadata must not be confirmed as an encrypted message"
        );
        assert!(
            !listener.has_encrypted_session_gap(5, 6),
            "UpdateEncryption qts_count=0 metadata must not emit a false qts gap"
        );
        assert!(listener.has_sync_completed_with_iterations(1));
    }

    #[tokio::test]
    async fn encrypted_update_confirms_qts_after_local_commit() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;
        let rpc_impl = Arc::new(MockRpcTransport::with_response(Vec::new()));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, UpdatesConfig::default());

        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![UkUpdate {
                    kind: Some(uk_update::Kind::UpdateNewEncryptedMessage(
                        UpdateNewEncryptedMessageCtor {
                            message: Some(EncryptedMessage {
                                kind: Some(encrypted_message::Kind::EncryptedMessage(
                                    EncryptedMessageCtor {
                                        random_id: 910_007,
                                        chat_id: 5002,
                                        date: 1_700_000_667,
                                        bytes: vec![1, 2, 3],
                                        file: None,
                                    },
                                )),
                            }),
                            qts: 7,
                        },
                    )),
                }],
                users: vec![],
                chats: vec![],
                date: 1_700_000_667,
                seq: 1,
            })),
        };

        manager
            .handle_updates(&updates)
            .await
            .expect("legacy encrypted update should commit and confirm qts");

        assert!(storage
            .message_exists(2, 5002, 910_007)
            .await
            .expect("encrypted placeholder should be persisted"));
        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiMessagesReceivedqueue as i32),
            1,
            "successful encrypted commit must confirm qts"
        );
        let payloads = rpc_impl.method_payloads(ApiMethodId::ApiMessagesReceivedqueue as i32);
        assert_eq!(payloads.len(), 1);
        let request =
            im_protocol::protocol::MessagesReceivedQueueRequest::decode(payloads[0].as_slice())
                .expect("decode qts confirmation");
        assert_eq!(request.max_qts, 7);
        let metrics = manager.e2ee_metrics_snapshot();
        assert_eq!(metrics.e2ee_sync_batch_total, 1);
        assert_eq!(metrics.e2ee_sync_rollback_total, 0);
        assert_eq!(metrics.decrypt_failure_total, 0);
    }

    #[tokio::test]
    async fn trigger_get_difference_confirms_qts_after_encrypted_difference_commit() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;
        let encrypted_update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewEncryptedMessage(
                UpdateNewEncryptedMessageCtor {
                    message: Some(EncryptedMessage {
                        kind: Some(encrypted_message::Kind::EncryptedMessage(
                            EncryptedMessageCtor {
                                random_id: 910_009,
                                chat_id: 5004,
                                date: 1_700_000_669,
                                bytes: vec![1, 2, 3, 4, 5],
                                file: None,
                            },
                        )),
                    }),
                    qts: 9,
                },
            )),
        };
        let rpc_impl = Arc::new(MockRpcTransport::with_responses(vec![
            encode_get_state_response(0, 0, 0, 0),
            UpdatesGetDifferenceResponse {
                result: Some(UpdatesDifference {
                    kind: Some(updates_difference::Kind::UpdatesDifference(
                        UpdatesDifferenceCtor {
                            new_messages: vec![],
                            new_encrypted_messages: vec![],
                            other_updates: vec![encrypted_update],
                            chats: vec![],
                            users: vec![],
                            state: Some(difference_state(0, 9, 1_700_000_669, 1)),
                            ..Default::default()
                        },
                    )),
                }),
                ..Default::default()
            }
            .encode_to_vec(),
            Vec::new(),
        ]));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
        let mut config = UpdatesConfig::default();
        config.reconnect_get_difference = false;
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, config);

        manager.initialize().await.expect("initialize manager");
        manager
            .trigger_get_difference()
            .await
            .expect("legacy encrypted difference should commit and confirm qts");

        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiUpdatesGetstate as i32),
            1,
            "empty local state should be initialized via getState before getDifference"
        );
        assert!(storage
            .message_exists(2, 5004, 910_009)
            .await
            .expect("encrypted placeholder should be persisted"));
        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiMessagesReceivedqueue as i32),
            1,
            "successful encrypted difference commit must confirm qts"
        );
        let payloads = rpc_impl.method_payloads(ApiMethodId::ApiMessagesReceivedqueue as i32);
        assert_eq!(payloads.len(), 1);
        let request =
            im_protocol::protocol::MessagesReceivedQueueRequest::decode(payloads[0].as_slice())
                .expect("decode qts confirmation");
        assert_eq!(request.max_qts, 9);
        let state = storage
            .get_updates_state()
            .await
            .expect("load updates state");
        assert_eq!(state.qts, 9);
        let metrics = manager.e2ee_metrics_snapshot();
        assert_eq!(metrics.e2ee_sync_batch_total, 1);
        assert_eq!(metrics.e2ee_sync_rollback_total, 0);
        assert_eq!(metrics.decrypt_failure_total, 0);
    }

    #[tokio::test]
    async fn trigger_get_difference_recovers_from_persistent_timestamp_invalid_once() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;

        storage
            .save_updates_state(&LocalUpdatesState {
                app_id: 0,
                pts: 9_999,
                qts: 777,
                date: 2_000_000_000,
                seq: 777,
            })
            .await
            .expect("seed invalid local state");

        let rpc_impl = Arc::new(MockRpcTransport::with_mock_responses(vec![
            MockRpcResponse::Error(SdkError::api(
                400,
                "RPC error: 400 - PERSISTENT_TIMESTAMP_INVALID".to_string(),
            )),
            MockRpcResponse::Success(encode_get_state_response(50, 6, 130, 11)),
            MockRpcResponse::Success(encode_difference_response_with_message(
                8802,
                602,
                "difference after recovery",
                51,
                6,
                131,
                12,
            )),
        ]));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, UpdatesConfig::default());

        manager
            .trigger_get_difference()
            .await
            .expect("trigger difference should recover and succeed");

        assert!(storage
            .message_exists(1, 8802, 602)
            .await
            .expect("difference message should be persisted after recovery"));
        let state = storage
            .get_updates_state()
            .await
            .expect("updates state should persist");
        assert_eq!(state.pts, 51);
        assert_eq!(state.qts, 6);
        assert_eq!(state.date, 131);
        assert_eq!(state.seq, 12);
        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiUpdatesGetdifference as i32),
            2,
            "one failed + one retried getDifference call expected"
        );
        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiUpdatesGetstate as i32),
            1,
            "recovery should refresh state via getState once"
        );
    }

    #[tokio::test]
    #[ignore = "performance test: run manually"]
    async fn trigger_get_difference_processes_10000_updates_under_budget() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;
        let total = 10_000;
        let rpc_impl = Arc::new(MockRpcTransport::with_response(
            encode_difference_response_with_bulk_messages(9100, total, total, 1, 222, 10),
        ));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl;
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, UpdatesConfig::default());

        let started_at = Instant::now();
        manager
            .trigger_get_difference()
            .await
            .expect("bulk getDifference should succeed");
        let elapsed = started_at.elapsed();

        assert!(storage
            .message_exists(1, 9100, i64::from(total))
            .await
            .expect("latest bulk message should be stored"));
        assert!(
            elapsed <= Duration::from_secs(10),
            "processing 10000 updates is slower than expected: {:?}",
            elapsed
        );
    }

    #[tokio::test]
    async fn trigger_get_difference_stops_at_recursion_cap_for_slice() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;
        let rpc_impl = Arc::new(MockRpcTransport::with_responses(vec![
            encode_difference_slice_response(10, 2, 100, 5),
            encode_difference_slice_response(20, 3, 101, 6),
            encode_difference_slice_response(30, 4, 102, 7),
        ]));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
        let mut config = UpdatesConfig::default();
        config.max_difference_recursion = 2;
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, config);

        let listener = Arc::new(RecordingListener::default());
        let listener_trait: Arc<dyn UpdateListener> = listener.clone();
        manager.register_listener(listener_trait);

        manager
            .trigger_get_difference()
            .await
            .expect("slice difference should terminate at recursion cap");

        let state = storage
            .get_updates_state()
            .await
            .expect("updates state should persist");
        assert_eq!(state.pts, 20);
        assert_eq!(state.qts, 3);
        assert_eq!(state.date, 101);
        assert_eq!(state.seq, 6);
        assert!(listener.has_sync_completed_with_iterations(2));
        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiUpdatesGetdifference as i32),
            2,
            "difference loop should stop at configured recursion cap"
        );
    }

    #[tokio::test]
    async fn handle_updates_gap_triggers_difference_and_recovers_hole() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;

        storage
            .create_first_holes(1, 7701, 10)
            .await
            .expect("seed holes for peer");
        let holes_before = storage.get_holes(1, 7701).await.expect("load seed holes");
        assert_eq!(holes_before.len(), 1);
        assert_eq!(holes_before[0].hole_start, 1);
        assert_eq!(holes_before[0].hole_end, 9);

        let rpc_impl = Arc::new(MockRpcTransport::with_response(
            encode_difference_response_with_message(7701, 6, "recovered gap message", 8, 2, 222, 3),
        ));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, UpdatesConfig::default());

        let listener = Arc::new(RecordingListener::default());
        let listener_trait: Arc<dyn UpdateListener> = listener.clone();
        manager.register_listener(listener_trait);

        manager
            .handle_updates(&short_message_update(7701, 1, "baseline", 1, 1, 111))
            .await
            .expect("baseline update should apply");
        manager
            .handle_updates(&short_message_update(7701, 2, "gap update", 3, 1, 112))
            .await
            .expect("gap should trigger difference and recover");

        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiUpdatesGetdifference as i32),
            1,
            "gap update should trigger a single getDifference round"
        );
        assert!(storage
            .message_exists(1, 7701, 6)
            .await
            .expect("difference message should be persisted"));
        assert!(listener.has_new_message(1, 7701, 6));
        assert!(listener.has_sync_completed_with_iterations(1));

        let state = storage
            .get_updates_state()
            .await
            .expect("updates state should be restored by difference");
        assert_eq!(state.pts, 8);
        assert_eq!(state.qts, 2);
        assert_eq!(state.date, 222);
        assert_eq!(state.seq, 3);

        let holes_after = storage
            .get_holes(1, 7701)
            .await
            .expect("load holes after recovery");
        let hole_ranges: Vec<(i64, i64)> = holes_after
            .iter()
            .map(|hole| (hole.hole_start, hole.hole_end))
            .collect();
        assert_eq!(
            hole_ranges,
            vec![(2, 5), (7, 9)],
            "baseline realtime update closes id=1 and getDifference recovery closes recovered id=6",
        );
    }

    #[tokio::test]
    async fn account_seq_recovery_jump_triggers_single_difference_repair() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;

        let rpc_impl = Arc::new(MockRpcTransport::with_response(
            encode_difference_response_with_message(
                7702,
                7,
                "recovered account seq jump",
                2,
                0,
                223,
                129,
            ),
        ));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, UpdatesConfig::default());

        let listener = Arc::new(RecordingListener::default());
        let listener_trait: Arc<dyn UpdateListener> = listener.clone();
        manager.register_listener(listener_trait);

        manager
            .handle_updates(&UkUpdates {
                kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                    updates: vec![],
                    users: vec![],
                    chats: vec![],
                    date: 111,
                    seq: 1,
                })),
            })
            .await
            .expect("baseline account seq should apply");
        manager
            .handle_updates(&UkUpdates {
                kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                    updates: vec![],
                    users: vec![],
                    chats: vec![],
                    date: 112,
                    seq: 128,
                })),
            })
            .await
            .expect("account seq jump should trigger difference repair");

        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiUpdatesGetdifference as i32),
            1,
            "account_seq jump should trigger a single getDifference round"
        );
        assert!(storage
            .message_exists(1, 7702, 7)
            .await
            .expect("difference message should be persisted after account_seq jump"));
        assert!(listener.has_new_message(1, 7702, 7));
        assert!(listener.has_sync_completed_with_iterations(1));

        let state = storage
            .get_updates_state()
            .await
            .expect("updates state should be restored by account_seq difference");
        assert_eq!(state.pts, 2);
        assert_eq!(state.qts, 0);
        assert_eq!(state.date, 223);
        assert_eq!(state.seq, 129);
        assert_eq!(manager.state_snapshot().seq, 129);
    }

    #[tokio::test]
    async fn handle_updates_gap_respects_pending_queue_limit() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;
        let rpc_impl = Arc::new(MockRpcTransport::with_responses(Vec::new()));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl;
        let mut config = UpdatesConfig::default();
        config.max_pending_updates = 2;
        config.reconnect_get_difference = false;
        let manager = UpdatesSyncManager::new(storage, rpc, config);

        manager
            .handle_connection_state_changed(ConnectionState::Disconnected)
            .await
            .expect("set disconnected");
        manager
            .handle_updates(&short_message_update(7702, 1, "baseline", 1, 1, 111))
            .await
            .expect("apply baseline");

        manager
            .handle_updates(&short_message_update(7702, 2, "gap-1", 3, 1, 112))
            .await
            .expect("capture first pending gap");
        manager
            .handle_updates(&short_message_update(7702, 3, "gap-2", 5, 1, 113))
            .await
            .expect("capture second pending gap");
        manager
            .handle_updates(&short_message_update(7702, 4, "gap-3", 7, 1, 114))
            .await
            .expect("capture third pending gap");

        let queue = manager.pending_queue.lock();
        let total_pending = queue.pts_queue.len()
            + queue.qts_queue.len()
            + queue.seq_queue.len()
            + queue
                .channel_queues
                .values()
                .map(std::vec::Vec::len)
                .sum::<usize>();
        assert_eq!(total_pending, 2);
        assert_eq!(queue.pts_queue.len(), 2);
        assert!(queue
            .pts_queue
            .iter()
            .all(|pending| pending.update_type == PendingUpdateType::Pts));
    }

    #[test]
    fn pending_update_from_dialog_state_is_single_step_pts() {
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateDialogState(UpdateDialogStateCtor {
                peer: Some(Peer {
                    kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                        user_id: 42001,
                        app_id: Some(9),
                    })),
                }),
                top_message: 16,
                read_inbox_max: 16,
                read_outbox_max: 0,
                unread_count: 0,
                unread_mentions: 0,
                unread_reactions: 0,
                pts: 18,
                folder_id: 0,
                ttl_period: None,
                has_draft: false,
                pinned_order: 0,
                is_pinned: false,
                is_unread_mark: false,
                notify_mute_until: None,
                updated_at: 0,
            })),
        };

        let pending = super::pending_update_from_uk_update(&update, 44, 100, 200)
            .expect("dialog state should be queued as PTS update");
        assert_eq!(pending.update_type, PendingUpdateType::Pts);
        assert_eq!(pending.sequence_value, 18);
        assert_eq!(pending.pts_count, 1);
        assert_eq!(pending.channel_id, None);
    }

    #[tokio::test]
    async fn handle_too_long_rebuilds_from_difference_and_emits_database_rebuilt() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;

        storage
            .upsert_message(&sample_non_e2e_message(1, 5001, 91))
            .await
            .expect("seed non-e2e message");
        storage
            .upsert_dialog(&sample_dialog(1, 5001, 91, 1_700_000_111))
            .await
            .expect("seed stale dialog");
        storage
            .create_first_holes(1, 5001, 91)
            .await
            .expect("seed holes");
        storage
            .save_channel_pts(7301, 17)
            .await
            .expect("seed channel pts");
        assert!(storage
            .message_exists(1, 5001, 91)
            .await
            .expect("seed message exists"));
        assert!(storage.has_holes(1, 5001).await.expect("seed holes exists"));

        let rpc_impl = Arc::new(MockRpcTransport::with_response(
            encode_difference_response_with_message(9901, 1001, "rebuild message", 40, 8, 150, 10),
        ));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, UpdatesConfig::default());

        let listener = Arc::new(RecordingListener::default());
        let listener_trait: Arc<dyn UpdateListener> = listener.clone();
        manager.register_listener(listener_trait);

        manager
            .handle_too_long()
            .await
            .expect("too long rebuild should succeed");

        assert!(!storage
            .message_exists(1, 5001, 91)
            .await
            .expect("old message should be cleaned"));
        assert!(storage
            .get_dialog(1, 5001)
            .await
            .expect("old dialog lookup should succeed")
            .is_none());
        assert!(storage
            .message_exists(1, 9901, 1001)
            .await
            .expect("difference message should be restored"));
        let dialogs = storage
            .get_dialogs(0, 50, 0)
            .await
            .expect("restored dialog list");
        assert_eq!(dialogs.len(), 1);
        assert_eq!(dialogs[0].peer_type, 1);
        assert_eq!(dialogs[0].peer_id, 9901);
        assert_eq!(dialogs[0].top_message, 1001);
        assert!(listener.has_dialog_updated(1, 9901, 1001));
        assert!(!storage
            .has_holes(1, 5001)
            .await
            .expect("holes should be cleaned"));
        assert_eq!(
            storage
                .get_channel_pts(7301)
                .await
                .expect("channel pts read"),
            0,
            "too long cleanup should clear channel pts cache"
        );
        assert!(listener.has_database_rebuilt());
        assert!(listener.has_history_invalidated("updates_too_long_rebuild"));
        assert!(listener.has_sync_completed_with_iterations(1));
        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiUpdatesGetdifference as i32),
            1
        );
    }

    #[tokio::test]
    async fn handle_updates_too_long_rebuilds_and_notifies_recovery_listener() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;

        storage
            .upsert_message(&sample_non_e2e_message(1, 5002, 92))
            .await
            .expect("seed stale message");
        storage
            .create_first_holes(1, 5002, 92)
            .await
            .expect("seed stale holes");
        assert!(storage
            .message_exists(1, 5002, 92)
            .await
            .expect("stale message exists before tooLong"));
        assert!(storage
            .has_holes(1, 5002)
            .await
            .expect("stale holes exist before tooLong"));

        let rpc_impl = Arc::new(MockRpcTransport::with_response(
            encode_difference_response_with_message(
                9902,
                1002,
                "push tooLong rebuild message",
                41,
                8,
                151,
                10,
            ),
        ));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, UpdatesConfig::default());

        let listener = Arc::new(RecordingListener::default());
        let listener_trait: Arc<dyn UpdateListener> = listener.clone();
        manager.register_listener(listener_trait);

        manager
            .handle_updates(&UkUpdates {
                kind: Some(uk_updates::Kind::UpdatesTooLong(UpdatesTooLongCtor {})),
            })
            .await
            .expect("updatesTooLong push should rebuild from difference");

        assert!(!storage
            .message_exists(1, 5002, 92)
            .await
            .expect("stale message should be cleaned"));
        assert!(!storage
            .has_holes(1, 5002)
            .await
            .expect("stale holes should be cleaned"));
        assert!(storage
            .message_exists(1, 9902, 1002)
            .await
            .expect("difference message should be restored"));
        assert!(listener.has_history_invalidated("updates_too_long_rebuild"));
        assert!(listener.has_database_rebuilt());
        assert!(listener.has_sync_completed_with_iterations(1));
        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiUpdatesGetdifference as i32),
            1
        );
    }

    #[tokio::test]
    async fn trigger_get_difference_too_long_rebuilds_and_notifies_recovery_listener() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;

        storage
            .upsert_message(&sample_non_e2e_message(1, 5003, 93))
            .await
            .expect("seed stale message");
        storage
            .create_first_holes(1, 5003, 93)
            .await
            .expect("seed stale holes");
        assert!(storage
            .message_exists(1, 5003, 93)
            .await
            .expect("stale message exists before differenceTooLong"));
        assert!(storage
            .has_holes(1, 5003)
            .await
            .expect("stale holes exist before differenceTooLong"));

        let rpc_impl = Arc::new(MockRpcTransport::with_responses(vec![
            encode_difference_too_long_response(42),
            encode_difference_response_with_message(
                9903,
                1003,
                "difference tooLong rebuild message",
                42,
                8,
                152,
                10,
            ),
        ]));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, UpdatesConfig::default());

        let listener = Arc::new(RecordingListener::default());
        let listener_trait: Arc<dyn UpdateListener> = listener.clone();
        manager.register_listener(listener_trait);

        let summary = manager
            .trigger_get_difference_with_summary()
            .await
            .expect("differenceTooLong response should rebuild and retry");

        assert_eq!(summary.iterations, 2);
        assert_eq!(summary.new_messages_applied, 1);
        assert!(!storage
            .message_exists(1, 5003, 93)
            .await
            .expect("stale message should be cleaned"));
        assert!(!storage
            .has_holes(1, 5003)
            .await
            .expect("stale holes should be cleaned"));
        assert!(storage
            .message_exists(1, 9903, 1003)
            .await
            .expect("retry difference message should be restored"));
        assert!(listener.has_history_invalidated("updates_too_long_rebuild"));
        assert!(listener.has_database_rebuilt());
        assert!(listener.has_sync_completed_with_iterations(2));
        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiUpdatesGetdifference as i32),
            2
        );
    }

    #[tokio::test]
    async fn trigger_get_difference_when_disconnected_sets_need_flag_without_rpc() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;
        let rpc_impl = Arc::new(MockRpcTransport::with_responses(Vec::new()));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
        let manager = UpdatesSyncManager::new(storage, rpc, UpdatesConfig::default());

        manager
            .handle_connection_state_changed(ConnectionState::Disconnected)
            .await
            .expect("set disconnected");

        manager
            .trigger_get_difference()
            .await
            .expect("trigger should be deferred while disconnected");

        assert!(manager.needs_get_difference());
        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiUpdatesGetdifference as i32),
            0
        );
    }

    #[tokio::test]
    async fn authenticated_state_consumes_need_get_diff_and_triggers_difference() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;

        storage
            .create_first_holes(1, 9101, 91)
            .await
            .expect("seed offline history hole");
        let holes_before = storage
            .get_holes(1, 9101)
            .await
            .expect("load seeded offline holes");
        assert_eq!(
            holes_before
                .iter()
                .map(|hole| (hole.hole_start, hole.hole_end))
                .collect::<Vec<_>>(),
            vec![(1, 90)]
        );

        let rpc_impl = Arc::new(MockRpcTransport::with_response(
            encode_difference_response_with_message(9101, 41, "auth resumed diff", 51, 5, 333, 21),
        ));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl.clone();
        let mut config = UpdatesConfig::default();
        config.reconnect_get_difference = false;
        let manager = UpdatesSyncManager::new(storage.clone(), rpc, config);

        let listener = Arc::new(RecordingListener::default());
        let listener_trait: Arc<dyn UpdateListener> = listener.clone();
        manager.register_listener(listener_trait);

        manager
            .handle_connection_state_changed(ConnectionState::Disconnected)
            .await
            .expect("set disconnected");
        assert!(manager.needs_get_difference());

        manager
            .handle_connection_state_changed(ConnectionState::Authenticated)
            .await
            .expect("authenticated should trigger deferred difference");

        assert!(!manager.needs_get_difference());
        assert!(listener.has_connection_state(ConnectionState::Disconnected));
        assert!(listener.has_connection_state(ConnectionState::Authenticated));
        assert!(storage
            .message_exists(1, 9101, 41)
            .await
            .expect("deferred difference message should be persisted"));
        assert!(listener.has_new_message(1, 9101, 41));
        assert!(listener.has_sync_completed_with_iterations(1));
        let holes_after = storage
            .get_holes(1, 9101)
            .await
            .expect("load holes after authenticated difference");
        assert_eq!(
            holes_after
                .iter()
                .map(|hole| (hole.hole_start, hole.hole_end))
                .collect::<Vec<_>>(),
            vec![(1, 40), (42, 90)],
            "offline getDifference recovery should close the recovered message id"
        );
        assert_eq!(
            rpc_impl.method_call_count(ApiMethodId::ApiUpdatesGetdifference as i32),
            1
        );
    }

    #[tokio::test]
    async fn handle_updates_update_message_id_consumes_pending_random_id_mapping() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;
        let rpc: Arc<dyn SessionRpcTransport> =
            Arc::new(MockRpcTransport::with_responses(Vec::new()));
        let manager = UpdatesSyncManager::new(storage, rpc, UpdatesConfig::default());

        manager.register_pending_random_id(42_001, 9001);
        assert_eq!(manager.pending_random_id_count(), 1);

        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![UkUpdate {
                    kind: Some(uk_update::Kind::UpdateMessageId(UpdateMessageIdCtor {
                        id: 501,
                        random_id: 42_001,
                    })),
                }],
                users: vec![],
                chats: vec![],
                date: 1_700_120_001,
                seq: 1,
            })),
        };
        manager
            .handle_updates(&updates)
            .await
            .expect("handle updates should succeed");

        assert_eq!(manager.pending_random_id_count(), 0);
    }

    #[tokio::test]
    async fn trigger_get_difference_update_message_id_consumes_pending_random_id_mapping() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;
        let rpc_impl = Arc::new(MockRpcTransport::with_response(
            encode_difference_response_with_message_id_ack(56_002, 10, 1, 120, 2),
        ));
        let rpc: Arc<dyn SessionRpcTransport> = rpc_impl;
        let manager = UpdatesSyncManager::new(storage, rpc, UpdatesConfig::default());

        manager.register_pending_random_id(56_002, 9002);
        assert_eq!(manager.pending_random_id_count(), 1);

        manager
            .trigger_get_difference()
            .await
            .expect("trigger difference should succeed");

        assert_eq!(manager.pending_random_id_count(), 0);
    }

    #[tokio::test]
    async fn initialize_starts_rpc_timeout_checker_when_injected() {
        let dir = tempdir().expect("create temp dir");
        let db_path = dir.path().join("updates.db");
        let storage_impl = Arc::new(
            RusqliteUpdatesStorage::open(db_path.to_str().expect("db path")).expect("open storage"),
        );
        let storage: Arc<dyn UpdatesStorage> = storage_impl;
        storage
            .save_updates_state(&LocalUpdatesState {
                app_id: 0,
                pts: 1,
                qts: 1,
                date: 1,
                seq: 1,
            })
            .await
            .expect("seed non-zero state to skip getState rpc");
        let rpc: Arc<dyn SessionRpcTransport> =
            Arc::new(MockRpcTransport::with_responses(Vec::new()));
        let mut config = UpdatesConfig::default();
        config.reconnect_get_difference = false;
        config.rpc_timeout_check_interval_ms = 10;
        let manager = UpdatesSyncManager::new(storage, rpc, config);

        let checker = Arc::new(CountingTimeoutChecker::default());
        manager.set_rpc_timeout_checker(checker.clone());

        manager.initialize().await.expect("initialize manager");
        tokio::time::sleep(std::time::Duration::from_millis(45)).await;

        assert!(
            checker.tick_count() > 0,
            "timeout checker should be invoked by background timer"
        );
    }
}
