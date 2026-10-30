//! 消息队列配置模块
//!
//! 提供统一的配置结构和构建器模式。

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

/// 消息队列后端类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MqBackend {
    /// Basu - 进程内内存消息总线（单机模式）
    Basu,
    /// Fluvio - 流处理消息队列
    #[default]
    Fluvio,
    /// Iggy - 高性能持久化消息队列
    Iggy,
    /// RobustMQ - 轻量级消息队列
    RobustMQ,
    /// Kafka - 分布式流处理平台
    Kafka,
    /// Redpanda - 兼容 Kafka 的高性能流平台
    Redpanda,
    /// NATS - 云原生消息系统
    Nats,
}

impl std::fmt::Display for MqBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MqBackend::Basu => write!(f, "basu"),
            MqBackend::Fluvio => write!(f, "fluvio"),
            MqBackend::Iggy => write!(f, "iggy"),
            MqBackend::RobustMQ => write!(f, "robustmq"),
            MqBackend::Kafka => write!(f, "kafka"),
            MqBackend::Redpanda => write!(f, "redpanda"),
            MqBackend::Nats => write!(f, "nats"),
        }
    }
}

/// TLS 配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlsConfig {
    /// 是否启用 TLS
    #[serde(default)]
    pub enabled: bool,

    /// CA 证书路径
    pub ca_cert_path: Option<PathBuf>,

    /// 客户端证书路径
    pub client_cert_path: Option<PathBuf>,

    /// 客户端密钥路径
    pub client_key_path: Option<PathBuf>,

    /// 是否验证服务器证书
    #[serde(default = "default_true")]
    pub verify_server: bool,

    /// 服务器域名（用于证书验证）
    pub domain_name: Option<String>,
}

impl Default for TlsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            ca_cert_path: None,
            client_cert_path: None,
            client_key_path: None,
            verify_server: true,
            domain_name: None,
        }
    }
}

/// 重试配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetryConfig {
    /// 是否启用重试
    #[serde(default = "default_true")]
    pub enabled: bool,

    /// 最大重试次数
    #[serde(default = "default_max_retries")]
    pub max_attempts: u32,

    /// 初始退避时间（毫秒）
    #[serde(default = "default_initial_backoff_ms")]
    pub initial_backoff_ms: u64,

    /// 最大退避时间（毫秒）
    #[serde(default = "default_max_backoff_ms")]
    pub max_backoff_ms: u64,

    /// 退避乘数
    #[serde(default = "default_backoff_multiplier")]
    pub backoff_multiplier: f64,

    /// 抖动因子 (0.0-1.0)
    #[serde(default = "default_jitter")]
    pub jitter: f64,
}

fn default_max_retries() -> u32 {
    3
}
fn default_initial_backoff_ms() -> u64 {
    100
}
fn default_max_backoff_ms() -> u64 {
    30000
}
fn default_backoff_multiplier() -> f64 {
    2.0
}
fn default_jitter() -> f64 {
    0.1
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_attempts: default_max_retries(),
            initial_backoff_ms: default_initial_backoff_ms(),
            max_backoff_ms: default_max_backoff_ms(),
            backoff_multiplier: default_backoff_multiplier(),
            jitter: default_jitter(),
        }
    }
}

impl RetryConfig {
    /// 获取初始退避时间
    pub fn initial_backoff(&self) -> Duration {
        Duration::from_millis(self.initial_backoff_ms)
    }

    /// 获取最大退避时间
    pub fn max_backoff(&self) -> Duration {
        Duration::from_millis(self.max_backoff_ms)
    }
}

/// 连接池配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoolConfig {
    /// 最小连接数
    #[serde(default = "default_min_connections")]
    pub min_connections: u32,

    /// 最大连接数
    #[serde(default = "default_max_connections")]
    pub max_connections: u32,

    /// 连接超时时间（毫秒）
    #[serde(default = "default_connection_timeout_ms")]
    pub connection_timeout_ms: u64,

    /// 空闲超时时间（毫秒）
    #[serde(default = "default_idle_timeout_ms")]
    pub idle_timeout_ms: u64,

    /// 最大生命周期（毫秒）
    #[serde(default = "default_max_lifetime_ms")]
    pub max_lifetime_ms: u64,
}

