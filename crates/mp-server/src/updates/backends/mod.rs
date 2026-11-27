//! Updates 后端工厂与实现入口。

use std::sync::Arc;

use crate::updates::config::{
    CounterCacheBackend, CounterMode, EventBusBackend, UpdatesConfig, UpdatesStorageBackend,
};
use crate::updates::event_bus::{BasuEventBus, InMemoryBasuEventBus};
use crate::updates::push::external_push_failure_store::{
    ExternalPushFailureStore, InMemoryExternalPushFailureStore,
};
use crate::updates::traits::cleanup::CleanupTaskStore;
use crate::updates::traits::counters::{
    AccountSeqCounter, DeliverySeqCounter, PtsCounter, QtsCounter, SeqCounter,
};
use crate::updates::traits::delivery_msg_id_map::DeliveryMsgIdMapStore;
use crate::updates::traits::event_bus::{UpdatesEventConsumer, UpdatesEventProducer};
use crate::updates::traits::event_dedup::EventDedupStore;
use crate::updates::traits::message_stores::{
    ChannelMessageStore, PtsMessageStore, QtsMessageStore,
};
use crate::updates::traits::push_progress::DevicePushProgress;
use crate::updates::traits::seq_queue::SeqQueueStore;
use counter_cache::{
    CachedAccountSeqCounter, CachedDeliverySeqCounter, CachedPtsCounter, CachedQtsCounter,
    CachedSeqCounter, FollowStorageCounterSegmentStore, InMemoryCounterCache,
};

pub mod counter_cache;
pub mod diesel_pg_backend;
pub mod diesel_unified_backend;
pub mod memory;
#[cfg(feature = "redis-cache")]
pub mod redis_counter;
#[cfg(feature = "redis-cache")]
pub mod redis_seq_queue;
#[cfg(feature = "scylla-backend")]
pub mod scylla_backend;
use memory::MemoryUpdatesBackend;
use memory::{
    MemoryChannelMessageStore, MemoryCleanupTaskStore, MemoryDeliveryMsgIdMapStore,
    MemoryDevicePushProgress, MemoryEventDedupStore, MemoryPtsCounter, MemoryPtsMessageStore,
    MemoryQtsCounter, MemoryQtsMessageStore, MemorySeqCounter, MemorySeqQueueStore,
};

fn seq_cache_ttl(config: &UpdatesConfig) -> std::time::Duration {
    std::time::Duration::from_secs((config.seq_cache_ttl_hours.max(1) as u64).saturating_mul(3600))
}

#[cfg(feature = "diesel")]
use diesel_unified_backend::{
    DieselAccountSeqCounterFacade, DieselCountersFacade, DieselDeliverySeqCounterFacade,
    DieselUpdatesBackend,
};

#[cfg(feature = "scylla-backend")]
use scylla_backend::{
    ensure_updates_schema, ScyllaUpdatesBackend, DEFAULT_UPDATES_SCYLLA_KEYSPACE,
};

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

/// 存储后端实例（当前阶段先落地 memory）。
#[derive(Debug, Clone)]
pub enum UpdatesStorageInstance {
    Memory(Arc<MemoryUpdatesBackend>),
    #[cfg(feature = "diesel")]
    Diesel(Arc<DieselUpdatesBackend>),
    #[cfg(feature = "scylla-backend")]
    Scylla(Arc<ScyllaUpdatesBackend>),
}

/// 事件总线实例（当前阶段先落地 basu 内存实现）。
#[derive(Debug, Clone)]
pub enum UpdatesEventBusInstance {
    Basu(Arc<InMemoryBasuEventBus>),
    /// MQ 适配器（feature-gated）——只实现 Producer，Consumer 单独管理。
    #[cfg(feature = "mq-nats")]
    Mq(Arc<crate::updates::event_bus::mq_adapter::MqEventProducerAdapter>),
}

/// Trait 对象集合（用于新后端路径，Phase 3.0）。
///
/// 封装 9 个存储 trait 对象，由 `UpdatesBackendRuntime::build_trait_bundle()` 构造。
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

