//! 缓存指标模块
//!
//! 提供 Redis 缓存操作的可观测性指标

use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;

/// 缓存指标收集器
///
/// 收集和导出 Redis 操作相关的指标
#[derive(Debug)]
pub struct CacheMetrics {
    /// 命令执行总数
    pub total_commands: AtomicU64,
    /// 成功的命令数
    pub successful_commands: AtomicU64,
    /// 失败的命令数
    pub failed_commands: AtomicU64,
    /// 缓存命中数
    pub cache_hits: AtomicU64,
    /// 缓存未命中数
    pub cache_misses: AtomicU64,
    /// 连接成功数
    pub connection_successes: AtomicU64,
    /// 连接失败数
    pub connection_failures: AtomicU64,
    /// 重试次数
    pub retry_count: AtomicU64,
    /// 超时次数
    pub timeout_count: AtomicU64,
    /// 命令延迟统计
    latency_stats: Arc<RwLock<LatencyStats>>,
    /// 创建时间
    pub created_at: Instant,
}

/// 延迟统计
#[derive(Debug, Default)]
struct LatencyStats {
    /// 样本数量
    count: u64,
    /// 总延迟（微秒）
    total_us: u64,
    /// 最小延迟（微秒）
    min_us: u64,
    /// 最大延迟（微秒）
    max_us: u64,
    /// 最近的延迟样本（用于计算百分位数）
    recent_samples: Vec<u64>,
}

impl LatencyStats {
    fn new() -> Self {
        Self {
            count: 0,
            total_us: 0,
            min_us: u64::MAX,
            max_us: 0,
            recent_samples: Vec::with_capacity(1000),
        }
    }

    fn record(&mut self, latency_us: u64) {
        self.count += 1;
        self.total_us += latency_us;
        self.min_us = self.min_us.min(latency_us);
        self.max_us = self.max_us.max(latency_us);

        // 保留最近 1000 个样本
        if self.recent_samples.len() >= 1000 {
            self.recent_samples.remove(0);
        }
        self.recent_samples.push(latency_us);
    }

    fn avg_us(&self) -> f64 {
        if self.count == 0 {
            0.0
        } else {
            self.total_us as f64 / self.count as f64
        }
    }

    fn percentile(&self, p: f64) -> u64 {
        if self.recent_samples.is_empty() {
            return 0;
        }

        let mut sorted = self.recent_samples.clone();
        sorted.sort_unstable();

        let index = ((sorted.len() as f64 * p) / 100.0).ceil() as usize;
        let index = index.saturating_sub(1).min(sorted.len() - 1);
        sorted[index]
    }
}

impl CacheMetrics {
    /// 创建新的指标收集器
    pub fn new() -> Self {
        Self {
            total_commands: AtomicU64::new(0),
            successful_commands: AtomicU64::new(0),
            failed_commands: AtomicU64::new(0),
            cache_hits: AtomicU64::new(0),
            cache_misses: AtomicU64::new(0),
            connection_successes: AtomicU64::new(0),
            connection_failures: AtomicU64::new(0),
            retry_count: AtomicU64::new(0),
            timeout_count: AtomicU64::new(0),
            latency_stats: Arc::new(RwLock::new(LatencyStats::new())),
            created_at: Instant::now(),
        }
    }

    /// 记录命令开始
    pub fn start_command(&self) -> CommandTimer {
        self.total_commands.fetch_add(1, Ordering::Relaxed);
        CommandTimer {
            start: Instant::now(),
            metrics: self,
        }
    }

    /// 记录命令成功
    pub fn record_command_success(&self) {
        self.successful_commands.fetch_add(1, Ordering::Relaxed);
    }

    /// 记录命令失败
    pub fn record_command_failure(&self) {
        self.failed_commands.fetch_add(1, Ordering::Relaxed);
    }

    /// 记录缓存命中
    pub fn record_cache_hit(&self) {
        self.cache_hits.fetch_add(1, Ordering::Relaxed);
    }

    /// 记录缓存未命中
    pub fn record_cache_miss(&self) {
        self.cache_misses.fetch_add(1, Ordering::Relaxed);
    }

    /// 记录连接成功
    pub fn record_connection_success(&self) {
        self.connection_successes.fetch_add(1, Ordering::Relaxed);
    }

    /// 记录连接失败
    pub fn record_connection_failure(&self) {
        self.connection_failures.fetch_add(1, Ordering::Relaxed);
    }

    /// 记录重试
    pub fn record_retry(&self) {
        self.retry_count.fetch_add(1, Ordering::Relaxed);
    }

    /// 记录超时
    pub fn record_timeout(&self) {
        self.timeout_count.fetch_add(1, Ordering::Relaxed);
    }