fn default_min_connections() -> u32 {
    1
}
fn default_max_connections() -> u32 {
    10
}
fn default_connection_timeout_ms() -> u64 {
    5000
}
fn default_idle_timeout_ms() -> u64 {
    600000
} // 10分钟
fn default_max_lifetime_ms() -> u64 {
    1800000
} // 30分钟

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            min_connections: default_min_connections(),
            max_connections: default_max_connections(),
            connection_timeout_ms: default_connection_timeout_ms(),
            idle_timeout_ms: default_idle_timeout_ms(),
            max_lifetime_ms: default_max_lifetime_ms(),
        }
    }
}

impl PoolConfig {
    /// 获取连接超时时间
    pub fn connection_timeout(&self) -> Duration {
        Duration::from_millis(self.connection_timeout_ms)
    }

    /// 获取空闲超时时间
    pub fn idle_timeout(&self) -> Duration {
        Duration::from_millis(self.idle_timeout_ms)
    }

    /// 获取最大生命周期
    pub fn max_lifetime(&self) -> Duration {
        Duration::from_millis(self.max_lifetime_ms)
    }
}

/// Fluvio 特定配置
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FluvioConfig {
    /// 分区数量
    #[serde(default = "default_partitions")]
    pub partitions: i32,

    /// 副本因子
    #[serde(default = "default_replication_factor")]
    pub replication_factor: i32,

    /// 是否忽略已存在的主题
    #[serde(default = "default_true")]
    pub ignore_topic_exists: bool,

    /// 消费者组 ID
    pub consumer_group: Option<String>,

    /// 是否从开始消费
    #[serde(default)]
    pub consume_from_beginning: bool,

    /// 批量大小
    #[serde(default = "default_batch_size")]
    pub batch_size: usize,

    /// 刷新间隔（毫秒）
    #[serde(default = "default_flush_interval_ms")]
    pub flush_interval_ms: u64,
}

fn default_partitions() -> i32 {
    1
}
fn default_partitions_u32() -> u32 {
    1
}
fn default_replication_factor() -> i32 {
    1
}
fn default_batch_size() -> usize {
    100
}
fn default_flush_interval_ms() -> u64 {
    1000
}

/// Iggy 特定配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IggyConfig {
    /// 流 ID
    #[serde(default = "default_stream_id")]
    pub stream_id: u32,

    /// 流名称
    #[serde(default = "default_stream_name")]
    pub stream_name: String,

    /// 主题 ID
    #[serde(default = "default_topic_id")]
    pub topic_id: u32,

    /// 分区数量
    #[serde(default = "default_partitions_u32")]
    pub partition_count: u32,

    /// 分区 ID
    #[serde(default)]
    pub partition_id: u32,

    /// 消费者组 ID
    pub consumer_group_id: Option<u32>,

    /// 消费者 ID
    pub consumer_id: Option<u32>,

    /// 是否自动创建流
    #[serde(default = "default_true")]
    pub auto_create_stream: bool,

    /// 是否自动创建主题
    #[serde(default = "default_true")]
    pub auto_create_topic: bool,

    /// 消息过期时间（秒）
    pub message_expiry_seconds: Option<u32>,

    /// 最大主题大小（字节）
    pub max_topic_size_bytes: Option<u64>,
}

fn default_stream_id() -> u32 {
    1
}
fn default_stream_name() -> String {
    "default".to_string()
}
fn default_topic_id() -> u32 {
    1
}