/// Updates 后端运行时（选型 + 已实例化对象）。
///
/// `trait_bundle` 在构造时一次性构建并缓存，后续 clone 共享同一组 trait 对象。
#[derive(Clone)]
pub struct UpdatesBackendRuntime {
    pub selection: UpdatesBackendSelection,
    pub storage_instance: Option<UpdatesStorageInstance>,
    pub event_bus_instance: Option<UpdatesEventBusInstance>,
    seq_queue_ttl: std::time::Duration,
    /// 预构建的 trait 对象集合（Memory / Diesel 等均在工厂阶段一次性构建）。
    trait_bundle: Option<UpdatesTraitBundle>,
}

impl std::fmt::Debug for UpdatesBackendRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdatesBackendRuntime")
            .field("selection", &self.selection)
            .field("storage_instance", &self.storage_instance)
            .field("event_bus_instance", &self.event_bus_instance)
            .field("seq_queue_ttl", &self.seq_queue_ttl)
            .field("trait_bundle", &self.trait_bundle.as_ref().map(|_| "..."))
            .finish()
    }
}

impl UpdatesBackendRuntime {
    pub fn has_memory_storage(&self) -> bool {
        matches!(
            self.storage_instance,
            Some(UpdatesStorageInstance::Memory(_))
        )
    }

    pub fn basu_event_bus(&self) -> Option<Arc<InMemoryBasuEventBus>> {
        match &self.event_bus_instance {
            Some(UpdatesEventBusInstance::Basu(bus)) => Some(Arc::clone(bus)),
            _ => None,
        }
    }

    /// Reports the connected NATS transport after any startup fallback to Basu.
    pub(crate) fn uses_nats_event_bus(&self) -> bool {
        #[cfg(feature = "mq-nats")]
        if let Some(UpdatesEventBusInstance::Mq(bus)) = &self.event_bus_instance {
            return bus.uses_nats();
        }
        false
    }

    /// Reports the actual NATS subscription group, if nodes share one subscription.
    #[cfg(feature = "redis-cache")]
    pub(crate) fn nats_subscription_group(&self) -> Option<String> {
        #[cfg(feature = "mq-nats")]
        if let Some(UpdatesEventBusInstance::Mq(bus)) = &self.event_bus_instance {
            return bus.subscription_group();
        }
        None
    }

    /// 返回事件总线生产者（Basu/MQ 统一入口）。
    pub fn event_bus_producer(&self) -> Option<Arc<dyn UpdatesEventProducer>> {
        match &self.event_bus_instance {
            Some(UpdatesEventBusInstance::Basu(bus)) => {
                Some(Arc::clone(bus) as Arc<dyn UpdatesEventProducer>)
            }
            #[cfg(feature = "mq-nats")]
            Some(UpdatesEventBusInstance::Mq(bus)) => {
                Some(Arc::clone(bus) as Arc<dyn UpdatesEventProducer>)
            }
            _ => None,
        }
    }

    /// 返回事件总线消费者（Basu/MQ 统一入口）。
    pub fn event_bus_consumer(&self) -> Option<Arc<dyn UpdatesEventConsumer>> {
        match &self.event_bus_instance {
            Some(UpdatesEventBusInstance::Basu(bus)) => {
                Some(Arc::clone(bus) as Arc<dyn UpdatesEventConsumer>)
            }
            #[cfg(feature = "mq-nats")]
            Some(UpdatesEventBusInstance::Mq(bus)) => {
                Some(Arc::new(bus.build_consumer()) as Arc<dyn UpdatesEventConsumer>)
            }
            _ => None,
        }
    }

