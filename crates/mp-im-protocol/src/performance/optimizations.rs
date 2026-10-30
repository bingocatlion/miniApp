//! Performance Optimizations
//!
//! Optimized implementations of key performance-critical components.
//! Only available on non-WASM platforms with server features.

#[cfg(all(not(target_arch = "wasm32"), feature = "server"))]
pub mod optimizations_impl {
    use crate::lock::RwLock;
    use crate::server::{DeviceContext, OnlineDeviceRegistry, OnlineRegistryConfig};
    use crate::time::{Duration, Instant};
    use std::sync::Arc;

    /// Optimized registry with performance enhancements
    pub struct OptimizedOnlineRegistry {
        inner: OnlineDeviceRegistry,
        // Cache for frequently accessed devices
        device_cache: Arc<RwLock<lru::LruCache<i64, DeviceContext>>>,
        // Cache for user device lists
        user_cache: Arc<RwLock<lru::LruCache<i64, Vec<i64>>>>,
        // Performance metrics
        cache_hits: Arc<std::sync::atomic::AtomicU64>,
        cache_misses: Arc<std::sync::atomic::AtomicU64>,
    }

    impl OptimizedOnlineRegistry {
        /// Create a new optimized registry with caching
        pub fn new(config: OnlineRegistryConfig, cache_size: usize) -> Self {
            Self {
                inner: OnlineDeviceRegistry::new(config),
                device_cache: Arc::new(RwLock::new(lru::LruCache::new(
                    std::num::NonZeroUsize::new(cache_size).unwrap(),
                ))),
                user_cache: Arc::new(RwLock::new(lru::LruCache::new(
                    std::num::NonZeroUsize::new(cache_size / 4).unwrap(),
                ))),
                cache_hits: Arc::new(std::sync::atomic::AtomicU64::new(0)),
                cache_misses: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            }
        }

        /// Get device context with caching
        pub fn get_device_context(&self, device_id: i64) -> Option<DeviceContext> {
            // Try cache first
            if let Some(context) = self.device_cache.write().get(&device_id) {
                self.cache_hits
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return Some(context.clone());
            }

            // Cache miss - get from inner registry
            self.cache_misses
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if let Some(context) = self.inner.get_device_context(device_id) {
                // Update cache
                self.device_cache.write().put(device_id, context.clone());
                Some(context)
            } else {
                None
            }
        }

        /// Get user devices with caching
        pub fn get_user_devices(&self, user_id: i64) -> Vec<i64> {
            // Try cache first
            if let Some(devices) = self.user_cache.write().get(&user_id) {
                self.cache_hits
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return devices.clone();
            }

            // Cache miss - get from inner registry
            self.cache_misses
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let devices = self.inner.get_user_devices(user_id);

            // Update cache
            self.user_cache.write().put(user_id, devices.clone());
            devices
        }

        /// Register device and update caches
        pub fn register_device(&self, context: DeviceContext) {
            let device_id = context.device_id;
            self.inner.register_device(context.clone());

            // Update device cache
            self.device_cache.write().put(device_id, context);
        }

        /// Update user ID and invalidate caches
        // Mirrors OnlineRegistry::update_user_id's public Err(()) contract.
        #[allow(clippy::result_unit_err)]
        pub fn update_user_id(&self, device_id: i64, user_id: i64) -> Result<Option<i64>, ()> {
            let result = self.inner.update_user_id(device_id, user_id);

            if result.is_ok() {
                // Invalidate caches for affected entries
                self.device_cache.write().pop(&device_id);
                self.user_cache.write().pop(&user_id);
            }

            result
        }

        /// Disconnect device and update caches
        pub fn disconnect_device(&self, device_id: i64) -> Option<DeviceContext> {
            if let Some(context) = self.inner.get_device_context(device_id) {
                let user_id = context.user_id;

                let result = self.inner.disconnect_device(device_id);

                // Invalidate caches
                self.device_cache.write().pop(&device_id);
                if let Some(uid) = user_id {
                    self.user_cache.write().pop(&uid);
                }

                result
            } else {
                None
            }
        }