impl Default for IggyConfig {
    fn default() -> Self {
        Self {
            stream_id: default_stream_id(),
            stream_name: default_stream_name(),
            topic_id: default_topic_id(),
            partition_count: 1,
            partition_id: 0,
            consumer_group_id: None,
            consumer_id: None,
            auto_create_stream: true,
            auto_create_topic: true,
            message_expiry_seconds: None,
            max_topic_size_bytes: None,
        }
    }
}

/// RobustMQ 特定配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RobustMqConfig {
    /// 队列名称
    #[serde(default = "default_queue_name")]
    pub queue_name: String,

    /// 是否持久化
    #[serde(default = "default_true")]
    pub durable: bool,

    /// 是否排他
    #[serde(default)]
    pub exclusive: bool,

    /// 是否自动删除
    #[serde(default)]
    pub auto_delete: bool,

    /// 预取数量
    #[serde(default = "default_prefetch_count")]
    pub prefetch_count: u16,

    /// 是否自动确认
    #[serde(default)]
    pub auto_ack: bool,

    /// 消息 TTL（毫秒）
    pub message_ttl_ms: Option<u64>,

    /// 队列最大长度
    pub max_length: Option<u32>,

    /// 死信交换机
    pub dead_letter_exchange: Option<String>,
}

fn default_queue_name() -> String {
    "default".to_string()
}
fn default_prefetch_count() -> u16 {
    10
}

impl Default for RobustMqConfig {
    fn default() -> Self {
        Self {
            queue_name: default_queue_name(),
            durable: true,
            exclusive: false,
            auto_delete: false,
            prefetch_count: default_prefetch_count(),
            auto_ack: false,
            message_ttl_ms: None,
            max_length: None,
            dead_letter_exchange: None,
        }
    }
}

/// Kafka 特定配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KafkaConfig {
    /// 安全协议 (plaintext, ssl, sasl_plaintext, sasl_ssl)
    #[serde(default = "default_security_protocol")]
    pub security_protocol: String,

    /// SASL 机制 (PLAIN, SCRAM-SHA-256, etc)
    pub sasl_mechanism: Option<String>,

    /// 消费者组 ID (如果未设置，将使用随机或默认值)
    pub group_id: Option<String>,

    /// 确认模式 (all, 0, 1)
    #[serde(default = "default_acks")]
    pub acks: String,

    /// 压缩类型 (none, gzip, snappy, lz4, zstd)
    #[serde(default = "default_compression")]
    pub compression: String,
}

fn default_security_protocol() -> String {
    "plaintext".to_string()
}
fn default_acks() -> String {
    "all".to_string()
}
fn default_compression() -> String {
    "none".to_string()
}

impl Default for KafkaConfig {
    fn default() -> Self {
        Self {
            security_protocol: default_security_protocol(),
            sasl_mechanism: None,
            group_id: None,
            acks: default_acks(),
            compression: default_compression(),
        }
    }
}

/// Redpanda 特定配置 (通常与 Kafka 兼容)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedpandaConfig {
    /// 消费者组 ID
    pub group_id: Option<String>,

    /// 压缩类型
    #[serde(default = "default_compression")]
    pub compression: String,
}

impl Default for RedpandaConfig {
    fn default() -> Self {
        Self {
            group_id: None,
            compression: default_compression(),
        }
    }
}

/// NATS 特定配置
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NatsConfig {
    /// Subject 前缀
    pub subject_prefix: Option<String>,

    /// 是否使用 JetStream
    #[serde(default = "default_true")]
    pub use_jetstream: bool,

    /// Token 认证
    pub token: Option<String>,

    /// Credentials 文件路径 (.creds)
    pub creds_file: Option<PathBuf>,
}

fn default_true() -> bool {
    true
}