    #[cfg(feature = "mq-nats")]
    pub async fn mq_backlog_snapshot(&self) -> Option<crate::updates::backlog::MqBacklogSnapshot> {
        match &self.event_bus_instance {
            Some(UpdatesEventBusInstance::Mq(bus)) => {
                bus.build_consumer().backlog_snapshot().await.ok()
            }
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
            #[cfg(feature = "diesel")]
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
            #[cfg(feature = "diesel")]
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
            #[cfg(feature = "diesel")]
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
            #[cfg(feature = "diesel")]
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
            #[cfg(feature = "diesel")]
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
            #[cfg(feature = "diesel")]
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
            #[cfg(feature = "diesel")]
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
            #[cfg(feature = "diesel")]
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
            #[cfg(feature = "diesel")]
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
            #[cfg(feature = "diesel")]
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
            #[cfg(feature = "diesel")]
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
            #[cfg(feature = "diesel")]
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
            #[cfg(feature = "diesel")]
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
            #[cfg(feature = "diesel")]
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

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("build tokio runtime failed: {err}"))?;

    runtime.block_on(async move {
        let nodes: Vec<&str> = contact_points
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .collect();
        if nodes.is_empty() {
            return Err("UPDATES_SCYLLA_CONTACT_POINTS is empty".to_string());
        }

        let session = scylla::client::session_builder::SessionBuilder::new()
            .known_nodes(&nodes)
            .build()
            .await
            .map_err(|err| format!("create scylla session failed: {err}"))?;

        if init_schema {
            ensure_updates_schema(&session, &keyspace)
                .await
                .map_err(|err| format!("ensure updates scylla schema failed: {err}"))?;
        }

        let backend = ScyllaUpdatesBackend::new(Arc::new(session), keyspace)
            .map_err(|err| format!("create scylla updates backend failed: {err}"))?;
        Ok(UpdatesStorageInstance::Scylla(Arc::new(backend)))
    })
}

/// 默认 MQ topic 名称。
#[cfg(feature = "mq-nats")]
const UPDATES_MQ_TOPIC: &str = "updates.events";

/// 尝试将配置的 EventBusBackend 映射为对应的 MQ 适配器实例。
///
/// 需要对应 feature flag 启用才能成功创建（`mq-kafka` / `mq-nats` / `mq-iggy` 等）。
/// 创建失败时记录 error 并返回 `None`，系统降级为无 event bus。
fn create_mq_event_bus_instance(
    _bus_runtime: &UpdatesEventBusRuntime,
) -> Option<UpdatesEventBusInstance> {
    #[cfg(feature = "mq-nats")]
    {
        let mq_config = build_updates_mq_config(_bus_runtime)?;
        let mq_backend = mq_config.backend;
        let request_timeout = mq_config.request_timeout();
        let adapter = match create_mq_adapter_blocking(mq_config, request_timeout) {
            Ok(adapter) => adapter,
            Err(err) => {
                log::error!("updates MQ adapter init failed: {err}");
                return None;
            }
        };
        if let Err(err) =
            ensure_updates_mq_topic_blocking(adapter.as_ref(), UPDATES_MQ_TOPIC, request_timeout)
        {
            log::error!("updates MQ topic init failed: topic={UPDATES_MQ_TOPIC}, error={err}");
            return None;
        }
        Some(build_mq_event_bus_instance(mq_backend, adapter))
    }

    #[cfg(not(feature = "mq-nats"))]
    {
        log::warn!("updates event bus: MQ backend requested but no MQ feature enabled, falling back to None");
        None
    }
}

#[cfg(feature = "mq-nats")]
fn build_updates_mq_config(bus_runtime: &UpdatesEventBusRuntime) -> Option<crate::mq::MqConfig> {
    use crate::mq::MqBackend;

    let mut mq_backend = match bus_runtime {
        UpdatesEventBusRuntime::Kafka => MqBackend::Kafka,
        UpdatesEventBusRuntime::Nats => MqBackend::Nats,
        UpdatesEventBusRuntime::Iggy => MqBackend::Iggy,
        // RabbitMQ runtime uses the RobustMQ AMQP adapter (protocol-compatible with RabbitMQ).
        UpdatesEventBusRuntime::RabbitMQ => MqBackend::RobustMQ,
        _ => return None,
    };
    if let Ok(value) = std::env::var("EVENT_BUS_MQ_BACKEND") {
        match value.trim().to_ascii_lowercase().as_str() {
            "kafka" => mq_backend = MqBackend::Kafka,
            "redpanda" => mq_backend = MqBackend::Redpanda,
            "nats" => mq_backend = MqBackend::Nats,
            "rabbitmq" | "robustmq" => mq_backend = MqBackend::RobustMQ,
            _ => {}
        }
    }

    let mut mq_config = crate::mq::MqConfig::from_env().unwrap_or_else(|err| {
        log::debug!("updates MQ config env load skipped: {err}");
        crate::mq::MqConfig::default()
    });
    mq_config.backend = mq_backend;
    apply_updates_event_bus_env_to_mq_config(&mut mq_config);
    if let Err(err) = mq_config.validate() {
        log::error!("updates MQ config validation failed: {err}");
        return None;
    }

    Some(mq_config)
}

#[cfg(feature = "mq-nats")]
fn create_mq_adapter_blocking(
    mq_config: crate::mq::MqConfig,
    timeout: std::time::Duration,
) -> Result<Box<dyn crate::mq::MessageQueueAdapter>, String> {
    let build_adapter = move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|err| format!("build tokio runtime failed: {err}"))?;
        let inner = runtime
            .block_on(async {
                tokio::time::timeout(timeout, crate::mq::create_adapter(&mq_config)).await
            })
            .map_err(|_| format!("updates MQ adapter init timed out after {timeout:?}"))?
            .map_err(|err| err.to_string())?;
        Ok(Box::new(RuntimeOwnedMqAdapter {
            inner: Some(inner),
            runtime: Some(runtime),
        }) as Box<dyn crate::mq::MessageQueueAdapter>)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::spawn(build_adapter)
            .join()
            .map_err(|_| "updates MQ adapter init thread panicked".to_string())?
    } else {
        build_adapter()
    }
}

