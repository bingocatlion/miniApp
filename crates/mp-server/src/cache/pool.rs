//! 连接池模块
//!
//! 提供 Redis 连接池管理功能

use log::{debug, info, warn};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, RwLock, Semaphore};

use crate::cache::client::UnifiedRedisClient;
use crate::cache::config::{PoolConfig, RedisConfig};
use crate::cache::connection::UnifiedRedisConnection;
use crate::cache::error::CacheError;
use crate::monitoring::SystemMetrics;

/// 连接池
///
/// 管理 Redis 连接的复用和生命周期
pub struct ConnectionPool {
    /// 客户端
    client: Arc<UnifiedRedisClient>,
    /// 池配置
    config: PoolConfig,
    /// 可用连接
    connections: Arc<Mutex<Vec<PooledConnection>>>,
    /// 连接信号量（限制最大连接数）
    semaphore: Arc<Semaphore>,
    /// 池状态
    state: Arc<RwLock<PoolState>>,
    /// 指标
    metrics: Arc<PoolMetrics>,
    /// Backend 统一可观测指标
    system_metrics: Option<Arc<SystemMetrics>>,
}

impl std::fmt::Debug for ConnectionPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectionPool")
            .field("config", &self.config)
            .finish()
    }
}

/// 池化连接
struct PooledConnection {
    /// 底层连接
    connection: UnifiedRedisConnection,
    /// 创建时间
    created_at: Instant,
    /// 上次使用时间
    last_used_at: Instant,
    /// 使用次数
    use_count: u64,
}

/// 池状态
#[derive(Debug, Clone, Default)]
pub struct PoolState {
    /// 当前活跃连接数
    pub active_connections: u32,
    /// 等待连接的请求数
    pub waiting_requests: u32,
    /// 池是否已关闭
    pub closed: bool,
}

/// 池指标
#[derive(Debug, Default)]
pub struct PoolMetrics {
    /// 获取连接次数
    pub get_count: std::sync::atomic::AtomicU64,
    /// 成功获取次数
    pub get_success_count: std::sync::atomic::AtomicU64,
    /// 连接超时次数
    pub timeout_count: std::sync::atomic::AtomicU64,
    /// 连接复用次数
    pub reuse_count: std::sync::atomic::AtomicU64,
    /// 新建连接次数
    pub create_count: std::sync::atomic::AtomicU64,
    /// 连接过期次数
    pub expired_count: std::sync::atomic::AtomicU64,
}

impl ConnectionPool {
    /// 创建新的连接池
    ///
    /// # 参数
    ///
    /// * `client` - Redis 客户端
    /// * `config` - 池配置
    pub async fn new(client: UnifiedRedisClient, config: PoolConfig) -> Result<Self, CacheError> {
        Self::new_with_optional_system_metrics(client, config, None).await
    }

    async fn new_with_optional_system_metrics(
        client: UnifiedRedisClient,
        config: PoolConfig,
        system_metrics: Option<Arc<SystemMetrics>>,
    ) -> Result<Self, CacheError> {
        let max_size = config.max_size;
        let min_idle = config.min_idle;

        let pool = Self {
            client: Arc::new(client),
            config,
            connections: Arc::new(Mutex::new(Vec::with_capacity(max_size as usize))),
            semaphore: Arc::new(Semaphore::new(max_size as usize)),
            state: Arc::new(RwLock::new(PoolState::default())),
            metrics: Arc::new(PoolMetrics::default()),
            system_metrics,
        };

        // 预热连接
        pool.warm_up(min_idle).await?;

        // 启动后台维护任务
        pool.start_maintenance();

        Ok(pool)
    }

    /// 从配置创建连接池
    pub async fn from_config(config: RedisConfig) -> Result<Self, CacheError> {
        let pool_config = config.pool.clone();
        let client = UnifiedRedisClient::new(config).await?;
        Self::new(client, pool_config).await
    }