    /// 记录命令延迟
    pub async fn record_latency(&self, duration: Duration) {
        let us = duration.as_micros() as u64;
        let mut stats = self.latency_stats.write().await;
        stats.record(us);
    }

    /// 获取命令总数
    pub fn get_total_commands(&self) -> u64 {
        self.total_commands.load(Ordering::Relaxed)
    }

    /// 获取成功命令数
    pub fn get_successful_commands(&self) -> u64 {
        self.successful_commands.load(Ordering::Relaxed)
    }

    /// 获取失败命令数
    pub fn get_failed_commands(&self) -> u64 {
        self.failed_commands.load(Ordering::Relaxed)
    }

    /// 获取缓存命中率
    pub fn get_cache_hit_rate(&self) -> f64 {
        let hits = self.cache_hits.load(Ordering::Relaxed);
        let misses = self.cache_misses.load(Ordering::Relaxed);
        let total = hits + misses;

        if total == 0 {
            0.0
        } else {
            hits as f64 / total as f64
        }
    }

    /// 获取成功率
    pub fn get_success_rate(&self) -> f64 {
        let success = self.successful_commands.load(Ordering::Relaxed);
        let total = self.total_commands.load(Ordering::Relaxed);

        if total == 0 {
            1.0
        } else {
            success as f64 / total as f64
        }
    }

    /// 获取运行时间
    pub fn uptime(&self) -> Duration {
        self.created_at.elapsed()
    }

    /// 获取延迟统计摘要
    pub async fn get_latency_summary(&self) -> LatencySummary {
        let stats = self.latency_stats.read().await;
        LatencySummary {
            count: stats.count,
            avg_ms: stats.avg_us() / 1000.0,
            min_ms: if stats.min_us == u64::MAX {
                0.0
            } else {
                stats.min_us as f64 / 1000.0
            },
            max_ms: stats.max_us as f64 / 1000.0,
            p50_ms: stats.percentile(50.0) as f64 / 1000.0,
            p95_ms: stats.percentile(95.0) as f64 / 1000.0,
            p99_ms: stats.percentile(99.0) as f64 / 1000.0,
        }
    }

    /// 导出为 JSON 格式
    pub async fn to_json(&self) -> serde_json::Value {
        let latency = self.get_latency_summary().await;

        serde_json::json!({
            "commands": {
                "total": self.get_total_commands(),
                "successful": self.get_successful_commands(),
                "failed": self.get_failed_commands(),
                "success_rate": self.get_success_rate(),
            },
            "cache": {
                "hits": self.cache_hits.load(Ordering::Relaxed),
                "misses": self.cache_misses.load(Ordering::Relaxed),
                "hit_rate": self.get_cache_hit_rate(),
            },
            "connections": {
                "successes": self.connection_successes.load(Ordering::Relaxed),
                "failures": self.connection_failures.load(Ordering::Relaxed),
            },
            "latency": {
                "count": latency.count,
                "avg_ms": latency.avg_ms,
                "min_ms": latency.min_ms,
                "max_ms": latency.max_ms,
                "p50_ms": latency.p50_ms,
                "p95_ms": latency.p95_ms,
                "p99_ms": latency.p99_ms,
            },
            "errors": {
                "retries": self.retry_count.load(Ordering::Relaxed),
                "timeouts": self.timeout_count.load(Ordering::Relaxed),
            },
            "uptime_secs": self.uptime().as_secs(),
        })
    }

    /// 重置所有指标
    pub async fn reset(&self) {
        self.total_commands.store(0, Ordering::Relaxed);
        self.successful_commands.store(0, Ordering::Relaxed);
        self.failed_commands.store(0, Ordering::Relaxed);
        self.cache_hits.store(0, Ordering::Relaxed);
        self.cache_misses.store(0, Ordering::Relaxed);
        self.connection_successes.store(0, Ordering::Relaxed);
        self.connection_failures.store(0, Ordering::Relaxed);
        self.retry_count.store(0, Ordering::Relaxed);
        self.timeout_count.store(0, Ordering::Relaxed);

        let mut stats = self.latency_stats.write().await;
        *stats = LatencyStats::new();
    }
}

impl Default for CacheMetrics {
    fn default() -> Self {
        Self::new()
    }
}

/// 延迟统计摘要
#[derive(Debug, Clone)]
pub struct LatencySummary {
    /// 样本数量
    pub count: u64,
    /// 平均延迟（毫秒）
    pub avg_ms: f64,
    /// 最小延迟（毫秒）
    pub min_ms: f64,
    /// 最大延迟（毫秒）
    pub max_ms: f64,
    /// P50 延迟（毫秒）
    pub p50_ms: f64,
    /// P95 延迟（毫秒）
    pub p95_ms: f64,
    /// P99 延迟（毫秒）
    pub p99_ms: f64,
}