        /// Get cache statistics
        pub fn cache_stats(&self) -> CacheStats {
            let hits = self.cache_hits.load(std::sync::atomic::Ordering::Relaxed);
            let misses = self.cache_misses.load(std::sync::atomic::Ordering::Relaxed);
            let total = hits + misses;

            let hit_rate = if total > 0 {
                hits as f64 / total as f64
            } else {
                0.0
            };

            CacheStats {
                hits,
                misses,
                total,
                hit_rate,
                device_cache_size: self.device_cache.read().len(),
                user_cache_size: self.user_cache.read().len(),
            }
        }

        /// Clear caches
        pub fn clear_caches(&self) {
            self.device_cache.write().clear();
            self.user_cache.write().clear();
        }

        /// Delegate other methods to inner registry
        pub fn device_count(&self) -> usize {
            self.inner.device_count()
        }

        pub fn user_count(&self) -> usize {
            self.inner.user_count()
        }

        pub fn contains_device(&self, device_id: i64) -> bool {
            self.inner.contains_device(device_id)
        }

        pub fn contains_user(&self, user_id: i64) -> bool {
            self.inner.contains_user(user_id)
        }

        pub fn device_count_for_user(&self, user_id: i64) -> usize {
            self.inner.device_count_for_user(user_id)
        }
    }

    /// Cache performance statistics
    #[derive(Debug, Clone)]
    pub struct CacheStats {
        pub hits: u64,
        pub misses: u64,
        pub total: u64,
        pub hit_rate: f64,
        pub device_cache_size: usize,
        pub user_cache_size: usize,
    }

    /// Optimized broadcast implementation
    pub struct OptimizedBroadcaster {
        // Batch size for concurrent sends
        #[allow(dead_code)]
        batch_size: usize,
        // Maximum concurrent tasks
        max_concurrent: usize,
    }

    impl OptimizedBroadcaster {
        pub fn new(batch_size: usize, max_concurrent: usize) -> Self {
            Self {
                batch_size,
                max_concurrent,
            }
        }

        /// Optimized broadcast with batching and concurrency control
        pub async fn broadcast_optimized<F, Fut>(
            &self,
            device_ids: Vec<i64>,
            send_fn: F,
        ) -> Vec<Result<(), String>>
        where
            F: Fn(i64) -> Fut + Send + Sync + Clone + 'static,
            Fut: std::future::Future<Output = Result<(), String>> + Send + 'static,
        {
            use futures::stream::{self, StreamExt};

            // Process devices in batches with concurrency control
            let results = stream::iter(device_ids)
                .map(|device_id| {
                    let send_fn = send_fn.clone();
                    async move { send_fn(device_id).await }
                })
                .buffer_unordered(self.max_concurrent)
                .collect::<Vec<_>>()
                .await;

            results
        }

        /// Benchmark broadcast performance
        pub async fn benchmark_broadcast(
            &self,
            device_count: usize,
            message_size: usize,
        ) -> BroadcastBenchmarkResult {
            let device_ids: Vec<i64> = (1..=device_count).map(|i| i as i64).collect();

            let start_time = Instant::now();

            // Simulate sending to devices
            let send_fn = move |_device_id: i64| async move {
                // Simulate network latency and processing time
                #[cfg(not(target_arch = "wasm32"))]
                tokio::time::sleep(Duration::from_micros(100)).await;

                #[cfg(target_arch = "wasm32")]
                gloo_timers::future::TimeoutFuture::new(1).await; // 1ms on WASM

                Ok::<(), String>(())
            };

            let results = self.broadcast_optimized(device_ids, send_fn).await;
            let total_duration = start_time.elapsed();

            let successful_sends = results.iter().filter(|r| r.is_ok()).count();
            let devices_per_second = if total_duration.as_secs_f64() > 0.0 {
                successful_sends as f64 / total_duration.as_secs_f64()
            } else {
                f64::INFINITY
            };

            let total_bytes = successful_sends * message_size;
            let throughput_mbps = if total_duration.as_secs_f64() > 0.0 {
                (total_bytes as f64 * 8.0) / (total_duration.as_secs_f64() * 1_000_000.0)
            } else {
                f64::INFINITY
            };

            let average_device_latency = if successful_sends > 0 {
                total_duration / successful_sends as u32
            } else {
                Duration::ZERO
            };

            BroadcastBenchmarkResult {
                device_count,
                message_size,
                total_duration,
                devices_per_second,
                throughput_mbps,
                average_device_latency,
            }
        }
    }

