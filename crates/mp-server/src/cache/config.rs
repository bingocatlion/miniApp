//! Redis 配置管理模块
//!
//! 支持从配置文件、环境变量加载 Redis 连接配置

use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Redis 部署模式
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum RedisMode {
    /// 单节点模式
    Standalone,

    /// 哨兵模式
    Sentinel(SentinelConfig),

    /// 集群模式
    Cluster,
}

impl Default for RedisMode {
    fn default() -> Self {
        Self::Standalone
    }
}

/// 哨兵模式配置
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SentinelConfig {
    /// 主节点名称
    pub master_name: String,

    /// 哨兵节点列表
    pub sentinel_nodes: Vec<String>,

    /// 是否支持读写分离（从从节点读取）
    #[serde(default)]
    pub read_from_replicas: bool,
}

impl Default for SentinelConfig {
    fn default() -> Self {
        Self {
            master_name: "mymaster".to_string(),
            sentinel_nodes: vec!["127.0.0.1:26379".to_string()],
            read_from_replicas: false,
        }
    }
}

/// 连接池配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoolConfig {
    /// 最大连接数
    #[serde(default = "default_max_size")]
    pub max_size: u32,

    /// 最小空闲连接数
    #[serde(default = "default_min_idle")]
    pub min_idle: u32,

    /// 获取连接超时时间（秒）
    #[serde(default = "default_acquire_timeout")]
    pub acquire_timeout_secs: u64,

    /// 空闲连接超时时间（秒）
    #[serde(default = "default_idle_timeout")]
    pub idle_timeout_secs: u64,

    /// 连接最大生命周期（秒）
    #[serde(default = "default_max_lifetime")]
    pub max_lifetime_secs: u64,
}

fn default_max_size() -> u32 {
    10
}
fn default_min_idle() -> u32 {
    2
}
fn default_acquire_timeout() -> u64 {
    30
}
fn default_idle_timeout() -> u64 {
    600
}
fn default_max_lifetime() -> u64 {
    1800
}

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            max_size: default_max_size(),
            min_idle: default_min_idle(),
            acquire_timeout_secs: default_acquire_timeout(),
            idle_timeout_secs: default_idle_timeout(),
            max_lifetime_secs: default_max_lifetime(),
        }
    }
}

impl PoolConfig {
    /// 获取获取连接超时时间
    pub fn acquire_timeout(&self) -> Duration {
        Duration::from_secs(self.acquire_timeout_secs)
    }

    /// 获取空闲连接超时时间
    pub fn idle_timeout(&self) -> Duration {
        Duration::from_secs(self.idle_timeout_secs)
    }

    /// 获取连接最大生命周期
    pub fn max_lifetime(&self) -> Duration {
        Duration::from_secs(self.max_lifetime_secs)
    }
}

/// 重试配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetryConfig {
    /// 最大重试次数
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,

    /// 初始重试延迟（毫秒）
    #[serde(default = "default_initial_delay_ms")]
    pub initial_delay_ms: u64,

    /// 最大重试延迟（毫秒）
    #[serde(default = "default_max_delay_ms")]
    pub max_delay_ms: u64,

    /// 延迟倍数
    #[serde(default = "default_multiplier")]
    pub multiplier: f64,
}

fn default_max_retries() -> u32 {
    3
}
fn default_initial_delay_ms() -> u64 {
    100
}
fn default_max_delay_ms() -> u64 {
    5000
}
fn default_multiplier() -> f64 {
    2.0
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            max_retries: default_max_retries(),
            initial_delay_ms: default_initial_delay_ms(),
            max_delay_ms: default_max_delay_ms(),
            multiplier: default_multiplier(),
        }
    }
}

impl RetryConfig {
    /// 计算第 n 次重试的延迟时间
    pub fn delay_for_attempt(&self, attempt: u32) -> Duration {
        let delay = self.initial_delay_ms as f64 * self.multiplier.powi(attempt as i32);
        let delay = delay.min(self.max_delay_ms as f64) as u64;
        Duration::from_millis(delay)
    }
}

