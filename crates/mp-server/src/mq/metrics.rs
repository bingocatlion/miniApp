//! 消息队列性能指标模块
//!
//! 提供操作计数、延迟统计等监控指标。

use parking_lot::RwLock;
use std::collections::HashMap;
use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static SEND_FAILURES: [(&str, AtomicU64); 2] =
    [("basu", AtomicU64::new(0)), ("nats", AtomicU64::new(0))];

/// Count the final failure of a send operation for a supported backend.
pub(super) fn record_send_failure(backend: &str) {
    if let Some((_, count)) = SEND_FAILURES.iter().find(|(label, _)| *label == backend) {
        count.fetch_add(1, Ordering::Relaxed);
    }
}

/// Export final failures across all clients in this process.
pub(crate) fn append_send_failure_metrics(output: &mut String) {
    output.push_str(
        "# HELP mp_mq_send_failures_total Message bus send operations that returned a final error\n\
         # TYPE mp_mq_send_failures_total counter\n",
    );
    for (backend, count) in &SEND_FAILURES {
        let count = count.load(Ordering::Relaxed);
        writeln!(
            output,
            "mp_mq_send_failures_total{{backend=\"{backend}\"}} {count}"
        )
        .expect("writing to String succeeds");
    }
}

/// 操作类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MqOperationType {
    /// 发送消息
    Send,
    /// 批量发送
    BatchSend,
    /// 接收消息
    Receive,
    /// 订阅
    Subscribe,
    /// 确认消息
    Ack,
    /// 拒绝消息
    Nack,
    /// 连接
    Connect,
    /// 断开连接
    Disconnect,
    /// 创建主题
    CreateTopic,
    /// 删除主题
    DeleteTopic,
    /// 健康检查
    HealthCheck,
}

impl MqOperationType {
    /// 获取操作名称
    pub fn name(&self) -> &'static str {
        match self {
            MqOperationType::Send => "send",
            MqOperationType::BatchSend => "batch_send",
            MqOperationType::Receive => "receive",
            MqOperationType::Subscribe => "subscribe",
            MqOperationType::Ack => "ack",
            MqOperationType::Nack => "nack",
            MqOperationType::Connect => "connect",
            MqOperationType::Disconnect => "disconnect",
            MqOperationType::CreateTopic => "create_topic",
            MqOperationType::DeleteTopic => "delete_topic",
            MqOperationType::HealthCheck => "health_check",
        }
    }
}

/// 操作统计
#[derive(Debug)]
struct OpStats {
    /// 成功次数
    success_count: AtomicU64,
    /// 失败次数
    failure_count: AtomicU64,
    /// 总耗时（纳秒）
    total_duration_nanos: AtomicU64,
    /// 最小耗时（纳秒）
    min_duration_nanos: AtomicU64,
    /// 最大耗时（纳秒）
    max_duration_nanos: AtomicU64,
}

impl OpStats {
    fn new() -> Self {
        Self {
            success_count: AtomicU64::new(0),
            failure_count: AtomicU64::new(0),
            total_duration_nanos: AtomicU64::new(0),
            min_duration_nanos: AtomicU64::new(u64::MAX),
            max_duration_nanos: AtomicU64::new(0),
        }
    }

    fn record_success(&self, duration: Duration) {
        self.success_count.fetch_add(1, Ordering::Relaxed);
        self.update_duration(duration);
    }

    fn record_failure(&self, duration: Duration) {
        self.failure_count.fetch_add(1, Ordering::Relaxed);
        self.update_duration(duration);
    }

    fn update_duration(&self, duration: Duration) {
        let nanos = duration.as_nanos() as u64;

        self.total_duration_nanos
            .fetch_add(nanos, Ordering::Relaxed);

        // 更新最小值
        let mut min = self.min_duration_nanos.load(Ordering::Relaxed);
        while nanos < min {
            match self.min_duration_nanos.compare_exchange_weak(
                min,
                nanos,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(current) => min = current,
            }
        }

        // 更新最大值
        let mut max = self.max_duration_nanos.load(Ordering::Relaxed);
        while nanos > max {
            match self.max_duration_nanos.compare_exchange_weak(
                max,
                nanos,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(current) => max = current,
            }
        }
    }