    /// Broadcast benchmark results
    #[derive(Debug, Clone)]
    pub struct BroadcastBenchmarkResult {
        pub device_count: usize,
        pub message_size: usize,
        pub total_duration: Duration,
        pub devices_per_second: f64,
        pub throughput_mbps: f64,
        pub average_device_latency: Duration,
    }

    /// Memory pool for reducing allocations
    pub struct MemoryPool<T> {
        pool: Arc<RwLock<Vec<T>>>,
        factory: Box<dyn Fn() -> T + Send + Sync>,
    }

    impl<T> MemoryPool<T>
    where
        T: Send + 'static,
    {
        pub fn new<F>(factory: F, initial_size: usize) -> Self
        where
            F: Fn() -> T + Send + Sync + 'static,
        {
            let mut pool = Vec::with_capacity(initial_size);
            for _ in 0..initial_size {
                pool.push(factory());
            }

            Self {
                pool: Arc::new(RwLock::new(pool)),
                factory: Box::new(factory),
            }
        }

        pub fn get(&self) -> T {
            if let Some(item) = self.pool.write().pop() {
                item
            } else {
                (self.factory)()
            }
        }

        pub fn put(&self, item: T) {
            self.pool.write().push(item);
        }

        pub fn size(&self) -> usize {
            self.pool.read().len()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::error::ProtocolResult;
        use crate::transport::connection::Connection;
        use async_trait::async_trait;

        // Mock connection for testing
        struct MockConnection {
            id: String,
        }

        impl MockConnection {
            fn new(id: String) -> Self {
                Self { id }
            }
        }

        /// Test capture sink.
        impl crate::wire2::channel::SecureSink for MockConnection {}

        #[async_trait]
        impl Connection for MockConnection {
            async fn send(&mut self, _data: &[u8]) -> ProtocolResult<()> {
                Ok(())
            }

            async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
                Ok(vec![])
            }

            async fn close(&mut self) -> ProtocolResult<()> {
                Ok(())
            }

            fn is_connected(&self) -> bool {
                true
            }

            fn connection_id(&self) -> String {
                self.id.clone()
            }

            fn remote_addr(&self) -> Option<String> {
                Some("127.0.0.1:8080".to_string())
            }
        }

        fn create_test_context(device_id: i64) -> DeviceContext {
            let connection = MockConnection::new(format!("conn-{}", device_id));
            DeviceContext::new(device_id, connection)
        }

        #[test]
        fn test_optimized_registry_creation() {
            let config = OnlineRegistryConfig::default();
            let registry = OptimizedOnlineRegistry::new(config, 100);

            assert_eq!(registry.device_count(), 0);
            assert_eq!(registry.user_count(), 0);

            let stats = registry.cache_stats();
            assert_eq!(stats.hits, 0);
            assert_eq!(stats.misses, 0);
            assert_eq!(stats.hit_rate, 0.0);
        }

        #[test]
        fn test_optimized_registry_caching() {
            let config = OnlineRegistryConfig::default();
            let registry = OptimizedOnlineRegistry::new(config, 100);

            let context = create_test_context(12345);
            registry.register_device(context);
            registry.update_user_id(12345, 67890).unwrap();

            // First access - cache miss
            let context1 = registry.get_device_context(12345);
            assert!(context1.is_some());

            // Second access - cache hit
            let context2 = registry.get_device_context(12345);
            assert!(context2.is_some());

            let stats = registry.cache_stats();
            assert_eq!(stats.hits, 1);
            assert_eq!(stats.misses, 1);
            assert_eq!(stats.hit_rate, 0.5);
        }

        #[test]
        fn test_optimized_registry_user_cache() {
            let config = OnlineRegistryConfig::default();
            let registry = OptimizedOnlineRegistry::new(config, 100);

            // Register multiple devices for a user
            for i in 1..=3 {
                let context = create_test_context(i);
                registry.register_device(context);
                registry.update_user_id(i, 100).unwrap();
            }

            // First access - cache miss
            let devices1 = registry.get_user_devices(100);
            assert_eq!(devices1.len(), 3);

            // Second access - cache hit
            let devices2 = registry.get_user_devices(100);
            assert_eq!(devices2.len(), 3);

            let stats = registry.cache_stats();
            assert!(stats.hits > 0);
        }

        #[test]
        fn test_optimized_registry_cache_invalidation() {
            let config = OnlineRegistryConfig::default();
            let registry = OptimizedOnlineRegistry::new(config, 100);

            let context = create_test_context(12345);
            registry.register_device(context);
            registry.update_user_id(12345, 67890).unwrap();

            // Access to populate cache
            let _context = registry.get_device_context(12345);
            let _devices = registry.get_user_devices(67890);

            // Disconnect should invalidate caches
            registry.disconnect_device(12345);

            // Next access should be cache miss
            let context = registry.get_device_context(12345);
            assert!(context.is_none());
        }

        #[test]
        fn test_optimized_broadcaster() {
            let broadcaster = OptimizedBroadcaster::new(10, 5);
            assert_eq!(broadcaster.batch_size, 10);
            assert_eq!(broadcaster.max_concurrent, 5);
        }

        #[tokio::test]
        async fn test_optimized_broadcast() {
            let broadcaster = OptimizedBroadcaster::new(10, 5);
            let device_ids = vec![1, 2, 3, 4, 5];

            let send_fn = |_device_id: i64| async move {
                tokio::time::sleep(Duration::from_millis(1)).await;
                Ok::<(), String>(())
            };

            let results = broadcaster.broadcast_optimized(device_ids, send_fn).await;
            assert_eq!(results.len(), 5);
            assert!(results.iter().all(|r| r.is_ok()));
        }

        #[tokio::test]
        async fn test_broadcast_benchmark() {
            let broadcaster = OptimizedBroadcaster::new(10, 5);
            let result = broadcaster.benchmark_broadcast(20, 1024).await;

            assert_eq!(result.device_count, 20);
            assert_eq!(result.message_size, 1024);
            assert!(result.total_duration > Duration::ZERO);
            assert!(result.devices_per_second > 0.0);
        }

        #[test]
        fn test_memory_pool() {
            let pool = MemoryPool::new(|| Vec::<u8>::with_capacity(1024), 5);
            assert_eq!(pool.size(), 5);

            let item1 = pool.get();
            assert_eq!(pool.size(), 4);

            pool.put(item1);
            assert_eq!(pool.size(), 5);

            // Get more items than initial size
            let _items: Vec<_> = (0..10).map(|_| pool.get()).collect();
            assert_eq!(pool.size(), 0);
        }
    }
} // End of optimizations_impl module

