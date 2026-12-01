//! Updates storage selection, connection factory, and repository contracts.

use std::{sync::Arc, time::Duration};

use super::counter_cache::{
    CachedAccountSeqCounter, CachedDeliverySeqCounter, CachedPtsCounter, CachedQtsCounter,
    CachedSeqCounter, FollowStorageCounterSegmentStore, InMemoryCounterCache,
};
#[cfg(feature = "postgres")]
use super::diesel_unified_backend::{
    DieselAccountSeqCounterFacade, DieselCountersFacade, DieselDeliverySeqCounterFacade,
    DieselUpdatesBackend,
};
use super::memory::{
    MemoryChannelMessageStore, MemoryCleanupTaskStore, MemoryDeliveryMsgIdMapStore,
    MemoryDevicePushProgress, MemoryEventDedupStore, MemoryPtsCounter, MemoryPtsMessageStore,
    MemoryQtsCounter, MemoryQtsMessageStore, MemorySeqCounter, MemorySeqQueueStore,
    MemoryUpdatesBackend,
};
#[cfg(feature = "scylla-backend")]
use super::scylla_backend::{ScyllaUpdatesBackend, DEFAULT_UPDATES_SCYLLA_KEYSPACE};
use crate::push::external_push_failure_store::{
    ExternalPushFailureStore, InMemoryExternalPushFailureStore,
};
use crate::updates::config::{
    CounterCacheBackend, CounterMode, EventBusBackend, UpdatesConfig, UpdatesStorageBackend,
};
use crate::updates::event_bus::BasuEventBus;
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

/// 存储后端运行时选择结果（当前阶段以可观测、可配置为主）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatesStorageRuntime {
    Memory(MemoryUpdatesBackend),
    Diesel,
    Fjall,
    ScyllaDb,
    MongoDb,
}

/// 事件总线运行时选择结果（当前阶段以可观测、可配置为主）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatesEventBusRuntime {
    Basu(BasuEventBus),
    Kafka,
    Nats,
    Iggy,
    RabbitMQ,
}

/// 计数器运行时选择结果（Phase 5 Redis 增强层）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatesCounterRuntime {
    FollowStorage,
    RedisStandalone,
    CachedRedis,
    CachedInMemory,
}

/// SeqQueue 运行时选择结果（支持 Redis 正交叠加）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatesSeqQueueRuntime {
    FollowStorage,
    RedisOverlay,
}

/// Updates 后端工厂输出。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdatesBackendSelection {
    pub storage: UpdatesStorageRuntime,
    pub event_bus: UpdatesEventBusRuntime,
    pub counter_mode: CounterMode,
    pub counter_runtime: UpdatesCounterRuntime,
    pub redis_seq_queue_enabled: bool,
    pub seq_queue_runtime: UpdatesSeqQueueRuntime,
    pub async_write_enabled: bool,
}

/// 已实例化的 Updates 存储后端。
#[derive(Debug, Clone)]
pub enum UpdatesStorageInstance {
    Memory(Arc<MemoryUpdatesBackend>),
    #[cfg(feature = "postgres")]
    Diesel(Arc<DieselUpdatesBackend>),
    #[cfg(feature = "scylla-backend")]
    Scylla(Arc<ScyllaUpdatesBackend>),
}

/// Trait 对象集合（用于新后端路径，Phase 3.0）。
///
/// 由 `UpdatesStorage::build_trait_bundle()` 构造。
#[derive(Clone)]
pub struct UpdatesTraitBundle {
    pub pts_counter: Arc<dyn PtsCounter>,
    pub seq_counter: Arc<dyn SeqCounter>,
    pub account_seq_counter: Arc<dyn AccountSeqCounter>,
    pub delivery_seq_counter: Arc<dyn DeliverySeqCounter>,
    pub qts_counter: Arc<dyn QtsCounter>,
    pub pts_message_store: Arc<dyn PtsMessageStore>,
    pub qts_message_store: Arc<dyn QtsMessageStore>,
    pub channel_message_store: Arc<dyn ChannelMessageStore>,
    pub seq_queue_store: Arc<dyn SeqQueueStore>,
    pub cleanup_task_store: Arc<dyn CleanupTaskStore>,
    pub device_push_progress: Arc<dyn DevicePushProgress>,
    pub delivery_msg_id_map_store: Arc<dyn DeliveryMsgIdMapStore>,
    pub event_dedup_store: Arc<dyn EventDedupStore>,
    pub external_push_failure_store: Option<Arc<dyn ExternalPushFailureStore>>,
}

/// Trait bundle 构建诊断。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraitBundleDiagnostics {
    pub can_build_bundle: bool,
    pub missing_traits: Vec<&'static str>,
}

/// Updates 存储实例及其共享仓储。
///
/// `trait_bundle` 在构造时一次性构建并缓存，后续 clone 共享同一组 trait 对象。
#[derive(Clone)]
pub struct UpdatesStorage {
    pub selection: UpdatesBackendSelection,
    pub storage_instance: Option<UpdatesStorageInstance>,
    seq_queue_ttl: Duration,
    /// 预构建的 trait 对象集合（Memory / Diesel 等均在工厂阶段一次性构建）。
    trait_bundle: Option<UpdatesTraitBundle>,
}