    /// 从配置创建带 Backend `SystemMetrics` 自动上报的连接池。
    pub async fn from_config_with_system_metrics(
        config: RedisConfig,
        system_metrics: Arc<SystemMetrics>,
    ) -> Result<Self, CacheError> {
        let pool_config = config.pool.clone();
        let client = UnifiedRedisClient::new(config).await?;
        Self::new_with_optional_system_metrics(client, pool_config, Some(system_metrics)).await
    }

    /// 预热连接池
    async fn warm_up(&self, count: u32) -> Result<(), CacheError> {
        info!("预热连接池: {} 个连接", count);

        for i in 0..count {
            match self.create_connection().await {
                Ok(conn) => {
                    let mut connections = self.connections.lock().await;
                    connections.push(conn);
                    debug!("预热连接 {}/{}", i + 1, count);
                }
                Err(e) => {
                    warn!("预热连接失败: {:?}", e);
                    // 预热失败不是致命错误
                }
            }
        }

        Ok(())
    }

    /// 创建新连接
    async fn create_connection(&self) -> Result<PooledConnection, CacheError> {
        use std::sync::atomic::Ordering;

        self.metrics.create_count.fetch_add(1, Ordering::Relaxed);

        let connection = match &self.system_metrics {
            Some(metrics) => {
                self.client
                    .get_connection_with_system_metrics(Arc::clone(metrics))
                    .await?
            }
            None => self.client.get_connection().await?,
        };
        let now = Instant::now();

        Ok(PooledConnection {
            connection,
            created_at: now,
            last_used_at: now,
            use_count: 0,
        })
    }

    /// 获取连接
    ///
    /// 从池中获取一个可用连接，如果没有可用连接则创建新连接
    ///
    /// # 返回
    ///
    /// 返回连接守卫，当守卫被丢弃时连接会返回池中
    pub async fn get(&self) -> Result<PooledConnectionGuard, CacheError> {
        use std::sync::atomic::Ordering;

        self.metrics.get_count.fetch_add(1, Ordering::Relaxed);

        // 检查池是否已关闭
        {
            let state = self.state.read().await;
            if state.closed {
                return Err(CacheError::Pool("连接池已关闭".to_string()));
            }
        }

        let acquire_timeout = self.config.acquire_timeout();

        // 获取信号量许可（限制并发）
        let permit = tokio::time::timeout(acquire_timeout, self.semaphore.clone().acquire_owned())
            .await
            .map_err(|_| {
                self.metrics.timeout_count.fetch_add(1, Ordering::Relaxed);
                CacheError::Timeout(format!("获取连接超时: {:?}", acquire_timeout))
            })?
            .map_err(|_| CacheError::Pool("信号量已关闭".to_string()))?;

        // 尝试从池中获取连接
        {
            let mut connections = self.connections.lock().await;
            let idle_timeout = self.config.idle_timeout();
            let max_lifetime = self.config.max_lifetime();

            // 查找有效连接
            while let Some(mut conn) = connections.pop() {
                // 检查连接是否过期
                if conn.created_at.elapsed() > max_lifetime {
                    self.metrics.expired_count.fetch_add(1, Ordering::Relaxed);
                    continue;
                }

                // 检查连接是否超过最大空闲时间
                if conn.last_used_at.elapsed() > idle_timeout {
                    self.metrics.expired_count.fetch_add(1, Ordering::Relaxed);
                    continue;
                }

                conn.last_used_at = Instant::now();
                conn.use_count += 1;
                self.metrics.reuse_count.fetch_add(1, Ordering::Relaxed);
                self.metrics
                    .get_success_count
                    .fetch_add(1, Ordering::Relaxed);

                return Ok(PooledConnectionGuard {
                    connection: Some(conn.connection),
                    pool: self.clone_pool_ref(),
                    _permit: permit,
                });
            }
        }

        // 如果池中没有可用连接，创建新连接
        let new_conn = self.create_connection().await?;
        self.metrics
            .get_success_count
            .fetch_add(1, Ordering::Relaxed);

        Ok(PooledConnectionGuard {
            connection: Some(new_conn.connection),
            pool: self.clone_pool_ref(),
            _permit: permit,
        })
    }

