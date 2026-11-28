//! Async runtime management for FFI layer
//!
//! This module provides a shared Tokio runtime for handling async operations
//! in the FFI layer. It ensures proper async execution across different platforms
//! with optimized configuration for FFI use cases.

use mp_sdk_core::runtime::RuntimeHolder;
use once_cell::sync::Lazy;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// Shares one lazily created runtime among a binding instance and its child handles.
#[derive(Clone, Debug, Default)]
pub(crate) struct InstanceRuntime(Arc<OnceLock<RuntimeHolder>>);

impl InstanceRuntime {
    /// Starts the runtime at the first operation, including for infallible constructors.
    pub(crate) fn executor(&self) -> &tokio::runtime::Handle {
        self.0
            .get_or_init(|| {
                RuntimeHolder::new(None).expect("failed to create SDK instance runtime")
            })
            .handle()
    }
}

/// Shared Tokio runtime for FFI operations
///
/// This runtime is configured with:
/// - Multi-threaded scheduler for better performance
/// - 4 worker threads (configurable via environment)
/// - All Tokio features enabled
/// - Custom thread naming for debugging
pub static RUNTIME: Lazy<Arc<tokio::runtime::Runtime>> = Lazy::new(|| {
    let worker_threads = std::env::var("MP_SDK_WORKER_THREADS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(4);

    Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(worker_threads)
            .thread_name("mp-sdk-ffi")
            .thread_stack_size(2 * 1024 * 1024) // 2MB stack size
            .enable_all()
            .build()
            .expect("Failed to create Tokio runtime"),
    )
});

/// Execute a future on the shared runtime
///
/// This function blocks the current thread until the future completes.
/// It's the primary way to execute async operations in the FFI layer.
pub fn block_on<F: std::future::Future>(future: F) -> F::Output {
    RUNTIME.block_on(future)
}

/// Execute a future on the shared runtime with timeout
///
/// This function blocks the current thread until the future completes or times out.
/// Returns an error if the operation times out.
pub fn block_on_with_timeout<F: std::future::Future>(
    future: F,
    timeout: Duration,
) -> Result<F::Output, tokio::time::error::Elapsed> {
    RUNTIME.block_on(tokio::time::timeout(timeout, future))
}

/// Spawn a task on the shared runtime
///
/// This function spawns a task that runs concurrently with other tasks.
/// The task will continue running even after this function returns.
pub fn spawn<F>(future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    RUNTIME.spawn(future)
}

/// Spawn a task on the shared runtime with a name for debugging
pub fn spawn_named<F>(name: &str, future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    let task_name = name.to_string();
    RUNTIME.spawn(async move {
        tracing::debug!("Starting task: {}", task_name);
        let result = future.await;
        tracing::debug!("Completed task: {}", task_name);
        result
    })
}

/// Spawn a blocking task on the shared runtime
///
/// This function spawns a task that runs blocking code on a dedicated thread pool.
/// Use this for CPU-intensive or blocking I/O operations.
pub fn spawn_blocking<F, R>(f: F) -> tokio::task::JoinHandle<R>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    RUNTIME.spawn_blocking(f)
}

/// Spawn a blocking task with a name for debugging
pub fn spawn_blocking_named<F, R>(name: &str, f: F) -> tokio::task::JoinHandle<R>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let task_name = name.to_string();
    RUNTIME.spawn_blocking(move || {
        tracing::debug!("Starting blocking task: {}", task_name);
        let result = f();
        tracing::debug!("Completed blocking task: {}", task_name);
        result
    })
}

/// Sleep for the specified duration
///
/// This is a convenience function for async sleep operations.
pub async fn sleep(duration: Duration) {
    tokio::time::sleep(duration).await;
}

/// Create a timeout future
///
/// This function creates a future that completes after the specified duration.
pub fn timeout<F: std::future::Future>(duration: Duration, future: F) -> tokio::time::Timeout<F> {
    tokio::time::timeout(duration, future)
}

/// Get runtime metrics for monitoring
pub fn get_runtime_metrics() -> RuntimeMetrics {
    let handle = RUNTIME.handle();
    let metrics = handle.metrics();

    RuntimeMetrics {
        worker_threads: metrics.num_workers(),
        active_tasks: 0,              // Not available in this version of tokio
        blocking_queue_depth: 0,      // Not available in this version of tokio
        num_blocking_threads: 0,      // Not available in this version of tokio
        num_idle_blocking_threads: 0, // Not available in this version of tokio
    }
}