impl std::fmt::Debug for UpdatesStorage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdatesStorage")
            .field("selection", &self.selection)
            .field("storage_instance", &self.storage_instance)
            .field("seq_queue_ttl", &self.seq_queue_ttl)
            .field("trait_bundle", &self.trait_bundle.as_ref().map(|_| "..."))
            .finish()
    }
}

impl UpdatesStorage {
    /// 返回当前存储是否为内存实现。
    pub fn has_memory_storage(&self) -> bool {
        matches!(
            self.storage_instance,
            Some(UpdatesStorageInstance::Memory(_))
        )
    }

    /// Exposes a co-located PostgreSQL journal only for counters that follow native storage.
    #[cfg(feature = "postgres")]
    pub fn postgres_fixed_writes(&self) -> Option<Arc<DieselUpdatesBackend>> {
        match (&self.storage_instance, self.selection.counter_runtime) {
            (
                Some(UpdatesStorageInstance::Diesel(backend)),
                UpdatesCounterRuntime::FollowStorage,
            ) => Some(Arc::clone(backend)),
            _ => None,
        }
    }

    // ── trait 对象提取方法 (Phase 3.0 Step 3.1) ──────────────────────

    /// 提取 PtsCounter trait 对象。
    pub fn pts_counter(&self) -> Option<Arc<dyn PtsCounter>> {
        if let Some(bundle) = &self.trait_bundle {
            return Some(Arc::clone(&bundle.pts_counter));
        }
        match &self.storage_instance {
            Some(UpdatesStorageInstance::Memory(_)) => {
                Some(Arc::new(MemoryPtsCounter::default()) as Arc<dyn PtsCounter>)
            }
            #[cfg(feature = "postgres")]
            Some(UpdatesStorageInstance::Diesel(backend)) => {
                Some(Arc::new(DieselCountersFacade::new(Arc::clone(backend))) as Arc<dyn PtsCounter>)
            }
            #[cfg(feature = "scylla-backend")]
            Some(UpdatesStorageInstance::Scylla(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn PtsCounter>)
            }
            _ => None,
        }
    }

    /// 提取 SeqCounter trait 对象。
    pub fn seq_counter(&self) -> Option<Arc<dyn SeqCounter>> {
        if let Some(bundle) = &self.trait_bundle {
            return Some(Arc::clone(&bundle.seq_counter));
        }
        match &self.storage_instance {
            Some(UpdatesStorageInstance::Memory(_)) => {
                Some(Arc::new(MemorySeqCounter::default()) as Arc<dyn SeqCounter>)
            }
            #[cfg(feature = "postgres")]
            Some(UpdatesStorageInstance::Diesel(backend)) => {
                Some(Arc::new(DieselCountersFacade::new(Arc::clone(backend))) as Arc<dyn SeqCounter>)
            }
            #[cfg(feature = "scylla-backend")]
            Some(UpdatesStorageInstance::Scylla(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn SeqCounter>)
            }
            _ => None,
        }
    }

    /// 提取 AccountSeqCounter trait 对象。
    pub fn account_seq_counter(&self) -> Option<Arc<dyn AccountSeqCounter>> {
        if let Some(bundle) = &self.trait_bundle {
            return Some(Arc::clone(&bundle.account_seq_counter));
        }
        match &self.storage_instance {
            Some(UpdatesStorageInstance::Memory(_)) => {
                Some(Arc::new(MemorySeqCounter::default()) as Arc<dyn AccountSeqCounter>)
            }
            #[cfg(feature = "postgres")]
            Some(UpdatesStorageInstance::Diesel(backend)) => Some(Arc::new(
                DieselAccountSeqCounterFacade::new(Arc::clone(backend)),
            )
                as Arc<dyn AccountSeqCounter>),
            #[cfg(feature = "scylla-backend")]
            Some(UpdatesStorageInstance::Scylla(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn AccountSeqCounter>)
            }
            _ => None,
        }
    }

    /// 提取 DeliverySeqCounter trait 对象。
    pub fn delivery_seq_counter(&self) -> Option<Arc<dyn DeliverySeqCounter>> {
        if let Some(bundle) = &self.trait_bundle {
            return Some(Arc::clone(&bundle.delivery_seq_counter));
        }
        match &self.storage_instance {
            Some(UpdatesStorageInstance::Memory(_)) => {
                Some(Arc::new(MemorySeqCounter::default()) as Arc<dyn DeliverySeqCounter>)
            }
            #[cfg(feature = "postgres")]
            Some(UpdatesStorageInstance::Diesel(backend)) => Some(Arc::new(
                DieselDeliverySeqCounterFacade::new(Arc::clone(backend)),
            )
                as Arc<dyn DeliverySeqCounter>),
            #[cfg(feature = "scylla-backend")]
            Some(UpdatesStorageInstance::Scylla(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn DeliverySeqCounter>)
            }
            _ => None,
        }
    }

