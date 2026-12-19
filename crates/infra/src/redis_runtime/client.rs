//! 统一 Redis 客户端模块
//!
//! 提供工厂模式创建不同模式的 Redis 客户端

use log::{debug, error, info, warn};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, OnceCell, RwLock};
use tokio::time::timeout;

use redis::aio::{ConnectionManager, ConnectionManagerConfig};
use redis::cluster::ClusterClient;
use redis::sentinel::{SentinelClient, SentinelNodeConnectionInfo, SentinelServerType};
use redis::{Client, IntoConnectionInfo};

use super::RedisMetricSink;
use crate::redis_runtime::config::{RedisConfig, RedisMode};
use crate::redis_runtime::connection::UnifiedRedisConnection;
use crate::redis_runtime::error::CacheError;
use crate::redis_runtime::metrics::CacheMetrics;

/// 统一 Redis 客户端
///
/// 支持单节点、哨兵、集群三种模式的统一客户端抽象
///
/// # 示例
///
/// ```rust,ignore
/// use crate::redis_runtime::{UnifiedRedisClient, RedisConfig};
///
/// // 单节点模式
/// let config = RedisConfig::standalone("redis://localhost:6379");
/// let client = UnifiedRedisClient::new(config).await?;
///
/// // 获取连接并执行命令
/// let mut conn = client.get_connection().await?;
/// ```
pub struct UnifiedRedisClient {
    /// 客户端配置
    config: RedisConfig,
    /// 内部客户端实现
    inner: InnerClient,
    /// 缓存指标
    metrics: Arc<CacheMetrics>,
    /// 客户端状态
    state: Arc<RwLock<ClientState>>,
}

/// 内部客户端枚举
enum InnerClient {
    /// 单节点客户端
    Standalone {
        client: Client,
        cache_connection: OnceCell<ConnectionManager>,
    },
    /// 哨兵客户端 (需要 Mutex 因为 get_async_connection 需要 &mut self)
    Sentinel(Mutex<SentinelClient>),
    /// 集群客户端
    Cluster(ClusterClient),
}

/// 客户端状态
#[derive(Debug, Clone, Default)]
struct ClientState {
    /// 是否已初始化
    initialized: bool,
    /// 上次健康检查时间
    last_health_check: Option<std::time::Instant>,
    /// 连续失败次数
    consecutive_failures: u32,
    /// 是否处于断路器打开状态
    circuit_open: bool,
    /// 断路器最近一次打开时间
    circuit_opened_at: Option<std::time::Instant>,
}

impl UnifiedRedisClient {
    /// 创建新的统一 Redis 客户端
    ///
    /// 根据配置自动选择合适的客户端模式
    ///
    /// # 参数
    ///
    /// * `config` - Redis 配置
    ///
    /// # 返回
    ///
    /// 返回统一客户端或错误
    pub async fn new(config: RedisConfig) -> Result<Self, CacheError> {
        let client = Self::new_lazy(config)?;
        client.validate_connection().await?;
        Ok(client)
    }

    /// Builds the selected topology without connecting to Redis.
    pub fn new_lazy(config: RedisConfig) -> Result<Self, CacheError> {
        if !config.enabled {
            return Err(CacheError::NotEnabled);
        }
        let inner = Self::create_inner_client(&config)?;
        Ok(Self {
            config,
            inner,
            metrics: Arc::new(CacheMetrics::new()),
            state: Arc::new(RwLock::new(ClientState::default())),
        })
    }

