//! 重试机制模块
//!
//! 提供多种重试策略和重试执行器。

use rand::Rng;
use std::time::Duration;

use super::error::{MqError, MqResult};

/// 重试策略 trait
pub trait RetryStrategy: Send + Sync {
    /// 计算下一次重试的延迟
    ///
    /// # Arguments
    /// * `attempt` - 当前尝试次数（从 1 开始）
    ///
    /// # Returns
    /// 返回延迟时间，如果返回 None 则不再重试
    fn next_delay(&self, attempt: u32) -> Option<Duration>;

    /// 获取最大重试次数
    fn max_attempts(&self) -> u32;

    /// 判断错误是否可重试
    fn is_retryable(&self, error: &MqError) -> bool {
        error.is_retryable()
    }
}

/// 指数退避重试策略
#[derive(Debug, Clone)]
pub struct ExponentialBackoff {
    /// 初始延迟
    initial_delay: Duration,
    /// 最大延迟
    max_delay: Duration,
    /// 退避乘数
    multiplier: f64,
    /// 最大重试次数
    max_attempts: u32,
    /// 抖动因子 (0.0-1.0)
    jitter: f64,
}

impl ExponentialBackoff {
    /// 创建指数退避策略
    pub fn new(
        initial_delay: Duration,
        max_delay: Duration,
        multiplier: f64,
        max_attempts: u32,
    ) -> Self {
        Self {
            initial_delay,
            max_delay,
            multiplier,
            max_attempts,
            jitter: 0.1,
        }
    }

    /// 设置抖动因子
    pub fn with_jitter(mut self, jitter: f64) -> Self {
        self.jitter = jitter.clamp(0.0, 1.0);
        self
    }

    /// 从配置创建
    pub fn from_config(config: &super::config::RetryConfig) -> Self {
        Self {
            initial_delay: config.initial_backoff(),
            max_delay: config.max_backoff(),
            multiplier: config.backoff_multiplier,
            max_attempts: config.max_attempts,
            jitter: config.jitter,
        }
    }
}

impl Default for ExponentialBackoff {
    fn default() -> Self {
        Self::new(Duration::from_millis(100), Duration::from_secs(30), 2.0, 3)
    }
}

impl RetryStrategy for ExponentialBackoff {
    fn next_delay(&self, attempt: u32) -> Option<Duration> {
        if attempt > self.max_attempts {
            return None;
        }

        // 计算基础延迟
        let base_delay_ms =
            self.initial_delay.as_millis() as f64 * self.multiplier.powi((attempt - 1) as i32);
        let base_delay = Duration::from_millis(base_delay_ms as u64);

        // 限制最大延迟
        let delay = base_delay.min(self.max_delay);

        // 添加抖动
        if self.jitter > 0.0 {
            let mut rng = rand::thread_rng();
            let jitter_range = delay.as_millis() as f64 * self.jitter;
            let jitter_ms = rng.gen_range(-jitter_range..=jitter_range);
            let final_delay_ms = (delay.as_millis() as f64 + jitter_ms).max(0.0);
            Some(Duration::from_millis(final_delay_ms as u64))
        } else {
            Some(delay)
        }
    }

    fn max_attempts(&self) -> u32 {
        self.max_attempts
    }
}

/// 固定延迟重试策略
#[derive(Debug, Clone)]
pub struct FixedDelay {
    /// 固定延迟时间
    delay: Duration,
    /// 最大重试次数
    max_attempts: u32,
}

impl FixedDelay {
    /// 创建固定延迟策略
    pub fn new(delay: Duration, max_attempts: u32) -> Self {
        Self {
            delay,
            max_attempts,
        }
    }
}

impl Default for FixedDelay {
    fn default() -> Self {
        Self::new(Duration::from_secs(1), 3)
    }
}

impl RetryStrategy for FixedDelay {
    fn next_delay(&self, attempt: u32) -> Option<Duration> {
        if attempt > self.max_attempts {
            None
        } else {
            Some(self.delay)
        }
    }

    fn max_attempts(&self) -> u32 {
        self.max_attempts
    }
}

/// 不重试策略
#[derive(Debug, Clone, Default)]
pub struct NoRetry;

impl RetryStrategy for NoRetry {
    fn next_delay(&self, _attempt: u32) -> Option<Duration> {
        None
    }

    fn max_attempts(&self) -> u32 {
        1
    }
}

/// 重试执行器
pub struct RetryExecutor<S: RetryStrategy> {
    strategy: S,
}

impl<S: RetryStrategy> RetryExecutor<S> {
    /// 创建重试执行器
    pub fn new(strategy: S) -> Self {
        Self { strategy }
    }