    /// 提取 QtsCounter trait 对象。
    pub fn qts_counter(&self) -> Option<Arc<dyn QtsCounter>> {
        if let Some(bundle) = &self.trait_bundle {
            return Some(Arc::clone(&bundle.qts_counter));
        }
        match &self.storage_instance {
            Some(UpdatesStorageInstance::Memory(_)) => {
                Some(Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>)
            }
            #[cfg(feature = "postgres")]
            Some(UpdatesStorageInstance::Diesel(backend)) => {
                Some(Arc::new(DieselCountersFacade::new(Arc::clone(backend))) as Arc<dyn QtsCounter>)
            }
            #[cfg(feature = "scylla-backend")]
            Some(UpdatesStorageInstance::Scylla(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn QtsCounter>)
            }
            _ => None,
        }
    }

    /// 提取 PtsMessageStore trait 对象。
    pub fn pts_message_store(&self) -> Option<Arc<dyn PtsMessageStore>> {
        match &self.storage_instance {
            Some(UpdatesStorageInstance::Memory(_)) => {
                Some(Arc::new(MemoryPtsMessageStore::default()) as Arc<dyn PtsMessageStore>)
            }
            #[cfg(feature = "postgres")]
            Some(UpdatesStorageInstance::Diesel(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn PtsMessageStore>)
            }
            #[cfg(feature = "scylla-backend")]
            Some(UpdatesStorageInstance::Scylla(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn PtsMessageStore>)
            }
            _ => None,
        }
    }

    /// 提取 QtsMessageStore trait 对象。
    pub fn qts_message_store(&self) -> Option<Arc<dyn QtsMessageStore>> {
        match &self.storage_instance {
            Some(UpdatesStorageInstance::Memory(_)) => {
                Some(Arc::new(MemoryQtsMessageStore::default()) as Arc<dyn QtsMessageStore>)
            }
            #[cfg(feature = "postgres")]
            Some(UpdatesStorageInstance::Diesel(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn QtsMessageStore>)
            }
            #[cfg(feature = "scylla-backend")]
            Some(UpdatesStorageInstance::Scylla(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn QtsMessageStore>)
            }
            _ => None,
        }
    }

    /// 提取 ChannelMessageStore trait 对象。
    pub fn channel_message_store(&self) -> Option<Arc<dyn ChannelMessageStore>> {
        match &self.storage_instance {
            Some(UpdatesStorageInstance::Memory(_)) => {
                Some(Arc::new(MemoryChannelMessageStore::default()) as Arc<dyn ChannelMessageStore>)
            }
            #[cfg(feature = "postgres")]
            Some(UpdatesStorageInstance::Diesel(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn ChannelMessageStore>)
            }
            #[cfg(feature = "scylla-backend")]
            Some(UpdatesStorageInstance::Scylla(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn ChannelMessageStore>)
            }
            _ => None,
        }
    }

    /// 提取 SeqQueueStore trait 对象。
    pub fn seq_queue_store(&self) -> Option<Arc<dyn SeqQueueStore>> {
        match &self.storage_instance {
            Some(UpdatesStorageInstance::Memory(_)) => {
                Some(Arc::new(MemorySeqQueueStore::new(self.seq_queue_ttl))
                    as Arc<dyn SeqQueueStore>)
            }
            #[cfg(feature = "postgres")]
            Some(UpdatesStorageInstance::Diesel(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn SeqQueueStore>)
            }
            #[cfg(feature = "scylla-backend")]
            Some(UpdatesStorageInstance::Scylla(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn SeqQueueStore>)
            }
            _ => None,
        }
    }

    /// 提取 CleanupTaskStore trait 对象。
    pub fn cleanup_task_store(&self) -> Option<Arc<dyn CleanupTaskStore>> {
        match &self.storage_instance {
            Some(UpdatesStorageInstance::Memory(_)) => {
                Some(Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>)
            }
            #[cfg(feature = "postgres")]
            Some(UpdatesStorageInstance::Diesel(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn CleanupTaskStore>)
            }
            #[cfg(feature = "scylla-backend")]
            Some(UpdatesStorageInstance::Scylla(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn CleanupTaskStore>)
            }
            _ => None,
        }
    }

    /// 提取 DevicePushProgress trait 对象。
    pub fn device_push_progress(&self) -> Option<Arc<dyn DevicePushProgress>> {
        match &self.storage_instance {
            Some(UpdatesStorageInstance::Memory(_)) => {
                Some(Arc::new(MemoryDevicePushProgress::default()) as Arc<dyn DevicePushProgress>)
            }
            #[cfg(feature = "postgres")]
            Some(UpdatesStorageInstance::Diesel(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn DevicePushProgress>)
            }
            #[cfg(feature = "scylla-backend")]
            Some(UpdatesStorageInstance::Scylla(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn DevicePushProgress>)
            }
            _ => None,
        }
    }

