#![allow(dead_code)]

pub mod alert_rules;
pub mod db_metrics;
#[cfg(feature = "diesel-backend")]
pub(crate) mod device_certificate_metrics;
#[cfg(feature = "im")]
pub mod e2ee_metrics;
pub mod file_metrics;
pub mod http_metrics;
#[cfg(feature = "im")]
pub mod im_metrics;
#[cfg(feature = "miniapp-distribution")]
mod launch_metrics;
pub mod mq_metrics;
#[cfg(feature = "miniapp-sdk-oauth")]
pub(crate) mod oauth_metrics;
pub mod redis_metrics;
#[cfg(feature = "im")]
pub mod rpc_metrics;
#[cfg(feature = "im")]
pub mod updates_metrics;
#[cfg(feature = "im")]
pub mod ws_metrics;

use actix_web::{web, HttpResponse};
use std::fmt::Write;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
#[cfg(feature = "im")]
use std::sync::Arc;
use std::time::Instant;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(feature = "im")]
use crate::messaging::integration::IntegratedMessagingService;
use crate::monitoring::db_metrics::DbMetrics;
#[cfg(feature = "im")]
use crate::monitoring::e2ee_metrics::E2eeMetrics;
use crate::monitoring::file_metrics::FileMetrics;
use crate::monitoring::http_metrics::HttpMetrics;
#[cfg(feature = "im")]
use crate::monitoring::im_metrics::ImMetrics;
use crate::monitoring::mq_metrics::MqObservabilityMetrics;
use crate::monitoring::redis_metrics::RedisMetrics;

#[cfg(feature = "redis-cache")]
impl mp_infra::redis_runtime::RedisMetricSink for SystemMetrics {
    /// Exposes Redis command observations through the server's metrics endpoint.
    fn record_redis_operation(
        &self,
        operation: &str,
        status: &str,
        redis_mode: &str,
        duration_us: u64,
    ) {
        Self::record_redis_operation(self, operation, status, redis_mode, duration_us);
    }

    /// Exposes Redis connection attempts through the server's metrics endpoint.
    fn record_redis_connection_attempt(&self, status: &str, redis_mode: &str) {
        Self::record_redis_connection_attempt(self, status, redis_mode);
    }

    /// Exposes the Redis circuit breaker's current state.
    fn set_redis_circuit_open(&self, redis_mode: &str, open: bool) {
        Self::set_redis_circuit_open(self, redis_mode, open);
    }
}
#[cfg(feature = "im")]
use crate::monitoring::rpc_metrics::RpcMetrics;
#[cfg(feature = "im")]
use crate::monitoring::updates_metrics::UpdatesMetrics;
#[cfg(feature = "im")]
use crate::monitoring::ws_metrics::WsMetrics;
#[cfg(feature = "im")]
use crate::p2p::call::P2pCallCleanupStats;
#[cfg(feature = "im")]
use crate::updates::push::{ExternalPushRetryMetricsSink, ExternalPushRetryWorkerReport};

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

/// Late-bound handle to the process metrics, injected after the protocol server is built.
pub type SharedSystemMetrics =
    std::sync::Arc<parking_lot::RwLock<Option<std::sync::Arc<SystemMetrics>>>>;

const MANIFEST_TOKEN_FAILURE_LABELS: [&str; 3] = ["invalid", "expired", "revoked"];

pub struct SystemMetrics {
    started_at: Instant,
    pub active_connections: AtomicUsize,
    pub messages_sent: AtomicU64,
    pub messages_delivered: AtomicU64,
    pub delivery_errors: AtomicU64,
    pub metrics_scrapes_total: AtomicU64,
    readiness_state: AtomicU64,
    pub metrics_last_scrape_timestamp_seconds: AtomicU64,
    pub db: DbMetrics,
    pub http: HttpMetrics,
    #[cfg(feature = "im")]
    pub im: ImMetrics,
    #[cfg(feature = "im")]
    pub e2ee: E2eeMetrics,
    pub file: FileMetrics,
    pub mq: MqObservabilityMetrics,
    pub redis: RedisMetrics,
    #[cfg(feature = "miniapp-sdk-oauth")]
    pub(crate) oauth_token: oauth_metrics::OAuthTokenMetrics,
    dimina_version_missing_total: AtomicU64,
    #[cfg(feature = "miniapp-distribution")]
    launch: launch_metrics::LaunchMetrics,
    host_sig_replay_skipped_total: AtomicU64,
    host_signature_failures_total: AtomicU64,
    manifest_token_failures_total: [AtomicU64; MANIFEST_TOKEN_FAILURE_LABELS.len()],
    #[cfg(feature = "im")]
    pub rpc: RpcMetrics,
    #[cfg(feature = "im")]
    pub ws: WsMetrics,
    /// HTTP 限流命中次数（所有请求经过限流检查）
    pub rate_limit_hits: AtomicU64,
    /// HTTP 限流拦截次数（返回 429 的请求）
    pub rate_limit_blocked: AtomicU64,
    /// HTTP 限流检查累计耗时（微秒）
    pub rate_limit_check_duration_us: AtomicU64,
    #[cfg(feature = "im")]
    pub updates: UpdatesMetrics,
    #[cfg(feature = "im")]
    p2p_call_cleanup_runs_total: AtomicU64,
    #[cfg(feature = "im")]
    p2p_call_cleanup_errors_total: AtomicU64,
    #[cfg(feature = "im")]
    p2p_call_cleanup_last_run_timestamp_ms: AtomicU64,
    #[cfg(feature = "im")]
    p2p_call_cleanup_last_removed_count: AtomicUsize,
    authorization_policy_repair_runs_total: AtomicU64,
    authorization_policy_repair_errors_total: AtomicU64,
    authorization_policy_repair_sessions_total: AtomicU64,
    authorization_policy_repair_last_success_timestamp_seconds: AtomicU64,
    authorization_policy_event_outbox_dispatch_runs_total: AtomicU64,
    authorization_policy_event_outbox_claimed_total: AtomicU64,
    authorization_policy_event_outbox_delivered_total: AtomicU64,
    authorization_policy_event_outbox_failures_total: AtomicU64,
    authorization_policy_event_outbox_last_success_timestamp_seconds: AtomicU64,
    auth_session_outbox_dispatch_runs_total: AtomicU64,
    auth_session_outbox_claimed_total: AtomicU64,
    auth_session_outbox_delivered_total: AtomicU64,
    auth_session_outbox_failures_total: AtomicU64,
    auth_session_outbox_last_success_timestamp_seconds: AtomicU64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SystemMetricsSnapshot {
    pub uptime_seconds: f64,
    pub active_connections: usize,
    pub messages_sent_total: u64,
    pub messages_delivered_total: u64,
    pub delivery_errors_total: u64,
    pub external_push_retry_due_total: u64,
    pub external_push_retry_claimed_total: u64,
    pub external_push_retry_succeeded_total: u64,
    pub external_push_retry_rescheduled_total: u64,
    pub external_push_retry_terminal_total: u64,
    pub external_push_retry_missing_token_total: u64,
    pub external_push_retry_missing_provider_total: u64,
}

impl Default for SystemMetrics {
    fn default() -> Self {
        Self {
            started_at: Instant::now(),
            active_connections: AtomicUsize::new(0),
            messages_sent: AtomicU64::new(0),
            messages_delivered: AtomicU64::new(0),
            delivery_errors: AtomicU64::new(0),
            readiness_state: AtomicU64::new(0),
            metrics_scrapes_total: AtomicU64::new(0),
            metrics_last_scrape_timestamp_seconds: AtomicU64::new(0),
            db: DbMetrics::default(),
            http: HttpMetrics::default(),
            #[cfg(feature = "im")]
            im: ImMetrics::default(),
            #[cfg(feature = "im")]
            e2ee: E2eeMetrics::default(),
            file: FileMetrics::default(),
            mq: MqObservabilityMetrics::default(),
            redis: RedisMetrics::default(),
            dimina_version_missing_total: AtomicU64::new(0),
            #[cfg(feature = "miniapp-distribution")]
            launch: launch_metrics::LaunchMetrics::default(),
            host_sig_replay_skipped_total: AtomicU64::new(0),
            host_signature_failures_total: AtomicU64::new(0),
            manifest_token_failures_total: Default::default(),
            #[cfg(feature = "miniapp-sdk-oauth")]
            oauth_token: Default::default(),
            #[cfg(feature = "im")]
            rpc: RpcMetrics::default(),
            #[cfg(feature = "im")]
            ws: WsMetrics::default(),
            rate_limit_hits: AtomicU64::new(0),
            rate_limit_blocked: AtomicU64::new(0),
            rate_limit_check_duration_us: AtomicU64::new(0),
            #[cfg(feature = "im")]
            updates: UpdatesMetrics::default(),
            #[cfg(feature = "im")]
            p2p_call_cleanup_runs_total: AtomicU64::new(0),
            #[cfg(feature = "im")]
            p2p_call_cleanup_errors_total: AtomicU64::new(0),
            #[cfg(feature = "im")]
            p2p_call_cleanup_last_run_timestamp_ms: AtomicU64::new(0),
            #[cfg(feature = "im")]
            p2p_call_cleanup_last_removed_count: AtomicUsize::new(0),
            authorization_policy_repair_runs_total: AtomicU64::new(0),
            authorization_policy_repair_errors_total: AtomicU64::new(0),
            authorization_policy_repair_sessions_total: AtomicU64::new(0),
            authorization_policy_repair_last_success_timestamp_seconds: AtomicU64::new(0),
            authorization_policy_event_outbox_dispatch_runs_total: AtomicU64::new(0),
            authorization_policy_event_outbox_claimed_total: AtomicU64::new(0),
            authorization_policy_event_outbox_delivered_total: AtomicU64::new(0),
            authorization_policy_event_outbox_failures_total: AtomicU64::new(0),
            authorization_policy_event_outbox_last_success_timestamp_seconds: AtomicU64::new(0),
            auth_session_outbox_dispatch_runs_total: AtomicU64::new(0),
            auth_session_outbox_claimed_total: AtomicU64::new(0),
            auth_session_outbox_delivered_total: AtomicU64::new(0),
            auth_session_outbox_failures_total: AtomicU64::new(0),
            auth_session_outbox_last_success_timestamp_seconds: AtomicU64::new(0),
        }
    }
}

impl SystemMetrics {
    /// Records the connection established event.
    pub fn connection_established(&self) {
        self.active_connections.fetch_add(1, Ordering::Relaxed);
    }