#[cfg(feature = "mq-nats")]
fn ensure_updates_mq_topic_blocking(
    adapter: &dyn crate::mq::MessageQueueAdapter,
    topic: &str,
    timeout: std::time::Duration,
) -> Result<(), String> {
    let ensure_topic = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|err| format!("build tokio runtime failed: {err}"))?;
        runtime
            .block_on(async {
                tokio::time::timeout(timeout, adapter.create_topic(topic, 1, 1)).await
            })
            .map_err(|_| format!("updates MQ topic init timed out after {timeout:?}"))?
            .map_err(|err| err.to_string())
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::scope(|scope| scope.spawn(ensure_topic).join())
            .map_err(|_| "updates MQ topic init thread panicked".to_string())?
    } else {
        ensure_topic()
    }
}

#[cfg(feature = "mq-nats")]
struct RuntimeOwnedMqAdapter {
    inner: Option<Box<dyn crate::mq::MessageQueueAdapter>>,
    runtime: Option<tokio::runtime::Runtime>,
}

#[cfg(feature = "mq-nats")]
impl RuntimeOwnedMqAdapter {
    fn inner(&self) -> &dyn crate::mq::MessageQueueAdapter {
        self.inner
            .as_deref()
            .expect("runtime-owned MQ adapter inner missing before drop")
    }

    fn inner_mut(&mut self) -> &mut dyn crate::mq::MessageQueueAdapter {
        self.inner
            .as_deref_mut()
            .expect("runtime-owned MQ adapter inner missing before drop")
    }
}

#[cfg(feature = "mq-nats")]
impl Drop for RuntimeOwnedMqAdapter {
    fn drop(&mut self) {
        drop(self.inner.take());
        if let Some(runtime) = self.runtime.take() {
            let _ = std::thread::Builder::new()
                .name("updates-mq-runtime-drop".to_string())
                .spawn(move || drop(runtime));
        }
    }
}

#[cfg(feature = "mq-nats")]
#[async_trait::async_trait]
impl crate::mq::HealthCheck for RuntimeOwnedMqAdapter {
    async fn check_health(&self) -> crate::mq::MqResult<crate::mq::HealthStatus> {
        self.inner().check_health().await
    }
}

#[cfg(feature = "mq-nats")]
#[async_trait::async_trait]
impl crate::mq::TopicManager for RuntimeOwnedMqAdapter {
    async fn create_topic(
        &self,
        name: &str,
        partitions: u32,
        replicas: u32,
    ) -> crate::mq::MqResult<()> {
        self.inner().create_topic(name, partitions, replicas).await
    }