    /// 提取 DeliveryMsgIdMapStore trait 对象。
    pub fn delivery_msg_id_map_store(&self) -> Option<Arc<dyn DeliveryMsgIdMapStore>> {
        match &self.storage_instance {
            Some(UpdatesStorageInstance::Memory(_)) => {
                Some(Arc::new(MemoryDeliveryMsgIdMapStore::default())
                    as Arc<dyn DeliveryMsgIdMapStore>)
            }
            #[cfg(feature = "postgres")]
            Some(UpdatesStorageInstance::Diesel(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn DeliveryMsgIdMapStore>)
            }
            #[cfg(feature = "scylla-backend")]
            Some(UpdatesStorageInstance::Scylla(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn DeliveryMsgIdMapStore>)
            }
            _ => None,
        }
    }

    /// 提取 EventDedupStore trait 对象。
    pub fn event_dedup_store(&self) -> Option<Arc<dyn EventDedupStore>> {
        match &self.storage_instance {
            Some(UpdatesStorageInstance::Memory(_)) => {
                Some(Arc::new(MemoryEventDedupStore::default()) as Arc<dyn EventDedupStore>)
            }
            #[cfg(feature = "postgres")]
            Some(UpdatesStorageInstance::Diesel(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn EventDedupStore>)
            }
            #[cfg(feature = "scylla-backend")]
            Some(UpdatesStorageInstance::Scylla(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn EventDedupStore>)
            }
            _ => Some(Arc::new(MemoryEventDedupStore::default()) as Arc<dyn EventDedupStore>),
        }
    }

    /// 提取 ExternalPushFailureStore trait 对象。
    ///
    /// 未实现原生持久失败 store 的后端返回 `None`，避免生产启动路径静默
    /// fallback 到 Memory 后造成跨进程恢复能力的误判。
    pub fn external_push_failure_store(&self) -> Option<Arc<dyn ExternalPushFailureStore>> {
        match &self.storage_instance {
            Some(UpdatesStorageInstance::Memory(_)) => {
                Some(Arc::new(InMemoryExternalPushFailureStore::new(2000))
                    as Arc<dyn ExternalPushFailureStore>)
            }
            #[cfg(feature = "postgres")]
            Some(UpdatesStorageInstance::Diesel(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn ExternalPushFailureStore>)
            }
            #[cfg(feature = "scylla-backend")]
            Some(UpdatesStorageInstance::Scylla(backend)) => {
                Some(Arc::clone(backend) as Arc<dyn ExternalPushFailureStore>)
            }
            _ => None,
        }
    }

    /// 从已实例化的存储后端构建完整的 trait 对象集合。
    ///
    /// 返回缓存的 trait bundle（构造时一次性构建），`None` 表示存储后端未实例化。
    pub fn build_trait_bundle(&self) -> Option<UpdatesTraitBundle> {
        self.trait_bundle.clone()
    }

    /// 返回 trait bundle 构建诊断，列出导致四层 trait bundle 无法构建的缺失项。
    pub fn trait_bundle_diagnostics(&self) -> TraitBundleDiagnostics {
        let mut missing_traits = Vec::new();

        if self.storage_instance.is_none() {
            missing_traits.push("storage_instance");
        }
        if matches!(
            self.selection.counter_runtime,
            UpdatesCounterRuntime::CachedRedis
        ) && self.trait_bundle.is_none()
        {
            missing_traits.push("counter_segment_store");
        }
        if self.pts_counter().is_none() {
            missing_traits.push("pts_counter");
        }
        if self.seq_counter().is_none() {
            missing_traits.push("seq_counter");
        }
        if self.account_seq_counter().is_none() {
            missing_traits.push("account_seq_counter");
        }
        if self.delivery_seq_counter().is_none() {
            missing_traits.push("delivery_seq_counter");
        }
        if self.qts_counter().is_none() {
            missing_traits.push("qts_counter");
        }
        if self.pts_message_store().is_none() {
            missing_traits.push("pts_message_store");
        }
        if self.qts_message_store().is_none() {
            missing_traits.push("qts_message_store");
        }
        if self.channel_message_store().is_none() {
            missing_traits.push("channel_message_store");
        }
        if self.seq_queue_store().is_none() {
            missing_traits.push("seq_queue_store");
        }
        if self.cleanup_task_store().is_none() {
            missing_traits.push("cleanup_task_store");
        }
        if self.device_push_progress().is_none() {
            missing_traits.push("device_push_progress");
        }
        if self.delivery_msg_id_map_store().is_none() {
            missing_traits.push("delivery_msg_id_map_store");
        }
        if self.event_dedup_store().is_none() {
            missing_traits.push("event_dedup_store");
        }

        TraitBundleDiagnostics {
            can_build_bundle: missing_traits.is_empty(),
            missing_traits,
        }
    }