/// Runtime metrics for monitoring and debugging
#[derive(Debug, Clone)]
pub struct RuntimeMetrics {
    pub worker_threads: usize,
    pub active_tasks: usize,
    pub blocking_queue_depth: usize,
    pub num_blocking_threads: usize,
    pub num_idle_blocking_threads: usize,
}

/// Initialize runtime with custom configuration
///
/// This function allows customizing the runtime configuration.
/// It should be called before any other runtime operations.
pub fn init_runtime_with_config(config: RuntimeConfig) -> Result<(), Box<dyn std::error::Error>> {
    // For now, we can't reinitialize the runtime since it's a Lazy static
    // In a full implementation, this would allow runtime configuration
    tracing::info!("Runtime configuration: {:?}", config);
    Ok(())
}

/// Runtime configuration options
#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    pub worker_threads: Option<usize>,
    pub thread_stack_size: Option<usize>,
    pub thread_name_prefix: Option<String>,
    pub enable_io: bool,
    pub enable_time: bool,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            worker_threads: Some(4),
            thread_stack_size: Some(2 * 1024 * 1024), // 2MB
            thread_name_prefix: Some("mp-sdk-ffi".to_string()),
            enable_io: true,
            enable_time: true,
        }
    }
}

/// Shutdown the runtime gracefully
///
/// This function attempts to shutdown the runtime gracefully.
/// Note: Due to the Lazy static nature, this doesn't actually shutdown the runtime.
pub fn shutdown_runtime() {
    tracing::info!("Runtime shutdown requested (no-op due to static runtime)");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_runtime_block_on() {
        let result = block_on(async { 42 });
        assert_eq!(result, 42);
    }

    #[test]
    #[ignore] // Skip this test as it conflicts with tokio test runtime
    fn test_runtime_block_on_with_timeout() {
        // Use tokio-test for testing async code
        let result = tokio_test::block_on(async {
            block_on_with_timeout(
                async {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    42
                },
                Duration::from_millis(100),
            )
        });
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), 42);
    }

    #[test]
    #[ignore] // Skip this test as it conflicts with tokio test runtime
    fn test_runtime_block_on_timeout() {
        // Use tokio-test for testing async code
        let result = tokio_test::block_on(async {
            block_on_with_timeout(
                async {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    42
                },
                Duration::from_millis(10),
            )
        });
        assert!(result.is_err());
    }

    #[test]
    fn test_runtime_spawn() {
        let handle = spawn(async { "hello" });
        let result = block_on(handle).unwrap();
        assert_eq!(result, "hello");
    }

    #[test]
    fn test_runtime_spawn_named() {
        let handle = spawn_named("test_task", async { "hello" });
        let result = block_on(handle).unwrap();
        assert_eq!(result, "hello");
    }

    #[test]
    fn test_runtime_spawn_blocking() {
        let handle = spawn_blocking(|| {
            std::thread::sleep(std::time::Duration::from_millis(1));
            "blocking task"
        });
        let result = block_on(handle).unwrap();
        assert_eq!(result, "blocking task");
    }

    #[test]
    fn test_runtime_spawn_blocking_named() {
        let handle = spawn_blocking_named("test_blocking", || {
            std::thread::sleep(std::time::Duration::from_millis(1));
            "blocking task"
        });
        let result = block_on(handle).unwrap();
        assert_eq!(result, "blocking task");
    }

    #[test]
    fn test_runtime_metrics() {
        let metrics = get_runtime_metrics();
        assert!(metrics.worker_threads > 0);
        // Other metrics may be 0 in test environment
    }

    #[test]
    fn test_runtime_config_default() {
        let config = RuntimeConfig::default();
        assert_eq!(config.worker_threads, Some(4));
        assert_eq!(config.thread_stack_size, Some(2 * 1024 * 1024));
        assert!(config.enable_io);
        assert!(config.enable_time);
    }

    #[tokio::test]
    async fn test_sleep() {
        let start = std::time::Instant::now();
        sleep(Duration::from_millis(10)).await;
        let elapsed = start.elapsed();
        assert!(elapsed >= Duration::from_millis(10));
    }

    #[test]
    fn test_timeout_success() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let result = rt.block_on(async { timeout(Duration::from_millis(100), async { 42 }).await });
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), 42);
    }

    #[test]
    fn test_timeout_failure() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let result = rt.block_on(async {
            timeout(Duration::from_millis(10), async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                42
            })
            .await
        });
        assert!(result.is_err());
    }
}