    /// 创建内部客户端
    fn create_inner_client(config: &RedisConfig) -> Result<InnerClient, CacheError> {
        match &config.mode {
            RedisMode::Standalone => {
                let url = config.nodes.first().ok_or_else(|| {
                    CacheError::Configuration("单节点模式需要至少一个节点地址".to_string())
                })?;

                let client = Client::open(url.as_str())
                    .map_err(|e| CacheError::Connection(e.to_string()))?;

                debug!("Redis standalone client configured");
                Ok(InnerClient::Standalone {
                    client,
                    cache_connection: OnceCell::new(),
                })
            }

            RedisMode::Sentinel(sentinel_config) => {
                if sentinel_config.sentinel_nodes.is_empty() {
                    return Err(CacheError::Configuration(
                        "哨兵模式需要至少一个哨兵节点地址".to_string(),
                    ));
                }

                // 构建连接信息
                let node_conn_info = config.password.as_ref().map(|pwd| {
                    let redis_conn_info = redis::RedisConnectionInfo::default()
                        .set_db(config.database as i64)
                        .set_password(pwd.as_str());

                    let mut info = SentinelNodeConnectionInfo::default()
                        .set_redis_connection_info(redis_conn_info);

                    if config.tls_enabled {
                        info = info.set_tls_mode(redis::TlsMode::Secure);
                    }

                    info
                });

                let client = SentinelClient::build(
                    sentinel_config.sentinel_nodes.clone(),
                    sentinel_config.master_name.clone(),
                    node_conn_info,
                    SentinelServerType::Master,
                )
                .map_err(|e| CacheError::Sentinel(e.to_string()))?;

                info!(
                    "Redis 哨兵客户端已创建: master={}, sentinels={}",
                    sentinel_config.master_name,
                    sentinel_config.sentinel_nodes.len()
                );
                Ok(InnerClient::Sentinel(Mutex::new(client)))
            }

            RedisMode::Cluster => {
                if config.nodes.is_empty() {
                    return Err(CacheError::Configuration(
                        "集群模式需要至少一个集群节点地址".to_string(),
                    ));
                }

                let mut builder = ClusterClient::builder(config.nodes.clone());

                if let Some(ref password) = config.password {
                    builder = builder.password(password.clone());
                }

                let client = builder
                    .build()
                    .map_err(|e| CacheError::Cluster(e.to_string()))?;

                info!("Redis 集群客户端已创建: nodes={}", config.nodes.len());
                Ok(InnerClient::Cluster(client))
            }
        }
    }

    /// 验证连接
    async fn validate_connection(&self) -> Result<(), CacheError> {
        debug!("验证 Redis 连接...");

        let mut conn = self.get_connection_inner().await?;

        match conn.ping().await {
            Ok(true) => {
                info!("Redis 连接验证成功");
                let mut state = self.state.write().await;
                state.initialized = true;
                state.last_health_check = Some(std::time::Instant::now());
                state.consecutive_failures = 0;
                Ok(())
            }
            Ok(false) => Err(CacheError::Connection("PING 响应异常".to_string())),
            Err(e) => {
                error!("Redis 连接验证失败: {:?}", e);
                Err(e)
            }
        }
    }

    /// 获取连接（内部方法）
    async fn get_connection_inner(&self) -> Result<UnifiedRedisConnection, CacheError> {
        let connect_timeout = self.config.connection_timeout();

        match &self.inner {
            InnerClient::Standalone { client, .. } => {
                let conn = timeout(connect_timeout, client.get_multiplexed_async_connection())
                    .await
                    .map_err(|_| CacheError::Timeout(format!("连接超时: {:?}", connect_timeout)))?
                    .map_err(|e| CacheError::Connection(e.to_string()))?;

                Ok(UnifiedRedisConnection::standalone(conn))
            }

            InnerClient::Sentinel(client) => {
                let mut client_guard = client.lock().await;
                let conn = timeout(connect_timeout, client_guard.get_async_connection())
                    .await
                    .map_err(|_| {
                        CacheError::Timeout(format!("哨兵连接超时: {:?}", connect_timeout))
                    })?
                    .map_err(|e| CacheError::Sentinel(e.to_string()))?;

                Ok(UnifiedRedisConnection::standalone_with_mode(
                    conn, "sentinel",
                ))
            }

            InnerClient::Cluster(client) => {
                let conn = timeout(connect_timeout, client.get_async_connection())
                    .await
                    .map_err(|_| {
                        CacheError::Timeout(format!("集群连接超时: {:?}", connect_timeout))
                    })?
                    .map_err(|e| CacheError::Cluster(e.to_string()))?;

                Ok(UnifiedRedisConnection::cluster(conn))
            }
        }
    }

    /// 获取连接
    ///
    /// 返回一个可用的 Redis 连接
    ///
    /// # 返回
    ///
    /// 返回统一连接或错误
    pub async fn get_connection(&self) -> Result<UnifiedRedisConnection, CacheError> {
        self.get_connection_with_optional_system_metrics(None).await
    }

    /// Share the standalone command transport among scoped cache operations.
    pub(crate) async fn shared_standalone_cache_connection(
        &self,
    ) -> Result<Option<ConnectionManager>, CacheError> {
        let InnerClient::Standalone {
            client,
            cache_connection,
        } = &self.inner
        else {
            return Ok(None);
        };
        let connection = cache_connection
            .get_or_try_init(|| async {
                let settings = ConnectionManagerConfig::new()
                    .set_connection_timeout(Some(self.config.connection_timeout()))
                    .set_response_timeout(Some(self.config.command_timeout()))
                    .set_number_of_retries(self.config.retry.max_retries as usize);
                ConnectionManager::new_with_config(client.clone(), settings)
                    .await
                    .map_err(|error| CacheError::Connection(error.to_string()))
            })
            .await?;
        Ok(Some(connection.clone()))
    }