    /// Records the connection closed event.
    pub fn connection_closed(&self) {
        self.active_connections.fetch_sub(1, Ordering::Relaxed);
    }

    /// Records the connection delta event.
    pub fn connection_delta(&self, delta: isize) {
        if delta >= 0 {
            self.active_connections
                .fetch_add(delta as usize, Ordering::Relaxed);
        } else {
            self.active_connections
                .fetch_sub((-delta) as usize, Ordering::Relaxed);
        }
    }

    /// Records the message sent event.
    pub fn message_sent(&self) {
        self.messages_sent.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "im")]
        self.im.record_message_sent("unknown", "unknown");
    }

    /// Records the message delivered event.
    pub fn message_delivered(&self) {
        self.messages_delivered.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "im")]
        self.im.record_message_delivered("websocket");
    }

    /// Records the delivery error event.
    pub fn delivery_error(&self) {
        self.delivery_errors.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "im")]
        self.im.record_message_failed("delivery_error", "unknown");
    }

    /// 记录一次限流检查命中
    pub fn record_rate_limit_hit(&self) {
        self.rate_limit_hits.fetch_add(1, Ordering::Relaxed);
    }

    /// 记录一次限流拦截（429）
    pub fn record_rate_limit_blocked(&self) {
        self.rate_limit_blocked.fetch_add(1, Ordering::Relaxed);
    }

    /// 记录一次限流检查耗时（微秒）
    pub fn record_rate_limit_check_duration_us(&self, us: u64) {
        self.rate_limit_check_duration_us
            .fetch_add(us, Ordering::Relaxed);
    }

    /// Count a manifest request that has no usable device runtime version.
    pub fn record_dimina_version_missing(&self) {
        self.dimina_version_missing_total
            .fetch_add(1, Ordering::Relaxed);
    }

    /// Count a completed launch decision.
    #[cfg(feature = "miniapp-distribution")]
    pub(crate) fn record_launch_check(
        &self,
        decision: crate::services::launch_check::LaunchDecision,
    ) {
        self.launch.record(decision);
    }

    /// Counts a rejection at the host key or signature validation boundary.
    #[cfg(feature = "diesel-backend")]
    pub(crate) fn record_host_signature_failure(&self) {
        self.host_signature_failures_total
            .fetch_add(1, Ordering::Relaxed);
    }

    /// Group manifest credential rejections into the three documented metric labels.
    pub(crate) fn record_manifest_token_failure(&self, reason: Option<&str>) {
        let index = match reason {
            Some("expired") => 1,
            Some("revoked" | "device_revoked") => 2,
            _ => 0,
        };
        self.manifest_token_failures_total[index].fetch_add(1, Ordering::Relaxed);
    }

    /// Counts verified host requests whose Redis replay reservation could not be confirmed.
    #[cfg(feature = "redis-cache")]
    pub(crate) fn record_host_sig_replay_skipped(&self) {
        self.host_sig_replay_skipped_total
            .fetch_add(1, Ordering::Relaxed);
    }

    /// Records metrics scrape.
    pub fn record_metrics_scrape(&self) {
        self.metrics_scrapes_total.fetch_add(1, Ordering::Relaxed);
        self.metrics_last_scrape_timestamp_seconds
            .store(current_unix_timestamp_seconds(), Ordering::Relaxed);
    }

    /// Records db operation.
    pub fn record_db_operation(
        &self,
        db_backend: &str,
        repository: &str,
        operation: &str,
        status: &str,
        duration_ms: u64,
    ) {
        self.db
            .record_operation(db_backend, repository, operation, status, duration_ms);
    }

    /// Records db error.
    pub fn record_db_error(&self, db_backend: &str, error_class: &str) {
        self.db.record_error(db_backend, error_class);
    }

    /// Sets db pool connections.
    pub fn set_db_pool_connections(&self, db_backend: &str, state: &str, value: u64) {
        self.db.set_pool_connections(db_backend, state, value);
    }

    /// Records mq message sent.
    pub fn record_mq_message_sent(
        &self,
        topic: &str,
        backend: &str,
        status: &str,
        duration_us: u64,
        bytes: u64,
    ) {
        self.mq
            .record_message_sent(topic, backend, status, duration_us, bytes);
    }

    /// Records mq message received.
    pub fn record_mq_message_received(
        &self,
        topic: &str,
        consumer_group: &str,
        backend: &str,
        status: &str,
        duration_us: u64,
        bytes: u64,
    ) {
        self.mq
            .record_message_received(topic, consumer_group, backend, status, duration_us, bytes);
    }

    /// Sets mq backlog.
    pub fn set_mq_backlog(&self, topic: &str, consumer_group: &str, backend: &str, value: u64) {
        self.mq.set_backlog(topic, consumer_group, backend, value);
    }

    /// Sets mq consumer lag.
    pub fn set_mq_consumer_lag(
        &self,
        topic: &str,
        consumer_group: &str,
        backend: &str,
        value: u64,
    ) {
        self.mq
            .set_consumer_lag(topic, consumer_group, backend, value);
    }

    /// Records mq dead letter.
    pub fn record_mq_dead_letter(&self, topic: &str, consumer_group: &str, backend: &str) {
        self.mq.record_dead_letter(topic, consumer_group, backend);
    }

    /// Records redis operation.
    pub fn record_redis_operation(
        &self,
        operation: &str,
        status: &str,
        redis_mode: &str,
        duration_us: u64,
    ) {
        self.redis
            .record_operation(operation, status, redis_mode, duration_us);
    }

    /// Records redis connection attempt.
    pub fn record_redis_connection_attempt(&self, status: &str, redis_mode: &str) {
        self.redis.record_connection_attempt(status, redis_mode);
    }

    /// Sets redis pool connections.
    pub fn set_redis_pool_connections(&self, state: &str, value: u64) {
        self.redis.set_pool_connections(state, value);
    }

    /// Sets redis circuit open.
    pub fn set_redis_circuit_open(&self, redis_mode: &str, open: bool) {
        self.redis.set_circuit_open(redis_mode, open);
    }

    /// Records redis cache hit.
    pub fn record_redis_cache_hit(&self, cache_name: &str) {
        self.redis.record_cache_hit(cache_name);
    }

    /// Records redis cache miss.
    pub fn record_redis_cache_miss(&self, cache_name: &str) {
        self.redis.record_cache_miss(cache_name);
    }

    /// Records the http request started event.
    pub fn http_request_started(&self, route: &str) {
        self.http.increment_in_flight(route);
    }

    /// Records the http request finished event.
    pub fn http_request_finished(
        &self,
        method: &str,
        route: &str,
        status: u16,
        duration_us: u64,
        request_body_bytes: u64,
        response_body_bytes: u64,
    ) {
        self.http.decrement_in_flight(route);
        self.http.record_request(
            method,
            route,
            status,
            duration_us,
            request_body_bytes,
            response_body_bytes,
        );
    }

    /// Records http rate limit hit.
    pub fn record_http_rate_limit_hit(&self, route: &str) {
        self.http.record_rate_limit_hit(route);
    }
}

