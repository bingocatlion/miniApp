//! Updates 性能测试框架（P14-1）。
//!
//! 目标：
//! - 提供不依赖第三方 benchmark 框架的可复用基线；
//! - 支持 warmup + measurement 两阶段；
//! - 输出吞吐、延迟分位（P50/P95/P99）与可读报告。

use std::time::{Duration, Instant};

/// 基准测试配置。
#[derive(Debug, Clone)]
pub struct BenchmarkConfig {
    /// 预热迭代次数（不计入统计）。
    pub warmup_iterations: u32,
    /// 正式测量迭代次数（计入统计）。
    pub measurement_iterations: u32,
}

impl Default for BenchmarkConfig {
    fn default() -> Self {
        Self {
            warmup_iterations: 200,
            measurement_iterations: 2_000,
        }
    }
}

/// 单次 benchmark 的延迟统计结果（单位：微秒）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LatencySummary {
    pub min_us: f64,
    pub max_us: f64,
    pub avg_us: f64,
    pub p50_us: f64,
    pub p95_us: f64,
    pub p99_us: f64,
}

/// 单次 benchmark 输出。
#[derive(Debug, Clone, PartialEq)]
pub struct BenchmarkResult {
    pub name: String,
    pub warmup_iterations: u32,
    pub measurement_iterations: u32,
    pub total_duration: Duration,
    pub throughput_ops_per_sec: f64,
    pub latency: LatencySummary,
}

/// 基准用例抽象。
pub trait BenchmarkCase {
    /// 用例名称（用于报告展示）。
    fn name(&self) -> &str;
    /// 执行一次迭代。
    fn run_iteration(&mut self) -> Result<(), String>;
}

/// 一组 benchmark 结果。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BenchmarkSuiteReport {
    pub results: Vec<BenchmarkResult>,
}

impl BenchmarkSuiteReport {
    /// 生成 Markdown 报告文本，便于落地到文档或 CI artifact。
    pub fn to_markdown(&self) -> String {
        let mut lines = vec![
            "# Updates Benchmark Report".to_string(),
            String::new(),
            "| Case | Warmup | Measure | Throughput (ops/s) | Avg(us) | P50(us) | P95(us) | P99(us) |"
                .to_string(),
            "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |".to_string(),
        ];
        for result in &self.results {
            lines.push(format!(
                "| {} | {} | {} | {:.2} | {:.3} | {:.3} | {:.3} | {:.3} |",
                result.name,
                result.warmup_iterations,
                result.measurement_iterations,
                result.throughput_ops_per_sec,
                result.latency.avg_us,
                result.latency.p50_us,
                result.latency.p95_us,
                result.latency.p99_us
            ));
        }
        lines.join("\n")
    }
}

/// 执行单个 benchmark 用例。
pub fn run_benchmark_case(
    case: &mut dyn BenchmarkCase,
    config: &BenchmarkConfig,
) -> Result<BenchmarkResult, String> {
    if config.measurement_iterations == 0 {
        return Err("measurement_iterations must be > 0".to_string());
    }

    for _ in 0..config.warmup_iterations {
        case.run_iteration()?;
    }

    let mut samples_ns = Vec::with_capacity(config.measurement_iterations as usize);
    let benchmark_start = Instant::now();
    for _ in 0..config.measurement_iterations {
        let start = Instant::now();
        case.run_iteration()?;
        samples_ns.push(start.elapsed().as_nanos() as f64);
    }
    let total_duration = benchmark_start.elapsed();

    let latency = compute_latency_summary_us(&samples_ns);
    let throughput = if total_duration.is_zero() {
        0.0
    } else {
        config.measurement_iterations as f64 / total_duration.as_secs_f64()
    };

    Ok(BenchmarkResult {
        name: case.name().to_string(),
        warmup_iterations: config.warmup_iterations,
        measurement_iterations: config.measurement_iterations,
        total_duration,
        throughput_ops_per_sec: throughput,
        latency,
    })
}

/// 执行多个 benchmark 用例并汇总报告。
pub fn run_benchmark_suite(
    cases: &mut [&mut dyn BenchmarkCase],
    config: &BenchmarkConfig,
) -> Result<BenchmarkSuiteReport, String> {
    let mut report = BenchmarkSuiteReport::default();
    for case in cases {
        report.results.push(run_benchmark_case(*case, config)?);
    }
    Ok(report)
}