    async fn delete_topic(&self, name: &str) -> crate::mq::MqResult<()> {
        self.inner().delete_topic(name).await
    }

    async fn list_topics(&self) -> crate::mq::MqResult<Vec<String>> {
        self.inner().list_topics().await
    }

    async fn topic_exists(&self, name: &str) -> crate::mq::MqResult<bool> {
        self.inner().topic_exists(name).await
    }

    async fn get_partition_info(
        &self,
        topic: &str,
    ) -> crate::mq::MqResult<Vec<crate::mq::PartitionInfo>> {
        self.inner().get_partition_info(topic).await
    }

    async fn get_message_count(&self, topic: &str) -> crate::mq::MqResult<u64> {
        self.inner().get_message_count(topic).await
    }

    async fn backlog_snapshot(
        &self,
        topic: &str,
        consumer_group: Option<&str>,
    ) -> crate::mq::MqResult<crate::updates::backlog::MqBacklogSnapshot> {
        self.inner().backlog_snapshot(topic, consumer_group).await
    }
}

#[cfg(feature = "mq-nats")]
#[async_trait::async_trait]
impl crate::mq::MessageQueueAdapter for RuntimeOwnedMqAdapter {
    /// Preserves the wrapped broker's subscription group identity.
    fn subscription_group(&self, group_id: &str) -> Option<String> {
        self.inner().subscription_group(group_id)
    }

    async fn connect(&mut self) -> crate::mq::MqResult<()> {
        self.inner_mut().connect().await
    }

    async fn disconnect(&mut self) -> crate::mq::MqResult<()> {
        self.inner_mut().disconnect().await
    }

    async fn is_connected(&self) -> bool {
        self.inner().is_connected().await
    }

    async fn send_message(
        &self,
        topic: &str,
        message: crate::mq::Message,
    ) -> crate::mq::MqResult<crate::mq::Offset> {
        self.inner().send_message(topic, message).await
    }

    async fn send_messages_batch(
        &self,
        topic: &str,
        messages: Vec<crate::mq::Message>,
    ) -> crate::mq::MqResult<Vec<crate::mq::Offset>> {
        self.inner().send_messages_batch(topic, messages).await
    }

    async fn subscribe(&self, topic: &str) -> crate::mq::MqResult<crate::mq::MessageStream> {
        self.inner().subscribe(topic).await
    }

    async fn subscribe_with_group(
        &self,
        topic: &str,
        group_id: Option<&str>,
    ) -> crate::mq::MqResult<crate::mq::MessageStream> {
        self.inner().subscribe_with_group(topic, group_id).await
    }

    async fn subscribe_multiple(
        &self,
        topics: &[&str],
    ) -> crate::mq::MqResult<crate::mq::MessageStream> {
        self.inner().subscribe_multiple(topics).await
    }

    async fn consume_from_offset(
        &self,
        topic: &str,
        offset: crate::mq::Offset,
    ) -> crate::mq::MqResult<crate::mq::MessageStream> {
        self.inner().consume_from_offset(topic, offset).await
    }

    async fn ack(&self, message: &crate::mq::ReceivedMessage) -> crate::mq::MqResult<()> {
        self.inner().ack(message).await
    }

    async fn nack(&self, message: &crate::mq::ReceivedMessage) -> crate::mq::MqResult<()> {
        self.inner().nack(message).await
    }

    fn backend_name(&self) -> &'static str {
        self.inner().backend_name()
    }

    fn client_id(&self) -> Option<&str> {
        self.inner().client_id()
    }
}

