//! Updates 模块配置定义。

/// Updates 存储后端类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatesStorageBackend {
    Memory,
    Diesel,
    Fjall,
    ScyllaDb,
    MongoDb,
}

/// 事件总线后端类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventBusBackend {
    Basu,
    Kafka,
    Nats,
    Iggy,
    RabbitMQ,
}

/// 事件总线发布失败策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventBusFailurePolicy {
    LogAndIgnore,
    ReturnError,
}

/// 配置中心后端类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigCenterBackend {
    Redis,
    Etcd,
    Fjall,
    Diesel,
    ScyllaDb,
    MongoDb,
}

/// Seq 队列后端类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeqQueueBackend {
    Redis,
    ScyllaDb,
    MongoDb,
    Diesel,
    Memory,
}

/// 计数器模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CounterMode {
    FollowStorage,
    RedisStandalone,
    CachedCounter,
}

/// CachedCounter 模式下的缓存后端。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CounterCacheBackend {
    Redis,
    InMemory,
}

/// 事件总线配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventBusConfig {
    pub backend: EventBusBackend,
    pub failure_policy: EventBusFailurePolicy,

    // Kafka / Redpanda
    pub kafka_brokers: Option<String>,
    pub kafka_push_topic: String,
    pub kafka_device_topic: String,
    pub kafka_push_consumer_group: String,
    pub kafka_write_consumer_group: String,
    pub kafka_acks: i32,
    pub kafka_compression: String,

    // RabbitMQ
    pub rabbitmq_url: Option<String>,
    pub rabbitmq_exchange: String,
    pub rabbitmq_push_queue_prefix: String,
    pub rabbitmq_write_queue_prefix: String,
    pub rabbitmq_write_routing_key: String,
    pub rabbitmq_durable: bool,

    // NATS
    pub nats_url: Option<String>,
    pub nats_subject_prefix: String,
    pub nats_push_queue_group: String,
    pub nats_write_queue_group: String,
    pub nats_write_subject: String,
    pub nats_jetstream: bool,

    // Iggy
    pub iggy_server_address: Option<String>,
    pub iggy_transport: String,
    pub iggy_stream: String,
    pub iggy_push_topic: String,
    pub iggy_device_topic: String,
    pub iggy_partitions: i32,
    pub iggy_push_consumer_group_id: i32,
    pub iggy_write_consumer_group_id: i32,

    // 通用异步写入 topic
    pub write_topic: String,
    pub write_partitions: i32,
}

/// Updates 顶层配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatesConfig {
    // ---- 后端选型 ----
    pub storage_backend: UpdatesStorageBackend,
    pub counter_mode: CounterMode,
    pub counter_cache_backend: CounterCacheBackend,
    pub event_bus: EventBusConfig,
    pub redis_seq_queue_enabled: bool,
    pub async_write_enabled: bool,
    pub config_center_backend: ConfigCenterBackend,
    pub seq_queue_backend: SeqQueueBackend,

    // ---- PTS / QTS 限制 ----
    /// 通用更新队列 PTS 最大差距（触发 differenceTooLong）。
    pub max_pts_gap: i64,
    /// date 最大过期天数（触发 differenceTooLong）。
    pub max_date_age_days: i32,
    /// 频道 PTS 最大差距（触发 differenceTooLong）。
    pub max_channel_pts_gap: i64,
    /// PTS 消息保留天数。
    pub pts_retention_days: i32,
    /// 每个用户最大 PTS 消息数。
    pub max_pts_messages_per_user: i64,
    /// 设备 seq 最大保留消息数。
    pub max_seq_messages: i64,
    /// seq 队列缓存过期时间（小时）。
    pub seq_cache_ttl_hours: i32,
    /// 设备 QTS 监控告警阈值。
    pub max_qts_messages: i64,
    /// 最大编辑历史记录数。
    pub max_edit_history: i32,
    /// getDifference 单次查询 PTS 消息分页大小。
    pub get_difference_page_size: i32,

    // ---- 频道保留策略 ----
    /// 活跃频道消息保留天数。
    pub active_channel_days: i32,
    /// 活跃频道消息保留数量。
    pub active_channel_message_limit: i64,
    /// 不活跃频道清理缓冲期天数。
    pub inactive_channel_days: i32,
    /// 不活跃频道消息保留数量。
    pub inactive_channel_message_limit: i64,

    // ---- 清理 / 运维 ----
    /// 清理扫描间隔（分钟）。
    pub cleanup_scan_interval_minutes: i32,
    /// 清理批量处理大小。
    pub cleanup_batch_size: i32,
    /// 清理任务最大重试次数。
    pub cleanup_task_retry_limit: i32,
    /// 单个清理任务超时时间（秒）。
    pub cleanup_task_timeout_seconds: i32,
    /// 分片执行服务轮询任务表间隔（秒）。
    pub cleanup_poll_interval_seconds: i32,
    /// 失败清理任务保留天数。
    pub failed_task_retention_days: i32,
    /// 是否启动生产 cleanup coordinator。
    pub cleanup_enabled: bool,

    // ---- 推送 / 设备 ----
    /// 推送最大重试次数。
    pub max_push_retries: i32,
    /// 客户端状态持久化间隔（秒）。
    pub state_persist_interval_seconds: i32,
    /// 设备自动登出天数。
    pub device_auto_logout_days: i32,

    // ---- 集群 / 基础设施 ----
    /// 集群分片总数（单机模式为 1）。
    pub cluster_total_shards: usize,
    /// 当前节点 ID（从 0 开始）。
    pub cluster_node_id: u64,
    /// 故障切换超时（秒）。
    pub failover_timeout_seconds: i32,
    /// 数据复制因子。
    pub replication_factor: i32,
    /// 分片服务心跳间隔（秒）。
    pub heartbeat_interval_seconds: i32,
    /// 心跳超时倍数。
    pub heartbeat_timeout_multiplier: i32,
    /// fjall WAL 后台重试间隔（秒）。
    pub wal_retry_interval_seconds: i32,

    // ---- 超级群 ----
    /// 超级群实时推送/轮询模式切换阈值。
    pub supergroup_realtime_threshold: i32,
    /// 超级群成员数缓存 TTL（秒）。
    pub supergroup_cache_ttl_seconds: i32,

    // ---- 消费者 ----
    /// 事件消费者单次批量大小。
    pub consumer_batch_size: usize,
    /// 事件消费者轮询间隔（毫秒）。
    pub consumer_poll_interval_ms: u64,
}