    fn snapshot(&self) -> OpStatsSnapshot {
        let success = self.success_count.load(Ordering::Relaxed);
        let failure = self.failure_count.load(Ordering::Relaxed);
        let total_nanos = self.total_duration_nanos.load(Ordering::Relaxed);
        let min_nanos = self.min_duration_nanos.load(Ordering::Relaxed);
        let max_nanos = self.max_duration_nanos.load(Ordering::Relaxed);

        let total_count = success + failure;

        OpStatsSnapshot {
            success_count: success,
            failure_count: failure,
            total_duration: Duration::from_nanos(total_nanos),
            avg_duration: Duration::from_nanos(total_nanos.checked_div(total_count).unwrap_or(0)),
            min_duration: if min_nanos == u64::MAX {
                Duration::ZERO
            } else {
                Duration::from_nanos(min_nanos)
            },
            max_duration: Duration::from_nanos(max_nanos),
            success_rate: if total_count > 0 {
                (success as f64 / total_count as f64) * 100.0
            } else {
                0.0
            },
        }
    }
}

/// 操作统计快照
#[derive(Debug, Clone)]
pub struct OpStatsSnapshot {
    /// 成功次数
    pub success_count: u64,
    /// 失败次数
    pub failure_count: u64,
    /// 总耗时
    pub total_duration: Duration,
    /// 平均耗时
    pub avg_duration: Duration,
    /// 最小耗时
    pub min_duration: Duration,
    /// 最大耗时
    pub max_duration: Duration,
    /// 成功率（百分比）
    pub success_rate: f64,
}

/// 延迟直方图
#[derive(Debug)]
pub struct LatencyHistogram {
    /// 直方图桶（延迟范围 -> 计数）
    buckets: RwLock<HashMap<u64, u64>>,
    /// 桶边界（毫秒）
    bucket_boundaries: Vec<u64>,
}

impl LatencyHistogram {
    /// 创建延迟直方图
    pub fn new() -> Self {
        Self::with_boundaries(vec![1, 5, 10, 25, 50, 100, 250, 500, 1000, 2500, 5000])
    }

    /// 使用自定义边界创建
    pub fn with_boundaries(boundaries: Vec<u64>) -> Self {
        Self {
            buckets: RwLock::new(HashMap::new()),
            bucket_boundaries: boundaries,
        }
    }

    /// 记录延迟
    pub fn record(&self, duration: Duration) {
        let millis = duration.as_millis() as u64;

        // 找到对应的桶
        let bucket = self
            .bucket_boundaries
            .iter()
            .find(|&&boundary| millis <= boundary)
            .copied()
            .unwrap_or(u64::MAX);

        let mut buckets = self.buckets.write();
        *buckets.entry(bucket).or_insert(0) += 1;
    }

    /// 获取直方图快照
    pub fn snapshot(&self) -> HashMap<u64, u64> {
        self.buckets.read().clone()
    }

    /// 获取百分位数
    pub fn percentile(&self, p: f64) -> Option<Duration> {
        let buckets = self.buckets.read();
        let total: u64 = buckets.values().sum();

        if total == 0 {
            return None;
        }

        let target = (total as f64 * p / 100.0) as u64;
        let mut cumulative = 0u64;

        for &boundary in &self.bucket_boundaries {
            if let Some(&count) = buckets.get(&boundary) {
                cumulative += count;
                if cumulative >= target {
                    return Some(Duration::from_millis(boundary));
                }
            }
        }

        None
    }
}

impl Default for LatencyHistogram {
    fn default() -> Self {
        Self::new()
    }
}