/// IM / RPC / WebSocket / E2EE / updates / P2P metrics (feature `im`, backend-copy-plan §2.6).
#[cfg(feature = "im")]
impl SystemMetrics {
    /// Records the rpc request started event.
    pub fn rpc_request_started(&self, method: &str, method_id: i32) {
        self.rpc.increment_in_flight(method, method_id);
    }

    /// Records the rpc request finished event.
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    pub fn rpc_request_finished(
        &self,
        method: &str,
        method_id: i32,
        status: &str,
        error_class: &str,
        duration_us: u64,
        request_bytes: u64,
        response_bytes: u64,
    ) {
        self.rpc.decrement_in_flight(method, method_id);
        self.rpc.record_request(
            method,
            method_id,
            status,
            error_class,
            duration_us,
            request_bytes,
            response_bytes,
        );
    }

    /// Records rpc decode error.
    pub fn record_rpc_decode_error(&self, method: &str, method_id: i32, error_class: &str) {
        self.rpc.record_decode_error(method, method_id, error_class);
    }

    /// Records rpc auth failure.
    pub fn record_rpc_auth_failure(&self, method: &str, method_id: i32, reason: &str) {
        self.rpc.record_auth_failure(method, method_id, reason);
    }

    /// Records rpc unimplemented.
    pub fn record_rpc_unimplemented(&self, method: &str, method_id: i32) {
        self.rpc.record_unimplemented(method, method_id);
    }

    /// Records ws connection open.
    pub fn record_ws_connection_open(&self, auth_state: &str, result: &str) {
        self.ws.record_connection_open(auth_state, result);
    }

    /// Records ws connection close.
    pub fn record_ws_connection_close(&self, reason: &str) {
        self.ws.record_connection_close(reason);
    }

    /// Records ws frame.
    pub fn record_ws_frame(&self, direction: &str, frame_type: &str, bytes: u64) {
        self.ws.record_frame(direction, frame_type, bytes);
    }

    /// Records ws send error.
    pub fn record_ws_send_error(&self, error: &str) {
        self.ws.record_send_error(error);
    }

    /// Records ws auth failure.
    pub fn record_ws_auth_failure(&self, reason: &str) {
        self.ws.record_auth_failure(reason);
    }

    /// Records im delivery duration us.
    pub fn record_im_delivery_duration_us(
        &self,
        chat_type: &str,
        delivery_stage: &str,
        duration_us: u64,
    ) {
        self.im
            .record_delivery_duration(chat_type, delivery_stage, duration_us);
    }

    /// Sets im offline queue size.
    pub fn set_im_offline_queue_size(&self, queue: &str, value: u64) {
        self.im.set_offline_queue_size(queue, value);
    }

    /// Sets im ordering pending messages.
    pub fn set_im_ordering_pending_messages(&self, value: u64) {
        self.im.set_ordering_pending_messages(value);
    }

    /// Records im duplicate message dropped.
    pub fn record_im_duplicate_message_dropped(&self, chat_type: &str) {
        self.im.record_duplicate_message_dropped(chat_type);
    }

    /// Records im permission denial.
    pub fn record_im_permission_denial(&self, operation: &str) {
        self.im.record_permission_denial(operation);
    }

    /// Records im dialog operation.
    pub fn record_im_dialog_operation(&self, operation: &str, status: &str) {
        self.im.record_dialog_operation(operation, status);
    }

    /// Records im group operation.
    pub fn record_im_group_operation(&self, operation: &str, status: &str) {
        self.im.record_group_operation(operation, status);
    }

    /// Records im channel operation.
    pub fn record_im_channel_operation(&self, operation: &str, status: &str) {
        self.im.record_channel_operation(operation, status);
    }

    /// Records im participant lookup duration us.
    pub fn record_im_participant_lookup_duration_us(
        &self,
        chat_type: &str,
        status: &str,
        duration_us: u64,
    ) {
        self.im
            .record_participant_lookup_duration(chat_type, status, duration_us);
    }

    /// Records im fanout.
    pub fn record_im_fanout(
        &self,
        chat_type: &str,
        status: &str,
        recipients: u64,
        duration_us: u64,
    ) {
        self.im
            .record_fanout(chat_type, status, recipients, duration_us);
    }

    /// Records e2ee secret chat session.
    pub fn record_e2ee_secret_chat_session(&self, operation: &str, status: &str) {
        self.e2ee.record_secret_chat_session(operation, status);
    }

    /// Records e2ee encrypted message.
    pub fn record_e2ee_encrypted_message(&self, chat_type: &str, direction: &str) {
        self.e2ee.record_encrypted_message(chat_type, direction);
    }

    /// Sets e2ee session state.
    pub fn set_e2ee_session_state(&self, state: &str, value: u64) {
        self.e2ee.set_session_state(state, value);
    }

    /// Records e2ee member check failure.
    pub fn record_e2ee_member_check_failure(&self, reason: &str) {
        self.e2ee.record_member_check_failure(reason);
    }

    /// Records e2ee target offline.
    pub fn record_e2ee_target_offline(&self, chat_type: &str) {
        self.e2ee.record_target_offline(chat_type);
    }
}

impl SystemMetrics {
    /// Records file operation.
    pub fn record_file_operation(&self, operation: &str, status: &str, duration_us: u64) {
        self.file.record_operation(operation, status, duration_us);
    }

    /// Records file bytes.
    pub fn record_file_bytes(&self, direction: &str, bytes: u64) {
        self.file.record_bytes(direction, bytes);
    }

    /// Records file multipart part.
    pub fn record_file_multipart_part(&self, operation: &str, status: &str) {
        self.file.record_multipart_part(operation, status);
    }

    /// Records file multipart inflight.
    pub fn record_file_multipart_inflight(&self, operation: &str, value: u64) {
        self.file.set_multipart_inflight(operation, value);
    }

    /// Records file instant upload.
    pub fn record_file_instant_upload(&self, result: &str) {
        self.file.record_instant_upload(result);
    }

    /// Records file encrypted.
    pub fn record_file_encrypted(&self, operation: &str, encrypted: &str) {
        self.file.record_encrypted(operation, encrypted);
    }
}

/// IM / RPC / WebSocket / E2EE / updates / P2P metrics (feature `im`, backend-copy-plan §2.6).
#[cfg(feature = "im")]
impl SystemMetrics {
    /// Records updates pts write.
    pub fn record_updates_pts_write(&self) {
        self.updates.record_pts_write();
    }

    /// Records updates qts write.
    pub fn record_updates_qts_write(&self) {
        self.updates.record_qts_write();
    }

    /// Records updates channel write.
    pub fn record_updates_channel_write(&self) {
        self.updates.record_channel_write();
    }

    /// Records updates get difference latency ms.
    pub fn record_updates_get_difference_latency_ms(&self, latency_ms: u64) {
        self.updates.record_get_difference_latency_ms(latency_ms);
    }

    /// Records updates get channel difference latency ms.
    pub fn record_updates_get_channel_difference_latency_ms(&self, latency_ms: u64) {
        self.updates
            .record_get_channel_difference_latency_ms(latency_ms);
    }

    /// Sets updates cleanup queue size.
    pub fn set_updates_cleanup_queue_size(&self, queue_size: usize) {
        self.updates.set_cleanup_pending_tasks(queue_size);
    }

    /// Records updates cleanup executed.
    pub fn record_updates_cleanup_executed(&self) {
        self.updates.record_cleanup_executed();
    }

    /// Records updates cleanup failed.
    pub fn record_updates_cleanup_failed(&self) {
        self.updates.record_cleanup_failed();
    }

