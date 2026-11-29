//! 宿主 Updates 事件总线与存储接入。

use std::sync::Arc;

use crate::updates::config::UpdatesConfig;
use crate::updates::event_bus::InMemoryBasuEventBus;
use crate::updates::traits::event_bus::{UpdatesEventConsumer, UpdatesEventProducer};

use mp_im::updates::backends::storage::UpdatesStorage;

#[cfg(feature = "scylla-backend")]
pub use mp_im::updates::backends::scylla_backend;
pub use mp_im::updates::backends::{counter_cache, memory};
#[cfg(feature = "diesel")]
pub use mp_im::updates::backends::{diesel_pg_backend, diesel_unified_backend};
#[cfg(feature = "redis-cache")]
pub use mp_im::updates::backends::{redis_counter, redis_seq_queue};

pub use mp_im::updates::backends::storage::{
    create_updates_backend, TraitBundleDiagnostics, UpdatesBackendSelection, UpdatesCounterRuntime,
    UpdatesEventBusRuntime, UpdatesSeqQueueRuntime, UpdatesStorageInstance, UpdatesStorageRuntime,
    UpdatesTraitBundle,
};

/// 运行中的 Basu 或共享 MQ 事件总线。
#[derive(Debug, Clone)]
pub enum UpdatesEventBusInstance {
    Basu(Arc<InMemoryBasuEventBus>),
    /// MQ 适配器（feature-gated）——只实现 Producer，Consumer 单独管理。
    #[cfg(feature = "mq-nats")]
    Mq(Arc<crate::updates::event_bus::mq_adapter::MqEventProducerAdapter>),
}

/// Updates 存储与平台事件总线。
#[derive(Debug, Clone)]
pub struct UpdatesBackendRuntime {
    storage: UpdatesStorage,
    pub event_bus_instance: Option<UpdatesEventBusInstance>,
}

impl std::ops::Deref for UpdatesBackendRuntime {
    type Target = UpdatesStorage;

    /// 保持宿主调用方原有的仓储与后端选型访问入口。
    fn deref(&self) -> &Self::Target {
        &self.storage
    }
}

impl std::ops::DerefMut for UpdatesBackendRuntime {
    /// 保留宿主运行时对公开仓储字段的可变访问。
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.storage
    }
}

impl UpdatesBackendRuntime {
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

/// 创建 Updates 存储和当前宿主的事件总线。
pub fn create_updates_backend_runtime(config: UpdatesConfig) -> UpdatesBackendRuntime {
    let storage = UpdatesStorage::new(config);
    let event_bus_instance = match storage.selection.event_bus {
        UpdatesEventBusRuntime::Basu(_) => Some(UpdatesEventBusInstance::Basu(Arc::new(
            InMemoryBasuEventBus::new(),
        ))),
        UpdatesEventBusRuntime::Kafka
        | UpdatesEventBusRuntime::Nats
        | UpdatesEventBusRuntime::Iggy
        | UpdatesEventBusRuntime::RabbitMQ => {
            match create_mq_event_bus_instance(&storage.selection.event_bus) {
                Some(instance) => Some(instance),
                None => Some(fallback_basu_event_bus(
                    storage.selection.event_bus,
                    "mq adapter unavailable",
                )),
            }
        }
    };

    UpdatesBackendRuntime {
        storage,
        event_bus_instance,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::config::{
        CounterCacheBackend, CounterMode, EventBusBackend, EventBusConfig, UpdatesStorageBackend,
    };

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