    /// Subscribe to regular Redis Pub/Sub after selecting a data node in the configured topology.
    pub(crate) async fn cache_subscription(
        &self,
        channel: &str,
    ) -> Result<redis::aio::PubSub, CacheError> {
        match &self.inner {
            InnerClient::Standalone { client, .. } => {
                subscribe_on(client, channel, self.config.connection_timeout()).await
            }
            InnerClient::Sentinel(sentinel) => {
                let client = timeout(self.config.connection_timeout(), async {
                    sentinel.lock().await.async_get_client().await
                })
                .await
                .map_err(|_| CacheError::Timeout("Redis Sentinel discovery timed out".into()))?
                .map_err(|error| CacheError::Sentinel(error.to_string()))?;
                subscribe_on(&client, channel, self.config.connection_timeout()).await
            }
            InnerClient::Cluster(_) => {
                // Regular Pub/Sub is broadcast by the cluster. Unlike key operations,
                // a subscription can stay on any reachable seed without following slots.
                let mut last_error = CacheError::Configuration("Redis cluster has no seeds".into());
                for seed in &self.config.nodes {
                    match self.subscribe_on_cluster_seed(seed, channel).await {
                        Ok(subscription) => return Ok(subscription),
                        Err(error) => last_error = error,
                    }
                }
                Err(last_error)
            }
        }
    }

    /// Open a cluster seed for Pub/Sub using the same credentials as the cluster client.
    async fn subscribe_on_cluster_seed(
        &self,
        seed: &str,
        channel: &str,
    ) -> Result<redis::aio::PubSub, CacheError> {
        let mut info = seed
            .into_connection_info()
            .map_err(|_| CacheError::Configuration("invalid Redis cluster seed".into()))?;
        if let Some(password) = &self.config.password {
            let settings = info
                .redis_settings()
                .clone()
                .set_password(password.as_str());
            info = info.set_redis_settings(settings);
        }
        let client = Client::open(info)
            .map_err(|_| CacheError::Configuration("invalid Redis cluster seed".into()))?;
        subscribe_on(&client, channel, self.config.connection_timeout()).await
    }

    /// 获取带 SystemMetrics 自动上报的 Redis 连接。
    pub async fn get_connection_with_system_metrics(
        &self,
        system_metrics: Arc<impl RedisMetricSink + 'static>,
    ) -> Result<UnifiedRedisConnection, CacheError> {
        self.get_connection_with_optional_system_metrics(Some(system_metrics))
            .await
    }

    pub(super) async fn get_connection_with_optional_system_metrics(
        &self,
        system_metrics: Option<Arc<dyn RedisMetricSink>>,
    ) -> Result<UnifiedRedisConnection, CacheError> {
        // 检查断路器状态
        {
            let state = self.state.read().await;
            if state.circuit_open {
                let probe_due = state
                    .circuit_opened_at
                    .map(|opened_at| {
                        opened_at.elapsed()
                            >= Duration::from_millis(self.config.circuit_probe_interval_ms)
                    })
                    .unwrap_or(true);
                if !probe_due {
                    if let Some(metrics) = &system_metrics {
                        metrics.record_redis_connection_attempt("error", self.mode_name());
                        metrics.set_redis_circuit_open(self.mode_name(), true);
                    }
                    return Err(CacheError::Connection(
                        "断路器已打开，连接暂时不可用".to_string(),
                    ));
                }
                debug!("Redis 断路器进入半开探测");
            }
        }

        // 尝试获取连接（带重试）
        let retry_config = &self.config.retry;
        let mut last_error = None;
        let mut current_delay_ms = retry_config.initial_delay_ms;

        for attempt in 0..=retry_config.max_retries {
            if attempt > 0 {
                debug!(
                    "重试获取 Redis 连接 (尝试 {}/{})",
                    attempt, retry_config.max_retries
                );
                tokio::time::sleep(Duration::from_millis(current_delay_ms)).await;
                current_delay_ms = ((current_delay_ms as f64) * retry_config.multiplier) as u64;
                current_delay_ms = current_delay_ms.min(retry_config.max_delay_ms);
            }

            match self.get_connection_inner().await {
                Ok(conn) => {
                    self.metrics.record_connection_success();
                    if let Some(metrics) = &system_metrics {
                        metrics.record_redis_connection_attempt("ok", self.mode_name());
                        metrics.set_redis_circuit_open(self.mode_name(), false);
                    }
                    let mut state = self.state.write().await;
                    state.consecutive_failures = 0;
                    state.circuit_open = false;
                    return Ok(match &system_metrics {
                        Some(metrics) => conn.with_system_metrics(Arc::clone(metrics)),
                        None => conn,
                    });
                }
                Err(e) if e.is_retryable() => {
                    self.metrics.record_connection_failure();
                    if let Some(metrics) = &system_metrics {
                        metrics.record_redis_connection_attempt("error", self.mode_name());
                    }
                    last_error = Some(e);
                    continue;
                }
                Err(e) => {
                    self.metrics.record_connection_failure();
                    if let Some(metrics) = &system_metrics {
                        metrics.record_redis_connection_attempt("error", self.mode_name());
                    }
                    return Err(e);
                }
            }
        }

        // 重试耗尽
        let mut state = self.state.write().await;
        state.consecutive_failures += 1;

        // 如果连续失败次数过多，打开断路器
        if state.consecutive_failures >= 5 {
            warn!("连续连接失败次数过多，打开断路器");
            state.circuit_open = true;
            state.circuit_opened_at = Some(std::time::Instant::now());
            if let Some(metrics) = &system_metrics {
                metrics.set_redis_circuit_open(self.mode_name(), true);
            }
        }

        Err(CacheError::RetryExhausted {
            attempts: retry_config.max_retries,
            last_error: last_error.map(|e| e.to_string()).unwrap_or_default(),
        })
    }