    /// 内部使用: 从 storage_instance 构建全新 trait 对象集合。
    fn build_trait_bundle_from_instance(&self) -> Option<UpdatesTraitBundle> {
        if matches!(
            self.selection.counter_runtime,
            UpdatesCounterRuntime::CachedRedis
        ) {
            return None;
        }

        if matches!(
            self.selection.counter_runtime,
            UpdatesCounterRuntime::CachedInMemory
        ) {
            let cache = Arc::new(InMemoryCounterCache::new());
            let pts_counter = self.pts_counter()?;
            let seq_counter = self.seq_counter()?;
            let account_seq_counter = self.account_seq_counter()?;
            let delivery_seq_counter = self.delivery_seq_counter()?;
            let qts_counter = self.qts_counter()?;
            let segment_store = Arc::new(FollowStorageCounterSegmentStore::new(
                Arc::clone(&pts_counter),
                Arc::clone(&seq_counter),
                Arc::clone(&account_seq_counter),
                Arc::clone(&delivery_seq_counter),
                Arc::clone(&qts_counter),
            ));
            let seq_queue_store =
                Arc::new(MemorySeqQueueStore::new(self.seq_queue_ttl)) as Arc<dyn SeqQueueStore>;
            return Some(UpdatesTraitBundle {
                pts_counter: Arc::new(CachedPtsCounter::new(
                    cache.clone(),
                    pts_counter,
                    segment_store.clone(),
                    "updates:counter_cache",
                )) as Arc<dyn PtsCounter>,
                seq_counter: Arc::new(CachedSeqCounter::new(
                    cache.clone(),
                    seq_counter,
                    segment_store.clone(),
                    "updates:counter_cache",
                )) as Arc<dyn SeqCounter>,
                account_seq_counter: Arc::new(CachedAccountSeqCounter::new(
                    cache.clone(),
                    account_seq_counter,
                    segment_store.clone(),
                    "updates:counter_cache",
                )) as Arc<dyn AccountSeqCounter>,
                delivery_seq_counter: Arc::new(CachedDeliverySeqCounter::new(
                    cache.clone(),
                    delivery_seq_counter,
                    segment_store.clone(),
                    "updates:counter_cache",
                )) as Arc<dyn DeliverySeqCounter>,
                qts_counter: Arc::new(CachedQtsCounter::new(
                    cache,
                    qts_counter,
                    segment_store,
                    "updates:counter_cache",
                )) as Arc<dyn QtsCounter>,
                pts_message_store: self.pts_message_store()?,
                qts_message_store: self.qts_message_store()?,
                channel_message_store: self.channel_message_store()?,
                seq_queue_store,
                cleanup_task_store: self.cleanup_task_store()?,
                device_push_progress: self.device_push_progress()?,
                delivery_msg_id_map_store: self.delivery_msg_id_map_store()?,
                event_dedup_store: self.event_dedup_store()?,
                external_push_failure_store: self.external_push_failure_store(),
            });
        }

        if matches!(
            self.storage_instance,
            Some(UpdatesStorageInstance::Memory(_))
        ) {
            let legacy_seq_counter = Arc::new(MemorySeqCounter::default());
            let account_seq_counter = Arc::new(MemorySeqCounter::default());
            let delivery_seq_counter = Arc::new(MemorySeqCounter::default());
            let seq_queue_store =
                Arc::new(MemorySeqQueueStore::new(self.seq_queue_ttl)) as Arc<dyn SeqQueueStore>;
            return Some(UpdatesTraitBundle {
                pts_counter: self.pts_counter()?,
                seq_counter: legacy_seq_counter as Arc<dyn SeqCounter>,
                account_seq_counter: account_seq_counter as Arc<dyn AccountSeqCounter>,
                delivery_seq_counter: delivery_seq_counter as Arc<dyn DeliverySeqCounter>,
                qts_counter: self.qts_counter()?,
                pts_message_store: self.pts_message_store()?,
                qts_message_store: self.qts_message_store()?,
                channel_message_store: self.channel_message_store()?,
                seq_queue_store,
                cleanup_task_store: self.cleanup_task_store()?,
                device_push_progress: self.device_push_progress()?,
                delivery_msg_id_map_store: self.delivery_msg_id_map_store()?,
                event_dedup_store: self.event_dedup_store()?,
                external_push_failure_store: self.external_push_failure_store(),
            });
        }

        Some(UpdatesTraitBundle {
            pts_counter: self.pts_counter()?,
            seq_counter: self.seq_counter()?,
            account_seq_counter: self.account_seq_counter()?,
            delivery_seq_counter: self.delivery_seq_counter()?,
            qts_counter: self.qts_counter()?,
            pts_message_store: self.pts_message_store()?,
            qts_message_store: self.qts_message_store()?,
            channel_message_store: self.channel_message_store()?,
            seq_queue_store: self.seq_queue_store()?,
            cleanup_task_store: self.cleanup_task_store()?,
            device_push_progress: self.device_push_progress()?,
            delivery_msg_id_map_store: self.delivery_msg_id_map_store()?,
            event_dedup_store: self.event_dedup_store()?,
            external_push_failure_store: self.external_push_failure_store(),
        })
    }
}