/// 消息队列主配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MqConfig {
    /// 消息队列后端类型
    pub backend: MqBackend,

    /// 连接端点（host:port）
    pub endpoint: String,

    /// 用户名
    pub username: Option<String>,

    /// 密码
    pub password: Option<String>,

    /// 默认主题
    pub default_topic: Option<String>,

    /// 客户端 ID
    pub client_id: Option<String>,

    /// 连接超时时间（毫秒）
    #[serde(default = "default_connect_timeout_ms")]
    pub connect_timeout_ms: u64,

    /// 请求超时时间（毫秒）
    #[serde(default = "default_request_timeout_ms")]
    pub request_timeout_ms: u64,

    /// 是否启用指标
    #[serde(default = "default_true")]
    pub enable_metrics: bool,

    /// 是否启用健康检查
    #[serde(default = "default_true")]
    pub enable_health_check: bool,

    /// TLS 配置
    #[serde(default)]
    pub tls: TlsConfig,

    /// 重试配置
    #[serde(default)]
    pub retry: RetryConfig,

    /// 连接池配置
    #[serde(default)]
    pub pool: PoolConfig,

    /// Fluvio 特定配置
    #[serde(default)]
    pub fluvio: FluvioConfig,

    /// Iggy 特定配置
    #[serde(default)]
    pub iggy: IggyConfig,

    /// RobustMQ 特定配置
    #[serde(default)]
    pub robustmq: RobustMqConfig,

    /// Kafka 特定配置
    #[serde(default)]
    pub kafka: KafkaConfig,

    /// Redpanda 特定配置
    #[serde(default)]
    pub redpanda: RedpandaConfig,

    /// NATS 特定配置
    #[serde(default)]
    pub nats: NatsConfig,
}

fn default_connect_timeout_ms() -> u64 {
    10000
}
fn default_request_timeout_ms() -> u64 {
    30000
}

impl Default for MqConfig {
    fn default() -> Self {
        Self {
            backend: MqBackend::default(),
            endpoint: "localhost:9003".to_string(),
            username: None,
            password: None,
            default_topic: None,
            client_id: None,
            connect_timeout_ms: default_connect_timeout_ms(),
            request_timeout_ms: default_request_timeout_ms(),
            enable_metrics: true,
            enable_health_check: true,
            tls: TlsConfig::default(),
            retry: RetryConfig::default(),
            pool: PoolConfig::default(),
            fluvio: FluvioConfig::default(),
            iggy: IggyConfig::default(),
            robustmq: RobustMqConfig::default(),
            kafka: KafkaConfig::default(),
            redpanda: RedpandaConfig::default(),
            nats: NatsConfig::default(),
        }
    }
}

impl MqConfig {
    /// 创建配置构建器
    pub fn builder() -> MqConfigBuilder {
        MqConfigBuilder::default()
    }

    /// 获取连接超时时间
    pub fn connect_timeout(&self) -> Duration {
        Duration::from_millis(self.connect_timeout_ms)
    }

    /// 获取请求超时时间
    pub fn request_timeout(&self) -> Duration {
        Duration::from_millis(self.request_timeout_ms)
    }

    /// 从配置文件加载
    pub fn from_file(path: impl AsRef<std::path::Path>) -> Result<Self, std::io::Error> {
        let content = std::fs::read_to_string(path)?;
        toml::from_str(&content)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))
    }

    /// 从环境变量加载
    pub fn from_env() -> Result<Self, config::ConfigError> {
        use config::{Config, Environment};

        Config::builder()
            .add_source(Environment::with_prefix("MQ").separator("__"))
            .build()?
            .try_deserialize()
    }

    /// 验证配置
    pub fn validate(&self) -> Result<(), String> {
        if self.endpoint.is_empty() {
            return Err("endpoint cannot be empty".to_string());
        }

        if self.pool.min_connections > self.pool.max_connections {
            return Err("min_connections cannot be greater than max_connections".to_string());
        }

        if self.retry.max_attempts == 0 {
            return Err("max_attempts must be greater than 0".to_string());
        }

        if self.retry.jitter < 0.0 || self.retry.jitter > 1.0 {
            return Err("jitter must be between 0.0 and 1.0".to_string());
        }

        Ok(())
    }
}