/// Updates 启动诊断，用于启动日志和配置门禁。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatesStartupDiagnostic {
    pub event_bus_backend: EventBusBackend,
    pub cross_node_online_push_available: bool,
    pub push_topic: String,
    pub device_topic: String,
    pub push_consumer_group: String,
    pub write_topic: String,
    pub write_consumer_group: String,
    pub warning: Option<String>,
}

impl Default for EventBusConfig {
    fn default() -> Self {
        Self {
            backend: EventBusBackend::Basu,
            failure_policy: EventBusFailurePolicy::LogAndIgnore,

            kafka_brokers: None,
            kafka_push_topic: "updates.push".to_string(),
            kafka_device_topic: "updates.device".to_string(),
            kafka_push_consumer_group: "push-service".to_string(),
            kafka_write_consumer_group: "updates-writer".to_string(),
            kafka_acks: 1,
            kafka_compression: "snappy".to_string(),

            rabbitmq_url: None,
            rabbitmq_exchange: "updates.exchange".to_string(),
            rabbitmq_push_queue_prefix: "updates.push".to_string(),
            rabbitmq_write_queue_prefix: "updates.write".to_string(),
            rabbitmq_write_routing_key: "write".to_string(),
            rabbitmq_durable: false,

            nats_url: None,
            nats_subject_prefix: "updates".to_string(),
            nats_push_queue_group: "push-service".to_string(),
            nats_write_queue_group: "updates-writer".to_string(),
            nats_write_subject: "updates.write".to_string(),
            nats_jetstream: false,

            iggy_server_address: None,
            iggy_transport: "tcp".to_string(),
            iggy_stream: "updates".to_string(),
            iggy_push_topic: "push".to_string(),
            iggy_device_topic: "device".to_string(),
            iggy_partitions: 16,
            iggy_push_consumer_group_id: 1,
            iggy_write_consumer_group_id: 2,

            write_topic: "updates.write".to_string(),
            write_partitions: 16,
        }
    }
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            storage_backend: UpdatesStorageBackend::Diesel,
            counter_mode: CounterMode::FollowStorage,
            counter_cache_backend: CounterCacheBackend::InMemory,
            event_bus: EventBusConfig::default(),
            redis_seq_queue_enabled: false,
            async_write_enabled: false,
            config_center_backend: ConfigCenterBackend::Redis,
            seq_queue_backend: SeqQueueBackend::Redis,

            max_pts_gap: 10_000,
            max_date_age_days: 7,
            max_channel_pts_gap: 5_000,
            pts_retention_days: 30,
            max_pts_messages_per_user: 50_000,
            max_seq_messages: 10_000,
            seq_cache_ttl_hours: 3,
            max_qts_messages: 5_000,
            max_edit_history: 10,
            get_difference_page_size: 100,

            active_channel_days: 30,
            active_channel_message_limit: 10_000,
            inactive_channel_days: 7,
            inactive_channel_message_limit: 1_000,

            cleanup_scan_interval_minutes: 60,
            cleanup_batch_size: 100,
            cleanup_task_retry_limit: 3,
            cleanup_task_timeout_seconds: 300,
            cleanup_poll_interval_seconds: 10,
            failed_task_retention_days: 30,
            cleanup_enabled: false,

            max_push_retries: 5,
            state_persist_interval_seconds: 10,
            device_auto_logout_days: 30,

            cluster_total_shards: 1,
            cluster_node_id: 0,
            failover_timeout_seconds: 5,
            replication_factor: 3,
            heartbeat_interval_seconds: 30,
            heartbeat_timeout_multiplier: 3,
            wal_retry_interval_seconds: 5,

            supergroup_realtime_threshold: 2_000,
            supergroup_cache_ttl_seconds: 300,

