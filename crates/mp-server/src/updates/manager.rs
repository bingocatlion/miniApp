//! Updates 顶层编排器（第一阶段骨架）。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    uk_update, StateEntry, UkUpdate, UkUpdates, UpdateStateCtor, UpdatesChannelDifference,
    UpdatesDifference, UpdatesGetDifferenceRequest, UpdatesState,
};

use crate::messaging::update_state::{
    ChannelStateSnapshot, UpdateSlice, UpdateStateManager, UpdateStateSnapshot,
};
use crate::monitoring::SystemMetrics;
use crate::observability::tracing::{
    current_traceparent, error_type_from_result, normalize_im_status, normalize_push_type,
    UPDATES_WRITE_SPAN,
};
use crate::services::authorization_policy_cache::AuthorizationPolicyCache;
use crate::updates::backends::{
    create_updates_backend_runtime, UpdatesBackendRuntime, UpdatesBackendSelection,
    UpdatesTraitBundle,
};
use crate::updates::cleanup::coordinator::{CleanupCoordinator, CleanupCoordinatorConfig};
use crate::updates::cleanup::executor::{
    RetentionCleanupExecutor, RetentionCleanupTarget, RetentionCursorResolver,
};
use crate::updates::cleanup::scanner::{PtsRetentionCandidateProvider, RetentionCleanupScanner};
use crate::updates::computation::get_channel_difference::compute_get_channel_difference_with_fetcher;
use crate::updates::computation::get_difference::compute_get_difference_with_fetchers;
use crate::updates::computation::get_state::{
    build_get_state_context, build_updates_state_from_computed,
    compute_get_state as compute_get_state_computation, ComputedGetState,
};
use crate::updates::computation::realtime_push::push_realtime as compute_realtime_push;
use crate::updates::computation::{
    build_fetched_slice_fields, build_fetched_slice_fields_with_counts, FetchedSliceFields,
};
use crate::updates::config::{EventBusBackend, UpdatesConfig};
use crate::updates::event_bus::consumer::AuthorizationPolicyCacheInvalidator;
use crate::updates::event_bus::InMemoryBasuEventBus;
use crate::updates::push::external_push_failure_store::ExternalPushFailureStore;
use crate::updates::traits::callbacks::{
    NoopUpdatesCallbackProvider, SharedUpdatesCallbackProvider,
};
use crate::updates::traits::cleanup::CleanupTaskStore;
use crate::updates::traits::counters::QtsCounter;
use crate::updates::traits::delivery_msg_id_map::{
    DeliveryMsgIdMapping, DEFAULT_DELIVERY_MSG_ID_TTL_SECONDS,
};
use crate::updates::traits::event_bus::{UpdatesEventConsumer, UpdatesEventProducer};
use crate::updates::types::{
    CleanupTask, CleanupTaskType, PushNotification, PushType, TaskStatus, UpdateMessage,
    UpdatePartitionKey, UpdatesEvent, UpdatesStorageError, WritePtsResult,
};
use crate::updates::write::channel_writer::{ChannelWriter, SupergroupDispatchMode};
use crate::updates::write::seq_deliverer::SeqDeliverer;
use crate::updates::write::seq_drain::SeqDrainer;
use crate::updates::write::supergroup_member_cache::SupergroupMemberCountCache;
use crate::updates::write::{
    build_write_channel_event, build_write_pts_event, build_write_qts_event,
    delivery_class_for_update, pts_count_for_update, qts_count_for_update, UpdateDeliveryClass,
};

/// L1 设备定向投递写入结果。
/// Key of the transitional L1 ACK map (transport msg_id -> delivery_seq).
type DeliveryMsgIdMapKey = (i64, i64, i64, i64);

#[derive(Debug, Clone)]
pub struct WriteDeviceSeqResult {
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
    pub seq_start: i64,
    pub seq: i64,
    pub packet: UkUpdates,
    pub enqueued_messages: Vec<UpdateMessage>,
}

pub use crate::updates::types::ConfirmDeliveryResult;

#[derive(Clone)]
struct TraitBundleCleanupTarget {
    backend: UpdatesTraitBundle,
}

impl RetentionCleanupTarget for TraitBundleCleanupTarget {
    fn delete_pts_up_to(&self, partition: UpdatePartitionKey, max_pts: i64) -> usize {
        self.backend
            .pts_message_store
            .delete_pts_before(partition, max_pts.saturating_add(1))
            .unwrap_or(0) as usize
    }

    fn delete_pts_created_before(
        &self,
        partition: UpdatePartitionKey,
        cutoff_unix_seconds: i64,
    ) -> usize {
        self.backend
            .pts_message_store
            .delete_pts_created_before(partition, cutoff_unix_seconds)
            .unwrap_or(0) as usize
    }

    fn delete_qts_up_to(&self, partition: UpdatePartitionKey, max_qts: i64) -> usize {
        self.backend
            .qts_message_store
            .delete_qts_before(partition, max_qts.saturating_add(1))
            .unwrap_or(0) as usize
    }

    fn update_deleted_pts(&self, partition: UpdatePartitionKey, deleted_pts: i64) {
        let _ = self
            .backend
            .pts_counter
            .set_deleted_pts(partition, deleted_pts);
    }

    fn update_deleted_qts(&self, partition: UpdatePartitionKey, deleted_qts: i64) {
        let _ = self
            .backend
            .qts_counter
            .set_deleted_qts(partition, deleted_qts);
    }

    fn delete_seq_queue(&self, partition: UpdatePartitionKey) {
        let _ = self.backend.seq_queue_store.delete_all(partition);
    }

    fn delete_seq_before(&self, partition: UpdatePartitionKey, before_seq: i64) -> usize {
        self.backend
            .seq_queue_store
            .delete_before(partition, before_seq)
            .unwrap_or(0) as usize
    }

    fn clear_push_progress(&self, partition: UpdatePartitionKey) {
        let _ = self.backend.device_push_progress.delete_progress(partition);
    }

    fn delete_all_pts(&self, partition: UpdatePartitionKey) -> usize {
        self.backend
            .pts_message_store
            .delete_all_pts(partition)
            .unwrap_or(0) as usize
    }

    fn delete_all_qts(&self, partition: UpdatePartitionKey) -> usize {
        self.backend
            .qts_message_store
            .delete_all_qts(partition)
            .unwrap_or(0) as usize
    }

    fn delete_all_channel_messages(&self, partition: UpdatePartitionKey) -> usize {
        self.backend
            .channel_message_store
            .delete_all_channel(partition)
            .unwrap_or(0) as usize
    }

    fn delete_channel_before(&self, partition: UpdatePartitionKey, before_pts: i64) -> usize {
        self.backend
            .channel_message_store
            .delete_channel_before(partition, before_pts)
            .unwrap_or(0) as usize
    }
}

#[derive(Clone)]
struct TraitBundleRetentionCursorResolver {
    backend: UpdatesTraitBundle,
}

impl RetentionCursorResolver for TraitBundleRetentionCursorResolver {
    fn resolve_cutoff(&self, partition: UpdatePartitionKey) -> Option<(i64, i64)> {
        let deleted_pts = self
            .backend
            .pts_counter
            .get_deleted_pts(partition)
            .unwrap_or(0);
        let deleted_qts = self
            .backend
            .qts_counter
            .get_deleted_qts(partition)
            .unwrap_or(0);
        Some((deleted_pts, deleted_qts))
    }
}

/// Updates 管理器。
///
/// 当前实现先桥接既有 `UpdateStateManager`，用于逐步迁移
/// `updates_handlers` 到新模块。
///
/// 路由策略：
/// - 当 `new_backend` 为 `Some` 时，读写通过 trait 对象路由到 Diesel 等后端。
/// - 否则通过 `legacy_state` 走旧路径。
/// - `cleanup_task_store` 和 `qts_confirmed_tracker` 始终可用（与路由策略无关）。
#[derive(Clone)]
pub struct UpdatesManager {
    legacy_state: Arc<UpdateStateManager>,
    config: UpdatesConfig,
    runtime: UpdatesBackendRuntime,

    // Native stores that do not implement the full Updates trait bundle are
    // injected explicitly by the protocol-server database assembly.
    external_push_failure_store_override:
        Arc<parking_lot::RwLock<Option<Arc<dyn ExternalPushFailureStore>>>>,

    // 新后端 trait 对象集合（Some = 使用新路径）
    new_backend: Option<UpdatesTraitBundle>,
    // 清理任务存储（trait 对象 → 从 runtime 提取或回退到 Memory）
    cleanup_task_store: Arc<dyn CleanupTaskStore>,
    // QTS 确认状态跟踪（confirmed_qts/deleted_qts，从 trait bundle 提取）
    qts_confirmed_tracker: Arc<dyn QtsCounter>,
    // 过渡期 L1 ACK 映射：transport msg_id -> delivery_seq。
    delivery_msg_id_map:
        Arc<parking_lot::RwLock<HashMap<DeliveryMsgIdMapKey, DeliveryMsgIdMapping>>>,

    callback_provider: Arc<parking_lot::RwLock<SharedUpdatesCallbackProvider>>,
    system_metrics: Arc<parking_lot::RwLock<Option<Arc<SystemMetrics>>>>,
    supergroup_member_cache: SupergroupMemberCountCache,
    authorization_policy_cache: Arc<AuthorizationPolicyCache>,
}

impl UpdatesManager {
    /// 使用配置创建管理器（自动创建内存 legacy 状态管理器）。
    pub fn from_config(config: UpdatesConfig) -> Self {
        Self::with_config(Arc::new(UpdateStateManager::new()), config)
    }

    /// 使用默认配置从旧状态管理器创建管理器。
    pub fn from_legacy_state(legacy_state: Arc<UpdateStateManager>) -> Self {
        Self::with_config(legacy_state, UpdatesConfig::default())
    }

    /// In-memory manager on the legacy update path (no storage trait bundle) that never reads the environment
    /// (`DATABASE_URL`, `UPDATES_*`): for unit tests and in-process tools (AB-H-26). Production builds its manager
    /// with [`UpdatesConfig::from_env`] instead.
    pub fn in_memory_legacy(legacy_state: Arc<UpdateStateManager>) -> Self {
        let config = UpdatesConfig {
            storage_backend: crate::updates::config::UpdatesStorageBackend::Memory,
            ..UpdatesConfig::default()
        };
        let runtime = create_updates_backend_runtime(config.clone());
        tracing::debug!(target: "updates.manager", "in-memory legacy updates manager (environment not read)");
        Self {
            legacy_state,
            config,
            runtime,
            external_push_failure_store_override: Arc::new(parking_lot::RwLock::new(None)),
            new_backend: None,
            cleanup_task_store: Arc::new(
                crate::updates::backends::memory::MemoryCleanupTaskStore::default(),
            ),
            qts_confirmed_tracker: Arc::new(
                crate::updates::backends::memory::MemoryQtsCounter::default(),
            ),
            delivery_msg_id_map: Arc::new(parking_lot::RwLock::new(HashMap::new())),
            callback_provider: Arc::new(parking_lot::RwLock::new(Arc::new(
                NoopUpdatesCallbackProvider,
            ))),
            system_metrics: Arc::new(parking_lot::RwLock::new(None)),
            supergroup_member_cache: SupergroupMemberCountCache::default(),
            authorization_policy_cache: Arc::new(AuthorizationPolicyCache::default()),
        }
    }

    /// 使用显式配置从旧状态管理器创建管理器。
    pub fn with_config(legacy_state: Arc<UpdateStateManager>, config: UpdatesConfig) -> Self {
        let runtime = create_updates_backend_runtime(config.clone());

        // 始终从 runtime 构建 trait bundle（Memory / Diesel 等均在工厂阶段预构建）
        let new_backend = match runtime.build_trait_bundle() {
            Some(bundle) => {
                log::info!(
                    "updates manager: new backend trait bundle initialized (storage={:?})",
                    runtime.selection.storage
                );
                Some(bundle)
            }
            None => {
                log::warn!("updates manager: failed to build trait bundle, using legacy path");
                None
            }
        };

        // 从 trait bundle 提取 cleanup_task_store 和 qts_confirmed_tracker，回退到 Memory
        let cleanup_task_store = new_backend
            .as_ref()
            .map(|b| Arc::clone(&b.cleanup_task_store))
            .unwrap_or_else(|| {
                Arc::new(crate::updates::backends::memory::MemoryCleanupTaskStore::default())
            });
        let qts_confirmed_tracker: Arc<dyn QtsCounter> = new_backend
            .as_ref()
            .map(|b| Arc::clone(&b.qts_counter))
            .unwrap_or_else(|| {
                Arc::new(crate::updates::backends::memory::MemoryQtsCounter::default())
            });

        Self {
            legacy_state,
            config,
            runtime,
            external_push_failure_store_override: Arc::new(parking_lot::RwLock::new(None)),
            new_backend,
            cleanup_task_store,
            qts_confirmed_tracker,
            delivery_msg_id_map: Arc::new(parking_lot::RwLock::new(HashMap::new())),
            callback_provider: Arc::new(parking_lot::RwLock::new(Arc::new(
                NoopUpdatesCallbackProvider,
            ))),
            system_metrics: Arc::new(parking_lot::RwLock::new(None)),
            supergroup_member_cache: SupergroupMemberCountCache::default(),
            authorization_policy_cache: Arc::new(AuthorizationPolicyCache::default()),
        }
    }

    /// 使用外部共享 trait 后端创建管理器。
    ///
    /// 该入口用于同一进程内显式注入 shared DB / shared backend 句柄：
    /// writer consumer 和 reader manager 可以复用同一组 trait 对象，验证跨节点
    /// 写入后另一个节点的 `getDifference` 是否能从共享后端读取到相同水位与消息。
    pub fn with_shared_backend(
        legacy_state: Arc<UpdateStateManager>,
        config: UpdatesConfig,
        backend: UpdatesTraitBundle,
    ) -> Self {
        let runtime = create_updates_backend_runtime(config.clone());
        let cleanup_task_store = Arc::clone(&backend.cleanup_task_store);
        let qts_confirmed_tracker: Arc<dyn QtsCounter> = Arc::clone(&backend.qts_counter);

        Self {
            legacy_state,
            config,
            runtime,
            external_push_failure_store_override: Arc::new(parking_lot::RwLock::new(None)),
            new_backend: Some(backend),
            cleanup_task_store,
            qts_confirmed_tracker,
            delivery_msg_id_map: Arc::new(parking_lot::RwLock::new(HashMap::new())),
            callback_provider: Arc::new(parking_lot::RwLock::new(Arc::new(
                NoopUpdatesCallbackProvider,
            ))),
            system_metrics: Arc::new(parking_lot::RwLock::new(None)),
            supergroup_member_cache: SupergroupMemberCountCache::default(),
            authorization_policy_cache: Arc::new(AuthorizationPolicyCache::default()),
        }
    }

    /// 注入 backend 回调提供者（unread/device_ids 等）。
    pub fn set_callback_provider(&self, provider: SharedUpdatesCallbackProvider) {
        *self.callback_provider.write() = provider;
    }

    /// 注入系统监控指标。
    pub fn set_system_metrics(&self, system_metrics: Arc<SystemMetrics>) {
        *self.system_metrics.write() = Some(system_metrics);
        self.refresh_cleanup_pending_queue_metric();
        self.refresh_updates_backlog_metric();
    }

    /// Return the node-local authorization-policy cache shared by consumers.
    pub fn authorization_policy_cache(&self) -> Arc<AuthorizationPolicyCache> {
        Arc::clone(&self.authorization_policy_cache)
    }

    /// 测试专用：创建强制走 new_backend 路径的管理器（使用 Memory trait 对象）。
    #[cfg(test)]
    pub(crate) fn with_new_backend_forced(legacy_state: Arc<UpdateStateManager>) -> Self {
        let config = UpdatesConfig {
            storage_backend: crate::updates::config::UpdatesStorageBackend::Memory,
            ..UpdatesConfig::default()
        };
        let runtime = create_updates_backend_runtime(config.clone());
        let bundle = runtime
            .build_trait_bundle()
            .expect("memory trait bundle must succeed");
        let cleanup_task_store = Arc::clone(&bundle.cleanup_task_store);
        let qts_confirmed_tracker: Arc<dyn QtsCounter> = Arc::clone(&bundle.qts_counter);
        Self {
            legacy_state,
            config,
            runtime,
            external_push_failure_store_override: Arc::new(parking_lot::RwLock::new(None)),
            new_backend: Some(bundle),
            cleanup_task_store,
            qts_confirmed_tracker,
            delivery_msg_id_map: Arc::new(parking_lot::RwLock::new(HashMap::new())),
            callback_provider: Arc::new(parking_lot::RwLock::new(Arc::new(
                NoopUpdatesCallbackProvider,
            ))),
            system_metrics: Arc::new(parking_lot::RwLock::new(None)),
            supergroup_member_cache: SupergroupMemberCountCache::default(),
            authorization_policy_cache: Arc::new(AuthorizationPolicyCache::default()),
        }
    }

    /// 测试专用：创建强制走 legacy 路径的管理器。
    #[cfg(test)]
    pub(crate) fn with_legacy_backend_forced(legacy_state: Arc<UpdateStateManager>) -> Self {
        let config = UpdatesConfig::default();
        let runtime = create_updates_backend_runtime(config.clone());
        Self {
            legacy_state,
            config,
            runtime,
            external_push_failure_store_override: Arc::new(parking_lot::RwLock::new(None)),
            new_backend: None,
            cleanup_task_store: Arc::new(
                crate::updates::backends::memory::MemoryCleanupTaskStore::default(),
            ),
            qts_confirmed_tracker: Arc::new(
                crate::updates::backends::memory::MemoryQtsCounter::default(),
            ),
            delivery_msg_id_map: Arc::new(parking_lot::RwLock::new(HashMap::new())),
            callback_provider: Arc::new(parking_lot::RwLock::new(Arc::new(
                NoopUpdatesCallbackProvider,
            ))),
            system_metrics: Arc::new(parking_lot::RwLock::new(None)),
            supergroup_member_cache: SupergroupMemberCountCache::default(),
            authorization_policy_cache: Arc::new(AuthorizationPolicyCache::default()),
        }
    }

    /// 读取 getState 对应的状态快照（app + user + device 维度）。
    pub fn compute_get_state(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
    ) -> UpdateStateSnapshot {
        let computed = self.compute_get_state_computed(app_id, user_id, device_id);
        UpdateStateSnapshot {
            pts: computed.state.pts,
            qts: computed.state.qts,
            seq: computed.state.seq,
            date: computed.state.date as i64,
        }
    }

    /// 读取 getState 协议态（含 unread_count）。
    pub fn compute_get_state_protocol(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
    ) -> UpdatesState {
        let computed = self.compute_get_state_computed(app_id, user_id, device_id);
        build_updates_state_from_computed(computed)
    }

    /// 读取 app+user 对应的设备 ID 列表（来源于 backend 回调）。
    pub fn user_device_ids_for_app_user(&self, app_id: i64, user_id: i64) -> Vec<i64> {
        let app_id = normalize_app_id(app_id);
        self.callback_provider
            .read()
            .user_device_ids(app_id, user_id)
    }

    fn compute_get_state_computed(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
    ) -> ComputedGetState {
        let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
        let snapshot = if let Some(backend) = &self.new_backend {
            let key = UpdatePartitionKey::User { app_id, user_id };
            let pts = backend.pts_counter.current_pts(key).unwrap_or(0);
            let key = UpdatePartitionKey::User { app_id, user_id };
            let seq = backend
                .account_seq_counter
                .current_account_seq(key)
                .unwrap_or(0);
            let key = UpdatePartitionKey::Device {
                app_id,
                user_id,
                device_id,
            };
            let qts = backend.qts_counter.current_qts(key).unwrap_or(0);
            UpdateStateSnapshot {
                pts,
                qts,
                seq,
                date: current_unix_timestamp_seconds(),
            }
        } else {
            self.legacy_state
                .get_state_for_app_user_device(app_id, user_id, device_id)
                .unwrap_or_default()
        };
        let callback_provider = self.callback_provider.read().clone();
        compute_get_state_computation(
            build_get_state_context(app_id, user_id, device_id),
            snapshot,
            |context| callback_provider.unread_count(context.app_id, context.user_id),
        )
    }

    /// 分配 app+user 维度状态（PTS/SEQ/date）。
    ///
    /// Logs and returns pts/seq 0 when a counter fails (callers then let `write_pts_update` allocate). The send
    /// path uses [`Self::try_next_user_state_for_app`], which returns the error instead.
    pub fn next_user_state_for_app(&self, app_id: i64, user_id: i64) -> UpdateStateSnapshot {
        self.try_next_user_state_for_app(app_id, user_id)
            .unwrap_or_else(|e| {
                tracing::error!(target: "updates.manager", app_id, user_id, "next_user_state_for_app failed: {e}");
                UpdateStateSnapshot { pts: 0, qts: 0, seq: 0, date: current_unix_timestamp_seconds() }
            })
    }

    /// Allocates the app+user pts/seq/date, returning a counter failure instead of hiding it (AB-H-23).
    pub fn try_next_user_state_for_app(
        &self,
        app_id: i64,
        user_id: i64,
    ) -> Result<UpdateStateSnapshot, UpdatesStorageError> {
        let app_id = normalize_app_id(app_id);
        let state = if let Some(backend) = &self.new_backend {
            let key = UpdatePartitionKey::User { app_id, user_id };
            let pts = backend.pts_counter.next_pts(key)?;
            let seq = backend.account_seq_counter.next_account_seq(key)?;
            UpdateStateSnapshot {
                pts,
                qts: 0,
                seq,
                date: current_unix_timestamp_seconds(),
            }
        } else {
            self.legacy_state.next_state_for_user(user_id)
        };
        tracing::debug!(target: "updates.manager", app_id, user_id, pts = state.pts, seq = state.seq, "user state allocated");
        Ok(state)
    }

    /// True when a message send can allocate pts and write its updates inside the message's PostgreSQL
    /// transaction: Diesel updates storage, counters that follow storage (no cache in front) and synchronous writes.
    pub fn transactional_send_supported(&self) -> bool {
        self.new_backend.is_some()
            && self.runtime.selection.storage
                == crate::updates::backends::UpdatesStorageRuntime::Diesel
            && self.runtime.selection.counter_runtime
                == crate::updates::backends::UpdatesCounterRuntime::FollowStorage
            && !self.should_route_write_event_async()
    }

    /// 分配默认 app + user 维度状态（PTS/SEQ/date）。
    pub fn next_user_state(&self, user_id: i64) -> UpdateStateSnapshot {
        self.next_user_state_for_app(local_default_app_id(), user_id)
    }

    /// 记录用户维度更新（PTS 队列）。
    pub fn record_user_update(&self, user_id: i64, pts: i64, update: UkUpdate) {
        let app_id = local_default_app_id();
        self.record_user_update_for_app_device(app_id, user_id, 0, pts, 0, update);
    }

    /// 记录用户维度更新（带 app/device/seq 元数据）。
    pub fn record_user_update_for_app_device(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        pts: i64,
        seq: i64,
        update: UkUpdate,
    ) {
        let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
        match delivery_class_for_update(&update) {
            UpdateDeliveryClass::RealtimeOnly => {}
            UpdateDeliveryClass::Unknown => {
                tracing::error!(
                    target: "updates.manager",
                    app_id,
                    user_id,
                    device_id,
                    "record_user_update_for_app_device rejected unclassified update kind"
                );
                return;
            }
            UpdateDeliveryClass::AccountPts => {}
            rejected_class => {
                tracing::error!(
                    target: "updates.manager",
                    app_id,
                    user_id,
                    device_id,
                    ?rejected_class,
                    "record_user_update_for_app_device rejected update class for user PTS entry"
                );
                return;
            }
        }
        if delivery_class_for_update(&update) == UpdateDeliveryClass::RealtimeOnly {
            tracing::error!(
                target: "updates.manager",
                app_id,
                user_id,
                device_id,
                "record_user_update_for_app_device rejected realtime-only update; use explicit realtime push entrypoint"
            );
            return;
        }
        self.record_updates_pts_write_metric();
        self.record_updates_pts_advance_count_metric(pts_count_for_update(&update).max(0) as u64);
        let mut event = build_write_pts_event(app_id, user_id, device_id, pts, seq, update.clone());
        if let UpdatesEvent::WritePts(message) = &mut event {
            message.account_seq = None;
        }
        let force_sync_visible = Self::requires_immediate_difference_visibility(&update);
        if self.should_route_write_event_async() {
            if force_sync_visible {
                if let UpdatesEvent::WritePts(message) = &event {
                    if let Err(e) = self.append_pts_message_for_sync_visibility(message) {
                        if Self::is_delete_message_update(&update) {
                            self.record_im_dialog_delete_update_sync_visibility_write_failed_metric();
                        }
                        tracing::error!(
                            target: "updates.manager",
                            "append_pts_message failed for sync visibility: {e}"
                        );
                    }
                } else {
                    self.legacy_state
                        .record_update(user_id, pts, update.clone());
                }
                tracing::debug!(
                    target: "updates.manager",
                    app_id,
                    user_id,
                    device_id,
                    pts,
                    seq,
                    "record_user_update_for_app_device routed async + forced sync visibility write"
                );
            } else {
                tracing::debug!(
                    target: "updates.manager",
                    app_id,
                    user_id,
                    device_id,
                    pts,
                    seq,
                    "record_user_update_for_app_device routed to async write event path"
                );
            }
        } else if let Some(backend) = &self.new_backend {
            let key = UpdatePartitionKey::User { app_id, user_id };
            let pts_count = pts_count_for_update(&update);
            if pts_count > 0 {
                let message = match build_write_pts_event(
                    app_id,
                    user_id,
                    device_id,
                    pts,
                    seq,
                    update.clone(),
                ) {
                    UpdatesEvent::WritePts(message) => message,
                    _ => unreachable!("build_write_pts_event must return WritePts"),
                };
                if let Err(e) = backend.pts_message_store.append_pts_message(key, message) {
                    if Self::is_delete_message_update(&update) {
                        self.record_im_dialog_delete_update_write_failed_metric();
                    }
                    tracing::error!(target: "updates.manager", "append_pts_message failed: {e}");
                }
            }
        } else {
            self.legacy_state.record_update(user_id, pts, update);
        }
        self.enqueue_l2_retention_cleanup_if_needed(
            UpdatePartitionKey::User { app_id, user_id },
            Some(pts),
            None,
        );
        self.publish_event_best_effort(event);
        tracing::debug!(
            target: "updates.manager",
            app_id,
            user_id,
            device_id,
            pts,
            seq,
            "record_user_update_for_app_device finished"
        );
    }

    fn append_pts_message_for_sync_visibility(
        &self,
        message: &UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        if message.pts_count <= 0 {
            return Ok(());
        }
        if let Some(backend) = &self.new_backend {
            let key = UpdatePartitionKey::User {
                app_id: message.app_id,
                user_id: message.user_id,
            };
            backend.pts_counter.advance_pts_to(key, message.pts)?;
            backend
                .pts_message_store
                .append_pts_message(key, message.clone())?;
            if let Some(event_id) = message.event_id.as_deref() {
                let expires_at = current_unix_timestamp_seconds() + 7 * 24 * 60 * 60;
                backend
                    .event_dedup_store
                    .claim_event(event_id, expires_at)?;
            }
        } else {
            self.legacy_state
                .record_update(message.user_id, message.pts, message.update.clone());
        }
        Ok(())
    }

    /// 统一 PTS 写入入口（用于消息发送路径）。
    ///
    /// Logs a storage failure and returns the requested pts/seq; callers that must not hide failures use
    /// [`Self::try_write_pts_update`].
    pub fn write_pts_update(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        pts: i64,
        seq: i64,
        update: UkUpdate,
    ) -> WritePtsResult {
        self.try_write_pts_update(app_id, user_id, device_id, pts, seq, update)
            .unwrap_or_else(|e| {
                tracing::error!(target: "updates.manager", app_id, user_id, "write_pts_update failed: {e}");
                let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
                WritePtsResult { app_id, user_id, device_id, pts, seq }
            })
    }

    /// Writes one account pts update and publishes its push; the first storage or publish failure is returned
    /// (AB-H-23). Updates without a pts (`pts_count == 0`) and the legacy backend go through
    /// `record_user_update_for_app_device` as before.
    pub fn try_write_pts_update(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        pts: i64,
        seq: i64,
        update: UkUpdate,
    ) -> Result<WritePtsResult, UpdatesStorageError> {
        let span = tracing::info_span!(
            UPDATES_WRITE_SPAN,
            delivery.stage = "updates",
            update.type = "pts",
            push.type = "pts_update",
            status = tracing::field::Empty,
            error.type = tracing::field::Empty
        );
        let _span_guard = span.enter();
        let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
        if let Some(backend) = &self.new_backend {
            let key = UpdatePartitionKey::User { app_id, user_id };
            let pts_count = pts_count_for_update(&update);
            if pts_count > 0 {
                let result = (|| {
                    let allocated_pts = if pts > 0 {
                        backend.pts_counter.advance_pts_to(key, pts)?;
                        pts
                    } else {
                        backend.pts_counter.advance_pts(key, pts_count)?
                    };
                    let account_seq = if seq > 0 {
                        seq
                    } else {
                        backend.account_seq_counter.next_account_seq(key)?
                    };
                    let message = match build_write_pts_event(
                        app_id,
                        user_id,
                        device_id,
                        allocated_pts,
                        account_seq,
                        update.clone(),
                    ) {
                        UpdatesEvent::WritePts(message) => message,
                        _ => unreachable!("build_write_pts_event must return WritePts"),
                    };
                    backend
                        .pts_message_store
                        .append_pts_message(key, message.clone())?;
                    self.publish_pts_push(&message)?;
                    Ok(WritePtsResult {
                        app_id,
                        user_id,
                        device_id,
                        pts: allocated_pts,
                        seq: account_seq,
                    })
                })();
                span.record(
                    "status",
                    tracing::field::display(normalize_im_status(if result.is_ok() {
                        "ok"
                    } else {
                        "error"
                    })),
                );
                span.record(
                    "push.type",
                    tracing::field::display(normalize_push_type(PushType::PtsUpdate)),
                );
                span.record(
                    "error.type",
                    tracing::field::display(error_type_from_result(&result)),
                );
                return result;
            }
        }
        self.record_user_update_for_app_device(app_id, user_id, device_id, pts, seq, update);
        span.record(
            "status",
            tracing::field::display(normalize_im_status("queued")),
        );
        span.record("error.type", tracing::field::display("none"));
        Ok(WritePtsResult {
            app_id,
            user_id,
            device_id,
            pts,
            seq,
        })
    }