// WASM平台的存根实现
#[cfg(target_arch = "wasm32")]
pub mod optimizations_impl {
    //! WASM stub for optimizations - advanced optimizations are not supported on WASM platform

    use crate::time::Duration;

    /// Simplified cache stats for WASM
    #[derive(Debug, Clone)]
    pub struct CacheStats {
        pub hits: u64,
        pub misses: u64,
        pub total: u64,
        pub hit_rate: f64,
        pub device_cache_size: usize,
        pub user_cache_size: usize,
    }

    /// Broadcast benchmark results
    #[derive(Debug, Clone)]
    pub struct BroadcastBenchmarkResult {
        pub device_count: usize,
        pub message_size: usize,
        pub total_duration: Duration,
        pub devices_per_second: f64,
        pub throughput_mbps: f64,
        pub average_device_latency: Duration,
    }

    /// Memory pool stub for WASM
    pub struct MemoryPool<T> {
        _phantom: std::marker::PhantomData<T>,
    }

    impl<T> MemoryPool<T> {
        pub fn new<F>(_factory: F, _initial_size: usize) -> Self
        where
            F: Fn() -> T + Send + Sync + 'static,
        {
            Self {
                _phantom: std::marker::PhantomData,
            }
        }

        pub fn get(&self) -> T
        where
            T: Default,
        {
            T::default()
        }

        pub fn put(&self, _item: T) {
            // No-op on WASM
        }

        pub fn size(&self) -> usize {
            0
        }
    }
}