fn compute_latency_summary_us(samples_ns: &[f64]) -> LatencySummary {
    if samples_ns.is_empty() {
        return LatencySummary {
            min_us: 0.0,
            max_us: 0.0,
            avg_us: 0.0,
            p50_us: 0.0,
            p95_us: 0.0,
            p99_us: 0.0,
        };
    }

    let mut sorted = samples_ns.to_vec();
    sorted.sort_by(|left, right| left.total_cmp(right));
    let sum_ns: f64 = sorted.iter().sum();
    let to_us = |ns: f64| ns / 1_000.0;

    LatencySummary {
        min_us: to_us(sorted[0]),
        max_us: to_us(*sorted.last().unwrap_or(&0.0)),
        avg_us: to_us(sum_ns / sorted.len() as f64),
        p50_us: to_us(percentile_value(&sorted, 50.0)),
        p95_us: to_us(percentile_value(&sorted, 95.0)),
        p99_us: to_us(percentile_value(&sorted, 99.0)),
    }
}

fn percentile_value(sorted_samples: &[f64], percentile: f64) -> f64 {
    if sorted_samples.is_empty() {
        return 0.0;
    }
    let bounded = percentile.clamp(0.0, 100.0);
    let rank = (bounded / 100.0) * (sorted_samples.len().saturating_sub(1) as f64);
    let lower_idx = rank.floor() as usize;
    let upper_idx = rank.ceil() as usize;
    if lower_idx == upper_idx {
        return sorted_samples[lower_idx];
    }
    let fraction = rank - lower_idx as f64;
    sorted_samples[lower_idx] * (1.0 - fraction) + sorted_samples[upper_idx] * fraction
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};
    use std::thread;

    use im_protocol::protocol::{updates_difference, UkUpdate, UpdatesGetDifferenceRequest};

    use super::{
        run_benchmark_case, run_benchmark_suite, BenchmarkCase, BenchmarkConfig,
        BenchmarkSuiteReport,
    };
    use crate::updates::backends::memory::MemoryPtsCounter;
    use crate::updates::backends::memory::{MemoryQtsCounter, MemorySeqCounter};
    use crate::updates::manager::UpdatesManager;
    use crate::updates::traits::counters::PtsCounter;
    use crate::updates::traits::counters::{QtsCounter, SeqCounter};
    use crate::updates::types::UpdatePartitionKey;

    #[derive(Default)]
    struct IncrementCase {
        name: &'static str,
        value: usize,
    }

    struct PtsWriteThroughputCase {
        manager: UpdatesManager,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        next_pts: i64,
        next_seq: i64,
    }

    struct GetDifferenceLatencyCase {
        manager: UpdatesManager,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        request: UpdatesGetDifferenceRequest,
    }

    struct MemoryPtsCounterCase {
        counter: MemoryPtsCounter,
        key: UpdatePartitionKey,
    }

    struct MemoryQtsCounterCase {
        counter: MemoryQtsCounter,
        key: UpdatePartitionKey,
    }

    struct MemorySeqCounterCase {
        counter: MemorySeqCounter,
        key: UpdatePartitionKey,
    }

    struct ChannelWriteThroughputCase {
        manager: UpdatesManager,
        app_id: i64,
        channel_id: i64,
        device_id: i64,
        next_pts: i64,
        next_seq: i64,
    }

    impl PtsWriteThroughputCase {
        fn new() -> Self {
            Self {
                manager: UpdatesManager::from_config(Default::default()),
                app_id: 9,
                user_id: 42,
                device_id: 7,
                next_pts: 0,
                next_seq: 0,
            }
        }
    }

    impl GetDifferenceLatencyCase {
        fn new(seed_messages: i64, pts_limit: i32) -> Self {
            let manager = UpdatesManager::from_config(Default::default());
            let app_id = 11;
            let user_id = 77;
            let device_id = 5;
            for index in 1..=seed_messages {
                manager.record_user_update_for_app_device(
                    app_id,
                    user_id,
                    device_id,
                    index,
                    index,
                    UkUpdate { kind: None },
                );
            }
            Self {
                manager,
                app_id,
                user_id,
                device_id,
                request: UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: Some(pts_limit),
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: Some(pts_limit),
                    ..Default::default()
                },
            }
        }
    }

    impl MemoryPtsCounterCase {
        fn new() -> Self {
            Self {
                counter: MemoryPtsCounter::default(),
                key: UpdatePartitionKey::User {
                    app_id: 1001,
                    user_id: 42,
                },
            }
        }
    }

    impl MemoryQtsCounterCase {
        fn new() -> Self {
            Self {
                counter: MemoryQtsCounter::default(),
                key: UpdatePartitionKey::User {
                    app_id: 1001,
                    user_id: 42,
                },
            }
        }
    }

    impl MemorySeqCounterCase {
        fn new() -> Self {
            Self {
                counter: MemorySeqCounter::default(),
                key: UpdatePartitionKey::User {
                    app_id: 1001,
                    user_id: 42,
                },
            }
        }
    }

    impl ChannelWriteThroughputCase {
        fn new() -> Self {
            Self {
                manager: UpdatesManager::from_config(Default::default()),
                app_id: 9,
                channel_id: 100,
                device_id: 7,
                next_pts: 0,
                next_seq: 0,
            }
        }
    }

    impl BenchmarkCase for PtsWriteThroughputCase {
        fn name(&self) -> &str {
            "pts_write_throughput_memory"
        }

        fn run_iteration(&mut self) -> Result<(), String> {
            self.next_pts += 1;
            self.next_seq += 1;
            self.manager.record_user_update_for_app_device(
                self.app_id,
                self.user_id,
                self.device_id,
                self.next_pts,
                self.next_seq,
                UkUpdate { kind: None },
            );
            Ok(())
        }
    }

    impl BenchmarkCase for GetDifferenceLatencyCase {
        fn name(&self) -> &str {
            "get_difference_latency_memory"
        }

        fn run_iteration(&mut self) -> Result<(), String> {
            let result = self
                .manager
                .compute_get_difference(self.app_id, self.user_id, self.device_id, &self.request)
                .map_err(|error| error.to_string())?;
            match result.kind {
                Some(updates_difference::Kind::UpdatesDifference(_))
                | Some(updates_difference::Kind::UpdatesDifferenceSlice(_))
                | Some(updates_difference::Kind::UpdatesDifferenceEmpty(_)) => Ok(()),
                other => Err(format!("unexpected getDifference result kind: {:?}", other)),
            }
        }
    }

    impl BenchmarkCase for MemoryPtsCounterCase {
        fn name(&self) -> &str {
            "pts_counter_memory"
        }

        fn run_iteration(&mut self) -> Result<(), String> {
            let _ = self.counter.next_pts(self.key);
            Ok(())
        }
    }

    impl BenchmarkCase for MemoryQtsCounterCase {
        fn name(&self) -> &str {
            "qts_counter_memory"
        }

        fn run_iteration(&mut self) -> Result<(), String> {
            let _ = self.counter.next_qts(self.key);
            Ok(())
        }
    }

    impl BenchmarkCase for MemorySeqCounterCase {
        fn name(&self) -> &str {
            "seq_counter_memory"
        }

        fn run_iteration(&mut self) -> Result<(), String> {
            let _ = self.counter.next_seq(self.key);
            Ok(())
        }
    }

    impl BenchmarkCase for ChannelWriteThroughputCase {
        fn name(&self) -> &str {
            "channel_write_throughput_memory"
        }

        fn run_iteration(&mut self) -> Result<(), String> {
            self.next_pts += 1;
            self.next_seq += 1;
            self.manager.record_channel_update_for_app_device(
                self.app_id,
                self.channel_id,
                self.device_id,
                self.next_pts,
                self.next_seq,
                UkUpdate { kind: None },
            );
            Ok(())
        }
    }

    impl IncrementCase {
        fn new(name: &'static str) -> Self {
            Self { name, value: 0 }
        }
    }

    impl BenchmarkCase for IncrementCase {
        fn name(&self) -> &str {
            self.name
        }

        fn run_iteration(&mut self) -> Result<(), String> {
            self.value += 1;
            Ok(())
        }
    }

    #[test]
    fn benchmark_case_counts_warmup_and_measure_iterations() {
        let mut case = IncrementCase::new("increment");
        let config = BenchmarkConfig {
            warmup_iterations: 3,
            measurement_iterations: 7,
        };
        let result = run_benchmark_case(&mut case, &config).expect("benchmark should succeed");
        assert_eq!(result.warmup_iterations, 3);
        assert_eq!(result.measurement_iterations, 7);
        assert_eq!(case.value, 10);
        assert!(result.throughput_ops_per_sec >= 0.0);
    }

    #[test]
    fn benchmark_suite_runs_multiple_cases_and_generates_markdown() {
        let mut a = IncrementCase::new("case-a");
        let mut b = IncrementCase::new("case-b");
        let config = BenchmarkConfig {
            warmup_iterations: 1,
            measurement_iterations: 5,
        };
        let mut cases: [&mut dyn BenchmarkCase; 2] = [&mut a, &mut b];
        let report: BenchmarkSuiteReport =
            run_benchmark_suite(&mut cases, &config).expect("suite should succeed");
        assert_eq!(report.results.len(), 2);
        let markdown = report.to_markdown();
        assert!(markdown.contains("Updates Benchmark Report"));
        assert!(markdown.contains("case-a"));
        assert!(markdown.contains("case-b"));
    }

    #[test]
    fn benchmark_case_rejects_zero_measurement_iterations() {
        let mut case = IncrementCase::new("invalid");
        let config = BenchmarkConfig {
            warmup_iterations: 1,
            measurement_iterations: 0,
        };
        let error =
            run_benchmark_case(&mut case, &config).expect_err("should reject invalid config");
        assert!(error.contains("measurement_iterations"));
    }

    #[test]
    fn pts_write_throughput_benchmark_reaches_target_over_10k_ops_per_sec() {
        let mut case = PtsWriteThroughputCase::new();
        let config = BenchmarkConfig {
            warmup_iterations: 1_000,
            measurement_iterations: 20_000,
        };
        let result = run_benchmark_case(&mut case, &config).expect("benchmark should succeed");
        assert!(
            result.throughput_ops_per_sec >= 10_000.0,
            "pts throughput should be >= 10000 ops/s, actual: {:.2}",
            result.throughput_ops_per_sec
        );
    }

    #[test]
    fn get_difference_latency_benchmark_keeps_p50_under_50ms_and_p99_under_200ms() {
        let mut case = GetDifferenceLatencyCase::new(256, 128);
        let config = BenchmarkConfig {
            warmup_iterations: 300,
            measurement_iterations: 5_000,
        };
        let result = run_benchmark_case(&mut case, &config).expect("benchmark should succeed");
        let p50_ms = result.latency.p50_us / 1_000.0;
        let p99_ms = result.latency.p99_us / 1_000.0;
        assert!(
            p50_ms < 50.0,
            "getDifference P50 should be < 50ms, actual: {:.3}ms",
            p50_ms
        );
        assert!(
            p99_ms < 200.0,
            "getDifference P99 should be < 200ms, actual: {:.3}ms",
            p99_ms
        );
    }

    #[test]
    fn backend_matrix_benchmark_outputs_memory_counter_rows() {
        let config = BenchmarkConfig {
            warmup_iterations: 200,
            measurement_iterations: 2_000,
        };

        let mut memory = MemoryPtsCounterCase::new();
        let mut qts = MemoryQtsCounterCase::new();
        let mut seq = MemorySeqCounterCase::new();

        let mut cases: Vec<&mut dyn BenchmarkCase> = vec![&mut memory, &mut qts, &mut seq];

        let report = run_benchmark_suite(&mut cases, &config).expect("suite should succeed");
        let markdown = report.to_markdown();

        assert!(markdown.contains("pts_counter_memory"));
        assert!(markdown.contains("qts_counter_memory"));
        assert!(markdown.contains("seq_counter_memory"));

        assert!(
            report
                .results
                .iter()
                .all(|result| result.throughput_ops_per_sec > 0.0),
            "every backend row should have positive throughput"
        );
    }

    #[test]
    fn channel_write_throughput_benchmark_reaches_target_over_10k_ops_per_sec() {
        let mut case = ChannelWriteThroughputCase::new();
        let config = BenchmarkConfig {
            warmup_iterations: 500,
            measurement_iterations: 10_000,
        };
        let result = run_benchmark_case(&mut case, &config).expect("benchmark should succeed");
        assert!(
            result.throughput_ops_per_sec >= 10_000.0,
            "channel throughput should be >= 10000 ops/s, actual: {:.2}",
            result.throughput_ops_per_sec
        );
    }

    #[test]
    fn qts_counter_benchmark_keeps_p99_under_1ms() {
        let mut case = MemoryQtsCounterCase::new();
        let config = BenchmarkConfig {
            warmup_iterations: 200,
            measurement_iterations: 5_000,
        };
        let result = run_benchmark_case(&mut case, &config).expect("benchmark should succeed");
        let p99_ms = result.latency.p99_us / 1_000.0;
        assert!(
            p99_ms < 1.0,
            "QTS counter P99 should be < 1ms, actual: {:.3}ms",
            p99_ms
        );
    }

    #[test]
    fn concurrent_write_stress_handles_1000_users_simultaneously() {
        let manager = Arc::new(UpdatesManager::from_config(Default::default()));
        let app_id = 21;
        let device_id = 1;
        let concurrent_users = 1_000usize;
        let start_barrier = Arc::new(Barrier::new(concurrent_users + 1));
        let mut handles = Vec::with_capacity(concurrent_users);

        for offset in 0..concurrent_users {
            let manager = Arc::clone(&manager);
            let barrier = Arc::clone(&start_barrier);
            handles.push(thread::spawn(move || {
                let user_id = 500_000 + offset as i64;
                barrier.wait();
                let seeded = manager.next_user_state(user_id);
                let _ = manager.write_pts_update(
                    app_id,
                    user_id,
                    device_id,
                    seeded.pts,
                    seeded.seq,
                    UkUpdate { kind: None },
                );
            }));
        }

        start_barrier.wait();
        for handle in handles {
            handle
                .join()
                .expect("concurrent writer thread should not panic");
        }

        for offset in 0..concurrent_users {
            let user_id = 500_000 + offset as i64;
            let state = manager.compute_get_state(app_id, user_id, device_id);
            assert_eq!(state.pts, 1, "user {user_id} should have pts=1");
            assert_eq!(state.seq, 1, "user {user_id} should have seq=1");
        }
    }
}
