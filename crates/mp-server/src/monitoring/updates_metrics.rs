use std::fmt::Write;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::RwLock;

use crate::updates::backlog::MqBacklogSnapshot;
use crate::updates::push::ExternalPushRetryWorkerReport;

const UPDATES_DURATION_BUCKETS_MS: [(&str, u64); 11] = [
    ("0.005", 5),
    ("0.01", 10),
    ("0.025", 25),
    ("0.05", 50),
    ("0.1", 100),
    ("0.25", 250),
    ("0.5", 500),
    ("1", 1000),
    ("2.5", 2500),
    ("5", 5000),
    ("10", 10000),
];

fn write_prometheus_metric(
    output: &mut String,
    name: &str,
    help: &str,
    metric_type: &str,
    value: impl std::fmt::Display,
) {
    let _ = writeln!(output, "# HELP {} {}", name, help);
    let _ = writeln!(output, "# TYPE {} {}", name, metric_type);
    let _ = writeln!(output, "{} {}", name, value);
}

fn write_prometheus_metric_header(output: &mut String, name: &str, help: &str, metric_type: &str) {
    let _ = writeln!(output, "# HELP {} {}", name, help);
    let _ = writeln!(output, "# TYPE {} {}", name, metric_type);
}

fn record_duration_buckets(buckets: &[AtomicU64], latency_ms: u64) {
    for (bucket, (_, upper_bound_ms)) in buckets.iter().zip(UPDATES_DURATION_BUCKETS_MS.iter()) {
        if latency_ms <= *upper_bound_ms {
            bucket.fetch_add(1, Ordering::Relaxed);
        }
    }
}

fn write_duration_histogram(
    output: &mut String,
    name: &str,
    help: &str,
    buckets: &[AtomicU64],
    count: u64,
    sum_seconds: f64,
) {
    write_prometheus_metric_header(output, name, help, "histogram");
    for (bucket, (label, _)) in buckets.iter().zip(UPDATES_DURATION_BUCKETS_MS.iter()) {
        let _ = writeln!(
            output,
            "{}_bucket{{le=\"{}\"}} {}",
            name,
            label,
            bucket.load(Ordering::Relaxed)
        );
    }
    let _ = writeln!(output, "{}_bucket{{le=\"+Inf\"}} {}", name, count);
    let _ = writeln!(output, "{}_count {}", name, count);
    let _ = writeln!(output, "{}_sum {:.6}", name, sum_seconds);
}