    /// Records updates event bus published.
    pub fn record_updates_event_bus_published(&self) {
        self.updates.record_event_bus_published();
    }

    /// Records updates event bus publish failed.
    pub fn record_updates_event_bus_publish_failed(&self) {
        self.updates.record_event_bus_publish_failed();
    }

    /// Records updates event bus consumed.
    pub fn record_updates_event_bus_consumed(&self) {
        self.updates.record_event_bus_consumed();
    }

    /// Records updates event bus dead letter.
    pub fn record_updates_event_bus_dead_letter(&self) {
        self.updates.record_event_bus_dead_letter();
    }

    /// Sets updates event bus dead letter queue size.
    pub fn set_updates_event_bus_dead_letter_queue_size(&self, queue_size: usize) {
        self.updates
            .set_event_bus_dead_letter_queue_size(queue_size);
    }

    /// Records updates push delivered.
    pub fn record_updates_push_delivered(&self) {
        self.updates.record_push_delivered();
    }

    /// Records updates push failed.
    pub fn record_updates_push_failed(&self) {
        self.updates.record_push_failed();
    }

    /// Records updates external push retry report.
    pub fn record_updates_external_push_retry_report(&self, report: ExternalPushRetryWorkerReport) {
        self.updates.record_external_push_retry_report(report);
    }

    /// Records updates l0 realtime sent.
    pub fn record_updates_l0_realtime_sent(&self) {
        self.updates.record_l0_realtime_sent();
    }

    /// Records updates l0 realtime dropped.
    pub fn record_updates_l0_realtime_dropped(&self) {
        self.updates.record_l0_realtime_dropped();
    }

    /// Records updates l1 write.
    pub fn record_updates_l1_write(&self, count: u64) {
        self.updates.record_l1_write(count);
    }

    /// Records updates l1 ack.
    pub fn record_updates_l1_ack(&self) {
        self.updates.record_l1_ack();
    }

    /// Records updates l1 replay.
    pub fn record_updates_l1_replay(&self, count: u64) {
        self.updates.record_l1_replay(count);
    }

    /// Sets updates l1 queue size.
    pub fn set_updates_l1_queue_size(&self, queue_size: u64) {
        self.updates.set_l1_queue_size(queue_size);
    }

    /// Sets updates l1 gc lag seconds.
    pub fn set_updates_l1_gc_lag_seconds(&self, seconds: u64) {
        self.updates.set_l1_gc_lag_seconds(seconds);
    }

    /// Records updates pts advance count.
    pub fn record_updates_pts_advance_count(&self, count: u64) {
        self.updates.record_pts_advance_count(count);
    }

    /// Records updates qts advance count.
    pub fn record_updates_qts_advance_count(&self, count: u64) {
        self.updates.record_qts_advance_count(count);
    }

    /// Records updates get difference too long.
    pub fn record_updates_get_difference_too_long(&self) {
        self.updates.record_get_difference_too_long();
    }

    /// Records updates channel pts advance count.
    pub fn record_updates_channel_pts_advance_count(&self, count: u64) {
        self.updates.record_channel_pts_advance_count(count);
    }

    /// Records updates get channel difference too long.
    pub fn record_updates_get_channel_difference_too_long(&self) {
        self.updates.record_get_channel_difference_too_long();
    }

    /// Records updates event dedup claimed.
    pub fn record_updates_event_dedup_claimed(&self) {
        self.updates.record_event_dedup_claimed();
    }

    /// Records updates event dedup duplicate.
    pub fn record_updates_event_dedup_duplicate(&self) {
        self.updates.record_event_dedup_duplicate();
    }

    /// Records updates event dedup error.
    pub fn record_updates_event_dedup_error(&self) {
        self.updates.record_event_dedup_error();
    }

    /// Records updates device online.
    pub fn record_updates_device_online(&self) {
        self.updates.record_device_online();
    }

    /// Records updates device offline.
    pub fn record_updates_device_offline(&self) {
        self.updates.record_device_offline();
    }

    /// Records updates device logout.
    pub fn record_updates_device_logout(&self) {
        self.updates.record_device_logout();
    }

    /// Records im dialog recompute duration us.
    pub fn record_im_dialog_recompute_duration_us(&self, duration_us: u64) {
        self.updates
            .record_dialog_recompute_duration_us(duration_us);
    }

    /// Records im dialog unread recompute duration us.
    pub fn record_im_dialog_unread_recompute_duration_us(&self, duration_us: u64) {
        self.updates
            .record_dialog_unread_recompute_duration_us(duration_us);
    }

    /// Records im dialog delete update write failed.
    pub fn record_im_dialog_delete_update_write_failed(&self) {
        self.updates.record_dialog_delete_update_write_failed();
    }

    /// Records im dialog delete update sync visibility write failed.
    pub fn record_im_dialog_delete_update_sync_visibility_write_failed(&self) {
        self.updates
            .record_dialog_delete_update_sync_visibility_write_failed();
    }

    /// Sets updates backlog current.
    pub fn set_updates_backlog_current(&self, backlog: usize) {
        self.updates.set_backlog_current(backlog);
    }

    /// Sets updates backlog snapshot.
    pub fn set_updates_backlog_snapshot(
        &self,
        snapshot: crate::updates::backlog::MqBacklogSnapshot,
    ) {
        self.updates.set_backlog_snapshot(snapshot);
    }

    /// Publishes P2P call-state cleanup worker stats (feature `p2p`).
    #[cfg(feature = "im")]
    pub fn set_p2p_call_cleanup_stats(&self, stats: &P2pCallCleanupStats) {
        self.p2p_call_cleanup_runs_total
            .store(stats.run_count, Ordering::Relaxed);
        self.p2p_call_cleanup_errors_total
            .store(stats.error_count, Ordering::Relaxed);
        self.p2p_call_cleanup_last_run_timestamp_ms.store(
            stats.last_run_at_ms.unwrap_or_default().max(0) as u64,
            Ordering::Relaxed,
        );
        self.p2p_call_cleanup_last_removed_count
            .store(stats.last_removed_count, Ordering::Relaxed);
    }
}

impl SystemMetrics {
    /// Records one durable authorization-policy repair batch without scope labels.
    pub fn record_authorization_policy_repair_success(&self, sessions: usize, timestamp: u64) {
        self.authorization_policy_repair_runs_total
            .fetch_add(1, Ordering::Relaxed);
        self.authorization_policy_repair_sessions_total
            .fetch_add(sessions as u64, Ordering::Relaxed);
        self.authorization_policy_repair_last_success_timestamp_seconds
            .store(timestamp, Ordering::Relaxed);
    }

    /// Records a failed durable authorization-policy repair batch.
    pub fn record_authorization_policy_repair_failure(&self) {
        self.authorization_policy_repair_errors_total
            .fetch_add(1, Ordering::Relaxed);
    }

    /// Records one policy-event outbox polling cycle and its claimed batch.
    pub fn record_authorization_policy_event_outbox_dispatch(&self, claimed: usize) {
        self.authorization_policy_event_outbox_dispatch_runs_total
            .fetch_add(1, Ordering::Relaxed);
        self.authorization_policy_event_outbox_claimed_total
            .fetch_add(claimed as u64, Ordering::Relaxed);
    }

    /// Records a policy-event outbox delivery acknowledged by the broker.
    pub fn record_authorization_policy_event_outbox_delivery(&self, timestamp: u64) {
        self.authorization_policy_event_outbox_delivered_total
            .fetch_add(1, Ordering::Relaxed);
        self.authorization_policy_event_outbox_last_success_timestamp_seconds
            .store(timestamp, Ordering::Relaxed);
    }

    /// Records a retryable policy-event outbox delivery failure.
    pub fn record_authorization_policy_event_outbox_failure(&self) {
        self.authorization_policy_event_outbox_failures_total
            .fetch_add(1, Ordering::Relaxed);
    }

    /// Records one authorization-session outbox polling cycle and its claimed batch.
    pub fn record_auth_session_outbox_dispatch(&self, claimed: usize) {
        self.auth_session_outbox_dispatch_runs_total
            .fetch_add(1, Ordering::Relaxed);
        self.auth_session_outbox_claimed_total
            .fetch_add(claimed as u64, Ordering::Relaxed);
    }