            consumer_batch_size: 100,
            consumer_poll_interval_ms: 50,
        }
    }
}

/// Updates 存储连接池配置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdatesPoolConfig {
    /// 最大连接数。
    pub max_size: u32,
    /// 最小空闲连接数。
    pub min_idle: Option<u32>,
    /// 连接超时（毫秒）。
    pub connection_timeout_ms: u64,
    /// 空闲连接超时（秒）。
    pub idle_timeout_secs: Option<u64>,
}

impl Default for UpdatesPoolConfig {
    fn default() -> Self {
        Self {
            max_size: 16,
            min_idle: Some(2),
            connection_timeout_ms: 5000,
            idle_timeout_secs: Some(300),
        }
    }
}

impl UpdatesPoolConfig {
    /// 从环境变量构建连接池配置。
    ///
    /// 支持变量：
    /// - `UPDATES_POOL_MAX_SIZE`: 最大连接数（默认 16）
    /// - `UPDATES_POOL_MIN_IDLE`: 最小空闲连接数（默认 2）
    /// - `UPDATES_CONNECTION_TIMEOUT_MS`: 连接超时毫秒（默认 5000）
    /// - `UPDATES_IDLE_TIMEOUT_SECS`: 空闲连接超时秒（默认 300）
    pub fn from_env() -> Self {
        let mut config = Self::default();
        if let Ok(raw) = std::env::var("UPDATES_POOL_MAX_SIZE") {
            if let Ok(val) = raw.trim().parse::<u32>() {
                if val > 0 {
                    config.max_size = val;
                }
            }
        }
        if let Ok(raw) = std::env::var("UPDATES_POOL_MIN_IDLE") {
            if let Ok(val) = raw.trim().parse::<u32>() {
                config.min_idle = Some(val);
            }
        }
        if let Ok(raw) = std::env::var("UPDATES_CONNECTION_TIMEOUT_MS") {
            if let Ok(val) = raw.trim().parse::<u64>() {
                if val > 0 {
                    config.connection_timeout_ms = val;
                }
            }
        }
        if let Ok(raw) = std::env::var("UPDATES_IDLE_TIMEOUT_SECS") {
            if let Ok(val) = raw.trim().parse::<u64>() {
                config.idle_timeout_secs = Some(val);
            }
        }
        config
    }
}

fn normalize_env_value(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|ch| !ch.is_ascii_whitespace() && *ch != '-' && *ch != '_')
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

fn parse_storage_backend(raw: &str) -> Option<UpdatesStorageBackend> {
    match normalize_env_value(raw).as_str() {
        "memory" => Some(UpdatesStorageBackend::Memory),
        "diesel" => Some(UpdatesStorageBackend::Diesel),
        "fjall" => Some(UpdatesStorageBackend::Fjall),
        "scylladb" | "scylla" => Some(UpdatesStorageBackend::ScyllaDb),
        "mongodb" | "mongo" => Some(UpdatesStorageBackend::MongoDb),
        _ => None,
    }
}

fn parse_event_bus_backend(raw: &str) -> Option<EventBusBackend> {
    match normalize_env_value(raw).as_str() {
        "basu" => Some(EventBusBackend::Basu),
        "kafka" | "redpanda" => Some(EventBusBackend::Kafka),
        "nats" => Some(EventBusBackend::Nats),
        "iggy" => Some(EventBusBackend::Iggy),
        "rabbitmq" | "amqp" => Some(EventBusBackend::RabbitMQ),
        _ => None,
    }
}

fn parse_event_bus_failure_policy(raw: &str) -> Option<EventBusFailurePolicy> {
    match normalize_env_value(raw).as_str() {
        "logandignore" | "log" | "ignore" => Some(EventBusFailurePolicy::LogAndIgnore),
        "returnerror" | "error" => Some(EventBusFailurePolicy::ReturnError),
        _ => None,
    }
}

fn parse_config_center_backend(raw: &str) -> Option<ConfigCenterBackend> {
    match normalize_env_value(raw).as_str() {
        "redis" => Some(ConfigCenterBackend::Redis),
        "etcd" => Some(ConfigCenterBackend::Etcd),
        "fjall" => Some(ConfigCenterBackend::Fjall),
        "diesel" => Some(ConfigCenterBackend::Diesel),
        "scylladb" | "scylla" => Some(ConfigCenterBackend::ScyllaDb),
        "mongodb" | "mongo" => Some(ConfigCenterBackend::MongoDb),
        _ => None,
    }
}

fn parse_seq_queue_backend(raw: &str) -> Option<SeqQueueBackend> {
    match normalize_env_value(raw).as_str() {
        "redis" => Some(SeqQueueBackend::Redis),
        "scylladb" | "scylla" => Some(SeqQueueBackend::ScyllaDb),
        "mongodb" | "mongo" => Some(SeqQueueBackend::MongoDb),
        "diesel" => Some(SeqQueueBackend::Diesel),
        "memory" => Some(SeqQueueBackend::Memory),
        _ => None,
    }
}