fn escape_prometheus_label(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

fn backlog_snapshot_labels(snapshot: &MqBacklogSnapshot) -> String {
    format!(
        "backend=\"{}\",topic=\"{}\",consumer_group=\"{}\"",
        escape_prometheus_label(snapshot.backend),
        escape_prometheus_label(&snapshot.topic),
        escape_prometheus_label(snapshot.consumer_group.as_deref().unwrap_or(""))
    )
}

fn write_prometheus_labeled_metric(
    output: &mut String,
    name: &str,
    help: &str,
    metric_type: &str,
    labels: &str,
    value: impl std::fmt::Display,
) {
    let _ = writeln!(output, "# HELP {} {}", name, help);
    let _ = writeln!(output, "# TYPE {} {}", name, metric_type);
    let _ = writeln!(output, "{}{{{}}} {}", name, labels, value);
}

/// Updates 子系统指标集合。
///
/// 分组覆盖：
/// - 写入：PTS/QTS/Channel
/// - 同步：getDifference/getChannelDifference 延迟
/// - 清理：pending/executed/failed
/// - 事件总线：published/consumed/dead-letter
#[derive(Default)]
pub struct UpdatesMetrics {
    pub write_pts_total: AtomicU64,
    pub write_qts_total: AtomicU64,
    pub write_channel_total: AtomicU64,

    pub sync_get_difference_total: AtomicU64,
    pub sync_get_difference_latency_total_ms: AtomicU64,
    pub sync_get_difference_duration_buckets: [AtomicU64; UPDATES_DURATION_BUCKETS_MS.len()],
    pub sync_get_channel_difference_total: AtomicU64,
    pub sync_get_channel_difference_latency_total_ms: AtomicU64,
    pub sync_get_channel_difference_duration_buckets:
        [AtomicU64; UPDATES_DURATION_BUCKETS_MS.len()],

    pub cleanup_pending_tasks: AtomicUsize,
    pub cleanup_executed_total: AtomicU64,
    pub cleanup_failed_total: AtomicU64,

    pub event_bus_published_total: AtomicU64,
    pub event_bus_publish_failed_total: AtomicU64,
    pub event_bus_consumed_total: AtomicU64,
    pub event_bus_dead_letter_total: AtomicU64,
    pub event_bus_dead_letter_queue_size: AtomicUsize,

    pub push_delivered_total: AtomicU64,
    pub push_failed_total: AtomicU64,
    pub external_push_retry_due_total: AtomicU64,
    pub external_push_retry_claimed_total: AtomicU64,
    pub external_push_retry_succeeded_total: AtomicU64,
    pub external_push_retry_rescheduled_total: AtomicU64,
    pub external_push_retry_terminal_total: AtomicU64,
    pub external_push_retry_missing_token_total: AtomicU64,
    pub external_push_retry_missing_provider_total: AtomicU64,

    pub l0_realtime_sent_total: AtomicU64,
    pub l0_realtime_dropped_total: AtomicU64,
    pub l1_write_total: AtomicU64,
    pub l1_ack_total: AtomicU64,
    pub l1_replay_total: AtomicU64,
    pub l1_queue_size: AtomicUsize,
    pub l1_gc_lag_seconds: AtomicU64,
    pub pts_advance_count_total: AtomicU64,
    pub qts_advance_count_total: AtomicU64,
    pub get_difference_too_long_total: AtomicU64,
    pub channel_pts_advance_count_total: AtomicU64,
    pub get_channel_difference_too_long_total: AtomicU64,
    pub event_dedup_claimed_total: AtomicU64,
    pub event_dedup_duplicate_total: AtomicU64,
    pub event_dedup_error_total: AtomicU64,
    pub counter_segment_lease_total: AtomicU64,
    pub counter_recovery_jump_total: AtomicU64,
    pub counter_alloc_redis_total: AtomicU64,
    pub counter_alloc_db_total: AtomicU64,

    pub device_online_total: AtomicU64,
    pub device_offline_total: AtomicU64,
    pub device_logout_total: AtomicU64,

    pub dialog_recompute_total: AtomicU64,
    pub dialog_recompute_duration_total_us: AtomicU64,
    pub dialog_unread_recompute_total: AtomicU64,
    pub dialog_unread_recompute_duration_total_us: AtomicU64,
    pub dialog_delete_update_sync_visibility_write_failed_total: AtomicU64,
    pub dialog_delete_update_write_failed_total: AtomicU64,
    pub backlog_current: AtomicUsize,
    pub backlog_snapshot: RwLock<Option<MqBacklogSnapshot>>,

    /// WAL 健康状态：1 = healthy, 0 = degraded/unknown。
    pub storage_wal_healthy: AtomicU64,
    /// 上次 WAL checkpoint 距今的秒数（由外部探针定期更新）。
    pub storage_last_checkpoint_age_seconds: AtomicU64,
}

impl UpdatesMetrics {
    pub fn record_pts_write(&self) {
        self.write_pts_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_qts_write(&self) {
        self.write_qts_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_channel_write(&self) {
        self.write_channel_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_get_difference_latency_ms(&self, latency_ms: u64) {
        self.sync_get_difference_total
            .fetch_add(1, Ordering::Relaxed);
        self.sync_get_difference_latency_total_ms
            .fetch_add(latency_ms, Ordering::Relaxed);
        record_duration_buckets(&self.sync_get_difference_duration_buckets, latency_ms);
    }

    pub fn record_get_channel_difference_latency_ms(&self, latency_ms: u64) {
        self.sync_get_channel_difference_total
            .fetch_add(1, Ordering::Relaxed);
        self.sync_get_channel_difference_latency_total_ms
            .fetch_add(latency_ms, Ordering::Relaxed);
        record_duration_buckets(
            &self.sync_get_channel_difference_duration_buckets,
            latency_ms,
        );
    }

    pub fn set_cleanup_pending_tasks(&self, pending: usize) {
        self.cleanup_pending_tasks.store(pending, Ordering::Relaxed);
    }

    pub fn record_cleanup_executed(&self) {
        self.cleanup_executed_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_cleanup_failed(&self) {
        self.cleanup_failed_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_event_bus_published(&self) {
        self.event_bus_published_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_event_bus_publish_failed(&self) {
        self.event_bus_publish_failed_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_event_bus_consumed(&self) {
        self.event_bus_consumed_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_event_bus_dead_letter(&self) {
        self.event_bus_dead_letter_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn set_event_bus_dead_letter_queue_size(&self, queue_size: usize) {
        self.event_bus_dead_letter_queue_size
            .store(queue_size, Ordering::Relaxed);
    }

    pub fn record_push_delivered(&self) {
        self.push_delivered_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_push_failed(&self) {
        self.push_failed_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_external_push_retry_report(&self, report: ExternalPushRetryWorkerReport) {
        self.external_push_retry_due_total
            .fetch_add(report.due as u64, Ordering::Relaxed);
        self.external_push_retry_claimed_total
            .fetch_add(report.retrying as u64, Ordering::Relaxed);
        self.external_push_retry_succeeded_total
            .fetch_add(report.succeeded as u64, Ordering::Relaxed);
        self.external_push_retry_rescheduled_total
            .fetch_add(report.rescheduled as u64, Ordering::Relaxed);
        self.external_push_retry_terminal_total
            .fetch_add(report.terminal as u64, Ordering::Relaxed);
        self.external_push_retry_missing_token_total
            .fetch_add(report.missing_token as u64, Ordering::Relaxed);
        self.external_push_retry_missing_provider_total
            .fetch_add(report.missing_provider as u64, Ordering::Relaxed);
    }

    pub fn record_l0_realtime_sent(&self) {
        self.l0_realtime_sent_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_l0_realtime_dropped(&self) {
        self.l0_realtime_dropped_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_l1_write(&self, count: u64) {
        self.l1_write_total.fetch_add(count, Ordering::Relaxed);
    }

    pub fn record_l1_ack(&self) {
        self.l1_ack_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_l1_replay(&self, count: u64) {
        self.l1_replay_total.fetch_add(count, Ordering::Relaxed);
    }

    pub fn set_l1_queue_size(&self, queue_size: u64) {
        self.l1_queue_size.store(
            queue_size.min(usize::MAX as u64) as usize,
            Ordering::Relaxed,
        );
    }

    pub fn set_l1_gc_lag_seconds(&self, seconds: u64) {
        self.l1_gc_lag_seconds.store(seconds, Ordering::Relaxed);
    }

    pub fn record_pts_advance_count(&self, count: u64) {
        self.pts_advance_count_total
            .fetch_add(count, Ordering::Relaxed);
    }

    pub fn record_qts_advance_count(&self, count: u64) {
        self.qts_advance_count_total
            .fetch_add(count, Ordering::Relaxed);
    }

    pub fn record_get_difference_too_long(&self) {
        self.get_difference_too_long_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_channel_pts_advance_count(&self, count: u64) {
        self.channel_pts_advance_count_total
            .fetch_add(count, Ordering::Relaxed);
    }

    pub fn record_get_channel_difference_too_long(&self) {
        self.get_channel_difference_too_long_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_event_dedup_claimed(&self) {
        self.event_dedup_claimed_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_event_dedup_duplicate(&self) {
        self.event_dedup_duplicate_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_event_dedup_error(&self) {
        self.event_dedup_error_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_counter_segment_lease(&self) {
        self.counter_segment_lease_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_counter_recovery_jump(&self) {
        self.counter_recovery_jump_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_counter_alloc_redis(&self, count: u64) {
        self.counter_alloc_redis_total
            .fetch_add(count, Ordering::Relaxed);
    }

    pub fn record_counter_alloc_db(&self, count: u64) {
        self.counter_alloc_db_total
            .fetch_add(count, Ordering::Relaxed);
    }

    pub fn record_device_online(&self) {
        self.device_online_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_device_offline(&self) {
        self.device_offline_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_device_logout(&self) {
        self.device_logout_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_dialog_recompute_duration_us(&self, duration_us: u64) {
        self.dialog_recompute_total.fetch_add(1, Ordering::Relaxed);
        self.dialog_recompute_duration_total_us
            .fetch_add(duration_us, Ordering::Relaxed);
    }

    pub fn record_dialog_unread_recompute_duration_us(&self, duration_us: u64) {
        self.dialog_unread_recompute_total
            .fetch_add(1, Ordering::Relaxed);
        self.dialog_unread_recompute_duration_total_us
            .fetch_add(duration_us, Ordering::Relaxed);
    }

    pub fn record_dialog_delete_update_write_failed(&self) {
        self.dialog_delete_update_write_failed_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_dialog_delete_update_sync_visibility_write_failed(&self) {
        self.dialog_delete_update_sync_visibility_write_failed_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn set_backlog_current(&self, backlog: usize) {
        self.backlog_current.store(backlog, Ordering::Relaxed);
    }

    pub fn set_backlog_snapshot(&self, snapshot: MqBacklogSnapshot) {
        if snapshot.supported {
            if let Some(backlog) = snapshot.backlog.or(snapshot.lag) {
                if backlog <= usize::MAX as u64 {
                    self.set_backlog_current(backlog as usize);
                } else {
                    self.set_backlog_current(0);
                }
            } else {
                self.set_backlog_current(0);
            }
        } else {
            self.set_backlog_current(0);
        }
        if let Ok(mut guard) = self.backlog_snapshot.write() {
            *guard = Some(snapshot);
        }
    }

    /// 设置 WAL 健康状态。`true` = healthy (1), `false` = degraded (0)。
    pub fn set_storage_wal_healthy(&self, healthy: bool) {
        self.storage_wal_healthy
            .store(u64::from(healthy), Ordering::Relaxed);
    }

    /// 更新上次 WAL checkpoint 距今的秒数。
    pub fn set_storage_last_checkpoint_age_seconds(&self, seconds: u64) {
        self.storage_last_checkpoint_age_seconds
            .store(seconds, Ordering::Relaxed);
    }

    pub fn append_prometheus_metrics(&self, output: &mut String, uptime_seconds: f64) {
        let updates_pts_writes_total = self.write_pts_total.load(Ordering::Relaxed);
        let updates_pts_writes_per_second = if uptime_seconds > 0.0 {
            updates_pts_writes_total as f64 / uptime_seconds
        } else {
            0.0
        };
        write_prometheus_metric(
            output,
            "updates_pts_writes_total",
            "Total PTS write operations",
            "counter",
            updates_pts_writes_total,
        );
        write_prometheus_metric(
            output,
            "updates_pts_writes_per_second",
            "Average PTS writes per second since process start",
            "gauge",
            format!("{updates_pts_writes_per_second:.6}"),
        );
        write_prometheus_metric(
            output,
            "updates_qts_writes_total",
            "Total QTS write operations",
            "counter",
            self.write_qts_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_channel_writes_total",
            "Total channel write operations",
            "counter",
            self.write_channel_total.load(Ordering::Relaxed),
        );

        let get_difference_count = self.sync_get_difference_total.load(Ordering::Relaxed);
        let get_difference_latency_total_ms = self
            .sync_get_difference_latency_total_ms
            .load(Ordering::Relaxed);
        let get_difference_avg_ms = if get_difference_count > 0 {
            get_difference_latency_total_ms as f64 / get_difference_count as f64
        } else {
            0.0
        };
        write_prometheus_metric(
            output,
            "updates_get_difference_latency_ms",
            "Average getDifference latency in milliseconds",
            "gauge",
            format!("{get_difference_avg_ms:.3}"),
        );
        write_prometheus_metric(
            output,
            "updates_get_difference_total",
            "Total getDifference requests",
            "counter",
            get_difference_count,
        );
        write_prometheus_metric(
            output,
            "updates_get_difference_too_long_total",
            "Total getDifference requests returning updatesTooLong",
            "counter",
            self.get_difference_too_long_total.load(Ordering::Relaxed),
        );

        let get_channel_difference_count = self
            .sync_get_channel_difference_total
            .load(Ordering::Relaxed);
        let get_channel_difference_latency_total_ms = self
            .sync_get_channel_difference_latency_total_ms
            .load(Ordering::Relaxed);
        let get_channel_difference_avg_ms = if get_channel_difference_count > 0 {
            get_channel_difference_latency_total_ms as f64 / get_channel_difference_count as f64
        } else {
            0.0
        };
        write_prometheus_metric(
            output,
            "updates_get_channel_difference_latency_ms",
            "Average getChannelDifference latency in milliseconds",
            "gauge",
            format!("{get_channel_difference_avg_ms:.3}"),
        );
        write_prometheus_metric(
            output,
            "updates_get_channel_difference_total",
            "Total getChannelDifference requests",
            "counter",
            get_channel_difference_count,
        );
        write_prometheus_metric(
            output,
            "updates_get_channel_difference_too_long_total",
            "Total getChannelDifference requests returning channelDifferenceTooLong",
            "counter",
            self.get_channel_difference_too_long_total
                .load(Ordering::Relaxed),
        );

        write_prometheus_metric(
            output,
            "updates_cleanup_queue_size",
            "Current pending cleanup task queue size",
            "gauge",
            self.cleanup_pending_tasks.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_cleanup_executed_total",
            "Total cleanup tasks executed",
            "counter",
            self.cleanup_executed_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_cleanup_failed_total",
            "Total cleanup tasks failed",
            "counter",
            self.cleanup_failed_total.load(Ordering::Relaxed),
        );

        write_prometheus_metric(
            output,
            "updates_event_bus_published_total",
            "Total updates events published to event bus",
            "counter",
            self.event_bus_published_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_event_bus_publish_failed_total",
            "Total updates events that failed to publish to event bus",
            "counter",
            self.event_bus_publish_failed_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_event_bus_consumed_total",
            "Total updates events consumed from event bus",
            "counter",
            self.event_bus_consumed_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_event_bus_dead_letter_total",
            "Total updates events moved to dead-letter queue",
            "counter",
            self.event_bus_dead_letter_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_event_dead_letter_total",
            "Alias for total updates events moved to dead-letter queue",
            "counter",
            self.event_bus_dead_letter_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "im_dead_letter_queue_size",
            "Current dead-letter queue size",
            "gauge",
            self.event_bus_dead_letter_queue_size
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_push_delivered_total",
            "Total realtime push notifications delivered to local websocket bridge",
            "counter",
            self.push_delivered_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_push_failed_total",
            "Total realtime push notifications not delivered by local websocket bridge",
            "counter",
            self.push_failed_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "external_push_retry_due_total",
            "Total external push retry due records scanned by retry worker",
            "counter",
            self.external_push_retry_due_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "external_push_retry_claimed_total",
            "Total external push retry records atomically claimed for retrying",
            "counter",
            self.external_push_retry_claimed_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "external_push_retry_succeeded_total",
            "Total external push retry provider sends that succeeded; not equivalent to SDK ACK",
            "counter",
            self.external_push_retry_succeeded_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "external_push_retry_rescheduled_total",
            "Total external push retry records rescheduled after transient provider failures",
            "counter",
            self.external_push_retry_rescheduled_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "external_push_retry_terminal_total",
            "Total external push retry records moved to terminal state",
            "counter",
            self.external_push_retry_terminal_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "external_push_retry_missing_token_total",
            "Total external push retry records terminated because device token was missing",
            "counter",
            self.external_push_retry_missing_token_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "external_push_retry_missing_provider_total",
            "Total external push retry records terminated because no provider was available",
            "counter",
            self.external_push_retry_missing_provider_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_l0_realtime_sent_total",
            "Total L0 realtime notifications delivered to local websocket bridge",
            "counter",
            self.l0_realtime_sent_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_l0_realtime_dropped_total",
            "Total L0 realtime notifications dropped after local bridge failure",
            "counter",
            self.l0_realtime_dropped_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_l1_write_total",
            "Total L1 device-targeted update payloads enqueued",
            "counter",
            self.l1_write_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_l1_ack_total",
            "Total L1 device delivery acknowledgements that advanced cursor",
            "counter",
            self.l1_ack_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_l1_replay_total",
            "Total L1 queued update payloads replayed on device online",
            "counter",
            self.l1_replay_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_l1_queue_size",
            "Latest sampled L1 device queue size",
            "gauge",
            self.l1_queue_size.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_l1_gc_lag_seconds",
            "Latest sampled L1 queue GC lag in seconds",
            "gauge",
            self.l1_gc_lag_seconds.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_pts_advance_count_total",
            "Total PTS increments applied, counted by pts_count",
            "counter",
            self.pts_advance_count_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_qts_advance_count_total",
            "Total QTS increments applied, counted by qts_count",
            "counter",
            self.qts_advance_count_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_channel_pts_advance_count_total",
            "Total channel PTS increments applied, counted by pts_count",
            "counter",
            self.channel_pts_advance_count_total.load(Ordering::Relaxed),
        );
        write_prometheus_labeled_metric(
            output,
            "updates_event_dedup_claim_total",
            "Total event dedup claim outcomes",
            "counter",
            "result=\"claimed\"",
            self.event_dedup_claimed_total.load(Ordering::Relaxed),
        );
        write_prometheus_labeled_metric(
            output,
            "updates_event_dedup_claim_total",
            "Total event dedup claim outcomes",
            "counter",
            "result=\"duplicate\"",
            self.event_dedup_duplicate_total.load(Ordering::Relaxed),
        );
        write_prometheus_labeled_metric(
            output,
            "updates_event_dedup_claim_total",
            "Total event dedup claim outcomes",
            "counter",
            "result=\"error\"",
            self.event_dedup_error_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_counter_segment_lease_total",
            "Total counter segment leases persisted to the backing store",
            "counter",
            self.counter_segment_lease_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_counter_recovery_jump_total",
            "Total counter recovery jumps after cache loss or stale watermark detection",
            "counter",
            self.counter_recovery_jump_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_counter_alloc_redis_total",
            "Total counter values allocated from Redis/cache segments",
            "counter",
            self.counter_alloc_redis_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_counter_alloc_db_total",
            "Total counter values allocated or leased through the backing store",
            "counter",
            self.counter_alloc_db_total.load(Ordering::Relaxed),
        );

        write_prometheus_metric(
            output,
            "updates_device_online_total",
            "Total device online events processed",
            "counter",
            self.device_online_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_device_offline_total",
            "Total device offline events processed",
            "counter",
            self.device_offline_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_device_logout_total",
            "Total device logout events processed",
            "counter",
            self.device_logout_total.load(Ordering::Relaxed),
        );

        let dialog_recompute_total = self.dialog_recompute_total.load(Ordering::Relaxed);
        let dialog_recompute_duration_total_us = self
            .dialog_recompute_duration_total_us
            .load(Ordering::Relaxed);
        let dialog_recompute_avg_ms = if dialog_recompute_total > 0 {
            dialog_recompute_duration_total_us as f64 / dialog_recompute_total as f64 / 1000.0
        } else {
            0.0
        };
        write_prometheus_metric(
            output,
            "im_dialog_recompute_total",
            "Total IM dialog snapshot recompute operations",
            "counter",
            dialog_recompute_total,
        );
        write_prometheus_metric(
            output,
            "im_dialog_recompute_duration_avg_ms",
            "Average IM dialog snapshot recompute duration in milliseconds",
            "gauge",
            format!("{dialog_recompute_avg_ms:.3}"),
        );
        write_prometheus_metric(
            output,
            "im_dialog_recompute_duration_total_us",
            "Total IM dialog snapshot recompute duration in microseconds",
            "counter",
            dialog_recompute_duration_total_us,
        );

        let unread_recompute_total = self.dialog_unread_recompute_total.load(Ordering::Relaxed);
        let unread_recompute_duration_total_us = self
            .dialog_unread_recompute_duration_total_us
            .load(Ordering::Relaxed);
        let unread_recompute_avg_ms = if unread_recompute_total > 0 {
            unread_recompute_duration_total_us as f64 / unread_recompute_total as f64 / 1000.0
        } else {
            0.0
        };
        write_prometheus_metric(
            output,
            "im_dialog_unread_recompute_total",
            "Total IM dialog unread count recompute operations",
            "counter",
            unread_recompute_total,
        );
        write_prometheus_metric(
            output,
            "im_dialog_unread_recompute_duration_avg_ms",
            "Average IM dialog unread count recompute duration in milliseconds",
            "gauge",
            format!("{unread_recompute_avg_ms:.3}"),
        );
        write_prometheus_metric(
            output,
            "im_dialog_unread_recompute_duration_total_us",
            "Total IM dialog unread count recompute duration in microseconds",
            "counter",
            unread_recompute_duration_total_us,
        );
        write_prometheus_metric(
            output,
            "im_dialog_delete_update_sync_visibility_write_failed_total",
            "Total IM delete message forced sync visibility writes that failed before async event recovery",
            "counter",
            self.dialog_delete_update_sync_visibility_write_failed_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "im_dialog_delete_update_write_failed_total",
            "Total IM delete message update writes that reached a final failed state, for example dead letter",
            "counter",
            self.dialog_delete_update_write_failed_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_backlog_current",
            "Current Updates backlog size reported by event bus implementations that expose pending length",
            "gauge",
            self.backlog_current.load(Ordering::Relaxed),
        );
        if let Ok(guard) = self.backlog_snapshot.read() {
            if let Some(snapshot) = guard.as_ref() {
                let labels = backlog_snapshot_labels(snapshot);
                write_prometheus_labeled_metric(
                    output,
                    "updates_backlog_snapshot_supported",
                    "Whether the latest Updates MQ backlog snapshot can prove consumer-group lag",
                    "gauge",
                    &labels,
                    u8::from(snapshot.supported),
                );
                if let Some(message_count) = snapshot.message_count {
                    write_prometheus_labeled_metric(
                        output,
                        "updates_backlog_snapshot_message_count",
                        "Latest Updates MQ topic message count diagnostic; not equivalent to consumer backlog",
                        "gauge",
                        &labels,
                        message_count,
                    );
                }
                if snapshot.supported {
                    if let Some(backlog) = snapshot.backlog {
                        write_prometheus_labeled_metric(
                            output,
                            "updates_backlog_snapshot_current",
                            "Latest proven Updates MQ consumer-group backlog",
                            "gauge",
                            &labels,
                            backlog,
                        );
                    }
                    if let Some(lag) = snapshot.lag {
                        write_prometheus_labeled_metric(
                            output,
                            "updates_backlog_snapshot_lag",
                            "Latest proven Updates MQ consumer-group lag",
                            "gauge",
                            &labels,
                            lag,
                        );
                    }
                }
                write_prometheus_labeled_metric(
                    output,
                    "updates_backlog_snapshot_sampled_at_ms",
                    "Unix epoch milliseconds of the latest Updates MQ backlog snapshot",
                    "gauge",
                    &labels,
                    snapshot.sampled_at_ms,
                );
            }
        }

        write_prometheus_metric(
            output,
            "updates_storage_wal_healthy",
            "WAL health status (1=healthy, 0=degraded)",
            "gauge",
            self.storage_wal_healthy.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "updates_storage_last_checkpoint_age_seconds",
            "Seconds since last WAL checkpoint",
            "gauge",
            self.storage_last_checkpoint_age_seconds
                .load(Ordering::Relaxed),
        );
        self.append_backend_updates_prometheus_metrics(
            output,
            updates_pts_writes_total,
            get_difference_count,
            get_difference_latency_total_ms,
            get_channel_difference_count,
            get_channel_difference_latency_total_ms,
        );
    }

    fn append_backend_updates_prometheus_metrics(
        &self,
        output: &mut String,
        pts_writes_total: u64,
        get_difference_count: u64,
        get_difference_latency_total_ms: u64,
        get_channel_difference_count: u64,
        get_channel_difference_latency_total_ms: u64,
    ) {
        write_prometheus_metric(
            output,
            "backend_updates_pts_writes_total",
            "Total Updates PTS write operations",
            "counter",
            pts_writes_total,
        );
        write_prometheus_metric(
            output,
            "backend_updates_backlog_current",
            "Current Updates backlog size",
            "gauge",
            self.backlog_current.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "backend_updates_l1_queue_size",
            "Latest sampled Updates L1 device queue size",
            "gauge",
            self.l1_queue_size.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "backend_updates_push_delivered_total",
            "Total Updates push notifications delivered",
            "counter",
            self.push_delivered_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "backend_updates_push_failed_total",
            "Total Updates push notification delivery failures",
            "counter",
            self.push_failed_total.load(Ordering::Relaxed),
        );
        write_duration_histogram(
            output,
            "backend_updates_get_difference_duration_seconds",
            "getDifference request latency in seconds",
            &self.sync_get_difference_duration_buckets,
            get_difference_count,
            get_difference_latency_total_ms as f64 / 1000.0,
        );
        write_duration_histogram(
            output,
            "backend_updates_get_channel_difference_duration_seconds",
            "getChannelDifference request latency in seconds",
            &self.sync_get_channel_difference_duration_buckets,
            get_channel_difference_count,
            get_channel_difference_latency_total_ms as f64 / 1000.0,
        );
        write_prometheus_labeled_metric(
            output,
            "backend_updates_external_push_retry_total",
            "Total external push retry outcomes",
            "counter",
            "result=\"due\"",
            self.external_push_retry_due_total.load(Ordering::Relaxed),
        );
        write_prometheus_labeled_metric(
            output,
            "backend_updates_external_push_retry_total",
            "Total external push retry outcomes",
            "counter",
            "result=\"claimed\"",
            self.external_push_retry_claimed_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_labeled_metric(
            output,
            "backend_updates_external_push_retry_total",
            "Total external push retry outcomes",
            "counter",
            "result=\"succeeded\"",
            self.external_push_retry_succeeded_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_labeled_metric(
            output,
            "backend_updates_external_push_retry_total",
            "Total external push retry outcomes",
            "counter",
            "result=\"rescheduled\"",
            self.external_push_retry_rescheduled_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_labeled_metric(
            output,
            "backend_updates_external_push_retry_total",
            "Total external push retry outcomes",
            "counter",
            "result=\"terminal\"",
            self.external_push_retry_terminal_total
                .load(Ordering::Relaxed),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::UpdatesMetrics;
    use crate::updates::backlog::MqBacklogSnapshot;

    #[test]
    fn updates_metrics_prometheus_output_contains_core_groups() {
        let metrics = UpdatesMetrics::default();
        metrics.record_pts_write();
        metrics.record_qts_write();
        metrics.record_channel_write();
        metrics.record_get_difference_latency_ms(42);
        metrics.record_get_channel_difference_latency_ms(84);
        metrics.set_cleanup_pending_tasks(7);
        metrics.record_cleanup_executed();
        metrics.record_cleanup_failed();
        metrics.record_event_bus_published();
        metrics.record_event_bus_publish_failed();
        metrics.record_event_bus_consumed();
        metrics.record_event_bus_dead_letter();
        metrics.record_push_delivered();
        metrics.record_push_failed();
        metrics.record_l0_realtime_sent();
        metrics.record_l0_realtime_dropped();
        metrics.record_l1_write(3);
        metrics.record_l1_ack();
        metrics.record_l1_replay(2);
        metrics.set_l1_queue_size(5);
        metrics.set_l1_gc_lag_seconds(11);
        metrics.record_pts_advance_count(7);
        metrics.record_qts_advance_count(4);
        metrics.record_get_difference_too_long();
        metrics.record_channel_pts_advance_count(6);
        metrics.record_get_channel_difference_too_long();
        metrics.record_event_dedup_claimed();
        metrics.record_event_dedup_duplicate();
        metrics.record_event_dedup_error();
        metrics.record_counter_segment_lease();
        metrics.record_counter_recovery_jump();
        metrics.record_counter_alloc_redis(5);
        metrics.record_counter_alloc_db(7);
        metrics.set_storage_wal_healthy(true);
        metrics.set_storage_last_checkpoint_age_seconds(42);

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output, 2.0);

        assert!(output.contains("updates_pts_writes_total 1"));
        assert!(output.contains("updates_qts_writes_total 1"));
        assert!(output.contains("updates_channel_writes_total 1"));
        assert!(output.contains("updates_get_difference_latency_ms 42.000"));
        assert!(output.contains("updates_get_difference_total 1"));
        assert!(output.contains("updates_get_difference_too_long_total 1"));
        assert!(output.contains("updates_get_channel_difference_latency_ms 84.000"));
        assert!(output.contains("updates_get_channel_difference_total 1"));
        assert!(output.contains("updates_get_channel_difference_too_long_total 1"));
        assert!(output.contains("updates_cleanup_queue_size 7"));
        assert!(output.contains("updates_cleanup_executed_total 1"));
        assert!(output.contains("updates_cleanup_failed_total 1"));
        assert!(output.contains("updates_event_bus_published_total 1"));
        assert!(output.contains("updates_event_bus_publish_failed_total 1"));
        assert!(output.contains("updates_event_bus_consumed_total 1"));
        assert!(output.contains("updates_event_bus_dead_letter_total 1"));
        assert!(output.contains("updates_event_dead_letter_total 1"));
        assert!(output.contains("updates_push_delivered_total 1"));
        assert!(output.contains("updates_push_failed_total 1"));
        assert!(output.contains("updates_l0_realtime_sent_total 1"));
        assert!(output.contains("updates_l0_realtime_dropped_total 1"));
        assert!(output.contains("updates_l1_write_total 3"));
        assert!(output.contains("updates_l1_ack_total 1"));
        assert!(output.contains("updates_l1_replay_total 2"));
        assert!(output.contains("updates_l1_queue_size 5"));
        assert!(output.contains("updates_l1_gc_lag_seconds 11"));
        assert!(output.contains("updates_pts_advance_count_total 7"));
        assert!(output.contains("updates_qts_advance_count_total 4"));
        assert!(output.contains("updates_channel_pts_advance_count_total 6"));
        assert!(output.contains("updates_event_dedup_claim_total{result=\"claimed\"} 1"));
        assert!(output.contains("updates_event_dedup_claim_total{result=\"duplicate\"} 1"));
        assert!(output.contains("updates_event_dedup_claim_total{result=\"error\"} 1"));
        assert!(output.contains("updates_counter_segment_lease_total 1"));
        assert!(output.contains("updates_counter_recovery_jump_total 1"));
        assert!(output.contains("updates_counter_alloc_redis_total 5"));
        assert!(output.contains("updates_counter_alloc_db_total 7"));
        assert!(output.contains("updates_storage_wal_healthy 1"));
        assert!(output.contains("updates_storage_last_checkpoint_age_seconds 42"));
        assert!(!output.contains("user_id="));
        assert!(!output.contains("device_id="));
        assert!(!output.contains("event_id="));
        assert!(!output.contains("msg_id="));
    }

    #[test]
    fn updates_metrics_prometheus_output_contains_backend_updates_namespace() {
        let metrics = UpdatesMetrics::default();
        metrics.record_pts_write();
        metrics.record_get_difference_latency_ms(42);
        metrics.record_get_difference_latency_ms(58);
        metrics.record_get_channel_difference_latency_ms(84);
        metrics.record_push_delivered();
        metrics.record_push_failed();
        metrics.set_backlog_current(9);
        metrics.set_l1_queue_size(5);
        metrics.record_external_push_retry_report(
            crate::updates::push::ExternalPushRetryWorkerReport {
                due: 2,
                retrying: 2,
                succeeded: 1,
                rescheduled: 1,
                terminal: 1,
                missing_token: 1,
                missing_provider: 1,
            },
        );

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output, 2.0);

        assert!(output.contains("# TYPE backend_updates_pts_writes_total counter"));
        assert!(output.contains("backend_updates_pts_writes_total 1"));
        assert!(output.contains("# TYPE backend_updates_get_difference_duration_seconds histogram"));
        assert!(output
            .contains("backend_updates_get_difference_duration_seconds_bucket{le=\"0.05\"} 1"));
        assert!(
            output.contains("backend_updates_get_difference_duration_seconds_bucket{le=\"0.1\"} 2")
        );
        assert!(output
            .contains("backend_updates_get_difference_duration_seconds_bucket{le=\"+Inf\"} 2"));
        assert!(output.contains("backend_updates_get_difference_duration_seconds_count 2"));
        assert!(output.contains("backend_updates_get_difference_duration_seconds_sum 0.100000"));
        assert!(output
            .contains("# TYPE backend_updates_get_channel_difference_duration_seconds histogram"));
        assert!(output.contains(
            "backend_updates_get_channel_difference_duration_seconds_bucket{le=\"0.1\"} 1"
        ));
        assert!(output.contains(
            "backend_updates_get_channel_difference_duration_seconds_bucket{le=\"+Inf\"} 1"
        ));
        assert!(output.contains("backend_updates_get_channel_difference_duration_seconds_count 1"));
        assert!(
            output.contains("backend_updates_get_channel_difference_duration_seconds_sum 0.084000")
        );
        assert!(output.contains("backend_updates_backlog_current 9"));
        assert!(output.contains("backend_updates_l1_queue_size 5"));
        assert!(output.contains("backend_updates_push_delivered_total 1"));
        assert!(output.contains("backend_updates_push_failed_total 1"));
        assert!(output.contains("backend_updates_external_push_retry_total{result=\"due\"} 2"));
        assert!(output.contains("backend_updates_external_push_retry_total{result=\"claimed\"} 2"));
        assert!(
            output.contains("backend_updates_external_push_retry_total{result=\"succeeded\"} 1")
        );
        assert!(
            output.contains("backend_updates_external_push_retry_total{result=\"rescheduled\"} 1")
        );
        assert!(output.contains("backend_updates_external_push_retry_total{result=\"terminal\"} 1"));
        assert!(!output.contains("user_id="));
        assert!(!output.contains("device_id="));
    }

    #[test]
    fn updates_metrics_prometheus_output_contains_labeled_backlog_snapshot() {
        let metrics = UpdatesMetrics::default();
        let mut unsupported = MqBacklogSnapshot::unsupported(
            "basu",
            "updates.events",
            Some("updates-writer"),
            "not consumer-group backlog",
        );
        unsupported.message_count = Some(12);
        metrics.set_backlog_snapshot(unsupported);

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output, 2.0);

        assert!(output.contains(
            "updates_backlog_snapshot_supported{backend=\"basu\",topic=\"updates.events\",consumer_group=\"updates-writer\"} 0"
        ));
        assert!(output.contains(
            "updates_backlog_snapshot_message_count{backend=\"basu\",topic=\"updates.events\",consumer_group=\"updates-writer\"} 12"
        ));
        assert!(!output.contains("updates_backlog_snapshot_lag{backend=\"basu\""));
        assert!(!output.contains("updates_backlog_snapshot_current{backend=\"basu\""));

        metrics.set_backlog_snapshot(MqBacklogSnapshot {
            backend: "kafka",
            topic: "updates.events".to_string(),
            consumer_group: Some("updates-writer".to_string()),
            supported: true,
            backlog: Some(5),
            lag: Some(7),
            message_count: Some(21),
            partitions: Vec::new(),
            sampled_at_ms: 123,
            error: None,
        });

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output, 2.0);
        assert!(output.contains(
            "updates_backlog_snapshot_supported{backend=\"kafka\",topic=\"updates.events\",consumer_group=\"updates-writer\"} 1"
        ));
        assert!(output.contains(
            "updates_backlog_snapshot_current{backend=\"kafka\",topic=\"updates.events\",consumer_group=\"updates-writer\"} 5"
        ));
        assert!(output.contains(
            "updates_backlog_snapshot_lag{backend=\"kafka\",topic=\"updates.events\",consumer_group=\"updates-writer\"} 7"
        ));
        assert!(output.contains(
            "updates_backlog_snapshot_sampled_at_ms{backend=\"kafka\",topic=\"updates.events\",consumer_group=\"updates-writer\"} 123"
        ));
    }

    #[test]
    fn updates_metrics_clears_legacy_backlog_when_snapshot_is_unsupported() {
        let metrics = UpdatesMetrics::default();
        metrics.set_backlog_snapshot(MqBacklogSnapshot {
            backend: "kafka",
            topic: "updates.events".to_string(),
            consumer_group: Some("updates-writer".to_string()),
            supported: true,
            backlog: Some(5),
            lag: None,
            message_count: None,
            partitions: Vec::new(),
            sampled_at_ms: 123,
            error: None,
        });

        metrics.set_backlog_snapshot(MqBacklogSnapshot::unsupported(
            "kafka",
            "updates.events",
            Some("updates-writer"),
            "consumer group lag unavailable",
        ));

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output, 2.0);

        assert!(output.contains("updates_backlog_current 0"));
        assert!(output.contains(
            "updates_backlog_snapshot_supported{backend=\"kafka\",topic=\"updates.events\",consumer_group=\"updates-writer\"} 0"
        ));
        assert!(!output.contains(
            "updates_backlog_snapshot_current{backend=\"kafka\",topic=\"updates.events\",consumer_group=\"updates-writer\"} 5"
        ));
    }

    #[test]
    fn updates_metrics_escapes_backlog_snapshot_labels() {
        let metrics = UpdatesMetrics::default();
        metrics.set_backlog_snapshot(MqBacklogSnapshot {
            backend: "kafka",
            topic: "updates\"events\\main\nnext".to_string(),
            consumer_group: Some("updates\"writer\\a\nb".to_string()),
            supported: true,
            backlog: Some(1),
            lag: None,
            message_count: None,
            partitions: Vec::new(),
            sampled_at_ms: 123,
            error: None,
        });

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output, 2.0);

        assert!(output.contains(
            "updates_backlog_snapshot_current{backend=\"kafka\",topic=\"updates\\\"events\\\\main\\nnext\",consumer_group=\"updates\\\"writer\\\\a\\nb\"} 1"
        ));
    }
}