/// 消息队列指标收集器
#[derive(Debug)]
pub struct MqMetrics {
    /// 操作统计
    stats: RwLock<HashMap<MqOperationType, OpStats>>,
    /// 消息大小统计（字节）
    total_bytes_sent: AtomicU64,
    total_bytes_received: AtomicU64,
    /// 连接统计
    active_connections: AtomicU64,
    total_connections: AtomicU64,
    /// 延迟直方图
    latency_histogram: LatencyHistogram,
    /// 创建时间
    created_at: Instant,
}

impl MqMetrics {
    /// 创建指标收集器
    pub fn new() -> Self {
        Self {
            stats: RwLock::new(HashMap::new()),
            total_bytes_sent: AtomicU64::new(0),
            total_bytes_received: AtomicU64::new(0),
            active_connections: AtomicU64::new(0),
            total_connections: AtomicU64::new(0),
            latency_histogram: LatencyHistogram::new(),
            created_at: Instant::now(),
        }
    }

    /// 记录操作成功
    pub fn record_success(&self, op_type: MqOperationType, duration: Duration) {
        let mut stats = self.stats.write();
        let op_stats = stats.entry(op_type).or_insert_with(OpStats::new);
        op_stats.record_success(duration);

        // 记录延迟
        self.latency_histogram.record(duration);
    }

    /// 记录操作失败
    pub fn record_failure(&self, op_type: MqOperationType, duration: Duration) {
        let mut stats = self.stats.write();
        let op_stats = stats.entry(op_type).or_insert_with(OpStats::new);
        op_stats.record_failure(duration);
    }

    /// 记录发送字节数
    pub fn record_bytes_sent(&self, bytes: u64) {
        self.total_bytes_sent.fetch_add(bytes, Ordering::Relaxed);
    }

    /// 记录接收字节数
    pub fn record_bytes_received(&self, bytes: u64) {
        self.total_bytes_received
            .fetch_add(bytes, Ordering::Relaxed);
    }

    /// 增加活跃连接数
    pub fn increment_active_connections(&self) {
        self.active_connections.fetch_add(1, Ordering::Relaxed);
        self.total_connections.fetch_add(1, Ordering::Relaxed);
    }

    /// 减少活跃连接数
    pub fn decrement_active_connections(&self) {
        self.active_connections.fetch_sub(1, Ordering::Relaxed);
    }

    /// 获取指标快照
    pub fn snapshot(&self) -> MetricsSnapshot {
        let stats = self.stats.read();
        let mut op_snapshots = HashMap::new();

        for (&op_type, op_stats) in stats.iter() {
            op_snapshots.insert(op_type, op_stats.snapshot());
        }

        MetricsSnapshot {
            op_stats: op_snapshots,
            total_bytes_sent: self.total_bytes_sent.load(Ordering::Relaxed),
            total_bytes_received: self.total_bytes_received.load(Ordering::Relaxed),
            active_connections: self.active_connections.load(Ordering::Relaxed),
            total_connections: self.total_connections.load(Ordering::Relaxed),
            latency_histogram: self.latency_histogram.snapshot(),
            uptime: self.created_at.elapsed(),
        }
    }

    /// 重置所有指标
    pub fn reset(&self) {
        self.stats.write().clear();
        self.total_bytes_sent.store(0, Ordering::Relaxed);
        self.total_bytes_received.store(0, Ordering::Relaxed);
        self.latency_histogram.buckets.write().clear();
    }

    /// 获取 P50 延迟
    pub fn p50_latency(&self) -> Option<Duration> {
        self.latency_histogram.percentile(50.0)
    }

    /// 获取 P95 延迟
    pub fn p95_latency(&self) -> Option<Duration> {
        self.latency_histogram.percentile(95.0)
    }

    /// 获取 P99 延迟
    pub fn p99_latency(&self) -> Option<Duration> {
        self.latency_histogram.percentile(99.0)
    }
}

impl Default for MqMetrics {
    fn default() -> Self {
        Self::new()
    }
}