    /// Publishes the online push of an account pts update that is already stored, and queues its retention
    /// cleanup. The transactional send path calls it after commit, so a rolled-back send never pushes.
    pub fn publish_pts_push(&self, message: &UpdateMessage) -> Result<(), UpdatesStorageError> {
        let key = UpdatePartitionKey::User {
            app_id: message.app_id,
            user_id: message.user_id,
        };
        if let Some(event_producer) = self.event_bus_producer() {
            let notification = PushNotification {
                app_id: message.app_id,
                user_id: message.user_id,
                device_ids: Vec::new(),
                push_type: PushType::PtsUpdate,
                update_message: Some(message.clone()),
                seq: message.account_seq,
            };
            let push_event = match current_traceparent() {
                Some(traceparent) => UpdatesEvent::TracedPushNotification {
                    notification,
                    traceparent,
                },
                None => UpdatesEvent::PushNotification(notification),
            };
            event_producer.publish(push_event)?;
        }
        self.enqueue_l2_retention_cleanup_if_needed(key, Some(message.pts), None);
        tracing::debug!(
            target: "updates.manager",
            app_id = message.app_id,
            user_id = message.user_id,
            pts = message.pts,
            "pts push published"
        );
        Ok(())
    }

    /// Broadcasts a committed account SEQ entry to synchronized Wire2 connections.
    pub(crate) fn publish_committed_state(&self, app_id: i64, user_id: i64, entry: StateEntry) {
        tracing::debug!(
            app_id,
            user_id,
            seq = entry.seq,
            "publishing committed SEQ state"
        );
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateState(UpdateStateCtor {
                entry: Some(entry),
            })),
        };
        self.publish_event_best_effort(UpdatesEvent::PushNotification(PushNotification {
            app_id,
            user_id,
            device_ids: Vec::new(),
            push_type: PushType::Realtime,
            update_message: Some(UpdateMessage::with_legacy_defaults(
                app_id, None, user_id, 0, 0, 0, 0, update,
            )),
            seq: None,
        }));
    }

    /// Publishes an update that the transactional send path already committed: a channel-class channel update as
    /// a `WriteChannel` event (plus its retention cleanup; other channel updates publish nothing, as in
    /// `record_channel_update_for_app_device`), an account update with a pts as an online push, and a
    /// pts-less notification (`pts_count == 0`, e.g. `UpdatePtsChanged`) through the regular record path, which
    /// stores nothing for it. Same events as the non-transactional writers, only after commit.
    pub fn publish_committed_update(
        &self,
        message: &UpdateMessage,
    ) -> Result<(), UpdatesStorageError> {
        if let Some(channel_id) = message.channel_id {
            if delivery_class_for_update(&message.update) != UpdateDeliveryClass::ChannelPts {
                tracing::debug!(
                    target: "updates.manager",
                    app_id = message.app_id,
                    channel_id,
                    "committed channel update is not channel-class; nothing to publish"
                );
                return Ok(());
            }
            self.publish_event_best_effort(UpdatesEvent::WriteChannel(message.clone()));
            self.enqueue_channel_retention_cleanup_if_needed(
                UpdatePartitionKey::Channel {
                    app_id: message.app_id,
                    channel_id,
                },
                message.pts,
                true,
            );
            return Ok(());
        }
        if message.pts_count > 0 {
            return self.publish_pts_push(message);
        }
        self.record_user_update_for_app_device(
            message.app_id,
            message.user_id,
            message.device_id,
            message.pts,
            message.seq,
            message.update.clone(),
        );
        Ok(())
    }

    /// Allocates the next channel pts of `(app_id, channel_id)`, returning a counter failure (AB-H-23).
    pub fn try_next_channel_state_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
    ) -> Result<ChannelStateSnapshot, UpdatesStorageError> {
        let app_id = normalize_app_id(app_id);
        let state = if let Some(backend) = &self.new_backend {
            let pts = backend
                .pts_counter
                .next_pts(UpdatePartitionKey::Channel { app_id, channel_id })?;
            ChannelStateSnapshot {
                pts,
                date: current_unix_timestamp_seconds(),
            }
        } else {
            self.legacy_state
                .next_channel_state_for_app(app_id, channel_id)
        };
        tracing::debug!(target: "updates.manager", app_id, channel_id, pts = state.pts, "channel state allocated");
        Ok(state)
    }

    /// L1 单设备定向投递写入入口。
    ///
    /// 该入口只写目标设备 `SeqQueueStore(Device)`，使用 `DeliverySeqCounter`
    /// 分配内部投递序号，不推进协议账户级 `account_seq`。
    pub fn write_device_seq_update(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        date: i64,
        updates: Vec<UkUpdate>,
    ) -> Result<WriteDeviceSeqResult, UpdatesStorageError> {
        let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
        let backend = self.new_backend.as_ref().ok_or_else(|| {
            UpdatesStorageError::Unavailable(
                "write_device_seq_update requires updates new_backend".to_string(),
            )
        })?;
        let event_producer = self.event_bus_producer().ok_or_else(|| {
            UpdatesStorageError::Unavailable(
                "write_device_seq_update requires updates event bus producer".to_string(),
            )
        })?;
        let deliverer = SeqDeliverer::new(
            Arc::clone(&backend.delivery_seq_counter),
            Arc::clone(&backend.seq_queue_store),
            event_producer,
        );
        let output = deliverer.deliver(app_id, user_id, device_id, date, updates)?;
        self.enqueue_seq_overflow_cleanup_if_needed(
            UpdatePartitionKey::Device {
                app_id,
                user_id,
                device_id,
            },
            output.seq,
        );
        self.record_updates_l1_write_metric(output.enqueued_messages.len() as u64);
        self.refresh_l1_queue_size_metric(UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        });

        Ok(WriteDeviceSeqResult {
            app_id,
            user_id,
            device_id,
            seq_start: output.seq_start,
            seq: output.seq,
            packet: output.packet,
            enqueued_messages: output.enqueued_messages,
        })
    }

    /// 重放 L1 设备定向投递队列中的未确认消息。
    ///
    /// 该入口用于设备上线或 SDK 主动恢复时，从 `SeqQueueStore(Device)` 按
    /// `delivery_seq > after_seq` 非破坏性读取待投递消息。它不会分配新的
    /// `delivery_seq`，也不会推进协议账户级 `account_seq`。
    pub fn replay_device_seq_updates(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        after_seq: i64,
    ) -> Result<Vec<UpdateMessage>, UpdatesStorageError> {
        if after_seq < 0 {
            return Err(UpdatesStorageError::QueryFailed(
                "after_seq must be non-negative".to_string(),
            ));
        }
        let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
        let backend = self.new_backend.as_ref().ok_or_else(|| {
            UpdatesStorageError::Unavailable(
                "replay_device_seq_updates requires updates new_backend".to_string(),
            )
        })?;
        let partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        let drainer = SeqDrainer::new(Arc::clone(&backend.seq_queue_store));
        drainer.on_device_online(partition)?;
        let messages = drainer.drain_pending(partition, after_seq)?;
        self.record_updates_l1_replay_metric(messages.len() as u64);
        self.refresh_l1_queue_size_metric(partition);
        Ok(messages)
    }

    /// 确认 L1 设备定向投递并清理已 ACK 的队列项。
    ///
    /// 正数 ACK 重试时可继续清理游标写入后尚未删除的队列项。
    pub fn confirm_delivery(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        acked_seq: i64,
    ) -> Result<ConfirmDeliveryResult, UpdatesStorageError> {
        if acked_seq < 0 {
            return Err(UpdatesStorageError::QueryFailed(
                "acked_seq must be non-negative".to_string(),
            ));
        }
        let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
        let backend = self.new_backend.as_ref().ok_or_else(|| {
            UpdatesStorageError::Unavailable(
                "confirm_delivery requires updates new_backend".to_string(),
            )
        })?;
        let partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        let confirmed = SeqDrainer::new(Arc::clone(&backend.seq_queue_store)).confirm_delivery(
            backend.device_push_progress.as_ref(),
            partition,
            acked_seq,
        )?;
        if confirmed.last_pushed_seq > confirmed.previous_seq {
            self.record_updates_l1_ack_metric();
        }
        self.refresh_l1_queue_size_metric(partition);

        Ok(ConfirmDeliveryResult {
            app_id,
            user_id,
            device_id,
            acked_seq,
            last_pushed_seq: confirmed.last_pushed_seq,
            deleted_count: confirmed.deleted_count,
        })
    }

    /// 注册 transport `msg_id` 与 L1 `delivery_seq` 的映射。
    ///
    /// 该入口用于后续 `msgs_ack(msg_id)` 精确转换为 L1 ACK。new_backend
    /// 使用共享 store，legacy 路径回退到 manager 本地内存映射。
    pub fn register_delivery_msg_id(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        msg_id: i64,
        delivery_seq: i64,
    ) -> Result<DeliveryMsgIdMapping, UpdatesStorageError> {
        if msg_id <= 0 {
            return Err(UpdatesStorageError::QueryFailed(
                "msg_id must be positive".to_string(),
            ));
        }
        if delivery_seq <= 0 {
            return Err(UpdatesStorageError::QueryFailed(
                "delivery_seq must be positive".to_string(),
            ));
        }
        let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
        let created_at = current_unix_timestamp_seconds();
        let mapping = DeliveryMsgIdMapping {
            app_id,
            user_id,
            device_id,
            msg_id,
            delivery_seq,
            created_at,
            expires_at: created_at.saturating_add(DEFAULT_DELIVERY_MSG_ID_TTL_SECONDS),
        };
        if let Some(backend) = &self.new_backend {
            backend.delivery_msg_id_map_store.put_mapping(mapping)?;
        } else {
            self.delivery_msg_id_map
                .write()
                .insert((app_id, user_id, device_id, msg_id), mapping);
        }
        Ok(mapping)
    }

    /// 使用 transport `msg_id` 确认 L1 设备投递。
    pub fn confirm_delivery_msg_id(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        msg_id: i64,
    ) -> Result<ConfirmDeliveryResult, UpdatesStorageError> {
        if msg_id <= 0 {
            return Err(UpdatesStorageError::QueryFailed(
                "msg_id must be positive".to_string(),
            ));
        }
        let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
        let mapping = if let Some(backend) = &self.new_backend {
            backend
                .delivery_msg_id_map_store
                .get_mapping(app_id, user_id, device_id, msg_id)?
        } else {
            self.delivery_msg_id_map
                .read()
                .get(&(app_id, user_id, device_id, msg_id))
                .copied()
        }
        .ok_or_else(|| {
            UpdatesStorageError::QueryFailed(format!(
                "delivery msg_id mapping not found: app_id={app_id} user_id={user_id} device_id={device_id} msg_id={msg_id}"
            ))
        })?;
        self.confirm_delivery(app_id, user_id, device_id, mapping.delivery_seq)
    }

    /// 发布设备上线事件（用于连接建立后的同步/推送恢复）。
    pub fn publish_device_online_for_app(&self, app_id: i64, user_id: i64, device_id: i64) {
        let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
        tracing::debug!(
            target: "updates.manager",
            app_id,
            user_id,
            device_id,
            "publish device online event"
        );
        self.publish_event_best_effort(UpdatesEvent::DeviceOnline {
            app_id,
            user_id,
            device_id,
        });
        self.record_device_online_metric();
    }

    /// 发布设备离线事件（用于连接断开后的状态收敛）。
    pub fn publish_device_offline_for_app(&self, app_id: i64, user_id: i64, device_id: i64) {
        let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
        tracing::debug!(
            target: "updates.manager",
            app_id,
            user_id,
            device_id,
            "publish device offline event"
        );
        self.publish_event_best_effort(UpdatesEvent::DeviceOffline {
            app_id,
            user_id,
            device_id,
        });
        self.record_device_offline_metric();
    }

    /// 发布设备登出事件（用于显式退出登录后的清理链路）。
    pub fn publish_device_logout_for_app(&self, app_id: i64, user_id: i64, device_id: i64) {
        let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
        tracing::debug!(
            target: "updates.manager",
            app_id,
            user_id,
            device_id,
            "publish device logout event"
        );
        self.publish_event_best_effort(UpdatesEvent::DeviceLogout {
            app_id,
            user_id,
            device_id,
        });
        self.record_device_logout_metric();
    }

    /// 发布管理端用户连接断开事件，用于集群内各节点关闭本地 WebSocket。
    pub fn publish_admin_disconnect_user_connections_for_app(
        &self,
        app_id: i64,
        user_id: i64,
        request_id: String,
        origin_node_id: Option<String>,
    ) {
        let (app_id, _) = normalize_scope_ids(app_id, 0);
        tracing::info!(
            target: "updates.manager",
            app_id,
            user_id,
            request_id = %request_id,
            origin_node_id = ?origin_node_id,
            "publish admin disconnect user connections event"
        );
        self.publish_event_best_effort(UpdatesEvent::AdminDisconnectUserConnections {
            app_id,
            user_id,
            request_id,
            origin_node_id,
        });
    }

    /// Broadcast a precise authorization-session invalidation to every node.
    /// The event is partitioned by app/user but consumers additionally match the
    /// server-issued session UUID before closing any local connection.
    pub fn publish_authorization_session_revoked_for_app(
        &self,
        app_id: i64,
        user_id: i64,
        auth_session_id: String,
        request_id: String,
        origin_node_id: Option<String>,
    ) {
        let (app_id, _) = normalize_scope_ids(app_id, 0);
        self.publish_event_best_effort(UpdatesEvent::AuthorizationSessionRevoked {
            app_id,
            user_id,
            auth_session_id,
            request_id,
            origin_node_id,
        });
    }

    /// Publish a durable authorization-session side effect and propagate a
    /// transport failure to its transactional-outbox dispatcher.
    pub async fn publish_auth_session_outbox_event(
        &self,
        event: UpdatesEvent,
    ) -> Result<(), UpdatesStorageError> {
        if !matches!(self.config.event_bus.backend, EventBusBackend::Basu)
            && self.basu_event_bus().is_some()
        {
            return Err(UpdatesStorageError::Unavailable(
                "authorization-session outbox requested a shared event bus but only the Basu fallback is available"
                    .to_string(),
            ));
        }
        match &self.runtime.event_bus_instance {
            Some(crate::updates::backends::UpdatesEventBusInstance::Basu(bus)) => {
                bus.publish(event)?;
            }
            #[cfg(feature = "mq-nats")]
            Some(crate::updates::backends::UpdatesEventBusInstance::Mq(bus)) => {
                bus.publish_with_broker_ack(event).await?;
            }
            None => {
                return Err(UpdatesStorageError::Unavailable(
                    "authorization-session outbox requires an updates event bus producer"
                        .to_string(),
                ));
            }
        }
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_event_bus_published();
        }
        self.refresh_updates_backlog_metric();
        Ok(())
    }

    /// Publish a durable authorization-policy side effect and require transport ACK.
    pub async fn publish_authorization_policy_outbox_event(
        &self,
        event: UpdatesEvent,
    ) -> Result<(), UpdatesStorageError> {
        if !matches!(self.config.event_bus.backend, EventBusBackend::Basu)
            && self.basu_event_bus().is_some()
        {
            return Err(UpdatesStorageError::Unavailable(
                "authorization-policy outbox requested a shared event bus but only the Basu fallback is available"
                    .to_string(),
            ));
        }
        match &self.runtime.event_bus_instance {
            Some(crate::updates::backends::UpdatesEventBusInstance::Basu(bus)) => {
                bus.publish(event)?;
            }
            #[cfg(feature = "mq-nats")]
            Some(crate::updates::backends::UpdatesEventBusInstance::Mq(bus)) => {
                bus.publish_with_broker_ack(event).await?;
            }
            None => {
                return Err(UpdatesStorageError::Unavailable(
                    "authorization-policy outbox requires an updates event bus producer"
                        .to_string(),
                ));
            }
        }
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_event_bus_published();
        }
        self.refresh_updates_backlog_metric();
        Ok(())
    }

    /// Publish a durable moderation-report side effect.
    ///
    /// The caller is a transactional-outbox dispatcher, so absent transport is
    /// an error rather than a best-effort drop.
    pub async fn publish_moderation_report_outbox_event(
        &self,
        event: UpdatesEvent,
    ) -> Result<(), UpdatesStorageError> {
        // A process-local fallback cannot acknowledge a durable outbox event
        // when deployment explicitly selected a shared transport.
        if !matches!(self.config.event_bus.backend, EventBusBackend::Basu)
            && self.basu_event_bus().is_some()
        {
            return Err(UpdatesStorageError::Unavailable(
                "moderation-report outbox requested a shared event bus but only the Basu fallback is available"
                    .to_string(),
            ));
        }
        match &self.runtime.event_bus_instance {
            Some(crate::updates::backends::UpdatesEventBusInstance::Basu(bus)) => {
                bus.publish(event)?;
            }
            #[cfg(feature = "mq-nats")]
            Some(crate::updates::backends::UpdatesEventBusInstance::Mq(bus)) => {
                bus.publish_with_broker_ack(event).await?;
            }
            None => {
                return Err(UpdatesStorageError::Unavailable(
                    "moderation-report outbox requires an updates event bus producer".to_string(),
                ));
            }
        }
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_event_bus_published();
        }
        self.refresh_updates_backlog_metric();
        Ok(())
    }

    /// 分配频道维度状态（channel pts/date）。
    pub fn next_channel_state(&self, channel_id: i64) -> ChannelStateSnapshot {
        if let Some(backend) = &self.new_backend {
            let app_id = local_default_app_id();
            let key = UpdatePartitionKey::Channel { app_id, channel_id };
            let pts = backend.pts_counter.next_pts(key).unwrap_or(0);
            ChannelStateSnapshot {
                pts,
                date: current_unix_timestamp_seconds(),
            }
        } else {
            self.legacy_state.next_channel_state(channel_id)
        }
    }

    pub fn next_channel_state_for_app(&self, app_id: i64, channel_id: i64) -> ChannelStateSnapshot {
        if app_id <= 0 || channel_id <= 0 {
            return ChannelStateSnapshot {
                pts: 0,
                date: current_unix_timestamp_seconds(),
            };
        }
        if let Some(backend) = &self.new_backend {
            let pts = backend
                .pts_counter
                .next_pts(UpdatePartitionKey::Channel { app_id, channel_id })
                .unwrap_or(0);
            ChannelStateSnapshot {
                pts,
                date: current_unix_timestamp_seconds(),
            }
        } else {
            self.legacy_state
                .next_channel_state_for_app(app_id, channel_id)
        }
    }

    /// 记录频道维度更新（channel pts 队列）。
    pub fn record_channel_update(&self, channel_id: i64, pts: i64, update: UkUpdate) {
        let app_id = local_default_app_id();
        self.record_channel_update_for_app_device(app_id, channel_id, 0, pts, 0, update);
    }

    /// 记录频道维度更新（带 app/device/seq 元数据）。
    pub fn record_channel_update_for_app_device(
        &self,
        app_id: i64,
        channel_id: i64,
        device_id: i64,
        pts: i64,
        seq: i64,
        update: UkUpdate,
    ) {
        let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
        match delivery_class_for_update(&update) {
            UpdateDeliveryClass::ChannelPts => {}
            UpdateDeliveryClass::Unknown if update.kind.is_none() => {}
            rejected_class => {
                tracing::error!(
                    target: "updates.manager",
                    app_id,
                    channel_id,
                    device_id,
                    ?rejected_class,
                    "record_channel_update_for_app_device rejected update class for channel PTS entry"
                );
                return;
            }
        }
        self.record_updates_channel_write_metric();
        self.record_updates_channel_pts_advance_count_metric(
            pts_count_for_update(&update).max(0) as u64
        );
        let event =
            build_write_channel_event(app_id, channel_id, device_id, pts, seq, update.clone());
        let force_sync_visible = Self::requires_immediate_difference_visibility(&update);
        if self.should_route_write_event_async() {
            if force_sync_visible {
                if let Some(backend) = &self.new_backend {
                    let key = UpdatePartitionKey::Channel { app_id, channel_id };
                    let msg = UpdateMessage {
                        app_id,
                        user_id: 0,
                        device_id,
                        pts,
                        qts: 0,
                        seq,
                        channel_id: Some(channel_id),
                        event_id: None,
                        update: update.clone(),

                        pts_count: pts_count_for_update(&update),
                        qts_count: 0,
                        target_device_id: None,
                        account_seq: None,
                        delivery_seq: None,
                    };
                    if let Err(e) = backend
                        .channel_message_store
                        .append_channel_message(key, msg)
                    {
                        if Self::is_delete_message_update(&update) {
                            self.record_im_dialog_delete_update_sync_visibility_write_failed_metric();
                        }
                        tracing::error!(target: "updates.manager", "append_channel_message failed: {e}");
                    }
                } else {
                    self.legacy_state
                        .record_channel_update(channel_id, pts, update.clone());
                }
                tracing::debug!(
                    target: "updates.manager",
                    app_id,
                    channel_id,
                    device_id,
                    pts,
                    seq,
                    "record_channel_update_for_app_device routed async + forced sync visibility write"
                );
            } else {
                tracing::debug!(
                    target: "updates.manager",
                    app_id,
                    channel_id,
                    device_id,
                    pts,
                    seq,
                    "record_channel_update_for_app_device routed to async write event path"
                );
            }
        } else if let Some(backend) = &self.new_backend {
            let key = UpdatePartitionKey::Channel { app_id, channel_id };
            let msg = UpdateMessage {
                app_id,
                user_id: 0,
                device_id,
                pts,
                qts: 0,
                seq,
                channel_id: Some(channel_id),
                event_id: None,
                update: update.clone(),

                pts_count: pts_count_for_update(&update),
                qts_count: 0,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
            };
            if let Err(e) = backend.pts_counter.advance_pts_to(key, pts) {
                tracing::error!(target: "updates.manager", "advance channel pts failed: {e}");
            }
            if let Err(e) = backend
                .channel_message_store
                .append_channel_message(key, msg)
            {
                if Self::is_delete_message_update(&update) {
                    self.record_im_dialog_delete_update_write_failed_metric();
                }
                tracing::error!(target: "updates.manager", "append_channel_message failed: {e}");
            }
        } else {
            self.legacy_state
                .record_channel_update(channel_id, pts, update);
        }
        self.enqueue_channel_retention_cleanup_if_needed(
            UpdatePartitionKey::Channel { app_id, channel_id },
            pts,
            true,
        );
        self.publish_event_best_effort(event);
        tracing::debug!(
            target: "updates.manager",
            app_id,
            channel_id,
            device_id,
            pts,
            seq,
            "record_channel_update_for_app_device finished"
        );
    }

    /// 为已判定不活跃的频道投递 L3 retention cleanup 任务。
    ///
    /// 频道活跃状态由上层频道画像/运维扫描决定；manager 只负责把
    /// inactive 策略转换为幂等 cleanup task。
    pub fn enqueue_inactive_channel_retention_cleanup(
        &self,
        app_id: i64,
        channel_id: i64,
        current_pts: i64,
    ) {
        let app_id = normalize_app_id(app_id);
        self.enqueue_channel_retention_cleanup_if_needed(
            UpdatePartitionKey::Channel { app_id, channel_id },
            current_pts,
            false,
        );
    }

    /// 记录超级群消息更新，根据成员数选择分发模式：
    ///
    /// - `Realtime` (成员 < 2000)：写入每个成员的 user PTS，低延迟实时推送。
    /// - `Channel` (成员 >= 2000)：写入 channel PTS，客户端拉取。
    ///
    /// `member_user_ids` 仅在 Realtime 模式时使用（小群推送到每个用户的 PTS）。
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub fn record_supergroup_update(
        &self,
        app_id: i64,
        supergroup_id: i64,
        device_id: i64,
        member_count: usize,
        member_user_ids: &[i64],
        pts: i64,
        seq: i64,
        update: UkUpdate,
    ) {
        use crate::updates::backends::memory::{MemoryChannelMessageStore, MemoryPtsCounter};

        self.supergroup_member_cache
            .set_member_count(app_id, supergroup_id, member_count as i64);

        let mode = ChannelWriter::<MemoryPtsCounter, MemoryChannelMessageStore>::select_supergroup_dispatch_mode_with_threshold(
            member_count,
            self.config.supergroup_realtime_threshold.max(1) as usize,
        );

        tracing::debug!(
            target: "updates.manager",
            app_id,
            supergroup_id,
            device_id,
            member_count,
            ?mode,
            "record_supergroup_update dispatch decision"
        );

        match mode {
            SupergroupDispatchMode::Realtime => {
                for &user_id in member_user_ids {
                    self.record_user_update_for_app_device(
                        app_id,
                        user_id,
                        device_id,
                        pts,
                        seq,
                        update.clone(),
                    );
                }
            }
            SupergroupDispatchMode::Channel => {
                self.record_channel_update_for_app_device(
                    app_id,
                    supergroup_id,
                    device_id,
                    pts,
                    seq,
                    update,
                );
            }
        }
    }

    /// 查询超级群分发模式（从缓存读取成员数）。
    pub fn supergroup_dispatch_mode(
        &self,
        app_id: i64,
        supergroup_id: i64,
    ) -> SupergroupDispatchMode {
        use crate::updates::backends::memory::{MemoryChannelMessageStore, MemoryPtsCounter};

        let member_count = self
            .supergroup_member_cache
            .get_member_count(app_id, supergroup_id)
            .unwrap_or(0) as usize;
        ChannelWriter::<MemoryPtsCounter, MemoryChannelMessageStore>::select_supergroup_dispatch_mode_with_threshold(
            member_count,
            self.config.supergroup_realtime_threshold.max(1) as usize,
        )
    }

    /// 成员变化事件失效缓存。
    pub fn invalidate_supergroup_cache(&self, app_id: i64, supergroup_id: i64) {
        self.supergroup_member_cache
            .invalidate_on_member_changed(app_id, supergroup_id);
    }

    /// 分配 app+user 维度 QTS（兼容现有 E2EE 逻辑）。
    pub fn next_qts_for_app_user(&self, app_id: i64, user_id: i64) -> UpdateStateSnapshot {
        let app_id = normalize_app_id(app_id);
        if let Some(backend) = &self.new_backend {
            let key = UpdatePartitionKey::User { app_id, user_id };
            let qts = backend.qts_counter.next_qts(key).unwrap_or(0);
            UpdateStateSnapshot {
                pts: 0,
                qts,
                seq: 0,
                date: current_unix_timestamp_seconds(),
            }
        } else {
            self.legacy_state.next_qts_for_app_user(app_id, user_id)
        }
    }

    /// 记录 app+user 维度 QTS 更新（兼容现有 E2EE 逻辑）。
    pub fn record_qts_update_for_app(&self, app_id: i64, user_id: i64, qts: i64, update: UkUpdate) {
        self.record_qts_update_for_app_device(app_id, user_id, 0, qts, 0, update);
    }

    /// 记录 app+user 维度 QTS 更新（带 app/device/seq 元数据）。
    pub fn record_qts_update_for_app_device(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        qts: i64,
        seq: i64,
        update: UkUpdate,
    ) {
        let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
        self.record_updates_qts_write_metric();
        self.record_updates_qts_advance_count_metric(qts_count_for_update(&update).max(0) as u64);
        let event = build_write_qts_event(app_id, user_id, device_id, qts, seq, update.clone());
        if self.should_route_write_event_async() {
            tracing::debug!(
                target: "updates.manager",
                app_id,
                user_id,
                device_id,
                qts,
                seq,
                "record_qts_update_for_app_device routed to async write event path"
            );
        } else if let Some(backend) = &self.new_backend {
            let key = UpdatePartitionKey::Device {
                app_id,
                user_id,
                device_id,
            };
            let msg = match &event {
                UpdatesEvent::WriteQts(message) => message.clone(),
                _ => unreachable!("build_write_qts_event must return WriteQts"),
            };
            if let Err(e) = backend.qts_counter.advance_qts_to(key, qts) {
                tracing::error!(target: "updates.manager", "advance_qts_to failed: {e}");
            }
            if let Err(e) = backend.qts_message_store.append_qts_message(key, msg) {
                tracing::error!(target: "updates.manager", "append_qts_message failed: {e}");
            }
        } else {
            self.legacy_state
                .record_qts_update_for_app_device(app_id, user_id, device_id, qts, update);
        }
        self.enqueue_l2_retention_cleanup_if_needed(
            UpdatePartitionKey::Device {
                app_id,
                user_id,
                device_id,
            },
            None,
            Some(qts),
        );
        self.publish_event_best_effort(event);
        tracing::debug!(
            target: "updates.manager",
            app_id,
            user_id,
            device_id,
            qts,
            seq,
            "record_qts_update_for_app_device finished"
        );
    }

    /// 记录 QTS 更新后发布在线推送事件。
    pub fn record_qts_update_and_push_for_app_device(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        qts: i64,
        seq: i64,
        update: UkUpdate,
    ) {
        let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
        self.record_qts_update_for_app_device(app_id, user_id, device_id, qts, seq, update.clone());
        let update_message = UpdateMessage {
            app_id,
            channel_id: None,
            user_id,
            device_id,
            pts: 0,
            qts,
            seq,
            event_id: None,
            update,

            pts_count: 1,
            qts_count: 0,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
        };
        self.publish_event_best_effort(UpdatesEvent::PushNotification(PushNotification {
            app_id,
            user_id,
            device_ids: vec![device_id],
            push_type: PushType::QtsUpdate,
            update_message: Some(update_message),
            seq: Some(seq),
        }));
    }

    /// 账户级 L0 在线实时投递。
    ///
    /// 调用方必须显式选择该入口，表示业务 envelope 已声明 realtime intent
    /// 且目标为账户在线设备集合。`exclude_device_id` 只过滤在线投递目标，
    /// 不参与 update 分层判定。没有在线目标时直接丢弃，不发布事件。
    pub fn push_realtime_online_for_app(
        &self,
        app_id: i64,
        user_id: i64,
        exclude_device_id: Option<i64>,
        update: UkUpdate,
    ) -> Option<UkUpdates> {
        let app_id = normalize_app_id(app_id);
        if delivery_class_for_update(&update) != UpdateDeliveryClass::RealtimeOnly {
            tracing::error!(
                target: "updates.manager",
                app_id,
                user_id,
                "push_realtime_online_for_app rejected non-realtime update"
            );
            return None;
        }

        let excluded = exclude_device_id
            .map(normalize_device_id)
            .filter(|id| *id > 0);
        let mut seen = HashSet::new();
        let online_device_ids = self
            .callback_provider
            .read()
            .user_device_ids(app_id, user_id)
            .into_iter()
            .filter(|device_id| *device_id > 0)
            .filter(|device_id| Some(*device_id) != excluded)
            .filter(|device_id| seen.insert(*device_id))
            .collect::<Vec<_>>();

        if online_device_ids.is_empty() {
            tracing::debug!(
                target: "updates.manager",
                app_id,
                user_id,
                ?exclude_device_id,
                "push_realtime_online_for_app dropped realtime update because no online target devices remain"
            );
            return None;
        }

        let mut packet = None;
        for device_id in online_device_ids {
            packet =
                Some(self.push_realtime_for_app_device(app_id, user_id, device_id, update.clone()));
        }
        packet
    }

    /// 实时推送（默认 device_id=0，允许丢失，不落盘）。
    ///
    /// 该低层入口只供已经解析出在线目标设备的调用方使用；账户级 L0
    /// 投递应优先调用 `push_realtime_online_for_app(...)`。
    pub fn push_realtime_for_app(&self, app_id: i64, user_id: i64, update: UkUpdate) -> UkUpdates {
        self.push_realtime_for_app_device(app_id, user_id, 0, update)
    }

    /// 实时推送（不分配 pts/qts/seq，不写入存储）。
    pub fn push_realtime_for_app_device(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        update: UkUpdate,
    ) -> UkUpdates {
        let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
        let output = compute_realtime_push(
            app_id,
            user_id,
            device_id,
            update,
            current_unix_timestamp_seconds(),
        );
        if let UpdatesEvent::PushNotification(notification) = &output.event {
            let update_kind = notification
                .update_message
                .as_ref()
                .and_then(|message| message.update.kind.as_ref())
                .map(|kind| format!("{kind:?}"))
                .unwrap_or_else(|| "None".to_string());
            tracing::info!(
                target: "updates.manager",
                app_id = notification.app_id,
                user_id = notification.user_id,
                device_ids = ?notification.device_ids,
                push_type = ?notification.push_type,
                update_kind = %update_kind,
                "push_realtime_for_app_device prepared push notification event"
            );
        }
        self.publish_event_best_effort(output.event);
        output.packet
    }

    /// 处理 `messages.receivedQueue` 上报的 QTS 确认。
    ///
    /// 语义：
    /// 1. `confirmed_qts` 必须为非负；
    /// 2. confirmed_qts 只增不减；
    /// 3. 当确认位置前进时，生成 `QtsConfirmedCleanup` 任务。
    pub fn confirm_qts_for_app_device(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        confirmed_qts: i64,
    ) -> ProtocolResult<()> {
        if confirmed_qts < 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "PERSISTENT_TIMESTAMP_INVALID".to_string(),
            });
        }
        let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
        let partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };

        let previous_confirmed = self
            .qts_confirmed_tracker
            .get_confirmed_qts(partition)
            .unwrap_or(0);
        let _ = self
            .qts_confirmed_tracker
            .update_confirmed_qts(partition, confirmed_qts);
        let current_confirmed = self
            .qts_confirmed_tracker
            .get_confirmed_qts(partition)
            .unwrap_or(0);

        self.publish_event_best_effort(UpdatesEvent::QtsConfirmed {
            app_id,
            user_id,
            device_id,
            confirmed_qts: current_confirmed,
        });

        if current_confirmed > previous_confirmed {
            let _ = self.cleanup_task_store.save_task(CleanupTask {
                id: build_qts_confirmed_cleanup_task_id(
                    app_id,
                    user_id,
                    device_id,
                    current_confirmed,
                ),
                partition,
                task_type: CleanupTaskType::QtsConfirmedCleanup,
                status: TaskStatus::Pending,
                shard_id: partition.shard_id(self.config.cluster_total_shards) as i32,
                parameters: format!("{{\"confirmed_qts\":{}}}", current_confirmed),
                retry_count: 0,
                created_at: current_unix_timestamp_seconds(),
                scheduled_at: 0,
                started_at: None,
                completed_at: None,
                error_message: None,
            });
        }
        self.refresh_cleanup_pending_queue_metric();

        Ok(())
    }

    /// 按 app+user 确认 QTS（device_id 默认归一到 0）。
    pub fn confirm_qts_for_app(
        &self,
        app_id: i64,
        user_id: i64,
        confirmed_qts: i64,
    ) -> ProtocolResult<()> {
        self.confirm_qts_for_app_device(app_id, user_id, 0, confirmed_qts)
    }

    /// 读取当前分区的 confirmed_qts（用于验证与调试）。
    pub fn current_confirmed_qts_for_app_user(&self, app_id: i64, user_id: i64) -> i64 {
        let app_id = normalize_app_id(app_id);
        self.qts_confirmed_tracker
            .get_confirmed_qts(UpdatePartitionKey::User { app_id, user_id })
            .unwrap_or(0)
    }

    /// 读取指定设备分区的 confirmed_qts（用于验证与调试）。
    pub fn current_confirmed_qts_for_app_device(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
    ) -> i64 {
        let (app_id, device_id) = normalize_scope_ids(app_id, device_id);
        self.qts_confirmed_tracker
            .get_confirmed_qts(UpdatePartitionKey::Device {
                app_id,
                user_id,
                device_id,
            })
            .unwrap_or(0)
    }

    /// 读取待执行清理任务（用于验证与调试）。
    pub fn pending_cleanup_tasks(&self, limit: usize) -> Vec<CleanupTask> {
        let tasks = self
            .cleanup_task_store
            .pending_tasks(0, limit)
            .unwrap_or_default();
        self.refresh_cleanup_pending_queue_metric();
        tasks
    }

    /// 记录 cleanup 任务执行成功。
    pub fn record_cleanup_task_executed(&self) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_cleanup_executed();
        }
        self.refresh_cleanup_pending_queue_metric();
    }

    /// 记录 cleanup 任务执行失败。
    pub fn record_cleanup_task_failed(&self) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_cleanup_failed();
        }
        self.refresh_cleanup_pending_queue_metric();
    }

    /// 读取 app+user+device 维度 QTS 切片并转换为 computation 统一字段结构。
    fn fetch_qts_slice_fields(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        from_qts: i64,
    ) -> FetchedSliceFields {
        if let Some(backend) = &self.new_backend {
            let key = UpdatePartitionKey::Device {
                app_id,
                user_id,
                device_id,
            };
            match backend
                .qts_message_store
                .list_qts_messages_since(key, from_qts)
            {
                Ok(messages) => {
                    Self::messages_to_fetched_fields(messages, |m| m.qts, |m| m.qts_count)
                }
                Err(e) => {
                    tracing::error!("fetch_qts_slice_fields via new_backend failed: {e}");
                    build_fetched_slice_fields(None, true, vec![])
                }
            }
        } else {
            let slice = self
                .legacy_state
                .qts_updates_since_for_app_device(app_id, user_id, device_id, from_qts);
            Self::map_legacy_slice_to_fetched_fields(slice)
        }
    }

    /// 读取 app+user 维度 PTS 切片并转换为 computation 统一字段结构。
    fn fetch_pts_slice_fields(
        &self,
        app_id: i64,
        user_id: i64,
        from_pts: i64,
    ) -> FetchedSliceFields {
        if let Some(backend) = &self.new_backend {
            let key = UpdatePartitionKey::User { app_id, user_id };
            match backend
                .pts_message_store
                .list_pts_messages_since(key, from_pts)
            {
                Ok(messages) => {
                    Self::messages_to_fetched_fields(messages, |m| m.pts, |m| m.pts_count)
                }
                Err(e) => {
                    tracing::error!("fetch_pts_slice_fields via new_backend failed: {e}");
                    build_fetched_slice_fields(None, true, vec![])
                }
            }
        } else {
            let slice = self.legacy_state.updates_since(user_id, from_pts);
            Self::map_legacy_slice_to_fetched_fields(slice)
        }
    }

    /// 读取频道维度 PTS 切片并转换为 computation 统一字段结构。
    #[cfg(test)]
    fn fetch_channel_slice_fields(&self, channel_id: i64, from_pts: i64) -> FetchedSliceFields {
        self.fetch_channel_slice_fields_for_app(local_default_app_id(), channel_id, from_pts)
    }

    /// 读取 app + channel 维度 PTS 切片并转换为 computation 统一字段结构。
    fn fetch_channel_slice_fields_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        from_pts: i64,
    ) -> FetchedSliceFields {
        let app_id = normalize_app_id(app_id);
        if let Some(backend) = &self.new_backend {
            let key = UpdatePartitionKey::Channel { app_id, channel_id };
            match backend
                .channel_message_store
                .list_channel_messages_since(key, from_pts)
            {
                Ok(messages) => {
                    Self::messages_to_fetched_fields(messages, |m| m.pts, |m| m.pts_count)
                }
                Err(e) => {
                    tracing::error!("fetch_channel_slice_fields via new_backend failed: {e}");
                    build_fetched_slice_fields(None, true, vec![])
                }
            }
        } else {
            let slice = self
                .legacy_state
                .channel_updates_since_for_app(app_id, channel_id, from_pts);
            Self::map_legacy_slice_to_fetched_fields(slice)
        }
    }

    /// 将 legacy `UpdateSlice` 映射为 computation 统一字段结构。
    fn map_legacy_slice_to_fetched_fields(slice: UpdateSlice) -> FetchedSliceFields {
        build_fetched_slice_fields(slice.earliest_pts, slice.has_gap, slice.updates)
    }

    /// 将 `Vec<UpdateMessage>` 转换为 `FetchedSliceFields`。
    ///
    /// `seq_extractor` 用于从每条消息中提取排序键（PTS 或 QTS），
    /// 以计算 `earliest_pts` 和 `has_gap`。
    fn messages_to_fetched_fields<F, C>(
        messages: Vec<UpdateMessage>,
        seq_extractor: F,
        count_extractor: C,
    ) -> FetchedSliceFields
    where
        F: Fn(&UpdateMessage) -> i64,
        C: Fn(&UpdateMessage) -> i32,
    {
        if messages.is_empty() {
            return build_fetched_slice_fields(None, false, vec![]);
        }
        let earliest_pts = messages.first().map(&seq_extractor);
        // gap detection: 每条消息的 count 表示其覆盖区间 `(seq - count, seq]`。
        // 下一条消息的区间起点晚于上一条终点时才是空洞。
        let has_gap = messages.windows(2).any(|pair| {
            let previous_end = seq_extractor(&pair[0]);
            let next_end = seq_extractor(&pair[1]);
            let next_count = count_extractor(&pair[1]).max(1) as i64;
            next_end.saturating_sub(next_count) > previous_end
        });
        let mut updates = Vec::with_capacity(messages.len());
        let mut update_counts = Vec::with_capacity(messages.len());
        for message in messages {
            update_counts.push(count_extractor(&message).max(1));
            updates.push(message.update);
        }
        build_fetched_slice_fields_with_counts(earliest_pts, has_gap, updates, update_counts)
    }

    /// 计算 getDifference 结果（兼容 legacy `UpdateStateManager` 语义）。
    pub fn compute_get_difference(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        request: &UpdatesGetDifferenceRequest,
    ) -> ProtocolResult<UpdatesDifference> {
        let started_at = Instant::now();
        let result = (|| -> ProtocolResult<UpdatesDifference> {
            let (app_id, device_id) = normalize_scope_ids(app_id, device_id);

            let snapshot = self.compute_get_state(app_id, user_id, device_id);
            let request =
                self.effective_difference_request_for_device(app_id, user_id, device_id, request);
            let difference = compute_get_difference_with_fetchers(
                &request,
                snapshot.pts,
                snapshot.qts,
                snapshot.date,
                snapshot.seq,
                |from_qts| self.fetch_qts_slice_fields(app_id, user_id, device_id, from_qts),
                |from_pts| self.fetch_pts_slice_fields(app_id, user_id, from_pts),
            )?;

            if matches!(
                difference.kind,
                Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceTooLong(_))
            ) {
                self.record_updates_get_difference_too_long_metric();
                self.enqueue_retention_cleanup_for_partition(UpdatePartitionKey::User {
                    app_id,
                    user_id,
                });
            }

            Ok(difference)
        })();
        self.record_updates_get_difference_latency_metric(started_at);
        result
    }

    fn effective_difference_request_for_device(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        request: &UpdatesGetDifferenceRequest,
    ) -> UpdatesGetDifferenceRequest {
        let partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        let confirmed_qts = self
            .qts_confirmed_tracker
            .get_confirmed_qts(partition)
            .unwrap_or(0);
        let deleted_qts = self
            .qts_confirmed_tracker
            .get_deleted_qts(partition)
            .unwrap_or(0);
        let effective_qts = i64::from(request.qts)
            .max(confirmed_qts)
            .max(deleted_qts)
            .min(i64::from(i32::MAX)) as i32;
        let mut effective = request.clone();
        effective.qts = effective_qts;
        effective
    }

    /// 计算 getChannelDifference 结果（兼容 legacy `UpdateStateManager` 语义）。
    pub fn compute_get_channel_difference(
        &self,
        channel_id: i64,
        requested_pts: i64,
        limit: i32,
    ) -> ProtocolResult<UpdatesChannelDifference> {
        self.compute_get_channel_difference_for_app(
            local_default_app_id(),
            channel_id,
            requested_pts,
            limit,
        )
    }

    /// 计算 app + channel 维度 getChannelDifference 结果。
    pub fn compute_get_channel_difference_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        requested_pts: i64,
        limit: i32,
    ) -> ProtocolResult<UpdatesChannelDifference> {
        let started_at = Instant::now();
        let result = (|| -> ProtocolResult<UpdatesChannelDifference> {
            let app_id = normalize_app_id(app_id);
            let current_pts = if let Some(backend) = &self.new_backend {
                let key = UpdatePartitionKey::Channel { app_id, channel_id };
                backend.pts_counter.current_pts(key).unwrap_or(0)
            } else {
                let snapshot = self
                    .legacy_state
                    .get_channel_state_for_app(app_id, channel_id)
                    .unwrap_or_default();
                snapshot.pts
            };
            let difference = compute_get_channel_difference_with_fetcher(
                app_id,
                channel_id,
                requested_pts,
                current_pts,
                limit,
                |from_pts| self.fetch_channel_slice_fields_for_app(app_id, channel_id, from_pts),
            )?;
            if matches!(
                difference.kind,
                Some(
                    im_protocol::protocol::updates_channel_difference::Kind::UpdatesChannelDifferenceTooLong(_)
                )
            ) {
                self.record_updates_get_channel_difference_too_long_metric();
            }

            Ok(difference)
        })();
        self.record_updates_get_channel_difference_latency_metric(started_at);
        result
    }

    /// 返回当前配置。
    pub fn config(&self) -> UpdatesConfig {
        self.config.clone()
    }

    /// 返回当前后端选型结果。
    pub fn backend_selection(&self) -> UpdatesBackendSelection {
        self.runtime.selection
    }

    /// 返回 basu 内存事件总线实例（若已实例化）。
    pub fn basu_event_bus(&self) -> Option<Arc<InMemoryBasuEventBus>> {
        self.runtime.basu_event_bus()
    }

    /// Whether the active runtime delivers events through NATS.
    pub(crate) fn uses_nats_event_bus(&self) -> bool {
        self.runtime.uses_nats_event_bus()
    }

    /// Returns the active NATS subscription group used by this node, if configured.
    #[cfg(feature = "redis-cache")]
    pub(crate) fn nats_subscription_group(&self) -> Option<String> {
        self.runtime.nats_subscription_group()
    }

    /// 返回当前 runtime 事件总线生产者（Basu/MQ 统一入口）。
    pub fn event_bus_producer(&self) -> Option<Arc<dyn UpdatesEventProducer>> {
        #[cfg(feature = "mq-nats")]
        if let Some(metrics) = self.cloned_system_metrics() {
            if let Some(instance) = &self.runtime.event_bus_instance {
                if let Some(producer) =
                    crate::updates::backends::wrap_mq_event_bus_with_metrics(instance, metrics)
                {
                    return Some(producer);
                }
            }
        }
        self.runtime.event_bus_producer()
    }

    /// Consumer side of the configured event bus (the in-memory bus in development and tests); `None` for buses
    /// whose consumers are managed elsewhere (MQ).
    pub fn event_bus_consumer(&self) -> Option<Arc<dyn UpdatesEventConsumer>> {
        self.runtime.event_bus_consumer()
    }

    /// Reuse the configured shared MQ connection for an internal durable topic.
    #[cfg(feature = "mq-nats")]
    pub async fn mq_event_bus_producer_for_internal_topic(
        &self,
        topic: impl Into<String>,
    ) -> Result<
        Option<crate::updates::event_bus::mq_adapter::MqEventProducerAdapter>,
        UpdatesStorageError,
    > {
        let Some(crate::updates::backends::UpdatesEventBusInstance::Mq(event_bus)) =
            &self.runtime.event_bus_instance
        else {
            return Ok(None);
        };
        let mut producer = event_bus.with_topic(topic);
        if let Some(metrics) = self.cloned_system_metrics() {
            producer = producer.with_mq_metrics(metrics);
        }
        producer.ensure_topic().await?;
        Ok(Some(producer))
    }

    /// 返回当前 runtime 的 trait 后端集合。
    pub fn trait_bundle(&self) -> Option<UpdatesTraitBundle> {
        self.new_backend.clone()
    }

    /// 构建生产 cleanup coordinator。
    ///
    /// 扫描器基于 PTS 消息写入时间 metadata 产生 L2 PTS 时间保留任务，
    /// executor 继续消费写入侧投递的 L1/L2/L3 清理任务。
    pub fn build_cleanup_coordinator(&self) -> Option<CleanupCoordinator> {
        if !self.config.cleanup_enabled {
            return None;
        }
        let backend = self.trait_bundle()?;
        let config = CleanupCoordinatorConfig {
            scan_interval: Duration::from_secs(
                (self.config.cleanup_scan_interval_minutes.max(1) as u64).saturating_mul(60),
            ),
            task_timeout: Duration::from_secs(
                self.config.cleanup_task_timeout_seconds.max(1) as u64
            ),
            batch_size: self.config.cleanup_batch_size.max(1) as usize,
            failed_batch_size: self.config.cleanup_batch_size.max(1) as usize,
            max_retries: self.config.cleanup_task_retry_limit.max(0),
            completed_retention_seconds: (self.config.failed_task_retention_days.max(1) as i64)
                .saturating_mul(86_400),
        };
        let scanner = Arc::new(RetentionCleanupScanner::new(
            Arc::new(PtsRetentionCandidateProvider::new(Arc::clone(
                &backend.pts_message_store,
            ))),
            Arc::clone(&backend.cleanup_task_store),
            (self.config.pts_retention_days.max(1) as i64).saturating_mul(86_400),
            self.config.cleanup_batch_size.max(1) as usize,
        ));
        let target = Arc::new(TraitBundleCleanupTarget {
            backend: backend.clone(),
        });
        let resolver = Arc::new(TraitBundleRetentionCursorResolver {
            backend: backend.clone(),
        });
        let mut executor = RetentionCleanupExecutor::new(target, resolver);
        if let Some(metrics) = self.cloned_system_metrics() {
            executor = RetentionCleanupExecutor::new_with_metrics(
                Arc::new(TraitBundleCleanupTarget {
                    backend: backend.clone(),
                }),
                Arc::new(TraitBundleRetentionCursorResolver {
                    backend: backend.clone(),
                }),
                metrics,
            );
        }
        let owned_shards: HashSet<i32> = (0..self.config.cluster_total_shards.max(1))
            .map(|shard| shard as i32)
            .collect();
        Some(CleanupCoordinator::new(
            config,
            Arc::clone(&backend.cleanup_task_store),
            scanner,
            Arc::new(executor),
            owned_shards,
        ))
    }

    /// 返回当前 runtime 的外部 push 失败持久 store。
    ///
    /// 生产启动装配使用该入口把 consumer 和 retry worker 连接到同一个后端。
    /// 未实现原生持久失败 store 的后端返回 `None`，调用方不得静默降级为 Memory。
    pub fn external_push_failure_store(&self) -> Option<Arc<dyn ExternalPushFailureStore>> {
        self.external_push_failure_store_override
            .read()
            .clone()
            .or_else(|| {
                self.runtime.external_push_failure_store().or_else(|| {
                    self.new_backend
                        .as_ref()
                        .and_then(|backend| backend.external_push_failure_store.clone())
                })
            })
    }

    /// Install a native durable external-push failure store for this process.
    ///
    /// This is intentionally narrower than `UpdatesTraitBundle`: FoundationDB
    /// owns this retry store but does not yet implement the remaining Updates
    /// persistence traits.
    pub fn set_external_push_failure_store(&self, store: Arc<dyn ExternalPushFailureStore>) {
        *self.external_push_failure_store_override.write() = Some(store);
    }

    #[cfg(feature = "mq-nats")]
    pub async fn mq_backlog_snapshot(&self) -> Option<crate::updates::backlog::MqBacklogSnapshot> {
        self.runtime.mq_backlog_snapshot().await
    }

    /// 构建事件消费者实例（用于后台消费循环）。
    ///
    /// 返回 `None` 当事件总线未实例化时。
    /// 调用方可通过 `.with_push_delivery(bridge)` 注入推送桥接。
    pub fn build_event_consumer(
        &self,
    ) -> Option<
        crate::updates::event_bus::consumer::WriteEventConsumer<Arc<dyn UpdatesEventConsumer>>,
    > {
        let bus = self.runtime.event_bus_consumer()?;
        let policy_cache_invalidator: Arc<dyn AuthorizationPolicyCacheInvalidator> =
            self.authorization_policy_cache.clone();
        if let Some(ref backend) = self.new_backend {
            Some(
                crate::updates::event_bus::consumer::WriteEventConsumer::with_backend(
                    bus,
                    Arc::clone(&self.legacy_state),
                    backend.clone(),
                    Arc::clone(&self.qts_confirmed_tracker),
                )
                .with_event_producer(self.runtime.event_bus_producer()?)
                .with_authorization_policy_cache_invalidator(policy_cache_invalidator.clone()),
            )
        } else {
            Some(
                crate::updates::event_bus::consumer::WriteEventConsumer::new(
                    bus,
                    Arc::clone(&self.legacy_state),
                    Arc::clone(&self.qts_confirmed_tracker),
                    Arc::clone(&self.cleanup_task_store),
                )
                .with_authorization_policy_cache_invalidator(policy_cache_invalidator),
            )
        }
    }

    /// 是否已实例化 memory 存储后端。
    pub fn has_memory_storage(&self) -> bool {
        self.runtime.has_memory_storage()
    }

    /// Reports whether the configured Updates backend initialized successfully.
    pub(crate) fn storage_ready(&self) -> bool {
        self.new_backend.is_some() || self.has_memory_storage()
    }

    fn publish_event_best_effort(&self, event: UpdatesEvent) {
        if let UpdatesEvent::PushNotification(notification) = &event {
            let update_kind = notification
                .update_message
                .as_ref()
                .map(UpdateMessage::kind_for_delivery_log)
                .unwrap_or_else(|| "None".to_string());
            tracing::info!(
                target: "updates.manager",
                app_id = notification.app_id,
                user_id = notification.user_id,
                device_ids = ?notification.device_ids,
                push_type = ?notification.push_type,
                update_kind = %update_kind,
                "publish_event_best_effort received push notification event"
            );
        }
        if let Some(bus) = self.event_bus_producer() {
            match bus.publish(event) {
                Ok(()) => {
                    if let Some(system_metrics) = self.cloned_system_metrics() {
                        system_metrics.record_updates_event_bus_published();
                    }
                    self.refresh_updates_backlog_metric();
                }
                Err(error) => {
                    if let Some(system_metrics) = self.cloned_system_metrics() {
                        system_metrics.record_updates_event_bus_publish_failed();
                    }
                    tracing::warn!(
                        target: "updates.manager",
                        error = %error,
                        "publish_event_best_effort failed to publish updates event"
                    );
                }
            }
        } else if matches!(event, UpdatesEvent::PushNotification(_)) {
            tracing::warn!(
                target: "updates.manager",
                "publish_event_best_effort skipped push notification because event bus is not available"
            );
        }
    }

    fn cloned_system_metrics(&self) -> Option<Arc<SystemMetrics>> {
        self.system_metrics.read().clone()
    }

    fn record_updates_pts_write_metric(&self) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_pts_write();
        }
    }

    fn record_updates_qts_write_metric(&self) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_qts_write();
        }
    }

    fn record_updates_channel_write_metric(&self) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_channel_write();
        }
    }

    fn record_updates_l1_write_metric(&self, count: u64) {
        if count == 0 {
            return;
        }
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_l1_write(count);
        }
    }

    fn record_updates_l1_ack_metric(&self) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_l1_ack();
        }
    }

    fn record_updates_l1_replay_metric(&self, count: u64) {
        if count == 0 {
            return;
        }
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_l1_replay(count);
        }
    }

    fn record_updates_pts_advance_count_metric(&self, count: u64) {
        if count == 0 {
            return;
        }
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_pts_advance_count(count);
        }
    }

    fn record_updates_qts_advance_count_metric(&self, count: u64) {
        if count == 0 {
            return;
        }
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_qts_advance_count(count);
        }
    }

    fn record_updates_channel_pts_advance_count_metric(&self, count: u64) {
        if count == 0 {
            return;
        }
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_channel_pts_advance_count(count);
        }
    }

    fn record_updates_get_difference_latency_metric(&self, started_at: Instant) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_get_difference_latency_ms(elapsed_ms_u64(started_at));
        }
    }

    fn record_updates_get_difference_too_long_metric(&self) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_get_difference_too_long();
        }
    }

    fn record_updates_get_channel_difference_latency_metric(&self, started_at: Instant) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics
                .record_updates_get_channel_difference_latency_ms(elapsed_ms_u64(started_at));
        }
    }

    fn record_updates_get_channel_difference_too_long_metric(&self) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_get_channel_difference_too_long();
        }
    }

    fn refresh_cleanup_pending_queue_metric(&self) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            let pending = self
                .cleanup_task_store
                .pending_tasks(0, usize::MAX)
                .unwrap_or_default()
                .len();
            system_metrics.set_updates_cleanup_queue_size(pending);
        }
    }

    fn refresh_l1_queue_size_metric(&self, partition: UpdatePartitionKey) {
        let Some(system_metrics) = self.cloned_system_metrics() else {
            return;
        };
        let Some(backend) = &self.new_backend else {
            return;
        };
        if let Ok(size) = backend.seq_queue_store.count(partition) {
            system_metrics.set_updates_l1_queue_size(size);
        }
    }

    fn refresh_updates_backlog_metric(&self) {
        if let Some(bus) = self.basu_event_bus() {
            self.set_updates_backlog_current(bus.pending_len());
        }
        #[cfg(feature = "mq-nats")]
        if let Some(system_metrics) = self.cloned_system_metrics() {
            let runtime = self.runtime.clone();
            let snapshot = if tokio::runtime::Handle::try_current().is_ok() {
                std::thread::spawn(move || {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .ok()?;
                    rt.block_on(async move { runtime.mq_backlog_snapshot().await })
                })
                .join()
                .ok()
                .flatten()
            } else {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .ok();
                rt.and_then(|rt| rt.block_on(async move { runtime.mq_backlog_snapshot().await }))
            };
            if let Some(snapshot) = snapshot {
                system_metrics.set_updates_backlog_snapshot(snapshot);
            }
        }
    }

    fn record_device_online_metric(&self) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_device_online();
        }
    }

    fn record_device_offline_metric(&self) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_device_offline();
        }
    }

    fn record_device_logout_metric(&self) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_updates_device_logout();
        }
    }

    pub fn record_im_dialog_recompute_duration_us(&self, duration_us: u64) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_im_dialog_recompute_duration_us(duration_us);
        }
    }

    pub fn record_im_dialog_unread_recompute_duration_us(&self, duration_us: u64) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_im_dialog_unread_recompute_duration_us(duration_us);
        }
    }

    pub fn set_updates_backlog_current(&self, backlog: usize) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.set_updates_backlog_current(backlog);
        }
    }

    fn record_im_dialog_delete_update_write_failed_metric(&self) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_im_dialog_delete_update_write_failed();
        }
    }

    fn record_im_dialog_delete_update_sync_visibility_write_failed_metric(&self) {
        if let Some(system_metrics) = self.cloned_system_metrics() {
            system_metrics.record_im_dialog_delete_update_sync_visibility_write_failed();
        }
    }

    fn is_delete_message_update(update: &UkUpdate) -> bool {
        matches!(
            update.kind.as_ref(),
            Some(uk_update::Kind::UpdateDeleteMessages(_))
                | Some(uk_update::Kind::UpdateDeleteChannelMessages(_))
        )
    }

    fn should_route_write_event_async(&self) -> bool {
        if !self.config.async_write_enabled {
            return false;
        }
        if self.event_bus_producer().is_some() {
            return true;
        }
        tracing::warn!(
            target: "updates.manager",
            "async_write_enabled=true but no instantiated event bus, fallback to sync write path"
        );
        false
    }

    fn requires_immediate_difference_visibility(update: &UkUpdate) -> bool {
        matches!(
            update.kind,
            Some(uk_update::Kind::UpdateNewMessage(_))
                | Some(uk_update::Kind::UpdateDeleteMessages(_))
                | Some(uk_update::Kind::UpdateDeleteChannelMessages(_))
                | Some(uk_update::Kind::UpdateUserTyping(_))
                | Some(uk_update::Kind::UpdateChatUserTyping(_))
                | Some(uk_update::Kind::UpdateChannelUserTyping(_))
                | Some(uk_update::Kind::UpdateMessageReactions(_))
                | Some(uk_update::Kind::UpdateDialogUnreadMark(_))
                | Some(uk_update::Kind::UpdateDialogPinned(_))
                | Some(uk_update::Kind::UpdatePinnedDialogs(_))
                | Some(uk_update::Kind::UpdateFolderPeers(_))
                | Some(uk_update::Kind::UpdatePtsChanged(_))
        )
    }

    /// 判断是否使用新后端路径（Diesel 等非 Memory 后端）。
    ///
    /// 当且仅当 trait bundle 构建成功时返回 true。
    #[cfg(test)]
    fn use_new_backend(&self) -> bool {
        self.new_backend.is_some()
    }

    /// 在 `differenceTooLong` 场景下触发即时清理检测任务（幂等跳过重复 pending 任务）。
    fn enqueue_retention_cleanup_for_partition(&self, partition: UpdatePartitionKey) {
        let task_id = build_difference_too_long_cleanup_task_id(partition);
        self.save_cleanup_task_if_absent(CleanupTask {
            id: task_id,
            partition,
            task_type: CleanupTaskType::PtsTimeCleanup,
            status: TaskStatus::Pending,
            shard_id: partition.shard_id(self.config.cluster_total_shards) as i32,
            parameters: String::new(),
            retry_count: 0,
            created_at: current_unix_timestamp_seconds(),
            scheduled_at: 0,
            started_at: None,
            completed_at: None,
            error_message: None,
        });
    }

    fn save_cleanup_task_if_absent(&self, task: CleanupTask) {
        let task_id = task.id.clone();
        let has_pending = self
            .cleanup_task_store
            .pending_tasks(0, usize::MAX)
            .unwrap_or_default()
            .iter()
            .any(|task| task.id == task_id);
        if has_pending {
            return;
        }

        let _ = self.cleanup_task_store.save_task(task);
        self.refresh_cleanup_pending_queue_metric();
    }

    fn enqueue_seq_overflow_cleanup_if_needed(&self, partition: UpdatePartitionKey, seq: i64) {
        let max_seq_messages = self.config.max_seq_messages.max(1);
        if seq <= max_seq_messages {
            return;
        }
        let before_seq = seq.saturating_sub(max_seq_messages).saturating_add(1);
        self.save_cleanup_task_if_absent(CleanupTask {
            id: format!("seq_overflow:{}:{before_seq}", partition.to_db_key()),
            partition,
            task_type: CleanupTaskType::SeqOverflowCleanup,
            status: TaskStatus::Pending,
            shard_id: partition.shard_id(self.config.cluster_total_shards) as i32,
            parameters: serde_json::json!({
                "before_seq": before_seq,
                "max_seq_messages": max_seq_messages,
            })
            .to_string(),
            retry_count: 0,
            created_at: current_unix_timestamp_seconds(),
            scheduled_at: 0,
            started_at: None,
            completed_at: None,
            error_message: None,
        });
    }

    fn enqueue_l2_retention_cleanup_if_needed(
        &self,
        partition: UpdatePartitionKey,
        pts: Option<i64>,
        qts: Option<i64>,
    ) {
        let max_pts_messages = self.config.max_pts_messages_per_user.max(1);
        let max_qts_messages = self.config.max_qts_messages.max(1);
        let max_pts = pts
            .filter(|value| *value > max_pts_messages)
            .map(|value| value.saturating_sub(max_pts_messages));
        let max_qts = qts
            .filter(|value| *value > max_qts_messages)
            .map(|value| value.saturating_sub(max_qts_messages));
        if max_pts.is_none() && max_qts.is_none() {
            return;
        }
        self.save_cleanup_task_if_absent(CleanupTask {
            id: format!(
                "l2_retention:{}:{}:{}",
                partition.to_db_key(),
                max_pts.unwrap_or(0),
                max_qts.unwrap_or(0)
            ),
            partition,
            task_type: CleanupTaskType::PtsCountCleanup,
            status: TaskStatus::Pending,
            shard_id: partition.shard_id(self.config.cluster_total_shards) as i32,
            parameters: serde_json::json!({
                "max_pts": max_pts,
                "max_qts": max_qts,
                "retention_days": self.config.pts_retention_days,
                "max_pts_messages_per_user": max_pts_messages,
                "max_qts_messages": max_qts_messages,
            })
            .to_string(),
            retry_count: 0,
            created_at: current_unix_timestamp_seconds(),
            scheduled_at: 0,
            started_at: None,
            completed_at: None,
            error_message: None,
        });
    }

    fn enqueue_channel_retention_cleanup_if_needed(
        &self,
        partition: UpdatePartitionKey,
        pts: i64,
        active: bool,
    ) {
        let limit = if active {
            self.config.active_channel_message_limit.max(1)
        } else {
            self.config.inactive_channel_message_limit.max(1)
        };
        if pts <= limit {
            return;
        }
        let before_pts = pts.saturating_sub(limit).saturating_add(1);
        let task_type = if active {
            CleanupTaskType::ChannelActiveCleanup
        } else {
            CleanupTaskType::ChannelInactiveCleanup
        };
        self.save_cleanup_task_if_absent(CleanupTask {
            id: format!("channel_retention:{}:{before_pts}", partition.to_db_key()),
            partition,
            task_type,
            status: TaskStatus::Pending,
            shard_id: partition.shard_id(self.config.cluster_total_shards) as i32,
            parameters: serde_json::json!({
                "before_pts": before_pts,
                "active_channel_days": self.config.active_channel_days,
                "active_channel_message_limit": self.config.active_channel_message_limit,
                "inactive_channel_days": self.config.inactive_channel_days,
                "inactive_channel_message_limit": self.config.inactive_channel_message_limit,
            })
            .to_string(),
            retry_count: 0,
            created_at: current_unix_timestamp_seconds(),
            scheduled_at: 0,
            started_at: None,
            completed_at: None,
            error_message: None,
        });
    }
}