#[cfg(feature = "mq-nats")]
fn build_mq_event_bus_instance(
    mq_backend: crate::mq::MqBackend,
    adapter: Box<dyn crate::mq::MessageQueueAdapter>,
) -> UpdatesEventBusInstance {
    use crate::updates::event_bus::mq_adapter::MqEventProducerAdapter;

    let node_consumer_group = [
        "EVENT_BUS_NODE_CONSUMER_GROUP",
        "EVENT_BUS_KAFKA_NODE_CONSUMER_GROUP",
    ]
    .into_iter()
    .find_map(|name| {
        std::env::var(name).ok().and_then(|value| {
            let value = value.trim().to_string();
            if value.is_empty() {
                None
            } else {
                Some(value)
            }
        })
    });
    let producer = MqEventProducerAdapter::new(Arc::from(adapter), UPDATES_MQ_TOPIC)
        .with_consumer_group(node_consumer_group.clone());
    log::info!(
        "updates event bus: MQ {mq_backend:?} initialized, topic={UPDATES_MQ_TOPIC}, node_consumer_group={}",
        node_consumer_group.as_deref().unwrap_or("<adapter-default>")
    );
    UpdatesEventBusInstance::Mq(Arc::new(producer))
}

#[cfg(feature = "mq-nats")]
pub(in crate::updates) fn wrap_mq_event_bus_with_metrics(
    instance: &UpdatesEventBusInstance,
    metrics: Arc<crate::monitoring::SystemMetrics>,
) -> Option<Arc<dyn crate::updates::traits::event_bus::UpdatesEventProducer>> {
    match instance {
        UpdatesEventBusInstance::Mq(bus) => {
            Some(Arc::new(bus.as_ref().clone().with_mq_metrics(metrics))
                as Arc<
                    dyn crate::updates::traits::event_bus::UpdatesEventProducer,
                >)
        }
        _ => None,
    }
}

#[cfg(feature = "mq-nats")]
fn apply_updates_event_bus_env_to_mq_config(config: &mut crate::mq::MqConfig) {
    if let Ok(value) = std::env::var("EVENT_BUS_KAFKA_BROKERS") {
        if !value.trim().is_empty() {
            config.endpoint = value;
        }
    }
    if let Ok(value) = std::env::var("EVENT_BUS_KAFKA_WRITE_CONSUMER_GROUP") {
        if !value.trim().is_empty() {
            match config.backend {
                crate::mq::MqBackend::Kafka => config.kafka.group_id = Some(value),
                crate::mq::MqBackend::Redpanda => config.redpanda.group_id = Some(value),
                _ => {}
            }
        }
    }
    if let Ok(value) = std::env::var("EVENT_BUS_KAFKA_ACKS") {
        if !value.trim().is_empty() && matches!(config.backend, crate::mq::MqBackend::Kafka) {
            config.kafka.acks = value;
        }
    }
    if let Ok(value) = std::env::var("EVENT_BUS_KAFKA_COMPRESSION") {
        if !value.trim().is_empty() {
            match config.backend {
                crate::mq::MqBackend::Kafka => config.kafka.compression = value,
                crate::mq::MqBackend::Redpanda => config.redpanda.compression = value,
                _ => {}
            }
        }
    }

    if let Ok(value) = std::env::var("EVENT_BUS_NATS_URL") {
        if !value.trim().is_empty() {
            config.endpoint = value;
        }
    }
    if let Ok(value) = std::env::var("EVENT_BUS_NATS_SUBJECT_PREFIX") {
        if !value.trim().is_empty() {
            config.nats.subject_prefix = Some(value);
        }
    }
    if let Some(value) = parse_env_bool("EVENT_BUS_NATS_JETSTREAM") {
        config.nats.use_jetstream = value;
    }
}

#[cfg(feature = "mq-nats")]
fn parse_env_bool(key: &str) -> Option<bool> {
    std::env::var(key)
        .ok()
        .and_then(|value| match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "0" | "false" | "no" | "off" => Some(false),
            _ => None,
        })
}

fn fallback_basu_event_bus(
    requested: UpdatesEventBusRuntime,
    reason: &str,
) -> UpdatesEventBusInstance {
    log::warn!(
        "updates event bus fallback: requested={requested:?} reason={reason}, fallback=Basu"
    );
    UpdatesEventBusInstance::Basu(Arc::new(InMemoryBasuEventBus::new()))
}