/// Redis 配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedisConfig {
    /// 是否启用 Redis 缓存
    #[serde(default = "default_enabled")]
    pub enabled: bool,

    /// 部署模式
    #[serde(default)]
    pub mode: RedisMode,

    /// 节点地址列表
    /// - 单节点模式：单个地址，如 "redis://127.0.0.1:6379"
    /// - 集群模式：多个节点地址
    #[serde(default = "default_nodes")]
    pub nodes: Vec<String>,

    /// 认证密码
    pub password: Option<String>,

    /// 默认数据库索引（仅单节点和哨兵模式有效）
    #[serde(default)]
    pub database: u8,

    /// 连接超时时间（秒）
    #[serde(default = "default_connection_timeout")]
    pub connection_timeout_secs: u64,

    /// 命令超时时间（秒）
    #[serde(default = "default_command_timeout")]
    pub command_timeout_secs: u64,

    /// 断路器打开后允许半开探测的间隔（毫秒）
    #[serde(default = "default_circuit_probe_interval_ms")]
    pub circuit_probe_interval_ms: u64,

    /// 连接池配置
    #[serde(default)]
    pub pool: PoolConfig,

    /// 重试配置
    #[serde(default)]
    pub retry: RetryConfig,

    /// 是否启用 TLS
    #[serde(default)]
    pub tls_enabled: bool,

    /// 键前缀（用于隔离不同应用的缓存）
    pub key_prefix: Option<String>,
}

fn default_enabled() -> bool {
    false
}
fn default_nodes() -> Vec<String> {
    vec!["redis://127.0.0.1:6379".to_string()]
}
fn default_connection_timeout() -> u64 {
    5
}
fn default_command_timeout() -> u64 {
    10
}
fn default_circuit_probe_interval_ms() -> u64 {
    5000
}

impl Default for RedisConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: RedisMode::default(),
            nodes: default_nodes(),
            password: None,
            database: 0,
            connection_timeout_secs: default_connection_timeout(),
            command_timeout_secs: default_command_timeout(),
            circuit_probe_interval_ms: default_circuit_probe_interval_ms(),
            pool: PoolConfig::default(),
            retry: RetryConfig::default(),
            tls_enabled: false,
            key_prefix: None,
        }
    }
}

impl RedisConfig {
    /// 创建单节点模式配置
    pub fn standalone(url: impl Into<String>) -> Self {
        Self {
            enabled: true,
            mode: RedisMode::Standalone,
            nodes: vec![url.into()],
            ..Default::default()
        }
    }

    /// 创建哨兵模式配置
    pub fn sentinel(master_name: impl Into<String>, sentinel_nodes: Vec<String>) -> Self {
        Self {
            enabled: true,
            mode: RedisMode::Sentinel(SentinelConfig {
                master_name: master_name.into(),
                sentinel_nodes,
                read_from_replicas: false,
            }),
            ..Default::default()
        }
    }

    /// 创建集群模式配置
    pub fn cluster(nodes: Vec<String>) -> Self {
        Self {
            enabled: true,
            mode: RedisMode::Cluster,
            nodes,
            ..Default::default()
        }
    }