    /// 克隆池引用
    fn clone_pool_ref(&self) -> PoolRef {
        PoolRef {
            connections: self.connections.clone(),
            config: self.config.clone(),
        }
    }

    /// 启动后台维护任务
    fn start_maintenance(&self) {
        let connections = self.connections.clone();
        let config = self.config.clone();
        let metrics = self.metrics.clone();

        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(30));

            loop {
                interval.tick().await;

                let idle_timeout = config.idle_timeout();
                let max_lifetime = config.max_lifetime();

                // 清理过期连接
                let mut conns = connections.lock().await;
                let before_count = conns.len();

                conns.retain(|conn| {
                    let age = conn.created_at.elapsed();
                    let idle = conn.last_used_at.elapsed();

                    age <= max_lifetime && idle <= idle_timeout
                });

                let expired = before_count - conns.len();
                if expired > 0 {
                    debug!("清理了 {} 个过期连接", expired);
                    use std::sync::atomic::Ordering;
                    metrics
                        .expired_count
                        .fetch_add(expired as u64, Ordering::Relaxed);
                }
            }
        });
    }

    /// 获取池状态
    pub async fn state(&self) -> PoolState {
        self.state.read().await.clone()
    }

    /// 获取当前池中连接数
    pub async fn size(&self) -> usize {
        self.connections.lock().await.len()
    }

    /// 获取可用连接数
    pub fn available_permits(&self) -> usize {
        self.semaphore.available_permits()
    }

    /// 获取池指标
    pub fn metrics(&self) -> &PoolMetrics {
        &self.metrics
    }

    /// 关闭连接池
    pub async fn close(&self) {
        let mut state = self.state.write().await;
        state.closed = true;

        // 清空所有连接
        let mut connections = self.connections.lock().await;
        connections.clear();

        info!("连接池已关闭");
    }
}

/// 池引用（用于归还连接）
struct PoolRef {
    connections: Arc<Mutex<Vec<PooledConnection>>>,
    config: PoolConfig,
}

/// 池化连接守卫
///
/// 当守卫被丢弃时，连接会自动归还到池中
pub struct PooledConnectionGuard {
    connection: Option<UnifiedRedisConnection>,
    pool: PoolRef,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl PooledConnectionGuard {
    /// 获取连接的可变引用
    pub fn connection(&mut self) -> &mut UnifiedRedisConnection {
        self.connection.as_mut().expect("connection already taken")
    }
}

impl std::ops::Deref for PooledConnectionGuard {
    type Target = UnifiedRedisConnection;

    fn deref(&self) -> &Self::Target {
        self.connection.as_ref().expect("connection already taken")
    }
}

impl std::ops::DerefMut for PooledConnectionGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.connection.as_mut().expect("connection already taken")
    }
}

impl Drop for PooledConnectionGuard {
    fn drop(&mut self) {
        if let Some(conn) = self.connection.take() {
            let connections = self.pool.connections.clone();
            let config = self.pool.config.clone();

            tokio::spawn(async move {
                let mut conns = connections.lock().await;

                if conns.len() < config.max_size as usize {
                    conns.push(PooledConnection {
                        connection: conn,
                        created_at: Instant::now(),
                        last_used_at: Instant::now(),
                        use_count: 1,
                    });
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pool_metrics_default() {
        let metrics = PoolMetrics::default();
        use std::sync::atomic::Ordering;
        assert_eq!(metrics.get_count.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn test_pool_state_default() {
        let state = PoolState::default();
        assert_eq!(state.active_connections, 0);
        assert!(!state.closed);
    }
}