    /// Records an authorization-session outbox intent acknowledged by Updates.
    pub fn record_auth_session_outbox_delivery(&self, timestamp: u64) {
        self.auth_session_outbox_delivered_total
            .fetch_add(1, Ordering::Relaxed);
        self.auth_session_outbox_last_success_timestamp_seconds
            .store(timestamp, Ordering::Relaxed);
    }

    /// Records a retryable authorization-session outbox delivery failure.
    pub fn record_auth_session_outbox_failure(&self) {
        self.auth_session_outbox_failures_total
            .fetch_add(1, Ordering::Relaxed);
    }

    /// Returns the snapshot.
    pub fn snapshot(&self) -> SystemMetricsSnapshot {
        let external_push = self.external_push_retry_totals();
        SystemMetricsSnapshot {
            uptime_seconds: self.started_at.elapsed().as_secs_f64(),
            active_connections: self.active_connections.load(Ordering::Relaxed),
            messages_sent_total: self.messages_sent.load(Ordering::Relaxed),
            messages_delivered_total: self.messages_delivered.load(Ordering::Relaxed),
            delivery_errors_total: self.delivery_errors.load(Ordering::Relaxed),
            external_push_retry_due_total: external_push[0],
            external_push_retry_claimed_total: external_push[1],
            external_push_retry_succeeded_total: external_push[2],
            external_push_retry_rescheduled_total: external_push[3],
            external_push_retry_terminal_total: external_push[4],
            external_push_retry_missing_token_total: external_push[5],
            external_push_retry_missing_provider_total: external_push[6],
        }
    }

    /// External push retry counters (updates, feature `im`); zero without IM.
    fn external_push_retry_totals(&self) -> [u64; 7] {
        #[cfg(feature = "im")]
        return [
            self.updates
                .external_push_retry_due_total
                .load(Ordering::Relaxed),
            self.updates
                .external_push_retry_claimed_total
                .load(Ordering::Relaxed),
            self.updates
                .external_push_retry_succeeded_total
                .load(Ordering::Relaxed),
            self.updates
                .external_push_retry_rescheduled_total
                .load(Ordering::Relaxed),
            self.updates
                .external_push_retry_terminal_total
                .load(Ordering::Relaxed),
            self.updates
                .external_push_retry_missing_token_total
                .load(Ordering::Relaxed),
            self.updates
                .external_push_retry_missing_provider_total
                .load(Ordering::Relaxed),
        ];
        #[cfg(not(feature = "im"))]
        [0; 7]
    }

    /// Records the latest probe result for the degraded readiness alert.
    pub(crate) fn observe_readiness(&self, degraded: bool) {
        self.readiness_state
            .store(if degraded { 2 } else { 1 }, Ordering::Relaxed);
    }

    fn append_prometheus_metrics(&self, output: &mut String) {
        #[cfg(feature = "miniapp-distribution")]
        self.launch.append(output);
        #[cfg(feature = "miniapp-sdk-oauth")]
        self.oauth_token.append(output);
        #[cfg(feature = "diesel-backend")]
        crate::search::metrics::append_prometheus_metrics(output);
        write_prometheus_metric(
            output,
            "mp_host_signature_failures_total",
            "Host requests rejected because their key or signature was invalid",
            "counter",
            self.host_signature_failures_total.load(Ordering::Relaxed),
        );
        output.push_str("# HELP mp_manifest_token_failures_total Manifest credential rejections\n");
        output.push_str("# TYPE mp_manifest_token_failures_total counter\n");
        for (reason, counter) in MANIFEST_TOKEN_FAILURE_LABELS
            .iter()
            .zip(&self.manifest_token_failures_total)
        {
            let _ = writeln!(
                output,
                "mp_manifest_token_failures_total{{reason=\"{reason}\"}} {}",
                counter.load(Ordering::Relaxed)
            );
        }
        write_prometheus_metric(
            output,
            "mp_host_sig_replay_check_skipped_total",
            "Verified host signatures served without a Redis replay check",
            "counter",
            self.host_sig_replay_skipped_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "mp_dimina_version_missing_total",
            "Manifest requests without a known device runtime version",
            "counter",
            self.dimina_version_missing_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "monitoring_metrics_scrapes_total",
            "Total Prometheus scrape requests served by /metrics endpoint",
            "counter",
            self.metrics_scrapes_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "monitoring_metrics_last_scrape_timestamp_seconds",
            "Unix timestamp of last successful /metrics scrape",
            "gauge",
            self.metrics_last_scrape_timestamp_seconds
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "process_uptime_seconds",
            "Process uptime in seconds",
            "gauge",
            self.started_at.elapsed().as_secs_f64(),
        );
        write_prometheus_metric(
            output,
            "active_connections",
            "Active websocket connections",
            "gauge",
            self.active_connections.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "messages_sent_total",
            "Total messages sent to connections",
            "counter",
            self.messages_sent.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "messages_delivered_total",
            "Total messages delivered successfully",
            "counter",
            self.messages_delivered.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "delivery_errors_total",
            "Total message delivery errors",
            "counter",
            self.delivery_errors.load(Ordering::Relaxed),
        );

        write_prometheus_metric(
            output,
            "im_rate_limit_hits_total",
            "Total HTTP rate limit checks performed",
            "counter",
            self.rate_limit_hits.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "im_rate_limit_blocked_total",
            "Total HTTP requests blocked by rate limiter (429)",
            "counter",
            self.rate_limit_blocked.load(Ordering::Relaxed),
        );

        // 限流检查平均耗时（毫秒）
        let hits = self.rate_limit_hits.load(Ordering::Relaxed);
        let duration_us = self.rate_limit_check_duration_us.load(Ordering::Relaxed);
        let avg_ms = if hits > 0 {
            duration_us as f64 / hits as f64 / 1000.0
        } else {
            0.0
        };
        write_prometheus_metric(
            output,
            "im_rate_limit_check_duration_avg_ms",
            "Average HTTP rate limit check duration in milliseconds",
            "gauge",
            format!("{:.4}", avg_ms),
        );
        write_prometheus_metric(
            output,
            "im_rate_limit_check_duration_total_us",
            "Total HTTP rate limit check duration in microseconds",
            "counter",
            duration_us,
        );

        #[cfg(feature = "im")]
        self.updates
            .append_prometheus_metrics(output, self.started_at.elapsed().as_secs_f64());
        self.db.append_prometheus_metrics(output);
        self.http.append_prometheus_metrics(output);
        #[cfg(feature = "im")]
        self.im.append_prometheus_metrics(output);
        #[cfg(feature = "im")]
        self.e2ee.append_prometheus_metrics(output);
        self.file.append_prometheus_metrics(output);
        self.mq.append_prometheus_metrics(output);
        crate::mq::append_send_failure_metrics(output);
        self.redis.append_prometheus_metrics(output);
        #[cfg(feature = "diesel-backend")]
        device_certificate_metrics::append_prometheus_metrics(output);
        #[cfg(feature = "diesel-backend")]
        crate::worker::metrics::append_prometheus_metrics(output);
        let readiness = self.readiness_state.load(Ordering::Relaxed);
        if readiness != 0 {
            write_prometheus_metric(
                output,
                "mp_readiness_degraded",
                "Whether the latest readiness probe found a degraded instance",
                "gauge",
                u8::from(readiness == 2),
            );
        }
        write_prometheus_metric(
            output,
            "mp_obs_scrubber_pattern_hits_total",
            "Sensitive patterns removed by the shared log scrubber",
            "counter",
            mp_observability::scrub::pattern_hits(),
        );
        #[cfg(feature = "im")]
        self.rpc.append_prometheus_metrics(output);
        #[cfg(feature = "im")]
        self.ws.append_prometheus_metrics(output);
        #[cfg(feature = "im")]
        self.append_p2p_call_cleanup_prometheus_metrics(output);
        write_prometheus_metric(
            output,
            "authorization_policy_repair_runs_total",
            "Total durable authorization-policy repair batches completed",
            "counter",
            self.authorization_policy_repair_runs_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "authorization_policy_repair_errors_total",
            "Total durable authorization-policy repair batch failures",
            "counter",
            self.authorization_policy_repair_errors_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "authorization_policy_repair_sessions_total",
            "Total sessions revoked by durable authorization-policy repair",
            "counter",
            self.authorization_policy_repair_sessions_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "authorization_policy_repair_last_success_timestamp_seconds",
            "Unix timestamp of the last successful authorization-policy repair batch",
            "gauge",
            self.authorization_policy_repair_last_success_timestamp_seconds
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "authorization_policy_event_outbox_dispatch_runs_total",
            "Total authorization-policy event outbox polling cycles",
            "counter",
            self.authorization_policy_event_outbox_dispatch_runs_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "authorization_policy_event_outbox_claimed_total",
            "Total authorization-policy event outbox intents claimed",
            "counter",
            self.authorization_policy_event_outbox_claimed_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "authorization_policy_event_outbox_delivered_total",
            "Total authorization-policy event outbox intents acknowledged",
            "counter",
            self.authorization_policy_event_outbox_delivered_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "authorization_policy_event_outbox_failures_total",
            "Total retryable authorization-policy event outbox delivery failures",
            "counter",
            self.authorization_policy_event_outbox_failures_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "authorization_policy_event_outbox_last_success_timestamp_seconds",
            "Unix timestamp of the last acknowledged authorization-policy event outbox intent",
            "gauge",
            self.authorization_policy_event_outbox_last_success_timestamp_seconds
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "auth_session_outbox_dispatch_runs_total",
            "Total authorization-session outbox polling cycles",
            "counter",
            self.auth_session_outbox_dispatch_runs_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "auth_session_outbox_claimed_total",
            "Total authorization-session outbox intents claimed",
            "counter",
            self.auth_session_outbox_claimed_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "auth_session_outbox_delivered_total",
            "Total authorization-session outbox intents acknowledged",
            "counter",
            self.auth_session_outbox_delivered_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "auth_session_outbox_failures_total",
            "Total retryable authorization-session outbox delivery failures",
            "counter",
            self.auth_session_outbox_failures_total
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "auth_session_outbox_last_success_timestamp_seconds",
            "Unix timestamp of the last acknowledged authorization-session outbox intent",
            "gauge",
            self.auth_session_outbox_last_success_timestamp_seconds
                .load(Ordering::Relaxed),
        );
    }