/// 指标快照
#[derive(Debug, Clone)]
pub struct MetricsSnapshot {
    /// 操作统计
    pub op_stats: HashMap<MqOperationType, OpStatsSnapshot>,
    /// 总发送字节数
    pub total_bytes_sent: u64,
    /// 总接收字节数
    pub total_bytes_received: u64,
    /// 活跃连接数
    pub active_connections: u64,
    /// 总连接数
    pub total_connections: u64,
    /// 延迟直方图
    pub latency_histogram: HashMap<u64, u64>,
    /// 运行时间
    pub uptime: Duration,
}

impl MetricsSnapshot {
    /// 打印摘要
    pub fn print_summary(&self) {
        println!("=== Message Queue Metrics ===");
        println!("Uptime: {:?}", self.uptime);
        println!(
            "Connections: {} active / {} total",
            self.active_connections, self.total_connections
        );
        println!(
            "Bytes sent: {} / received: {}",
            self.total_bytes_sent, self.total_bytes_received
        );
        println!("\nOperation Statistics:");

        for (op_type, stats) in &self.op_stats {
            println!("  {:?}:", op_type);
            println!(
                "    Success: {} / Failure: {} (Success rate: {:.2}%)",
                stats.success_count, stats.failure_count, stats.success_rate
            );
            println!(
                "    Latency: avg={:?}, min={:?}, max={:?}",
                stats.avg_duration, stats.min_duration, stats.max_duration
            );
        }
    }
}

/// 指标计时器
pub struct MetricsTimer {
    start: Instant,
    metrics: std::sync::Arc<MqMetrics>,
    op_type: MqOperationType,
}

impl MetricsTimer {
    /// 创建计时器
    pub fn new(metrics: std::sync::Arc<MqMetrics>, op_type: MqOperationType) -> Self {
        Self {
            start: Instant::now(),
            metrics,
            op_type,
        }
    }

    /// 记录成功
    pub fn success(self) {
        let duration = self.start.elapsed();
        self.metrics.record_success(self.op_type, duration);
    }

    /// 记录失败
    pub fn failure(self) {
        let duration = self.start.elapsed();
        self.metrics.record_failure(self.op_type, duration);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_op_stats() {
        let stats = OpStats::new();

        stats.record_success(Duration::from_millis(10));
        stats.record_success(Duration::from_millis(20));
        stats.record_failure(Duration::from_millis(30));

        let snapshot = stats.snapshot();
        assert_eq!(snapshot.success_count, 2);
        assert_eq!(snapshot.failure_count, 1);
        assert_eq!(snapshot.min_duration.as_millis(), 10);
        assert_eq!(snapshot.max_duration.as_millis(), 30);
    }

    #[test]
    fn test_latency_histogram() {
        let histogram = LatencyHistogram::new();

        histogram.record(Duration::from_millis(5));
        histogram.record(Duration::from_millis(15));
        histogram.record(Duration::from_millis(150));

        let snapshot = histogram.snapshot();
        assert!(snapshot.len() > 0);
    }

    #[test]
    fn test_mq_metrics() {
        let metrics = MqMetrics::new();

        metrics.record_success(MqOperationType::Send, Duration::from_millis(10));
        metrics.record_bytes_sent(1024);
        metrics.increment_active_connections();

        let snapshot = metrics.snapshot();
        assert_eq!(snapshot.total_bytes_sent, 1024);
        assert_eq!(snapshot.active_connections, 1);
        assert!(snapshot.op_stats.contains_key(&MqOperationType::Send));
    }

    #[test]
    fn test_metrics_timer() {
        let metrics = std::sync::Arc::new(MqMetrics::new());

        let timer = MetricsTimer::new(metrics.clone(), MqOperationType::Send);
        std::thread::sleep(Duration::from_millis(1));
        timer.success();

        let snapshot = metrics.snapshot();
        let send_stats = snapshot.op_stats.get(&MqOperationType::Send).unwrap();
        assert_eq!(send_stats.success_count, 1);
    }
}