/// 配置构建器
#[derive(Default)]
pub struct MqConfigBuilder {
    config: MqConfig,
}

impl MqConfigBuilder {
    /// 设置后端类型
    pub fn backend(mut self, backend: MqBackend) -> Self {
        self.config.backend = backend;
        self
    }

    /// 设置端点
    pub fn endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.config.endpoint = endpoint.into();
        self
    }

    /// 设置 Kafka 配置
    pub fn kafka(mut self, kafka: KafkaConfig) -> Self {
        self.config.kafka = kafka;
        self
    }

    /// 设置 Redpanda 配置
    pub fn redpanda(mut self, redpanda: RedpandaConfig) -> Self {
        self.config.redpanda = redpanda;
        self
    }

    /// 设置 NATS 配置
    pub fn nats(mut self, nats: NatsConfig) -> Self {
        self.config.nats = nats;
        self
    }

    /// 设置用户名
    pub fn username(mut self, username: impl Into<String>) -> Self {
        self.config.username = Some(username.into());
        self
    }

    /// 设置密码
    pub fn password(mut self, password: impl Into<String>) -> Self {
        self.config.password = Some(password.into());
        self
    }

    /// 设置默认主题
    pub fn default_topic(mut self, topic: impl Into<String>) -> Self {
        self.config.default_topic = Some(topic.into());
        self
    }

    /// 设置客户端 ID
    pub fn client_id(mut self, id: impl Into<String>) -> Self {
        self.config.client_id = Some(id.into());
        self
    }

    /// 设置连接超时
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.config.connect_timeout_ms = timeout.as_millis() as u64;
        self
    }

    /// 设置请求超时
    pub fn request_timeout(mut self, timeout: Duration) -> Self {
        self.config.request_timeout_ms = timeout.as_millis() as u64;
        self
    }

    /// 设置是否启用指标
    pub fn enable_metrics(mut self, enabled: bool) -> Self {
        self.config.enable_metrics = enabled;
        self
    }

    /// 设置 TLS 配置
    pub fn tls(mut self, tls: TlsConfig) -> Self {
        self.config.tls = tls;
        self
    }

    /// 设置重试配置
    pub fn retry(mut self, retry: RetryConfig) -> Self {
        self.config.retry = retry;
        self
    }

    /// 设置连接池配置
    pub fn pool(mut self, pool: PoolConfig) -> Self {
        self.config.pool = pool;
        self
    }

    /// 设置 Fluvio 配置
    pub fn fluvio(mut self, fluvio: FluvioConfig) -> Self {
        self.config.fluvio = fluvio;
        self
    }

    /// 设置 Iggy 配置
    pub fn iggy(mut self, iggy: IggyConfig) -> Self {
        self.config.iggy = iggy;
        self
    }

    /// 设置 RobustMQ 配置
    pub fn robustmq(mut self, robustmq: RobustMqConfig) -> Self {
        self.config.robustmq = robustmq;
        self
    }

    /// 构建配置
    pub fn build(self) -> Result<MqConfig, String> {
        self.config.validate()?;
        Ok(self.config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_builder() {
        let config = MqConfig::builder()
            .backend(MqBackend::Fluvio)
            .endpoint("localhost:9003")
            .default_topic("test")
            .build()
            .unwrap();

        assert_eq!(config.backend, MqBackend::Fluvio);
        assert_eq!(config.endpoint, "localhost:9003");
        assert_eq!(config.default_topic, Some("test".to_string()));
    }

    #[test]
    fn test_config_validation() {
        let config = MqConfig {
            endpoint: "".to_string(),
            ..Default::default()
        };

        assert!(config.validate().is_err());
    }

    #[test]
    fn test_retry_config() {
        let config = RetryConfig::default();
        assert_eq!(config.max_attempts, 3);
        assert!(config.enabled);
        assert_eq!(config.initial_backoff().as_millis(), 100);
    }
}