/// 根据配置选择当前进程的 updates 后端运行时。
///
/// 三步工厂：
/// 1) 选基础后端（Memory / Diesel / Fjall / ScyllaDb / MongoDb）
/// 2) 选计数器模式（FollowStorage / RedisStandalone / CachedCounter）
/// 3) 可选叠加 Redis SeqQueue（`redis_seq_queue_enabled=true`）
pub fn create_updates_backend(config: UpdatesConfig) -> UpdatesBackendSelection {
    let storage = match config.storage_backend {
        UpdatesStorageBackend::Memory => UpdatesStorageRuntime::Memory(MemoryUpdatesBackend),
        UpdatesStorageBackend::Diesel => UpdatesStorageRuntime::Diesel,
        UpdatesStorageBackend::Fjall => UpdatesStorageRuntime::Fjall,
        UpdatesStorageBackend::ScyllaDb => UpdatesStorageRuntime::ScyllaDb,
        UpdatesStorageBackend::MongoDb => UpdatesStorageRuntime::MongoDb,
    };
    let event_bus = match config.event_bus.backend {
        EventBusBackend::Basu => UpdatesEventBusRuntime::Basu(BasuEventBus),
        EventBusBackend::Kafka => UpdatesEventBusRuntime::Kafka,
        EventBusBackend::Nats => UpdatesEventBusRuntime::Nats,
        EventBusBackend::Iggy => UpdatesEventBusRuntime::Iggy,
        EventBusBackend::RabbitMQ => UpdatesEventBusRuntime::RabbitMQ,
    };
    let counter_runtime =
        resolve_counter_runtime(config.counter_mode, config.counter_cache_backend);
    let seq_queue_runtime = resolve_seq_queue_runtime(config.redis_seq_queue_enabled);

    UpdatesBackendSelection {
        storage,
        event_bus,
        counter_mode: config.counter_mode,
        counter_runtime,
        redis_seq_queue_enabled: config.redis_seq_queue_enabled,
        seq_queue_runtime,
        async_write_enabled: config.async_write_enabled,
    }
}

fn resolve_counter_runtime(
    counter_mode: CounterMode,
    counter_cache_backend: CounterCacheBackend,
) -> UpdatesCounterRuntime {
    match counter_mode {
        CounterMode::FollowStorage => UpdatesCounterRuntime::FollowStorage,
        CounterMode::RedisStandalone => UpdatesCounterRuntime::RedisStandalone,
        CounterMode::CachedCounter => match counter_cache_backend {
            CounterCacheBackend::Redis => UpdatesCounterRuntime::CachedRedis,
            CounterCacheBackend::InMemory => UpdatesCounterRuntime::CachedInMemory,
        },
    }
}

fn resolve_seq_queue_runtime(redis_seq_queue_enabled: bool) -> UpdatesSeqQueueRuntime {
    if redis_seq_queue_enabled {
        UpdatesSeqQueueRuntime::RedisOverlay
    } else {
        UpdatesSeqQueueRuntime::FollowStorage
    }
}

#[cfg(feature = "scylla-backend")]
fn parse_env_bool_with_default(key: &str, default: bool) -> bool {
    std::env::var(key)
        .ok()
        .and_then(|raw| match raw.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "0" | "false" | "no" | "off" => Some(false),
            _ => None,
        })
        .unwrap_or(default)
}

#[cfg(feature = "scylla-backend")]
fn create_scylla_updates_instance() -> Result<UpdatesStorageInstance, String> {
    let contact_points = std::env::var("UPDATES_SCYLLA_CONTACT_POINTS")
        .or_else(|_| std::env::var("SCYLLA_CONTACT_POINTS"))
        .unwrap_or_else(|_| "127.0.0.1:9042".to_string());
    let keyspace = std::env::var("UPDATES_SCYLLA_KEYSPACE")
        .or_else(|_| std::env::var("SCYLLA_KEYSPACE"))
        .unwrap_or_else(|_| DEFAULT_UPDATES_SCYLLA_KEYSPACE.to_string());
    let init_schema = parse_env_bool_with_default("UPDATES_SCYLLA_INIT_SCHEMA", true);

    let backend = ScyllaUpdatesBackend::connect(contact_points, keyspace, init_schema)?;
    Ok(UpdatesStorageInstance::Scylla(Arc::new(backend)))
}