    #[cfg(feature = "im")]
    fn append_p2p_call_cleanup_prometheus_metrics(&self, output: &mut String) {
        write_prometheus_metric(
            output,
            "p2p_call_cleanup_runs_total",
            "Total P2P call state cleanup runs",
            "counter",
            self.p2p_call_cleanup_runs_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "p2p_call_cleanup_errors_total",
            "Total P2P call state cleanup errors",
            "counter",
            self.p2p_call_cleanup_errors_total.load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "p2p_call_cleanup_last_run_timestamp_ms",
            "Unix timestamp in milliseconds for the last P2P call state cleanup run",
            "gauge",
            self.p2p_call_cleanup_last_run_timestamp_ms
                .load(Ordering::Relaxed),
        );
        write_prometheus_metric(
            output,
            "p2p_call_cleanup_last_removed_count",
            "Number of P2P call states removed by the last cleanup run",
            "gauge",
            self.p2p_call_cleanup_last_removed_count
                .load(Ordering::Relaxed),
        );
    }

    // 提供Prometheus格式的指标端点
    /// Returns the metrics endpoint.
    pub async fn metrics_endpoint(&self) -> HttpResponse {
        self.record_metrics_scrape();
        let mut metrics = String::new();
        self.append_prometheus_metrics(&mut metrics);
        HttpResponse::Ok()
            .content_type("text/plain; version=0.0.4")
            .body(metrics)
    }
}

#[cfg(feature = "im")]
impl ExternalPushRetryMetricsSink for SystemMetrics {
    fn record_external_push_retry_report(&self, report: ExternalPushRetryWorkerReport) {
        self.record_updates_external_push_retry_report(report);
    }

    /// Exports retry-time credential rejections through the shared IM counter.
    fn record_push_credential_invalid(&self, provider: crate::repository::DevicePushProvider) {
        self.im.record_push_credential_invalid(provider);
    }
}

#[cfg(feature = "im")]
fn append_message_router_im_prometheus_metrics(
    output: &mut String,
    delivery: &crate::messaging::message_router::DeliveryStats,
    ordering: &crate::messaging::ordering_deduplication::OrderingStats,
    queue_total: usize,
    pending_total: usize,
) {
    let delivery_latency_sum_seconds =
        (delivery.avg_delivery_latency_ms / 1000.0) * delivery.messages_delivered as f64;

    let _ = writeln!(
        output,
        "backend_im_messages_delivered_total{{delivery_stage=\"router\"}} {}",
        delivery.messages_delivered
    );
    let _ = writeln!(
        output,
        "backend_im_messages_failed_total{{error_class=\"delivery_error\",delivery_stage=\"router\"}} {}",
        delivery.messages_failed
    );
    let _ = writeln!(
        output,
        "backend_im_message_delivery_duration_seconds_count{{chat_type=\"unknown\",delivery_stage=\"router\"}} {}",
        delivery.messages_delivered
    );
    let _ = writeln!(
        output,
        "backend_im_message_delivery_duration_seconds_sum{{chat_type=\"unknown\",delivery_stage=\"router\"}} {:.6}",
        delivery_latency_sum_seconds
    );
    let _ = writeln!(
        output,
        "backend_im_offline_queue_size{{queue=\"router\"}} {}",
        queue_total
    );
    let _ = pending_total;
    let _ = writeln!(
        output,
        "backend_im_duplicate_messages_dropped_total{{chat_type=\"unknown\"}} {}",
        ordering.duplicate_messages_dropped
    );
    let _ = writeln!(
        output,
        "backend_im_permission_denials_total{{operation=\"messages.route\"}} {}",
        delivery.permission_denials
    );
}

/// Returns the metrics handler.
pub async fn metrics_handler(
    metrics: web::Data<SystemMetrics>,
    #[cfg(feature = "im")] messaging: Option<web::Data<Arc<IntegratedMessagingService>>>,
) -> HttpResponse {
    metrics.record_metrics_scrape();
    #[cfg(feature = "im")]
    let router_stats = if let Some(messaging) = messaging {
        let delivery = messaging.get_delivery_stats().await;
        let ordering = messaging.get_ordering_stats().await;
        let queue_total = messaging.get_total_queue_size().await;
        let pending_total = messaging.get_total_pending_ordering_count().await;

        metrics.set_im_ordering_pending_messages(pending_total as u64);
        Some((delivery, ordering, queue_total, pending_total))
    } else {
        None
    };

    let mut output = String::new();
    metrics.append_prometheus_metrics(&mut output);

    #[cfg(feature = "im")]
    if let Some((delivery, ordering, queue_total, pending_total)) = router_stats {
        append_message_router_im_prometheus_metrics(
            &mut output,
            &delivery,
            &ordering,
            queue_total,
            pending_total,
        );

        write_prometheus_metric(
            &mut output,
            "message_router_messages_processed_total",
            "Total messages processed by message router",
            "counter",
            delivery.messages_processed,
        );
        write_prometheus_metric(
            &mut output,
            "message_router_messages_delivered_total",
            "Total messages delivered by message router",
            "counter",
            delivery.messages_delivered,
        );
        write_prometheus_metric(
            &mut output,
            "message_router_messages_failed_total",
            "Total messages failed in message router",
            "counter",
            delivery.messages_failed,
        );
        write_prometheus_metric(
            &mut output,
            "message_router_messages_queued",
            "Current messages queued in message router",
            "gauge",
            delivery.messages_queued,
        );
        write_prometheus_metric(
            &mut output,
            "message_router_permission_denials_total",
            "Total permission denials in message router",
            "counter",
            delivery.permission_denials,
        );
        write_prometheus_metric(
            &mut output,
            "message_router_avg_delivery_latency_ms",
            "Average delivery latency in milliseconds",
            "gauge",
            delivery.avg_delivery_latency_ms,
        );
        write_prometheus_metric(
            &mut output,
            "message_router_total_queue_size",
            "Total queued messages across all users",
            "gauge",
            queue_total,
        );
        write_prometheus_metric(
            &mut output,
            "message_router_ordering_messages_processed_total",
            "Total messages processed by ordering manager",
            "counter",
            ordering.messages_processed,
        );
        write_prometheus_metric(
            &mut output,
            "message_router_ordering_delivered_in_order_total",
            "Messages delivered in order",
            "counter",
            ordering.messages_delivered_in_order,
        );
        write_prometheus_metric(
            &mut output,
            "message_router_ordering_delivered_out_of_order_total",
            "Messages delivered out of order after reconciliation",
            "counter",
            ordering.messages_delivered_out_of_order,
        );
        write_prometheus_metric(
            &mut output,
            "message_router_ordering_duplicate_messages_dropped_total",
            "Duplicate messages dropped by ordering manager",
            "counter",
            ordering.duplicate_messages_dropped,
        );
        write_prometheus_metric(
            &mut output,
            "message_router_ordering_pending_messages",
            "Messages pending ordering",
            "gauge",
            ordering.messages_pending_ordering,
        );
        write_prometheus_metric(
            &mut output,
            "message_router_ordering_avg_delay_ms",
            "Average ordering delay in milliseconds",
            "gauge",
            ordering.avg_ordering_delay_ms,
        );
        write_prometheus_metric(
            &mut output,
            "message_router_ordering_users_with_pending_messages",
            "Users with pending ordered messages",
            "gauge",
            ordering.users_with_pending_messages,
        );
        write_prometheus_metric(
            &mut output,
            "message_router_ordering_messages_expired_total",
            "Messages expired during ordering",
            "counter",
            ordering.messages_expired,
        );
        write_prometheus_metric(
            &mut output,
            "message_router_ordering_pending_total",
            "Total pending ordered messages",
            "gauge",
            pending_total,
        );
    }

    HttpResponse::Ok()
        .content_type("text/plain; version=0.0.4")
        .body(output)
}