fn parse_counter_mode(raw: &str) -> Option<CounterMode> {
    match normalize_env_value(raw).as_str() {
        "followstorage" | "follow" => Some(CounterMode::FollowStorage),
        "redisstandalone" | "redis" => Some(CounterMode::RedisStandalone),
        "cachedcounter" | "cached" => Some(CounterMode::CachedCounter),
        _ => None,
    }
}

fn parse_counter_cache_backend(raw: &str) -> Option<CounterCacheBackend> {
    match normalize_env_value(raw).as_str() {
        "redis" => Some(CounterCacheBackend::Redis),
        "inmemory" | "memory" => Some(CounterCacheBackend::InMemory),
        _ => None,
    }
}

fn parse_bool(raw: &str) -> Option<bool> {
    match normalize_env_value(raw).as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn env_i32(key: &str) -> Option<i32> {
    std::env::var(key).ok().and_then(|v| v.trim().parse().ok())
}

fn env_i64(key: &str) -> Option<i64> {
    std::env::var(key).ok().and_then(|v| v.trim().parse().ok())
}

fn env_usize(key: &str) -> Option<usize> {
    std::env::var(key).ok().and_then(|v| v.trim().parse().ok())
}

fn env_u64(key: &str) -> Option<u64> {
    std::env::var(key).ok().and_then(|v| v.trim().parse().ok())
}

fn env_string(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

fn env_bool(key: &str) -> Option<bool> {
    std::env::var(key).ok().and_then(|v| parse_bool(&v))
}

impl UpdatesConfig {
    /// 返回启动期事件总线诊断信息。
    pub fn startup_diagnostic(&self) -> UpdatesStartupDiagnostic {
        let cross_node_online_push_available =
            !matches!(self.event_bus.backend, EventBusBackend::Basu);
        let warning = if self.cluster_total_shards > 1 && !cross_node_online_push_available {
            Some(
                "cross-node online push is unavailable: cluster_total_shards > 1 requires a shared MQ event bus (Kafka/NATS/Iggy/RabbitMQ), but Basu is process-local"
                    .to_string(),
            )
        } else {
            None
        };

        UpdatesStartupDiagnostic {
            event_bus_backend: self.event_bus.backend,
            cross_node_online_push_available,
            push_topic: self.event_bus.push_topic().to_string(),
            device_topic: self.event_bus.device_topic().to_string(),
            push_consumer_group: self.event_bus.push_consumer_group().to_string(),
            write_topic: self.event_bus.write_topic.clone(),
            write_consumer_group: self.event_bus.write_consumer_group().to_string(),
            warning,
        }
    }

    /// 从环境变量构建 Updates 配置。
    ///
    /// 支持变量（所有变量均可选，缺失时使用默认值）：
    /// - 后端选型: `UPDATES_STORAGE_BACKEND`, `UPDATES_COUNTER_MODE`, `UPDATES_COUNTER_CACHE_BACKEND`,
    ///   `UPDATES_EVENT_BUS_BACKEND`, `UPDATES_REDIS_SEQ_QUEUE_ENABLED`, `UPDATES_ASYNC_WRITE_ENABLED`,
    ///   `UPDATES_CONFIG_CENTER_BACKEND`, `UPDATES_SEQ_QUEUE_BACKEND`
    /// - PTS/QTS: `UPDATES_MAX_PTS_GAP`, `UPDATES_MAX_DATE_AGE_DAYS`, `UPDATES_MAX_CHANNEL_PTS_GAP`,
    ///   `UPDATES_PTS_RETENTION_DAYS`, `UPDATES_MAX_PTS_MESSAGES_PER_USER`, `UPDATES_MAX_SEQ_MESSAGES`,
    ///   `UPDATES_SEQ_CACHE_TTL_HOURS`, `UPDATES_MAX_QTS_MESSAGES`, `UPDATES_MAX_EDIT_HISTORY`,
    ///   `UPDATES_GET_DIFFERENCE_PAGE_SIZE`
    /// - 频道: `UPDATES_ACTIVE_CHANNEL_DAYS`, `UPDATES_ACTIVE_CHANNEL_MESSAGE_LIMIT`,
    ///   `UPDATES_INACTIVE_CHANNEL_DAYS`, `UPDATES_INACTIVE_CHANNEL_MESSAGE_LIMIT`
    /// - 清理: `UPDATES_CLEANUP_SCAN_INTERVAL_MINUTES`, `UPDATES_CLEANUP_BATCH_SIZE`,
    ///   `UPDATES_CLEANUP_TASK_RETRY_LIMIT`, `UPDATES_CLEANUP_TASK_TIMEOUT_SECONDS`,
    ///   `UPDATES_CLEANUP_POLL_INTERVAL_SECONDS`, `UPDATES_FAILED_TASK_RETENTION_DAYS`
    /// - 推送: `UPDATES_MAX_PUSH_RETRIES`, `UPDATES_STATE_PERSIST_INTERVAL_SECONDS`,
    ///   `UPDATES_DEVICE_AUTO_LOGOUT_DAYS`
    /// - 集群: `UPDATES_FAILOVER_TIMEOUT_SECONDS`, `UPDATES_REPLICATION_FACTOR`,
    ///   `UPDATES_HEARTBEAT_INTERVAL_SECONDS`, `UPDATES_HEARTBEAT_TIMEOUT_MULTIPLIER`,
    ///   `UPDATES_WAL_RETRY_INTERVAL_SECONDS`
    /// - 超级群: `UPDATES_SUPERGROUP_REALTIME_THRESHOLD`, `UPDATES_SUPERGROUP_CACHE_TTL_SECONDS`
    /// - 消费者: `UPDATES_CONSUMER_BATCH_SIZE`, `UPDATES_CONSUMER_POLL_INTERVAL_MS`
    /// - 事件总线连接: `EVENT_BUS_FAILURE_POLICY`, `EVENT_BUS_KAFKA_BROKERS`, `EVENT_BUS_KAFKA_PUSH_TOPIC`,
    ///   等（详见 `EventBusConfig` 字段说明）
    pub fn from_env() -> Self {
        let mut config = Self::default();

        // ---- 后端选型 ----
        if let Ok(raw) = std::env::var("UPDATES_STORAGE_BACKEND") {
            if let Some(parsed) = parse_storage_backend(raw.as_str()) {
                config.storage_backend = parsed;
            }
        }
        if let Ok(raw) = std::env::var("UPDATES_COUNTER_MODE") {
            if let Some(parsed) = parse_counter_mode(raw.as_str()) {
                config.counter_mode = parsed;
            }
        }
        if let Ok(raw) = std::env::var("UPDATES_COUNTER_CACHE_BACKEND") {
            if let Some(parsed) = parse_counter_cache_backend(raw.as_str()) {
                config.counter_cache_backend = parsed;
            }
        }
        if let Ok(raw) = std::env::var("UPDATES_EVENT_BUS_BACKEND") {
            if let Some(parsed) = parse_event_bus_backend(raw.as_str()) {
                config.event_bus.backend = parsed;
            }
        }
        if let Ok(raw) = std::env::var("UPDATES_REDIS_SEQ_QUEUE_ENABLED") {
            if let Some(parsed) = parse_bool(raw.as_str()) {
                config.redis_seq_queue_enabled = parsed;
            }
        }
        if let Ok(raw) = std::env::var("UPDATES_ASYNC_WRITE_ENABLED") {
            if let Some(parsed) = parse_bool(raw.as_str()) {
                config.async_write_enabled = parsed;
            }
        }
        if let Ok(raw) = std::env::var("UPDATES_CONFIG_CENTER_BACKEND") {
            if let Some(parsed) = parse_config_center_backend(raw.as_str()) {
                config.config_center_backend = parsed;
            }
        }
        if let Ok(raw) = std::env::var("UPDATES_SEQ_QUEUE_BACKEND") {
            if let Some(parsed) = parse_seq_queue_backend(raw.as_str()) {
                config.seq_queue_backend = parsed;
            }
        }

        // ---- PTS / QTS 限制 ----
        if let Some(v) = env_i64("UPDATES_MAX_PTS_GAP") {
            config.max_pts_gap = v;
        }
        if let Some(v) = env_i32("UPDATES_MAX_DATE_AGE_DAYS") {
            config.max_date_age_days = v;
        }
        if let Some(v) = env_i64("UPDATES_MAX_CHANNEL_PTS_GAP") {
            config.max_channel_pts_gap = v;
        }
        if let Some(v) = env_i32("UPDATES_PTS_RETENTION_DAYS") {
            config.pts_retention_days = v;
        }
        if let Some(v) = env_i64("UPDATES_MAX_PTS_MESSAGES_PER_USER") {
            config.max_pts_messages_per_user = v;
        }
        if let Some(v) = env_i64("UPDATES_MAX_SEQ_MESSAGES") {
            config.max_seq_messages = v;
        }
        if let Some(v) = env_i32("UPDATES_SEQ_CACHE_TTL_HOURS") {
            config.seq_cache_ttl_hours = v;
        }
        if let Some(v) = env_i64("UPDATES_MAX_QTS_MESSAGES") {
            config.max_qts_messages = v;
        }
        if let Some(v) = env_i32("UPDATES_MAX_EDIT_HISTORY") {
            config.max_edit_history = v;
        }
        if let Some(v) = env_i32("UPDATES_GET_DIFFERENCE_PAGE_SIZE") {
            config.get_difference_page_size = v;
        }

        // ---- 频道保留 ----
        if let Some(v) = env_i32("UPDATES_ACTIVE_CHANNEL_DAYS") {
            config.active_channel_days = v;
        }
        if let Some(v) = env_i64("UPDATES_ACTIVE_CHANNEL_MESSAGE_LIMIT") {
            config.active_channel_message_limit = v;
        }
        if let Some(v) = env_i32("UPDATES_INACTIVE_CHANNEL_DAYS") {
            config.inactive_channel_days = v;
        }
        if let Some(v) = env_i64("UPDATES_INACTIVE_CHANNEL_MESSAGE_LIMIT") {
            config.inactive_channel_message_limit = v;
        }

        // ---- 清理 / 运维 ----
        if let Some(v) = env_i32("UPDATES_CLEANUP_SCAN_INTERVAL_MINUTES") {
            config.cleanup_scan_interval_minutes = v;
        }
        if let Some(v) = env_i32("UPDATES_CLEANUP_BATCH_SIZE") {
            config.cleanup_batch_size = v;
        }
        if let Some(v) = env_i32("UPDATES_CLEANUP_TASK_RETRY_LIMIT") {
            config.cleanup_task_retry_limit = v;
        }
        if let Some(v) = env_i32("UPDATES_CLEANUP_TASK_TIMEOUT_SECONDS") {
            config.cleanup_task_timeout_seconds = v;
        }
        if let Some(v) = env_i32("UPDATES_CLEANUP_POLL_INTERVAL_SECONDS") {
            config.cleanup_poll_interval_seconds = v;
        }
        if let Some(v) = env_i32("UPDATES_FAILED_TASK_RETENTION_DAYS") {
            config.failed_task_retention_days = v;
        }
        if let Some(v) = env_bool("UPDATES_CLEANUP_ENABLED") {
            config.cleanup_enabled = v;
        }

        // ---- 推送 / 设备 ----
        if let Some(v) = env_i32("UPDATES_MAX_PUSH_RETRIES") {
            config.max_push_retries = v;
        }
        if let Some(v) = env_i32("UPDATES_STATE_PERSIST_INTERVAL_SECONDS") {
            config.state_persist_interval_seconds = v;
        }
        if let Some(v) = env_i32("UPDATES_DEVICE_AUTO_LOGOUT_DAYS") {
            config.device_auto_logout_days = v;
        }

        // ---- 集群 / 基础设施 ----
        if let Some(v) = env_usize("UPDATES_CLUSTER_TOTAL_SHARDS") {
            config.cluster_total_shards = v.max(1);
        }
        if let Some(v) = im_protocol::server::configured_cluster_node_label()
            .and_then(|label| label.trim().parse().ok())
        {
            config.cluster_node_id = v;
        }
        if let Some(v) = env_i32("UPDATES_FAILOVER_TIMEOUT_SECONDS") {
            config.failover_timeout_seconds = v;
        }
        if let Some(v) = env_i32("UPDATES_REPLICATION_FACTOR") {
            config.replication_factor = v;
        }
        if let Some(v) = env_i32("UPDATES_HEARTBEAT_INTERVAL_SECONDS") {
            config.heartbeat_interval_seconds = v;
        }
        if let Some(v) = env_i32("UPDATES_HEARTBEAT_TIMEOUT_MULTIPLIER") {
            config.heartbeat_timeout_multiplier = v;
        }
        if let Some(v) = env_i32("UPDATES_WAL_RETRY_INTERVAL_SECONDS") {
            config.wal_retry_interval_seconds = v;
        }

        // ---- 超级群 ----
        if let Some(v) = env_i32("UPDATES_SUPERGROUP_REALTIME_THRESHOLD") {
            config.supergroup_realtime_threshold = v;
        }
        if let Some(v) = env_i32("UPDATES_SUPERGROUP_CACHE_TTL_SECONDS") {
            config.supergroup_cache_ttl_seconds = v;
        }

        // ---- 消费者 ----
        if let Some(v) = env_usize("UPDATES_CONSUMER_BATCH_SIZE") {
            config.consumer_batch_size = v;
        }
        if let Some(v) = env_u64("UPDATES_CONSUMER_POLL_INTERVAL_MS") {
            config.consumer_poll_interval_ms = v;
        }

        // ---- 事件总线扩展配置 ----
        if let Ok(raw) = std::env::var("EVENT_BUS_FAILURE_POLICY") {
            if let Some(parsed) = parse_event_bus_failure_policy(raw.as_str()) {
                config.event_bus.failure_policy = parsed;
            }
        }
        // Kafka / Redpanda
        if let Some(v) = env_string("EVENT_BUS_KAFKA_BROKERS") {
            config.event_bus.kafka_brokers = Some(v);
        }
        if let Some(v) = env_string("EVENT_BUS_KAFKA_PUSH_TOPIC") {
            config.event_bus.kafka_push_topic = v;
        }
        if let Some(v) = env_string("EVENT_BUS_KAFKA_DEVICE_TOPIC") {
            config.event_bus.kafka_device_topic = v;
        }
        if let Some(v) = env_string("EVENT_BUS_KAFKA_PUSH_CONSUMER_GROUP") {
            config.event_bus.kafka_push_consumer_group = v;
        }
        if let Some(v) = env_string("EVENT_BUS_KAFKA_WRITE_CONSUMER_GROUP") {
            config.event_bus.kafka_write_consumer_group = v;
        }
        if let Some(v) = env_i32("EVENT_BUS_KAFKA_ACKS") {
            config.event_bus.kafka_acks = v;
        }
        if let Some(v) = env_string("EVENT_BUS_KAFKA_COMPRESSION") {
            config.event_bus.kafka_compression = v;
        }
        // RabbitMQ
        if let Some(v) = env_string("EVENT_BUS_RABBITMQ_URL") {
            config.event_bus.rabbitmq_url = Some(v);
        }
        if let Some(v) = env_string("EVENT_BUS_RABBITMQ_EXCHANGE") {
            config.event_bus.rabbitmq_exchange = v;
        }
        if let Some(v) = env_string("EVENT_BUS_RABBITMQ_PUSH_QUEUE_PREFIX") {
            config.event_bus.rabbitmq_push_queue_prefix = v;
        }
        if let Some(v) = env_string("EVENT_BUS_RABBITMQ_WRITE_QUEUE_PREFIX") {
            config.event_bus.rabbitmq_write_queue_prefix = v;
        }
        if let Some(v) = env_string("EVENT_BUS_RABBITMQ_WRITE_ROUTING_KEY") {
            config.event_bus.rabbitmq_write_routing_key = v;
        }
        if let Some(v) = env_bool("EVENT_BUS_RABBITMQ_DURABLE") {
            config.event_bus.rabbitmq_durable = v;
        }
        // NATS
        if let Some(v) = env_string("EVENT_BUS_NATS_URL") {
            config.event_bus.nats_url = Some(v);
        }
        if let Some(v) = env_string("EVENT_BUS_NATS_SUBJECT_PREFIX") {
            config.event_bus.nats_subject_prefix = v;
        }
        if let Some(v) = env_string("EVENT_BUS_NATS_PUSH_QUEUE_GROUP") {
            config.event_bus.nats_push_queue_group = v;
        }
        if let Some(v) = env_string("EVENT_BUS_NATS_WRITE_QUEUE_GROUP") {
            config.event_bus.nats_write_queue_group = v;
        }
        if let Some(v) = env_string("EVENT_BUS_NATS_WRITE_SUBJECT") {
            config.event_bus.nats_write_subject = v;
        }
        if let Some(v) = env_bool("EVENT_BUS_NATS_JETSTREAM") {
            config.event_bus.nats_jetstream = v;
        }
        // Iggy
        if let Some(v) = env_string("EVENT_BUS_IGGY_SERVER_ADDRESS") {
            config.event_bus.iggy_server_address = Some(v);
        }
        if let Some(v) = env_string("EVENT_BUS_IGGY_TRANSPORT") {
            config.event_bus.iggy_transport = v;
        }
        if let Some(v) = env_string("EVENT_BUS_IGGY_STREAM") {
            config.event_bus.iggy_stream = v;
        }
        if let Some(v) = env_string("EVENT_BUS_IGGY_PUSH_TOPIC") {
            config.event_bus.iggy_push_topic = v;
        }
        if let Some(v) = env_string("EVENT_BUS_IGGY_DEVICE_TOPIC") {
            config.event_bus.iggy_device_topic = v;
        }
        if let Some(v) = env_i32("EVENT_BUS_IGGY_PARTITIONS") {
            config.event_bus.iggy_partitions = v;
        }
        if let Some(v) = env_i32("EVENT_BUS_IGGY_PUSH_CONSUMER_GROUP_ID") {
            config.event_bus.iggy_push_consumer_group_id = v;
        }
        if let Some(v) = env_i32("EVENT_BUS_IGGY_WRITE_CONSUMER_GROUP_ID") {
            config.event_bus.iggy_write_consumer_group_id = v;
        }
        // 通用写入 topic
        if let Some(v) = env_string("EVENT_BUS_WRITE_TOPIC") {
            config.event_bus.write_topic = v;
        }
        if let Some(v) = env_i32("EVENT_BUS_WRITE_PARTITIONS") {
            config.event_bus.write_partitions = v;
        }

        config
    }
}

impl EventBusConfig {
    pub fn push_topic(&self) -> &str {
        match self.backend {
            EventBusBackend::Basu => "basu.inprocess",
            EventBusBackend::Kafka => &self.kafka_push_topic,
            EventBusBackend::Nats => &self.nats_subject_prefix,
            EventBusBackend::Iggy => &self.iggy_push_topic,
            EventBusBackend::RabbitMQ => &self.rabbitmq_exchange,
        }
    }

    pub fn device_topic(&self) -> &str {
        match self.backend {
            EventBusBackend::Basu => "basu.inprocess",
            EventBusBackend::Kafka => &self.kafka_device_topic,
            EventBusBackend::Nats => &self.nats_subject_prefix,
            EventBusBackend::Iggy => &self.iggy_device_topic,
            EventBusBackend::RabbitMQ => &self.rabbitmq_exchange,
        }
    }

    pub fn push_consumer_group(&self) -> &str {
        match self.backend {
            EventBusBackend::Basu => "basu.local",
            EventBusBackend::Kafka => &self.kafka_push_consumer_group,
            EventBusBackend::Nats => &self.nats_push_queue_group,
            EventBusBackend::Iggy => "iggy.consumer_group_id",
            EventBusBackend::RabbitMQ => &self.rabbitmq_push_queue_prefix,
        }
    }

    pub fn write_consumer_group(&self) -> &str {
        match self.backend {
            EventBusBackend::Basu => "basu.local",
            EventBusBackend::Kafka => &self.kafka_write_consumer_group,
            EventBusBackend::Nats => &self.nats_write_queue_group,
            EventBusBackend::Iggy => "iggy.consumer_group_id",
            EventBusBackend::RabbitMQ => &self.rabbitmq_write_queue_prefix,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    fn env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    struct EnvVarGuard {
        key: &'static str,
        original: Option<String>,
    }

    impl EnvVarGuard {
        fn set(key: &'static str, value: Option<&str>) -> Self {
            let original = std::env::var(key).ok();
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
            Self { key, original }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            if let Some(value) = &self.original {
                std::env::set_var(self.key, value);
            } else {
                std::env::remove_var(self.key);
            }
        }
    }

    #[test]
    fn updates_config_from_env_parses_supported_values() {
        let _lock = env_lock().lock().expect("lock poisoned");
        let _storage = EnvVarGuard::set("UPDATES_STORAGE_BACKEND", Some("fjall"));
        let _counter_mode = EnvVarGuard::set("UPDATES_COUNTER_MODE", Some("cached-counter"));
        let _counter_cache = EnvVarGuard::set("UPDATES_COUNTER_CACHE_BACKEND", Some("REDIS"));
        let _event_bus = EnvVarGuard::set("UPDATES_EVENT_BUS_BACKEND", Some("Kafka"));
        let _seq_queue = EnvVarGuard::set("UPDATES_REDIS_SEQ_QUEUE_ENABLED", Some("1"));
        let _async_write = EnvVarGuard::set("UPDATES_ASYNC_WRITE_ENABLED", Some("true"));

        let config = UpdatesConfig::from_env();
        assert_eq!(config.storage_backend, UpdatesStorageBackend::Fjall);
        assert_eq!(config.counter_mode, CounterMode::CachedCounter);
        assert_eq!(config.counter_cache_backend, CounterCacheBackend::Redis);
        assert_eq!(config.event_bus.backend, EventBusBackend::Kafka);
        assert!(config.redis_seq_queue_enabled);
        assert!(config.async_write_enabled);
    }

    #[test]
    fn updates_config_from_env_falls_back_on_invalid_values() {
        let _lock = env_lock().lock().expect("lock poisoned");
        let _storage = EnvVarGuard::set("UPDATES_STORAGE_BACKEND", Some("not-a-backend"));
        let _counter_mode = EnvVarGuard::set("UPDATES_COUNTER_MODE", Some("bad-mode"));
        let _counter_cache = EnvVarGuard::set("UPDATES_COUNTER_CACHE_BACKEND", Some("bad-cache"));
        let _event_bus = EnvVarGuard::set("UPDATES_EVENT_BUS_BACKEND", Some("bad-bus"));
        let _seq_queue = EnvVarGuard::set("UPDATES_REDIS_SEQ_QUEUE_ENABLED", Some("bad-bool"));
        let _async_write = EnvVarGuard::set("UPDATES_ASYNC_WRITE_ENABLED", Some("bad-bool"));

        let config = UpdatesConfig::from_env();
        assert_eq!(config, UpdatesConfig::default());
    }

    #[test]
    fn startup_diagnostic_warns_when_cluster_uses_process_local_basu() {
        let config = UpdatesConfig {
            cluster_total_shards: 2,
            event_bus: EventBusConfig {
                backend: EventBusBackend::Basu,
                ..EventBusConfig::default()
            },
            ..UpdatesConfig::default()
        };

        let diagnostic = config.startup_diagnostic();
        assert_eq!(diagnostic.event_bus_backend, EventBusBackend::Basu);
        assert!(!diagnostic.cross_node_online_push_available);
        assert_eq!(diagnostic.push_topic, "basu.inprocess");
        assert_eq!(diagnostic.push_consumer_group, "basu.local");
        assert!(diagnostic
            .warning
            .as_deref()
            .unwrap_or_default()
            .contains("cross-node online push is unavailable"));
    }

    #[test]
    fn startup_diagnostic_reports_shared_mq_topics_without_warning() {
        let config = UpdatesConfig {
            cluster_total_shards: 8,
            event_bus: EventBusConfig {
                backend: EventBusBackend::Kafka,
                kafka_push_topic: "updates.push.prod".to_string(),
                kafka_device_topic: "updates.device.prod".to_string(),
                kafka_push_consumer_group: "push-node-a".to_string(),
                kafka_write_consumer_group: "writer-node-a".to_string(),
                write_topic: "updates.write.prod".to_string(),
                ..EventBusConfig::default()
            },
            ..UpdatesConfig::default()
        };

        let diagnostic = config.startup_diagnostic();
        assert_eq!(diagnostic.event_bus_backend, EventBusBackend::Kafka);
        assert!(diagnostic.cross_node_online_push_available);
        assert_eq!(diagnostic.push_topic, "updates.push.prod");
        assert_eq!(diagnostic.device_topic, "updates.device.prod");
        assert_eq!(diagnostic.push_consumer_group, "push-node-a");
        assert_eq!(diagnostic.write_consumer_group, "writer-node-a");
        assert!(diagnostic.warning.is_none());
    }
}