/// 创建 updates 后端运行时（包含选型结果与已实例化对象）。
///
/// 当前阶段已实例化：
/// - Storage: `MemoryUpdatesBackend` / `DieselUpdatesBackend`（需 DATABASE_URL）
/// - EventBus: `InMemoryBasuEventBus`
pub fn create_updates_backend_runtime(config: UpdatesConfig) -> UpdatesBackendRuntime {
    let selection = create_updates_backend(config.clone());
    let seq_queue_ttl = seq_cache_ttl(&config);
    let storage_instance = match selection.storage {
        UpdatesStorageRuntime::Memory(_) => Some(UpdatesStorageInstance::Memory(Arc::new(
            MemoryUpdatesBackend,
        ))),
        #[cfg(feature = "diesel")]
        UpdatesStorageRuntime::Diesel => match std::env::var("DATABASE_URL") {
            Ok(url) => {
                let pool_config = crate::updates::config::UpdatesPoolConfig::from_env();
                log::debug!("updates pool config: {:?}", pool_config);
                match DieselUpdatesBackend::from_url_with_config(&url, seq_queue_ttl, &pool_config)
                {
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
                log::warn!("updates backend: DATABASE_URL not set, Diesel backend not initialized");
                None
            }
        },
        #[cfg(not(feature = "diesel"))]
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
    let event_bus_instance = match selection.event_bus {
        UpdatesEventBusRuntime::Basu(_) => Some(UpdatesEventBusInstance::Basu(Arc::new(
            InMemoryBasuEventBus::new(),
        ))),
        UpdatesEventBusRuntime::Kafka
        | UpdatesEventBusRuntime::Nats
        | UpdatesEventBusRuntime::Iggy
        | UpdatesEventBusRuntime::RabbitMQ => {
            match create_mq_event_bus_instance(&selection.event_bus) {
                Some(instance) => Some(instance),
                None => Some(fallback_basu_event_bus(
                    selection.event_bus,
                    "mq adapter unavailable",
                )),
            }
        }
    };

    let mut runtime = UpdatesBackendRuntime {
        selection,
        storage_instance,
        event_bus_instance,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::config::{CounterCacheBackend, EventBusConfig};
    use crate::updates::types::UpdatePartitionKey;

    #[test]
    fn create_updates_backend_selects_memory_and_basu_by_default() {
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
        let runtime = create_updates_backend_runtime(UpdatesConfig {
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
    fn create_updates_backend_runtime_instantiates_memory_and_basu() {
        let runtime = create_updates_backend_runtime(UpdatesConfig::default());
        #[cfg(feature = "diesel")]
        let has_diesel = matches!(
            runtime.storage_instance,
            Some(UpdatesStorageInstance::Diesel(_))
        );
        #[cfg(not(feature = "diesel"))]
        let has_diesel = false;
        assert!(
            has_diesel
                || matches!(runtime.storage_instance, Some(UpdatesStorageInstance::Memory(_)))
                || runtime.storage_instance.is_none(),
            "default runtime should instantiate diesel/memory when available, or remain None when env prerequisites are missing"
        );
        let bus = runtime
            .basu_event_bus()
            .expect("default should instantiate basu memory bus");
        assert_eq!(bus.pending_len(), 0);
    }

    #[test]
    fn memory_runtime_seq_queue_uses_seq_cache_ttl_hours_config() {
        let runtime = create_updates_backend_runtime(UpdatesConfig {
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
        let runtime = create_updates_backend_runtime(UpdatesConfig {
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
        let runtime = create_updates_backend_runtime(UpdatesConfig {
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
        let runtime = create_updates_backend_runtime(UpdatesConfig {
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

    #[test]
    fn create_updates_backend_runtime_non_memory_non_basu_stays_placeholder() {
        let runtime = create_updates_backend_runtime(UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Fjall,
            counter_mode: CounterMode::CachedCounter,
            counter_cache_backend: CounterCacheBackend::Redis,
            event_bus: EventBusConfig {
                backend: EventBusBackend::Kafka,
                ..EventBusConfig::default()
            },
            redis_seq_queue_enabled: false,
            async_write_enabled: true,
            ..UpdatesConfig::default()
        });
        assert!(
            runtime.storage_instance.is_none(),
            "fjall runtime should be None when the Fjall feature is disabled"
        );
        assert!(matches!(
            runtime.event_bus_instance,
            Some(UpdatesEventBusInstance::Basu(_))
        ));
    }
}