    /// 从环境变量加载配置
    pub fn from_env() -> Result<Self, crate::cache::CacheError> {
        use std::env;

        let enabled = env::var("REDIS_ENABLED")
            .map(|v| v.parse().unwrap_or(false))
            .unwrap_or(false);

        if !enabled {
            return Ok(Self::default());
        }

        let mode_str = env::var("REDIS_MODE").unwrap_or_else(|_| "standalone".to_string());
        let nodes: Vec<String> = env::var("REDIS_NODES")
            .unwrap_or_else(|_| "redis://127.0.0.1:6379".to_string())
            .split(',')
            .map(|s| s.trim().to_string())
            .collect();

        let mode = match mode_str.to_lowercase().as_str() {
            "standalone" => RedisMode::Standalone,
            "sentinel" => {
                let master_name =
                    env::var("REDIS_SENTINEL_MASTER").unwrap_or_else(|_| "mymaster".to_string());
                let sentinel_nodes: Vec<String> = env::var("REDIS_SENTINEL_NODES")
                    .unwrap_or_else(|_| "127.0.0.1:26379".to_string())
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .collect();
                let read_from_replicas = env::var("REDIS_READ_FROM_REPLICAS")
                    .map(|v| v.parse().unwrap_or(false))
                    .unwrap_or(false);

                RedisMode::Sentinel(SentinelConfig {
                    master_name,
                    sentinel_nodes,
                    read_from_replicas,
                })
            }
            "cluster" => RedisMode::Cluster,
            _ => RedisMode::Standalone,
        };

        let password = env::var("REDIS_PASSWORD").ok();
        let database = env::var("REDIS_DATABASE")
            .map(|v| v.parse().unwrap_or(0))
            .unwrap_or(0);
        let connection_timeout = env::var("REDIS_CONNECTION_TIMEOUT")
            .map(|v| v.parse().unwrap_or(5))
            .unwrap_or(5);
        let key_prefix = env::var("REDIS_KEY_PREFIX").ok();

        Ok(Self {
            enabled,
            mode,
            nodes,
            password,
            database,
            connection_timeout_secs: connection_timeout,
            key_prefix,
            ..Default::default()
        })
    }

    /// 获取连接超时时间
    pub fn connection_timeout(&self) -> Duration {
        Duration::from_secs(self.connection_timeout_secs)
    }

    /// 获取命令超时时间
    pub fn command_timeout(&self) -> Duration {
        Duration::from_secs(self.command_timeout_secs)
    }

    /// 获取带前缀的键
    pub fn prefixed_key(&self, key: &str) -> String {
        match &self.key_prefix {
            Some(prefix) => format!("{}:{}", prefix, key),
            None => key.to_string(),
        }
    }

    /// 检查配置是否有效
    pub fn validate(&self) -> Result<(), crate::cache::CacheError> {
        if !self.enabled {
            return Ok(());
        }

        if self.nodes.is_empty() {
            return Err(crate::cache::CacheError::Configuration(
                "At least one Redis node must be configured".to_string(),
            ));
        }

        match &self.mode {
            RedisMode::Sentinel(sentinel_config) => {
                if sentinel_config.sentinel_nodes.is_empty() {
                    return Err(crate::cache::CacheError::Configuration(
                        "At least one sentinel node must be configured".to_string(),
                    ));
                }
                if sentinel_config.master_name.is_empty() {
                    return Err(crate::cache::CacheError::Configuration(
                        "Sentinel master name must be specified".to_string(),
                    ));
                }
            }
            RedisMode::Cluster => {
                if self.nodes.len() < 3 {
                    log::warn!("Redis cluster typically requires at least 3 nodes");
                }
            }
            RedisMode::Standalone => {}
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config() {
        let config = RedisConfig::default();
        assert!(!config.enabled);
        assert_eq!(config.mode, RedisMode::Standalone);
        assert_eq!(config.nodes.len(), 1);
    }

    #[test]
    fn test_standalone_config() {
        let config = RedisConfig::standalone("redis://localhost:6379");
        assert!(config.enabled);
        assert_eq!(config.mode, RedisMode::Standalone);
    }

    #[test]
    fn test_cluster_config() {
        let nodes = vec![
            "redis://node1:6379".to_string(),
            "redis://node2:6379".to_string(),
            "redis://node3:6379".to_string(),
        ];
        let config = RedisConfig::cluster(nodes.clone());
        assert!(config.enabled);
        assert_eq!(config.mode, RedisMode::Cluster);
        assert_eq!(config.nodes, nodes);
    }

    #[test]
    fn test_retry_delay() {
        let retry = RetryConfig::default();
        let delay0 = retry.delay_for_attempt(0);
        let delay1 = retry.delay_for_attempt(1);
        let delay2 = retry.delay_for_attempt(2);

        assert_eq!(delay0.as_millis(), 100);
        assert_eq!(delay1.as_millis(), 200);
        assert_eq!(delay2.as_millis(), 400);
    }

    #[test]
    fn test_prefixed_key() {
        let mut config = RedisConfig::default();
        config.key_prefix = Some("myapp".to_string());

        assert_eq!(config.prefixed_key("user:1"), "myapp:user:1");
    }
}