    /// 执行带重试的异步操作
    pub async fn execute<F, Fut, T>(&self, mut operation: F) -> MqResult<T>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = MqResult<T>>,
    {
        let mut attempt = 1;

        loop {
            match operation().await {
                Ok(result) => return Ok(result),
                Err(error) => {
                    // 检查是否可重试
                    if !self.strategy.is_retryable(&error) {
                        log::debug!("Error is not retryable: {}", error);
                        return Err(error);
                    }

                    // 检查是否还有重试机会
                    if let Some(delay) = self.strategy.next_delay(attempt) {
                        log::warn!(
                            "Operation failed (attempt {}/{}), retrying after {:?}: {}",
                            attempt,
                            self.strategy.max_attempts(),
                            delay,
                            error
                        );

                        tokio::time::sleep(delay).await;
                        attempt += 1;
                    } else {
                        log::error!("Operation failed after {} attempts: {}", attempt, error);
                        return Err(error);
                    }
                }
            }
        }
    }

    /// 执行带重试的同步操作
    pub fn execute_sync<F, T>(&self, mut operation: F) -> MqResult<T>
    where
        F: FnMut() -> MqResult<T>,
    {
        let mut attempt = 1;

        loop {
            match operation() {
                Ok(result) => return Ok(result),
                Err(error) => {
                    if !self.strategy.is_retryable(&error) {
                        return Err(error);
                    }

                    if let Some(delay) = self.strategy.next_delay(attempt) {
                        log::warn!(
                            "Operation failed (attempt {}/{}), retrying after {:?}: {}",
                            attempt,
                            self.strategy.max_attempts(),
                            delay,
                            error
                        );

                        std::thread::sleep(delay);
                        attempt += 1;
                    } else {
                        return Err(error);
                    }
                }
            }
        }
    }
}

/// 便捷函数：使用指数退避重试
pub async fn retry_with_exponential_backoff<F, Fut, T>(
    max_attempts: u32,
    operation: F,
) -> MqResult<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = MqResult<T>>,
{
    let strategy = ExponentialBackoff::default().with_jitter(0.1);
    let executor = RetryExecutor::new(strategy);
    executor.execute(operation).await
}

/// 便捷函数：使用固定延迟重试
pub async fn retry_with_fixed_delay<F, Fut, T>(
    delay: Duration,
    max_attempts: u32,
    operation: F,
) -> MqResult<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = MqResult<T>>,
{
    let strategy = FixedDelay::new(delay, max_attempts);
    let executor = RetryExecutor::new(strategy);
    executor.execute(operation).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;

    #[test]
    fn test_exponential_backoff() {
        let strategy =
            ExponentialBackoff::new(Duration::from_millis(100), Duration::from_secs(10), 2.0, 3)
                .with_jitter(0.0);

        let delay1 = strategy.next_delay(1).unwrap();
        let delay2 = strategy.next_delay(2).unwrap();
        let delay3 = strategy.next_delay(3).unwrap();
        let delay4 = strategy.next_delay(4);

        assert_eq!(delay1.as_millis(), 100);
        assert_eq!(delay2.as_millis(), 200);
        assert_eq!(delay3.as_millis(), 400);
        assert!(delay4.is_none());
    }

    #[test]
    fn test_fixed_delay() {
        let strategy = FixedDelay::new(Duration::from_secs(1), 3);

        assert_eq!(strategy.next_delay(1).unwrap().as_secs(), 1);
        assert_eq!(strategy.next_delay(2).unwrap().as_secs(), 1);
        assert_eq!(strategy.next_delay(3).unwrap().as_secs(), 1);
        assert!(strategy.next_delay(4).is_none());
    }

    #[test]
    fn test_no_retry() {
        let strategy = NoRetry;

        assert!(strategy.next_delay(1).is_none());
        assert_eq!(strategy.max_attempts(), 1);
    }

    #[tokio::test]
    async fn test_retry_executor_success() {
        let counter = Arc::new(AtomicU32::new(0));
        let counter_clone = counter.clone();

        let strategy = FixedDelay::new(Duration::from_millis(10), 3);
        let executor = RetryExecutor::new(strategy);

        let result = executor
            .execute(|| {
                let c = counter_clone.clone();
                async move {
                    c.fetch_add(1, Ordering::Relaxed);
                    Ok::<_, MqError>(42)
                }
            })
            .await;

        assert_eq!(result.unwrap(), 42);
        assert_eq!(counter.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn test_retry_executor_with_retries() {
        let counter = Arc::new(AtomicU32::new(0));
        let counter_clone = counter.clone();

        let strategy = FixedDelay::new(Duration::from_millis(10), 3);
        let executor = RetryExecutor::new(strategy);

        let result = executor
            .execute(|| {
                let c = counter_clone.clone();
                async move {
                    let count = c.fetch_add(1, Ordering::Relaxed);
                    if count < 2 {
                        Err(MqError::connection("Temporary failure"))
                    } else {
                        Ok::<_, MqError>(42)
                    }
                }
            })
            .await;

        assert_eq!(result.unwrap(), 42);
        assert_eq!(counter.load(Ordering::Relaxed), 3);
    }

    #[tokio::test]
    async fn test_retry_executor_exhausted() {
        let strategy = FixedDelay::new(Duration::from_millis(10), 2);
        let executor = RetryExecutor::new(strategy);

        let result = executor
            .execute(|| async { Err::<(), _>(MqError::connection("Always fails")) })
            .await;

        assert!(result.is_err());
    }
}