impl UpdatesStorage {
    /// 实例化配置选定的存储，并组合该实例的计数器和仓储。
    pub fn new(config: UpdatesConfig) -> Self {
        let seq_queue_ttl =
            Duration::from_secs((config.seq_cache_ttl_hours.max(1) as u64).saturating_mul(3600));
        let selection = create_updates_backend(config);
        let storage_instance = match selection.storage {
            UpdatesStorageRuntime::Memory(_) => Some(UpdatesStorageInstance::Memory(Arc::new(
                MemoryUpdatesBackend,
            ))),
            #[cfg(feature = "postgres")]
            UpdatesStorageRuntime::Diesel => match std::env::var("DATABASE_URL") {
                Ok(url) => {
                    let pool_config = crate::updates::config::UpdatesPoolConfig::from_env();
                    log::debug!("updates pool config: {:?}", pool_config);
                    match DieselUpdatesBackend::from_url_with_config(
                        &url,
                        seq_queue_ttl,
                        &pool_config,
                    ) {
                        Ok(backend) => {
                            log::info!("updates backend: Diesel unified initialized");
                            Some(UpdatesStorageInstance::Diesel(Arc::new(backend)))
                        }
                        Err(err) => {
                            log::error!(
                                "updates backend: Diesel init failed: {err}, falling back to None"
                            );
                            None
                        }
                    }
                }
                Err(_) => {
                    log::warn!(
                        "updates backend: DATABASE_URL not set, Diesel backend not initialized"
                    );
                    None
                }
            },
            #[cfg(not(feature = "postgres"))]
            UpdatesStorageRuntime::Diesel => None,
            UpdatesStorageRuntime::Fjall => None,
            UpdatesStorageRuntime::ScyllaDb => {
                #[cfg(feature = "scylla-backend")]
                {
                    match create_scylla_updates_instance() {
                        Ok(instance) => Some(instance),
                        Err(err) => {
                            log::error!(
                                "updates backend: Scylla init failed: {err}, falling back to None"
                            );
                            None
                        }
                    }
                }
                #[cfg(not(feature = "scylla-backend"))]
                {
                    None
                }
            }
            UpdatesStorageRuntime::MongoDb => None,
        };

        let mut runtime = UpdatesStorage {
            selection,
            storage_instance,
            seq_queue_ttl,
            trait_bundle: None,
        };
        runtime.trait_bundle = runtime.build_trait_bundle_from_instance();
        let trait_bundle_diagnostics = runtime.trait_bundle_diagnostics();
        log::info!(
            "updates backend runtime: trait_bundle={}, missing_traits={:?}",
            if runtime.trait_bundle.is_some() {
                "built"
            } else {
                "none"
            },
            trait_bundle_diagnostics.missing_traits
        );
        runtime
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::config::{CounterCacheBackend, EventBusConfig};
    use crate::updates::types::UpdatePartitionKey;

    #[test]
    fn create_updates_backend_selects_postgres_and_basu_by_default() {
        let selection = create_updates_backend(UpdatesConfig::default());
        assert_eq!(selection.storage, UpdatesStorageRuntime::Diesel);
        assert_eq!(
            selection.event_bus,
            UpdatesEventBusRuntime::Basu(BasuEventBus)
        );
        assert_eq!(selection.counter_mode, CounterMode::FollowStorage);
        assert_eq!(
            selection.counter_runtime,
            UpdatesCounterRuntime::FollowStorage
        );
        assert!(!selection.redis_seq_queue_enabled);
        assert_eq!(
            selection.seq_queue_runtime,
            UpdatesSeqQueueRuntime::FollowStorage
        );
        assert!(!selection.async_write_enabled);
    }

    #[test]
    fn create_updates_backend_respects_explicit_selection() {
        let selection = create_updates_backend(UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Fjall,
            counter_mode: CounterMode::CachedCounter,
            counter_cache_backend: CounterCacheBackend::Redis,
            event_bus: EventBusConfig {
                backend: EventBusBackend::Kafka,
                ..EventBusConfig::default()
            },
            redis_seq_queue_enabled: true,
            async_write_enabled: true,
            ..UpdatesConfig::default()
        });
        assert_eq!(selection.storage, UpdatesStorageRuntime::Fjall);
        assert_eq!(selection.event_bus, UpdatesEventBusRuntime::Kafka);
        assert_eq!(selection.counter_mode, CounterMode::CachedCounter);
        assert_eq!(
            selection.counter_runtime,
            UpdatesCounterRuntime::CachedRedis
        );
        assert!(selection.redis_seq_queue_enabled);
        assert_eq!(
            selection.seq_queue_runtime,
            UpdatesSeqQueueRuntime::RedisOverlay
        );
        assert!(selection.async_write_enabled);
    }

    #[test]
    fn create_updates_backend_resolves_counter_runtime_for_all_modes() {
        let follow = create_updates_backend(UpdatesConfig {
            counter_mode: CounterMode::FollowStorage,
            counter_cache_backend: CounterCacheBackend::InMemory,
            ..UpdatesConfig::default()
        });
        assert_eq!(follow.counter_runtime, UpdatesCounterRuntime::FollowStorage);

        let standalone = create_updates_backend(UpdatesConfig {
            counter_mode: CounterMode::RedisStandalone,
            counter_cache_backend: CounterCacheBackend::Redis,
            ..UpdatesConfig::default()
        });
        assert_eq!(
            standalone.counter_runtime,
            UpdatesCounterRuntime::RedisStandalone
        );

        let cached_mem = create_updates_backend(UpdatesConfig {
            counter_mode: CounterMode::CachedCounter,
            counter_cache_backend: CounterCacheBackend::InMemory,
            ..UpdatesConfig::default()
        });
        assert_eq!(
            cached_mem.counter_runtime,
            UpdatesCounterRuntime::CachedInMemory
        );
    }

    #[test]
    fn create_updates_backend_resolves_seq_queue_runtime_from_toggle() {
        let follow = create_updates_backend(UpdatesConfig {
            redis_seq_queue_enabled: false,
            ..UpdatesConfig::default()
        });
        assert_eq!(
            follow.seq_queue_runtime,
            UpdatesSeqQueueRuntime::FollowStorage
        );

        let overlay = create_updates_backend(UpdatesConfig {
            redis_seq_queue_enabled: true,
            ..UpdatesConfig::default()
        });
        assert_eq!(
            overlay.seq_queue_runtime,
            UpdatesSeqQueueRuntime::RedisOverlay
        );
    }