/// Local app scope used when a request carries no positive app id (`server.default_app_id`).
fn local_default_app_id() -> i64 {
    crate::config::get_default_app_id()
}

fn current_unix_timestamp_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn elapsed_ms_u64(started_at: Instant) -> u64 {
    let elapsed = started_at.elapsed().as_millis();
    elapsed.min(u64::MAX as u128) as u64
}

/// Protocol app id used for update partitions (`0` means the local default app).
pub(crate) fn normalize_app_id(app_id: i64) -> i64 {
    if app_id > 0 {
        app_id
    } else {
        local_default_app_id()
    }
}

fn normalize_device_id(device_id: i64) -> i64 {
    if device_id > 0 {
        device_id
    } else {
        0
    }
}

fn normalize_scope_ids(app_id: i64, device_id: i64) -> (i64, i64) {
    (normalize_app_id(app_id), normalize_device_id(device_id))
}

fn build_qts_confirmed_cleanup_task_id(
    app_id: i64,
    user_id: i64,
    device_id: i64,
    confirmed_qts: i64,
) -> String {
    format!("qts-confirmed:{app_id}:{user_id}:{device_id}:{confirmed_qts}")
}

fn build_difference_too_long_cleanup_task_id(partition: UpdatePartitionKey) -> String {
    match partition {
        UpdatePartitionKey::User { app_id, user_id } => {
            format!("difference-too-long:{app_id}:{user_id}")
        }
        UpdatePartitionKey::Channel { app_id, channel_id } => {
            format!("difference-too-long-channel:{app_id}:{channel_id}")
        }
        UpdatePartitionKey::Supergroup {
            app_id,
            supergroup_id,
        } => {
            format!("difference-too-long-supergroup:{app_id}:{supergroup_id}")
        }
        UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        } => {
            format!("difference-too-long-device:{app_id}:{user_id}:{device_id}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::{AuthorizationPolicyEntity, AuthorizationPolicyScope};
    use crate::updates::backends::memory::{
        MemoryChannelMessageStore, MemoryCleanupTaskStore, MemoryDeliveryMsgIdMapStore,
        MemoryDevicePushProgress, MemoryPtsCounter, MemoryPtsMessageStore, MemoryQtsCounter,
        MemoryQtsMessageStore, MemorySeqCounter, MemorySeqQueueStore,
    };
    use crate::updates::config::{
        CounterCacheBackend, CounterMode, EventBusBackend, EventBusConfig, UpdatesStorageBackend,
    };
    use crate::updates::event_bus::consumer::WriteEventConsumer;
    use crate::updates::traits::callbacks::UpdatesCallbackProvider;
    use crate::updates::traits::cleanup::{CleanupScanner, CleanupTaskStore};
    use crate::updates::traits::counters::{
        AccountSeqCounter, DeliverySeqCounter, PtsCounter, QtsCounter, SeqCounter,
    };
    use crate::updates::traits::delivery_msg_id_map::DeliveryMsgIdMapStore;
    use crate::updates::traits::event_bus::UpdatesEventConsumer;
    use crate::updates::traits::message_stores::{
        ChannelMessageStore, PtsMessageStore, QtsMessageStore,
    };
    use crate::updates::traits::push_delivery::PushDeliveryBridge;
    use crate::updates::traits::push_progress::DevicePushProgress;
    use crate::updates::traits::seq_queue::SeqQueueStore;
    use crate::updates::types::PushNotification;
    use im_protocol::error::ProtocolError;
    use im_protocol::protocol::{
        dialog, peer, uk_updates, updates_channel_difference, updates_difference, updates_state,
        UpdateChannelReadMessagesContentsCtor, UpdateChannelTooLongCtor,
        UpdateDeleteChannelMessagesCtor, UpdateDeleteMessagesCtor, UpdateDialogPinnedCtor,
        UpdateDialogStateCtor, UpdateDialogUnreadMarkCtor, UpdateFolderPeersCtor,
        UpdateNewMessageCtor, UpdatePinnedDialogsCtor, UpdatePtsChangedCtor,
        UpdateReadChannelInboxCtor, UpdateReadHistoryInboxCtor, UpdateReadMessagesContentsCtor,
    };
    use serde_json::Value;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn shared_memory_trait_bundle() -> UpdatesTraitBundle {
        let legacy_seq_counter = Arc::new(MemorySeqCounter::default());
        let account_seq_counter = Arc::new(MemorySeqCounter::default());
        let delivery_seq_counter = Arc::new(MemorySeqCounter::default());
        UpdatesTraitBundle {
            pts_counter: Arc::new(MemoryPtsCounter::default()) as Arc<dyn PtsCounter>,
            seq_counter: legacy_seq_counter as Arc<dyn SeqCounter>,
            account_seq_counter: account_seq_counter as Arc<dyn AccountSeqCounter>,
            delivery_seq_counter: delivery_seq_counter as Arc<dyn DeliverySeqCounter>,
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
            event_dedup_store: Arc::new(
                crate::updates::backends::memory::MemoryEventDedupStore::default(),
            )
                as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
            external_push_failure_store: Some(
                Arc::new(
                    crate::updates::push::external_push_failure_store::InMemoryExternalPushFailureStore::new(2000),
                )
                    as Arc<
                        dyn crate::updates::push::external_push_failure_store::ExternalPushFailureStore,
                    >,
            ),
        }
    }

    fn assert_rpc_error(result: ProtocolResult<UpdatesDifference>, code: i32, message: &str) {
        match result {
            Err(ProtocolError::RpcError {
                code: actual_code,
                message: actual_message,
            }) => {
                assert_eq!(actual_code, code);
                assert_eq!(actual_message, message);
            }
            other => panic!("unexpected result: {:?}", other),
        }
    }

    fn assert_rpc_error_unit(result: ProtocolResult<()>, code: i32, message: &str) {
        match result {
            Err(ProtocolError::RpcError {
                code: actual_code,
                message: actual_message,
            }) => {
                assert_eq!(actual_code, code);
                assert_eq!(actual_message, message);
            }
            other => panic!("unexpected result: {:?}", other),
        }
    }

    fn channel_difference_deleted_message_ids(difference: UpdatesChannelDifference) -> Vec<i32> {
        let updates = match difference.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifference(value)) => {
                value.other_updates
            }
            other => panic!("unexpected channel difference kind: {:?}", other),
        };
        updates
            .into_iter()
            .flat_map(|update| match update.kind {
                Some(uk_update::Kind::UpdateDeleteChannelMessages(inner)) => inner.messages,
                _ => Vec::new(),
            })
            .collect()
    }

    fn task_confirmed_qts(task: &CleanupTask) -> Option<i64> {
        serde_json::from_str::<Value>(&task.parameters)
            .ok()
            .and_then(|value| value.get("confirmed_qts").and_then(Value::as_i64))
    }

    #[derive(Debug)]
    struct FixedCallbackProvider {
        unread: i32,
        device_ids: Vec<i64>,
    }

    impl UpdatesCallbackProvider for FixedCallbackProvider {
        fn unread_count(&self, _app_id: i64, _user_id: i64) -> i32 {
            self.unread
        }

        fn user_device_ids(&self, _app_id: i64, _user_id: i64) -> Vec<i64> {
            self.device_ids.clone()
        }
    }

    #[derive(Default)]
    struct RecordingPushDeliveryBridge {
        delivered: AtomicUsize,
    }

    impl RecordingPushDeliveryBridge {
        fn delivered_count(&self) -> usize {
            self.delivered.load(Ordering::Relaxed)
        }
    }

    impl PushDeliveryBridge for RecordingPushDeliveryBridge {
        fn deliver_push(&self, notification: &PushNotification) -> Result<(), String> {
            assert_eq!(notification.app_id, 9);
            assert_eq!(notification.user_id, 42);
            assert_eq!(notification.device_ids, vec![3]);
            self.delivered.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }

    fn pts_update(pts: i32, pts_count: i32) -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewMessage(
                im_protocol::protocol::UpdateNewMessageCtor {
                    message: None,
                    pts,
                    pts_count,
                },
            )),
        }
    }

    fn channel_pts_update(channel_id: i64, pts: i32, pts_count: i32) -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                im_protocol::protocol::UpdateDeleteChannelMessagesCtor {
                    channel_id,
                    messages: vec![1],
                    pts,
                    pts_count,
                },
            )),
        }
    }

    #[test]
    fn should_select_in_memory_storage_and_legacy_path_when_built_in_memory_for_unit_tests() {
        // given / when
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        // then: no database storage is selected, whatever DATABASE_URL says, and updates take the legacy path
        assert!(
            matches!(
                manager.backend_selection().storage,
                crate::updates::backends::UpdatesStorageRuntime::Memory(_)
            ),
            "in-memory storage, never Diesel: {:?}",
            std::mem::discriminant(&manager.backend_selection().storage)
        );
        assert!(
            manager.new_backend.is_none(),
            "legacy update path (no storage trait bundle)"
        );
        assert!(!manager.transactional_send_supported());
    }

    #[test]
    fn manager_default_runtime_uses_configured_default_storage_and_basu_fallback() {
        let manager = UpdatesManager::from_legacy_state(Arc::new(UpdateStateManager::new()));
        assert_eq!(
            manager.backend_selection().storage,
            crate::updates::backends::UpdatesStorageRuntime::Diesel
        );
        assert_eq!(
            manager.backend_selection().event_bus,
            crate::updates::backends::UpdatesEventBusRuntime::Basu(
                crate::updates::event_bus::BasuEventBus,
            )
        );
        assert!(manager.basu_event_bus().is_some());
    }

    #[test]
    fn manager_from_config_creates_runtime_from_config() {
        let config = UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Fjall,
            event_bus: EventBusConfig {
                backend: EventBusBackend::Kafka,
                ..EventBusConfig::default()
            },
            ..UpdatesConfig::default()
        };

        let manager = UpdatesManager::from_config(config.clone());
        assert_eq!(manager.config(), config);
        assert_eq!(
            manager.backend_selection().storage,
            crate::updates::backends::UpdatesStorageRuntime::Fjall
        );
        assert_eq!(
            manager.backend_selection().event_bus,
            crate::updates::backends::UpdatesEventBusRuntime::Kafka
        );
    }

    #[tokio::test]
    async fn moderation_report_outbox_accepts_explicit_basu_transport() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager
            .publish_moderation_report_outbox_event(UpdatesEvent::ModerationReportCreated {
                tenant_id: uuid::Uuid::new_v4().to_string(),
                app_id: 9,
                report_id: 11,
                target_type: "user".to_string(),
                target_id: Some("42".to_string()),
                report_status: "open".to_string(),
                event_id: uuid::Uuid::new_v4().to_string(),
            })
            .await
            .expect("explicit Basu transport should publish moderation event");
        assert_eq!(
            manager
                .basu_event_bus()
                .expect("Basu transport should be available")
                .poll_batch(1)
                .expect("poll moderation event")
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn moderation_report_outbox_rejects_shared_transport_basu_fallback() {
        let manager = UpdatesManager::from_config(UpdatesConfig {
            event_bus: EventBusConfig {
                backend: EventBusBackend::Kafka,
                ..EventBusConfig::default()
            },
            ..UpdatesConfig::default()
        });
        let error = manager
            .publish_moderation_report_outbox_event(UpdatesEvent::ModerationReportCreated {
                tenant_id: uuid::Uuid::new_v4().to_string(),
                app_id: 9,
                report_id: 11,
                target_type: "user".to_string(),
                target_id: Some("42".to_string()),
                report_status: "open".to_string(),
                event_id: uuid::Uuid::new_v4().to_string(),
            })
            .await
            .expect_err("shared transport fallback must not acknowledge durable outbox event");
        assert!(
            matches!(error, UpdatesStorageError::Unavailable(message) if message.contains("Basu fallback"))
        );
        assert_eq!(
            manager
                .basu_event_bus()
                .expect("fallback bus exists for ordinary writes")
                .pending_len(),
            0,
            "strict moderation publication must not enqueue into fallback Basu"
        );
    }

    #[test]
    fn manager_non_memory_runtime_keeps_placeholder_instances() {
        let manager = UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                storage_backend: UpdatesStorageBackend::Fjall,
                counter_mode: CounterMode::CachedCounter,
                counter_cache_backend: CounterCacheBackend::Redis,
                event_bus: EventBusConfig {
                    backend: EventBusBackend::Kafka,
                    ..EventBusConfig::default()
                },
                redis_seq_queue_enabled: false,
                async_write_enabled: false,
                ..UpdatesConfig::default()
            },
        );
        assert_eq!(
            manager.backend_selection().storage,
            crate::updates::backends::UpdatesStorageRuntime::Fjall
        );
        assert_eq!(
            manager.backend_selection().event_bus,
            crate::updates::backends::UpdatesEventBusRuntime::Kafka
        );
        assert!(manager.basu_event_bus().is_some());
        assert!(manager.event_bus_producer().is_some());
    }

    #[test]
    fn manager_record_qts_update_publishes_write_qts_event_to_basu() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_qts_update_for_app_device(9, 42, 3, 7, 15, UkUpdate { kind: None });

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WriteQts(message) => {
                assert_eq!(message.app_id, 9);
                assert_eq!(message.channel_id, None);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 3);
                assert_eq!(message.seq, 15);
                assert_eq!(message.qts, 7);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn write_pts_update_push_preserves_message_update_payload() {
        let manager = UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                storage_backend: UpdatesStorageBackend::Memory,
                ..UpdatesConfig::default()
            },
        );
        let update = pts_update(1, 1);

        manager.write_pts_update(9, 42, 3, 1, 11, update.clone());

        let bus = manager
            .basu_event_bus()
            .expect("memory backend should publish through Basu");
        let batch = bus.poll_batch(10).expect("poll push event");
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::PushNotification(notification) => {
                let message = notification
                    .update_message
                    .as_ref()
                    .expect("PTS push must retain the message update");
                assert_eq!(message.update, update);
            }
            other => panic!("expected PushNotification, got {other:?}"),
        }
    }

    #[test]
    fn manager_record_user_update_routes_to_async_event_path_when_enabled() {
        let manager = UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                async_write_enabled: true,
                ..UpdatesConfig::default()
            },
        );
        manager.record_user_update_for_app_device(9, 42, 3, 11, 21, pts_update(11, 1));

        let stored = manager.legacy_state.updates_since(42, 0);
        assert!(
            stored.updates.is_empty(),
            "async mode should not write into legacy state directly"
        );

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WritePts(message) => {
                assert_eq!(message.app_id, 9);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 3);
                assert_eq!(message.pts, 11);
                assert_eq!(message.seq, 21);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_new_message_is_immediately_visible_to_difference_in_async_mode() {
        let manager = UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                storage_backend: UpdatesStorageBackend::Memory,
                async_write_enabled: true,
                ..UpdatesConfig::default()
            },
        );
        let state = manager.next_user_state_for_app(9, 42);
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewMessage(
                im_protocol::protocol::UpdateNewMessageCtor {
                    message: None,
                    pts: state.pts as i32,
                    pts_count: 1,
                },
            )),
        };

        manager.record_user_update_for_app_device(9, 42, 3, state.pts, state.seq, update);

        let difference = manager
            .compute_get_difference(
                9,
                42,
                3,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: None,
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("new message should be visible to getDifference immediately");
        let update_count = match difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(payload)) => {
                payload.new_messages.len() + payload.other_updates.len()
            }
            Some(updates_difference::Kind::UpdatesDifferenceSlice(payload)) => {
                payload.new_messages.len() + payload.other_updates.len()
            }
            other => panic!("expected non-empty difference, got {other:?}"),
        };
        assert_eq!(update_count, 1);

        let bus = manager
            .basu_event_bus()
            .expect("default manager should still publish async write event");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        assert!(matches!(batch[0], UpdatesEvent::WritePts(_)));
    }

    #[test]
    fn manager_record_user_update_uses_update_pts_count_in_direct_backend_path() {
        let manager = UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                storage_backend: UpdatesStorageBackend::Memory,
                async_write_enabled: true,
                ..UpdatesConfig::default()
            },
        );
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateDeleteMessages(
                im_protocol::protocol::UpdateDeleteMessagesCtor {
                    messages: vec![7, 8, 9],
                    pts: 3,
                    pts_count: 3,
                    app_id: Some(9),
                },
            )),
        };

        manager.record_user_update_for_app_device(9, 42, 3, 3, 1, update);

        let backend = manager
            .new_backend
            .as_ref()
            .expect("memory backend should be active");
        let persisted = backend
            .pts_message_store
            .list_pts_messages_since(
                UpdatePartitionKey::User {
                    app_id: 9,
                    user_id: 42,
                },
                0,
            )
            .expect("persisted PTS messages should be readable");

        assert_eq!(persisted.len(), 1);
        assert_eq!(persisted[0].pts_count, 3);
        assert_eq!(persisted[0].qts_count, 0);
    }

    #[test]
    fn channel_pts_update_is_rejected_by_user_pts_entry() {
        let manager = UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                storage_backend: UpdatesStorageBackend::Memory,
                async_write_enabled: false,
                ..UpdatesConfig::default()
            },
        );
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                UpdateDeleteChannelMessagesCtor {
                    channel_id: 777,
                    messages: vec![1001],
                    pts: 3,
                    pts_count: 1,
                },
            )),
        };

        manager.record_user_update_for_app_device(9, 42, 3, 3, 1, update);

        let backend = manager
            .new_backend
            .as_ref()
            .expect("memory backend should be active");
        let persisted = backend
            .pts_message_store
            .list_pts_messages_since(
                UpdatePartitionKey::User {
                    app_id: 9,
                    user_id: 42,
                },
                0,
            )
            .expect("persisted PTS messages should be readable");
        assert!(
            persisted.is_empty(),
            "ChannelPts update must not be written into User PTS"
        );

        let difference = manager
            .compute_get_difference(
                9,
                42,
                3,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: None,
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("empty difference should still be valid");
        match difference.kind {
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(_)) => {}
            other => panic!("unexpected difference after rejected ChannelPts entry: {other:?}"),
        }
    }

    #[test]
    fn account_pts_update_is_rejected_by_channel_pts_entry() {
        let manager = UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                storage_backend: UpdatesStorageBackend::Memory,
                async_write_enabled: false,
                ..UpdatesConfig::default()
            },
        );
        let app_id = 9;
        let channel_id = 777;
        let device_id = 3;
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewMessage(
                im_protocol::protocol::UpdateNewMessageCtor {
                    message: None,
                    pts: 3,
                    pts_count: 1,
                },
            )),
        };

        manager.record_channel_update_for_app_device(app_id, channel_id, device_id, 3, 1, update);

        let backend = manager
            .new_backend
            .as_ref()
            .expect("memory backend should be active");
        let persisted = backend
            .channel_message_store
            .list_channel_messages_since(UpdatePartitionKey::Channel { app_id, channel_id }, 0)
            .expect("persisted channel messages should be readable");
        assert!(
            persisted.is_empty(),
            "AccountPts update must not be written into Channel PTS"
        );

        let difference = manager
            .compute_get_channel_difference(channel_id, 0, 100)
            .expect("empty channel difference should still be valid");
        match difference.kind {
            Some(im_protocol::protocol::updates_channel_difference::Kind::UpdatesChannelDifferenceEmpty(_)) => {}
            other => panic!("unexpected channel difference after rejected AccountPts entry: {other:?}"),
        }
    }

    #[test]
    fn manager_record_user_update_does_not_set_qts_count_for_pts_message() {
        let manager = UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                storage_backend: UpdatesStorageBackend::Memory,
                async_write_enabled: false,
                ..UpdatesConfig::default()
            },
        );
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewMessage(
                im_protocol::protocol::UpdateNewMessageCtor {
                    message: None,
                    pts: 1,
                    pts_count: 1,
                },
            )),
        };

        manager.record_user_update_for_app_device(9, 42, 3, 1, 1, update);

        let backend = manager
            .new_backend
            .as_ref()
            .expect("memory backend should be active");
        let persisted = backend
            .pts_message_store
            .list_pts_messages_since(
                UpdatePartitionKey::User {
                    app_id: 9,
                    user_id: 42,
                },
                0,
            )
            .expect("persisted PTS messages should be readable");

        assert_eq!(persisted.len(), 1);
        assert_eq!(persisted[0].pts_count, 1);
        assert_eq!(persisted[0].qts_count, 0);
    }

    #[test]
    fn manager_record_user_update_async_mode_falls_back_to_sync_without_bus_instance() {
        let manager = UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                storage_backend: UpdatesStorageBackend::Fjall,
                event_bus: EventBusConfig {
                    backend: EventBusBackend::Kafka,
                    ..EventBusConfig::default()
                },
                async_write_enabled: true,
                ..UpdatesConfig::default()
            },
        );
        manager.record_user_update_for_app_device(9, 42, 3, 11, 21, pts_update(11, 1));

        let bus = manager
            .basu_event_bus()
            .expect("unavailable MQ adapter should fallback to basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        assert!(matches!(batch[0], UpdatesEvent::WritePts(_)));
    }

    #[test]
    fn manager_record_user_update_publishes_write_pts_event_to_basu() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_user_update_for_app_device(9, 42, 3, 11, 21, pts_update(11, 1));

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WritePts(message) => {
                assert_eq!(message.app_id, 9);
                assert_eq!(message.channel_id, None);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 3);
                assert_eq!(message.seq, 21);
                assert_eq!(message.pts, 11);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_write_pts_update_normalizes_scope_and_returns_result() {
        let manager =
            UpdatesManager::with_legacy_backend_forced(Arc::new(UpdateStateManager::new()));
        let normalized_app_id = normalize_app_id(0);
        let result = manager.write_pts_update(0, 42, -3, 11, 21, pts_update(11, 1));
        assert_eq!(result.app_id, normalized_app_id);
        assert_eq!(result.user_id, 42);
        assert_eq!(result.device_id, 0);
        assert_eq!(result.pts, 11);
        assert_eq!(result.seq, 21);

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WritePts(message) => {
                assert_eq!(message.app_id, normalized_app_id);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 0);
                assert_eq!(message.pts, 11);
                assert_eq!(message.seq, 21);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_write_device_seq_update_writes_only_target_device_queue() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));

        let result = manager
            .write_device_seq_update(9, 42, 3, 100, vec![UkUpdate { kind: None }])
            .expect("device seq write should succeed");

        assert_eq!(result.app_id, 9);
        assert_eq!(result.user_id, 42);
        assert_eq!(result.device_id, 3);
        assert_eq!(result.seq_start, 1);
        assert_eq!(result.seq, 1);
        assert_eq!(result.enqueued_messages.len(), 1);

        let backend = manager
            .new_backend
            .as_ref()
            .expect("forced new backend should exist");
        let user_partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let target_device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        let other_device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 4,
        };

        assert!(backend
            .seq_queue_store
            .get_after(user_partition, 0, 10)
            .unwrap()
            .is_empty());
        let target = backend
            .seq_queue_store
            .get_after(target_device_partition, 0, 10)
            .unwrap();
        assert_eq!(target.len(), 1);
        assert_eq!(target[0].seq, 1);
        assert!(backend
            .seq_queue_store
            .get_after(other_device_partition, 0, 10)
            .unwrap()
            .is_empty());

        assert_eq!(
            backend
                .delivery_seq_counter
                .current_delivery_seq(target_device_partition)
                .unwrap(),
            1
        );
        assert_eq!(
            backend
                .delivery_seq_counter
                .current_delivery_seq(user_partition)
                .unwrap(),
            0
        );
        assert_eq!(
            backend
                .account_seq_counter
                .current_account_seq(user_partition)
                .unwrap(),
            0
        );

        let bus = manager
            .basu_event_bus()
            .expect("forced memory backend should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::PushNotification(notification) => {
                assert_eq!(notification.app_id, 9);
                assert_eq!(notification.user_id, 42);
                assert_eq!(notification.device_ids, vec![3]);
                assert_eq!(notification.push_type, PushType::DeviceSeqUpdate);
                assert_eq!(notification.seq, Some(1));
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_enqueues_seq_overflow_cleanup_from_max_seq_messages() {
        let mut config = UpdatesConfig {
            storage_backend: crate::updates::config::UpdatesStorageBackend::Memory,
            max_seq_messages: 2,
            ..UpdatesConfig::default()
        };
        config.cleanup_enabled = true;
        let manager = UpdatesManager::with_config(Arc::new(UpdateStateManager::new()), config);

        manager
            .write_device_seq_update(
                9,
                42,
                3,
                100,
                vec![
                    UkUpdate { kind: None },
                    UkUpdate { kind: None },
                    UkUpdate { kind: None },
                ],
            )
            .expect("device seq write should succeed");

        let tasks = manager.pending_cleanup_tasks(10);
        assert!(tasks
            .iter()
            .any(|task| task.task_type == CleanupTaskType::SeqOverflowCleanup
                && task.parameters.contains("\"before_seq\":2")
                && task.parameters.contains("\"max_seq_messages\":2")));
    }

    #[test]
    fn manager_enqueues_l2_retention_cleanup_from_pts_and_qts_limits() {
        let config = UpdatesConfig {
            storage_backend: crate::updates::config::UpdatesStorageBackend::Memory,
            max_pts_messages_per_user: 2,
            max_qts_messages: 1,
            ..UpdatesConfig::default()
        };
        let manager = UpdatesManager::with_config(Arc::new(UpdateStateManager::new()), config);

        manager.record_user_update_for_app_device(9, 42, 3, 3, 0, pts_update(3, 1));
        manager.record_qts_update_for_app_device(9, 42, 3, 2, 0, UkUpdate { kind: None });

        let tasks = manager.pending_cleanup_tasks(10);
        assert!(tasks
            .iter()
            .any(|task| task.task_type == CleanupTaskType::PtsCountCleanup
                && task.partition
                    == (UpdatePartitionKey::User {
                        app_id: 9,
                        user_id: 42
                    })
                && task.parameters.contains("\"max_pts\":1")));
        assert!(tasks
            .iter()
            .any(|task| task.task_type == CleanupTaskType::PtsCountCleanup
                && task.partition
                    == (UpdatePartitionKey::Device {
                        app_id: 9,
                        user_id: 42,
                        device_id: 3,
                    })
                && task.parameters.contains("\"max_qts\":1")));
    }

    #[test]
    fn manager_enqueues_channel_retention_cleanup_from_active_limit() {
        let config = UpdatesConfig {
            storage_backend: crate::updates::config::UpdatesStorageBackend::Memory,
            active_channel_message_limit: 2,
            cluster_total_shards: 1,
            ..UpdatesConfig::default()
        };
        let manager = UpdatesManager::with_config(Arc::new(UpdateStateManager::new()), config);

        manager.record_channel_update_for_app_device(
            9,
            777,
            3,
            3,
            0,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                    UpdateDeleteChannelMessagesCtor {
                        channel_id: 777,
                        messages: vec![1001],
                        pts: 3,
                        pts_count: 1,
                    },
                )),
            },
        );

        let tasks = manager.pending_cleanup_tasks(10);
        assert!(tasks.iter().any(
            |task| task.task_type == CleanupTaskType::ChannelActiveCleanup
                && task.partition
                    == (UpdatePartitionKey::Channel {
                        app_id: 9,
                        channel_id: 777,
                    })
                && task.parameters.contains("\"before_pts\":2")
                && task
                    .parameters
                    .contains("\"active_channel_message_limit\":2")
        ));
    }

    #[test]
    fn manager_enqueues_channel_retention_cleanup_from_inactive_limit() {
        let config = UpdatesConfig {
            storage_backend: crate::updates::config::UpdatesStorageBackend::Memory,
            inactive_channel_message_limit: 1,
            cluster_total_shards: 1,
            ..UpdatesConfig::default()
        };
        let manager = UpdatesManager::with_config(Arc::new(UpdateStateManager::new()), config);

        manager.enqueue_inactive_channel_retention_cleanup(9, 777, 3);

        let tasks = manager.pending_cleanup_tasks(10);
        assert!(tasks.iter().any(
            |task| task.task_type == CleanupTaskType::ChannelInactiveCleanup
                && task.partition
                    == (UpdatePartitionKey::Channel {
                        app_id: 9,
                        channel_id: 777,
                    })
                && task.parameters.contains("\"before_pts\":3")
                && task
                    .parameters
                    .contains("\"inactive_channel_message_limit\":1")
        ));
    }

    #[test]
    fn manager_build_cleanup_coordinator_consumes_scan_interval_and_task_timeout_config() {
        let config = UpdatesConfig {
            storage_backend: crate::updates::config::UpdatesStorageBackend::Memory,
            cleanup_enabled: true,
            cleanup_scan_interval_minutes: 2,
            cleanup_task_timeout_seconds: 17,
            cleanup_batch_size: 4,
            cleanup_task_retry_limit: 5,
            failed_task_retention_days: 2,
            ..UpdatesConfig::default()
        };
        let manager = UpdatesManager::with_config(Arc::new(UpdateStateManager::new()), config);

        let coordinator = manager
            .build_cleanup_coordinator()
            .expect("cleanup coordinator should be built when enabled");

        assert_eq!(coordinator.config().scan_interval, Duration::from_secs(120));
        assert_eq!(coordinator.config().task_timeout, Duration::from_secs(17));
        assert_eq!(coordinator.config().batch_size, 4);
        assert_eq!(coordinator.config().failed_batch_size, 4);
        assert_eq!(coordinator.config().max_retries, 5);
        assert_eq!(coordinator.config().completed_retention_seconds, 2 * 86_400);
    }

    #[test]
    fn manager_cleanup_scanner_uses_real_l2_retention_candidates() {
        let config = UpdatesConfig {
            storage_backend: crate::updates::config::UpdatesStorageBackend::Memory,
            cleanup_enabled: true,
            pts_retention_days: 1,
            cleanup_batch_size: 8,
            ..UpdatesConfig::default()
        };
        let manager = UpdatesManager::with_config(Arc::new(UpdateStateManager::new()), config);
        let _ = manager.write_pts_update(9, 42, 7, 0, 0, pts_update(1, 1));
        let backend = manager
            .trait_bundle()
            .expect("memory trait bundle should be available");
        let scanner = RetentionCleanupScanner::with_clock(
            Arc::new(PtsRetentionCandidateProvider::new(Arc::clone(
                &backend.pts_message_store,
            ))),
            Arc::clone(&backend.cleanup_task_store),
            86_400,
            8,
            None,
            Arc::new(|| current_unix_timestamp_seconds().saturating_add(86_401)),
        );
        scanner
            .scan()
            .expect("retention scanner should use real PTS store");
        let tasks = manager.pending_cleanup_tasks(10);

        assert!(
            tasks.iter().any(|task| {
                task.task_type == CleanupTaskType::PtsTimeCleanup
                    && task.partition
                        == (UpdatePartitionKey::User {
                            app_id: 9,
                            user_id: 42,
                        })
                    && task.parameters.contains("cutoff_unix_seconds")
            }),
            "cleanup scanner must use real L2 PTS message timestamps instead of an empty provider"
        );
    }

    #[test]
    fn manager_replay_device_seq_updates_returns_unacked_l1_queue_without_advancing_account_seq() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));

        manager
            .write_device_seq_update(
                9,
                42,
                3,
                100,
                vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
            )
            .expect("device seq write should succeed");

        let replay = manager
            .replay_device_seq_updates(9, 42, 3, 1)
            .expect("device seq replay should succeed");

        assert_eq!(replay.len(), 1);
        assert_eq!(replay[0].device_id, 3);
        assert_eq!(replay[0].seq, 2);
        assert_eq!(replay[0].delivery_seq, Some(2));
        assert_eq!(replay[0].account_seq, None);

        let backend = manager
            .new_backend
            .as_ref()
            .expect("forced new backend should exist");
        let target_device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        let queued = backend
            .seq_queue_store
            .get_after(target_device_partition, 0, 10)
            .unwrap();
        assert_eq!(
            queued.len(),
            2,
            "manager replay is non-destructive and leaves L1 queue for ACK cleanup"
        );
        assert_eq!(
            backend
                .delivery_seq_counter
                .current_delivery_seq(target_device_partition)
                .unwrap(),
            2
        );
        assert_eq!(
            backend
                .account_seq_counter
                .current_account_seq(UpdatePartitionKey::User {
                    app_id: 9,
                    user_id: 42,
                })
                .unwrap(),
            0
        );
    }

    #[test]
    fn manager_confirm_delivery_advances_cursor_and_cleans_acknowledged_items() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));
        let metrics = Arc::new(SystemMetrics::default());
        manager.set_system_metrics(metrics.clone());

        manager
            .write_device_seq_update(
                9,
                42,
                3,
                100,
                vec![
                    UkUpdate { kind: None },
                    UkUpdate { kind: None },
                    UkUpdate { kind: None },
                ],
            )
            .expect("device seq write should succeed");
        let backend = manager
            .new_backend
            .as_ref()
            .expect("forced new backend should exist");
        let device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };

        assert_eq!(backend.seq_queue_store.count(device_partition).unwrap(), 3);

        let result = manager
            .confirm_delivery(9, 42, 3, 2)
            .expect("confirm delivery should succeed");

        assert_eq!(result.last_pushed_seq, 2);
        assert_eq!(result.deleted_count, 2);
        assert_eq!(
            backend
                .device_push_progress
                .get_last_pushed_seq(device_partition)
                .unwrap(),
            2
        );
        let remaining = backend
            .seq_queue_store
            .get_after(device_partition, 0, 10)
            .unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].seq, 3);

        let replay_after_ack = manager
            .replay_device_seq_updates(9, 42, 3, 0)
            .expect("device seq replay after ACK should succeed");
        assert_eq!(
            replay_after_ack.len(),
            1,
            "replay after ACK must not repeat acknowledged L1 queue items"
        );
        assert_eq!(replay_after_ack[0].seq, 3);
        assert_eq!(metrics.updates.l1_write_total.load(Ordering::Relaxed), 3);
        assert_eq!(metrics.updates.l1_ack_total.load(Ordering::Relaxed), 1);
        assert_eq!(metrics.updates.l1_queue_size.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn manager_confirm_delivery_is_idempotent_and_monotonic() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));

        manager
            .write_device_seq_update(
                9,
                42,
                3,
                100,
                vec![
                    UkUpdate { kind: None },
                    UkUpdate { kind: None },
                    UkUpdate { kind: None },
                    UkUpdate { kind: None },
                ],
            )
            .expect("device seq write should succeed");
        let backend = manager
            .new_backend
            .as_ref()
            .expect("forced new backend should exist");
        let device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };

        let first = manager
            .confirm_delivery(9, 42, 3, 3)
            .expect("first ack should succeed");
        let duplicate = manager
            .confirm_delivery(9, 42, 3, 3)
            .expect("duplicate ack should succeed");
        let stale = manager
            .confirm_delivery(9, 42, 3, 2)
            .expect("stale ack should succeed");
        let later = manager
            .confirm_delivery(9, 42, 3, 4)
            .expect("later ack should succeed");

        assert_eq!(first.last_pushed_seq, 3);
        assert_eq!(duplicate.last_pushed_seq, 3);
        assert_eq!(stale.last_pushed_seq, 3);
        assert_eq!(later.last_pushed_seq, 4);
        assert_eq!(
            backend
                .device_push_progress
                .get_last_pushed_seq(device_partition)
                .unwrap(),
            4
        );
        assert!(backend
            .seq_queue_store
            .get_after(device_partition, 0, 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn delivery_seq_jump_does_not_delete_new_l1_items() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let device_partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        let backend = manager
            .new_backend
            .as_ref()
            .expect("forced new backend should exist");

        manager
            .write_device_seq_update(
                app_id,
                user_id,
                device_id,
                100,
                vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
            )
            .expect("initial l1 write should succeed");
        manager
            .confirm_delivery(app_id, user_id, device_id, 2)
            .expect("old segment ack should succeed");
        assert!(
            backend
                .seq_queue_store
                .get_after(device_partition, 0, 10)
                .expect("queue should be readable")
                .is_empty(),
            "old ack should clean only the old segment"
        );

        backend
            .delivery_seq_counter
            .reset_delivery_seq(device_partition)
            .expect("reset should prepare simulated recovery");
        for _ in 0..128 {
            backend
                .delivery_seq_counter
                .next_delivery_seq(device_partition)
                .expect("simulated recovery should jump to DB watermark");
        }

        manager
            .write_device_seq_update(
                app_id,
                user_id,
                device_id,
                101,
                vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
            )
            .expect("post-jump l1 write should succeed");
        let queued = backend
            .seq_queue_store
            .get_after(device_partition, 0, 10)
            .expect("post-jump queue should be readable");
        assert_eq!(queued.len(), 2);
        assert_eq!(queued[0].delivery_seq, Some(129));
        assert_eq!(queued[1].delivery_seq, Some(130));

        let stale = manager
            .confirm_delivery(app_id, user_id, device_id, 2)
            .expect("stale old-segment ack should remain idempotent");
        assert_eq!(stale.last_pushed_seq, 2);
        assert_eq!(
            stale.deleted_count, 0,
            "stale ACK below the old cursor must not delete post-jump items"
        );
        let remaining = backend
            .seq_queue_store
            .get_after(device_partition, 0, 10)
            .expect("queue should still contain post-jump items");
        assert_eq!(remaining.len(), 2);
        assert_eq!(remaining[0].delivery_seq, Some(129));
        assert_eq!(remaining[1].delivery_seq, Some(130));

        let ack_after_jump = manager
            .confirm_delivery(app_id, user_id, device_id, 129)
            .expect("post-jump ack should delete only acknowledged post-jump item");
        assert_eq!(ack_after_jump.last_pushed_seq, 129);
        assert_eq!(ack_after_jump.deleted_count, 1);
        let remaining = backend
            .seq_queue_store
            .get_after(device_partition, 0, 10)
            .expect("one post-jump item should remain");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].delivery_seq, Some(130));
    }

    #[test]
    fn manager_confirm_delivery_msg_id_uses_registered_delivery_seq_mapping() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));

        manager
            .write_device_seq_update(
                9,
                42,
                3,
                100,
                vec![
                    UkUpdate { kind: None },
                    UkUpdate { kind: None },
                    UkUpdate { kind: None },
                ],
            )
            .expect("device seq write should succeed");
        manager
            .register_delivery_msg_id(9, 42, 3, 8_000, 2)
            .expect("register delivery msg id should succeed");

        let backend = manager
            .new_backend
            .as_ref()
            .expect("forced new backend should exist");
        let device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };

        let result = manager
            .confirm_delivery_msg_id(9, 42, 3, 8_000)
            .expect("msg_id ack should succeed");
        assert_eq!(result.acked_seq, 2);
        assert_eq!(result.last_pushed_seq, 2);
        assert_eq!(result.deleted_count, 2);
        assert_eq!(
            backend
                .device_push_progress
                .get_last_pushed_seq(device_partition)
                .unwrap(),
            2
        );

        let remaining = backend
            .seq_queue_store
            .get_after(device_partition, 0, 10)
            .unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].seq, 3);

        let duplicate = manager
            .confirm_delivery_msg_id(9, 42, 3, 8_000)
            .expect("duplicate msg_id ack should succeed");
        assert_eq!(duplicate.last_pushed_seq, 2);
        assert_eq!(duplicate.deleted_count, 0);
    }

    #[test]
    fn repeating_delivery_ack_cleans_rows_left_after_cursor_commit() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));
        manager
            .write_device_seq_update(
                9,
                42,
                3,
                100,
                vec![
                    UkUpdate { kind: None },
                    UkUpdate { kind: None },
                    UkUpdate { kind: None },
                ],
            )
            .expect("enqueue three deliveries");
        manager
            .register_delivery_msg_id(9, 42, 3, 8_000, 2)
            .expect("register the transport ID");
        let stores = manager.new_backend.as_ref().expect("shared updates stores");
        let partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        // Reproduce persisted state after the cursor write succeeded but queue deletion failed.
        stores
            .device_push_progress
            .advance_last_pushed_seq(partition, 2)
            .expect("persist the ACK cursor");
        assert_eq!(stores.seq_queue_store.count(partition).unwrap(), 3);

        let recovered = manager
            .confirm_delivery_msg_id(9, 42, 3, 8_000)
            .expect("retry the original transport ACK");
        assert_eq!(recovered.last_pushed_seq, 2);
        assert_eq!(recovered.deleted_count, 2);
        let remaining = stores.seq_queue_store.get_after(partition, 0, 10).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].delivery_seq, Some(3));

        let repeated = manager
            .confirm_delivery_msg_id(9, 42, 3, 8_000)
            .expect("successful retries remain idempotent");
        assert_eq!(repeated.deleted_count, 0);
    }

    #[test]
    fn manager_confirm_delivery_msg_id_rejects_unknown_mapping_without_advancing_cursor() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));
        manager
            .write_device_seq_update(9, 42, 3, 100, vec![UkUpdate { kind: None }])
            .expect("device seq write should succeed");

        let error = manager
            .confirm_delivery_msg_id(9, 42, 3, 8_404)
            .expect_err("unknown msg_id should fail");
        assert!(matches!(error, UpdatesStorageError::QueryFailed(_)));

        let backend = manager
            .new_backend
            .as_ref()
            .expect("forced new backend should exist");
        let device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        assert_eq!(
            backend
                .device_push_progress
                .get_last_pushed_seq(device_partition)
                .unwrap(),
            0
        );
        assert_eq!(backend.seq_queue_store.count(device_partition).unwrap(), 1);
    }

    #[test]
    fn two_managers_sharing_backend_can_confirm_same_l1_msg_id() {
        let shared_backend = shared_memory_trait_bundle();
        let writer_manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let ack_manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };

        writer_manager
            .write_device_seq_update(9, 42, 3, 100, vec![UkUpdate { kind: None }])
            .expect("device seq write should succeed");
        writer_manager
            .register_delivery_msg_id(9, 42, 3, 8_000, 1)
            .expect("register delivery msg id should succeed");

        let result = ack_manager
            .confirm_delivery_msg_id(9, 42, 3, 8_000)
            .expect("shared backend msg_id ack should succeed");

        assert_eq!(result.acked_seq, 1);
        assert_eq!(result.last_pushed_seq, 1);
        assert_eq!(
            shared_backend
                .device_push_progress
                .get_last_pushed_seq(device_partition)
                .unwrap(),
            1
        );
        assert!(shared_backend
            .seq_queue_store
            .get_after(device_partition, 1, 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn expired_delivery_msg_id_mapping_is_rejected_without_advancing_cursor() {
        let shared_backend = shared_memory_trait_bundle();
        let writer_manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let ack_manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };

        writer_manager
            .write_device_seq_update(9, 42, 3, 100, vec![UkUpdate { kind: None }])
            .expect("device seq write should succeed");
        shared_backend
            .delivery_msg_id_map_store
            .put_mapping(DeliveryMsgIdMapping {
                app_id: 9,
                user_id: 42,
                device_id: 3,
                msg_id: 8_000,
                delivery_seq: 1,
                created_at: 1_000,
                expires_at: 1_001,
            })
            .expect("expired mapping insert should succeed");

        let error = ack_manager
            .confirm_delivery_msg_id(9, 42, 3, 8_000)
            .expect_err("expired msg_id should fail");
        assert!(matches!(error, UpdatesStorageError::QueryFailed(_)));
        assert_eq!(
            shared_backend
                .device_push_progress
                .get_last_pushed_seq(device_partition)
                .unwrap(),
            0
        );
        assert_eq!(
            shared_backend
                .seq_queue_store
                .count(device_partition)
                .unwrap(),
            1
        );
    }

    #[test]
    fn expired_delivery_msg_id_mapping_after_gc_does_not_advance_cursor() {
        let shared_backend = shared_memory_trait_bundle();
        let writer_manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let ack_manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };

        writer_manager
            .write_device_seq_update(9, 42, 3, 100, vec![UkUpdate { kind: None }])
            .expect("device seq write should succeed");
        shared_backend
            .delivery_msg_id_map_store
            .put_mapping(DeliveryMsgIdMapping {
                app_id: 9,
                user_id: 42,
                device_id: 3,
                msg_id: 8_000,
                delivery_seq: 1,
                created_at: 1_000,
                expires_at: 1_001,
            })
            .expect("expired mapping insert should succeed");

        let removed = shared_backend
            .delivery_msg_id_map_store
            .delete_expired_mappings(1_001)
            .expect("expired mapping gc should succeed");
        assert_eq!(removed, 1);

        let error = ack_manager
            .confirm_delivery_msg_id(9, 42, 3, 8_000)
            .expect_err("gc removed msg_id should fail");
        assert!(matches!(error, UpdatesStorageError::QueryFailed(_)));
        assert_eq!(
            shared_backend
                .device_push_progress
                .get_last_pushed_seq(device_partition)
                .unwrap(),
            0
        );
        assert_eq!(
            shared_backend
                .seq_queue_store
                .count(device_partition)
                .unwrap(),
            1
        );
    }

    #[test]
    fn manager_publish_device_lifecycle_events_normalizes_scope_and_publishes_to_basu() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let normalized_app_id = normalize_app_id(0);

        manager.publish_device_online_for_app(0, 42, -3);
        manager.publish_device_offline_for_app(0, 42, -3);
        manager.publish_device_logout_for_app(0, 42, -3);

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 3);
        match &batch[0] {
            UpdatesEvent::DeviceOnline {
                app_id,
                user_id,
                device_id,
            } => {
                assert_eq!(*app_id, normalized_app_id);
                assert_eq!(*user_id, 42);
                assert_eq!(*device_id, 0);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
        match &batch[1] {
            UpdatesEvent::DeviceOffline {
                app_id,
                user_id,
                device_id,
            } => {
                assert_eq!(*app_id, normalized_app_id);
                assert_eq!(*user_id, 42);
                assert_eq!(*device_id, 0);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
        match &batch[2] {
            UpdatesEvent::DeviceLogout {
                app_id,
                user_id,
                device_id,
            } => {
                assert_eq!(*app_id, normalized_app_id);
                assert_eq!(*user_id, 42);
                assert_eq!(*device_id, 0);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_write_pts_then_get_difference_remains_consistent() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;

        let seeded = manager.next_user_state(user_id);
        let _ = manager.write_pts_update(
            app_id,
            user_id,
            device_id,
            seeded.pts,
            seeded.seq,
            pts_update(seeded.pts as i32, 1),
        );

        let difference = manager
            .compute_get_difference(
                app_id,
                user_id,
                device_id,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: None,
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("difference should succeed");

        let updates_count = match difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => value.other_updates.len(),
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                value.other_updates.len()
            }
            other => panic!("unexpected difference kind: {:?}", other),
        };
        assert_eq!(updates_count, 1);
    }

    #[test]
    fn manager_get_difference_reads_pts_written_by_other_node_to_shared_backend() {
        let shared_backend = shared_memory_trait_bundle();
        let writer_bus = InMemoryBasuEventBus::new();
        let writer_consumer = WriteEventConsumer::with_backend(
            writer_bus.clone(),
            Arc::new(UpdateStateManager::new()),
            shared_backend.clone(),
            Arc::clone(&shared_backend.qts_counter),
        );
        let reader_manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };

        let before = reader_manager
            .compute_get_difference(app_id, user_id, device_id, &request)
            .expect("empty shared backend difference should succeed");
        match before.kind {
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(_)) => {}
            other => panic!("unexpected pre-write difference kind: {:?}", other),
        }

        let event = build_write_pts_event(app_id, user_id, device_id, 1, 1, pts_update(1, 1));
        writer_bus
            .publish(event.clone())
            .expect("shared backend write event should publish");
        writer_bus
            .publish(event)
            .expect("duplicate shared backend write event should publish");
        assert_eq!(writer_consumer.consume_once(10), 2);

        let after = reader_manager
            .compute_get_difference(app_id, user_id, device_id, &request)
            .expect("reader node should read difference from shared backend");
        let updates_count = match after.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => value.other_updates.len(),
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                value.other_updates.len()
            }
            other => panic!("unexpected post-write difference kind: {:?}", other),
        };
        assert_eq!(updates_count, 1);

        let key = UpdatePartitionKey::User { app_id, user_id };
        assert_eq!(shared_backend.pts_counter.current_pts(key).unwrap(), 1);
        assert_eq!(shared_backend.pts_message_store.count_pts(key).unwrap(), 1);
    }

    #[test]
    fn manager_record_channel_update_publishes_write_channel_event_to_basu() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_channel_update_for_app_device(9, 777, 3, 5, 0, UkUpdate { kind: None });

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WriteChannel(message) => {
                assert_eq!(message.app_id, 9);
                assert_eq!(message.channel_id, Some(777));
                assert_eq!(message.user_id, 0);
                assert_eq!(message.device_id, 3);
                assert_eq!(message.pts, 5);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_requires_immediate_difference_visibility_matches_whitelist() {
        let whitelist_cases = [
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                    message: None,
                    pts: 1,
                    pts_count: 1,
                })),
            },
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateDeleteMessages(
                    UpdateDeleteMessagesCtor {
                        messages: vec![],
                        pts: 1,
                        pts_count: 1,
                        app_id: None,
                    },
                )),
            },
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateDialogUnreadMark(
                    UpdateDialogUnreadMarkCtor {
                        unread: Some(true),
                        peer: None,
                        saved_peer_id: None,
                    },
                )),
            },
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateDialogPinned(
                    UpdateDialogPinnedCtor {
                        pinned: Some(true),
                        folder_id: None,
                        peer: None,
                    },
                )),
            },
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePinnedDialogs(
                    UpdatePinnedDialogsCtor {
                        folder_id: None,
                        order: vec![],
                    },
                )),
            },
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateFolderPeers(UpdateFolderPeersCtor {
                    folder_peers: vec![],
                    pts: 1,
                    pts_count: 1,
                })),
            },
            UkUpdate {
                kind: Some(uk_update::Kind::UpdatePtsChanged(UpdatePtsChangedCtor {})),
            },
        ];

        for update in whitelist_cases {
            assert!(
                UpdatesManager::requires_immediate_difference_visibility(&update),
                "expected immediate visibility for {:?}",
                update.kind
            );
        }

        let non_whitelist_cases = [
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateReadHistoryInbox(
                    UpdateReadHistoryInboxCtor {
                        folder_id: None,
                        peer: None,
                        top_msg_id: None,
                        max_id: 1,
                        still_unread_count: 0,
                        pts: 1,
                        pts_count: 1,
                        ..Default::default()
                    },
                )),
            },
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateReadChannelInbox(
                    UpdateReadChannelInboxCtor {
                        folder_id: None,
                        channel_id: 777,
                        max_id: 1,
                        still_unread_count: 0,
                        pts: 1,
                    },
                )),
            },
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateReadMessagesContents(
                    UpdateReadMessagesContentsCtor {
                        messages: vec![],
                        pts: 1,
                        pts_count: 1,
                        date: None,
                    },
                )),
            },
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateChannelReadMessagesContents(
                    UpdateChannelReadMessagesContentsCtor {
                        channel_id: 777,
                        top_msg_id: None,
                        saved_peer_id: None,
                        messages: vec![],
                    },
                )),
            },
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateDialogState(UpdateDialogStateCtor {
                    peer: None,
                    top_message: 1,
                    read_inbox_max: 1,
                    read_outbox_max: 0,
                    unread_count: 0,
                    unread_mentions: 0,
                    unread_reactions: 0,
                    pts: 1,
                    folder_id: 0,
                    ttl_period: None,
                    has_draft: false,
                    pinned_order: 0,
                    is_pinned: false,
                    is_unread_mark: false,
                    notify_mute_until: None,
                    updated_at: 0,
                })),
            },
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateChannelTooLong(
                    UpdateChannelTooLongCtor {
                        channel_id: 777,
                        pts: Some(1),
                    },
                )),
            },
        ];

        for update in non_whitelist_cases {
            assert!(
                !UpdatesManager::requires_immediate_difference_visibility(&update),
                "expected async-safe visibility for {:?}",
                update.kind
            );
        }
    }

    #[test]
    fn manager_push_realtime_for_app_device_builds_update_short_and_publishes_realtime_event() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let normalized_app_id = normalize_app_id(0);
        let before = manager.compute_get_state(normalized_app_id, 42, 0);

        let packet = manager.push_realtime_for_app_device(0, 42, -3, UkUpdate { kind: None });
        match packet.kind {
            Some(uk_updates::Kind::UpdateShort(inner)) => {
                assert!(inner.update.is_some());
                assert!(inner.date >= 0);
            }
            other => panic!("unexpected packet kind: {:?}", other),
        }

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::PushNotification(notification) => {
                assert_eq!(notification.app_id, normalized_app_id);
                assert_eq!(notification.user_id, 42);
                assert_eq!(notification.device_ids, vec![0]);
                assert_eq!(
                    notification.push_type,
                    crate::updates::types::PushType::Realtime
                );
            }
            other => panic!("unexpected updates event: {:?}", other),
        }

        let after = manager.compute_get_state(normalized_app_id, 42, 0);
        assert_eq!(after.pts, before.pts);
        assert_eq!(after.qts, before.qts);
        assert_eq!(after.seq, before.seq);
        assert!(manager.legacy_state.updates_since(42, 0).updates.is_empty());
        assert!(manager
            .legacy_state
            .qts_updates_since_for_app_device(normalized_app_id, 42, 0, 0)
            .updates
            .is_empty());
    }

    #[test]
    fn manager_push_realtime_for_app_defaults_device_id_to_zero() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let _packet = manager.push_realtime_for_app(9, 42, UkUpdate { kind: None });

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::PushNotification(notification) => {
                assert_eq!(notification.app_id, 9);
                assert_eq!(notification.user_id, 42);
                assert_eq!(notification.device_ids, vec![0]);
                assert_eq!(
                    notification.push_type,
                    crate::updates::types::PushType::Realtime
                );
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    fn typing_update() -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateUserTyping(
                im_protocol::protocol::UpdateUserTypingCtor {
                    user_id: 7,
                    top_msg_id: Some(1),
                    action: Some(im_protocol::protocol::SendMessageAction {
                        kind: Some(
                            im_protocol::protocol::send_message_action::Kind::SendMessageTypingAction(
                                im_protocol::protocol::SendMessageTypingActionCtor {},
                            ),
                        ),
                    }),
                },
            )),
        }
    }

    #[test]
    fn record_user_update_realtime_without_envelope_is_rejected_not_l0() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let user_partition = UpdatePartitionKey::User { app_id, user_id };
        let device_partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };

        manager.record_user_update_for_app_device(
            app_id,
            user_id,
            device_id,
            11,
            21,
            typing_update(),
        );

        let backend = manager
            .new_backend
            .as_ref()
            .expect("forced new backend should exist");
        assert_eq!(
            backend.pts_message_store.count_pts(user_partition).unwrap(),
            0
        );
        assert_eq!(
            backend
                .qts_message_store
                .count_qts(device_partition)
                .unwrap(),
            0
        );
        assert_eq!(backend.seq_queue_store.count(device_partition).unwrap(), 0);
        assert_eq!(backend.pts_counter.current_pts(user_partition).unwrap(), 0);
        assert_eq!(
            backend
                .account_seq_counter
                .current_account_seq(user_partition)
                .unwrap(),
            0
        );
        assert_eq!(
            backend
                .delivery_seq_counter
                .current_delivery_seq(device_partition)
                .unwrap(),
            0
        );

        let bus = manager
            .basu_event_bus()
            .expect("forced memory backend should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert!(
            batch.is_empty(),
            "plain User PTS entry must not implicitly route realtime updates into L0"
        );
    }

    #[test]
    fn manager_push_realtime_online_for_app_filters_excluded_device() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));
        manager.set_callback_provider(Arc::new(FixedCallbackProvider {
            unread: 0,
            device_ids: vec![3, 4, 4, 0, -1],
        }));

        manager.push_realtime_online_for_app(9, 42, Some(4), typing_update());

        let bus = manager
            .basu_event_bus()
            .expect("forced memory backend should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::PushNotification(notification) => {
                assert_eq!(notification.app_id, 9);
                assert_eq!(notification.user_id, 42);
                assert_eq!(notification.device_ids, vec![3]);
                assert_eq!(notification.push_type, PushType::Realtime);
            }
            other => panic!("expected L0 PushNotification, got {other:?}"),
        }
    }

    #[test]
    fn manager_push_realtime_online_for_app_drops_without_online_targets() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));

        manager.push_realtime_online_for_app(9, 42, None, typing_update());

        let bus = manager
            .basu_event_bus()
            .expect("forced memory backend should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert!(
            batch.is_empty(),
            "L0 offline account target must be dropped instead of published for external push"
        );

        let backend = manager
            .new_backend
            .as_ref()
            .expect("forced new backend should exist");
        let user_partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        assert_eq!(
            backend.pts_message_store.count_pts(user_partition).unwrap(),
            0
        );
        assert_eq!(backend.pts_counter.current_pts(user_partition).unwrap(), 0);
        assert_eq!(
            backend
                .account_seq_counter
                .current_account_seq(user_partition)
                .unwrap(),
            0
        );
    }

    #[test]
    fn manager_built_event_consumer_delivers_realtime_push_and_records_metrics() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let metrics = Arc::new(SystemMetrics::default());
        let bridge = Arc::new(RecordingPushDeliveryBridge::default());

        manager.push_realtime_for_app_device(9, 42, 3, UkUpdate { kind: None });

        let consumer = manager
            .build_event_consumer()
            .expect("default manager should build basu event consumer")
            .with_push_delivery(bridge.clone())
            .with_metrics(metrics.clone())
            .with_total_shards(2);

        assert_eq!(consumer.consume_once(10), 1);
        assert_eq!(bridge.delivered_count(), 1);
        assert_eq!(
            metrics
                .updates
                .event_bus_consumed_total
                .load(Ordering::Relaxed),
            1
        );
        assert_eq!(
            metrics.updates.push_delivered_total.load(Ordering::Relaxed),
            1
        );
        assert_eq!(metrics.updates.push_failed_total.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn manager_event_consumer_invalidates_only_matching_authorization_policy_scope() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let cache = manager.authorization_policy_cache();
        let tenant_id = uuid::Uuid::new_v4();
        let matching_scope = AuthorizationPolicyScope {
            tenant_id,
            app_id: 7,
            user_id: 42,
        };
        let sibling_scope = AuthorizationPolicyScope {
            tenant_id,
            app_id: 8,
            user_id: 42,
        };
        cache.put(AuthorizationPolicyEntity::new(
            matching_scope.clone(),
            30,
            4,
            uuid::Uuid::new_v4(),
        ));
        cache.put(AuthorizationPolicyEntity::new(
            sibling_scope.clone(),
            30,
            4,
            uuid::Uuid::new_v4(),
        ));

        let bus = manager
            .basu_event_bus()
            .expect("default manager should expose the Basu event bus");
        bus.publish(UpdatesEvent::AuthorizationPolicyChanged {
            tenant_id: tenant_id.to_string(),
            app_id: matching_scope.app_id,
            user_id: matching_scope.user_id,
            policy_version: 3,
            request_id: "stale-policy-event".to_string(),
            origin_node_id: Some("node-b".to_string()),
        })
        .expect("stale policy event should publish");
        bus.publish(UpdatesEvent::AuthorizationPolicyChanged {
            tenant_id: tenant_id.to_string(),
            app_id: matching_scope.app_id,
            user_id: matching_scope.user_id,
            policy_version: 4,
            request_id: "current-policy-event".to_string(),
            origin_node_id: Some("node-b".to_string()),
        })
        .expect("current policy event should publish");

        let consumer = manager
            .build_event_consumer()
            .expect("default manager should build a policy-aware consumer");
        assert_eq!(consumer.consume_once(10), 2);
        assert!(
            cache.get(&matching_scope).is_none(),
            "current-version event must evict the matching scope"
        );
        assert!(
            cache.get(&sibling_scope).is_some(),
            "policy invalidation must preserve sibling app scope"
        );
    }

    #[test]
    fn manager_legacy_user_update_uses_non_zero_default_app_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_user_update(42, 7, pts_update(7, 1));

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WritePts(message) => {
                assert!(message.app_id > 0);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.pts, 7);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_legacy_channel_update_uses_non_zero_default_app_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_channel_update(777, 5, UkUpdate { kind: None });

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WriteChannel(message) => {
                assert!(message.app_id > 0);
                assert_eq!(message.channel_id, Some(777));
                assert_eq!(message.pts, 5);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_record_user_update_for_app_device_normalizes_non_positive_app_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_user_update_for_app_device(0, 42, 3, 11, 21, pts_update(11, 1));

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WritePts(message) => {
                assert!(message.app_id > 0);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 3);
                assert_eq!(message.pts, 11);
                assert_eq!(message.seq, 21);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_record_user_update_for_app_device_normalizes_non_positive_device_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_user_update_for_app_device(9, 42, -3, 11, 21, pts_update(11, 1));

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WritePts(message) => {
                assert_eq!(message.app_id, 9);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 0);
                assert_eq!(message.pts, 11);
                assert_eq!(message.seq, 21);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_record_user_update_for_app_device_keeps_positive_scope_ids() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_user_update_for_app_device(9, 42, 3, 11, 21, pts_update(11, 1));

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WritePts(message) => {
                assert_eq!(message.app_id, 9);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 3);
                assert_eq!(message.pts, 11);
                assert_eq!(message.seq, 21);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_record_user_update_for_app_device_normalizes_non_positive_app_and_device_ids() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_user_update_for_app_device(0, 42, -3, 11, 21, pts_update(11, 1));

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WritePts(message) => {
                assert!(message.app_id > 0);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 0);
                assert_eq!(message.pts, 11);
                assert_eq!(message.seq, 21);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_record_user_update_for_app_device_normalizes_negative_app_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_user_update_for_app_device(-9, 42, 3, 11, 21, pts_update(11, 1));

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WritePts(message) => {
                assert!(message.app_id > 0);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 3);
                assert_eq!(message.pts, 11);
                assert_eq!(message.seq, 21);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_record_user_update_for_app_device_normalizes_negative_app_and_device_ids() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_user_update_for_app_device(-9, 42, -3, 11, 21, pts_update(11, 1));

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WritePts(message) => {
                assert!(message.app_id > 0);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 0);
                assert_eq!(message.pts, 11);
                assert_eq!(message.seq, 21);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_record_channel_update_for_app_device_normalizes_non_positive_app_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_channel_update_for_app_device(0, 777, 3, 5, 0, UkUpdate { kind: None });

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WriteChannel(message) => {
                assert!(message.app_id > 0);
                assert_eq!(message.channel_id, Some(777));
                assert_eq!(message.device_id, 3);
                assert_eq!(message.pts, 5);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_record_channel_update_for_app_device_normalizes_non_positive_device_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_channel_update_for_app_device(9, 777, -3, 5, 0, UkUpdate { kind: None });

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WriteChannel(message) => {
                assert_eq!(message.app_id, 9);
                assert_eq!(message.channel_id, Some(777));
                assert_eq!(message.device_id, 0);
                assert_eq!(message.pts, 5);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_record_channel_update_for_app_device_keeps_positive_scope_ids() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_channel_update_for_app_device(9, 777, 3, 5, 0, UkUpdate { kind: None });

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WriteChannel(message) => {
                assert_eq!(message.app_id, 9);
                assert_eq!(message.channel_id, Some(777));
                assert_eq!(message.device_id, 3);
                assert_eq!(message.pts, 5);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_record_channel_update_for_app_device_normalizes_non_positive_app_and_device_ids() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_channel_update_for_app_device(0, 777, -3, 5, 0, UkUpdate { kind: None });

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WriteChannel(message) => {
                assert!(message.app_id > 0);
                assert_eq!(message.channel_id, Some(777));
                assert_eq!(message.device_id, 0);
                assert_eq!(message.pts, 5);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_record_channel_update_for_app_device_normalizes_negative_app_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_channel_update_for_app_device(-9, 777, 3, 5, 0, UkUpdate { kind: None });

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WriteChannel(message) => {
                assert!(message.app_id > 0);
                assert_eq!(message.channel_id, Some(777));
                assert_eq!(message.device_id, 3);
                assert_eq!(message.pts, 5);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_record_channel_update_for_app_device_normalizes_negative_app_and_device_ids() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_channel_update_for_app_device(-9, 777, -3, 5, 0, UkUpdate { kind: None });

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WriteChannel(message) => {
                assert!(message.app_id > 0);
                assert_eq!(message.channel_id, Some(777));
                assert_eq!(message.device_id, 0);
                assert_eq!(message.pts, 5);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }
    }

    #[test]
    fn manager_record_qts_update_for_app_device_normalizes_non_positive_app_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_qts_update_for_app_device(0, 42, 3, 7, 15, UkUpdate { kind: None });

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        let normalized_app_id = match &batch[0] {
            UpdatesEvent::WriteQts(message) => {
                assert!(message.app_id > 0);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 3);
                assert_eq!(message.qts, 7);
                assert_eq!(message.seq, 15);
                message.app_id
            }
            other => panic!("unexpected updates event: {:?}", other),
        };

        let persisted =
            manager
                .legacy_state
                .qts_updates_since_for_app_device(normalized_app_id, 42, 3, 6);
        assert_eq!(persisted.updates.len(), 1);
    }

    #[test]
    fn manager_record_qts_update_for_app_device_persists_device_scoped_queue() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let app_id = 9;
        let user_id = 42;

        manager.record_qts_update_for_app_device(app_id, user_id, 3, 7, 0, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(app_id, user_id, 4, 8, 0, UkUpdate { kind: None });

        let d3 = manager
            .legacy_state
            .qts_updates_since_for_app_device(app_id, user_id, 3, 6);
        let d4 = manager
            .legacy_state
            .qts_updates_since_for_app_device(app_id, user_id, 4, 7);

        assert_eq!(d3.updates.len(), 1);
        assert_eq!(d4.updates.len(), 1);
        assert!(!d3.has_gap);
        assert!(!d4.has_gap);
    }

    #[test]
    fn manager_record_qts_update_for_app_device_normalizes_non_positive_device_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_qts_update_for_app_device(9, 42, -3, 7, 15, UkUpdate { kind: None });

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WriteQts(message) => {
                assert_eq!(message.app_id, 9);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 0);
                assert_eq!(message.qts, 7);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }

        let persisted = manager
            .legacy_state
            .qts_updates_since_for_app_device(9, 42, 0, 6);
        assert_eq!(persisted.updates.len(), 1);
    }

    #[test]
    fn manager_record_qts_update_for_app_device_keeps_positive_scope_ids() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_qts_update_for_app_device(9, 42, 3, 7, 15, UkUpdate { kind: None });

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::WriteQts(message) => {
                assert_eq!(message.app_id, 9);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 3);
                assert_eq!(message.qts, 7);
                assert_eq!(message.seq, 15);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }

        let persisted = manager
            .legacy_state
            .qts_updates_since_for_app_device(9, 42, 3, 6);
        assert_eq!(persisted.updates.len(), 1);
    }

    #[test]
    fn manager_record_qts_update_for_app_device_normalizes_non_positive_app_and_device_ids() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_qts_update_for_app_device(0, 42, -3, 7, 15, UkUpdate { kind: None });

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        let normalized_app_id = match &batch[0] {
            UpdatesEvent::WriteQts(message) => {
                assert!(message.app_id > 0);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 0);
                assert_eq!(message.qts, 7);
                message.app_id
            }
            other => panic!("unexpected updates event: {:?}", other),
        };

        let persisted_normalized =
            manager
                .legacy_state
                .qts_updates_since_for_app_device(normalized_app_id, 42, 0, 6);
        let persisted_raw = manager
            .legacy_state
            .qts_updates_since_for_app_device(0, 42, -3, 6);
        assert_eq!(persisted_normalized.updates.len(), 1);
        assert_eq!(persisted_raw.updates.len(), 0);
    }

    #[test]
    fn manager_record_qts_update_for_app_normalizes_non_positive_app_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_qts_update_for_app(0, 42, 7, UkUpdate { kind: None });

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        let normalized_app_id = match &batch[0] {
            UpdatesEvent::WriteQts(message) => {
                assert!(message.app_id > 0);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 0);
                assert_eq!(message.qts, 7);
                message.app_id
            }
            other => panic!("unexpected updates event: {:?}", other),
        };

        let persisted_normalized =
            manager
                .legacy_state
                .qts_updates_since_for_app_device(normalized_app_id, 42, 0, 6);
        let persisted_raw = manager
            .legacy_state
            .qts_updates_since_for_app_device(0, 42, 0, 6);
        assert_eq!(persisted_normalized.updates.len(), 1);
        assert_eq!(persisted_raw.updates.len(), 0);
    }

    #[test]
    fn manager_record_qts_update_for_app_normalizes_negative_app_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.record_qts_update_for_app(-9, 42, 7, UkUpdate { kind: None });

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        let normalized_app_id = match &batch[0] {
            UpdatesEvent::WriteQts(message) => {
                assert!(message.app_id > 0);
                assert_eq!(message.user_id, 42);
                assert_eq!(message.device_id, 0);
                assert_eq!(message.qts, 7);
                message.app_id
            }
            other => panic!("unexpected updates event: {:?}", other),
        };

        let persisted_normalized =
            manager
                .legacy_state
                .qts_updates_since_for_app_device(normalized_app_id, 42, 0, 6);
        let persisted_raw = manager
            .legacy_state
            .qts_updates_since_for_app_device(-9, 42, 0, 6);
        assert_eq!(persisted_normalized.updates.len(), 1);
        assert_eq!(persisted_raw.updates.len(), 0);
    }

    #[test]
    fn manager_confirm_qts_for_app_device_updates_counter_publishes_event_and_creates_cleanup_task()
    {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let confirmed_qts = i32::MAX as i64 + 123;
        manager
            .confirm_qts_for_app_device(0, 42, -3, confirmed_qts)
            .expect("confirm qts should succeed");

        let normalized_app_id = normalize_app_id(0);
        assert_eq!(
            manager.current_confirmed_qts_for_app_device(normalized_app_id, 42, -3),
            confirmed_qts
        );
        assert_eq!(
            manager.current_confirmed_qts_for_app_user(normalized_app_id, 42),
            0,
            "QTS confirmations are device scoped and must not update the user partition"
        );

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let batch = bus.poll_batch(10).unwrap();
        assert_eq!(batch.len(), 1);
        match &batch[0] {
            UpdatesEvent::QtsConfirmed {
                app_id,
                user_id,
                device_id,
                confirmed_qts: actual_confirmed_qts,
            } => {
                assert_eq!(*app_id, normalized_app_id);
                assert_eq!(*user_id, 42);
                assert_eq!(*device_id, 0);
                assert_eq!(*actual_confirmed_qts, confirmed_qts);
            }
            other => panic!("unexpected updates event: {:?}", other),
        }

        let tasks = manager.pending_cleanup_tasks(10);
        assert_eq!(tasks.len(), 1);
        let task = &tasks[0];
        assert_eq!(task.task_type, CleanupTaskType::QtsConfirmedCleanup);
        assert_eq!(task.status, TaskStatus::Pending);
        assert_eq!(task_confirmed_qts(task), Some(confirmed_qts));
        assert_eq!(
            task.partition,
            UpdatePartitionKey::Device {
                app_id: normalized_app_id,
                user_id: 42,
                device_id: 0,
            }
        );
    }

    #[test]
    fn manager_async_write_pts_event_is_queryable_after_consumer_applies_it() {
        let manager = UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                async_write_enabled: true,
                ..UpdatesConfig::default()
            },
        );
        let seeded = manager.next_user_state(42);
        manager.record_user_update_for_app_device(
            9,
            42,
            3,
            seeded.pts,
            seeded.seq,
            pts_update(seeded.pts as i32, 1),
        );
        assert_eq!(
            manager.legacy_state.updates_since(42, 0).updates.len(),
            1,
            "PTS updates are synchronously visible to getDifference even when async write is enabled"
        );

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::clone(&manager.legacy_state),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        );
        assert_eq!(consumer.consume_once(10), 1);

        let difference = manager
            .compute_get_difference(
                9,
                42,
                3,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: None,
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("difference should succeed");
        let updates_count = match difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => value.other_updates.len(),
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                value.other_updates.len()
            }
            other => panic!("unexpected difference kind: {:?}", other),
        };
        assert_eq!(updates_count, 1);
    }

    #[test]
    fn manager_async_write_typing_update_routes_to_l0_and_is_not_in_difference() {
        let manager = UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                storage_backend: UpdatesStorageBackend::Memory,
                async_write_enabled: true,
                ..UpdatesConfig::default()
            },
        );
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let seeded = manager.next_user_state_for_app(app_id, user_id);
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateUserTyping(
                im_protocol::protocol::UpdateUserTypingCtor {
                    user_id: 7,
                    top_msg_id: Some(1),
                    action: Some(im_protocol::protocol::SendMessageAction {
                        kind: Some(
                            im_protocol::protocol::send_message_action::Kind::SendMessageTypingAction(
                                im_protocol::protocol::SendMessageTypingActionCtor {},
                            ),
                        ),
                    }),
                },
            )),
        };
        manager.push_realtime_for_app_device(app_id, user_id, device_id, update);

        let bus = manager
            .basu_event_bus()
            .expect("memory manager should expose basu event bus");
        let events = bus.poll_batch(10).expect("poll realtime event");
        assert_eq!(events.len(), 1);
        match &events[0] {
            UpdatesEvent::PushNotification(notification) => {
                assert_eq!(notification.app_id, app_id);
                assert_eq!(notification.user_id, user_id);
                assert_eq!(notification.device_ids, vec![device_id]);
                assert_eq!(notification.push_type, PushType::Realtime);
            }
            other => panic!("unexpected event for L0 typing update: {:?}", other),
        }

        let difference = manager
            .compute_get_difference(
                app_id,
                user_id,
                device_id,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: None,
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("difference should succeed");
        let has_typing_update = match difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => value
                .other_updates
                .iter()
                .any(|u| matches!(u.kind, Some(uk_update::Kind::UpdateUserTyping(_)))),
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => value
                .other_updates
                .iter()
                .any(|u| matches!(u.kind, Some(uk_update::Kind::UpdateUserTyping(_)))),
            _ => false,
        };
        assert!(!has_typing_update);

        let backend = manager
            .new_backend
            .as_ref()
            .expect("new backend should be available");
        let user_partition = UpdatePartitionKey::User { app_id, user_id };
        let device_partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        assert_eq!(
            backend.pts_counter.current_pts(user_partition).unwrap(),
            seeded.pts
        );
        assert_eq!(
            backend.qts_counter.current_qts(device_partition).unwrap(),
            0
        );
        assert_eq!(
            backend
                .account_seq_counter
                .current_account_seq(user_partition)
                .unwrap(),
            seeded.seq
        );
        assert_eq!(
            backend
                .delivery_seq_counter
                .current_delivery_seq(device_partition)
                .unwrap(),
            0
        );
        assert!(backend.pts_message_store.count_pts(user_partition).unwrap() == 0);
        assert!(
            backend
                .qts_message_store
                .count_qts(device_partition)
                .unwrap()
                == 0
        );
        assert!(backend
            .seq_queue_store
            .get_after(device_partition, 0, 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn manager_async_delete_channel_message_is_visible_in_channel_difference_without_consumer() {
        let manager = UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                storage_backend: UpdatesStorageBackend::Memory,
                async_write_enabled: true,
                ..UpdatesConfig::default()
            },
        );
        let app_id = local_default_app_id();
        let channel_id = 777;
        let device_id = 3;
        let seeded = manager.next_channel_state(channel_id);
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                im_protocol::protocol::UpdateDeleteChannelMessagesCtor {
                    channel_id,
                    messages: vec![1001],
                    pts: seeded.pts as i32,
                    pts_count: 1,
                },
            )),
        };

        manager.record_channel_update_for_app_device(
            app_id, channel_id, device_id, seeded.pts, 0, update,
        );

        let difference = manager
            .compute_get_channel_difference(channel_id, 0, 10)
            .expect("channel difference should succeed");
        let has_delete_channel_update = match difference.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifference(value)) => {
                value.other_updates.iter().any(|u| {
                    matches!(
                        u.kind,
                        Some(uk_update::Kind::UpdateDeleteChannelMessages(_))
                    )
                })
            }
            other => panic!("unexpected channel difference kind: {:?}", other),
        };
        assert!(has_delete_channel_update);
    }

    #[test]
    fn manager_async_write_qts_event_is_queryable_after_consumer_applies_it() {
        let manager = UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                async_write_enabled: true,
                ..UpdatesConfig::default()
            },
        );
        let seeded = manager.legacy_state.next_qts_for_app_user_device(9, 42, 3);
        manager.record_qts_update_for_app_device(
            9,
            42,
            3,
            seeded.qts,
            seeded.seq,
            UkUpdate { kind: None },
        );
        assert!(manager
            .legacy_state
            .qts_updates_since_for_app_device(9, 42, 3, 0)
            .updates
            .is_empty());

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::clone(&manager.legacy_state),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        );
        assert_eq!(consumer.consume_once(10), 1);

        let difference = manager
            .compute_get_difference(
                9,
                42,
                3,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: None,
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("difference should succeed");
        let updates_count = match difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => value.other_updates.len(),
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                value.other_updates.len()
            }
            other => panic!("unexpected difference kind: {:?}", other),
        };
        assert_eq!(updates_count, 1);
    }

    #[test]
    fn manager_async_event_bus_write_consume_persist_chain_is_queryable_end_to_end() {
        let manager = UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                async_write_enabled: true,
                ..UpdatesConfig::default()
            },
        );
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let channel_id = 777;

        let user_state = manager.next_user_state(user_id);
        manager.record_user_update_for_app_device(
            app_id,
            user_id,
            device_id,
            user_state.pts,
            user_state.seq,
            pts_update(user_state.pts as i32, 1),
        );
        let qts_state = manager
            .legacy_state
            .next_qts_for_app_user_device(app_id, user_id, device_id);
        manager.record_qts_update_for_app_device(
            app_id,
            user_id,
            device_id,
            qts_state.qts,
            qts_state.seq,
            UkUpdate { kind: None },
        );
        let channel_state = manager.next_channel_state(channel_id);
        manager.record_channel_update_for_app_device(
            app_id,
            channel_id,
            device_id,
            channel_state.pts,
            0,
            UkUpdate { kind: None },
        );

        assert_eq!(
            manager.legacy_state.updates_since(user_id, 0).updates.len(),
            1,
            "PTS updates are synchronously visible while the write event remains published"
        );
        assert!(manager
            .legacy_state
            .qts_updates_since_for_app_device(app_id, user_id, device_id, 0)
            .updates
            .is_empty());
        assert!(manager
            .legacy_state
            .channel_updates_since(channel_id, 0)
            .updates
            .is_empty());

        let bus = manager
            .basu_event_bus()
            .expect("default manager should have basu event bus");
        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::clone(&manager.legacy_state),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        );
        assert_eq!(consumer.consume_once(10), 3);
        assert_eq!(
            manager.legacy_state.updates_since(user_id, 0).updates.len(),
            1
        );
        assert_eq!(
            manager
                .legacy_state
                .qts_updates_since_for_app_device(app_id, user_id, device_id, 0)
                .updates
                .len(),
            1
        );
        assert_eq!(
            manager
                .legacy_state
                .channel_updates_since(channel_id, 0)
                .updates
                .len(),
            1
        );

        let difference = manager
            .compute_get_difference(
                app_id,
                user_id,
                device_id,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: None,
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("difference should succeed");
        let updates_count = match difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => value.other_updates.len(),
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                value.other_updates.len()
            }
            other => panic!("unexpected difference kind: {:?}", other),
        };
        assert_eq!(updates_count, 1);

        let channel_difference = manager
            .compute_get_channel_difference(channel_id, 0, 10)
            .expect("channel difference should succeed");
        match channel_difference.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifference(value)) => {
                assert_eq!(value.other_updates.len(), 1);
            }
            other => panic!("unexpected channel difference kind: {:?}", other),
        }
    }

    #[test]
    fn manager_confirm_qts_for_app_device_is_monotonic_and_does_not_duplicate_cleanup_task() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));

        manager
            .confirm_qts_for_app_device(9, 42, 3, 10)
            .expect("first confirm should succeed");
        manager
            .confirm_qts_for_app_device(9, 42, 3, 9)
            .expect("second confirm should succeed");
        manager
            .confirm_qts_for_app_device(9, 42, 3, 10)
            .expect("third confirm should succeed");

        assert_eq!(manager.current_confirmed_qts_for_app_device(9, 42, 3), 10);
        assert_eq!(manager.current_confirmed_qts_for_app_user(9, 42), 0);

        let tasks = manager.pending_cleanup_tasks(10);
        assert_eq!(tasks.len(), 1);
        assert_eq!(task_confirmed_qts(&tasks[0]), Some(10));
        assert_eq!(
            tasks[0].partition,
            UpdatePartitionKey::Device {
                app_id: 9,
                user_id: 42,
                device_id: 3,
            }
        );
    }

    #[test]
    fn manager_confirm_qts_for_app_device_creates_new_cleanup_task_when_confirmed_qts_advances() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));

        manager
            .confirm_qts_for_app_device(9, 42, 3, 10)
            .expect("first confirm should succeed");
        manager
            .confirm_qts_for_app_device(9, 42, 3, 15)
            .expect("second confirm should succeed");

        assert_eq!(manager.current_confirmed_qts_for_app_device(9, 42, 3), 15);
        assert_eq!(manager.current_confirmed_qts_for_app_user(9, 42), 0);
        let tasks = manager.pending_cleanup_tasks(10);
        assert_eq!(tasks.len(), 2);
        assert_eq!(task_confirmed_qts(&tasks[0]), Some(10));
        assert_eq!(task_confirmed_qts(&tasks[1]), Some(15));
        assert!(tasks.iter().all(|task| task.partition
            == UpdatePartitionKey::Device {
                app_id: 9,
                user_id: 42,
                device_id: 3,
            }));
    }

    #[test]
    fn manager_confirm_qts_for_app_device_rejects_negative_confirmed_qts() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let result = manager.confirm_qts_for_app_device(9, 42, 3, -1);
        assert_rpc_error_unit(result, 400, "PERSISTENT_TIMESTAMP_INVALID");

        assert_eq!(manager.current_confirmed_qts_for_app_device(9, 42, 3), 0);
        assert_eq!(manager.current_confirmed_qts_for_app_user(9, 42), 0);
        assert!(manager.pending_cleanup_tasks(10).is_empty());
        assert_eq!(
            manager
                .basu_event_bus()
                .expect("default manager should have basu event bus")
                .pending_len(),
            0
        );
    }

    #[test]
    fn manager_compute_get_difference_skips_confirmed_qts_messages() {
        let manager =
            UpdatesManager::with_legacy_backend_forced(Arc::new(UpdateStateManager::new()));
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let first_qts = manager
            .legacy_state
            .next_qts_for_app_user_device(app_id, user_id, device_id);

        manager.record_qts_update_for_app_device(
            app_id,
            user_id,
            device_id,
            first_qts.qts,
            first_qts.seq,
            UkUpdate { kind: None },
        );
        manager
            .confirm_qts_for_app_device(app_id, user_id, device_id, first_qts.qts)
            .expect("qts confirm should succeed");
        let second_qts = manager
            .legacy_state
            .next_qts_for_app_user_device(app_id, user_id, device_id);
        manager.record_qts_update_for_app_device(
            app_id,
            user_id,
            device_id,
            second_qts.qts,
            second_qts.seq,
            UkUpdate { kind: None },
        );

        let difference = manager
            .compute_get_difference(
                app_id,
                user_id,
                device_id,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: None,
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("difference should skip confirmed qts and return later qts");

        match difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => {
                assert_eq!(value.other_updates.len(), 1);
                let state = value.state.expect("state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(inner)) => {
                        assert_eq!(inner.qts, second_qts.qts as i32);
                    }
                    other => panic!("unexpected state kind: {:?}", other),
                }
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn manager_compute_get_state_normalizes_non_positive_app_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let normalized_app_id = normalize_app_id(0);

        let seeded = manager
            .legacy_state
            .next_qts_for_app_user(normalized_app_id, 77);
        assert!(seeded.qts > 0);

        let snapshot = manager.compute_get_state(0, 77, 0);
        assert_eq!(snapshot.qts, seeded.qts);
    }

    #[test]
    fn manager_compute_get_state_normalizes_non_positive_device_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let app_id = 9;
        let user_id = 77;

        let seeded_device0 = manager
            .legacy_state
            .next_qts_for_app_user_device(app_id, user_id, 0);
        assert_eq!(seeded_device0.qts, 1);
        let seeded_negative = manager
            .legacy_state
            .next_qts_for_app_user_device(app_id, user_id, -7);
        assert_eq!(seeded_negative.qts, 1);

        let snapshot = manager.compute_get_state(app_id, user_id, -7);
        assert_eq!(snapshot.qts, seeded_device0.qts);
    }

    #[test]
    fn manager_next_qts_for_app_user_normalizes_non_positive_app_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let user_id = 166;
        let normalized_app_id = normalize_app_id(0);

        let first = manager.next_qts_for_app_user(0, user_id);
        assert_eq!(first.qts, 1);
        let second = manager.next_qts_for_app_user(normalized_app_id, user_id);
        assert_eq!(second.qts, 2);

        // Ensure raw app_id=0 scope was not used as allocation target.
        let raw_zero_scope = manager.legacy_state.get_state_for_app_user(0, user_id);
        assert_eq!(raw_zero_scope.map(|s| s.qts).unwrap_or(0), 0);
    }

    #[test]
    fn manager_next_qts_for_app_user_normalizes_negative_app_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let user_id = 167;
        let normalized_app_id = normalize_app_id(-9);

        let first = manager.next_qts_for_app_user(-9, user_id);
        assert_eq!(first.qts, 1);
        let second = manager.next_qts_for_app_user(normalized_app_id, user_id);
        assert_eq!(second.qts, 2);

        // Ensure raw negative app scope was not used as allocation target.
        let raw_negative_scope = manager.legacy_state.get_state_for_app_user(-9, user_id);
        assert_eq!(raw_negative_scope.map(|s| s.qts).unwrap_or(0), 0);
    }

    #[test]
    fn manager_next_qts_for_app_user_keeps_positive_app_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let user_id = 168;
        let app_id = 9;

        let first = manager.next_qts_for_app_user(app_id, user_id);
        assert_eq!(first.qts, 1);
        let second = manager.next_qts_for_app_user(app_id, user_id);
        assert_eq!(second.qts, 2);

        // Ensure raw non-positive scopes were not used as allocation target.
        let raw_zero_scope = manager.legacy_state.get_state_for_app_user(0, user_id);
        let raw_negative_scope = manager.legacy_state.get_state_for_app_user(-9, user_id);
        assert_eq!(raw_zero_scope.map(|s| s.qts).unwrap_or(0), 0);
        assert_eq!(raw_negative_scope.map(|s| s.qts).unwrap_or(0), 0);
    }

    #[test]
    fn manager_compute_get_state_normalizes_non_positive_app_and_device_ids() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let user_id = 177;
        let normalized_app_id = normalize_app_id(0);

        let seeded_default =
            manager
                .legacy_state
                .next_qts_for_app_user_device(normalized_app_id, user_id, 0);
        assert_eq!(seeded_default.qts, 1);
        manager
            .legacy_state
            .next_qts_for_app_user_device(normalized_app_id, user_id, 9);
        manager
            .legacy_state
            .next_qts_for_app_user_device(normalized_app_id + 100, user_id, 0);

        let snapshot = manager.compute_get_state(0, user_id, -7);
        assert_eq!(snapshot.qts, seeded_default.qts);
    }

    #[test]
    fn manager_compute_get_state_keeps_positive_scope_ids() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let user_id = 178;
        let app_id = 9;
        let device_id = 5;

        let first_target = manager
            .legacy_state
            .next_qts_for_app_user_device(app_id, user_id, device_id);
        assert_eq!(first_target.qts, 1);
        let second_target = manager
            .legacy_state
            .next_qts_for_app_user_device(app_id, user_id, device_id);
        assert_eq!(second_target.qts, 2);

        manager
            .legacy_state
            .next_qts_for_app_user_device(app_id, user_id, 0);
        manager
            .legacy_state
            .next_qts_for_app_user_device(app_id + 1, user_id, device_id);
        manager
            .legacy_state
            .next_qts_for_app_user_device(0, user_id, 0);
        manager
            .legacy_state
            .next_qts_for_app_user_device(-7, user_id, -3);

        let snapshot = manager.compute_get_state(app_id, user_id, device_id);
        assert_eq!(snapshot.qts, second_target.qts);
    }

    #[test]
    fn manager_compute_get_state_protocol_uses_injected_unread_callback() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.set_callback_provider(Arc::new(FixedCallbackProvider {
            unread: 7,
            device_ids: vec![1001, 2002],
        }));
        let user_id = 51;
        let app_id = 9;
        let device_id = 3;
        let _ = manager.next_qts_for_app_user(app_id, user_id);

        let state = manager.compute_get_state_protocol(app_id, user_id, device_id);
        match state.kind {
            Some(updates_state::Kind::UpdatesState(inner)) => {
                assert_eq!(inner.unread_count, 7);
            }
            other => panic!("unexpected state kind: {:?}", other),
        }
    }

    #[test]
    fn manager_user_device_ids_for_app_user_uses_injected_callback() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        manager.set_callback_provider(Arc::new(FixedCallbackProvider {
            unread: 0,
            device_ids: vec![3003, 4004],
        }));

        let device_ids = manager.user_device_ids_for_app_user(9, 42);
        assert_eq!(device_ids, vec![3003, 4004]);
    }

    #[test]
    fn manager_map_legacy_slice_to_fetched_fields_preserves_fields() {
        let fields = UpdatesManager::map_legacy_slice_to_fetched_fields(UpdateSlice {
            updates: vec![UkUpdate { kind: None }],
            earliest_pts: Some(9),
            has_gap: true,
        });
        assert_eq!(fields.earliest_pts, Some(9));
        assert!(fields.has_gap);
        assert_eq!(fields.updates.len(), 1);
    }

    #[test]
    fn manager_fetch_qts_slice_fields_maps_legacy_slice_fields() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let app_id = normalize_app_id(0);
        let user_id = 42;
        let device_id = 3;
        let seeded = manager.next_qts_for_app_user(app_id, user_id);
        manager.record_qts_update_for_app_device(
            app_id,
            user_id,
            device_id,
            seeded.qts,
            0,
            UkUpdate { kind: None },
        );

        let fields = manager.fetch_qts_slice_fields(app_id, user_id, device_id, seeded.qts - 1);
        assert_eq!(fields.earliest_pts, Some(seeded.qts));
        assert!(!fields.has_gap);
        assert_eq!(fields.updates.len(), 1);
    }

    #[test]
    fn manager_fetch_pts_slice_fields_maps_legacy_slice_fields() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let app_id = normalize_app_id(0);
        let user_id = 52;
        let seeded = manager.next_user_state(user_id);
        manager.record_user_update(user_id, seeded.pts, pts_update(seeded.pts as i32, 1));

        let fields = manager.fetch_pts_slice_fields(app_id, user_id, seeded.pts - 1);
        assert_eq!(fields.earliest_pts, Some(seeded.pts));
        assert!(!fields.has_gap);
        assert_eq!(fields.updates.len(), 1);
    }

    #[test]
    fn manager_fetch_channel_slice_fields_maps_legacy_slice_fields() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let channel_id = 777;
        let seeded = manager.next_channel_state(channel_id);
        manager.record_channel_update(channel_id, seeded.pts, UkUpdate { kind: None });

        let fields = manager.fetch_channel_slice_fields(channel_id, seeded.pts - 1);
        assert_eq!(fields.earliest_pts, Some(seeded.pts));
        assert!(!fields.has_gap);
        assert_eq!(fields.updates.len(), 1);
    }

    #[test]
    fn manager_compute_get_difference_normalizes_non_positive_app_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let normalized_app_id = normalize_app_id(0);
        let seeded = manager
            .legacy_state
            .next_qts_for_app_user(normalized_app_id, 88);
        assert_eq!(seeded.qts, 1);
        manager.record_qts_update_for_app_device(0, 88, 0, 1, 0, UkUpdate { kind: None });

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let difference = manager
            .compute_get_difference(0, 88, 0, &request)
            .expect("difference should succeed for normalized app_id");

        let updates_count = match difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => value.other_updates.len(),
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                value.other_updates.len()
            }
            other => panic!("unexpected difference kind: {:?}", other),
        };
        assert_eq!(updates_count, 1);
    }

    #[test]
    fn manager_compute_get_difference_normalizes_non_positive_device_id() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let app_id = 9;
        let user_id = 88;

        let seeded = manager
            .legacy_state
            .next_qts_for_app_user_device(app_id, user_id, 0);
        assert_eq!(seeded.qts, 1);

        manager.record_qts_update_for_app_device(app_id, user_id, 0, 1, 0, UkUpdate { kind: None });
        manager.legacy_state.record_qts_update_for_app_device(
            app_id,
            user_id,
            -7,
            1,
            UkUpdate { kind: None },
        );

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let difference = manager
            .compute_get_difference(app_id, user_id, -7, &request)
            .expect("difference should succeed for normalized device_id");

        let updates_count = match difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => value.other_updates.len(),
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                value.other_updates.len()
            }
            other => panic!("unexpected difference kind: {:?}", other),
        };
        assert_eq!(updates_count, 1);
    }

    #[test]
    fn manager_compute_get_difference_normalizes_non_positive_app_and_device_ids() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let user_id = 188;
        let normalized_app_id = normalize_app_id(0);

        manager
            .legacy_state
            .next_qts_for_app_user_device(normalized_app_id, user_id, 0);
        manager.record_qts_update_for_app_device(0, user_id, -7, 1, 0, UkUpdate { kind: None });
        manager.legacy_state.record_qts_update_for_app_device(
            0,
            user_id,
            -7,
            1,
            UkUpdate { kind: None },
        );

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let difference = manager
            .compute_get_difference(0, user_id, -7, &request)
            .expect("difference should succeed for normalized app_id and device_id");

        let updates_count = match difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => value.other_updates.len(),
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                value.other_updates.len()
            }
            other => panic!("unexpected difference kind: {:?}", other),
        };
        assert_eq!(updates_count, 1);
    }

    #[test]
    fn manager_compute_get_difference_keeps_positive_scope_ids() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let app_id = 9;
        let user_id = 189;
        let device_id = 5;

        let seeded_target = manager
            .legacy_state
            .next_qts_for_app_user_device(app_id, user_id, device_id);
        assert_eq!(seeded_target.qts, 1);
        manager.record_qts_update_for_app_device(
            app_id,
            user_id,
            device_id,
            seeded_target.qts,
            0,
            UkUpdate { kind: None },
        );

        manager.legacy_state.record_qts_update_for_app_device(
            app_id,
            user_id,
            0,
            1,
            UkUpdate { kind: None },
        );
        manager.legacy_state.record_qts_update_for_app_device(
            app_id + 1,
            user_id,
            device_id,
            1,
            UkUpdate { kind: None },
        );
        manager.legacy_state.record_qts_update_for_app_device(
            0,
            user_id,
            0,
            1,
            UkUpdate { kind: None },
        );
        manager.legacy_state.record_qts_update_for_app_device(
            -7,
            user_id,
            -3,
            1,
            UkUpdate { kind: None },
        );

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let difference = manager
            .compute_get_difference(app_id, user_id, device_id, &request)
            .expect("difference should succeed for positive app_id and device_id");

        let updates_count = match difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => value.other_updates.len(),
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                value.other_updates.len()
            }
            other => panic!("unexpected difference kind: {:?}", other),
        };
        assert_eq!(updates_count, 1);
    }

    #[test]
    fn manager_compute_get_difference_rejects_negative_timestamps() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let request = UpdatesGetDifferenceRequest {
            pts: -1,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let result = manager.compute_get_difference(1, 42, 0, &request);
        assert_rpc_error(result, 400, "PERSISTENT_TIMESTAMP_INVALID");
    }

    #[test]
    fn normalize_scope_ids_keeps_positive_values() {
        let (app_id, device_id) = normalize_scope_ids(9, 3);
        assert_eq!(app_id, 9);
        assert_eq!(device_id, 3);
    }

    #[test]
    fn normalize_scope_ids_coerces_non_positive_values() {
        let expected_app_id = normalize_app_id(0);
        let (app_id, device_id) = normalize_scope_ids(0, -7);
        assert_eq!(app_id, expected_app_id);
        assert_eq!(device_id, 0);
    }

    #[test]
    fn manager_compute_get_difference_rejects_negative_limits() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: Some(-1),
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let result = manager.compute_get_difference(1, 42, 0, &request);
        assert_rpc_error(result, 400, "LIMIT_INVALID");
    }

    #[test]
    fn manager_compute_get_difference_rejects_request_pts_ahead_of_server_state() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let request = UpdatesGetDifferenceRequest {
            pts: 1,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let result = manager.compute_get_difference(1, 42, 0, &request);
        assert_rpc_error(result, 400, "PERSISTENT_TIMESTAMP_INVALID");
    }

    #[test]
    fn manager_compute_get_difference_returns_empty_when_pts_and_qts_are_caught_up() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let seeded = manager.next_user_state(123);
        let request = UpdatesGetDifferenceRequest {
            pts: seeded.pts as i32,
            pts_limit: None,
            pts_total_limit: None,
            date: seeded.date as i32,
            qts: seeded.qts as i32,
            qts_limit: None,
            ..Default::default()
        };
        let difference = manager
            .compute_get_difference(1, 123, 0, &request)
            .expect("difference should succeed");
        match difference.kind {
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(value)) => {
                assert_eq!(value.date, seeded.date as i32);
                assert_eq!(value.seq, seeded.seq as i32);
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn manager_compute_get_channel_difference_rejects_request_pts_ahead_of_server_state() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let _ = manager.next_channel_state(777);

        let result = manager.compute_get_channel_difference(777, 2, 10);
        match result {
            Err(ProtocolError::RpcError { code, message }) => {
                assert_eq!(code, 400);
                assert_eq!(message, "PERSISTENT_TIMESTAMP_INVALID");
            }
            other => panic!("unexpected result: {:?}", other),
        }
    }

    #[test]
    fn manager_compute_get_channel_difference_uses_default_limit_when_non_positive() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let channel_id = 888;
        for _ in 0..101 {
            let snapshot = manager.next_channel_state(channel_id);
            manager.record_channel_update(channel_id, snapshot.pts, UkUpdate { kind: None });
        }

        let difference = manager
            .compute_get_channel_difference(channel_id, 0, 0)
            .expect("channel difference should succeed");

        match difference.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifference(value)) => {
                assert_eq!(value.r#final, Some(false));
                assert_eq!(value.pts, 100);
                assert_eq!(value.other_updates.len(), 100);
            }
            other => panic!("unexpected channel difference kind: {:?}", other),
        }
    }

    #[test]
    fn manager_compute_get_channel_difference_returns_too_long_for_large_gap() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let metrics = Arc::new(SystemMetrics::default());
        manager.set_system_metrics(metrics.clone());
        let channel_id = 999;
        let _ = manager.next_channel_state(channel_id);
        manager.record_channel_update(channel_id, 5, UkUpdate { kind: None });

        let difference = manager
            .compute_get_channel_difference(channel_id, 0, 10)
            .expect("channel difference should succeed");

        match difference.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifferenceTooLong(value)) => {
                let dialog = value.dialog.expect("missing dialog");
                match dialog.kind {
                    Some(dialog::Kind::Dialog(inner)) => {
                        assert_eq!(inner.pts, Some(1));
                        let peer = inner.peer.expect("missing peer");
                        match peer.kind {
                            Some(peer::Kind::PeerChannel(channel)) => {
                                assert_eq!(channel.channel_id, channel_id);
                            }
                            other => panic!("unexpected peer kind: {:?}", other),
                        }
                    }
                    other => panic!("unexpected dialog kind: {:?}", other),
                }
            }
            other => panic!("unexpected channel difference kind: {:?}", other),
        }
        assert_eq!(
            metrics
                .updates
                .get_channel_difference_too_long_total
                .load(Ordering::Relaxed),
            1
        );
    }

    #[test]
    fn manager_compute_get_difference_too_long_triggers_cleanup_and_resyncs() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let metrics = Arc::new(SystemMetrics::default());
        manager.set_system_metrics(metrics.clone());
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;

        for _ in 0..1025 {
            let snapshot = manager.next_user_state(user_id);
            manager.record_user_update_for_app_device(
                app_id,
                user_id,
                device_id,
                snapshot.pts,
                snapshot.seq,
                pts_update(snapshot.pts as i32, 1),
            );
        }

        let too_long = manager
            .compute_get_difference(
                app_id,
                user_id,
                device_id,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: None,
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("difference should succeed");
        assert!(matches!(
            too_long.kind,
            Some(updates_difference::Kind::UpdatesDifferenceTooLong(_))
        ));

        let pending_tasks = manager.pending_cleanup_tasks(10);
        assert_eq!(pending_tasks.len(), 1);
        let cleanup_task = &pending_tasks[0];
        assert_eq!(cleanup_task.task_type, CleanupTaskType::PtsTimeCleanup);
        assert_eq!(
            cleanup_task.partition,
            UpdatePartitionKey::User { app_id, user_id }
        );
        assert_eq!(cleanup_task.status, TaskStatus::Pending);
        assert_eq!(
            cleanup_task.id,
            build_difference_too_long_cleanup_task_id(UpdatePartitionKey::User { app_id, user_id })
        );

        let resync_state = manager.compute_get_state(app_id, user_id, device_id);
        let recovered = manager
            .compute_get_difference(
                app_id,
                user_id,
                device_id,
                &UpdatesGetDifferenceRequest {
                    pts: resync_state.pts as i32,
                    pts_limit: None,
                    pts_total_limit: None,
                    date: resync_state.date as i32,
                    qts: resync_state.qts as i32,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("resync difference should succeed");
        assert!(matches!(
            recovered.kind,
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(_))
        ));
        assert_eq!(
            metrics
                .updates
                .get_difference_too_long_total
                .load(Ordering::Relaxed),
            1
        );
    }

    #[test]
    fn manager_compute_get_channel_difference_returns_empty_when_pts_caught_up() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let channel_id = 1001;
        let seeded = manager.next_channel_state(channel_id);
        manager.record_channel_update(channel_id, seeded.pts, UkUpdate { kind: None });

        let difference = manager
            .compute_get_channel_difference(channel_id, seeded.pts, 10)
            .expect("channel difference should succeed");
        match difference.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifferenceEmpty(value)) => {
                assert_eq!(value.pts, seeded.pts as i32);
                assert_eq!(value.r#final, Some(true));
            }
            other => panic!("unexpected channel difference kind: {:?}", other),
        }
    }

    #[test]
    fn manager_metrics_counters_track_pts_qts_channel_writes() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let metrics = Arc::new(SystemMetrics::default());
        manager.set_system_metrics(metrics.clone());

        manager.record_user_update_for_app_device(9, 42, 3, 11, 21, pts_update(11, 1));
        manager.record_qts_update_for_app_device(
            9,
            42,
            3,
            7,
            0,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateNewEncryptedMessage(
                    im_protocol::protocol::UpdateNewEncryptedMessageCtor {
                        message: None,
                        qts: 7,
                    },
                )),
            },
        );
        manager.record_channel_update_for_app_device(9, 777, 3, 5, 0, UkUpdate { kind: None });

        assert_eq!(metrics.updates.write_pts_total.load(Ordering::Relaxed), 1);
        assert_eq!(metrics.updates.write_qts_total.load(Ordering::Relaxed), 1);
        assert_eq!(
            metrics.updates.write_channel_total.load(Ordering::Relaxed),
            1
        );
        assert_eq!(
            metrics
                .updates
                .pts_advance_count_total
                .load(Ordering::Relaxed),
            1
        );
        assert_eq!(
            metrics
                .updates
                .qts_advance_count_total
                .load(Ordering::Relaxed),
            1
        );
        assert_eq!(
            metrics
                .updates
                .channel_pts_advance_count_total
                .load(Ordering::Relaxed),
            0
        );
    }

    #[test]
    fn manager_metrics_track_event_bus_publish_success() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let metrics = Arc::new(SystemMetrics::default());
        manager.set_system_metrics(metrics.clone());

        manager.record_user_update_for_app_device(9, 42, 3, 11, 21, pts_update(11, 1));

        assert_eq!(metrics.updates.backlog_current.load(Ordering::Relaxed), 1);
        assert_eq!(
            metrics
                .updates
                .event_bus_published_total
                .load(Ordering::Relaxed),
            1
        );
        assert_eq!(
            metrics
                .updates
                .event_bus_publish_failed_total
                .load(Ordering::Relaxed),
            0
        );
    }

    #[test]
    fn manager_metrics_latency_track_get_difference_calls() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let metrics = Arc::new(SystemMetrics::default());
        manager.set_system_metrics(metrics.clone());

        let seeded = manager.next_user_state(123);
        let request = UpdatesGetDifferenceRequest {
            pts: seeded.pts as i32,
            pts_limit: None,
            pts_total_limit: None,
            date: seeded.date as i32,
            qts: seeded.qts as i32,
            qts_limit: None,
            ..Default::default()
        };
        let _ = manager
            .compute_get_difference(1, 123, 0, &request)
            .expect("difference should succeed");
        let _ = manager
            .compute_get_channel_difference(777, 0, 10)
            .expect("channel difference should succeed");

        assert_eq!(
            metrics
                .updates
                .sync_get_difference_total
                .load(Ordering::Relaxed),
            1
        );
        assert_eq!(
            metrics
                .updates
                .sync_get_channel_difference_total
                .load(Ordering::Relaxed),
            1
        );
    }

    #[test]
    fn manager_cleanup_metrics_track_pending_queue_size() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let metrics = Arc::new(SystemMetrics::default());
        manager.set_system_metrics(metrics.clone());

        assert_eq!(
            metrics
                .updates
                .cleanup_pending_tasks
                .load(Ordering::Relaxed),
            0
        );
        manager
            .confirm_qts_for_app_device(9, 42, 3, 10)
            .expect("confirm qts should succeed");
        assert_eq!(
            metrics
                .updates
                .cleanup_pending_tasks
                .load(Ordering::Relaxed),
            1
        );
        manager
            .confirm_qts_for_app_device(9, 42, 3, 9)
            .expect("non-monotonic confirm qts should still succeed");
        assert_eq!(
            metrics
                .updates
                .cleanup_pending_tasks
                .load(Ordering::Relaxed),
            1
        );
    }

    #[test]
    fn manager_cleanup_metrics_track_executed_and_failed_counts() {
        let manager = UpdatesManager::in_memory_legacy(Arc::new(UpdateStateManager::new()));
        let metrics = Arc::new(SystemMetrics::default());
        manager.set_system_metrics(metrics.clone());

        manager.record_cleanup_task_executed();
        manager.record_cleanup_task_failed();

        assert_eq!(
            metrics
                .updates
                .cleanup_executed_total
                .load(Ordering::Relaxed),
            1
        );
        assert_eq!(
            metrics.updates.cleanup_failed_total.load(Ordering::Relaxed),
            1
        );
    }

    // =========================================================
    // new_backend 路径端到端测试
    // =========================================================

    #[test]
    fn new_backend_use_new_backend_is_true() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));
        assert!(manager.use_new_backend());
    }

    #[test]
    fn new_backend_next_user_state_allocates_pts_seq() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));
        let s1 = manager.next_user_state(42);
        assert_eq!(s1.pts, 1);
        assert_eq!(s1.seq, 1);
        assert!(s1.date > 0);
        let s2 = manager.next_user_state(42);
        assert_eq!(s2.pts, 2);
        assert_eq!(s2.seq, 2);
    }

    #[test]
    fn new_backend_record_and_fetch_pts_roundtrip() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));
        let app_id = 9;

        // allocate & record
        let state = manager.next_user_state(42);
        manager.record_user_update_for_app_device(
            app_id,
            42,
            3,
            state.pts,
            state.seq,
            pts_update(state.pts as i32, 1),
        );

        // fetch via new_backend
        let fields = manager.fetch_pts_slice_fields(app_id, 42, 0);
        assert_eq!(fields.updates.len(), 1);
        assert_eq!(fields.earliest_pts, Some(state.pts));
        assert!(!fields.has_gap);
    }

    #[test]
    fn new_backend_fetch_pts_slice_fields_isolated_by_app_id() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));

        let app_id_written = 9;
        let app_id_other = 10;
        let user_id = 42;
        let state = manager.next_user_state(user_id);
        manager.record_user_update_for_app_device(
            app_id_written,
            user_id,
            3,
            state.pts,
            state.seq,
            pts_update(state.pts as i32, 1),
        );

        let fields_written_scope = manager.fetch_pts_slice_fields(app_id_written, user_id, 0);
        assert_eq!(fields_written_scope.updates.len(), 1);
        assert_eq!(fields_written_scope.earliest_pts, Some(state.pts));

        let fields_other_scope = manager.fetch_pts_slice_fields(app_id_other, user_id, 0);
        assert!(fields_other_scope.updates.is_empty());
        assert_eq!(fields_other_scope.earliest_pts, None);
        assert!(!fields_other_scope.has_gap);
    }

    #[test]
    fn new_backend_record_and_fetch_channel_roundtrip() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));

        let app_id = local_default_app_id();
        let channel_id = 777;
        let state = manager.next_channel_state(channel_id);
        manager.record_channel_update_for_app_device(
            app_id,
            channel_id,
            3,
            state.pts,
            0,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                    UpdateDeleteChannelMessagesCtor {
                        channel_id,
                        messages: vec![1001],
                        pts: state.pts as i32,
                        pts_count: 1,
                    },
                )),
            },
        );

        let fields = manager.fetch_channel_slice_fields(channel_id, 0);
        assert_eq!(fields.updates.len(), 1);
        assert_eq!(fields.earliest_pts, Some(state.pts));
    }

    #[test]
    fn channel_pts_is_independent_from_account_pts_and_delivery_seq() {
        let shared_backend = shared_memory_trait_bundle();
        let manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let channel_id = 777;
        let user_partition = UpdatePartitionKey::User { app_id, user_id };
        let device_partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        let channel_partition = UpdatePartitionKey::Channel { app_id, channel_id };

        manager
            .write_device_seq_update(
                app_id,
                user_id,
                device_id,
                100,
                vec![UkUpdate { kind: None }],
            )
            .expect("l1 write should allocate one delivery seq");
        shared_backend
            .pts_counter
            .advance_pts(user_partition, 2)
            .expect("account pts should be seeded");
        shared_backend
            .account_seq_counter
            .next_account_seq(user_partition)
            .expect("account seq should be seeded");

        let channel_update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                UpdateDeleteChannelMessagesCtor {
                    channel_id,
                    messages: vec![1001, 1002, 1003],
                    pts: 3,
                    pts_count: 3,
                },
            )),
        };
        shared_backend
            .pts_counter
            .advance_pts(channel_partition, 3)
            .expect("channel pts should advance independently");
        manager.record_channel_update_for_app_device(
            app_id,
            channel_id,
            device_id,
            3,
            0,
            channel_update,
        );

        assert_eq!(
            shared_backend
                .pts_counter
                .current_pts(channel_partition)
                .unwrap(),
            3
        );
        assert_eq!(
            shared_backend
                .pts_counter
                .current_pts(user_partition)
                .unwrap(),
            2
        );
        assert_eq!(
            shared_backend
                .account_seq_counter
                .current_account_seq(user_partition)
                .unwrap(),
            1
        );
        assert_eq!(
            shared_backend
                .delivery_seq_counter
                .current_delivery_seq(device_partition)
                .unwrap(),
            1
        );
        assert_eq!(
            shared_backend
                .delivery_seq_counter
                .current_delivery_seq(user_partition)
                .unwrap(),
            0
        );
        assert_eq!(
            shared_backend
                .seq_queue_store
                .count(device_partition)
                .unwrap(),
            1
        );

        let channel_messages = shared_backend
            .channel_message_store
            .list_channel_messages_since(channel_partition, 0)
            .expect("channel messages should be readable");
        assert_eq!(channel_messages.len(), 1);
        assert_eq!(channel_messages[0].pts_count, 3);
        assert_eq!(channel_messages[0].qts_count, 0);

        let account_messages = shared_backend
            .pts_message_store
            .list_pts_messages_since(user_partition, 0)
            .expect("account messages should be readable");
        assert!(account_messages.is_empty());
    }

    #[test]
    fn new_backend_record_and_fetch_qts_roundtrip() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));

        let state = manager.next_qts_for_app_user(9, 42);
        manager.record_qts_update_for_app_device(9, 42, 3, state.qts, 0, UkUpdate { kind: None });

        let fields = manager.fetch_qts_slice_fields(9, 42, 3, 0);
        assert_eq!(fields.updates.len(), 1);
        assert_eq!(fields.earliest_pts, Some(state.qts));

        let other_device_fields = manager.fetch_qts_slice_fields(9, 42, 4, 0);
        assert!(other_device_fields.updates.is_empty());
        assert_eq!(other_device_fields.earliest_pts, None);
    }

    #[test]
    fn sync_qts_direct_write_stores_same_four_layer_fields_as_event_path() {
        let manager = UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                storage_backend: UpdatesStorageBackend::Memory,
                async_write_enabled: false,
                ..UpdatesConfig::default()
            },
        );
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let qts = manager.next_qts_for_app_user(app_id, user_id).qts;
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewEncryptedMessage(
                im_protocol::protocol::UpdateNewEncryptedMessageCtor {
                    message: None,
                    qts: qts as i32,
                },
            )),
        };

        manager.record_qts_update_for_app_device(app_id, user_id, device_id, qts, 0, update);

        let backend = manager
            .new_backend
            .as_ref()
            .expect("new backend should be available");
        let device_partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        let stored = backend
            .qts_message_store
            .list_qts_messages_since(device_partition, 0)
            .expect("qts messages should be readable");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].pts, 0);
        assert_eq!(stored[0].pts_count, 0);
        assert_eq!(stored[0].qts, qts);
        assert_eq!(stored[0].qts_count, 1);
        assert_eq!(stored[0].target_device_id, Some(device_id));
        assert_eq!(stored[0].account_seq, None);
        assert_eq!(stored[0].delivery_seq, None);
        assert!(
            stored[0]
                .event_id
                .as_deref()
                .is_some_and(|id| id.starts_with("qts:")),
            "direct qts write should preserve event-path id shape: {:?}",
            stored[0].event_id
        );
    }

    #[test]
    fn sync_mode_with_attached_consumer_does_not_double_write_pts() {
        let shared_backend = shared_memory_trait_bundle();
        let manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                async_write_enabled: true,
                ..UpdatesConfig::default()
            },
            shared_backend.clone(),
        );
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let user_partition = UpdatePartitionKey::User { app_id, user_id };

        manager.record_user_update_for_app_device(
            app_id,
            user_id,
            device_id,
            1,
            0,
            pts_update(1, 1),
        );

        let direct_rows = shared_backend
            .pts_message_store
            .list_pts_messages_since(user_partition, 0)
            .expect("sync visibility row should be readable");
        assert_eq!(direct_rows.len(), 1);
        assert_eq!(direct_rows[0].pts, 1);
        assert_eq!(direct_rows[0].pts_count, 1);
        assert_eq!(direct_rows[0].account_seq, None);
        assert!(
            direct_rows[0]
                .event_id
                .as_deref()
                .is_some_and(|id| id.starts_with("pts:")),
            "sync visibility row should preserve event id: {:?}",
            direct_rows[0].event_id
        );

        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        let difference = manager
            .compute_get_difference(app_id, user_id, device_id, &request)
            .expect("sync visibility row should make difference immediately readable");
        match difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => {
                assert_eq!(value.other_updates.len(), 1);
            }
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                assert_eq!(value.other_updates.len(), 1);
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }

        let bus = manager
            .basu_event_bus()
            .expect("manager should expose basu event bus");
        let event = bus
            .poll_batch(10)
            .expect("poll should succeed")
            .into_iter()
            .find_map(|event| match event {
                UpdatesEvent::WritePts(message) => Some(message),
                _ => None,
            })
            .expect("forced sync write should still publish WritePts for fanout");
        assert_eq!(event.pts, 1);
        assert_eq!(event.event_id, direct_rows[0].event_id);
        bus.publish(UpdatesEvent::WritePts(event))
            .expect("republish consumed event for attached consumer verification");

        let consumer = WriteEventConsumer::with_backend(
            bus,
            Arc::new(UpdateStateManager::new()),
            shared_backend.clone(),
            Arc::clone(&shared_backend.qts_counter),
        );
        assert_eq!(consumer.consume_once(10), 1);

        let after_consumer = shared_backend
            .pts_message_store
            .list_pts_messages_since(user_partition, 0)
            .expect("pts messages should remain readable");
        assert_eq!(after_consumer.len(), 1);
        assert_eq!(after_consumer[0].pts, 1);
    }

    #[test]
    fn offline_account_write_does_not_advance_account_seq_until_boxing() {
        let shared_backend = shared_memory_trait_bundle();
        let manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                async_write_enabled: true,
                ..UpdatesConfig::default()
            },
            shared_backend.clone(),
        );
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let user_partition = UpdatePartitionKey::User { app_id, user_id };

        manager.record_user_update_for_app_device(
            app_id,
            user_id,
            device_id,
            7,
            99,
            pts_update(7, 1),
        );

        assert_eq!(
            shared_backend
                .account_seq_counter
                .current_account_seq(user_partition)
                .expect("account seq should be readable"),
            0
        );
        let bus = manager
            .basu_event_bus()
            .expect("manager should expose basu event bus");
        let batch = bus.poll_batch(10).expect("poll should succeed");
        let write_pts = batch
            .into_iter()
            .find_map(|event| match event {
                UpdatesEvent::WritePts(message) => Some(message),
                _ => None,
            })
            .expect("offline write should publish a WritePts event");
        assert_eq!(write_pts.account_seq, None);
        assert_eq!(write_pts.seq, 99);
        assert!(
            write_pts
                .event_id
                .as_deref()
                .is_some_and(|id| id.starts_with("pts:")),
            "offline write should retain deterministic event id: {:?}",
            write_pts.event_id
        );
    }

    #[test]
    fn online_boxing_advances_account_seq_once_per_updates_container() {
        let shared_backend = shared_memory_trait_bundle();
        let manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let user_partition = UpdatePartitionKey::User { app_id, user_id };
        let device_partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };

        let first = manager.write_pts_update(app_id, user_id, device_id, 0, 0, pts_update(0, 1));
        let second = manager.write_pts_update(app_id, user_id, device_id, 0, 0, pts_update(0, 1));

        assert_eq!(first.pts, 1);
        assert_eq!(first.seq, 1);
        assert_eq!(second.pts, 2);
        assert_eq!(second.seq, 2);
        assert_eq!(
            shared_backend
                .account_seq_counter
                .current_account_seq(user_partition)
                .expect("account seq should be readable"),
            2
        );
        assert_eq!(
            shared_backend
                .delivery_seq_counter
                .current_delivery_seq(device_partition)
                .expect("delivery seq should be readable"),
            0
        );

        let stored = shared_backend
            .pts_message_store
            .list_pts_messages_since(user_partition, 0)
            .expect("pts messages should be readable");
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0].account_seq, Some(1));
        assert_eq!(stored[0].seq, 1);
        assert_eq!(stored[1].account_seq, Some(2));
        assert_eq!(stored[1].seq, 2);
    }

    #[test]
    fn new_backend_compute_get_difference_returns_device_scoped_qts_updates() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));

        let state = manager.next_qts_for_app_user(9, 42);
        manager.record_qts_update_for_app_device(9, 42, 3, state.qts, 0, UkUpdate { kind: None });

        let difference = manager
            .compute_get_difference(
                9,
                42,
                3,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: None,
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("device qts difference should succeed");
        let update_count = match difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => value.other_updates.len(),
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                value.other_updates.len()
            }
            other => panic!("unexpected difference kind: {:?}", other),
        };
        assert_eq!(update_count, 1);

        let other_device_difference = manager
            .compute_get_difference(
                9,
                42,
                4,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: None,
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("other device qts difference should succeed");
        let other_device_update_count = match other_device_difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => value.other_updates.len(),
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                value.other_updates.len()
            }
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(_)) => 0,
            other => panic!("unexpected other device difference kind: {:?}", other),
        };
        assert_eq!(other_device_update_count, 0);
    }

    #[test]
    fn new_backend_compute_get_state_reads_from_trait_objects() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));

        // allocate state
        let _ = manager.next_user_state(42);
        let _ = manager.next_user_state(42);

        // read state
        let snapshot = manager.compute_get_state(0, 42, 3);
        assert_eq!(snapshot.pts, 2);
        assert_eq!(snapshot.seq, 2);
    }

    #[test]
    fn get_state_returns_account_seq_not_delivery_or_legacy_seq() {
        let shared_backend = shared_memory_trait_bundle();
        let manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let user_partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };

        shared_backend
            .account_seq_counter
            .next_account_seq(user_partition)
            .expect("account seq should advance");
        shared_backend
            .seq_counter
            .next_seq(user_partition)
            .expect("legacy seq should advance");
        shared_backend
            .seq_counter
            .next_seq(user_partition)
            .expect("legacy seq should advance again");
        for _ in 0..5 {
            shared_backend
                .delivery_seq_counter
                .next_delivery_seq(device_partition)
                .expect("delivery seq should advance");
        }

        let snapshot = manager.compute_get_state(9, 42, 3);

        assert_eq!(snapshot.seq, 1);
        assert_eq!(
            shared_backend
                .delivery_seq_counter
                .current_delivery_seq(device_partition)
                .unwrap(),
            5
        );
        assert_eq!(
            shared_backend
                .seq_counter
                .current_seq(user_partition)
                .unwrap(),
            2
        );
    }

    #[test]
    fn new_backend_get_difference_seq_fields_use_account_seq() {
        let shared_backend = shared_memory_trait_bundle();
        let manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let user_partition = UpdatePartitionKey::User { app_id, user_id };
        let device_partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };

        shared_backend
            .account_seq_counter
            .next_account_seq(user_partition)
            .expect("account seq should advance");
        for _ in 0..4 {
            shared_backend
                .seq_counter
                .next_seq(user_partition)
                .expect("legacy seq should advance");
        }
        for _ in 0..7 {
            shared_backend
                .delivery_seq_counter
                .next_delivery_seq(device_partition)
                .expect("delivery seq should advance");
        }

        let empty = manager
            .compute_get_difference(
                app_id,
                user_id,
                device_id,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: None,
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("empty difference should succeed");
        match empty.kind {
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(value)) => {
                assert_eq!(value.seq, 1);
            }
            other => panic!("unexpected empty difference kind: {:?}", other),
        }

        for pts in 1..=2 {
            shared_backend
                .pts_counter
                .next_pts(user_partition)
                .expect("pts should advance");
            shared_backend
                .pts_message_store
                .append_pts_message(
                    user_partition,
                    UpdateMessage {
                        app_id,
                        user_id,
                        device_id,
                        pts,
                        qts: 0,
                        seq: 99,
                        channel_id: None,
                        event_id: None,
                        update: UkUpdate { kind: None },

                        pts_count: 0,
                        qts_count: 1,
                        target_device_id: None,
                        account_seq: None,
                        delivery_seq: None,
                    },
                )
                .expect("pts message should append");
        }

        let full = manager
            .compute_get_difference(
                app_id,
                user_id,
                device_id,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: Some(10),
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("full difference should succeed");
        match full.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => {
                let state = value.state.expect("difference state should exist");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(inner)) => {
                        assert_eq!(inner.seq, 1);
                    }
                    other => panic!("unexpected full difference state: {:?}", other),
                }
            }
            other => panic!("unexpected full difference kind: {:?}", other),
        }

        let slice = manager
            .compute_get_difference(
                app_id,
                user_id,
                device_id,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: Some(1),
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("slice difference should succeed");
        match slice.kind {
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                let state = value
                    .intermediate_state
                    .expect("difference slice intermediate state should exist");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(inner)) => {
                        assert_eq!(inner.seq, 1);
                    }
                    other => panic!("unexpected slice difference state: {:?}", other),
                }
            }
            other => panic!("unexpected slice difference kind: {:?}", other),
        }

        assert_eq!(
            shared_backend
                .seq_counter
                .current_seq(user_partition)
                .unwrap(),
            4
        );
        assert_eq!(
            shared_backend
                .delivery_seq_counter
                .current_delivery_seq(device_partition)
                .unwrap(),
            7
        );
        assert_eq!(
            shared_backend
                .delivery_seq_counter
                .current_delivery_seq(user_partition)
                .unwrap(),
            0
        );
    }

    #[test]
    fn new_backend_compute_get_channel_difference_reads_from_trait_objects() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));

        let state = manager.next_channel_state(777);
        manager.record_channel_update_for_app_device(
            9,
            777,
            3,
            state.pts,
            0,
            UkUpdate { kind: None },
        );

        let result = manager.compute_get_channel_difference(777, 0, 100);
        assert!(result.is_ok());
    }

    #[test]
    fn channel_difference_is_isolated_by_app_id() {
        let shared_backend = shared_memory_trait_bundle();
        let manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let channel_id = 777;
        let app_9_partition = UpdatePartitionKey::Channel {
            app_id: 9,
            channel_id,
        };
        let app_10_partition = UpdatePartitionKey::Channel {
            app_id: 10,
            channel_id,
        };

        shared_backend
            .pts_counter
            .advance_pts(app_9_partition, 1)
            .expect("app 9 channel pts should advance");
        shared_backend
            .channel_message_store
            .append_channel_message(
                app_9_partition,
                UpdateMessage {
                    app_id: 9,
                    user_id: 0,
                    device_id: 3,
                    pts: 1,
                    qts: 0,
                    seq: 0,
                    channel_id: Some(channel_id),
                    event_id: Some("app-9-channel-event".to_string()),
                    update: UkUpdate {
                        kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                            UpdateDeleteChannelMessagesCtor {
                                channel_id,
                                messages: vec![9001],
                                pts: 1,
                                pts_count: 1,
                            },
                        )),
                    },
                    pts_count: 1,
                    qts_count: 0,
                    target_device_id: None,
                    account_seq: None,
                    delivery_seq: None,
                },
            )
            .expect("app 9 channel message should append");
        shared_backend
            .pts_counter
            .advance_pts(app_10_partition, 1)
            .expect("app 10 channel pts should advance");
        shared_backend
            .channel_message_store
            .append_channel_message(
                app_10_partition,
                UpdateMessage {
                    app_id: 10,
                    user_id: 0,
                    device_id: 3,
                    pts: 1,
                    qts: 0,
                    seq: 0,
                    channel_id: Some(channel_id),
                    event_id: Some("app-10-channel-event".to_string()),
                    update: UkUpdate {
                        kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                            UpdateDeleteChannelMessagesCtor {
                                channel_id,
                                messages: vec![10001],
                                pts: 1,
                                pts_count: 1,
                            },
                        )),
                    },
                    pts_count: 1,
                    qts_count: 0,
                    target_device_id: None,
                    account_seq: None,
                    delivery_seq: None,
                },
            )
            .expect("app 10 channel message should append");

        let app_9_difference = manager
            .compute_get_channel_difference_for_app(9, channel_id, 0, 100)
            .expect("app 9 channel difference should succeed");
        let app_10_difference = manager
            .compute_get_channel_difference_for_app(10, channel_id, 0, 100)
            .expect("app 10 channel difference should succeed");

        assert_eq!(
            channel_difference_deleted_message_ids(app_9_difference),
            vec![9001]
        );
        assert_eq!(
            channel_difference_deleted_message_ids(app_10_difference),
            vec![10001]
        );
    }

    #[test]
    fn legacy_channel_difference_is_isolated_by_app_id() {
        let legacy_state = Arc::new(UpdateStateManager::new());
        let manager = UpdatesManager::in_memory_legacy(legacy_state.clone());
        let channel_id = 778;

        for (app_id, message_id) in [(9, 9001), (10, 10001)] {
            legacy_state.next_channel_state_for_app(app_id, channel_id);
            legacy_state.record_channel_update_for_app(
                app_id,
                channel_id,
                1,
                UkUpdate {
                    kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                        UpdateDeleteChannelMessagesCtor {
                            channel_id,
                            messages: vec![message_id],
                            pts: 1,
                            pts_count: 1,
                        },
                    )),
                },
            );
        }

        let app_9_difference = manager
            .compute_get_channel_difference_for_app(9, channel_id, 0, 10)
            .expect("app 9 legacy channel difference should succeed");
        let app_10_difference = manager
            .compute_get_channel_difference_for_app(10, channel_id, 0, 10)
            .expect("app 10 legacy channel difference should succeed");

        assert_eq!(
            channel_difference_deleted_message_ids(app_9_difference),
            vec![9001]
        );
        assert_eq!(
            channel_difference_deleted_message_ids(app_10_difference),
            vec![10001]
        );
    }

    #[test]
    fn pts_recovery_jump_is_repaired_by_get_difference() {
        let shared_backend = shared_memory_trait_bundle();
        let manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let user_partition = UpdatePartitionKey::User { app_id, user_id };

        shared_backend
            .pts_counter
            .advance_pts(user_partition, 10)
            .expect("pts watermark should jump after cache recovery");
        shared_backend
            .pts_message_store
            .append_pts_message(
                user_partition,
                UpdateMessage {
                    app_id,
                    user_id,
                    device_id,
                    pts: 11,
                    qts: 0,
                    seq: 0,
                    channel_id: None,
                    event_id: None,
                    update: pts_update(11, 1),
                    pts_count: 1,
                    qts_count: 0,
                    target_device_id: None,
                    account_seq: None,
                    delivery_seq: None,
                },
            )
            .expect("post-jump pts message should append");
        shared_backend
            .pts_counter
            .next_pts(user_partition)
            .expect("current pts should include post-jump message");

        let difference = manager
            .compute_get_difference(
                app_id,
                user_id,
                device_id,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: None,
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("difference should succeed");
        assert!(matches!(
            difference.kind,
            Some(updates_difference::Kind::UpdatesDifferenceTooLong(value)) if value.pts == 11
        ));
    }

    #[test]
    fn channel_pts_recovery_jump_is_repaired_by_get_channel_difference() {
        let shared_backend = shared_memory_trait_bundle();
        let manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let app_id = 1;
        let channel_id = 777;
        let channel_partition = UpdatePartitionKey::Channel { app_id, channel_id };

        shared_backend
            .pts_counter
            .advance_pts(channel_partition, 10)
            .expect("channel pts watermark should jump after cache recovery");
        shared_backend
            .channel_message_store
            .append_channel_message(
                channel_partition,
                UpdateMessage {
                    app_id,
                    user_id: 0,
                    device_id: 3,
                    pts: 11,
                    qts: 0,
                    seq: 0,
                    channel_id: Some(channel_id),
                    event_id: None,
                    update: UkUpdate { kind: None },
                    pts_count: 1,
                    qts_count: 0,
                    target_device_id: None,
                    account_seq: None,
                    delivery_seq: None,
                },
            )
            .expect("post-jump channel message should append");
        shared_backend
            .pts_counter
            .next_pts(channel_partition)
            .expect("current channel pts should include post-jump message");

        let difference = manager
            .compute_get_channel_difference(channel_id, 0, 100)
            .expect("channel difference should succeed");
        assert!(matches!(
            difference.kind,
            Some(updates_channel_difference::Kind::UpdatesChannelDifferenceTooLong(_))
        ));
    }

    #[test]
    fn new_backend_get_difference_uses_pts_count_for_limit_and_gap() {
        let shared_backend = shared_memory_trait_bundle();
        let manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let user_partition = UpdatePartitionKey::User { app_id, user_id };

        shared_backend
            .pts_counter
            .advance_pts(user_partition, 5)
            .expect("pts should advance by total count");
        shared_backend
            .pts_message_store
            .append_pts_message(
                user_partition,
                UpdateMessage {
                    app_id,
                    user_id,
                    device_id,
                    pts: 4,
                    qts: 0,
                    seq: 0,
                    channel_id: None,
                    event_id: None,
                    update: UkUpdate { kind: None },
                    pts_count: 3,
                    qts_count: 0,
                    target_device_id: None,
                    account_seq: None,
                    delivery_seq: None,
                },
            )
            .expect("first pts message should append");
        shared_backend
            .pts_message_store
            .append_pts_message(
                user_partition,
                UpdateMessage {
                    app_id,
                    user_id,
                    device_id,
                    pts: 6,
                    qts: 0,
                    seq: 0,
                    channel_id: None,
                    event_id: None,
                    update: UkUpdate { kind: None },
                    pts_count: 2,
                    qts_count: 0,
                    target_device_id: None,
                    account_seq: None,
                    delivery_seq: None,
                },
            )
            .expect("second pts message should append");

        let slice = manager
            .compute_get_difference(
                app_id,
                user_id,
                device_id,
                &UpdatesGetDifferenceRequest {
                    pts: 1,
                    pts_limit: Some(3),
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("difference should succeed");

        match slice.kind {
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                assert_eq!(value.other_updates.len(), 1);
                let state = value
                    .intermediate_state
                    .expect("slice should carry intermediate state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(inner)) => {
                        assert_eq!(inner.pts, 4);
                    }
                    other => panic!("unexpected state kind: {:?}", other),
                }
            }
            other => panic!("expected count-limited slice, got {:?}", other),
        }
    }

    #[test]
    fn new_backend_get_difference_uses_pts_count_for_total_limit() {
        let shared_backend = shared_memory_trait_bundle();
        let manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let user_partition = UpdatePartitionKey::User { app_id, user_id };

        shared_backend
            .pts_counter
            .advance_pts(user_partition, 5)
            .expect("pts should advance by total count");
        for (pts, pts_count) in [(3, 2), (5, 3)] {
            shared_backend
                .pts_message_store
                .append_pts_message(
                    user_partition,
                    UpdateMessage {
                        app_id,
                        user_id,
                        device_id,
                        pts,
                        qts: 0,
                        seq: 0,
                        channel_id: None,
                        event_id: None,
                        update: UkUpdate { kind: None },
                        pts_count,
                        qts_count: 0,
                        target_device_id: None,
                        account_seq: None,
                        delivery_seq: None,
                    },
                )
                .expect("pts message should append");
        }

        let too_long = manager
            .compute_get_difference(
                app_id,
                user_id,
                device_id,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: Some(10),
                    pts_total_limit: Some(4),
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("difference should succeed");

        assert!(matches!(
            too_long.kind,
            Some(updates_difference::Kind::UpdatesDifferenceTooLong(_))
        ));
    }

    #[test]
    fn new_backend_get_difference_recovers_multi_step_pts_delete_messages() {
        let shared_backend = shared_memory_trait_bundle();
        let manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let user_partition = UpdatePartitionKey::User { app_id, user_id };

        shared_backend
            .pts_counter
            .advance_pts(user_partition, 3)
            .expect("batch delete should advance pts by pts_count");
        shared_backend
            .pts_message_store
            .append_pts_message(
                user_partition,
                UpdateMessage {
                    app_id,
                    user_id,
                    device_id,
                    pts: 3,
                    qts: 0,
                    seq: 0,
                    channel_id: None,
                    event_id: None,
                    update: pts_update(3, 3),
                    pts_count: 3,
                    qts_count: 0,
                    target_device_id: None,
                    account_seq: None,
                    delivery_seq: None,
                },
            )
            .expect("multi-step pts message should append");

        let difference = manager
            .compute_get_difference(
                app_id,
                user_id,
                device_id,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: Some(10),
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("multi-step pts difference should succeed");

        match difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => {
                assert_eq!(value.other_updates.len(), 1);
                let state = value.state.expect("full difference should carry state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(inner)) => {
                        assert_eq!(inner.pts, 3);
                    }
                    other => panic!("unexpected state kind: {:?}", other),
                }
            }
            other => panic!("expected full difference for multi-step pts, got {other:?}"),
        }
    }

    #[test]
    fn new_backend_get_difference_does_not_read_l1_seq_queue() {
        let shared_backend = shared_memory_trait_bundle();
        let manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let device_partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };

        manager
            .write_device_seq_update(
                app_id,
                user_id,
                device_id,
                100,
                vec![UkUpdate { kind: None }],
            )
            .expect("l1 device seq update should enqueue");

        assert_eq!(
            shared_backend
                .seq_queue_store
                .get_after(device_partition, 0, 10)
                .expect("l1 queue should be readable")
                .len(),
            1
        );

        let difference = manager
            .compute_get_difference(
                app_id,
                user_id,
                device_id,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: None,
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: None,
                    ..Default::default()
                },
            )
            .expect("difference should not fail when only l1 queue has updates");

        match difference.kind {
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(_)) => {}
            other => panic!(
                "getDifference must not return L1 seq queue updates: {:?}",
                other
            ),
        }
        assert_eq!(
            shared_backend
                .seq_queue_store
                .get_after(device_partition, 0, 10)
                .expect("l1 queue should remain untouched by getDifference")
                .len(),
            1
        );
    }

    #[test]
    fn new_backend_get_difference_uses_qts_count_for_limit_and_gap() {
        let shared_backend = shared_memory_trait_bundle();
        let manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
            shared_backend.clone(),
        );
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let device_partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };

        shared_backend
            .qts_counter
            .advance_qts(device_partition, 5)
            .expect("qts should advance by total count");
        shared_backend
            .qts_message_store
            .append_qts_message(
                device_partition,
                UpdateMessage {
                    app_id,
                    user_id,
                    device_id,
                    pts: 0,
                    qts: 4,
                    seq: 0,
                    channel_id: None,
                    event_id: None,
                    update: UkUpdate { kind: None },
                    pts_count: 0,
                    qts_count: 3,
                    target_device_id: Some(device_id),
                    account_seq: None,
                    delivery_seq: None,
                },
            )
            .expect("first qts message should append");
        shared_backend
            .qts_message_store
            .append_qts_message(
                device_partition,
                UpdateMessage {
                    app_id,
                    user_id,
                    device_id,
                    pts: 0,
                    qts: 6,
                    seq: 0,
                    channel_id: None,
                    event_id: None,
                    update: UkUpdate { kind: None },
                    pts_count: 0,
                    qts_count: 2,
                    target_device_id: Some(device_id),
                    account_seq: None,
                    delivery_seq: None,
                },
            )
            .expect("second qts message should append");

        let slice = manager
            .compute_get_difference(
                app_id,
                user_id,
                device_id,
                &UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: None,
                    pts_total_limit: None,
                    date: 0,
                    qts: 1,
                    qts_limit: Some(3),
                    ..Default::default()
                },
            )
            .expect("difference should succeed");

        match slice.kind {
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                assert_eq!(value.other_updates.len(), 1);
                let state = value
                    .intermediate_state
                    .expect("slice should carry intermediate state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(inner)) => {
                        assert_eq!(inner.qts, 4);
                    }
                    other => panic!("unexpected state kind: {:?}", other),
                }
            }
            other => panic!("expected qts count-limited slice, got {:?}", other),
        }
    }

    // ----- Supergroup Dispatch Tests -----

    #[test]
    fn supergroup_dispatch_realtime_below_threshold() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));

        // 100 members < 2000 → Realtime mode
        let member_ids: Vec<i64> = (1..=100).collect();
        manager.record_supergroup_update(
            9,
            555,
            3,
            100,
            &member_ids,
            1,
            0,
            UkUpdate { kind: None },
        );

        // In Realtime mode, updates go to user PTS, not channel PTS.
        // Check dispatch mode is Realtime.
        let mode = manager.supergroup_dispatch_mode(9, 555);
        assert_eq!(mode, SupergroupDispatchMode::Realtime);
    }

    #[test]
    fn supergroup_dispatch_channel_above_threshold() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));

        // 3000 members >= 2000 → Channel mode
        let member_ids: Vec<i64> = (1..=3000).collect();
        manager.record_supergroup_update(
            9,
            555,
            3,
            3000,
            &member_ids,
            1,
            0,
            UkUpdate { kind: None },
        );

        let mode = manager.supergroup_dispatch_mode(9, 555);
        assert_eq!(mode, SupergroupDispatchMode::Channel);
    }

    #[test]
    fn supergroup_above_threshold_uses_channel_pts_read_diffusion() {
        let shared_backend = shared_memory_trait_bundle();
        let manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                supergroup_realtime_threshold: 3,
                ..UpdatesConfig::default()
            },
            shared_backend.clone(),
        );
        let app_id = 9;
        let supergroup_id = 555;
        let device_id = 3;
        let member_ids = vec![42, 43, 44];

        manager.record_supergroup_update(
            app_id,
            supergroup_id,
            device_id,
            member_ids.len(),
            &member_ids,
            1,
            0,
            channel_pts_update(supergroup_id, 1, 1),
        );

        assert_eq!(
            manager.supergroup_dispatch_mode(app_id, supergroup_id),
            SupergroupDispatchMode::Channel
        );
        let channel_partition = UpdatePartitionKey::Channel {
            app_id,
            channel_id: supergroup_id,
        };
        assert_eq!(
            shared_backend
                .channel_message_store
                .list_channel_messages_since(channel_partition, 0)
                .expect("channel messages should be readable")
                .len(),
            1
        );
        for user_id in member_ids {
            let user_partition = UpdatePartitionKey::User { app_id, user_id };
            assert_eq!(
                shared_backend
                    .pts_message_store
                    .list_pts_messages_since(user_partition, 0)
                    .expect("user pts messages should be readable")
                    .len(),
                0
            );
        }
    }

    #[test]
    fn supergroup_below_threshold_uses_write_diffusion_only_when_allowed() {
        let shared_backend = shared_memory_trait_bundle();
        let manager = UpdatesManager::with_shared_backend(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig {
                supergroup_realtime_threshold: 3,
                ..UpdatesConfig::default()
            },
            shared_backend.clone(),
        );
        let app_id = 9;
        let supergroup_id = 555;
        let device_id = 3;
        let member_ids = vec![42, 43];

        manager.record_supergroup_update(
            app_id,
            supergroup_id,
            device_id,
            member_ids.len(),
            &member_ids,
            1,
            0,
            pts_update(1, 1),
        );

        assert_eq!(
            manager.supergroup_dispatch_mode(app_id, supergroup_id),
            SupergroupDispatchMode::Realtime
        );
        let channel_partition = UpdatePartitionKey::Channel {
            app_id,
            channel_id: supergroup_id,
        };
        assert_eq!(
            shared_backend
                .channel_message_store
                .list_channel_messages_since(channel_partition, 0)
                .expect("channel messages should be readable")
                .len(),
            0
        );
        for user_id in member_ids {
            let user_partition = UpdatePartitionKey::User { app_id, user_id };
            assert_eq!(
                shared_backend
                    .pts_message_store
                    .list_pts_messages_since(user_partition, 0)
                    .expect("user pts messages should be readable")
                    .len(),
                1
            );
        }
    }

    #[test]
    fn supergroup_cache_invalidation() {
        let manager = UpdatesManager::with_new_backend_forced(Arc::new(UpdateStateManager::new()));

        // Set cache with 100 members
        manager.record_supergroup_update(9, 555, 3, 100, &[1, 2, 3], 1, 0, UkUpdate { kind: None });
        assert_eq!(
            manager.supergroup_dispatch_mode(9, 555),
            SupergroupDispatchMode::Realtime,
        );

        // Invalidate cache
        manager.invalidate_supergroup_cache(9, 555);

        // After invalidation, member_count defaults to 0 → Realtime
        assert_eq!(
            manager.supergroup_dispatch_mode(9, 555),
            SupergroupDispatchMode::Realtime,
        );
    }

    #[test]
    fn updates_four_layer_delivery_l2_l3_difference_smoke() {
        new_backend_get_difference_does_not_read_l1_seq_queue();
        new_backend_compute_get_difference_returns_device_scoped_qts_updates();
        channel_pts_is_independent_from_account_pts_and_delivery_seq();
        new_backend_compute_get_channel_difference_reads_from_trait_objects();
    }
}
