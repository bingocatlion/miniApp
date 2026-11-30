//! Layered Updates runtime settings and change subscriptions.

use async_trait::async_trait;
use dashmap::DashMap;
#[cfg(feature = "redis-cache")]
use mp_infra::redis_state::{RedisStateClient, RedisStateError};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tokio::sync::broadcast;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum UpdatesConfigKey {
    AsyncWriteEnabled,
    SupergroupRealtimeThreshold,
    /// 心跳间隔（秒）。
    HeartbeatIntervalSeconds,
    /// 心跳超时倍数（suspect = interval * multiplier, dead = interval * multiplier * 2）。
    HeartbeatTimeoutMultiplier,
    /// 清理扫描间隔（分钟）。
    CleanupScanIntervalMinutes,
    /// 清理批量大小。
    CleanupBatchSize,
    /// 推送最大重试次数。
    MaxPushRetries,
    /// 事件消费者批量大小。
    ConsumerBatchSize,
    /// 事件消费者轮询间隔（毫秒）。
    ConsumerPollIntervalMs,
    /// 故障切换超时（秒）。
    FailoverTimeoutSeconds,
    /// 超级群成员数缓存 TTL（秒）。
    SupergroupCacheTtlSeconds,
    Custom(String),
}

impl UpdatesConfigKey {
    pub fn as_storage_key(&self) -> &str {
        match self {
            Self::AsyncWriteEnabled => "updates.async_write_enabled",
            Self::SupergroupRealtimeThreshold => "updates.supergroup_realtime_threshold",
            Self::HeartbeatIntervalSeconds => "updates.heartbeat_interval_seconds",
            Self::HeartbeatTimeoutMultiplier => "updates.heartbeat_timeout_multiplier",
            Self::CleanupScanIntervalMinutes => "updates.cleanup_scan_interval_minutes",
            Self::CleanupBatchSize => "updates.cleanup_batch_size",
            Self::MaxPushRetries => "updates.max_push_retries",
            Self::ConsumerBatchSize => "updates.consumer_batch_size",
            Self::ConsumerPollIntervalMs => "updates.consumer_poll_interval_ms",
            Self::FailoverTimeoutSeconds => "updates.failover_timeout_seconds",
            Self::SupergroupCacheTtlSeconds => "updates.supergroup_cache_ttl_seconds",
            Self::Custom(raw) => raw.as_str(),
        }
    }

    pub fn from_storage_key(raw: &str) -> Self {
        match raw {
            "updates.async_write_enabled" => Self::AsyncWriteEnabled,
            "updates.supergroup_realtime_threshold" => Self::SupergroupRealtimeThreshold,
            "updates.heartbeat_interval_seconds" => Self::HeartbeatIntervalSeconds,
            "updates.heartbeat_timeout_multiplier" => Self::HeartbeatTimeoutMultiplier,
            "updates.cleanup_scan_interval_minutes" => Self::CleanupScanIntervalMinutes,
            "updates.cleanup_batch_size" => Self::CleanupBatchSize,
            "updates.max_push_retries" => Self::MaxPushRetries,
            "updates.consumer_batch_size" => Self::ConsumerBatchSize,
            "updates.consumer_poll_interval_ms" => Self::ConsumerPollIntervalMs,
            "updates.failover_timeout_seconds" => Self::FailoverTimeoutSeconds,
            "updates.supergroup_cache_ttl_seconds" => Self::SupergroupCacheTtlSeconds,
            other => Self::Custom(other.to_string()),
        }
    }