/// 命令计时器
///
/// 用于自动记录命令执行时间
pub struct CommandTimer<'a> {
    start: Instant,
    metrics: &'a CacheMetrics,
}

impl<'a> CommandTimer<'a> {
    /// 标记命令成功完成
    pub async fn success(self) {
        let duration = self.start.elapsed();
        self.metrics.record_command_success();
        self.metrics.record_latency(duration).await;
    }

    /// 标记命令失败
    pub async fn failure(self) {
        let duration = self.start.elapsed();
        self.metrics.record_command_failure();
        self.metrics.record_latency(duration).await;
    }

    /// 获取已经过的时间
    pub fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }
}

/// Prometheus 格式导出器
#[derive(Debug)]
pub struct PrometheusExporter<'a> {
    metrics: &'a CacheMetrics,
    prefix: String,
}

impl<'a> PrometheusExporter<'a> {
    /// 创建新的导出器
    pub fn new(metrics: &'a CacheMetrics, prefix: &str) -> Self {
        Self {
            metrics,
            prefix: prefix.to_string(),
        }
    }

    /// 导出为 Prometheus 格式
    pub async fn export(&self) -> String {
        let latency = self.metrics.get_latency_summary().await;
        let p = &self.prefix;

        let mut output = String::new();

        // 命令指标
        output.push_str(&format!(
            "# HELP {p}_commands_total Total number of Redis commands\n"
        ));
        output.push_str(&format!("# TYPE {p}_commands_total counter\n"));
        output.push_str(&format!(
            "{p}_commands_total {}\n",
            self.metrics.get_total_commands()
        ));

        output.push_str(&format!(
            "{p}_commands_successful_total {}\n",
            self.metrics.get_successful_commands()
        ));
        output.push_str(&format!(
            "{p}_commands_failed_total {}\n",
            self.metrics.get_failed_commands()
        ));

        // 缓存命中率
        output.push_str(&format!("# HELP {p}_cache_hits_total Total cache hits\n"));
        output.push_str(&format!("# TYPE {p}_cache_hits_total counter\n"));
        output.push_str(&format!(
            "{p}_cache_hits_total {}\n",
            self.metrics.cache_hits.load(Ordering::Relaxed)
        ));
        output.push_str(&format!(
            "{p}_cache_misses_total {}\n",
            self.metrics.cache_misses.load(Ordering::Relaxed)
        ));

        // 延迟指标
        output.push_str(&format!(
            "# HELP {p}_latency_ms Command latency in milliseconds\n"
        ));
        output.push_str(&format!("# TYPE {p}_latency_ms summary\n"));
        output.push_str(&format!(
            "{p}_latency_ms{{quantile=\"0.5\"}} {:.3}\n",
            latency.p50_ms
        ));
        output.push_str(&format!(
            "{p}_latency_ms{{quantile=\"0.95\"}} {:.3}\n",
            latency.p95_ms
        ));
        output.push_str(&format!(
            "{p}_latency_ms{{quantile=\"0.99\"}} {:.3}\n",
            latency.p99_ms
        ));

        // 连接指标
        output.push_str(&format!(
            "{p}_connection_successes_total {}\n",
            self.metrics.connection_successes.load(Ordering::Relaxed)
        ));
        output.push_str(&format!(
            "{p}_connection_failures_total {}\n",
            self.metrics.connection_failures.load(Ordering::Relaxed)
        ));

        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_metrics_creation() {
        let metrics = CacheMetrics::new();
        assert_eq!(metrics.get_total_commands(), 0);
        assert_eq!(metrics.get_successful_commands(), 0);
    }

    #[test]
    fn test_cache_hit_rate() {
        let metrics = CacheMetrics::new();

        // 无数据时返回 0
        assert_eq!(metrics.get_cache_hit_rate(), 0.0);

        // 记录一些命中和未命中
        metrics.cache_hits.store(80, Ordering::Relaxed);
        metrics.cache_misses.store(20, Ordering::Relaxed);

        assert!((metrics.get_cache_hit_rate() - 0.8).abs() < 0.001);
    }

    #[tokio::test]
    async fn test_latency_recording() {
        let metrics = CacheMetrics::new();

        metrics.record_latency(Duration::from_millis(10)).await;
        metrics.record_latency(Duration::from_millis(20)).await;
        metrics.record_latency(Duration::from_millis(30)).await;

        let summary = metrics.get_latency_summary().await;
        assert_eq!(summary.count, 3);
        assert!((summary.avg_ms - 20.0).abs() < 1.0);
    }

    #[tokio::test]
    async fn test_json_export() {
        let metrics = CacheMetrics::new();
        metrics.record_command_success();
        metrics.cache_hits.store(10, Ordering::Relaxed);

        let json = metrics.to_json().await;
        assert!(json["commands"]["successful"].as_u64().unwrap() >= 1);
    }
}