/// Configures.
pub fn configure(cfg: &mut web::ServiceConfig) {
    configure_with_path(cfg, "/metrics");
}

/// Configures with path.
pub fn configure_with_path(cfg: &mut web::ServiceConfig, metrics_path: &str) {
    // live / ready 由 crate::health 注册（所有角色、不依赖 MONITORING_ENABLED）
    cfg.route(metrics_path, web::get().to(metrics_handler));
}

fn current_unix_timestamp_seconds() -> u64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs(),
        Err(_) => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::body::to_bytes;
    use actix_web::http::StatusCode;
    use actix_web::test;
    use actix_web::App;

    #[cfg(feature = "im")]
    #[actix_web::test]
    async fn message_router_stats_export_backend_im_metrics() {
        let delivery = crate::messaging::message_router::DeliveryStats {
            messages_processed: 10,
            messages_delivered: 8,
            messages_failed: 2,
            messages_queued: 4,
            permission_denials: 3,
            avg_delivery_latency_ms: 25.0,
        };
        let ordering = crate::messaging::ordering_deduplication::OrderingStats {
            messages_processed: 9,
            messages_delivered_in_order: 6,
            messages_delivered_out_of_order: 1,
            duplicate_messages_dropped: 5,
            messages_pending_ordering: 2,
            avg_ordering_delay_ms: 12.0,
            users_with_pending_messages: 1,
            messages_expired: 1,
        };
        let mut output = String::new();

        let metrics = SystemMetrics::default();
        metrics.set_im_ordering_pending_messages(6);
        metrics.append_prometheus_metrics(&mut output);

        append_message_router_im_prometheus_metrics(&mut output, &delivery, &ordering, 7, 6);

        assert!(output.contains("backend_im_messages_delivered_total{delivery_stage=\"router\"} 8"));
        assert!(output.contains(
            "backend_im_messages_failed_total{error_class=\"delivery_error\",delivery_stage=\"router\"} 2"
        ));
        assert!(output.contains("backend_im_offline_queue_size{queue=\"router\"} 7"));
        assert!(output.contains("backend_im_ordering_pending_messages 6"));
        assert_eq!(
            output
                .lines()
                .filter(|line| line.starts_with("backend_im_ordering_pending_messages "))
                .count(),
            1,
            "Prometheus must not receive duplicate samples with the same metric and labels"
        );
        assert!(
            output.contains("backend_im_duplicate_messages_dropped_total{chat_type=\"unknown\"} 5")
        );
        assert!(
            output.contains("backend_im_permission_denials_total{operation=\"messages.route\"} 3")
        );
        assert!(output.contains(
            "backend_im_message_delivery_duration_seconds_count{chat_type=\"unknown\",delivery_stage=\"router\"} 8"
        ));
        assert!(output.contains(
            "backend_im_message_delivery_duration_seconds_sum{chat_type=\"unknown\",delivery_stage=\"router\"} 0.200000"
        ));
    }

    #[cfg(feature = "im")]
    #[actix_web::test]
    async fn system_metrics_prometheus_format() {
        let metrics = SystemMetrics::default();
        metrics.connection_established();
        metrics.message_sent();
        metrics.message_delivered();
        metrics.delivery_error();
        metrics.record_updates_pts_write();
        metrics.record_updates_get_difference_latency_ms(42);
        metrics.set_updates_cleanup_queue_size(7);
        metrics.record_updates_external_push_retry_report(ExternalPushRetryWorkerReport {
            due: 2,
            retrying: 2,
            succeeded: 1,
            rescheduled: 1,
            terminal: 1,
            missing_token: 1,
            missing_provider: 1,
        });
        metrics.record_auth_session_outbox_dispatch(2);
        metrics.record_auth_session_outbox_delivery(1_700_000_000);
        metrics.record_auth_session_outbox_failure();
        metrics.record_im_dialog_recompute_duration_us(2_500);
        metrics.record_im_dialog_unread_recompute_duration_us(1_500);
        metrics.record_im_dialog_delete_update_sync_visibility_write_failed();
        metrics.record_im_dialog_delete_update_write_failed();
        metrics.set_updates_backlog_current(9);
        metrics.record_db_operation("postgresql", "message", "write", "ok", 12);
        metrics.record_db_operation("sqlite", "file", "write", "ok", 600);
        metrics.set_db_pool_connections("postgresql", "active", 2);
        metrics.record_redis_operation("get", "ok", "standalone", 8_000);
        metrics.record_redis_connection_attempt("ok", "standalone");
        metrics.set_redis_pool_connections("active", 2);
        metrics.set_redis_circuit_open("standalone", false);
        metrics.record_redis_cache_hit("session");
        metrics.record_redis_cache_miss("session");
        metrics.record_mq_message_sent("updates.events", "kafka", "ok", 1_500, 512);
        metrics.record_mq_message_received(
            "updates.events",
            "updates-shared-writer",
            "kafka",
            "ok",
            2_000,
            256,
        );
        metrics.set_mq_backlog("updates.events", "updates-shared-writer", "kafka", 11);
        metrics.set_mq_consumer_lag("updates.events", "updates-shared-writer", "kafka", 7);
        metrics.record_mq_dead_letter("updates.events", "updates-shared-writer", "kafka");

        let response = metrics.metrics_endpoint().await;
        assert!(response.status().is_success());

        let body = to_bytes(response.into_body()).await.expect("read body");
        let text = std::str::from_utf8(&body).expect("utf8");

        assert!(text.contains("process_uptime_seconds"));
        assert!(text.contains("# TYPE monitoring_metrics_scrapes_total counter"));
        assert!(text.contains("monitoring_metrics_scrapes_total 1"));
        assert!(text.contains("monitoring_metrics_last_scrape_timestamp_seconds"));
        assert!(text.contains("# HELP active_connections"));
        assert!(text.contains("active_connections 1"));
        assert!(text.contains("# TYPE messages_sent_total counter"));
        assert!(text.contains("messages_sent_total 1"));
        assert!(text.contains("messages_delivered_total 1"));
        assert!(text.contains("delivery_errors_total 1"));
        assert!(text.contains("# TYPE updates_pts_writes_total counter"));
        assert!(text.contains("updates_pts_writes_total 1"));
        assert!(text.contains("updates_pts_writes_per_second"));
        assert!(text.contains("updates_get_difference_latency_ms"));
        assert!(text.contains("updates_cleanup_queue_size 7"));
        assert!(text.contains("external_push_retry_due_total 2"));
        assert!(text.contains("external_push_retry_claimed_total 2"));
        assert!(text.contains("external_push_retry_succeeded_total 1"));
        assert!(text.contains("external_push_retry_rescheduled_total 1"));
        assert!(text.contains("external_push_retry_terminal_total 1"));
        assert!(text.contains("external_push_retry_missing_token_total 1"));
        assert!(text.contains("external_push_retry_missing_provider_total 1"));
        assert!(text.contains("auth_session_outbox_dispatch_runs_total 1"));
        assert!(text.contains("auth_session_outbox_claimed_total 2"));
        assert!(text.contains("auth_session_outbox_delivered_total 1"));
        assert!(text.contains("auth_session_outbox_failures_total 1"));
        assert!(text.contains("auth_session_outbox_last_success_timestamp_seconds 1700000000"));
        assert!(text.contains("not equivalent to SDK ACK"));
        assert!(text.contains("im_dialog_recompute_total 1"));
        assert!(text.contains("im_dialog_recompute_duration_avg_ms 2.500"));
        assert!(text.contains("im_dialog_unread_recompute_total 1"));
        assert!(text.contains("im_dialog_unread_recompute_duration_avg_ms 1.500"));
        assert!(text.contains("im_dialog_delete_update_sync_visibility_write_failed_total 1"));
        assert!(text.contains("im_dialog_delete_update_write_failed_total 1"));
        assert!(text.contains("updates_backlog_current 9"));
        assert!(text.contains("backend_db_operations_total{db_backend=\"postgres\""));
        assert!(text.contains("backend_db_slow_queries_total{db_backend=\"sqlite\""));
        assert!(text
            .contains("backend_db_pool_connections{db_backend=\"postgres\",state=\"active\"} 2"));
        assert!(text.contains(
            "backend_redis_operations_total{operation=\"get\",status=\"ok\",redis_mode=\"standalone\"} 1"
        ));
        assert!(text.contains(
            "backend_redis_operation_duration_seconds{operation=\"get\",status=\"ok\",redis_mode=\"standalone\"} 0.008000"
        ));
        assert!(text.contains(
            "backend_redis_connection_attempts_total{status=\"ok\",redis_mode=\"standalone\"} 1"
        ));
        assert!(text.contains("backend_redis_pool_connections{state=\"active\"} 2"));
        assert!(text.contains("backend_redis_circuit_open{redis_mode=\"standalone\"} 0"));
        assert!(text.contains("backend_redis_cache_hits_total{cache_name=\"session\"} 1"));
        assert!(text.contains("backend_redis_cache_misses_total{cache_name=\"session\"} 1"));
        assert!(text.contains(
            "backend_mq_messages_sent_total{topic=\"updates.events\",backend=\"kafka\",status=\"ok\"} 1"
        ));
        assert!(text.contains(
            "backend_mq_messages_received_total{topic=\"updates.events\",consumer_group=\"updates-shared-writer\",backend=\"kafka\",status=\"ok\"} 1"
        ));
        assert!(text.contains(
            "backend_mq_operation_duration_seconds{operation=\"send\",topic=\"updates.events\",consumer_group=\"none\",backend=\"kafka\",status=\"ok\"} 0.001500"
        ));
        assert!(text.contains(
            "backend_mq_backlog{topic=\"updates.events\",consumer_group=\"updates-shared-writer\",backend=\"kafka\"} 11"
        ));
        assert!(text.contains(
            "backend_mq_consumer_lag{topic=\"updates.events\",consumer_group=\"updates-shared-writer\",backend=\"kafka\"} 7"
        ));
        assert!(text.contains(
            "backend_mq_dead_letter_total{topic=\"updates.events\",consumer_group=\"updates-shared-writer\",backend=\"kafka\"} 1"
        ));
    }

    #[actix_web::test]
    async fn should_export_authorization_policy_repair_metrics_without_scope_labels() {
        let metrics = SystemMetrics::default();

        metrics.record_authorization_policy_repair_success(3, 1_723_000_000);
        metrics.record_authorization_policy_repair_failure();

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);

        assert!(output.contains("authorization_policy_repair_runs_total 1"));
        assert!(output.contains("authorization_policy_repair_errors_total 1"));
        assert!(output.contains("authorization_policy_repair_sessions_total 3"));
        assert!(output
            .contains("authorization_policy_repair_last_success_timestamp_seconds 1723000000"));
        assert!(
            !output.contains("tenant_id")
                && !output.contains("app_id")
                && !output.contains("user_id")
                && !output.contains("session_id"),
            "repair metrics must not expose tenant, user, or session scope labels"
        );
    }

    #[cfg(feature = "im")]
    #[actix_web::test]
    async fn external_push_retry_report_records_system_metrics() {
        let metrics = SystemMetrics::default();

        metrics.record_updates_external_push_retry_report(ExternalPushRetryWorkerReport {
            due: 3,
            retrying: 2,
            succeeded: 1,
            rescheduled: 4,
            terminal: 5,
            missing_token: 6,
            missing_provider: 7,
        });
        metrics.record_updates_external_push_retry_report(ExternalPushRetryWorkerReport {
            due: 1,
            retrying: 1,
            succeeded: 1,
            rescheduled: 1,
            terminal: 1,
            missing_token: 1,
            missing_provider: 1,
        });

        let snapshot = metrics.snapshot();
        assert_eq!(snapshot.external_push_retry_due_total, 4);
        assert_eq!(snapshot.external_push_retry_claimed_total, 3);
        assert_eq!(snapshot.external_push_retry_succeeded_total, 2);
        assert_eq!(snapshot.external_push_retry_rescheduled_total, 5);
        assert_eq!(snapshot.external_push_retry_terminal_total, 6);
        assert_eq!(snapshot.external_push_retry_missing_token_total, 7);
        assert_eq!(snapshot.external_push_retry_missing_provider_total, 8);
    }

    #[cfg(feature = "im")]
    #[actix_web::test]
    async fn system_metrics_snapshot_contains_external_push_retry_fields() {
        let metrics = SystemMetrics::default();
        metrics.record_updates_external_push_retry_report(ExternalPushRetryWorkerReport {
            due: 1,
            retrying: 1,
            succeeded: 1,
            rescheduled: 0,
            terminal: 0,
            missing_token: 0,
            missing_provider: 0,
        });

        let json = serde_json::to_value(metrics.snapshot()).expect("snapshot serializes");

        assert_eq!(json["external_push_retry_due_total"], 1);
        assert_eq!(json["external_push_retry_claimed_total"], 1);
        assert_eq!(json["external_push_retry_succeeded_total"], 1);
        assert_eq!(json["external_push_retry_rescheduled_total"], 0);
        assert_eq!(json["external_push_retry_terminal_total"], 0);
        assert_eq!(json["external_push_retry_missing_token_total"], 0);
        assert_eq!(json["external_push_retry_missing_provider_total"], 0);
    }

    #[cfg(feature = "im")]
    #[actix_web::test]
    async fn prometheus_output_contains_external_push_retry_fields() {
        let metrics = SystemMetrics::default();
        metrics.record_updates_external_push_retry_report(ExternalPushRetryWorkerReport {
            due: 2,
            retrying: 2,
            succeeded: 1,
            rescheduled: 1,
            terminal: 1,
            missing_token: 1,
            missing_provider: 1,
        });

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);

        assert!(output.contains("# TYPE external_push_retry_due_total counter"));
        assert!(output.contains("external_push_retry_due_total 2"));
        assert!(output.contains("external_push_retry_claimed_total 2"));
        assert!(output.contains("external_push_retry_succeeded_total 1"));
        assert!(output.contains("external_push_retry_rescheduled_total 1"));
        assert!(output.contains("external_push_retry_terminal_total 1"));
        assert!(output.contains("external_push_retry_missing_token_total 1"));
        assert!(output.contains("external_push_retry_missing_provider_total 1"));
        assert!(output.contains("not equivalent to SDK ACK"));
    }

    #[actix_web::test]
    async fn configure_with_path_exposes_custom_metrics_endpoint() {
        let metrics = web::Data::new(SystemMetrics::default());
        let app = test::init_service(
            App::new()
                .app_data(metrics.clone())
                .configure(|cfg| configure_with_path(cfg, "/prometheus")),
        )
        .await;

        let request = test::TestRequest::get().uri("/prometheus").to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);

        let body = to_bytes(response.into_body()).await.expect("read body");
        let text = std::str::from_utf8(&body).expect("utf8");
        assert!(text.contains("monitoring_metrics_scrapes_total 1"));
        assert!(text.contains("process_uptime_seconds"));
        // Updates metrics exist only with the IM stack (`SystemMetrics::updates`, backend-copy-plan §3).
        assert_eq!(
            text.contains("updates_counter_alloc_db_total"),
            cfg!(feature = "im"),
            "updates metrics must be exported exactly when feature `im` is enabled"
        );
    }
}