    /// 返回所有预定义（非 Custom）的配置键。
    pub fn all_predefined() -> &'static [UpdatesConfigKey] {
        &[
            Self::AsyncWriteEnabled,
            Self::SupergroupRealtimeThreshold,
            Self::HeartbeatIntervalSeconds,
            Self::HeartbeatTimeoutMultiplier,
            Self::CleanupScanIntervalMinutes,
            Self::CleanupBatchSize,
            Self::MaxPushRetries,
            Self::ConsumerBatchSize,
            Self::ConsumerPollIntervalMs,
            Self::FailoverTimeoutSeconds,
            Self::SupergroupCacheTtlSeconds,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdatesConfigValue {
    Bool(bool),
    Int(i64),
    Text(String),
}

impl UpdatesConfigValue {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatesConfigChange {
    pub key: UpdatesConfigKey,
    pub old_value: Option<UpdatesConfigValue>,
    pub new_value: UpdatesConfigValue,
    pub version: u64,
    pub updated_at_unix_seconds: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdatesConfigScope {
    Global,
    LocalOverride,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayeredUpdatesConfigValue {
    pub value: UpdatesConfigValue,
    pub scope: UpdatesConfigScope,
}

#[derive(Debug, Error)]
pub enum UpdatesConfigCenterError {
    #[error("config center backend unavailable: {0}")]
    BackendUnavailable(String),
    #[error("config value serialization failed: {0}")]
    Serialization(String),
    #[error("config value validation failed: {0}")]
    Validation(String),
}

#[async_trait]
pub trait UpdatesConfigCenter: Send + Sync {
    async fn get(
        &self,
        key: &UpdatesConfigKey,
    ) -> Result<Option<UpdatesConfigValue>, UpdatesConfigCenterError>;

    async fn set(
        &self,
        key: UpdatesConfigKey,
        value: UpdatesConfigValue,
    ) -> Result<UpdatesConfigChange, UpdatesConfigCenterError>;

    fn watch(&self) -> broadcast::Receiver<UpdatesConfigChange>;
}

pub struct InMemoryUpdatesConfigCenter {
    values: DashMap<UpdatesConfigKey, UpdatesConfigValue>,
    version: AtomicU64,
    watch_sender: broadcast::Sender<UpdatesConfigChange>,
}

pub struct LayeredUpdatesConfigCenter {
    global_center: Arc<dyn UpdatesConfigCenter>,
    local_overrides: DashMap<UpdatesConfigKey, UpdatesConfigValue>,
    local_version: AtomicU64,
    watch_sender: broadcast::Sender<UpdatesConfigChange>,
}

pub struct UpdatesRuntimeConfig {
    async_write_enabled: AtomicBool,
    supergroup_realtime_threshold: AtomicI64,
    heartbeat_interval_seconds: AtomicI64,
    heartbeat_timeout_multiplier: AtomicI64,
    cleanup_scan_interval_minutes: AtomicI64,
    cleanup_batch_size: AtomicI64,
    max_push_retries: AtomicI64,
    consumer_batch_size: AtomicI64,
    consumer_poll_interval_ms: AtomicI64,
    failover_timeout_seconds: AtomicI64,
    supergroup_cache_ttl_seconds: AtomicI64,
}

#[cfg(feature = "redis-cache")]
const REDIS_CONFIG_KEY_PREFIX_DEFAULT: &str = "updates.config_center";

#[cfg(feature = "redis-cache")]
#[derive(Debug, Clone, Serialize, Deserialize)]
struct RedisConfigChangeEnvelope {
    origin_instance_id: String,
    key: String,
    old_value: Option<UpdatesConfigValue>,
    new_value: UpdatesConfigValue,
    version: u64,
    updated_at_unix_seconds: i64,
}

#[cfg(feature = "redis-cache")]
impl RedisConfigChangeEnvelope {
    fn from_change(origin_instance_id: String, change: UpdatesConfigChange) -> Self {
        Self {
            origin_instance_id,
            key: change.key.as_storage_key().to_string(),
            old_value: change.old_value,
            new_value: change.new_value,
            version: change.version,
            updated_at_unix_seconds: change.updated_at_unix_seconds,
        }
    }

    fn into_change(self) -> UpdatesConfigChange {
        UpdatesConfigChange {
            key: UpdatesConfigKey::from_storage_key(&self.key),
            old_value: self.old_value,
            new_value: self.new_value,
            version: self.version,
            updated_at_unix_seconds: self.updated_at_unix_seconds,
        }
    }
}

#[cfg(feature = "redis-cache")]
pub struct RedisUpdatesConfigCenter {
    client: RedisStateClient,
    value_key_prefix: String,
    version_key: String,
    pubsub_channel: String,
    instance_id: String,
    version: Arc<AtomicU64>,
    watch_sender: broadcast::Sender<UpdatesConfigChange>,
}

impl Default for InMemoryUpdatesConfigCenter {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryUpdatesConfigCenter {
    pub fn new() -> Self {
        let (watch_sender, _) = broadcast::channel(1024);
        Self {
            values: DashMap::new(),
            version: AtomicU64::new(0),
            watch_sender,
        }
    }
}

impl LayeredUpdatesConfigCenter {
    /// 使用全局配置中心创建分层配置管理器。
    ///
    /// 读取优先级：本地覆盖 > 全局配置。
    pub fn new(global_center: Arc<dyn UpdatesConfigCenter>) -> Self {
        let (watch_sender, _) = broadcast::channel(1024);
        Self {
            global_center,
            local_overrides: DashMap::new(),
            local_version: AtomicU64::new(0),
            watch_sender,
        }
    }

    /// 读取分层值，返回值与命中的配置层级。
    pub async fn get_layered(
        &self,
        key: &UpdatesConfigKey,
    ) -> Result<Option<LayeredUpdatesConfigValue>, UpdatesConfigCenterError> {
        if let Some(local) = self.local_overrides.get(key) {
            return Ok(Some(LayeredUpdatesConfigValue {
                value: local.value().clone(),
                scope: UpdatesConfigScope::LocalOverride,
            }));
        }
        let global = self.global_center.get(key).await?;
        Ok(global.map(|value| LayeredUpdatesConfigValue {
            value,
            scope: UpdatesConfigScope::Global,
        }))
    }

    /// 设置本地覆盖值。
    pub async fn set_local_override(
        &self,
        key: UpdatesConfigKey,
        value: UpdatesConfigValue,
    ) -> Result<UpdatesConfigChange, UpdatesConfigCenterError> {
        let old_value = self.local_overrides.insert(key.clone(), value.clone());
        let version = self.local_version.fetch_add(1, Ordering::SeqCst) + 1;
        let change = UpdatesConfigChange {
            key,
            old_value,
            new_value: value,
            version,
            updated_at_unix_seconds: current_unix_timestamp_seconds(),
        };
        let _ = self.watch_sender.send(change.clone());
        Ok(change)
    }

    /// 清除本地覆盖值，恢复读取全局配置。
    pub async fn clear_local_override(&self, key: &UpdatesConfigKey) -> Option<UpdatesConfigValue> {
        self.local_overrides.remove(key).map(|(_, value)| value)
    }
}

impl UpdatesRuntimeConfig {
    pub fn new(async_write_enabled: bool, supergroup_realtime_threshold: i64) -> Self {
        Self {
            async_write_enabled: AtomicBool::new(async_write_enabled),
            supergroup_realtime_threshold: AtomicI64::new(supergroup_realtime_threshold.max(1)),
            heartbeat_interval_seconds: AtomicI64::new(30),
            heartbeat_timeout_multiplier: AtomicI64::new(3),
            cleanup_scan_interval_minutes: AtomicI64::new(60),
            cleanup_batch_size: AtomicI64::new(100),
            max_push_retries: AtomicI64::new(5),
            consumer_batch_size: AtomicI64::new(100),
            consumer_poll_interval_ms: AtomicI64::new(50),
            failover_timeout_seconds: AtomicI64::new(5),
            supergroup_cache_ttl_seconds: AtomicI64::new(300),
        }
    }

    /// 从 `UpdatesConfig` 构建完整运行时配置。
    pub fn from_updates_config(cfg: &super::config::UpdatesConfig) -> Self {
        Self {
            async_write_enabled: AtomicBool::new(cfg.async_write_enabled),
            supergroup_realtime_threshold: AtomicI64::new(
                (cfg.supergroup_realtime_threshold as i64).max(1),
            ),
            heartbeat_interval_seconds: AtomicI64::new(cfg.heartbeat_interval_seconds as i64),
            heartbeat_timeout_multiplier: AtomicI64::new(cfg.heartbeat_timeout_multiplier as i64),
            cleanup_scan_interval_minutes: AtomicI64::new(cfg.cleanup_scan_interval_minutes as i64),
            cleanup_batch_size: AtomicI64::new(cfg.cleanup_batch_size as i64),
            max_push_retries: AtomicI64::new(cfg.max_push_retries as i64),
            consumer_batch_size: AtomicI64::new(cfg.consumer_batch_size as i64),
            consumer_poll_interval_ms: AtomicI64::new(cfg.consumer_poll_interval_ms as i64),
            failover_timeout_seconds: AtomicI64::new(cfg.failover_timeout_seconds as i64),
            supergroup_cache_ttl_seconds: AtomicI64::new(cfg.supergroup_cache_ttl_seconds as i64),
        }
    }

    pub fn async_write_enabled(&self) -> bool {
        self.async_write_enabled.load(Ordering::Relaxed)
    }

    pub fn supergroup_realtime_threshold(&self) -> i64 {
        self.supergroup_realtime_threshold.load(Ordering::Relaxed)
    }

    pub fn heartbeat_interval_seconds(&self) -> i64 {
        self.heartbeat_interval_seconds.load(Ordering::Relaxed)
    }

    pub fn heartbeat_timeout_multiplier(&self) -> i64 {
        self.heartbeat_timeout_multiplier.load(Ordering::Relaxed)
    }

    pub fn cleanup_scan_interval_minutes(&self) -> i64 {
        self.cleanup_scan_interval_minutes.load(Ordering::Relaxed)
    }

    pub fn cleanup_batch_size(&self) -> i64 {
        self.cleanup_batch_size.load(Ordering::Relaxed)
    }

    pub fn max_push_retries(&self) -> i64 {
        self.max_push_retries.load(Ordering::Relaxed)
    }

    pub fn consumer_batch_size(&self) -> i64 {
        self.consumer_batch_size.load(Ordering::Relaxed)
    }

    pub fn consumer_poll_interval_ms(&self) -> i64 {
        self.consumer_poll_interval_ms.load(Ordering::Relaxed)
    }

    pub fn failover_timeout_seconds(&self) -> i64 {
        self.failover_timeout_seconds.load(Ordering::Relaxed)
    }

    pub fn supergroup_cache_ttl_seconds(&self) -> i64 {
        self.supergroup_cache_ttl_seconds.load(Ordering::Relaxed)
    }

    pub fn apply_change(&self, change: &UpdatesConfigChange) {
        match change.key {
            UpdatesConfigKey::AsyncWriteEnabled => {
                if let Some(value) = change.new_value.as_bool() {
                    self.async_write_enabled.store(value, Ordering::Relaxed);
                }
            }
            UpdatesConfigKey::SupergroupRealtimeThreshold => {
                if let Some(value) = change.new_value.as_i64() {
                    if value > 0 {
                        self.supergroup_realtime_threshold
                            .store(value, Ordering::Relaxed);
                    }
                }
            }
            UpdatesConfigKey::HeartbeatIntervalSeconds => {
                if let Some(value) = change.new_value.as_i64() {
                    if value > 0 {
                        self.heartbeat_interval_seconds
                            .store(value, Ordering::Relaxed);
                    }
                }
            }
            UpdatesConfigKey::HeartbeatTimeoutMultiplier => {
                if let Some(value) = change.new_value.as_i64() {
                    if value > 0 {
                        self.heartbeat_timeout_multiplier
                            .store(value, Ordering::Relaxed);
                    }
                }
            }
            UpdatesConfigKey::CleanupScanIntervalMinutes => {
                if let Some(value) = change.new_value.as_i64() {
                    if value > 0 {
                        self.cleanup_scan_interval_minutes
                            .store(value, Ordering::Relaxed);
                    }
                }
            }
            UpdatesConfigKey::CleanupBatchSize => {
                if let Some(value) = change.new_value.as_i64() {
                    if value > 0 {
                        self.cleanup_batch_size.store(value, Ordering::Relaxed);
                    }
                }
            }
            UpdatesConfigKey::MaxPushRetries => {
                if let Some(value) = change.new_value.as_i64() {
                    if value >= 0 {
                        self.max_push_retries.store(value, Ordering::Relaxed);
                    }
                }
            }
            UpdatesConfigKey::ConsumerBatchSize => {
                if let Some(value) = change.new_value.as_i64() {
                    if value > 0 {
                        self.consumer_batch_size.store(value, Ordering::Relaxed);
                    }
                }
            }
            UpdatesConfigKey::ConsumerPollIntervalMs => {
                if let Some(value) = change.new_value.as_i64() {
                    if value > 0 {
                        self.consumer_poll_interval_ms
                            .store(value, Ordering::Relaxed);
                    }
                }
            }
            UpdatesConfigKey::FailoverTimeoutSeconds => {
                if let Some(value) = change.new_value.as_i64() {
                    if value > 0 {
                        self.failover_timeout_seconds
                            .store(value, Ordering::Relaxed);
                    }
                }
            }
            UpdatesConfigKey::SupergroupCacheTtlSeconds => {
                if let Some(value) = change.new_value.as_i64() {
                    if value > 0 {
                        self.supergroup_cache_ttl_seconds
                            .store(value, Ordering::Relaxed);
                    }
                }
            }
            UpdatesConfigKey::Custom(_) => {}
        }
    }

    pub async fn reload_from_center(
        &self,
        center: &(dyn UpdatesConfigCenter + Send + Sync),
    ) -> Result<(), UpdatesConfigCenterError> {
        for key in UpdatesConfigKey::all_predefined() {
            if let Some(value) = center.get(key).await? {
                let change = UpdatesConfigChange {
                    key: key.clone(),
                    old_value: None,
                    new_value: value,
                    version: 0,
                    updated_at_unix_seconds: 0,
                };
                self.apply_change(&change);
            }
        }
        Ok(())
    }

    pub fn spawn_hot_reload_task(
        self: Arc<Self>,
        center: Arc<dyn UpdatesConfigCenter>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let _ = self.reload_from_center(center.as_ref()).await;
            let mut receiver = center.watch();
            loop {
                match receiver.recv().await {
                    Ok(change) => self.apply_change(&change),
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        })
    }
}

#[cfg(feature = "redis-cache")]
impl RedisUpdatesConfigCenter {
    /// 使用 Redis URL 创建配置中心，默认 key 前缀为 `updates.config_center`。
    pub fn new(redis_url: &str) -> Result<Self, UpdatesConfigCenterError> {
        Self::new_with_prefix(redis_url, REDIS_CONFIG_KEY_PREFIX_DEFAULT)
    }

    /// 使用 Redis URL 和自定义前缀创建配置中心。
    pub fn new_with_prefix(
        redis_url: &str,
        key_prefix: impl Into<String>,
    ) -> Result<Self, UpdatesConfigCenterError> {
        let client = RedisStateClient::open(redis_url)
            .map_err(|err| UpdatesConfigCenterError::BackendUnavailable(err.to_string()))?;
        Self::with_client(client, key_prefix)
    }

    /// 使用已有 Redis client 创建配置中心。
    pub fn with_client(
        client: RedisStateClient,
        key_prefix: impl Into<String>,
    ) -> Result<Self, UpdatesConfigCenterError> {
        let key_prefix = key_prefix.into();
        let value_key_prefix = format!("{key_prefix}:values:");
        let version_key = format!("{key_prefix}:version");
        let pubsub_channel = format!("{key_prefix}:changes");
        let version = Arc::new(AtomicU64::new(load_redis_version(&client, &version_key)?));
        let instance_id = uuid::Uuid::new_v4().to_string();
        let (watch_sender, _) = broadcast::channel(1024);
        spawn_redis_config_listener(
            client.clone(),
            pubsub_channel.clone(),
            instance_id.clone(),
            version.clone(),
            watch_sender.downgrade(),
        )?;
        Ok(Self {
            client,
            value_key_prefix,
            version_key,
            pubsub_channel,
            instance_id,
            version,
            watch_sender,
        })
    }

    fn value_key_for(&self, key: &UpdatesConfigKey) -> String {
        format!("{}{}", self.value_key_prefix, key.as_storage_key())
    }
}

#[async_trait]
impl UpdatesConfigCenter for InMemoryUpdatesConfigCenter {
    async fn get(
        &self,
        key: &UpdatesConfigKey,
    ) -> Result<Option<UpdatesConfigValue>, UpdatesConfigCenterError> {
        Ok(self.values.get(key).map(|entry| entry.value().clone()))
    }

    async fn set(
        &self,
        key: UpdatesConfigKey,
        value: UpdatesConfigValue,
    ) -> Result<UpdatesConfigChange, UpdatesConfigCenterError> {
        let old_value = self.values.insert(key.clone(), value.clone());
        let next_version = self.version.fetch_add(1, Ordering::Relaxed) + 1;
        let change = UpdatesConfigChange {
            key,
            old_value,
            new_value: value,
            version: next_version,
            updated_at_unix_seconds: current_unix_timestamp_seconds(),
        };
        let _ = self.watch_sender.send(change.clone());
        Ok(change)
    }

    fn watch(&self) -> broadcast::Receiver<UpdatesConfigChange> {
        self.watch_sender.subscribe()
    }
}

#[async_trait]
impl UpdatesConfigCenter for LayeredUpdatesConfigCenter {
    async fn get(
        &self,
        key: &UpdatesConfigKey,
    ) -> Result<Option<UpdatesConfigValue>, UpdatesConfigCenterError> {
        Ok(self.get_layered(key).await?.map(|value| value.value))
    }

    async fn set(
        &self,
        key: UpdatesConfigKey,
        value: UpdatesConfigValue,
    ) -> Result<UpdatesConfigChange, UpdatesConfigCenterError> {
        let change = self.global_center.set(key, value).await?;
        let _ = self.watch_sender.send(change.clone());
        Ok(change)
    }

    fn watch(&self) -> broadcast::Receiver<UpdatesConfigChange> {
        self.watch_sender.subscribe()
    }
}

#[cfg(feature = "redis-cache")]
#[async_trait]
impl UpdatesConfigCenter for RedisUpdatesConfigCenter {
    async fn get(
        &self,
        key: &UpdatesConfigKey,
    ) -> Result<Option<UpdatesConfigValue>, UpdatesConfigCenterError> {
        let redis_key = self.value_key_for(key);
        let mut conn = self
            .client
            .connect()
            .map_err(map_redis_error_to_config_center)?;
        let raw = conn
            .get_bytes(&redis_key)
            .map_err(map_redis_error_to_config_center)?;
        match raw {
            Some(value) => decode_config_value(&value).map(Some),
            None => Ok(None),
        }
    }

    async fn set(
        &self,
        key: UpdatesConfigKey,
        value: UpdatesConfigValue,
    ) -> Result<UpdatesConfigChange, UpdatesConfigCenterError> {
        let redis_key = self.value_key_for(&key);
        let mut conn = self
            .client
            .connect()
            .map_err(map_redis_error_to_config_center)?;
        let old_value = conn
            .get_bytes(&redis_key)
            .map_err(map_redis_error_to_config_center)?
            .map(|raw| decode_config_value(&raw))
            .transpose()?;
        let next_version_raw = conn
            .next_version(&self.version_key)
            .map_err(map_redis_error_to_config_center)?;
        if next_version_raw < 0 {
            return Err(UpdatesConfigCenterError::Validation(
                "redis version should not be negative".to_string(),
            ));
        }
        let next_version = next_version_raw as u64;
        let encoded_value = encode_config_value(&value)?;
        conn.set_bytes(&redis_key, &encoded_value)
            .map_err(map_redis_error_to_config_center)?;

        self.version.store(next_version, Ordering::SeqCst);
        let change = UpdatesConfigChange {
            key,
            old_value,
            new_value: value,
            version: next_version,
            updated_at_unix_seconds: current_unix_timestamp_seconds(),
        };

        let envelope =
            RedisConfigChangeEnvelope::from_change(self.instance_id.clone(), change.clone());
        let payload = serde_json::to_vec(&envelope)
            .map_err(|err| UpdatesConfigCenterError::Serialization(err.to_string()))?;
        conn.publish(&self.pubsub_channel, &payload)
            .map_err(map_redis_error_to_config_center)?;

        let _ = self.watch_sender.send(change.clone());
        Ok(change)
    }

    fn watch(&self) -> broadcast::Receiver<UpdatesConfigChange> {
        self.watch_sender.subscribe()
    }
}

#[cfg(feature = "redis-cache")]
fn map_redis_error_to_config_center(error: RedisStateError) -> UpdatesConfigCenterError {
    UpdatesConfigCenterError::BackendUnavailable(error.to_string())
}

#[cfg(feature = "redis-cache")]
fn load_redis_version(
    client: &RedisStateClient,
    version_key: &str,
) -> Result<u64, UpdatesConfigCenterError> {
    let mut conn = client.connect().map_err(map_redis_error_to_config_center)?;
    let raw = conn
        .get_integer(version_key)
        .map_err(map_redis_error_to_config_center)?;
    match raw {
        Some(value) if value >= 0 => Ok(value as u64),
        Some(_) => Err(UpdatesConfigCenterError::Validation(
            "redis version should not be negative".to_string(),
        )),
        None => Ok(0),
    }
}

#[cfg(feature = "redis-cache")]
/// Listens while the center owns a sender. Bounded Redis reads let idle listeners exit too.
fn spawn_redis_config_listener(
    client: RedisStateClient,
    channel: String,
    local_instance_id: String,
    version: Arc<AtomicU64>,
    watch_sender: broadcast::WeakSender<UpdatesConfigChange>,
) -> Result<(), UpdatesConfigCenterError> {
    const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);
    std::thread::Builder::new()
        .name("updates-config-redis-listener".to_string())
        .spawn(move || {
            while watch_sender.strong_count() > 0 {
                let Ok(mut connection) = client.connect_with_timeout(POLL_INTERVAL) else {
                    std::thread::sleep(POLL_INTERVAL);
                    continue;
                };
                let Ok(mut pubsub) = connection.subscribe(&channel) else {
                    std::thread::sleep(POLL_INTERVAL);
                    continue;
                };
                tracing::debug!("Updates Redis config listener subscribed");

                while watch_sender.strong_count() > 0 {
                    let Ok(payload) = pubsub.next_payload() else {
                        break;
                    };
                    let Some(payload) = payload else {
                        continue;
                    };
                    let Ok(envelope) =
                        serde_json::from_slice::<RedisConfigChangeEnvelope>(&payload)
                    else {
                        continue;
                    };
                    if envelope.origin_instance_id == local_instance_id {
                        continue;
                    }
                    let Some(sender) = watch_sender.upgrade() else {
                        return;
                    };
                    let change = envelope.into_change();
                    version.fetch_max(change.version, Ordering::SeqCst);
                    let _ = sender.send(change);
                }
            }
        })
        .map(|_| ())
        .map_err(|error| UpdatesConfigCenterError::BackendUnavailable(error.to_string()))
}

#[cfg(feature = "redis-cache")]
fn encode_config_value(value: &UpdatesConfigValue) -> Result<Vec<u8>, UpdatesConfigCenterError> {
    serde_json::to_vec(value)
        .map_err(|err| UpdatesConfigCenterError::Serialization(err.to_string()))
}

#[cfg(feature = "redis-cache")]
fn decode_config_value(raw: &[u8]) -> Result<UpdatesConfigValue, UpdatesConfigCenterError> {
    serde_json::from_slice(raw)
        .map_err(|err| UpdatesConfigCenterError::Serialization(err.to_string()))
}

fn current_unix_timestamp_seconds() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs() as i64,
        Err(_) => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        InMemoryUpdatesConfigCenter, LayeredUpdatesConfigCenter, UpdatesConfigCenter,
        UpdatesConfigChange, UpdatesConfigKey, UpdatesConfigScope, UpdatesConfigValue,
        UpdatesRuntimeConfig,
    };
    use std::sync::Arc;

    #[cfg(feature = "redis-cache")]
    use super::{RedisConfigChangeEnvelope, RedisUpdatesConfigCenter};

    /// Uses a separate physical namespace for each real Redis contract.
    #[cfg(feature = "redis-cache")]
    fn redis_fixture() -> (mp_infra::redis_state::RedisStateClient, String) {
        let url = std::env::var("MP_TEST_REDIS_URL").expect("disposable Redis fixture URL");
        let client = mp_infra::redis_state::RedisStateClient::open(&url).unwrap();
        (
            client,
            format!("updates:config:test:{}", uuid::Uuid::new_v4()),
        )
    }

    /// Waits for Redis to report the expected number of listeners on this test's channel.
    #[cfg(feature = "redis-cache")]
    async fn await_redis_listeners(
        client: &mp_infra::redis_state::RedisStateClient,
        prefix: &str,
        expected: i64,
    ) {
        use std::time::Duration;
        let mut probe = client.connect().unwrap();
        let channel = format!("{prefix}:changes");
        tokio::time::timeout(Duration::from_secs(3), async {
            while probe.publish(&channel, b"fixture probe").unwrap() != expected {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("expected {expected} Redis config subscriptions"));
    }

    /// A change from another center in the same process must reach the watcher exactly once.
    #[cfg(feature = "redis-cache")]
    #[tokio::test]
    #[ignore = "requires a disposable MP_TEST_REDIS_URL"]
    async fn redis_centers_in_one_process_receive_each_others_changes() {
        use std::time::Duration;
        let (client, prefix) = redis_fixture();
        let writer = RedisUpdatesConfigCenter::with_client(client.clone(), &prefix).unwrap();
        let reader = RedisUpdatesConfigCenter::with_client(client.clone(), &prefix).unwrap();
        let mut writer_watch = writer.watch();
        let mut reader_watch = reader.watch();
        await_redis_listeners(&client, &prefix, 2).await;

        let key = UpdatesConfigKey::AsyncWriteEnabled;
        let value = UpdatesConfigValue::Bool(true);
        let change = writer.set(key.clone(), value.clone()).await.unwrap();
        let mut cleanup = client.connect().unwrap();
        let stored = reader.get(&key).await.unwrap();
        cleanup.delete(&format!("{prefix}:version")).unwrap();
        cleanup.delete(&writer.value_key_for(&key)).unwrap();
        let local = writer_watch.recv().await.unwrap();
        let remote = tokio::time::timeout(Duration::from_secs(1), reader_watch.recv())
            .await
            .expect("the second center should see changes from the first")
            .unwrap();
        assert_eq!(stored, Some(value.clone()));
        assert_eq!(local.version, change.version);
        assert_eq!(remote.version, change.version);
        assert_eq!(remote.key, key);
        assert_eq!(remote.new_value, value);
        assert!(
            tokio::time::timeout(Duration::from_millis(100), writer_watch.recv())
                .await
                .is_err()
        );
    }

    /// A retained watch handle cannot keep an idle subscription alive after its center is dropped.
    #[cfg(feature = "redis-cache")]
    #[tokio::test]
    #[ignore = "requires a disposable MP_TEST_REDIS_URL"]
    async fn dropping_redis_config_center_removes_idle_subscription() {
        use std::time::Duration;
        let (client, prefix) = redis_fixture();
        let center = RedisUpdatesConfigCenter::with_client(client.clone(), &prefix).unwrap();
        let mut watch = center.watch();
        await_redis_listeners(&client, &prefix, 1).await;
        drop(center);
        let result = tokio::time::timeout(Duration::from_secs(2), watch.recv())
            .await
            .expect("the dropped center should close its watchers even while Redis is idle");
        assert!(matches!(
            result,
            Err(tokio::sync::broadcast::error::RecvError::Closed)
        ));
        await_redis_listeners(&client, &prefix, 0).await;
    }

    #[tokio::test]
    async fn config_center_get_set_roundtrip() {
        let center = InMemoryUpdatesConfigCenter::new();
        let key = UpdatesConfigKey::AsyncWriteEnabled;

        assert!(center
            .get(&key)
            .await
            .expect("get should succeed")
            .is_none());

        let change = center
            .set(key.clone(), UpdatesConfigValue::Bool(true))
            .await
            .expect("set should succeed");
        assert_eq!(change.key, key);
        assert_eq!(change.old_value, None);
        assert_eq!(change.new_value, UpdatesConfigValue::Bool(true));
        assert_eq!(change.version, 1);

        let current = center
            .get(&UpdatesConfigKey::AsyncWriteEnabled)
            .await
            .expect("get should succeed");
        assert_eq!(current, Some(UpdatesConfigValue::Bool(true)));
    }

    #[tokio::test]
    async fn config_center_watch_receives_change_event() {
        let center = InMemoryUpdatesConfigCenter::new();
        let mut receiver = center.watch();

        center
            .set(
                UpdatesConfigKey::SupergroupRealtimeThreshold,
                UpdatesConfigValue::Int(2500),
            )
            .await
            .expect("set should succeed");

        let event = receiver.recv().await.expect("watch should receive event");
        assert_eq!(event.key, UpdatesConfigKey::SupergroupRealtimeThreshold);
        assert_eq!(event.new_value, UpdatesConfigValue::Int(2500));
        assert_eq!(event.version, 1);
    }

    #[test]
    fn config_key_storage_roundtrip_preserves_known_and_custom_keys() {
        let known = UpdatesConfigKey::from_storage_key("updates.async_write_enabled");
        assert_eq!(known, UpdatesConfigKey::AsyncWriteEnabled);

        let heartbeat = UpdatesConfigKey::from_storage_key("updates.heartbeat_interval_seconds");
        assert_eq!(heartbeat, UpdatesConfigKey::HeartbeatIntervalSeconds);
        assert_eq!(
            heartbeat.as_storage_key(),
            "updates.heartbeat_interval_seconds"
        );

        let failover = UpdatesConfigKey::from_storage_key("updates.failover_timeout_seconds");
        assert_eq!(failover, UpdatesConfigKey::FailoverTimeoutSeconds);

        // all predefined keys roundtrip correctly
        for key in UpdatesConfigKey::all_predefined() {
            let storage = key.as_storage_key();
            let restored = UpdatesConfigKey::from_storage_key(storage);
            assert_eq!(&restored, key, "roundtrip failed for {storage}");
        }

        let custom_raw = "updates.custom.some_key";
        let custom = UpdatesConfigKey::from_storage_key(custom_raw);
        assert_eq!(custom, UpdatesConfigKey::Custom(custom_raw.to_string()));
        assert_eq!(custom.as_storage_key(), custom_raw);
    }

    #[tokio::test]
    async fn layered_center_prefers_local_override_over_global_value() {
        let global_center: Arc<dyn UpdatesConfigCenter> =
            Arc::new(InMemoryUpdatesConfigCenter::new());
        let layered = LayeredUpdatesConfigCenter::new(global_center.clone());
        global_center
            .set(
                UpdatesConfigKey::AsyncWriteEnabled,
                UpdatesConfigValue::Bool(false),
            )
            .await
            .expect("set global should succeed");
        layered
            .set_local_override(
                UpdatesConfigKey::AsyncWriteEnabled,
                UpdatesConfigValue::Bool(true),
            )
            .await
            .expect("set local override should succeed");

        let layered_value = layered
            .get_layered(&UpdatesConfigKey::AsyncWriteEnabled)
            .await
            .expect("get layered should succeed")
            .expect("layered value should exist");
        assert_eq!(layered_value.scope, UpdatesConfigScope::LocalOverride);
        assert_eq!(layered_value.value, UpdatesConfigValue::Bool(true));
    }

    #[tokio::test]
    async fn layered_center_falls_back_to_global_after_clearing_local_override() {
        let global_center: Arc<dyn UpdatesConfigCenter> =
            Arc::new(InMemoryUpdatesConfigCenter::new());
        let layered = LayeredUpdatesConfigCenter::new(global_center.clone());
        global_center
            .set(
                UpdatesConfigKey::SupergroupRealtimeThreshold,
                UpdatesConfigValue::Int(1500),
            )
            .await
            .expect("set global should succeed");
        layered
            .set_local_override(
                UpdatesConfigKey::SupergroupRealtimeThreshold,
                UpdatesConfigValue::Int(2500),
            )
            .await
            .expect("set local override should succeed");
        layered
            .clear_local_override(&UpdatesConfigKey::SupergroupRealtimeThreshold)
            .await;

        let layered_value = layered
            .get_layered(&UpdatesConfigKey::SupergroupRealtimeThreshold)
            .await
            .expect("get layered should succeed")
            .expect("layered value should exist");
        assert_eq!(layered_value.scope, UpdatesConfigScope::Global);
        assert_eq!(layered_value.value, UpdatesConfigValue::Int(1500));
    }

    #[test]
    fn runtime_config_apply_change_updates_supported_keys() {
        let runtime = UpdatesRuntimeConfig::new(false, 2000);
        runtime.apply_change(&UpdatesConfigChange {
            key: UpdatesConfigKey::AsyncWriteEnabled,
            old_value: Some(UpdatesConfigValue::Bool(false)),
            new_value: UpdatesConfigValue::Bool(true),
            version: 1,
            updated_at_unix_seconds: 0,
        });
        runtime.apply_change(&UpdatesConfigChange {
            key: UpdatesConfigKey::SupergroupRealtimeThreshold,
            old_value: Some(UpdatesConfigValue::Int(2000)),
            new_value: UpdatesConfigValue::Int(3500),
            version: 2,
            updated_at_unix_seconds: 0,
        });
        assert!(runtime.async_write_enabled());
        assert_eq!(runtime.supergroup_realtime_threshold(), 3500);
    }

    #[test]
    fn runtime_config_apply_change_updates_cluster_keys() {
        let runtime = UpdatesRuntimeConfig::new(false, 2000);

        runtime.apply_change(&UpdatesConfigChange {
            key: UpdatesConfigKey::HeartbeatIntervalSeconds,
            old_value: None,
            new_value: UpdatesConfigValue::Int(15),
            version: 1,
            updated_at_unix_seconds: 0,
        });
        assert_eq!(runtime.heartbeat_interval_seconds(), 15);

        runtime.apply_change(&UpdatesConfigChange {
            key: UpdatesConfigKey::HeartbeatTimeoutMultiplier,
            old_value: None,
            new_value: UpdatesConfigValue::Int(5),
            version: 2,
            updated_at_unix_seconds: 0,
        });
        assert_eq!(runtime.heartbeat_timeout_multiplier(), 5);

        runtime.apply_change(&UpdatesConfigChange {
            key: UpdatesConfigKey::FailoverTimeoutSeconds,
            old_value: None,
            new_value: UpdatesConfigValue::Int(10),
            version: 3,
            updated_at_unix_seconds: 0,
        });
        assert_eq!(runtime.failover_timeout_seconds(), 10);

        runtime.apply_change(&UpdatesConfigChange {
            key: UpdatesConfigKey::CleanupBatchSize,
            old_value: None,
            new_value: UpdatesConfigValue::Int(500),
            version: 4,
            updated_at_unix_seconds: 0,
        });
        assert_eq!(runtime.cleanup_batch_size(), 500);

        runtime.apply_change(&UpdatesConfigChange {
            key: UpdatesConfigKey::MaxPushRetries,
            old_value: None,
            new_value: UpdatesConfigValue::Int(10),
            version: 5,
            updated_at_unix_seconds: 0,
        });
        assert_eq!(runtime.max_push_retries(), 10);

        runtime.apply_change(&UpdatesConfigChange {
            key: UpdatesConfigKey::ConsumerBatchSize,
            old_value: None,
            new_value: UpdatesConfigValue::Int(200),
            version: 6,
            updated_at_unix_seconds: 0,
        });
        assert_eq!(runtime.consumer_batch_size(), 200);

        runtime.apply_change(&UpdatesConfigChange {
            key: UpdatesConfigKey::ConsumerPollIntervalMs,
            old_value: None,
            new_value: UpdatesConfigValue::Int(100),
            version: 7,
            updated_at_unix_seconds: 0,
        });
        assert_eq!(runtime.consumer_poll_interval_ms(), 100);

        runtime.apply_change(&UpdatesConfigChange {
            key: UpdatesConfigKey::SupergroupCacheTtlSeconds,
            old_value: None,
            new_value: UpdatesConfigValue::Int(600),
            version: 8,
            updated_at_unix_seconds: 0,
        });
        assert_eq!(runtime.supergroup_cache_ttl_seconds(), 600);

        runtime.apply_change(&UpdatesConfigChange {
            key: UpdatesConfigKey::CleanupScanIntervalMinutes,
            old_value: None,
            new_value: UpdatesConfigValue::Int(30),
            version: 9,
            updated_at_unix_seconds: 0,
        });
        assert_eq!(runtime.cleanup_scan_interval_minutes(), 30);
    }

    #[test]
    fn runtime_config_rejects_invalid_cluster_values() {
        let runtime = UpdatesRuntimeConfig::new(false, 2000);

        // zero or negative values should be rejected for "must be positive" keys
        runtime.apply_change(&UpdatesConfigChange {
            key: UpdatesConfigKey::HeartbeatIntervalSeconds,
            old_value: None,
            new_value: UpdatesConfigValue::Int(0),
            version: 1,
            updated_at_unix_seconds: 0,
        });
        assert_eq!(runtime.heartbeat_interval_seconds(), 30); // default preserved

        runtime.apply_change(&UpdatesConfigChange {
            key: UpdatesConfigKey::CleanupBatchSize,
            old_value: None,
            new_value: UpdatesConfigValue::Int(-5),
            version: 2,
            updated_at_unix_seconds: 0,
        });
        assert_eq!(runtime.cleanup_batch_size(), 100); // default preserved

        // max_push_retries allows 0 (disable retries)
        runtime.apply_change(&UpdatesConfigChange {
            key: UpdatesConfigKey::MaxPushRetries,
            old_value: None,
            new_value: UpdatesConfigValue::Int(0),
            version: 3,
            updated_at_unix_seconds: 0,
        });
        assert_eq!(runtime.max_push_retries(), 0);

        // but negative is rejected
        runtime.apply_change(&UpdatesConfigChange {
            key: UpdatesConfigKey::MaxPushRetries,
            old_value: None,
            new_value: UpdatesConfigValue::Int(-1),
            version: 4,
            updated_at_unix_seconds: 0,
        });
        assert_eq!(runtime.max_push_retries(), 0); // stays at 0
    }

    #[test]
    fn runtime_config_apply_change_ignores_invalid_threshold_value() {
        let runtime = UpdatesRuntimeConfig::new(false, 2000);
        runtime.apply_change(&UpdatesConfigChange {
            key: UpdatesConfigKey::SupergroupRealtimeThreshold,
            old_value: Some(UpdatesConfigValue::Int(2000)),
            new_value: UpdatesConfigValue::Int(-1),
            version: 1,
            updated_at_unix_seconds: 0,
        });
        assert_eq!(runtime.supergroup_realtime_threshold(), 2000);
    }

    #[tokio::test]
    async fn runtime_config_hot_reload_consumes_watch_events() {
        let center = Arc::new(InMemoryUpdatesConfigCenter::new());
        let runtime = Arc::new(UpdatesRuntimeConfig::new(false, 2000));
        let task = runtime
            .clone()
            .spawn_hot_reload_task(center.clone() as Arc<dyn UpdatesConfigCenter>);
        center
            .set(
                UpdatesConfigKey::AsyncWriteEnabled,
                UpdatesConfigValue::Bool(true),
            )
            .await
            .expect("set async_write should succeed");
        center
            .set(
                UpdatesConfigKey::SupergroupRealtimeThreshold,
                UpdatesConfigValue::Int(4096),
            )
            .await
            .expect("set threshold should succeed");

        tokio::time::timeout(std::time::Duration::from_millis(500), async {
            loop {
                if runtime.async_write_enabled() && runtime.supergroup_realtime_threshold() == 4096
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("runtime hot reload should converge");
        task.abort();
    }

    #[cfg(feature = "redis-cache")]
    #[test]
    fn redis_config_center_new_rejects_invalid_url() {
        let center = RedisUpdatesConfigCenter::new("://bad-url");
        assert!(center.is_err());
    }

    #[cfg(feature = "redis-cache")]
    #[test]
    fn redis_change_envelope_roundtrip_preserves_change_fields() {
        let change = super::UpdatesConfigChange {
            key: UpdatesConfigKey::AsyncWriteEnabled,
            old_value: Some(UpdatesConfigValue::Bool(false)),
            new_value: UpdatesConfigValue::Bool(true),
            version: 12,
            updated_at_unix_seconds: 1700000000,
        };
        let envelope = RedisConfigChangeEnvelope::from_change("instance-a".to_string(), change);
        let encoded = serde_json::to_vec(&envelope).expect("encode envelope should succeed");
        let decoded: RedisConfigChangeEnvelope =
            serde_json::from_slice(&encoded).expect("decode envelope should succeed");
        let restored = decoded.into_change();
        assert_eq!(restored.key, UpdatesConfigKey::AsyncWriteEnabled);
        assert_eq!(restored.old_value, Some(UpdatesConfigValue::Bool(false)));
        assert_eq!(restored.new_value, UpdatesConfigValue::Bool(true));
        assert_eq!(restored.version, 12);
        assert_eq!(restored.updated_at_unix_seconds, 1700000000);
    }
}