    /// 获取配置
    pub fn config(&self) -> &RedisConfig {
        &self.config
    }

    /// 获取指标
    pub fn metrics(&self) -> &CacheMetrics {
        &self.metrics
    }

    /// 检查客户端是否健康
    pub async fn is_healthy(&self) -> bool {
        match self.get_connection_inner().await {
            Ok(mut conn) => conn.ping().await.unwrap_or(false),
            Err(_) => false,
        }
    }

    /// 获取连接模式名称
    pub fn mode_name(&self) -> &'static str {
        match &self.inner {
            InnerClient::Standalone { .. } => "standalone",
            InnerClient::Sentinel(_) => "sentinel",
            InnerClient::Cluster(_) => "cluster",
        }
    }
}

/// Complete the subscription handshake within the topology's connection timeout.
async fn subscribe_on(
    client: &Client,
    channel: &str,
    connect_timeout: Duration,
) -> Result<redis::aio::PubSub, CacheError> {
    timeout(connect_timeout, async {
        let mut subscription = client.get_async_pubsub().await?;
        subscription.subscribe(channel).await?;
        Ok::<_, redis::RedisError>(subscription)
    })
    .await
    .map_err(|_| CacheError::Timeout("Redis subscription timed out".into()))?
    .map_err(|error| CacheError::Connection(error.to_string()))
}

impl std::fmt::Debug for UnifiedRedisClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnifiedRedisClient")
            .field("mode", &self.mode_name())
            .finish_non_exhaustive()
    }
}

/// 客户端工厂
///
/// 提供便捷的客户端创建方法
pub struct RedisClientFactory;

impl RedisClientFactory {
    /// 从环境变量创建客户端
    pub async fn from_env() -> Result<UnifiedRedisClient, CacheError> {
        let config = RedisConfig::from_env()?;
        UnifiedRedisClient::new(config).await
    }

    /// 创建单节点客户端
    pub async fn standalone(url: &str) -> Result<UnifiedRedisClient, CacheError> {
        let config = RedisConfig::standalone(url);
        UnifiedRedisClient::new(config).await
    }

    /// 创建哨兵客户端
    pub async fn sentinel(
        master_name: &str,
        sentinel_nodes: Vec<String>,
    ) -> Result<UnifiedRedisClient, CacheError> {
        let config = RedisConfig::sentinel(master_name, sentinel_nodes);
        UnifiedRedisClient::new(config).await
    }