    #[test]
    fn redis_seq_queue_overlay_does_not_create_external_push_failure_store() {
        let runtime = UpdatesStorage::new(UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Fjall,
            redis_seq_queue_enabled: true,
            ..UpdatesConfig::default()
        });

        assert_eq!(
            runtime.selection.seq_queue_runtime,
            UpdatesSeqQueueRuntime::RedisOverlay
        );
        assert!(
            runtime.external_push_failure_store().is_none(),
            "Redis seq_queue overlay is not a production ExternalPushFailureStore"
        );
    }

    #[test]
    fn memory_runtime_seq_queue_uses_seq_cache_ttl_hours_config() {
        let runtime = UpdatesStorage::new(UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            seq_cache_ttl_hours: 1,
            ..UpdatesConfig::default()
        });
        assert_eq!(runtime.seq_queue_ttl, std::time::Duration::from_secs(3600));
        let bundle = runtime
            .build_trait_bundle()
            .expect("memory runtime should build trait bundle");
        let partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 7,
        };

        bundle
            .seq_queue_store
            .enqueue(
                partition,
                crate::updates::types::UpdateMessage {
                    app_id: 9,
                    channel_id: None,
                    user_id: 42,
                    device_id: 7,
                    pts: 0,
                    qts: 0,
                    seq: 0,
                    event_id: None,
                    update: im_protocol::protocol::UkUpdate { kind: None },
                    pts_count: 0,
                    qts_count: 0,
                    target_device_id: Some(7),
                    account_seq: None,
                    delivery_seq: Some(1),
                },
            )
            .expect("enqueue should use configured seq queue store");

        assert_eq!(
            bundle.seq_queue_store.count(partition).unwrap(),
            1,
            "configured seq queue store should be usable through the runtime bundle"
        );
    }

    #[test]
    fn counter_mode_cached_without_segment_store_is_rejected() {
        let runtime = UpdatesStorage::new(UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            counter_mode: CounterMode::CachedCounter,
            counter_cache_backend: CounterCacheBackend::Redis,
            ..UpdatesConfig::default()
        });

        assert!(
            runtime.build_trait_bundle().is_none(),
            "CachedRedis must not silently build a follow-storage trait bundle when no segment store/cache is available"
        );
        assert!(
            runtime
                .trait_bundle_diagnostics()
                .missing_traits
                .contains(&"counter_segment_store"),
            "diagnostics should name the missing counter segment store"
        );
    }

    #[test]
    fn counter_runtime_bundle_requires_all_four_layer_counters() {
        let runtime = UpdatesStorage::new(UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            counter_mode: CounterMode::CachedCounter,
            counter_cache_backend: CounterCacheBackend::InMemory,
            ..UpdatesConfig::default()
        });
        let bundle = runtime
            .build_trait_bundle()
            .expect("CachedInMemory should build a full segmented counter bundle");
        let user_partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 7,
        };

        assert_eq!(
            bundle.pts_counter.advance_pts(user_partition, 5).unwrap(),
            5
        );
        assert_eq!(
            bundle
                .account_seq_counter
                .next_account_seq(user_partition)
                .unwrap(),
            1
        );
        assert_eq!(
            bundle
                .delivery_seq_counter
                .next_delivery_seq(device_partition)
                .unwrap(),
            1
        );
        assert_eq!(
            bundle.qts_counter.advance_qts(device_partition, 3).unwrap(),
            3
        );
    }

    #[test]
    fn memory_runtime_counter_accessors_share_cached_trait_bundle_counters() {
        let runtime = UpdatesStorage::new(UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            ..UpdatesConfig::default()
        });
        let bundle = runtime
            .build_trait_bundle()
            .expect("memory runtime should build a cached trait bundle");
        let user_partition = UpdatePartitionKey::User {
            app_id: 19,
            user_id: 42,
        };
        let device_partition = UpdatePartitionKey::Device {
            app_id: 19,
            user_id: 42,
            device_id: 7,
        };

        assert_eq!(
            bundle
                .account_seq_counter
                .next_account_seq(user_partition)
                .unwrap(),
            1
        );
        assert_eq!(
            runtime
                .account_seq_counter()
                .expect("memory runtime should expose account_seq_counter")
                .next_account_seq(user_partition)
                .unwrap(),
            2,
            "public memory account_seq accessor must share the cached runtime counter"
        );
        assert_eq!(
            bundle
                .delivery_seq_counter
                .next_delivery_seq(device_partition)
                .unwrap(),
            1
        );
        assert_eq!(
            runtime
                .delivery_seq_counter()
                .expect("memory runtime should expose delivery_seq_counter")
                .next_delivery_seq(device_partition)
                .unwrap(),
            2,
            "public memory delivery_seq accessor must share the cached runtime counter"
        );
    }
}