    /// 创建集群客户端
    pub async fn cluster(nodes: Vec<String>) -> Result<UnifiedRedisClient, CacheError> {
        let config = RedisConfig::cluster(nodes);
        UnifiedRedisClient::new(config).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::redis_runtime::config::RetryConfig;
    use std::sync::Mutex as RecordingMutex;

    #[derive(Default)]
    struct RecordedMetrics {
        attempts: RecordingMutex<Vec<(String, String)>>,
        circuit: RecordingMutex<Vec<(String, bool)>>,
    }

    impl RedisMetricSink for RecordedMetrics {
        /// These cases exercise connection state without sending Redis commands.
        fn record_redis_operation(&self, _: &str, _: &str, _: &str, _: u64) {}

        /// Captures the labels emitted for a connection attempt.
        fn record_redis_connection_attempt(&self, status: &str, mode: &str) {
            self.attempts
                .lock()
                .unwrap()
                .push((status.into(), mode.into()));
        }

        /// Captures the reported state transition for this mode.
        fn set_redis_circuit_open(&self, mode: &str, open: bool) {
            self.circuit.lock().unwrap().push((mode.into(), open));
        }
    }

    fn fast_unreachable_config() -> RedisConfig {
        let mut config = RedisConfig::standalone("redis://127.0.0.1:1");
        config.connection_timeout_secs = 1;
        config.circuit_probe_interval_ms = 0;
        config.retry = RetryConfig {
            max_retries: 0,
            initial_delay_ms: 1,
            max_delay_ms: 1,
            multiplier: 1.0,
        };
        config
    }

    #[test]
    fn test_client_mode_name() {
        let config = RedisConfig::standalone("redis://127.0.0.1:1");
        let client = UnifiedRedisClient::new_lazy(config).unwrap();
        assert_eq!(client.mode_name(), "standalone");
    }

    #[tokio::test]
    async fn test_config_validation() {
        // 测试配置验证 - 空节点应该失败
        let config = RedisConfig {
            enabled: true,
            nodes: vec![],
            ..Default::default()
        };

        let result = UnifiedRedisClient::new(config).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn redis_connection_failures_open_circuit_and_export_backend_metrics() {
        let client = UnifiedRedisClient::new_lazy(fast_unreachable_config())
            .expect("test redis url should parse");
        let system_metrics = Arc::new(RecordedMetrics::default());

        for _ in 0..5 {
            let result = client
                .get_connection_with_system_metrics(Arc::clone(&system_metrics))
                .await;
            assert!(
                result.is_err(),
                "unreachable Redis connection should fail during circuit warmup"
            );
        }

        let circuit_open_result = client
            .get_connection_with_system_metrics(Arc::clone(&system_metrics))
            .await;
        assert!(
            circuit_open_result.is_err(),
            "open circuit should reject Redis connection before dialing"
        );

        let attempts = system_metrics.attempts.lock().unwrap();
        assert_eq!(*attempts, vec![("error".into(), "standalone".into()); 6]);
        let circuit = system_metrics.circuit.lock().unwrap();
        assert_eq!(circuit.last(), Some(&("standalone".into(), true)));
    }

    #[tokio::test]
    async fn redis_half_open_probe_recovers_circuit_and_exports_closed_metric() {
        let Some(redis_url) = std::env::var("MP_TEST_REDIS_URL")
            .or_else(|_| std::env::var("UPDATES_REDIS_URL"))
            .or_else(|_| std::env::var("REDIS_URL"))
            .ok()
        else {
            eprintln!(
                "skip real Redis circuit recovery test: set MP_TEST_REDIS_URL, UPDATES_REDIS_URL, or REDIS_URL"
            );
            return;
        };

        let mut config = RedisConfig::standalone(redis_url);
        config.circuit_probe_interval_ms = 0;
        config.retry = RetryConfig {
            max_retries: 0,
            initial_delay_ms: 1,
            max_delay_ms: 1,
            multiplier: 1.0,
        };
        let client = match UnifiedRedisClient::new(config).await {
            Ok(client) => client,
            Err(error) => {
                eprintln!("skip real Redis circuit recovery test: Redis unavailable: {error:?}");
                return;
            }
        };
        let system_metrics = Arc::new(RecordedMetrics::default());

        {
            let mut state = client.state.write().await;
            state.consecutive_failures = 5;
            state.circuit_open = true;
            state.circuit_opened_at = Some(std::time::Instant::now());
        }
        system_metrics.set_redis_circuit_open(client.mode_name(), true);

        let conn = client
            .get_connection_with_system_metrics(Arc::clone(&system_metrics))
            .await
            .expect("half-open probe should reconnect when Redis has recovered");
        drop(conn);

        let attempts = system_metrics.attempts.lock().unwrap();
        assert_eq!(*attempts, [("ok".into(), "standalone".into())]);
        let circuit = system_metrics.circuit.lock().unwrap();
        assert_eq!(circuit.last(), Some(&("standalone".into(), false)));
    }
}
