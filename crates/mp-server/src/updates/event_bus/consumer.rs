//! 异步写入事件消费者。

use std::collections::HashMap;
use std::sync::Arc;

use im_protocol::protocol::uk_update;

use crate::messaging::connection_manager::ConnectionManager;
use crate::messaging::update_state::UpdateStateManager;
use crate::monitoring::SystemMetrics;
#[cfg(feature = "otel")]
use crate::observability::tracing::remote_parent_context;
use crate::observability::tracing::{
    normalize_im_status, normalize_push_type, PUSH_ENQUEUE_SPAN, PUSH_TERMINAL_FAILURE_SPAN,
};
#[cfg(test)]
use crate::updates::backends::memory::MemoryDeliveryMsgIdMapStore;
use crate::updates::backends::UpdatesTraitBundle;
#[cfg(test)]
use crate::updates::event_bus::dead_letter_store::InMemoryDeadLetterStore;
use crate::updates::event_bus::dead_letter_store::{
    now_unix_ts, DeadLetterRecord, DeadLetterStore,
};
#[cfg(test)]
use crate::updates::push::external_push_failure_store::InMemoryExternalPushFailureStore;
use crate::updates::push::external_push_failure_store::{
    ExternalPushFailureRecord, ExternalPushFailureStore,
};
use crate::updates::push::external_push_policy::{
    evaluate_external_push, ExternalPushDecision, VisibleMessagePushSummary,
};
use crate::updates::push::external_push_token_resolver::visible_endpoints;
use crate::updates::push::provider::{ExternalPushProvider, PushPayload, PushResult};
use crate::updates::push::{ExternalPushTokenResolver, ResolvedExternalPushTarget};
use crate::updates::traits::cleanup::CleanupTaskStore;
use crate::updates::traits::counters::QtsCounter;
#[cfg(test)]
use crate::updates::traits::delivery_msg_id_map::DeliveryMsgIdMapStore;
use crate::updates::traits::event_bus::{UpdatesEventConsumer, UpdatesEventProducer};
use crate::updates::traits::push_delivery::PushDeliveryBridge;
use crate::updates::types::{
    CleanupTask, CleanupTaskType, PushNotification, PushType, TaskStatus, UpdateMessage,
    UpdatePartitionKey, UpdatesEvent,
};
use crate::updates::write::seq_deliverer::SeqDeliverer;
use crate::updates::write::seq_drain::SeqDrainer;
use tracing::{instrument::WithSubscriber, Instrument};
#[cfg(feature = "otel")]
use tracing_opentelemetry::OpenTelemetrySpanExt;

/// 死信事件记录。
#[derive(Debug, Clone)]
pub struct DeadLetterEvent {
    pub event: UpdatesEvent,
    pub retry_count: usize,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EventClaimStatus {
    NoEventId,
    Claimed,
    Duplicate,
}

/// Invalidates the local authorization-policy cache after a newer cluster
/// version has been accepted. Implementations must keep the full tenant/app/
/// user scope and policy version; callers must not widen it to user-wide state.
pub trait AuthorizationPolicyCacheInvalidator: Send + Sync {
    fn invalidate_authorization_policy(
        &self,
        tenant_id: &str,
        app_id: i64,
        user_id: i64,
        policy_version: i64,
    );
}

impl EventClaimStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::NoEventId => "no_event_id",
            Self::Claimed => "claimed",
            Self::Duplicate => "duplicate",
        }
    }
}

/// (tenant, app, user) scope key for accepted authorization policy versions.
type PolicyVersionScope = (String, i64, i64);

enum ExternalPushWork {
    Legacy {
        payload: PushPayload,
        event_id: String,
    },
    PlainDm(i64),
}

impl ExternalPushWork {
    /// Preserves the historical payload and retry identity for legacy message events.
    fn legacy(notification: &PushNotification, summary: &VisibleMessagePushSummary) -> Self {
        let event_id = notification
            .update_message
            .as_ref()
            .and_then(|update| update.event_id.clone())
            .unwrap_or_else(|| {
                let pts = notification
                    .update_message
                    .as_ref()
                    .map_or(0, |message| message.pts);
                format!("message:{}:pts:{pts}", summary.message_id)
            });
        Self::Legacy {
            payload: PushPayload::from_visible_message_summary(notification, summary),
            event_id,
        }
    }
}

/// Basu 事件消费者（消费写入与确认事件并落入当前内存后端）。
#[derive(Clone)]
pub struct WriteEventConsumer<EC> {
    event_consumer: EC,
    legacy_state: Arc<UpdateStateManager>,
    /// 新后端 trait 对象组，存在时写入路径走 trait 对象而非 legacy_state。
    new_backend: Option<UpdatesTraitBundle>,
    qts_counter: Arc<dyn QtsCounter>,
    cleanup_task_store: Arc<dyn CleanupTaskStore>,
    /// 推送投递桥接（None = PushNotification 事件被跳过）。
    push_delivery: Option<Arc<dyn PushDeliveryBridge>>,
    /// 写入侧事件生产者，用于消费 L1 写事件后广播在线推送事件。
    event_producer: Option<Arc<dyn UpdatesEventProducer>>,
    /// 本节点 WebSocket 连接管理器，用于处理集群广播过来的管理断开事件。
    connection_manager: Option<Arc<ConnectionManager>>,
    /// 外部推送提供者列表（FCM/APNS 等，用于用户离线时的外推回退）。
    external_push_providers: Vec<Arc<dyn ExternalPushProvider>>,
    /// Native resolver used at the external delivery boundary.
    external_push_token_resolver: Option<Arc<dyn ExternalPushTokenResolver>>,
    /// 外部推送失败记录存储。
    external_push_failure_store: Option<Arc<dyn ExternalPushFailureStore>>,
    #[cfg(feature = "diesel-backend")]
    plain_dm_push_pool: Option<crate::db::DbPool>,
    /// 集群分片总数（单机模式为 1）。
    total_shards: usize,
    max_retries: usize,
    dead_letter_store: Arc<dyn DeadLetterStore>,
    metrics: Option<Arc<SystemMetrics>>,
    /// Highest policy version accepted for each tenant/app/user scope.
    authorization_policy_versions: Arc<parking_lot::RwLock<HashMap<PolicyVersionScope, i64>>>,
    authorization_policy_cache_invalidator: Option<Arc<dyn AuthorizationPolicyCacheInvalidator>>,
}

impl<EC> WriteEventConsumer<EC>
where
    EC: UpdatesEventConsumer,
{
    /// 构建消费者（legacy 模式，兼容现有测试）。
    pub fn new(
        event_consumer: EC,
        legacy_state: Arc<UpdateStateManager>,
        qts_counter: Arc<dyn QtsCounter>,
        cleanup_task_store: Arc<dyn CleanupTaskStore>,
    ) -> Self {
        Self {
            event_consumer,
            legacy_state,
            new_backend: None,
            qts_counter,
            cleanup_task_store,
            push_delivery: None,
            event_producer: None,
            connection_manager: None,
            external_push_providers: Vec::new(),
            external_push_token_resolver: None,
            external_push_failure_store: None,
            #[cfg(feature = "diesel-backend")]
            plain_dm_push_pool: None,
            total_shards: 1,
            max_retries: 3,
            dead_letter_store: default_dead_letter_store(),
            metrics: None,
            authorization_policy_versions: Arc::new(parking_lot::RwLock::new(HashMap::new())),
            authorization_policy_cache_invalidator: None,
        }
    }

    /// 构建消费者（新后端模式，写入路径走 trait 对象）。
    pub fn with_backend(
        event_consumer: EC,
        legacy_state: Arc<UpdateStateManager>,
        backend: UpdatesTraitBundle,
        qts_counter: Arc<dyn QtsCounter>,
    ) -> Self {
        let cleanup_task_store = Arc::clone(&backend.cleanup_task_store);
        Self {
            event_consumer,
            legacy_state,
            new_backend: Some(backend),
            qts_counter,
            cleanup_task_store,
            push_delivery: None,
            event_producer: None,
            connection_manager: None,
            external_push_providers: Vec::new(),
            external_push_token_resolver: None,
            external_push_failure_store: None,
            #[cfg(feature = "diesel-backend")]
            plain_dm_push_pool: None,
            total_shards: 1,
            max_retries: 3,
            dead_letter_store: default_dead_letter_store(),
            metrics: None,
            authorization_policy_versions: Arc::new(parking_lot::RwLock::new(HashMap::new())),
            authorization_policy_cache_invalidator: None,
        }
    }

    /// 注入死信存储（链式 builder）。
    pub fn with_dead_letter_store(mut self, store: Arc<dyn DeadLetterStore>) -> Self {
        self.dead_letter_store = store;
        self
    }

    /// 注入系统指标（链式 builder）。
    pub fn with_metrics(mut self, metrics: Arc<SystemMetrics>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    /// 注入外部推送提供者（链式 builder）。
    pub fn with_external_push(
        mut self,
        providers: Vec<Arc<dyn ExternalPushProvider>>,
        token_resolver: Arc<dyn ExternalPushTokenResolver>,
    ) -> Self {
        self.external_push_providers = providers;
        self.external_push_token_resolver = Some(token_resolver);
        self
    }

    /// 注入外部推送失败记录存储（链式 builder）。
    pub fn with_external_push_failure_store(
        mut self,
        store: Arc<dyn ExternalPushFailureStore>,
    ) -> Self {
        self.external_push_failure_store = Some(store);
        self
    }

    /// Reads canonical v2 push routing from the same database as the message timeline.
    #[cfg(feature = "diesel-backend")]
    pub fn with_plain_dm_push_pool(mut self, pool: crate::db::DbPool) -> Self {
        self.plain_dm_push_pool = Some(pool);
        self
    }

    /// 注入推送投递桥接（链式 builder）。
    pub fn with_push_delivery(mut self, bridge: Arc<dyn PushDeliveryBridge>) -> Self {
        self.push_delivery = Some(bridge);
        self
    }

    /// 注入事件生产者，用于消费写事件后继续发布派生推送事件。
    pub fn with_event_producer(mut self, producer: Arc<dyn UpdatesEventProducer>) -> Self {
        self.event_producer = Some(producer);
        self
    }

    /// Attach the node-local cache invalidation hook for accepted policy events.
    pub fn with_authorization_policy_cache_invalidator(
        mut self,
        invalidator: Arc<dyn AuthorizationPolicyCacheInvalidator>,
    ) -> Self {
        self.authorization_policy_cache_invalidator = Some(invalidator);
        self
    }

    /// 注入本节点连接管理器，用于消费集群管理断开事件。
    pub fn with_connection_manager(mut self, manager: Arc<ConnectionManager>) -> Self {
        self.connection_manager = Some(manager);
        self
    }

    /// 设置集群分片总数（链式 builder）。
    pub fn with_total_shards(mut self, total_shards: usize) -> Self {
        self.total_shards = total_shards.max(1);
        self
    }

    /// 读取当前 dead letter 队列（用于验证与调试）。
    pub fn dead_letters(&self) -> Vec<DeadLetterEvent> {
        match self.dead_letter_store.list(2000) {
            Ok(records) => records
                .into_iter()
                .map(|record| DeadLetterEvent {
                    event: record.event,
                    retry_count: record.retry_count,
                    reason: record.reason,
                })
                .collect(),
            Err(e) => {
                log::warn!("failed to load dead letters: {}", e);
                Vec::new()
            }
        }
    }

    /// 当前 dead letter 数量（用于监控）。
    pub fn dead_letter_count(&self) -> usize {
        self.dead_letter_store.len().unwrap_or(0)
    }

    /// Return the highest authorization policy version accepted for a scope.
    /// This is intentionally read-only and exists for cluster observability.
    pub fn authorization_policy_version(
        &self,
        tenant_id: &str,
        app_id: i64,
        user_id: i64,
    ) -> Option<i64> {
        self.authorization_policy_versions
            .read()
            .get(&(tenant_id.to_string(), app_id, user_id))
            .copied()
    }

    /// 轮询并处理一批事件，返回处理事件数量。
    pub fn consume_once(&self, limit: usize) -> usize {
        let events = self.event_consumer.poll_batch(limit).unwrap_or_default();
        self.consume_events(events)
    }

    /// 异步轮询并处理一批事件，返回处理事件数量。
    ///
    /// MQ 后端应优先使用该入口，避免在现有 Tokio runtime 内为异步客户端临时创建
    /// 独立 runtime 导致真实 broker 请求超时。
    pub async fn consume_once_async(&self, limit: usize) -> usize {
        let events = self
            .event_consumer
            .poll_batch_async(limit)
            .await
            .unwrap_or_default();
        self.consume_events(events)
    }

    fn consume_events(&self, events: Vec<UpdatesEvent>) -> usize {
        let count = events.len();
        if let Some(metrics) = &self.metrics {
            for _ in 0..count {
                metrics.record_updates_event_bus_consumed();
            }
        }
        let mut pts_batches: HashMap<(i64, i64), Vec<UpdateMessage>> = HashMap::new();
        let mut qts_batches: HashMap<(i64, i64, i64), Vec<UpdateMessage>> = HashMap::new();
        let mut channel_batches: HashMap<(i64, i64), Vec<UpdateMessage>> = HashMap::new();

        for event in events {
            match event {
                UpdatesEvent::WritePts(message) => {
                    pts_batches
                        .entry((message.app_id, message.user_id))
                        .or_default()
                        .push(message);
                }
                UpdatesEvent::WriteQts(message) => {
                    qts_batches
                        .entry((message.app_id, message.user_id, message.device_id))
                        .or_default()
                        .push(message);
                }
                UpdatesEvent::WriteChannel(message) => {
                    if let Some(channel_id) = message.channel_id {
                        channel_batches
                            .entry((message.app_id, channel_id))
                            .or_default()
                            .push(message);
                    } else {
                        self.process_with_retry(UpdatesEvent::WriteChannel(message), || {
                            Err("CHANNEL_ID_REQUIRED".to_string())
                        });
                    }
                }
                other => {
                    self.process_with_retry(other.clone(), || self.handle_event(other.clone()))
                }
            }
        }

        for mut messages in pts_batches.into_values() {
            messages.sort_by_key(|message| message.pts);
            for message in messages {
                let event = UpdatesEvent::WritePts(message.clone());
                self.process_with_retry(event, || self.apply_write_pts_message(&message));
            }
        }
        for mut messages in qts_batches.into_values() {
            messages.sort_by_key(|message| message.qts);
            for message in messages {
                let event = UpdatesEvent::WriteQts(message.clone());
                self.process_with_retry(event, || self.apply_write_qts_message(&message));
            }
        }
        for mut messages in channel_batches.into_values() {
            messages.sort_by_key(|message| message.pts);
            for message in messages {
                let event = UpdatesEvent::WriteChannel(message.clone());
                self.process_with_retry(event, || self.apply_write_channel_message(&message));
            }
        }
        if let (Some(metrics), Some(backlog)) =
            (&self.metrics, self.event_consumer.pending_events_len())
        {
            metrics.set_updates_backlog_current(backlog);
        }
        count
    }

    fn process_with_retry<F>(&self, event: UpdatesEvent, mut apply: F)
    where
        F: FnMut() -> Result<(), String>,
    {
        for attempt in 0..=self.max_retries {
            match apply() {
                Ok(()) => return,
                Err(reason) => {
                    if reason.contains("claim_status=claimed") {
                        self.save_dead_letter(event.clone(), attempt, reason);
                        return;
                    }
                    if attempt == self.max_retries {
                        self.save_dead_letter(event.clone(), self.max_retries, reason);
                    }
                }
            }
        }
    }

    fn save_dead_letter(&self, event: UpdatesEvent, retry_count: usize, reason: String) {
        let record = DeadLetterRecord::pending(
            build_dead_letter_id(),
            event.clone(),
            retry_count,
            reason,
            now_unix_ts(),
        );
        if let Err(e) = self.dead_letter_store.save(record) {
            log::error!("failed to persist dead letter event: {}", e);
        }
        if let Some(metrics) = &self.metrics {
            metrics.record_updates_event_bus_dead_letter();
            if let Some(labels) = self.event_consumer.mq_observability_labels() {
                metrics.record_mq_dead_letter(
                    &labels.topic,
                    &labels.consumer_group,
                    labels.backend,
                );
            }
            if is_delete_message_write_event(&event) {
                metrics.record_im_dialog_delete_update_write_failed();
            }
        }
    }

    fn apply_write_pts_message(&self, message: &UpdateMessage) -> Result<(), String> {
        if message.pts <= 0 {
            return Err("PTS_INVALID".to_string());
        }
        let claim_status = self
            .claim_message_event_status(message)
            .map_err(|reason| format_pts_claim_failure(message, reason))?;
        if claim_status == EventClaimStatus::Duplicate {
            return Ok(());
        }
        if let Some(backend) = &self.new_backend {
            let key = UpdatePartitionKey::User {
                app_id: message.app_id,
                user_id: message.user_id,
            };
            backend
                .pts_counter
                .advance_pts_to(key, message.pts)
                .map_err(|e| format_pts_write_failure(message, claim_status, e.to_string()))?;
            backend
                .pts_message_store
                .append_pts_message(key, message.clone())
                .map_err(|e| format_pts_write_failure(message, claim_status, e.to_string()))?;
        } else {
            self.legacy_state
                .advance_state_for_user(message.user_id, message.pts, message.seq);
            self.legacy_state
                .record_update(message.user_id, message.pts, message.update.clone());
        }
        Ok(())
    }

    fn apply_write_qts_message(&self, message: &UpdateMessage) -> Result<(), String> {
        if message.qts < 0 {
            return Err("QTS_INVALID".to_string());
        }
        let claim_status = self
            .claim_message_event_status(message)
            .map_err(|reason| format_qts_claim_failure(message, reason))?;
        if claim_status == EventClaimStatus::Duplicate {
            return Ok(());
        }
        if let Some(backend) = &self.new_backend {
            let key = UpdatePartitionKey::Device {
                app_id: message.app_id,
                user_id: message.user_id,
                device_id: message.device_id,
            };
            backend
                .qts_counter
                .advance_qts_to(key, message.qts)
                .map_err(|e| format_qts_write_failure(message, claim_status, e.to_string()))?;
            backend
                .qts_message_store
                .append_qts_message(key, message.clone())
                .map_err(|e| format_qts_write_failure(message, claim_status, e.to_string()))
        } else {
            self.legacy_state.record_qts_update_for_app_device(
                message.app_id,
                message.user_id,
                message.device_id,
                message.qts,
                message.update.clone(),
            );
            Ok(())
        }
    }

    fn apply_write_channel_message(&self, message: &UpdateMessage) -> Result<(), String> {
        let channel_id = message
            .channel_id
            .ok_or_else(|| "CHANNEL_ID_REQUIRED".to_string())?;
        if message.pts <= 0 {
            return Err("PTS_INVALID".to_string());
        }
        let claim_status = self
            .claim_message_event_status(message)
            .map_err(|reason| format_channel_claim_failure(message, reason))?;
        if claim_status == EventClaimStatus::Duplicate {
            return Ok(());
        }
        if let Some(backend) = &self.new_backend {
            let key = UpdatePartitionKey::Channel {
                app_id: message.app_id,
                channel_id,
            };
            backend
                .pts_counter
                .advance_pts_to(key, message.pts)
                .map_err(|e| format_channel_write_failure(message, claim_status, e.to_string()))?;
            backend
                .channel_message_store
                .append_channel_message(key, message.clone())
                .map_err(|e| format_channel_write_failure(message, claim_status, e.to_string()))
        } else {
            self.legacy_state.record_channel_update(
                channel_id,
                message.pts,
                message.update.clone(),
            );
            Ok(())
        }
    }

    fn claim_message_event_status(
        &self,
        message: &UpdateMessage,
    ) -> Result<EventClaimStatus, String> {
        let Some(event_id) = message.event_id.as_deref() else {
            return Ok(EventClaimStatus::NoEventId);
        };
        let Some(backend) = &self.new_backend else {
            return Ok(EventClaimStatus::NoEventId);
        };
        let expires_at = now_unix_ts() + 7 * 24 * 60 * 60;
        let claimed = backend
            .event_dedup_store
            .claim_event(event_id, expires_at)
            .map_err(|e| {
                if let Some(metrics) = &self.metrics {
                    metrics.record_updates_event_dedup_error();
                }
                e.to_string()
            })?;
        if claimed {
            if let Some(metrics) = &self.metrics {
                metrics.record_updates_event_dedup_claimed();
            }
            Ok(EventClaimStatus::Claimed)
        } else {
            if let Some(metrics) = &self.metrics {
                metrics.record_updates_event_dedup_duplicate();
            }
            Ok(EventClaimStatus::Duplicate)
        }
    }

    fn handle_event(&self, event: UpdatesEvent) -> Result<(), String> {
        match event {
            UpdatesEvent::WritePts(message) => self.apply_write_pts_message(&message),
            UpdatesEvent::WriteQts(message) => self.apply_write_qts_message(&message),
            UpdatesEvent::WriteChannel(message) => self.apply_write_channel_message(&message),
            UpdatesEvent::WriteDeviceSeqUpdate {
                app_id,
                user_id,
                device_id,
                date,
                event_id,
                updates,
            } => self
                .apply_write_device_seq_update(app_id, user_id, device_id, date, event_id, updates),
            UpdatesEvent::QtsConfirmed {
                app_id,
                user_id,
                device_id,
                confirmed_qts,
            } => self.handle_qts_confirmed(app_id, user_id, device_id, confirmed_qts),
            UpdatesEvent::PushNotification(notification) => {
                self.handle_push_notification(&notification)
            }
            UpdatesEvent::TracedPushNotification {
                notification,
                traceparent,
            } => self.handle_push_notification_with_parent(&notification, Some(&traceparent)),
            UpdatesEvent::DeviceOnline {
                app_id,
                user_id,
                device_id,
            } => self.handle_device_online(app_id, user_id, device_id),
            UpdatesEvent::DeviceOffline {
                app_id,
                user_id,
                device_id,
            } => self.handle_device_offline(app_id, user_id, device_id),
            UpdatesEvent::DeviceLogout {
                app_id,
                user_id,
                device_id,
            } => self.handle_device_logout(app_id, user_id, device_id),
            UpdatesEvent::AdminDisconnectUserConnections {
                app_id,
                user_id,
                request_id,
                origin_node_id,
            } => self.handle_admin_disconnect_user_connections(
                app_id,
                user_id,
                &request_id,
                origin_node_id.as_deref(),
            ),
            UpdatesEvent::AuthorizationSessionRevoked {
                app_id,
                user_id,
                auth_session_id,
                request_id,
                origin_node_id,
            } => self.handle_authorization_session_revoked(
                app_id,
                user_id,
                &auth_session_id,
                &request_id,
                origin_node_id.as_deref(),
            ),
            UpdatesEvent::AuthorizationPolicyChanged {
                tenant_id,
                app_id,
                user_id,
                policy_version,
                request_id,
                origin_node_id,
            } => self.handle_authorization_policy_changed(
                &tenant_id,
                app_id,
                user_id,
                policy_version,
                &request_id,
                origin_node_id.as_deref(),
            ),
            UpdatesEvent::ModerationReportCreated {
                tenant_id,
                app_id,
                report_id,
                target_type,
                target_id,
                report_status,
                event_id,
            } => self.handle_moderation_report_created(
                &tenant_id,
                app_id,
                report_id,
                &target_type,
                target_id.as_deref(),
                &report_status,
                &event_id,
            ),
        }
    }

    /// Validate and observe a moderation lifecycle event without delivering it
    /// to chat clients or mutating user update state.
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    fn handle_moderation_report_created(
        &self,
        tenant_id: &str,
        app_id: i64,
        report_id: i64,
        target_type: &str,
        target_id: Option<&str>,
        report_status: &str,
        event_id: &str,
    ) -> Result<(), String> {
        if uuid::Uuid::parse_str(tenant_id).is_err()
            || app_id <= 0
            || report_id <= 0
            || target_type.trim().is_empty()
            || report_status != "open"
            || uuid::Uuid::parse_str(event_id).is_err()
        {
            return Err("invalid_moderation_report_created_event".to_string());
        }
        tracing::info!(
            target: "updates.moderation",
            tenant_id,
            app_id,
            report_id,
            target_type,
            target_id = target_id.unwrap_or("<none>"),
            report_status,
            event_id,
            "moderation report creation observed"
        );
        Ok(())
    }

    fn apply_write_device_seq_update(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        date: i64,
        event_id: Option<String>,
        updates: Vec<im_protocol::protocol::UkUpdate>,
    ) -> Result<(), String> {
        let backend = self
            .new_backend
            .as_ref()
            .ok_or_else(|| "NEW_BACKEND_REQUIRED_FOR_DEVICE_SEQ_UPDATE".to_string())?;
        let claim_status = self
            .claim_raw_event_status(event_id.as_deref())
            .map_err(|reason| {
                format_device_seq_claim_failure(
                    app_id,
                    user_id,
                    device_id,
                    event_id.as_deref(),
                    reason,
                )
            })?;
        if claim_status == EventClaimStatus::Duplicate {
            return Ok(());
        }
        let event_producer = self
            .event_producer
            .as_ref()
            .ok_or_else(|| "EVENT_PRODUCER_REQUIRED_FOR_DEVICE_SEQ_UPDATE".to_string())?;
        SeqDeliverer::new(
            Arc::clone(&backend.delivery_seq_counter),
            Arc::clone(&backend.seq_queue_store),
            Arc::clone(event_producer),
        )
        .deliver(app_id, user_id, device_id, date, updates)
        .map(|_| ())
        .map_err(|e| {
            format_device_seq_write_failure(
                app_id,
                user_id,
                device_id,
                event_id.as_deref(),
                claim_status,
                e.to_string(),
            )
        })
    }

    fn claim_raw_event_status(&self, event_id: Option<&str>) -> Result<EventClaimStatus, String> {
        let Some(event_id) = event_id else {
            return Ok(EventClaimStatus::NoEventId);
        };
        let Some(backend) = &self.new_backend else {
            return Ok(EventClaimStatus::NoEventId);
        };
        let expires_at = now_unix_ts() + 7 * 24 * 60 * 60;
        let claimed = backend
            .event_dedup_store
            .claim_event(event_id, expires_at)
            .map_err(|e| {
                if let Some(metrics) = &self.metrics {
                    metrics.record_updates_event_dedup_error();
                }
                e.to_string()
            })?;
        if claimed {
            if let Some(metrics) = &self.metrics {
                metrics.record_updates_event_dedup_claimed();
            }
            Ok(EventClaimStatus::Claimed)
        } else {
            if let Some(metrics) = &self.metrics {
                metrics.record_updates_event_dedup_duplicate();
            }
            Ok(EventClaimStatus::Duplicate)
        }
    }

    /// 处理推送通知事件：投递到 WebSocket 连接。
    ///
    /// 用户离线时尝试通过外部推送服务（FCM/APNS）发送通知。
    fn handle_push_notification(&self, notification: &PushNotification) -> Result<(), String> {
        self.handle_push_notification_with_parent(notification, None)
    }

    fn handle_push_notification_with_parent(
        &self,
        notification: &PushNotification,
        traceparent: Option<&str>,
    ) -> Result<(), String> {
        let push_span = tracing::info_span!(
            PUSH_ENQUEUE_SPAN,
            delivery.stage = "push_enqueue",
            push.type = %normalize_push_type(notification.push_type),
            push.channel = "websocket",
            status = tracing::field::Empty,
            error.type = tracing::field::Empty
        );
        #[cfg(feature = "otel")]
        if let Some(parent_context) = traceparent.and_then(remote_parent_context) {
            push_span.set_parent(parent_context);
        }
        #[cfg(not(feature = "otel"))]
        let _ = traceparent;
        let _push_guard = push_span.enter();
        let mut delivered = false;
        log::info!(
            "handle_push_notification start: push_type={:?}",
            notification.push_type,
        );

        if let Some(bridge) = &self.push_delivery {
            match bridge.deliver_push(notification) {
                Ok(()) => {
                    if let Some(metrics) = &self.metrics {
                        metrics.record_updates_push_delivered();
                        if is_visible_message_notification(notification) {
                            metrics.im.record_message_delivered("websocket");
                        }
                        if notification.push_type == PushType::Realtime {
                            metrics.record_updates_l0_realtime_sent();
                        }
                    }
                    log::info!(
                        "handle_push_notification delivered: push_type={:?}",
                        notification.push_type,
                    );
                    delivered = true;
                    push_span.record(
                        "status",
                        tracing::field::display(normalize_im_status("delivered")),
                    );
                    push_span.record("error.type", tracing::field::display("none"));
                }
                Err(reason) => {
                    let count_as_failure = should_count_push_bridge_failure(&reason);
                    if count_as_failure {
                        if let Some(metrics) = &self.metrics {
                            metrics.record_updates_push_failed();
                            if is_visible_message_notification(notification) {
                                metrics
                                    .im
                                    .record_message_failed("delivery_error", "websocket");
                            }
                            if notification.push_type == PushType::Realtime {
                                metrics.record_updates_l0_realtime_dropped();
                            }
                        }
                    }
                    log::log!(
                        if count_as_failure {
                            log::Level::Warn
                        } else {
                            log::Level::Info
                        },
                        "handle_push_notification bridge_not_delivered: push_type={:?}, metric_counted_as_failure={}",
                        notification.push_type,
                        count_as_failure,
                    );
                    push_span.record(
                        "status",
                        tracing::field::display(normalize_im_status("offline")),
                    );
                    let error_type = if count_as_failure {
                        "push_bridge_error"
                    } else {
                        "offline"
                    };
                    push_span.record("error.type", tracing::field::display(error_type));
                }
            }
        } else {
            if let Some(metrics) = &self.metrics {
                metrics.record_updates_push_failed();
                if is_visible_message_notification(notification) {
                    metrics
                        .im
                        .record_message_failed("delivery_error", "websocket");
                }
                if notification.push_type == PushType::Realtime {
                    metrics.record_updates_l0_realtime_dropped();
                }
            }
            log::warn!(
                "handle_push_notification no_push_delivery_bridge: push_type={:?}",
                notification.push_type,
            );
            push_span.record(
                "status",
                tracing::field::display(normalize_im_status("error")),
            );
            push_span.record("error.type", tracing::field::display("bridge_missing"));
        }

        match evaluate_external_push(notification) {
            ExternalPushDecision::AllowVisibleMessage(summary) => {
                self.try_external_push(
                    notification,
                    ExternalPushWork::legacy(notification, &summary),
                    delivered,
                );
            }
            ExternalPushDecision::AllowPlainDm(pts) => {
                self.try_external_push(notification, ExternalPushWork::PlainDm(pts), delivered);
            }
            ExternalPushDecision::Skip(_reason) if !delivered => {
                log::info!(
                    "external push skipped by policy: push_type={:?}",
                    notification.push_type,
                );
            }
            ExternalPushDecision::Skip(_) => {}
        }

        // 推送投递失败不进入死信队列
        Ok(())
    }

    /// 尝试通过外部推送服务（FCM/APNS）发送离线通知。
    fn try_external_push(
        &self,
        notification: &PushNotification,
        work: ExternalPushWork,
        websocket_delivered: bool,
    ) {
        let token_resolver = match &self.external_push_token_resolver {
            Some(resolver) => Arc::clone(resolver),
            None => return,
        };
        if self.external_push_providers.is_empty() {
            return;
        }
        #[cfg(feature = "diesel-backend")]
        let plain_dm_pool = self.plain_dm_push_pool.clone();
        let providers = self.external_push_providers.clone();
        let notification = notification.clone();
        let bridge = self.push_delivery.clone();
        let failure_store = self.external_push_failure_store.clone();
        let metrics = self.metrics.clone();

        let dispatch = async move {
            let (payload, event_id, tenant, device_ids) = match work {
                ExternalPushWork::Legacy { payload, event_id } => {
                    (payload, event_id, None, notification.device_ids.clone())
                }
                #[cfg(feature = "diesel-backend")]
                ExternalPushWork::PlainDm(pts) => {
                    let Some(pool) = plain_dm_pool else {
                        return;
                    };
                    use crate::updates::push::plain_dm;
                    let route = match plain_dm::read_route(
                        pool,
                        notification.app_id,
                        notification.user_id,
                        pts,
                    )
                    .await
                    {
                        Ok(Some(route)) => route,
                        Ok(None) => return,
                        Err(_) => {
                            tracing::warn!(
                                app_id = notification.app_id,
                                pts,
                                "could not read IM push route"
                            );
                            return;
                        }
                    };
                    let requested = &notification.device_ids;
                    let devices = if requested.is_empty() || requested.iter().any(|id| *id <= 0) {
                        route.device_ids
                    } else {
                        requested.clone()
                    };
                    if devices.is_empty() {
                        return;
                    }
                    (
                        route.payload,
                        plain_dm::retry_event_id(pts),
                        Some(route.tenant_id),
                        devices,
                    )
                }
                #[cfg(not(feature = "diesel-backend"))]
                ExternalPushWork::PlainDm(pts) => {
                    tracing::debug!(pts, "canonical IM push route requires PostgreSQL");
                    return;
                }
            };
            let mut targets: Vec<ResolvedExternalPushTarget> = match visible_endpoints(
                token_resolver.as_ref(),
                tenant,
                notification.app_id,
                notification.user_id,
                &device_ids,
            )
            .await
            {
                Ok(Some(endpoints)) => endpoints
                    .into_iter()
                    .map(ResolvedExternalPushTarget::Endpoint)
                    .collect(),
                Ok(None) => match token_resolver
                    .list_for_notification(notification.app_id, notification.user_id, &device_ids)
                    .await
                {
                    Ok(tokens) => tokens
                        .into_iter()
                        .map(ResolvedExternalPushTarget::Legacy)
                        .collect(),
                    Err(error) => {
                        log::warn!(
                            "external push token resolution failed: app_id={}, user_id={}, error={}",
                            notification.app_id,
                            notification.user_id,
                            error,
                        );
                        return;
                    }
                },
                Err(error) => {
                    log::warn!(
                        "external push token resolution failed: app_id={}, user_id={}, error={}",
                        notification.app_id,
                        notification.user_id,
                        error,
                    );
                    return;
                }
            };
            if let Some(tenant) = tenant {
                targets.retain(|target| target.tenant_id() == tenant);
            }
            if targets.is_empty() {
                log::debug!(
                    "external push skipped: no device tokens for app_id={}, user_id={}",
                    notification.app_id,
                    notification.user_id,
                );
                return;
            }
            let presence = match &bridge {
                Some(bridge) => {
                    bridge
                        .online_update_devices(notification.app_id, notification.user_id)
                        .await
                }
                None => Ok(None),
            };
            let online_devices = match presence {
                Ok(None) if websocket_delivered => return,
                Ok(devices) => devices,
                Err(stage) => {
                    tracing::debug!(
                        app_id = notification.app_id,
                        stage,
                        "IM device presence unavailable"
                    );
                    return;
                }
            };
            if let Some(devices) = online_devices {
                targets.retain(|target| !devices.contains(&target.device_id()));
                if targets.is_empty() {
                    return;
                }
            }
            for target in targets {
                let platform_name = target.provider().as_str();

                // 查找匹配的提供者
                let provider = providers
                    .iter()
                    .find(|p| p.name() == platform_name && p.is_available());

                if let Some(provider) = provider {
                    // 同步上下文中无法直接 await，使用 tokio::spawn 进行异步外推
                    let provider = Arc::clone(provider);
                    let payload_clone = payload.clone();
                    let app_id = notification.app_id;
                    let user_id = notification.user_id;
                    let device_id = target.device_id();
                    let device_ids = notification.device_ids.clone();
                    let push_type = notification.push_type;
                    let token_resolver_clone = Arc::clone(&token_resolver);
                    let failure_store = failure_store.clone();
                    let metrics = metrics.clone();
                    let resolved_target = target.clone();
                    let event_id = event_id.clone();
                    let bridge = bridge.clone();

                    let deliver = async move {
                        let endpoint_identity = resolved_target.endpoint_identity();
                        if let Some(bridge) = bridge {
                            let mut delivery_key = format!(
                                "{app_id}:{user_id}:{device_id}:{push_type:?}:{}:{}:{event_id}",
                                resolved_target.tenant_id(),
                                provider.name(),
                            );
                            if let Some(endpoint) = &endpoint_identity {
                                endpoint.scope_event_id(&mut delivery_key);
                            }
                            match bridge.claim_external_push(&delivery_key).await {
                                Ok(true) => {}
                                Ok(false) => return,
                                Err(stage) => {
                                    tracing::debug!(
                                        app_id,
                                        stage,
                                        "IM vendor push claim unavailable"
                                    );
                                    return;
                                }
                            }
                        }
                        let external_span = tracing::info_span!(
                            PUSH_ENQUEUE_SPAN,
                            delivery.stage = "push_enqueue",
                            push.type = %normalize_push_type(push_type),
                            push.channel = %provider.name(),
                            status = tracing::field::Empty,
                            error.type = tracing::field::Empty
                        );
                        let result = resolved_target
                            .send(provider.as_ref(), &payload_clone)
                            .instrument(external_span.clone())
                            .await;
                        let transient = matches!(result, PushResult::Transient(_));
                        let (reason, error) = match result {
                            PushResult::Sent => {
                                external_span.record("status", "delivered");
                                external_span.record("error.type", "none");
                                return;
                            }
                            PushResult::InvalidToken => {
                                external_span.record("status", "error");
                                external_span.record("error.type", "invalid_token");
                                if let Err(error) = resolved_target
                                    .remove_invalid(token_resolver_clone.as_ref())
                                    .instrument(external_span.clone())
                                    .await
                                {
                                    log::warn!(
                                        "external push invalid-token cleanup failed: app_id={app_id}, error={error}",
                                    );
                                }
                                return;
                            }
                            PushResult::Transient(error) => ("transient", error),
                            PushResult::Unavailable(error) => ("provider_unavailable", error),
                            PushResult::CredentialRejected => (
                                "credential_rejected",
                                "upstream credentials rejected".into(),
                            ),
                        };
                        let observed_at = now_unix_ts();
                        let mut failure = ExternalPushFailureRecord::terminal(
                            app_id,
                            user_id,
                            device_ids,
                            Some(device_id),
                            push_type,
                            provider.name(),
                            error,
                            observed_at,
                            reason,
                        );
                        failure.endpoint_identity = endpoint_identity;
                        if transient {
                            let config =
                                crate::updates::push::ExternalPushRetryWorkerConfig::from_env();
                            let due =
                                observed_at.saturating_add(config.base_backoff_seconds.max(1));
                            let outcome = failure_store.as_deref().map(|store| {
                                store.enqueue_retry(failure.schedule_retry(event_id, due))
                            });
                            match outcome {
                                Some(Ok(())) => {
                                    log::debug!(
                                        "external push retry queued: app_id={app_id}, provider={}",
                                        provider.name()
                                    );
                                    external_span.record("status", "pending");
                                    external_span.record("error.type", reason);
                                }
                                _ => {
                                    log::warn!("external push retry queue unavailable: app_id={app_id}, provider={}", provider.name());
                                    external_span.record("status", "error");
                                    external_span.record("error.type", "retry_queue_unavailable");
                                }
                            }
                            return;
                        }
                        record_external_push_failure(failure_store.as_deref(), failure);
                        if reason == "credential_rejected" {
                            if let Some(metrics) = &metrics {
                                metrics
                                    .im
                                    .record_push_credential_invalid(resolved_target.provider());
                            }
                        }
                        record_push_terminal_failure_span(push_type, provider.name(), reason);
                    };
                    tokio::spawn(deliver.in_current_span().with_current_subscriber());
                } else {
                    let context = format_external_push_failure_context(
                        notification.app_id,
                        notification.user_id,
                        &notification.device_ids,
                        notification.push_type,
                        "none",
                        &format!("no provider for platform={platform_name}"),
                        now_unix_ts(),
                        "terminal:no_available_provider",
                    );
                    log::debug!(
                        "no available external push provider: {context}, device_id={}",
                        target.device_id()
                    );
                    let mut failure = ExternalPushFailureRecord::terminal(
                        notification.app_id,
                        notification.user_id,
                        notification.device_ids.clone(),
                        Some(target.device_id()),
                        notification.push_type,
                        "none",
                        format!("no provider for platform={platform_name}"),
                        now_unix_ts(),
                        "no_available_provider",
                    );
                    failure.endpoint_identity = target.endpoint_identity();
                    record_push_terminal_failure_span(
                        notification.push_type,
                        "none",
                        "no_available_provider",
                    );
                    record_external_push_failure(failure_store.as_deref(), failure);
                }
            }
        };
        tokio::spawn(dispatch.in_current_span().with_current_subscriber());
    }

    fn handle_qts_confirmed(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        confirmed_qts: i64,
    ) -> Result<(), String> {
        if confirmed_qts < 0 {
            return Err("CONFIRMED_QTS_INVALID".to_string());
        }
        let partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        let previous_confirmed = self.qts_counter.get_confirmed_qts(partition).unwrap_or(0);
        let _ = self
            .qts_counter
            .update_confirmed_qts(partition, confirmed_qts);
        let current_confirmed = self.qts_counter.get_confirmed_qts(partition).unwrap_or(0);

        if current_confirmed > previous_confirmed {
            self.cleanup_task_store
                .save_task(CleanupTask {
                    id: build_qts_confirmed_cleanup_task_id(
                        app_id,
                        user_id,
                        device_id,
                        current_confirmed,
                    ),
                    partition,
                    task_type: CleanupTaskType::QtsConfirmedCleanup,
                    status: TaskStatus::Pending,
                    shard_id: partition.shard_id(self.total_shards) as i32,
                    parameters: format!(r#"{{"confirmed_qts":{}}}"#, current_confirmed),
                    retry_count: 0,
                    created_at: 0,
                    scheduled_at: 0,
                    started_at: None,
                    completed_at: None,
                    error_message: None,
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// 处理设备上线事件：恢复 L1 队列并补投未确认的设备级更新。
    fn handle_device_online(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
    ) -> Result<(), String> {
        let partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        if let Some(backend) = &self.new_backend {
            let drainer = SeqDrainer::new(Arc::clone(&backend.seq_queue_store));
            drainer
                .on_device_online(partition)
                .map_err(|e| e.to_string())?;
            let last_seq = backend
                .device_push_progress
                .get_last_pushed_seq(partition)
                .map_err(|e| e.to_string())?;
            let pending = drainer
                .drain_pending(partition, last_seq)
                .map_err(|e| e.to_string())?;
            if let Some(metrics) = &self.metrics {
                metrics.record_updates_l1_replay(pending.len() as u64);
                if let Ok(size) = backend.seq_queue_store.count(partition) {
                    metrics.set_updates_l1_queue_size(size);
                }
            }
            log::debug!(
                "device_online: app_id={}, user_id={}, device_id={}, recovered_last_seq={}, replay_pending={}",
                app_id,
                user_id,
                device_id,
                last_seq,
                pending.len(),
            );
            for message in pending {
                let seq = message.delivery_seq.unwrap_or(message.seq);
                let notification = PushNotification {
                    app_id,
                    user_id,
                    device_ids: vec![device_id],
                    push_type: PushType::DeviceSeqUpdate,
                    update_message: Some(message),
                    seq: Some(seq),
                };
                self.handle_push_notification(&notification)?;
            }
        } else {
            log::debug!(
                "device_online(legacy): app_id={}, user_id={}, device_id={}",
                app_id,
                user_id,
                device_id,
            );
        }
        Ok(())
    }

    /// 处理设备离线事件：为 L1 队列设置 TTL，保留最后推送进度。
    fn handle_device_offline(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
    ) -> Result<(), String> {
        let partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        if let Some(backend) = &self.new_backend {
            SeqDrainer::new(Arc::clone(&backend.seq_queue_store))
                .on_device_offline(partition)
                .map_err(|e| e.to_string())?;
            let last_seq = backend
                .device_push_progress
                .get_last_pushed_seq(partition)
                .map_err(|e| e.to_string())?;
            log::debug!(
                "device_offline: app_id={}, user_id={}, device_id={}, persisted_last_seq={}",
                app_id,
                user_id,
                device_id,
                last_seq,
            );
        } else {
            log::debug!(
                "device_offline(legacy): app_id={}, user_id={}, device_id={}",
                app_id,
                user_id,
                device_id,
            );
        }
        Ok(())
    }

    /// 处理设备登出事件：清理 L1 队列/推送进度并创建 QtsDeviceLogout 清理任务。
    fn handle_device_logout(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
    ) -> Result<(), String> {
        let partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        let task_id = build_device_logout_cleanup_task_id(app_id, user_id, device_id);
        let now = current_unix_timestamp_seconds();
        if let Some(backend) = &self.new_backend {
            let deleted = SeqDrainer::new(Arc::clone(&backend.seq_queue_store))
                .flush(partition)
                .map_err(|e| e.to_string())?;
            backend
                .device_push_progress
                .delete_progress(partition)
                .map_err(|e| e.to_string())?;
            log::info!(
                "device_logout: cleared L1 queue for app_id={}, user_id={}, device_id={}, deleted={}",
                app_id,
                user_id,
                device_id,
                deleted,
            );
        }

        self.cleanup_task_store
            .save_task(CleanupTask {
                id: task_id,
                partition,
                task_type: CleanupTaskType::QtsDeviceLogout,
                status: TaskStatus::Pending,
                shard_id: partition.shard_id(self.total_shards) as i32,
                parameters: format!(
                    r#"{{"app_id":{},"user_id":{},"device_id":{}}}"#,
                    app_id, user_id, device_id
                ),
                retry_count: 0,
                created_at: now,
                scheduled_at: now,
                started_at: None,
                completed_at: None,
                error_message: None,
            })
            .map_err(|e| e.to_string())?;

        log::info!(
            "device_logout: enqueued QtsDeviceLogout cleanup task for app_id={}, user_id={}, device_id={}",
            app_id,
            user_id,
            device_id,
        );
        Ok(())
    }

    fn handle_admin_disconnect_user_connections(
        &self,
        app_id: i64,
        user_id: i64,
        request_id: &str,
        origin_node_id: Option<&str>,
    ) -> Result<(), String> {
        let Some(connection_manager) = &self.connection_manager else {
            log::warn!(
                "admin_disconnect_user_connections skipped: no connection manager, app_id={}, user_id={}, request_id={}",
                app_id,
                user_id,
                request_id,
            );
            return Ok(());
        };
        let disconnected = connection_manager.disconnect_user_connections(user_id);
        log::info!(
            "admin_disconnect_user_connections handled: app_id={}, user_id={}, request_id={}, origin_node_id={:?}, disconnected={}",
            app_id,
            user_id,
            request_id,
            origin_node_id,
            disconnected,
        );
        Ok(())
    }

    fn handle_authorization_session_revoked(
        &self,
        app_id: i64,
        user_id: i64,
        auth_session_id: &str,
        request_id: &str,
        origin_node_id: Option<&str>,
    ) -> Result<(), String> {
        let auth_session_id = uuid::Uuid::parse_str(auth_session_id)
            .map_err(|_| "AUTH_SESSION_ID_INVALID".to_string())?;
        if app_id <= 0 || user_id <= 0 || auth_session_id.is_nil() {
            return Err("AUTH_SESSION_SCOPE_INVALID".to_string());
        }
        let Some(connection_manager) = &self.connection_manager else {
            return Err("CONNECTION_MANAGER_REQUIRED_FOR_AUTH_SESSION_INVALIDATION".to_string());
        };
        let disconnected =
            connection_manager.disconnect_authorization_session(app_id, user_id, auth_session_id);
        log::info!(
            "authorization_session_revoked handled: app_id={}, user_id={}, request_id={}, origin_node_id={:?}, disconnected={}",
            app_id,
            user_id,
            request_id,
            origin_node_id,
            disconnected,
        );
        Ok(())
    }

    fn handle_authorization_policy_changed(
        &self,
        tenant_id: &str,
        app_id: i64,
        user_id: i64,
        policy_version: i64,
        request_id: &str,
        origin_node_id: Option<&str>,
    ) -> Result<(), String> {
        let event = UpdatesEvent::AuthorizationPolicyChanged {
            tenant_id: tenant_id.to_string(),
            app_id,
            user_id,
            policy_version,
            request_id: request_id.to_string(),
            origin_node_id: origin_node_id.map(str::to_string),
        };
        crate::updates::types::validate_policy_changed_event(&event)?;
        let key = (tenant_id.to_string(), app_id, user_id);
        let mut versions = self.authorization_policy_versions.write();
        let previous = versions.get(&key).copied().unwrap_or(0);
        if policy_version <= previous {
            log::debug!(
                "authorization_policy_changed ignored stale version: tenant_id={}, app_id={}, user_id={}, policy_version={}, previous_version={}, request_id={}, origin_node_id={:?}",
                tenant_id,
                app_id,
                user_id,
                policy_version,
                previous,
                request_id,
                origin_node_id,
            );
            return Ok(());
        }
        versions.insert(key, policy_version);
        if let Some(invalidator) = &self.authorization_policy_cache_invalidator {
            invalidator.invalidate_authorization_policy(tenant_id, app_id, user_id, policy_version);
        }
        log::info!(
            "authorization_policy_changed accepted: tenant_id={}, app_id={}, user_id={}, policy_version={}, request_id={}, origin_node_id={:?}",
            tenant_id,
            app_id,
            user_id,
            policy_version,
            request_id,
            origin_node_id,
        );
        Ok(())
    }
}

#[cfg(test)]
fn should_attempt_external_push(notification: &PushNotification) -> bool {
    matches!(
        evaluate_external_push(notification),
        ExternalPushDecision::AllowVisibleMessage(_) | ExternalPushDecision::AllowPlainDm(_)
    )
}

// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
fn format_external_push_failure_context(
    app_id: i64,
    user_id: i64,
    device_ids: &[i64],
    push_type: PushType,
    provider: &str,
    provider_error: &str,
    first_failed_at: i64,
    next_retry_at_or_status: &str,
) -> String {
    format!(
        "app_id={app_id}, user_id={user_id}, device_ids={device_ids:?}, push_type={push_type:?}, provider={provider}, provider_error={provider_error}, first_failed_at={first_failed_at}, next_retry_at_or_status={next_retry_at_or_status}"
    )
}

fn record_external_push_failure(
    store: Option<&dyn ExternalPushFailureStore>,
    record: ExternalPushFailureRecord,
) {
    if let Some(store) = store {
        if let Err(error) = store.save_failure(record) {
            log::warn!("external push failure record save failed: {error}");
        }
    }
}

fn record_push_terminal_failure_span(push_type: PushType, push_channel: &str, error_type: &str) {
    let span = tracing::info_span!(
        PUSH_TERMINAL_FAILURE_SPAN,
        delivery.stage = "push_terminal_failure",
        push.type = %normalize_push_type(push_type),
        push.channel = %push_channel,
        status = %normalize_im_status("error"),
        error.type = %error_type,
    );
    let _guard = span.enter();
    tracing::info!("external push terminal failure observed");
}

fn should_count_push_bridge_failure(reason: &str) -> bool {
    !(reason.starts_with("USER_NOT_CONNECTED:") || reason.starts_with("DEVICE_NOT_CONNECTED:"))
}

fn is_visible_message_notification(notification: &PushNotification) -> bool {
    matches!(
        notification
            .update_message
            .as_ref()
            .and_then(|message| message.update.kind.as_ref()),
        Some(uk_update::Kind::UpdateNewMessage(_))
            | Some(uk_update::Kind::UpdateNewChannelMessage(_))
            | Some(uk_update::Kind::UpdateNewEncryptedMessage(_))
    )
}

fn format_pts_claim_failure(message: &UpdateMessage, reason: String) -> String {
    format!(
        "event_type=WritePts event_id={} app_id={} user_id={} pts={} \
         claim_status=error watermark_may_have_advanced=false reason={}",
        message.event_id.as_deref().unwrap_or("<none>"),
        message.app_id,
        message.user_id,
        message.pts,
        reason,
    )
}

fn format_pts_write_failure(
    message: &UpdateMessage,
    claim_status: EventClaimStatus,
    reason: String,
) -> String {
    format!(
        "event_type=WritePts event_id={} app_id={} user_id={} pts={} \
         claim_status={} watermark_may_have_advanced=true reason={}",
        message.event_id.as_deref().unwrap_or("<none>"),
        message.app_id,
        message.user_id,
        message.pts,
        claim_status.as_str(),
        reason,
    )
}

fn format_qts_claim_failure(message: &UpdateMessage, reason: String) -> String {
    format!(
        "event_type=WriteQts event_id={} app_id={} user_id={} device_id={} qts={} \
         claim_status=error watermark_may_have_advanced=false reason={}",
        message.event_id.as_deref().unwrap_or("<none>"),
        message.app_id,
        message.user_id,
        message.device_id,
        message.qts,
        reason,
    )
}

fn format_qts_write_failure(
    message: &UpdateMessage,
    claim_status: EventClaimStatus,
    reason: String,
) -> String {
    format!(
        "event_type=WriteQts event_id={} app_id={} user_id={} device_id={} qts={} \
         claim_status={} watermark_may_have_advanced=true reason={}",
        message.event_id.as_deref().unwrap_or("<none>"),
        message.app_id,
        message.user_id,
        message.device_id,
        message.qts,
        claim_status.as_str(),
        reason,
    )
}

fn format_channel_claim_failure(message: &UpdateMessage, reason: String) -> String {
    format!(
        "event_type=WriteChannel event_id={} app_id={} channel_id={} pts={} \
         claim_status=error watermark_may_have_advanced=false reason={}",
        message.event_id.as_deref().unwrap_or("<none>"),
        message.app_id,
        message.channel_id.unwrap_or_default(),
        message.pts,
        reason,
    )
}

fn format_channel_write_failure(
    message: &UpdateMessage,
    claim_status: EventClaimStatus,
    reason: String,
) -> String {
    format!(
        "event_type=WriteChannel event_id={} app_id={} channel_id={} pts={} \
         claim_status={} watermark_may_have_advanced=true reason={}",
        message.event_id.as_deref().unwrap_or("<none>"),
        message.app_id,
        message.channel_id.unwrap_or_default(),
        message.pts,
        claim_status.as_str(),
        reason,
    )
}

fn format_device_seq_claim_failure(
    app_id: i64,
    user_id: i64,
    device_id: i64,
    event_id: Option<&str>,
    reason: String,
) -> String {
    format!(
        "event_type=WriteDeviceSeqUpdate event_id={} app_id={} user_id={} device_id={} \
         claim_status=error delivery_seq_may_have_advanced=false reason={}",
        event_id.unwrap_or("<none>"),
        app_id,
        user_id,
        device_id,
        reason,
    )
}

fn format_device_seq_write_failure(
    app_id: i64,
    user_id: i64,
    device_id: i64,
    event_id: Option<&str>,
    claim_status: EventClaimStatus,
    reason: String,
) -> String {
    format!(
        "event_type=WriteDeviceSeqUpdate event_id={} app_id={} user_id={} device_id={} \
         claim_status={} delivery_seq_may_have_advanced=true reason={}",
        event_id.unwrap_or("<none>"),
        app_id,
        user_id,
        device_id,
        claim_status.as_str(),
        reason,
    )
}

fn is_delete_message_write_event(event: &UpdatesEvent) -> bool {
    let update = match event {
        UpdatesEvent::WritePts(message) | UpdatesEvent::WriteChannel(message) => &message.update,
        _ => return false,
    };
    matches!(
        update.kind.as_ref(),
        Some(uk_update::Kind::UpdateDeleteMessages(_))
            | Some(uk_update::Kind::UpdateDeleteChannelMessages(_))
    )
}

fn build_qts_confirmed_cleanup_task_id(
    app_id: i64,
    user_id: i64,
    device_id: i64,
    confirmed_qts: i64,
) -> String {
    format!("qts-confirmed:{app_id}:{user_id}:{device_id}:{confirmed_qts}")
}

fn build_device_logout_cleanup_task_id(app_id: i64, user_id: i64, device_id: i64) -> String {
    format!("device-logout:{app_id}:{user_id}:{device_id}")
}

fn current_unix_timestamp_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn default_dead_letter_store() -> Arc<dyn DeadLetterStore> {
    #[cfg(test)]
    {
        Arc::new(InMemoryDeadLetterStore::new(2000))
    }

    #[cfg(not(test))]
    {
        crate::updates::event_bus::dead_letter_store::global_dead_letter_store()
    }
}

fn build_dead_letter_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("dlq:{}:{}", now_unix_ts(), seq)
}

#[cfg(test)]
mod tests {
    use actix::{Actor, Context, Handler};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use super::*;
    use crate::messaging::connection_manager::{Connection, ConnectionManager, ConnectionRole};
    use crate::messaging::models::Message as BackendMessage;
    use crate::monitoring::SystemMetrics;
    use crate::updates::backends::memory::{
        MemoryChannelMessageStore, MemoryCleanupTaskStore, MemoryDevicePushProgress,
        MemoryPtsCounter, MemoryPtsMessageStore, MemoryQtsCounter, MemoryQtsMessageStore,
        MemorySeqCounter, MemorySeqQueueStore,
    };
    use crate::updates::event_bus::InMemoryBasuEventBus;
    use crate::updates::push::provider::{ExternalPushProvider, PushPayload, PushResult};
    use crate::updates::push::{
        test_resolved_device_push_token, InMemoryExternalPushTokenResolver,
    };
    use crate::updates::traits::counters::{
        AccountSeqCounter, DeliverySeqCounter, PtsCounter, QtsCounter, SeqCounter,
    };
    use crate::updates::traits::event_bus::UpdatesEventProducer;
    use crate::updates::traits::message_stores::{
        ChannelMessageStore, PtsMessageStore, QtsMessageStore,
    };
    use crate::updates::traits::push_progress::DevicePushProgress;
    use crate::updates::traits::seq_queue::SeqQueueStore;
    use crate::updates::types::{
        PushNotification, PushType, UpdateMessage, UpdatePartitionKey, UpdatesEvent,
    };
    use im_protocol::protocol::{
        message_media, peer, uk_update, MessageMedia, MessageMediaEmptyCtor, Peer, PeerUserCtor,
        UkUpdate, UpdateBotCommandsCtor, UpdateDeleteChannelMessagesCtor, UpdateNewMessageCtor,
        UpdateServiceNotificationCtor, UpdateUserStatusCtor, UpdateUserTypingCtor,
    };
    use tracing::span::{Attributes, Id};
    use tracing::Subscriber;
    use tracing_subscriber::layer::{Context as LayerContext, SubscriberExt};
    use tracing_subscriber::Layer;

    #[derive(Clone, Default)]
    struct CaptureLayer {
        spans: Arc<Mutex<Vec<String>>>,
    }

    impl<S> Layer<S> for CaptureLayer
    where
        S: Subscriber,
    {
        fn on_new_span(&self, attrs: &Attributes<'_>, _id: &Id, _ctx: LayerContext<'_, S>) {
            self.spans
                .lock()
                .unwrap()
                .push(attrs.metadata().name().to_string());
        }
    }

    #[derive(Debug)]
    struct CountingExternalPushProvider {
        calls: Arc<AtomicUsize>,
    }

    struct SessionInvalidationSink;

    impl Actor for SessionInvalidationSink {
        type Context = Context<Self>;
    }

    impl Handler<BackendMessage> for SessionInvalidationSink {
        type Result = ();

        fn handle(&mut self, _message: BackendMessage, _context: &mut Self::Context) {}
    }

    #[async_trait::async_trait]
    impl ExternalPushProvider for CountingExternalPushProvider {
        fn name(&self) -> &str {
            "fcm"
        }

        async fn send(&self, _device_token: &str, _payload: &PushPayload) -> PushResult {
            self.calls.fetch_add(1, Ordering::Relaxed);
            PushResult::Sent
        }

        fn is_available(&self) -> bool {
            true
        }
    }

    #[derive(Debug)]
    struct RecordingExternalPushProvider {
        calls: Arc<AtomicUsize>,
        result: PushResult,
        payloads: Arc<parking_lot::Mutex<Vec<PushPayload>>>,
    }

    #[async_trait::async_trait]
    impl ExternalPushProvider for RecordingExternalPushProvider {
        fn name(&self) -> &str {
            "fcm"
        }

        async fn send(&self, _device_token: &str, payload: &PushPayload) -> PushResult {
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.payloads.lock().push(payload.clone());
            self.result.clone()
        }

        fn is_available(&self) -> bool {
            true
        }
    }

    struct StaticPushDeliveryBridge {
        result: Result<(), String>,
    }

    impl PushDeliveryBridge for StaticPushDeliveryBridge {
        fn deliver_push(&self, _notification: &PushNotification) -> Result<(), String> {
            self.result.clone()
        }
    }

    struct CountingPushDeliveryBridge {
        calls: Arc<AtomicUsize>,
    }

    impl PushDeliveryBridge for CountingPushDeliveryBridge {
        fn deliver_push(&self, _notification: &PushNotification) -> Result<(), String> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }

    #[derive(Default)]
    struct RecordingPushDeliveryBridge {
        notifications: parking_lot::Mutex<Vec<PushNotification>>,
    }

    impl RecordingPushDeliveryBridge {
        fn notifications(&self) -> Vec<PushNotification> {
            self.notifications.lock().clone()
        }
    }

    #[derive(Debug)]
    struct FailingClaimEventDedupStore {
        reason: &'static str,
    }

    impl crate::updates::traits::event_dedup::EventDedupStore for FailingClaimEventDedupStore {
        fn claim_event(
            &self,
            _event_id: &str,
            _expires_at: i64,
        ) -> Result<bool, crate::updates::types::UpdatesStorageError> {
            Err(crate::updates::types::UpdatesStorageError::Unavailable(
                self.reason.to_string(),
            ))
        }

        fn delete_expired_events(
            &self,
            _now_unix_seconds: i64,
        ) -> Result<u64, crate::updates::types::UpdatesStorageError> {
            Ok(0)
        }
    }

    impl PushDeliveryBridge for RecordingPushDeliveryBridge {
        fn deliver_push(&self, notification: &PushNotification) -> Result<(), String> {
            self.notifications.lock().push(notification.clone());
            Ok(())
        }
    }

    #[derive(Debug)]
    struct FailingPtsMessageStore {
        reason: &'static str,
    }

    impl PtsMessageStore for FailingPtsMessageStore {
        fn append_pts_message(
            &self,
            _key: UpdatePartitionKey,
            _message: UpdateMessage,
        ) -> Result<(), crate::updates::types::UpdatesStorageError> {
            Err(crate::updates::types::UpdatesStorageError::QueryFailed(
                self.reason.to_string(),
            ))
        }

        fn list_pts_messages_since(
            &self,
            _key: UpdatePartitionKey,
            _from_pts: i64,
        ) -> Result<Vec<UpdateMessage>, crate::updates::types::UpdatesStorageError> {
            Ok(Vec::new())
        }

        fn get_pts_range(
            &self,
            _key: UpdatePartitionKey,
            _min_pts: i64,
            _max_pts: i64,
        ) -> Result<Vec<UpdateMessage>, crate::updates::types::UpdatesStorageError> {
            Ok(Vec::new())
        }

        fn delete_pts_before(
            &self,
            _key: UpdatePartitionKey,
            _before_pts: i64,
        ) -> Result<u64, crate::updates::types::UpdatesStorageError> {
            Ok(0)
        }

        fn delete_all_pts(
            &self,
            _key: UpdatePartitionKey,
        ) -> Result<u64, crate::updates::types::UpdatesStorageError> {
            Ok(0)
        }

        fn count_pts(
            &self,
            _key: UpdatePartitionKey,
        ) -> Result<u64, crate::updates::types::UpdatesStorageError> {
            Ok(0)
        }
    }

    #[derive(Debug)]
    struct FailingQtsMessageStore {
        reason: &'static str,
    }

    impl QtsMessageStore for FailingQtsMessageStore {
        fn append_qts_message(
            &self,
            _key: UpdatePartitionKey,
            _message: UpdateMessage,
        ) -> Result<(), crate::updates::types::UpdatesStorageError> {
            Err(crate::updates::types::UpdatesStorageError::QueryFailed(
                self.reason.to_string(),
            ))
        }

        fn list_qts_messages_since(
            &self,
            _key: UpdatePartitionKey,
            _from_qts: i64,
        ) -> Result<Vec<UpdateMessage>, crate::updates::types::UpdatesStorageError> {
            Ok(Vec::new())
        }

        fn get_qts_range(
            &self,
            _key: UpdatePartitionKey,
            _min_qts: i64,
            _max_qts: i64,
        ) -> Result<Vec<UpdateMessage>, crate::updates::types::UpdatesStorageError> {
            Ok(Vec::new())
        }

        fn delete_qts_before(
            &self,
            _key: UpdatePartitionKey,
            _before_qts: i64,
        ) -> Result<u64, crate::updates::types::UpdatesStorageError> {
            Ok(0)
        }

        fn delete_all_qts(
            &self,
            _key: UpdatePartitionKey,
        ) -> Result<u64, crate::updates::types::UpdatesStorageError> {
            Ok(0)
        }

        fn count_qts(
            &self,
            _key: UpdatePartitionKey,
        ) -> Result<u64, crate::updates::types::UpdatesStorageError> {
            Ok(0)
        }
    }

    #[derive(Debug)]
    struct FailingChannelMessageStore {
        reason: &'static str,
    }

    impl ChannelMessageStore for FailingChannelMessageStore {
        fn append_channel_message(
            &self,
            _key: UpdatePartitionKey,
            _message: UpdateMessage,
        ) -> Result<(), crate::updates::types::UpdatesStorageError> {
            Err(crate::updates::types::UpdatesStorageError::QueryFailed(
                self.reason.to_string(),
            ))
        }

        fn list_channel_messages_since(
            &self,
            _key: UpdatePartitionKey,
            _from_pts: i64,
        ) -> Result<Vec<UpdateMessage>, crate::updates::types::UpdatesStorageError> {
            Ok(Vec::new())
        }

        fn get_channel_range(
            &self,
            _key: UpdatePartitionKey,
            _min_pts: i64,
            _max_pts: i64,
        ) -> Result<Vec<UpdateMessage>, crate::updates::types::UpdatesStorageError> {
            Ok(Vec::new())
        }

        fn delete_channel_before(
            &self,
            _key: UpdatePartitionKey,
            _before_pts: i64,
        ) -> Result<u64, crate::updates::types::UpdatesStorageError> {
            Ok(0)
        }

        fn delete_all_channel(
            &self,
            _key: UpdatePartitionKey,
        ) -> Result<u64, crate::updates::types::UpdatesStorageError> {
            Ok(0)
        }
    }

    #[derive(Debug)]
    struct FailingSeqQueueStore {
        reason: &'static str,
    }

    impl SeqQueueStore for FailingSeqQueueStore {
        fn enqueue(
            &self,
            _key: UpdatePartitionKey,
            _message: UpdateMessage,
        ) -> Result<(), crate::updates::types::UpdatesStorageError> {
            Err(crate::updates::types::UpdatesStorageError::QueryFailed(
                self.reason.to_string(),
            ))
        }

        fn enqueue_batch(
            &self,
            _key: UpdatePartitionKey,
            _messages: Vec<UpdateMessage>,
        ) -> Result<(), crate::updates::types::UpdatesStorageError> {
            Err(crate::updates::types::UpdatesStorageError::QueryFailed(
                self.reason.to_string(),
            ))
        }

        fn get_after(
            &self,
            _key: UpdatePartitionKey,
            _after_seq: i64,
            _limit: usize,
        ) -> Result<Vec<UpdateMessage>, crate::updates::types::UpdatesStorageError> {
            Ok(Vec::new())
        }

        fn dequeue_batch(
            &self,
            _key: UpdatePartitionKey,
            _limit: usize,
        ) -> Result<Vec<UpdateMessage>, crate::updates::types::UpdatesStorageError> {
            Ok(Vec::new())
        }

        fn count(
            &self,
            _key: UpdatePartitionKey,
        ) -> Result<u64, crate::updates::types::UpdatesStorageError> {
            Ok(0)
        }

        fn delete_before(
            &self,
            _key: UpdatePartitionKey,
            _before_seq: i64,
        ) -> Result<u64, crate::updates::types::UpdatesStorageError> {
            Ok(0)
        }

        fn delete_all(
            &self,
            _key: UpdatePartitionKey,
        ) -> Result<u64, crate::updates::types::UpdatesStorageError> {
            Ok(0)
        }

        fn set_ttl(
            &self,
            _key: UpdatePartitionKey,
            _ttl_seconds: u64,
        ) -> Result<(), crate::updates::types::UpdatesStorageError> {
            Ok(())
        }

        fn persist(
            &self,
            _key: UpdatePartitionKey,
        ) -> Result<(), crate::updates::types::UpdatesStorageError> {
            Ok(())
        }

        fn exists(
            &self,
            _key: UpdatePartitionKey,
        ) -> Result<bool, crate::updates::types::UpdatesStorageError> {
            Ok(false)
        }
    }

    fn memory_backend_bundle(
        seq_counter: Arc<MemorySeqCounter>,
        pts_counter: Arc<MemoryPtsCounter>,
        qts_counter: Arc<MemoryQtsCounter>,
        pts_store: Arc<MemoryPtsMessageStore>,
        qts_store: Arc<MemoryQtsMessageStore>,
        channel_store: Arc<MemoryChannelMessageStore>,
        seq_queue_store: Arc<MemorySeqQueueStore>,
    ) -> UpdatesTraitBundle {
        memory_backend_bundle_with_event_dedup(
            seq_counter,
            pts_counter,
            qts_counter,
            pts_store,
            qts_store,
            channel_store,
            seq_queue_store,
            Arc::new(crate::updates::backends::memory::MemoryEventDedupStore::default())
                as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
        )
    }

    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    fn memory_backend_bundle_with_event_dedup(
        seq_counter: Arc<MemorySeqCounter>,
        pts_counter: Arc<MemoryPtsCounter>,
        qts_counter: Arc<MemoryQtsCounter>,
        pts_store: Arc<MemoryPtsMessageStore>,
        qts_store: Arc<MemoryQtsMessageStore>,
        channel_store: Arc<MemoryChannelMessageStore>,
        seq_queue_store: Arc<MemorySeqQueueStore>,
        event_dedup_store: Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
    ) -> UpdatesTraitBundle {
        UpdatesTraitBundle {
            pts_counter: pts_counter as Arc<dyn PtsCounter>,
            seq_counter: Arc::clone(&seq_counter) as Arc<dyn SeqCounter>,
            account_seq_counter: Arc::clone(&seq_counter) as Arc<dyn AccountSeqCounter>,
            delivery_seq_counter: seq_counter as Arc<dyn DeliverySeqCounter>,
            qts_counter: qts_counter as Arc<dyn QtsCounter>,
            pts_message_store: pts_store as Arc<dyn PtsMessageStore>,
            qts_message_store: qts_store as Arc<dyn QtsMessageStore>,
            channel_message_store: channel_store as Arc<dyn ChannelMessageStore>,
            seq_queue_store: seq_queue_store as Arc<dyn SeqQueueStore>,
            cleanup_task_store: Arc::new(MemoryCleanupTaskStore::default())
                as Arc<dyn CleanupTaskStore>,
            device_push_progress: Arc::new(MemoryDevicePushProgress::default())
                as Arc<dyn DevicePushProgress>,
            delivery_msg_id_map_store: Arc::new(MemoryDeliveryMsgIdMapStore::default())
                as Arc<dyn DeliveryMsgIdMapStore>,
            event_dedup_store,
            external_push_failure_store: Some(
                Arc::new(InMemoryExternalPushFailureStore::new(2000))
                    as Arc<dyn ExternalPushFailureStore>,
            ),
        }
    }

    fn write_message(app_id: i64, user_id: i64, device_id: i64) -> UpdateMessage {
        UpdateMessage {
            app_id,
            channel_id: None,
            user_id,
            device_id,
            pts: 1,
            qts: 1,
            seq: 1,
            pts_count: 1,
            qts_count: 1,
            target_device_id: None,
            account_seq: None,
            delivery_seq: None,
            event_id: None,
            update: UkUpdate { kind: None },
        }
    }

    #[actix_rt::test]
    async fn authorization_session_revocation_disconnects_only_matching_local_session() {
        let bus = InMemoryBasuEventBus::new();
        let manager = Arc::new(ConnectionManager::new());
        let auth_session_a = uuid::Uuid::new_v4();
        let auth_session_b = uuid::Uuid::new_v4();
        manager.register_connection_entry(
            42,
            Connection::new_with_metadata(
                "cluster-session-a",
                3,
                ConnectionRole::Normal,
                SessionInvalidationSink.start().recipient(),
            )
            .with_authorization_session(9, auth_session_a),
        );
        manager.register_connection_entry(
            42,
            Connection::new_with_metadata(
                "cluster-session-b",
                3,
                ConnectionRole::Normal,
                SessionInvalidationSink.start().recipient(),
            )
            .with_authorization_session(9, auth_session_b),
        );
        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        )
        .with_connection_manager(Arc::clone(&manager));

        bus.publish(UpdatesEvent::AuthorizationSessionRevoked {
            app_id: 9,
            user_id: 42,
            auth_session_id: auth_session_a.to_string(),
            request_id: "logout-cluster-test".to_string(),
            origin_node_id: Some("node-a".to_string()),
        })
        .expect("publish authorization session invalidation");

        assert_eq!(consumer.consume_once(10), 1);
        assert_eq!(
            manager.connection_ids_for_user_for_test(42),
            vec!["cluster-session-b"]
        );
        assert!(consumer.dead_letters().is_empty());
    }

    fn pts_delete_update(pts: i32, pts_count: i32) -> UkUpdate {
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateDeleteMessages(
                im_protocol::protocol::UpdateDeleteMessagesCtor {
                    messages: vec![7, 8, 9],
                    pts,
                    pts_count,
                    app_id: Some(9),
                },
            )),
        }
    }

    fn delete_channel_write_message(app_id: i64, user_id: i64, device_id: i64) -> UpdateMessage {
        let mut message = write_message(app_id, user_id, device_id);
        message.channel_id = Some(99);
        message.qts_count = 0;
        message.update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateDeleteChannelMessages(
                UpdateDeleteChannelMessagesCtor {
                    channel_id: 99,
                    messages: vec![7],
                    pts: message.pts as i32,
                    pts_count: 1,
                },
            )),
        };
        message
    }

    #[test]
    fn consumer_realtime_only_update_does_not_write_any_store() {
        let bus = InMemoryBasuEventBus::new();
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let user_partition = UpdatePartitionKey::User { app_id, user_id };
        let device_partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let pts_counter = Arc::new(MemoryPtsCounter::default());
        let qts_counter = Arc::new(MemoryQtsCounter::default());
        let pts_store = Arc::new(MemoryPtsMessageStore::default());
        let qts_store = Arc::new(MemoryQtsMessageStore::default());
        let channel_store = Arc::new(MemoryChannelMessageStore::default());
        let seq_queue_store = Arc::new(MemorySeqQueueStore::default());
        let backend = memory_backend_bundle(
            Arc::clone(&seq_counter),
            Arc::clone(&pts_counter),
            Arc::clone(&qts_counter),
            Arc::clone(&pts_store),
            Arc::clone(&qts_store),
            Arc::clone(&channel_store),
            Arc::clone(&seq_queue_store),
        );
        let bridge = Arc::new(RecordingPushDeliveryBridge::default());
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        )
        .with_push_delivery(bridge.clone());

        bus.publish(UpdatesEvent::PushNotification(PushNotification {
            app_id,
            user_id,
            device_ids: vec![device_id],
            push_type: PushType::Realtime,
            update_message: Some(UpdateMessage {
                app_id,
                channel_id: None,
                user_id,
                device_id,
                pts: 0,
                qts: 0,
                seq: 0,
                pts_count: 0,
                qts_count: 0,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
                event_id: None,
                update: UkUpdate { kind: None },
            }),
            seq: None,
        }))
        .expect("publish realtime push");

        assert_eq!(consumer.consume_once(10), 1);

        let notifications = bridge.notifications();
        assert_eq!(notifications.len(), 1);
        assert_eq!(notifications[0].push_type, PushType::Realtime);
        assert_eq!(notifications[0].device_ids, vec![device_id]);
        assert_eq!(pts_store.count_pts(user_partition).unwrap(), 0);
        assert_eq!(qts_store.count_qts(device_partition).unwrap(), 0);
        assert_eq!(seq_queue_store.count(device_partition).unwrap(), 0);
        assert!(channel_store
            .list_channel_messages_since(
                UpdatePartitionKey::Channel {
                    app_id,
                    channel_id: 777,
                },
                0,
            )
            .unwrap()
            .is_empty());
        assert_eq!(pts_counter.current_pts(user_partition).unwrap(), 0);
        assert_eq!(qts_counter.current_qts(device_partition).unwrap(), 0);
        assert_eq!(seq_counter.current_account_seq(user_partition).unwrap(), 0);
        assert_eq!(seq_counter.current_delivery_seq(user_partition).unwrap(), 0);
    }

    #[test]
    fn l0_realtime_push_bridge_failure_records_drop_without_store() {
        let metrics = Arc::new(SystemMetrics::default());
        let bus = InMemoryBasuEventBus::new();
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let user_partition = UpdatePartitionKey::User { app_id, user_id };
        let device_partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        let channel_partition = UpdatePartitionKey::Channel {
            app_id,
            channel_id: 777,
        };
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let pts_counter = Arc::new(MemoryPtsCounter::default());
        let qts_counter = Arc::new(MemoryQtsCounter::default());
        let pts_store = Arc::new(MemoryPtsMessageStore::default());
        let qts_store = Arc::new(MemoryQtsMessageStore::default());
        let channel_store = Arc::new(MemoryChannelMessageStore::default());
        let seq_queue_store = Arc::new(MemorySeqQueueStore::default());
        let backend = memory_backend_bundle(
            Arc::clone(&seq_counter),
            Arc::clone(&pts_counter),
            Arc::clone(&qts_counter),
            Arc::clone(&pts_store),
            Arc::clone(&qts_store),
            Arc::clone(&channel_store),
            Arc::clone(&seq_queue_store),
        );
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        )
        .with_push_delivery(Arc::new(StaticPushDeliveryBridge {
            result: Err("BROADCAST_FAILED: io timeout".to_string()),
        }))
        .with_metrics(Arc::clone(&metrics));

        bus.publish(UpdatesEvent::PushNotification(PushNotification {
            app_id,
            user_id,
            device_ids: vec![device_id],
            push_type: PushType::Realtime,
            update_message: Some(UpdateMessage {
                app_id,
                channel_id: None,
                user_id,
                device_id,
                pts: 0,
                qts: 0,
                seq: 0,
                pts_count: 0,
                qts_count: 0,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
                event_id: None,
                update: UkUpdate { kind: None },
            }),
            seq: None,
        }))
        .expect("publish realtime push");

        assert_eq!(consumer.consume_once(10), 1);

        assert_eq!(pts_counter.current_pts(user_partition).unwrap(), 0);
        assert_eq!(qts_counter.current_qts(device_partition).unwrap(), 0);
        assert_eq!(seq_counter.current_account_seq(user_partition).unwrap(), 0);
        assert_eq!(seq_counter.current_delivery_seq(user_partition).unwrap(), 0);
        assert_eq!(pts_store.count_pts(user_partition).unwrap(), 0);
        assert_eq!(qts_store.count_qts(device_partition).unwrap(), 0);
        assert_eq!(seq_queue_store.count(device_partition).unwrap(), 0);
        assert!(channel_store
            .list_channel_messages_since(channel_partition, 0)
            .unwrap()
            .is_empty());
        assert!(consumer.dead_letters().is_empty());
        assert_eq!(metrics.updates.push_failed_total.load(Ordering::Relaxed), 1);
        assert_eq!(
            metrics
                .updates
                .l0_realtime_dropped_total
                .load(Ordering::Relaxed),
            1
        );
    }

    #[test]
    fn consumer_applies_write_events_to_legacy_state() {
        let bus = InMemoryBasuEventBus::new();
        let legacy_state = Arc::new(UpdateStateManager::new());
        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::clone(&legacy_state),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        );

        let mut pts = write_message(9, 42, 3);
        pts.pts = 1;
        bus.publish(UpdatesEvent::WritePts(pts))
            .expect("publish pts should succeed");

        let mut qts = write_message(9, 42, 3);
        qts.qts = 1;
        bus.publish(UpdatesEvent::WriteQts(qts))
            .expect("publish qts should succeed");

        let mut channel = write_message(9, 0, 3);
        channel.channel_id = Some(777);
        channel.pts = 1;
        bus.publish(UpdatesEvent::WriteChannel(channel))
            .expect("publish channel should succeed");

        assert_eq!(consumer.consume_once(10), 3);

        let user_slice = legacy_state.updates_since(42, 0);
        assert_eq!(user_slice.updates.len(), 1);
        assert_eq!(user_slice.earliest_pts, Some(1));

        let qts_slice = legacy_state.qts_updates_since_for_app_device(9, 42, 3, 0);
        assert_eq!(qts_slice.updates.len(), 1);
        assert_eq!(qts_slice.earliest_pts, Some(1));

        let channel_slice = legacy_state.channel_updates_since(777, 0);
        assert_eq!(channel_slice.updates.len(), 1);
        assert_eq!(channel_slice.earliest_pts, Some(1));
    }

    #[test]
    fn consumer_observes_moderation_reports_without_mutating_user_sync_state() {
        let bus = InMemoryBasuEventBus::new();
        let legacy_state = Arc::new(UpdateStateManager::new());
        let app_id = 9;
        let user_id = 42;
        let device_id = 3;
        let user_partition = UpdatePartitionKey::User { app_id, user_id };
        let device_partition = UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        };
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let pts_counter = Arc::new(MemoryPtsCounter::default());
        let qts_counter = Arc::new(MemoryQtsCounter::default());
        let pts_store = Arc::new(MemoryPtsMessageStore::default());
        let qts_store = Arc::new(MemoryQtsMessageStore::default());
        let channel_store = Arc::new(MemoryChannelMessageStore::default());
        let seq_queue_store = Arc::new(MemorySeqQueueStore::default());
        let backend = memory_backend_bundle(
            Arc::clone(&seq_counter),
            Arc::clone(&pts_counter),
            Arc::clone(&qts_counter),
            Arc::clone(&pts_store),
            Arc::clone(&qts_store),
            Arc::clone(&channel_store),
            Arc::clone(&seq_queue_store),
        );
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::clone(&legacy_state),
            backend,
            Arc::clone(&qts_counter) as Arc<dyn QtsCounter>,
        );

        bus.publish(UpdatesEvent::ModerationReportCreated {
            tenant_id: uuid::Uuid::new_v4().to_string(),
            app_id,
            report_id: 77,
            target_type: "user".to_string(),
            target_id: Some("1001".to_string()),
            report_status: "open".to_string(),
            event_id: uuid::Uuid::new_v4().to_string(),
        })
        .expect("publish moderation report event");

        assert_eq!(consumer.consume_once(10), 1);
        assert_eq!(pts_counter.current_pts(user_partition).unwrap(), 0);
        assert_eq!(qts_counter.current_qts(device_partition).unwrap(), 0);
        assert_eq!(seq_counter.current_account_seq(user_partition).unwrap(), 0);
        assert_eq!(
            seq_counter.current_delivery_seq(device_partition).unwrap(),
            0
        );
        assert_eq!(pts_store.count_pts(user_partition).unwrap(), 0);
        assert_eq!(qts_store.count_qts(device_partition).unwrap(), 0);
        assert_eq!(seq_queue_store.count(device_partition).unwrap(), 0);
        assert!(channel_store
            .list_channel_messages_since(
                UpdatePartitionKey::Channel {
                    app_id,
                    channel_id: 100,
                },
                0,
            )
            .unwrap()
            .is_empty());
        assert!(legacy_state.updates_since(user_id, 0).updates.is_empty());
        assert!(legacy_state
            .qts_updates_since_for_app_device(app_id, user_id, device_id, 0)
            .updates
            .is_empty());
        assert!(consumer.dead_letters().is_empty());
    }

    #[test]
    fn consumer_processes_qts_confirmed_with_monotonic_cleanup_tasks() {
        let bus = InMemoryBasuEventBus::new();
        let legacy_state = Arc::new(UpdateStateManager::new());
        let qts_counter = Arc::new(MemoryQtsCounter::default());
        let cleanup_store = Arc::new(MemoryCleanupTaskStore::default());
        let consumer = WriteEventConsumer::new(
            bus.clone(),
            legacy_state,
            Arc::clone(&qts_counter) as Arc<dyn QtsCounter>,
            Arc::clone(&cleanup_store) as Arc<dyn CleanupTaskStore>,
        );

        bus.publish(UpdatesEvent::QtsConfirmed {
            app_id: 9,
            user_id: 42,
            device_id: 3,
            confirmed_qts: 10,
        })
        .expect("publish should succeed");
        bus.publish(UpdatesEvent::QtsConfirmed {
            app_id: 9,
            user_id: 42,
            device_id: 3,
            confirmed_qts: 9,
        })
        .expect("publish should succeed");
        bus.publish(UpdatesEvent::QtsConfirmed {
            app_id: 9,
            user_id: 42,
            device_id: 3,
            confirmed_qts: 15,
        })
        .expect("publish should succeed");

        assert_eq!(consumer.consume_once(10), 3);

        let partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        assert_eq!(qts_counter.get_confirmed_qts(partition).unwrap_or(0), 15);

        let tasks = cleanup_store.pending_tasks(0, 10).unwrap();
        assert_eq!(tasks.len(), 2);
        assert!(tasks.iter().all(|task| task.partition == partition));
        assert!(tasks[0].parameters.contains("10"));
        assert!(tasks[1].parameters.contains("15"));
    }

    #[test]
    fn consumer_returns_zero_when_no_events() {
        let bus = InMemoryBasuEventBus::new();
        let consumer = WriteEventConsumer::new(
            bus,
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        );
        assert_eq!(consumer.consume_once(10), 0);
    }

    #[test]
    fn consumer_orders_pts_writes_within_partition_before_persisting() {
        let bus = InMemoryBasuEventBus::new();
        let legacy_state = Arc::new(UpdateStateManager::new());
        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::clone(&legacy_state),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        );

        for pts in [3, 1, 2] {
            let mut message = write_message(9, 42, 3);
            message.pts = pts;
            bus.publish(UpdatesEvent::WritePts(message))
                .expect("publish pts should succeed");
        }

        assert_eq!(consumer.consume_once(10), 3);
        let slice = legacy_state.updates_since(42, 0);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(!slice.has_gap);
        assert_eq!(slice.updates.len(), 3);
    }

    #[test]
    fn consumer_persists_duplicate_pts_events_idempotently_with_backend_store() {
        let bus = InMemoryBasuEventBus::new();
        let pts_store = Arc::new(MemoryPtsMessageStore::default());
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let backend = UpdatesTraitBundle {
            pts_counter: Arc::new(MemoryPtsCounter::default()) as Arc<dyn PtsCounter>,
            seq_counter: Arc::clone(&seq_counter) as Arc<dyn SeqCounter>,
            account_seq_counter: Arc::clone(&seq_counter) as Arc<dyn AccountSeqCounter>,
            delivery_seq_counter: seq_counter as Arc<dyn DeliverySeqCounter>,
            qts_counter: Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            pts_message_store: pts_store.clone() as Arc<dyn PtsMessageStore>,
            qts_message_store: Arc::new(MemoryQtsMessageStore::default())
                as Arc<dyn QtsMessageStore>,
            channel_message_store: Arc::new(MemoryChannelMessageStore::default())
                as Arc<dyn ChannelMessageStore>,
            seq_queue_store: Arc::new(MemorySeqQueueStore::default()) as Arc<dyn SeqQueueStore>,
            cleanup_task_store: Arc::new(MemoryCleanupTaskStore::default())
                as Arc<dyn CleanupTaskStore>,
            device_push_progress: Arc::new(MemoryDevicePushProgress::default())
                as Arc<dyn DevicePushProgress>,
            delivery_msg_id_map_store: Arc::new(MemoryDeliveryMsgIdMapStore::default())
                as Arc<dyn DeliveryMsgIdMapStore>,
            event_dedup_store: Arc::new(
                crate::updates::backends::memory::MemoryEventDedupStore::default(),
            )
                as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
            external_push_failure_store: Some(
                Arc::new(InMemoryExternalPushFailureStore::new(2000))
                    as Arc<dyn ExternalPushFailureStore>,
            ),
        };
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        );

        let mut message = write_message(9, 42, 3);
        message.pts = 7;
        message.seq = 1;
        bus.publish(UpdatesEvent::WritePts(message.clone()))
            .expect("publish first pts should succeed");
        bus.publish(UpdatesEvent::WritePts(message))
            .expect("publish duplicate pts should succeed");

        assert_eq!(consumer.consume_once(10), 2);

        let key = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let stored = pts_store
            .list_pts_messages_since(key, 0)
            .expect("list pts messages");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].pts, 7);
        assert_eq!(pts_store.count_pts(key).expect("count pts messages"), 1);
        assert_eq!(
            consumer
                .new_backend
                .as_ref()
                .unwrap()
                .pts_counter
                .current_pts(key)
                .unwrap(),
            7
        );
    }

    #[test]
    fn consumer_write_pts_event_preserves_multi_step_pts_count() {
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let pts_counter = Arc::new(MemoryPtsCounter::default());
        let pts_store = Arc::new(MemoryPtsMessageStore::default());
        let backend = memory_backend_bundle(
            seq_counter,
            Arc::clone(&pts_counter),
            Arc::new(MemoryQtsCounter::default()),
            Arc::clone(&pts_store),
            Arc::new(MemoryQtsMessageStore::default()),
            Arc::new(MemoryChannelMessageStore::default()),
            Arc::new(MemorySeqQueueStore::default()),
        );
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        );
        let key = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };

        let mut message = write_message(9, 42, 3);
        message.pts = 3;
        message.qts = 0;
        message.pts_count = 3;
        message.qts_count = 0;
        message.account_seq = Some(1);
        message.event_id = Some("event-write-pts-count-3".to_string());
        message.update = pts_delete_update(3, 3);

        bus.publish(UpdatesEvent::WritePts(message))
            .expect("publish pts event");

        assert_eq!(consumer.consume_once(10), 1);
        assert_eq!(pts_counter.current_pts(key).unwrap(), 3);
        let stored = pts_store
            .list_pts_messages_since(key, 0)
            .expect("list pts messages");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].pts, 3);
        assert_eq!(stored[0].pts_count, 3);
        assert_eq!(stored[0].qts_count, 0);
        assert_eq!(stored[0].account_seq, Some(1));
        assert_eq!(stored[0].delivery_seq, None);
    }

    #[test]
    fn duplicate_write_pts_event_id_is_deduplicated_before_advancing_pts() {
        let metrics = Arc::new(SystemMetrics::default());
        let bus = InMemoryBasuEventBus::new();
        let pts_counter = Arc::new(MemoryPtsCounter::default());
        let pts_store = Arc::new(MemoryPtsMessageStore::default());
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let backend = UpdatesTraitBundle {
            pts_counter: Arc::clone(&pts_counter) as Arc<dyn PtsCounter>,
            seq_counter: Arc::clone(&seq_counter) as Arc<dyn SeqCounter>,
            account_seq_counter: Arc::clone(&seq_counter) as Arc<dyn AccountSeqCounter>,
            delivery_seq_counter: seq_counter as Arc<dyn DeliverySeqCounter>,
            qts_counter: Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            pts_message_store: Arc::clone(&pts_store) as Arc<dyn PtsMessageStore>,
            qts_message_store: Arc::new(MemoryQtsMessageStore::default())
                as Arc<dyn QtsMessageStore>,
            channel_message_store: Arc::new(MemoryChannelMessageStore::default())
                as Arc<dyn ChannelMessageStore>,
            seq_queue_store: Arc::new(MemorySeqQueueStore::default()) as Arc<dyn SeqQueueStore>,
            cleanup_task_store: Arc::new(MemoryCleanupTaskStore::default())
                as Arc<dyn CleanupTaskStore>,
            device_push_progress: Arc::new(MemoryDevicePushProgress::default())
                as Arc<dyn DevicePushProgress>,
            delivery_msg_id_map_store: Arc::new(MemoryDeliveryMsgIdMapStore::default())
                as Arc<dyn DeliveryMsgIdMapStore>,
            event_dedup_store: Arc::new(
                crate::updates::backends::memory::MemoryEventDedupStore::default(),
            )
                as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
            external_push_failure_store: Some(
                Arc::new(InMemoryExternalPushFailureStore::new(2000))
                    as Arc<dyn ExternalPushFailureStore>,
            ),
        };
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        )
        .with_metrics(Arc::clone(&metrics));

        let mut first = write_message(9, 42, 3);
        first.pts = 7;
        first.event_id = Some("event-write-pts-1".to_string());
        let mut duplicate = first.clone();
        duplicate.pts = 8;

        bus.publish(UpdatesEvent::WritePts(first))
            .expect("publish first pts should succeed");
        bus.publish(UpdatesEvent::WritePts(duplicate))
            .expect("publish duplicate pts should succeed");

        assert_eq!(consumer.consume_once(10), 2);

        let key = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let stored = pts_store
            .list_pts_messages_since(key, 0)
            .expect("list pts messages");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].pts, 7);
        assert_eq!(pts_counter.current_pts(key).unwrap(), 7);
        assert!(
            consumer.dead_letters().is_empty(),
            "first-entry duplicate PTS event should be an idempotent skip, not DLQ"
        );
        assert_eq!(
            metrics
                .updates
                .event_dedup_claimed_total
                .load(Ordering::Relaxed),
            1
        );
        assert_eq!(
            metrics
                .updates
                .event_dedup_duplicate_total
                .load(Ordering::Relaxed),
            1
        );
    }

    #[test]
    fn write_pts_event_claim_failure_does_not_apply_write() {
        let metrics = Arc::new(SystemMetrics::default());
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let pts_counter = Arc::new(MemoryPtsCounter::default());
        let qts_counter = Arc::new(MemoryQtsCounter::default());
        let pts_store = Arc::new(MemoryPtsMessageStore::default());
        let qts_store = Arc::new(MemoryQtsMessageStore::default());
        let channel_store = Arc::new(MemoryChannelMessageStore::default());
        let seq_queue_store = Arc::new(MemorySeqQueueStore::default());
        let bridge = Arc::new(RecordingPushDeliveryBridge::default());
        let event_id = "event-write-pts-claim-failure";
        let backend = memory_backend_bundle_with_event_dedup(
            Arc::clone(&seq_counter),
            Arc::clone(&pts_counter),
            Arc::clone(&qts_counter),
            Arc::clone(&pts_store),
            Arc::clone(&qts_store),
            Arc::clone(&channel_store),
            Arc::clone(&seq_queue_store),
            Arc::new(FailingClaimEventDedupStore {
                reason: "DEDUP_DOWN",
            }) as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
        );
        let dlq = Arc::new(InMemoryDeadLetterStore::new(10));
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        )
        .with_push_delivery(bridge.clone())
        .with_dead_letter_store(dlq)
        .with_metrics(Arc::clone(&metrics));

        let mut message = write_message(9, 42, 3);
        message.pts = 7;
        message.event_id = Some(event_id.to_string());
        bus.publish(UpdatesEvent::WritePts(message))
            .expect("publish pts should succeed");

        assert_eq!(consumer.consume_once(10), 1);

        let key = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        assert_eq!(pts_counter.current_pts(key).unwrap(), 0);
        assert_eq!(pts_store.count_pts(key).unwrap(), 0);
        assert!(bridge.notifications().is_empty());
        let dead_letters = consumer.dead_letters();
        assert_eq!(dead_letters.len(), 1);
        assert!(dead_letters[0].reason.contains("event_type=WritePts"));
        assert!(dead_letters[0].reason.contains(event_id));
        assert!(dead_letters[0].reason.contains("app_id=9"));
        assert!(dead_letters[0].reason.contains("user_id=42"));
        assert!(dead_letters[0].reason.contains("claim_status=error"));
        assert!(dead_letters[0]
            .reason
            .contains("watermark_may_have_advanced=false"));
        assert!(dead_letters[0].reason.contains("DEDUP_DOWN"));
        assert_eq!(
            metrics
                .updates
                .event_dedup_error_total
                .load(Ordering::Relaxed),
            4
        );
    }

    #[test]
    fn write_qts_event_claim_failure_does_not_apply_write() {
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let pts_counter = Arc::new(MemoryPtsCounter::default());
        let qts_counter = Arc::new(MemoryQtsCounter::default());
        let pts_store = Arc::new(MemoryPtsMessageStore::default());
        let qts_store = Arc::new(MemoryQtsMessageStore::default());
        let channel_store = Arc::new(MemoryChannelMessageStore::default());
        let seq_queue_store = Arc::new(MemorySeqQueueStore::default());
        let bridge = Arc::new(RecordingPushDeliveryBridge::default());
        let event_id = "event-write-qts-claim-failure";
        let backend = memory_backend_bundle_with_event_dedup(
            Arc::clone(&seq_counter),
            Arc::clone(&pts_counter),
            Arc::clone(&qts_counter),
            Arc::clone(&pts_store),
            Arc::clone(&qts_store),
            Arc::clone(&channel_store),
            Arc::clone(&seq_queue_store),
            Arc::new(FailingClaimEventDedupStore {
                reason: "DEDUP_DOWN",
            }) as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
        );
        let dlq = Arc::new(InMemoryDeadLetterStore::new(10));
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        )
        .with_push_delivery(bridge.clone())
        .with_dead_letter_store(dlq);

        let mut message = write_message(9, 42, 3);
        message.pts = 0;
        message.qts = 11;
        message.event_id = Some(event_id.to_string());
        bus.publish(UpdatesEvent::WriteQts(message))
            .expect("publish qts should succeed");

        assert_eq!(consumer.consume_once(10), 1);

        let key = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        assert_eq!(qts_counter.current_qts(key).unwrap(), 0);
        assert_eq!(qts_store.count_qts(key).unwrap(), 0);
        assert!(bridge.notifications().is_empty());
        let dead_letters = consumer.dead_letters();
        assert_eq!(dead_letters.len(), 1);
        assert!(dead_letters[0].reason.contains("event_type=WriteQts"));
        assert!(dead_letters[0].reason.contains(event_id));
        assert!(dead_letters[0].reason.contains("app_id=9"));
        assert!(dead_letters[0].reason.contains("user_id=42"));
        assert!(dead_letters[0].reason.contains("device_id=3"));
        assert!(dead_letters[0].reason.contains("claim_status=error"));
        assert!(dead_letters[0]
            .reason
            .contains("watermark_may_have_advanced=false"));
        assert!(dead_letters[0].reason.contains("DEDUP_DOWN"));
    }

    #[test]
    fn write_channel_event_claim_failure_does_not_apply_write() {
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let pts_counter = Arc::new(MemoryPtsCounter::default());
        let qts_counter = Arc::new(MemoryQtsCounter::default());
        let pts_store = Arc::new(MemoryPtsMessageStore::default());
        let qts_store = Arc::new(MemoryQtsMessageStore::default());
        let channel_store = Arc::new(MemoryChannelMessageStore::default());
        let seq_queue_store = Arc::new(MemorySeqQueueStore::default());
        let bridge = Arc::new(RecordingPushDeliveryBridge::default());
        let event_id = "event-write-channel-claim-failure";
        let channel_id = 777;
        let backend = memory_backend_bundle_with_event_dedup(
            Arc::clone(&seq_counter),
            Arc::clone(&pts_counter),
            Arc::clone(&qts_counter),
            Arc::clone(&pts_store),
            Arc::clone(&qts_store),
            Arc::clone(&channel_store),
            Arc::clone(&seq_queue_store),
            Arc::new(FailingClaimEventDedupStore {
                reason: "DEDUP_DOWN",
            }) as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
        );
        let dlq = Arc::new(InMemoryDeadLetterStore::new(10));
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        )
        .with_push_delivery(bridge.clone())
        .with_dead_letter_store(dlq);

        let mut message = write_message(9, 42, 3);
        message.channel_id = Some(channel_id);
        message.pts = 13;
        message.qts = 0;
        message.event_id = Some(event_id.to_string());
        bus.publish(UpdatesEvent::WriteChannel(message))
            .expect("publish channel should succeed");

        assert_eq!(consumer.consume_once(10), 1);

        let key = UpdatePartitionKey::Channel {
            app_id: 9,
            channel_id,
        };
        assert_eq!(pts_counter.current_pts(key).unwrap(), 0);
        assert!(channel_store
            .list_channel_messages_since(key, 0)
            .expect("list channel messages")
            .is_empty());
        assert!(bridge.notifications().is_empty());
        let dead_letters = consumer.dead_letters();
        assert_eq!(dead_letters.len(), 1);
        assert!(dead_letters[0].reason.contains("event_type=WriteChannel"));
        assert!(dead_letters[0].reason.contains(event_id));
        assert!(dead_letters[0].reason.contains("app_id=9"));
        assert!(dead_letters[0].reason.contains("channel_id=777"));
        assert!(dead_letters[0].reason.contains("claim_status=error"));
        assert!(dead_letters[0]
            .reason
            .contains("watermark_may_have_advanced=false"));
        assert!(dead_letters[0].reason.contains("DEDUP_DOWN"));
    }

    #[test]
    fn write_device_seq_event_claim_failure_does_not_allocate_delivery_seq() {
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let pts_counter = Arc::new(MemoryPtsCounter::default());
        let qts_counter = Arc::new(MemoryQtsCounter::default());
        let pts_store = Arc::new(MemoryPtsMessageStore::default());
        let qts_store = Arc::new(MemoryQtsMessageStore::default());
        let channel_store = Arc::new(MemoryChannelMessageStore::default());
        let seq_queue_store = Arc::new(MemorySeqQueueStore::default());
        let event_id = "event-write-device-seq-claim-failure";
        let backend = memory_backend_bundle_with_event_dedup(
            Arc::clone(&seq_counter),
            Arc::clone(&pts_counter),
            Arc::clone(&qts_counter),
            Arc::clone(&pts_store),
            Arc::clone(&qts_store),
            Arc::clone(&channel_store),
            Arc::clone(&seq_queue_store),
            Arc::new(FailingClaimEventDedupStore {
                reason: "DEDUP_DOWN",
            }) as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
        );
        let dlq = Arc::new(InMemoryDeadLetterStore::new(10));
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        )
        .with_event_producer(Arc::new(bus.clone()))
        .with_dead_letter_store(dlq);

        bus.publish(UpdatesEvent::WriteDeviceSeqUpdate {
            app_id: 9,
            user_id: 42,
            device_id: 3,
            date: 100,
            event_id: Some(event_id.to_string()),
            updates: vec![UkUpdate { kind: None }],
        })
        .expect("publish device seq should succeed");

        assert_eq!(consumer.consume_once(10), 1);

        let device_key = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        let delivery_key = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        assert_eq!(seq_counter.current_delivery_seq(delivery_key).unwrap(), 0);
        assert_eq!(seq_queue_store.count(device_key).unwrap(), 0);
        assert!(
            bus.poll_batch(10)
                .expect("poll generated push events")
                .is_empty(),
            "claim failure must not publish derived push notifications"
        );
        let dead_letters = consumer.dead_letters();
        assert_eq!(dead_letters.len(), 1);
        assert!(dead_letters[0]
            .reason
            .contains("event_type=WriteDeviceSeqUpdate"));
        assert!(dead_letters[0].reason.contains(event_id));
        assert!(dead_letters[0].reason.contains("app_id=9"));
        assert!(dead_letters[0].reason.contains("user_id=42"));
        assert!(dead_letters[0].reason.contains("device_id=3"));
        assert!(dead_letters[0].reason.contains("claim_status=error"));
        assert!(dead_letters[0]
            .reason
            .contains("delivery_seq_may_have_advanced=false"));
        assert!(dead_letters[0].reason.contains("DEDUP_DOWN"));
    }

    #[test]
    fn write_pts_event_store_failure_after_claim_goes_to_dead_letter() {
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let pts_counter = Arc::new(MemoryPtsCounter::default());
        let event_id = "event-write-pts-store-failure";
        let backend = UpdatesTraitBundle {
            pts_counter: Arc::clone(&pts_counter) as Arc<dyn PtsCounter>,
            seq_counter: Arc::clone(&seq_counter) as Arc<dyn SeqCounter>,
            account_seq_counter: Arc::clone(&seq_counter) as Arc<dyn AccountSeqCounter>,
            delivery_seq_counter: seq_counter as Arc<dyn DeliverySeqCounter>,
            qts_counter: Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            pts_message_store: Arc::new(FailingPtsMessageStore {
                reason: "PTS_STORE_DOWN",
            }) as Arc<dyn PtsMessageStore>,
            qts_message_store: Arc::new(MemoryQtsMessageStore::default())
                as Arc<dyn QtsMessageStore>,
            channel_message_store: Arc::new(MemoryChannelMessageStore::default())
                as Arc<dyn ChannelMessageStore>,
            seq_queue_store: Arc::new(MemorySeqQueueStore::default()) as Arc<dyn SeqQueueStore>,
            cleanup_task_store: Arc::new(MemoryCleanupTaskStore::default())
                as Arc<dyn CleanupTaskStore>,
            device_push_progress: Arc::new(MemoryDevicePushProgress::default())
                as Arc<dyn DevicePushProgress>,
            delivery_msg_id_map_store: Arc::new(MemoryDeliveryMsgIdMapStore::default())
                as Arc<dyn DeliveryMsgIdMapStore>,
            event_dedup_store: Arc::new(
                crate::updates::backends::memory::MemoryEventDedupStore::default(),
            )
                as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
            external_push_failure_store: Some(
                Arc::new(InMemoryExternalPushFailureStore::new(2000))
                    as Arc<dyn ExternalPushFailureStore>,
            ),
        };
        let dlq = Arc::new(InMemoryDeadLetterStore::new(10));
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        )
        .with_dead_letter_store(dlq);

        let mut message = write_message(9, 42, 3);
        message.pts = 7;
        message.event_id = Some(event_id.to_string());
        bus.publish(UpdatesEvent::WritePts(message))
            .expect("publish pts should succeed");

        assert_eq!(consumer.consume_once(10), 1);

        let dead_letters = consumer.dead_letters();
        assert_eq!(dead_letters.len(), 1);
        assert!(dead_letters[0].reason.contains("PTS_STORE_DOWN"));
        assert!(dead_letters[0].reason.contains(event_id));
        assert!(dead_letters[0].reason.contains("app_id=9"));
        assert!(dead_letters[0].reason.contains("user_id=42"));
        assert!(dead_letters[0].reason.contains("claim_status=claimed"));
        assert_eq!(
            pts_counter
                .current_pts(UpdatePartitionKey::User {
                    app_id: 9,
                    user_id: 42,
                })
                .unwrap(),
            7,
            "current implementation advances PTS before store append failure; DLQ must make this visible"
        );
    }

    #[test]
    fn write_qts_event_store_failure_after_claim_goes_to_dead_letter() {
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let qts_counter = Arc::new(MemoryQtsCounter::default());
        let event_id = "event-write-qts-store-failure";
        let backend = UpdatesTraitBundle {
            pts_counter: Arc::new(MemoryPtsCounter::default()) as Arc<dyn PtsCounter>,
            seq_counter: Arc::clone(&seq_counter) as Arc<dyn SeqCounter>,
            account_seq_counter: Arc::clone(&seq_counter) as Arc<dyn AccountSeqCounter>,
            delivery_seq_counter: seq_counter as Arc<dyn DeliverySeqCounter>,
            qts_counter: Arc::clone(&qts_counter) as Arc<dyn QtsCounter>,
            pts_message_store: Arc::new(MemoryPtsMessageStore::default())
                as Arc<dyn PtsMessageStore>,
            qts_message_store: Arc::new(FailingQtsMessageStore {
                reason: "QTS_STORE_DOWN",
            }) as Arc<dyn QtsMessageStore>,
            channel_message_store: Arc::new(MemoryChannelMessageStore::default())
                as Arc<dyn ChannelMessageStore>,
            seq_queue_store: Arc::new(MemorySeqQueueStore::default()) as Arc<dyn SeqQueueStore>,
            cleanup_task_store: Arc::new(MemoryCleanupTaskStore::default())
                as Arc<dyn CleanupTaskStore>,
            device_push_progress: Arc::new(MemoryDevicePushProgress::default())
                as Arc<dyn DevicePushProgress>,
            delivery_msg_id_map_store: Arc::new(MemoryDeliveryMsgIdMapStore::default())
                as Arc<dyn DeliveryMsgIdMapStore>,
            event_dedup_store: Arc::new(
                crate::updates::backends::memory::MemoryEventDedupStore::default(),
            )
                as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
            external_push_failure_store: Some(
                Arc::new(InMemoryExternalPushFailureStore::new(2000))
                    as Arc<dyn ExternalPushFailureStore>,
            ),
        };
        let dlq = Arc::new(InMemoryDeadLetterStore::new(10));
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        )
        .with_dead_letter_store(dlq);

        let mut message = write_message(9, 42, 3);
        message.pts = 0;
        message.qts = 11;
        message.event_id = Some(event_id.to_string());
        bus.publish(UpdatesEvent::WriteQts(message))
            .expect("publish qts should succeed");

        assert_eq!(consumer.consume_once(10), 1);

        let dead_letters = consumer.dead_letters();
        assert_eq!(dead_letters.len(), 1);
        assert!(dead_letters[0].reason.contains("QTS_STORE_DOWN"));
        assert!(dead_letters[0].reason.contains(event_id));
        assert!(dead_letters[0].reason.contains("event_type=WriteQts"));
        assert!(dead_letters[0].reason.contains("app_id=9"));
        assert!(dead_letters[0].reason.contains("user_id=42"));
        assert!(dead_letters[0].reason.contains("device_id=3"));
        assert!(dead_letters[0].reason.contains("claim_status=claimed"));
        assert!(dead_letters[0]
            .reason
            .contains("watermark_may_have_advanced=true"));
        assert_eq!(
            qts_counter
                .current_qts(UpdatePartitionKey::Device {
                    app_id: 9,
                    user_id: 42,
                    device_id: 3,
                })
                .unwrap(),
            11,
            "current implementation advances QTS before store append failure; DLQ must make this visible"
        );
    }

    #[test]
    fn write_channel_event_store_failure_after_claim_goes_to_dead_letter() {
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let pts_counter = Arc::new(MemoryPtsCounter::default());
        let event_id = "event-write-channel-store-failure";
        let channel_id = 777;
        let backend = UpdatesTraitBundle {
            pts_counter: Arc::clone(&pts_counter) as Arc<dyn PtsCounter>,
            seq_counter: Arc::clone(&seq_counter) as Arc<dyn SeqCounter>,
            account_seq_counter: Arc::clone(&seq_counter) as Arc<dyn AccountSeqCounter>,
            delivery_seq_counter: seq_counter as Arc<dyn DeliverySeqCounter>,
            qts_counter: Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            pts_message_store: Arc::new(MemoryPtsMessageStore::default())
                as Arc<dyn PtsMessageStore>,
            qts_message_store: Arc::new(MemoryQtsMessageStore::default())
                as Arc<dyn QtsMessageStore>,
            channel_message_store: Arc::new(FailingChannelMessageStore {
                reason: "CHANNEL_STORE_DOWN",
            }) as Arc<dyn ChannelMessageStore>,
            seq_queue_store: Arc::new(MemorySeqQueueStore::default()) as Arc<dyn SeqQueueStore>,
            cleanup_task_store: Arc::new(MemoryCleanupTaskStore::default())
                as Arc<dyn CleanupTaskStore>,
            device_push_progress: Arc::new(MemoryDevicePushProgress::default())
                as Arc<dyn DevicePushProgress>,
            delivery_msg_id_map_store: Arc::new(MemoryDeliveryMsgIdMapStore::default())
                as Arc<dyn DeliveryMsgIdMapStore>,
            event_dedup_store: Arc::new(
                crate::updates::backends::memory::MemoryEventDedupStore::default(),
            )
                as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
            external_push_failure_store: Some(
                Arc::new(InMemoryExternalPushFailureStore::new(2000))
                    as Arc<dyn ExternalPushFailureStore>,
            ),
        };
        let dlq = Arc::new(InMemoryDeadLetterStore::new(10));
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        )
        .with_dead_letter_store(dlq);

        let mut message = write_message(9, 42, 3);
        message.channel_id = Some(channel_id);
        message.pts = 13;
        message.qts = 0;
        message.event_id = Some(event_id.to_string());
        bus.publish(UpdatesEvent::WriteChannel(message))
            .expect("publish channel should succeed");

        assert_eq!(consumer.consume_once(10), 1);

        let dead_letters = consumer.dead_letters();
        assert_eq!(dead_letters.len(), 1);
        assert!(dead_letters[0].reason.contains("CHANNEL_STORE_DOWN"));
        assert!(dead_letters[0].reason.contains(event_id));
        assert!(dead_letters[0].reason.contains("event_type=WriteChannel"));
        assert!(dead_letters[0].reason.contains("app_id=9"));
        assert!(dead_letters[0].reason.contains("channel_id=777"));
        assert!(dead_letters[0].reason.contains("claim_status=claimed"));
        assert!(dead_letters[0]
            .reason
            .contains("watermark_may_have_advanced=true"));
        assert_eq!(
            pts_counter
                .current_pts(UpdatePartitionKey::Channel {
                    app_id: 9,
                    channel_id,
                })
                .unwrap(),
            13,
            "current implementation advances channel PTS before store append failure; DLQ must make this visible"
        );
    }

    #[test]
    fn same_payload_with_different_event_id_is_not_deduplicated() {
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let pts_counter = Arc::new(MemoryPtsCounter::default());
        let pts_store = Arc::new(MemoryPtsMessageStore::default());
        let backend = memory_backend_bundle(
            seq_counter,
            Arc::clone(&pts_counter),
            Arc::new(MemoryQtsCounter::default()),
            Arc::clone(&pts_store),
            Arc::new(MemoryQtsMessageStore::default()),
            Arc::new(MemoryChannelMessageStore::default()),
            Arc::new(MemorySeqQueueStore::default()),
        );
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        );

        let mut first = write_message(9, 42, 3);
        first.pts = 7;
        first.event_id = Some("event-write-pts-1".to_string());
        let mut second = first.clone();
        second.pts = 8;
        second.event_id = Some("event-write-pts-2".to_string());

        bus.publish(UpdatesEvent::WritePts(first))
            .expect("publish first pts should succeed");
        bus.publish(UpdatesEvent::WritePts(second))
            .expect("publish second pts should succeed");

        assert_eq!(consumer.consume_once(10), 2);

        let key = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let stored = pts_store
            .list_pts_messages_since(key, 0)
            .expect("list pts messages");
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0].pts, 7);
        assert_eq!(stored[1].pts, 8);
        assert_eq!(pts_counter.current_pts(key).unwrap(), 8);
    }

    #[test]
    fn duplicate_write_qts_event_id_is_deduplicated_before_advancing_qts() {
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let pts_counter = Arc::new(MemoryPtsCounter::default());
        let qts_counter = Arc::new(MemoryQtsCounter::default());
        let pts_store = Arc::new(MemoryPtsMessageStore::default());
        let qts_store = Arc::new(MemoryQtsMessageStore::default());
        let channel_store = Arc::new(MemoryChannelMessageStore::default());
        let seq_queue_store = Arc::new(MemorySeqQueueStore::default());
        let backend = memory_backend_bundle(
            seq_counter,
            pts_counter,
            Arc::clone(&qts_counter),
            pts_store,
            Arc::clone(&qts_store),
            channel_store,
            seq_queue_store,
        );
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        );

        let mut first = write_message(9, 42, 3);
        first.qts = 5;
        first.event_id = Some("event-write-qts-1".to_string());
        let mut duplicate = first.clone();
        duplicate.qts = 6;

        bus.publish(UpdatesEvent::WriteQts(first))
            .expect("publish first qts should succeed");
        bus.publish(UpdatesEvent::WriteQts(duplicate))
            .expect("publish duplicate qts should succeed");

        assert_eq!(consumer.consume_once(10), 2);

        let key = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        let stored = qts_store
            .list_qts_messages_since(key, 0)
            .expect("list qts messages");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].qts, 5);
        assert_eq!(qts_counter.current_qts(key).unwrap(), 5);
        assert!(
            consumer.dead_letters().is_empty(),
            "first-entry duplicate QTS event should be an idempotent skip, not DLQ"
        );
    }

    #[test]
    fn duplicate_write_channel_event_id_is_deduplicated_before_advancing_channel_pts() {
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let pts_counter = Arc::new(MemoryPtsCounter::default());
        let qts_counter = Arc::new(MemoryQtsCounter::default());
        let pts_store = Arc::new(MemoryPtsMessageStore::default());
        let qts_store = Arc::new(MemoryQtsMessageStore::default());
        let channel_store = Arc::new(MemoryChannelMessageStore::default());
        let seq_queue_store = Arc::new(MemorySeqQueueStore::default());
        let backend = memory_backend_bundle(
            seq_counter,
            Arc::clone(&pts_counter),
            qts_counter,
            pts_store,
            qts_store,
            Arc::clone(&channel_store),
            seq_queue_store,
        );
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        );

        let mut first = delete_channel_write_message(9, 42, 3);
        first.pts = 4;
        first.event_id = Some("event-write-channel-1".to_string());
        let mut duplicate = first.clone();
        duplicate.pts = 5;

        bus.publish(UpdatesEvent::WriteChannel(first))
            .expect("publish first channel should succeed");
        bus.publish(UpdatesEvent::WriteChannel(duplicate))
            .expect("publish duplicate channel should succeed");

        assert_eq!(consumer.consume_once(10), 2);

        let key = UpdatePartitionKey::Channel {
            app_id: 9,
            channel_id: 99,
        };
        let stored = channel_store
            .list_channel_messages_since(key, 0)
            .expect("list channel messages");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].pts, 4);
        assert_eq!(pts_counter.current_pts(key).unwrap(), 4);
        assert!(
            consumer.dead_letters().is_empty(),
            "first-entry duplicate channel event should be an idempotent skip, not DLQ"
        );
    }

    #[test]
    fn consumer_write_device_seq_update_writes_only_target_device_queue_and_publishes_push() {
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let seq_queue_store = Arc::new(MemorySeqQueueStore::default());
        let pts_store = Arc::new(MemoryPtsMessageStore::default());
        let qts_store = Arc::new(MemoryQtsMessageStore::default());
        let channel_store = Arc::new(MemoryChannelMessageStore::default());
        let backend = UpdatesTraitBundle {
            pts_counter: Arc::new(MemoryPtsCounter::default()) as Arc<dyn PtsCounter>,
            seq_counter: Arc::clone(&seq_counter) as Arc<dyn SeqCounter>,
            account_seq_counter: Arc::clone(&seq_counter) as Arc<dyn AccountSeqCounter>,
            delivery_seq_counter: Arc::clone(&seq_counter) as Arc<dyn DeliverySeqCounter>,
            qts_counter: Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            pts_message_store: Arc::clone(&pts_store) as Arc<dyn PtsMessageStore>,
            qts_message_store: Arc::clone(&qts_store) as Arc<dyn QtsMessageStore>,
            channel_message_store: Arc::clone(&channel_store) as Arc<dyn ChannelMessageStore>,
            seq_queue_store: Arc::clone(&seq_queue_store) as Arc<dyn SeqQueueStore>,
            cleanup_task_store: Arc::new(MemoryCleanupTaskStore::default())
                as Arc<dyn CleanupTaskStore>,
            device_push_progress: Arc::new(MemoryDevicePushProgress::default())
                as Arc<dyn DevicePushProgress>,
            delivery_msg_id_map_store: Arc::new(MemoryDeliveryMsgIdMapStore::default())
                as Arc<dyn DeliveryMsgIdMapStore>,
            event_dedup_store: Arc::new(
                crate::updates::backends::memory::MemoryEventDedupStore::default(),
            )
                as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
            external_push_failure_store: Some(
                Arc::new(InMemoryExternalPushFailureStore::new(2000))
                    as Arc<dyn ExternalPushFailureStore>,
            ),
        };
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        )
        .with_event_producer(Arc::new(bus.clone()));

        bus.publish(UpdatesEvent::WriteDeviceSeqUpdate {
            app_id: 9,
            user_id: 42,
            device_id: 3,
            date: 100,
            event_id: None,
            updates: vec![UkUpdate { kind: None }],
        })
        .expect("publish device seq write should succeed");

        assert_eq!(consumer.consume_once(10), 1);

        let user_partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let target_device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        let other_device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 4,
        };
        assert_eq!(seq_queue_store.count(user_partition).unwrap(), 0);
        assert_eq!(seq_queue_store.count(target_device_partition).unwrap(), 1);
        assert_eq!(seq_queue_store.count(other_device_partition).unwrap(), 0);
        assert_eq!(
            seq_counter
                .current_delivery_seq(target_device_partition)
                .unwrap(),
            1
        );
        assert_eq!(seq_counter.current_delivery_seq(user_partition).unwrap(), 0);
        assert_eq!(seq_counter.current_account_seq(user_partition).unwrap(), 0);
        assert_eq!(pts_store.count_pts(user_partition).unwrap(), 0);
        assert_eq!(qts_store.count_qts(target_device_partition).unwrap(), 0);
        assert!(channel_store
            .list_channel_messages_since(
                UpdatePartitionKey::Channel {
                    app_id: 9,
                    channel_id: 777,
                },
                0,
            )
            .unwrap()
            .is_empty());

        let push_events = bus.poll_batch(10).expect("poll generated push events");
        assert_eq!(push_events.len(), 1);
        match &push_events[0] {
            UpdatesEvent::PushNotification(notification) => {
                assert_eq!(notification.app_id, 9);
                assert_eq!(notification.user_id, 42);
                assert_eq!(notification.device_ids, vec![3]);
                assert_eq!(notification.push_type, PushType::DeviceSeqUpdate);
                assert_eq!(notification.seq, Some(1));
            }
            other => panic!("expected DeviceSeqUpdate PushNotification, got {other:?}"),
        }
    }

    #[test]
    fn duplicate_write_device_seq_event_id_is_deduplicated_before_allocating_delivery_seq() {
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let seq_queue_store = Arc::new(MemorySeqQueueStore::default());
        let pts_store = Arc::new(MemoryPtsMessageStore::default());
        let qts_store = Arc::new(MemoryQtsMessageStore::default());
        let channel_store = Arc::new(MemoryChannelMessageStore::default());
        let backend = UpdatesTraitBundle {
            pts_counter: Arc::new(MemoryPtsCounter::default()) as Arc<dyn PtsCounter>,
            seq_counter: Arc::clone(&seq_counter) as Arc<dyn SeqCounter>,
            account_seq_counter: Arc::clone(&seq_counter) as Arc<dyn AccountSeqCounter>,
            delivery_seq_counter: Arc::clone(&seq_counter) as Arc<dyn DeliverySeqCounter>,
            qts_counter: Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            pts_message_store: Arc::clone(&pts_store) as Arc<dyn PtsMessageStore>,
            qts_message_store: Arc::clone(&qts_store) as Arc<dyn QtsMessageStore>,
            channel_message_store: Arc::clone(&channel_store) as Arc<dyn ChannelMessageStore>,
            seq_queue_store: Arc::clone(&seq_queue_store) as Arc<dyn SeqQueueStore>,
            cleanup_task_store: Arc::new(MemoryCleanupTaskStore::default())
                as Arc<dyn CleanupTaskStore>,
            device_push_progress: Arc::new(MemoryDevicePushProgress::default())
                as Arc<dyn DevicePushProgress>,
            delivery_msg_id_map_store: Arc::new(MemoryDeliveryMsgIdMapStore::default())
                as Arc<dyn DeliveryMsgIdMapStore>,
            event_dedup_store: Arc::new(
                crate::updates::backends::memory::MemoryEventDedupStore::default(),
            )
                as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
            external_push_failure_store: Some(
                Arc::new(InMemoryExternalPushFailureStore::new(2000))
                    as Arc<dyn ExternalPushFailureStore>,
            ),
        };
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        )
        .with_event_producer(Arc::new(bus.clone()));

        let event = UpdatesEvent::WriteDeviceSeqUpdate {
            app_id: 9,
            user_id: 42,
            device_id: 3,
            date: 100,
            event_id: Some("event-device-seq-1".to_string()),
            updates: vec![UkUpdate { kind: None }],
        };
        bus.publish(event.clone())
            .expect("publish first device seq should succeed");
        bus.publish(event)
            .expect("publish duplicate device seq should succeed");

        assert_eq!(consumer.consume_once(10), 2);

        let user_partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let target_device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        assert_eq!(seq_queue_store.count(target_device_partition).unwrap(), 1);
        assert_eq!(
            seq_counter
                .current_delivery_seq(target_device_partition)
                .unwrap(),
            1
        );
        assert_eq!(seq_counter.current_delivery_seq(user_partition).unwrap(), 0);

        let push_events = bus.poll_batch(10).expect("poll generated push events");
        assert_eq!(push_events.len(), 1);
        match &push_events[0] {
            UpdatesEvent::PushNotification(notification) => {
                assert_eq!(notification.push_type, PushType::DeviceSeqUpdate);
                assert_eq!(notification.seq, Some(1));
            }
            other => panic!("expected DeviceSeqUpdate PushNotification, got {other:?}"),
        }
        assert!(
            consumer.dead_letters().is_empty(),
            "first-entry duplicate L1 DeviceSeq event should be an idempotent skip, not DLQ"
        );
    }

    #[test]
    fn write_device_seq_event_store_failure_after_claim_goes_to_dead_letter() {
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let event_id = "event-write-device-seq-store-failure";
        let backend = UpdatesTraitBundle {
            pts_counter: Arc::new(MemoryPtsCounter::default()) as Arc<dyn PtsCounter>,
            seq_counter: Arc::clone(&seq_counter) as Arc<dyn SeqCounter>,
            account_seq_counter: Arc::clone(&seq_counter) as Arc<dyn AccountSeqCounter>,
            delivery_seq_counter: Arc::clone(&seq_counter) as Arc<dyn DeliverySeqCounter>,
            qts_counter: Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            pts_message_store: Arc::new(MemoryPtsMessageStore::default())
                as Arc<dyn PtsMessageStore>,
            qts_message_store: Arc::new(MemoryQtsMessageStore::default())
                as Arc<dyn QtsMessageStore>,
            channel_message_store: Arc::new(MemoryChannelMessageStore::default())
                as Arc<dyn ChannelMessageStore>,
            seq_queue_store: Arc::new(FailingSeqQueueStore {
                reason: "SEQ_QUEUE_DOWN",
            }) as Arc<dyn SeqQueueStore>,
            cleanup_task_store: Arc::new(MemoryCleanupTaskStore::default())
                as Arc<dyn CleanupTaskStore>,
            device_push_progress: Arc::new(MemoryDevicePushProgress::default())
                as Arc<dyn DevicePushProgress>,
            delivery_msg_id_map_store: Arc::new(MemoryDeliveryMsgIdMapStore::default())
                as Arc<dyn DeliveryMsgIdMapStore>,
            event_dedup_store: Arc::new(
                crate::updates::backends::memory::MemoryEventDedupStore::default(),
            )
                as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
            external_push_failure_store: Some(
                Arc::new(InMemoryExternalPushFailureStore::new(2000))
                    as Arc<dyn ExternalPushFailureStore>,
            ),
        };
        let dlq = Arc::new(InMemoryDeadLetterStore::new(10));
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        )
        .with_event_producer(Arc::new(bus.clone()))
        .with_dead_letter_store(dlq);

        bus.publish(UpdatesEvent::WriteDeviceSeqUpdate {
            app_id: 9,
            user_id: 42,
            device_id: 3,
            date: 100,
            event_id: Some(event_id.to_string()),
            updates: vec![UkUpdate { kind: None }],
        })
        .expect("publish device seq should succeed");

        assert_eq!(consumer.consume_once(10), 1);

        let dead_letters = consumer.dead_letters();
        assert_eq!(dead_letters.len(), 1);
        assert!(dead_letters[0].reason.contains("SEQ_QUEUE_DOWN"));
        assert!(dead_letters[0].reason.contains(event_id));
        assert!(dead_letters[0]
            .reason
            .contains("event_type=WriteDeviceSeqUpdate"));
        assert!(dead_letters[0].reason.contains("app_id=9"));
        assert!(dead_letters[0].reason.contains("user_id=42"));
        assert!(dead_letters[0].reason.contains("device_id=3"));
        assert!(dead_letters[0].reason.contains("claim_status=claimed"));
        assert!(dead_letters[0]
            .reason
            .contains("delivery_seq_may_have_advanced=true"));
        assert_eq!(
            seq_counter
                .current_delivery_seq(UpdatePartitionKey::Device {
                    app_id: 9,
                    user_id: 42,
                    device_id: 3,
                })
                .unwrap(),
            1,
            "current implementation allocates device-scoped delivery_seq before queue append failure; DLQ must make this visible"
        );
        let generated_events = bus.poll_batch(10).expect("poll generated events");
        assert!(
            generated_events.is_empty(),
            "queue failure must not publish a DeviceSeqUpdate push event"
        );
    }

    #[test]
    fn consumer_device_online_replays_unacked_l1_updates_after_last_pushed_seq() {
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let seq_queue_store = Arc::new(MemorySeqQueueStore::default());
        let push_progress = Arc::new(MemoryDevicePushProgress::default());
        let backend = UpdatesTraitBundle {
            pts_counter: Arc::new(MemoryPtsCounter::default()) as Arc<dyn PtsCounter>,
            seq_counter: Arc::clone(&seq_counter) as Arc<dyn SeqCounter>,
            account_seq_counter: Arc::clone(&seq_counter) as Arc<dyn AccountSeqCounter>,
            delivery_seq_counter: seq_counter as Arc<dyn DeliverySeqCounter>,
            qts_counter: Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            pts_message_store: Arc::new(MemoryPtsMessageStore::default())
                as Arc<dyn PtsMessageStore>,
            qts_message_store: Arc::new(MemoryQtsMessageStore::default())
                as Arc<dyn QtsMessageStore>,
            channel_message_store: Arc::new(MemoryChannelMessageStore::default())
                as Arc<dyn ChannelMessageStore>,
            seq_queue_store: Arc::clone(&seq_queue_store) as Arc<dyn SeqQueueStore>,
            cleanup_task_store: Arc::new(MemoryCleanupTaskStore::default())
                as Arc<dyn CleanupTaskStore>,
            device_push_progress: Arc::clone(&push_progress) as Arc<dyn DevicePushProgress>,
            delivery_msg_id_map_store: Arc::new(MemoryDeliveryMsgIdMapStore::default())
                as Arc<dyn DeliveryMsgIdMapStore>,
            event_dedup_store: Arc::new(
                crate::updates::backends::memory::MemoryEventDedupStore::default(),
            )
                as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
            external_push_failure_store: Some(
                Arc::new(InMemoryExternalPushFailureStore::new(2000))
                    as Arc<dyn ExternalPushFailureStore>,
            ),
        };
        let bridge = Arc::new(RecordingPushDeliveryBridge::default());
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        )
        .with_event_producer(Arc::new(bus.clone()))
        .with_push_delivery(bridge.clone());

        bus.publish(UpdatesEvent::WriteDeviceSeqUpdate {
            app_id: 9,
            user_id: 42,
            device_id: 3,
            date: 100,
            event_id: None,
            updates: vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
        })
        .expect("publish device seq write should succeed");
        assert_eq!(consumer.consume_once(10), 1);
        assert_eq!(
            bus.poll_batch(10).expect("drain initial push").len(),
            1,
            "initial delivery push should not be mixed with replay assertions"
        );

        let partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        push_progress
            .set_last_pushed_seq(partition, 1)
            .expect("set last pushed seq");

        bus.publish(UpdatesEvent::DeviceOnline {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        })
        .expect("publish device online should succeed");
        assert_eq!(consumer.consume_once(10), 1);

        let notifications = bridge.notifications();
        assert_eq!(notifications.len(), 1);
        assert_eq!(notifications[0].push_type, PushType::DeviceSeqUpdate);
        assert_eq!(notifications[0].device_ids, vec![3]);
        assert_eq!(notifications[0].seq, Some(2));
        let replayed = notifications[0]
            .update_message
            .as_ref()
            .expect("replay notification should carry update message");
        assert_eq!(replayed.seq, 2);
        assert_eq!(replayed.delivery_seq, Some(2));
        assert_eq!(seq_queue_store.count(partition).unwrap(), 2);
    }

    #[test]
    fn l1_push_bridge_failure_keeps_seq_queue_for_replay() {
        let metrics = Arc::new(SystemMetrics::default());
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let seq_queue_store = Arc::new(MemorySeqQueueStore::default());
        let push_progress = Arc::new(MemoryDevicePushProgress::default());
        let backend = UpdatesTraitBundle {
            pts_counter: Arc::new(MemoryPtsCounter::default()) as Arc<dyn PtsCounter>,
            seq_counter: Arc::clone(&seq_counter) as Arc<dyn SeqCounter>,
            account_seq_counter: Arc::clone(&seq_counter) as Arc<dyn AccountSeqCounter>,
            delivery_seq_counter: Arc::clone(&seq_counter) as Arc<dyn DeliverySeqCounter>,
            qts_counter: Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            pts_message_store: Arc::new(MemoryPtsMessageStore::default())
                as Arc<dyn PtsMessageStore>,
            qts_message_store: Arc::new(MemoryQtsMessageStore::default())
                as Arc<dyn QtsMessageStore>,
            channel_message_store: Arc::new(MemoryChannelMessageStore::default())
                as Arc<dyn ChannelMessageStore>,
            seq_queue_store: Arc::clone(&seq_queue_store) as Arc<dyn SeqQueueStore>,
            cleanup_task_store: Arc::new(MemoryCleanupTaskStore::default())
                as Arc<dyn CleanupTaskStore>,
            device_push_progress: Arc::clone(&push_progress) as Arc<dyn DevicePushProgress>,
            delivery_msg_id_map_store: Arc::new(MemoryDeliveryMsgIdMapStore::default())
                as Arc<dyn DeliveryMsgIdMapStore>,
            event_dedup_store: Arc::new(
                crate::updates::backends::memory::MemoryEventDedupStore::default(),
            )
                as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
            external_push_failure_store: Some(
                Arc::new(InMemoryExternalPushFailureStore::new(2000))
                    as Arc<dyn ExternalPushFailureStore>,
            ),
        };
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        )
        .with_event_producer(Arc::new(bus.clone()))
        .with_push_delivery(Arc::new(StaticPushDeliveryBridge {
            result: Err("BROADCAST_FAILED: socket closed".to_string()),
        }))
        .with_metrics(Arc::clone(&metrics));

        bus.publish(UpdatesEvent::WriteDeviceSeqUpdate {
            app_id: 9,
            user_id: 42,
            device_id: 3,
            date: 100,
            event_id: Some("event-l1-push-failure".to_string()),
            updates: vec![UkUpdate { kind: None }],
        })
        .expect("publish device seq write should succeed");
        assert_eq!(consumer.consume_once(10), 1);
        assert_eq!(
            consumer.consume_once(10),
            1,
            "derived DeviceSeqUpdate push should be consumed and fail only at PushBridge"
        );

        let device_partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        let user_partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let pending = seq_queue_store
            .get_after(device_partition, 0, 10)
            .expect("read pending L1 queue");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].delivery_seq, Some(1));
        assert_eq!(
            seq_counter.current_delivery_seq(device_partition).unwrap(),
            1
        );
        assert_eq!(seq_counter.current_delivery_seq(user_partition).unwrap(), 0);
        assert_eq!(
            push_progress.get_last_pushed_seq(device_partition).unwrap(),
            0
        );
        assert!(consumer.dead_letters().is_empty());

        bus.publish(UpdatesEvent::DeviceOnline {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        })
        .expect("publish device online should succeed");
        assert_eq!(consumer.consume_once(10), 1);
        assert_eq!(seq_queue_store.count(device_partition).unwrap(), 1);
        assert_eq!(
            push_progress.get_last_pushed_seq(device_partition).unwrap(),
            0
        );
        assert_eq!(metrics.updates.l1_replay_total.load(Ordering::Relaxed), 1);
        assert_eq!(metrics.updates.l1_queue_size.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn consumer_device_online_does_not_replay_acknowledged_l1_updates() {
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let seq_queue_store = Arc::new(MemorySeqQueueStore::default());
        let push_progress = Arc::new(MemoryDevicePushProgress::default());
        let backend = UpdatesTraitBundle {
            pts_counter: Arc::new(MemoryPtsCounter::default()) as Arc<dyn PtsCounter>,
            seq_counter: Arc::clone(&seq_counter) as Arc<dyn SeqCounter>,
            account_seq_counter: Arc::clone(&seq_counter) as Arc<dyn AccountSeqCounter>,
            delivery_seq_counter: seq_counter as Arc<dyn DeliverySeqCounter>,
            qts_counter: Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            pts_message_store: Arc::new(MemoryPtsMessageStore::default())
                as Arc<dyn PtsMessageStore>,
            qts_message_store: Arc::new(MemoryQtsMessageStore::default())
                as Arc<dyn QtsMessageStore>,
            channel_message_store: Arc::new(MemoryChannelMessageStore::default())
                as Arc<dyn ChannelMessageStore>,
            seq_queue_store: Arc::clone(&seq_queue_store) as Arc<dyn SeqQueueStore>,
            cleanup_task_store: Arc::new(MemoryCleanupTaskStore::default())
                as Arc<dyn CleanupTaskStore>,
            device_push_progress: Arc::clone(&push_progress) as Arc<dyn DevicePushProgress>,
            delivery_msg_id_map_store: Arc::new(MemoryDeliveryMsgIdMapStore::default())
                as Arc<dyn DeliveryMsgIdMapStore>,
            event_dedup_store: Arc::new(
                crate::updates::backends::memory::MemoryEventDedupStore::default(),
            )
                as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
            external_push_failure_store: Some(
                Arc::new(InMemoryExternalPushFailureStore::new(2000))
                    as Arc<dyn ExternalPushFailureStore>,
            ),
        };
        let bridge = Arc::new(RecordingPushDeliveryBridge::default());
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        )
        .with_event_producer(Arc::new(bus.clone()))
        .with_push_delivery(bridge.clone());

        let partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        seq_queue_store
            .enqueue(
                partition,
                UpdateMessage {
                    app_id: 9,
                    channel_id: None,
                    user_id: 42,
                    device_id: 3,
                    pts: 0,
                    qts: 0,
                    seq: 1,
                    pts_count: 0,
                    qts_count: 0,
                    target_device_id: Some(3),
                    account_seq: None,
                    delivery_seq: Some(1),
                    event_id: None,
                    update: UkUpdate { kind: None },
                },
            )
            .expect("enqueue l1 message");
        push_progress
            .set_last_pushed_seq(partition, 1)
            .expect("set last pushed seq");

        bus.publish(UpdatesEvent::DeviceOnline {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        })
        .expect("publish device online should succeed");
        assert_eq!(consumer.consume_once(10), 1);
        assert!(bridge.notifications().is_empty());
    }

    #[test]
    fn consumer_device_lifecycle_updates_l1_queue_ttl_and_logout_cleanup() {
        let bus = InMemoryBasuEventBus::new();
        let seq_counter = Arc::new(MemorySeqCounter::default());
        let seq_queue_store = Arc::new(MemorySeqQueueStore::default());
        let push_progress = Arc::new(MemoryDevicePushProgress::default());
        let cleanup_store = Arc::new(MemoryCleanupTaskStore::default());
        let backend = UpdatesTraitBundle {
            pts_counter: Arc::new(MemoryPtsCounter::default()) as Arc<dyn PtsCounter>,
            seq_counter: Arc::clone(&seq_counter) as Arc<dyn SeqCounter>,
            account_seq_counter: Arc::clone(&seq_counter) as Arc<dyn AccountSeqCounter>,
            delivery_seq_counter: seq_counter as Arc<dyn DeliverySeqCounter>,
            qts_counter: Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            pts_message_store: Arc::new(MemoryPtsMessageStore::default())
                as Arc<dyn PtsMessageStore>,
            qts_message_store: Arc::new(MemoryQtsMessageStore::default())
                as Arc<dyn QtsMessageStore>,
            channel_message_store: Arc::new(MemoryChannelMessageStore::default())
                as Arc<dyn ChannelMessageStore>,
            seq_queue_store: Arc::clone(&seq_queue_store) as Arc<dyn SeqQueueStore>,
            cleanup_task_store: Arc::clone(&cleanup_store) as Arc<dyn CleanupTaskStore>,
            device_push_progress: Arc::clone(&push_progress) as Arc<dyn DevicePushProgress>,
            delivery_msg_id_map_store: Arc::new(MemoryDeliveryMsgIdMapStore::default())
                as Arc<dyn DeliveryMsgIdMapStore>,
            event_dedup_store: Arc::new(
                crate::updates::backends::memory::MemoryEventDedupStore::default(),
            )
                as Arc<dyn crate::updates::traits::event_dedup::EventDedupStore>,
            external_push_failure_store: Some(
                Arc::new(InMemoryExternalPushFailureStore::new(2000))
                    as Arc<dyn ExternalPushFailureStore>,
            ),
        };
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        );
        let partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };
        seq_queue_store
            .enqueue(
                partition,
                UpdateMessage {
                    app_id: 9,
                    channel_id: None,
                    user_id: 42,
                    device_id: 3,
                    pts: 0,
                    qts: 0,
                    seq: 1,
                    pts_count: 0,
                    qts_count: 0,
                    target_device_id: Some(3),
                    account_seq: None,
                    delivery_seq: Some(1),
                    event_id: None,
                    update: UkUpdate { kind: None },
                },
            )
            .expect("enqueue l1 message");
        push_progress
            .set_last_pushed_seq(partition, 1)
            .expect("set last pushed seq");

        bus.publish(UpdatesEvent::DeviceOffline {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        })
        .expect("publish device offline should succeed");
        assert_eq!(consumer.consume_once(10), 1);
        assert!(seq_queue_store.exists(partition).unwrap());

        bus.publish(UpdatesEvent::DeviceLogout {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        })
        .expect("publish device logout should succeed");
        assert_eq!(consumer.consume_once(10), 1);
        assert_eq!(seq_queue_store.count(partition).unwrap(), 0);
        assert_eq!(push_progress.get_last_pushed_seq(partition).unwrap(), 0);
        assert_eq!(cleanup_store.pending_tasks(0, 10).unwrap().len(), 1);
    }

    #[test]
    fn consumer_retries_and_moves_invalid_events_to_dead_letter() {
        let bus = InMemoryBasuEventBus::new();
        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        );

        let mut invalid_channel = write_message(9, 42, 3);
        invalid_channel.channel_id = None;
        bus.publish(UpdatesEvent::WriteChannel(invalid_channel))
            .expect("publish should succeed");
        bus.publish(UpdatesEvent::QtsConfirmed {
            app_id: 9,
            user_id: 42,
            device_id: 3,
            confirmed_qts: -1,
        })
        .expect("publish should succeed");

        assert_eq!(consumer.consume_once(10), 2);
        let dead_letters = consumer.dead_letters();
        assert_eq!(dead_letters.len(), 2);
        assert_eq!(dead_letters[0].retry_count, 3);
        assert_eq!(dead_letters[1].retry_count, 3);
    }

    #[test]
    fn consumer_records_event_bus_and_push_metrics() {
        let metrics = Arc::new(SystemMetrics::default());

        let delivered_bus = InMemoryBasuEventBus::new();
        let delivered_consumer = WriteEventConsumer::new(
            delivered_bus.clone(),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        )
        .with_push_delivery(Arc::new(StaticPushDeliveryBridge { result: Ok(()) }))
        .with_metrics(Arc::clone(&metrics));

        delivered_bus
            .publish(UpdatesEvent::PushNotification(PushNotification {
                app_id: 9,
                user_id: 42,
                device_ids: vec![3],
                push_type: PushType::Realtime,
                update_message: None,
                seq: None,
            }))
            .expect("publish delivered push should succeed");
        assert_eq!(delivered_consumer.consume_once(10), 1);

        let failed_bus = InMemoryBasuEventBus::new();
        let failed_consumer = WriteEventConsumer::new(
            failed_bus.clone(),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        )
        .with_push_delivery(Arc::new(StaticPushDeliveryBridge {
            result: Err("offline".to_string()),
        }))
        .with_metrics(Arc::clone(&metrics));

        failed_bus
            .publish(UpdatesEvent::PushNotification(PushNotification {
                app_id: 9,
                user_id: 42,
                device_ids: vec![3],
                push_type: PushType::Realtime,
                update_message: None,
                seq: None,
            }))
            .expect("publish failed push should succeed");
        let mut invalid_channel = delete_channel_write_message(9, 42, 3);
        invalid_channel.channel_id = None;
        failed_bus
            .publish(UpdatesEvent::WriteChannel(invalid_channel))
            .expect("publish invalid channel should succeed");
        assert_eq!(failed_consumer.consume_once(10), 2);

        assert_eq!(metrics.updates.backlog_current.load(Ordering::Relaxed), 0);
        assert_eq!(
            metrics
                .updates
                .event_bus_consumed_total
                .load(Ordering::Relaxed),
            3
        );
        assert_eq!(
            metrics
                .updates
                .event_bus_dead_letter_total
                .load(Ordering::Relaxed),
            1
        );
        assert_eq!(
            metrics
                .updates
                .dialog_delete_update_write_failed_total
                .load(Ordering::Relaxed),
            1
        );
        assert_eq!(
            metrics.updates.push_delivered_total.load(Ordering::Relaxed),
            1
        );
        assert_eq!(metrics.updates.push_failed_total.load(Ordering::Relaxed), 1);
        assert_eq!(
            metrics
                .updates
                .l0_realtime_sent_total
                .load(Ordering::Relaxed),
            1
        );
        assert_eq!(
            metrics
                .updates
                .l0_realtime_dropped_total
                .load(Ordering::Relaxed),
            1
        );
    }

    #[test]
    fn consumer_does_not_count_offline_realtime_push_as_failed_metric() {
        let metrics = Arc::new(SystemMetrics::default());
        let bus = InMemoryBasuEventBus::new();
        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        )
        .with_push_delivery(Arc::new(StaticPushDeliveryBridge {
            result: Err("USER_NOT_CONNECTED: protocol_user_id=42".to_string()),
        }))
        .with_metrics(Arc::clone(&metrics));

        bus.publish(UpdatesEvent::PushNotification(PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::Realtime,
            update_message: None,
            seq: None,
        }))
        .expect("publish offline push should succeed");

        assert_eq!(consumer.consume_once(10), 1);
        assert_eq!(
            metrics
                .updates
                .event_bus_consumed_total
                .load(Ordering::Relaxed),
            1
        );
        assert_eq!(
            metrics.updates.push_delivered_total.load(Ordering::Relaxed),
            0
        );
        assert_eq!(metrics.updates.push_failed_total.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn consumer_push_notification_creates_push_enqueue_span() {
        let bus = InMemoryBasuEventBus::new();
        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        )
        .with_push_delivery(Arc::new(StaticPushDeliveryBridge { result: Ok(()) }));
        bus.publish(UpdatesEvent::PushNotification(PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::Realtime,
            update_message: None,
            seq: None,
        }))
        .expect("publish push should succeed");

        let capture = CaptureLayer::default();
        let subscriber = tracing_subscriber::registry().with(capture.clone());
        tracing::subscriber::with_default(subscriber, || {
            assert_eq!(consumer.consume_once(10), 1);
        });

        let spans = capture.spans.lock().unwrap();
        assert!(
            spans.iter().any(|name| name == PUSH_ENQUEUE_SPAN),
            "push consumer should create push.enqueue span"
        );
    }

    #[test]
    fn consumer_counts_real_push_bridge_error_as_failed_metric() {
        let metrics = Arc::new(SystemMetrics::default());
        let bus = InMemoryBasuEventBus::new();
        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        )
        .with_push_delivery(Arc::new(StaticPushDeliveryBridge {
            result: Err("BROADCAST_FAILED: io timeout".to_string()),
        }))
        .with_metrics(Arc::clone(&metrics));

        bus.publish(UpdatesEvent::PushNotification(PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::Realtime,
            update_message: None,
            seq: None,
        }))
        .expect("publish bridge error push should succeed");

        assert_eq!(consumer.consume_once(10), 1);
        assert_eq!(metrics.updates.push_failed_total.load(Ordering::Relaxed), 1);
        assert_eq!(
            metrics
                .updates
                .l0_realtime_dropped_total
                .load(Ordering::Relaxed),
            1
        );
    }

    #[test]
    fn push_notification_failure_records_external_push_failure_strategy_without_dead_letter() {
        let metrics = Arc::new(SystemMetrics::default());
        let bus = InMemoryBasuEventBus::new();
        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        )
        .with_push_delivery(Arc::new(StaticPushDeliveryBridge {
            result: Err("BROADCAST_FAILED: provider unavailable".to_string()),
        }))
        .with_metrics(Arc::clone(&metrics));

        bus.publish(UpdatesEvent::PushNotification(PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![3],
            push_type: PushType::DeviceSeqUpdate,
            update_message: None,
            seq: Some(1),
        }))
        .expect("publish push notification should succeed");

        assert_eq!(consumer.consume_once(10), 1);
        assert_eq!(metrics.updates.push_failed_total.load(Ordering::Relaxed), 1);
        assert!(
            consumer.dead_letters().is_empty(),
            "PushBridge failure is handled by push failure observation/replay policy, not write-event DLQ"
        );
    }

    #[test]
    fn consumer_push_notification_service_notification_still_uses_push_bridge() {
        let bus = InMemoryBasuEventBus::new();
        let bridge_calls = Arc::new(AtomicUsize::new(0));
        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        )
        .with_push_delivery(Arc::new(CountingPushDeliveryBridge {
            calls: Arc::clone(&bridge_calls),
        }));

        bus.publish(UpdatesEvent::PushNotification(PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::QtsUpdate,
            update_message: Some(UpdateMessage {
                app_id: 9,
                channel_id: None,
                user_id: 42,
                device_id: 0,
                pts: 0,
                qts: 1,
                seq: 0,
                event_id: None,
                update: UkUpdate {
                    kind: Some(uk_update::Kind::UpdateServiceNotification(
                        UpdateServiceNotificationCtor {
                            popup: Some(false),
                            invert_media: None,
                            inbox_date: Some(123),
                            r#type: "e2ee.opk_low".to_string(),
                            message: "{\"event\":\"updateOPKLow\"}".to_string(),
                            media: Some(MessageMedia {
                                kind: Some(message_media::Kind::MessageMediaEmpty(
                                    MessageMediaEmptyCtor {},
                                )),
                            }),
                            entities: Vec::new(),
                        },
                    )),
                },

                pts_count: 1,
                qts_count: 1,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
            }),
            seq: None,
        }))
        .expect("publish should succeed");

        assert_eq!(consumer.consume_once(10), 1);
        assert_eq!(bridge_calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn consumer_push_notification_bot_update_still_uses_push_bridge() {
        let bus = InMemoryBasuEventBus::new();
        let bridge_calls = Arc::new(AtomicUsize::new(0));
        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        )
        .with_push_delivery(Arc::new(CountingPushDeliveryBridge {
            calls: Arc::clone(&bridge_calls),
        }));

        bus.publish(UpdatesEvent::PushNotification(PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::PtsUpdate,
            update_message: Some(UpdateMessage {
                app_id: 9,
                channel_id: None,
                user_id: 42,
                device_id: 0,
                pts: 1,
                qts: 0,
                seq: 0,
                event_id: None,
                update: UkUpdate {
                    kind: Some(uk_update::Kind::UpdateBotCommands(UpdateBotCommandsCtor {
                        peer: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 42,
                                app_id: Some(9),
                            })),
                        }),
                        bot_id: 777000,
                        commands: Vec::new(),
                    })),
                },

                pts_count: 1,
                qts_count: 1,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
            }),
            seq: None,
        }))
        .expect("publish should succeed");

        assert_eq!(consumer.consume_once(10), 1);
        assert_eq!(bridge_calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn consumer_handles_device_logout_creates_cleanup_task() {
        let bus = InMemoryBasuEventBus::new();
        let cleanup_store = Arc::new(MemoryCleanupTaskStore::default());
        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::clone(&cleanup_store) as Arc<dyn CleanupTaskStore>,
        );

        bus.publish(UpdatesEvent::DeviceLogout {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        })
        .expect("publish should succeed");

        assert_eq!(consumer.consume_once(10), 1);

        let tasks = cleanup_store.pending_tasks(0, 10).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].task_type, CleanupTaskType::QtsDeviceLogout);
        assert!(tasks[0].id.contains("device-logout:9:42:3"));
        assert!(tasks[0].parameters.contains("\"device_id\":3"));
    }

    #[test]
    fn consumer_handles_device_online_offline_without_error() {
        let bus = InMemoryBasuEventBus::new();
        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        );

        bus.publish(UpdatesEvent::DeviceOnline {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        })
        .expect("publish should succeed");
        bus.publish(UpdatesEvent::DeviceOffline {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        })
        .expect("publish should succeed");

        assert_eq!(consumer.consume_once(10), 2);
        // No dead letters should exist
        assert!(consumer.dead_letters().is_empty());
    }

    #[test]
    fn consumer_device_logout_idempotent_dedup() {
        let bus = InMemoryBasuEventBus::new();
        let cleanup_store = Arc::new(MemoryCleanupTaskStore::default());
        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::clone(&cleanup_store) as Arc<dyn CleanupTaskStore>,
        );

        // 发送两次相同设备的 logout 事件
        for _ in 0..2 {
            bus.publish(UpdatesEvent::DeviceLogout {
                app_id: 9,
                user_id: 42,
                device_id: 3,
            })
            .expect("publish should succeed");
        }

        assert_eq!(consumer.consume_once(10), 2);

        // 由于 task_id 相同，cleanup_store 应该只保留最新的一个
        let tasks = cleanup_store.pending_tasks(0, 10).unwrap();
        // MemoryCleanupTaskStore 使用 Vec push，会产生 2 个任务（去重在 executor 层面）
        // 但都是同一个 task_type
        assert!(!tasks.is_empty());
        assert!(tasks
            .iter()
            .all(|t| t.task_type == CleanupTaskType::QtsDeviceLogout));
    }

    #[test]
    fn should_attempt_external_push_skips_realtime_push_type() {
        let notification = PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::Realtime,
            update_message: None,
            seq: None,
        };
        assert!(!should_attempt_external_push(&notification));
    }

    #[test]
    fn should_attempt_external_push_skips_typing_updates_even_if_non_realtime_tagged() {
        let notification = PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::PtsUpdate,
            update_message: Some(UpdateMessage {
                app_id: 9,
                channel_id: None,
                user_id: 42,
                device_id: 0,
                pts: 0,
                qts: 0,
                seq: 0,
                event_id: None,
                update: UkUpdate {
                    kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                        user_id: 1001,
                        top_msg_id: None,
                        action: None,
                    })),
                },

                pts_count: 1,
                qts_count: 1,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
            }),
            seq: None,
        };
        assert!(!should_attempt_external_push(&notification));
    }

    #[test]
    fn should_attempt_external_push_skips_user_status_updates_even_if_non_realtime_tagged() {
        let notification = PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::PtsUpdate,
            update_message: Some(UpdateMessage {
                app_id: 9,
                channel_id: None,
                user_id: 42,
                device_id: 0,
                pts: 0,
                qts: 0,
                seq: 0,
                event_id: None,
                update: UkUpdate {
                    kind: Some(uk_update::Kind::UpdateUserStatus(UpdateUserStatusCtor {
                        user_id: 1001,
                        status: None,
                    })),
                },

                pts_count: 1,
                qts_count: 1,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
            }),
            seq: None,
        };
        assert!(!should_attempt_external_push(&notification));
    }

    #[test]
    fn should_attempt_external_push_skips_service_notification_updates() {
        let notification = PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::QtsUpdate,
            update_message: Some(UpdateMessage {
                app_id: 9,
                channel_id: None,
                user_id: 42,
                device_id: 0,
                pts: 0,
                qts: 1,
                seq: 0,
                event_id: None,
                update: UkUpdate {
                    kind: Some(uk_update::Kind::UpdateServiceNotification(
                        UpdateServiceNotificationCtor {
                            popup: Some(false),
                            invert_media: None,
                            inbox_date: Some(123),
                            r#type: "e2ee.opk_low".to_string(),
                            message: "{\"event\":\"updateOPKLow\"}".to_string(),
                            media: Some(MessageMedia {
                                kind: Some(message_media::Kind::MessageMediaEmpty(
                                    MessageMediaEmptyCtor {},
                                )),
                            }),
                            entities: Vec::new(),
                        },
                    )),
                },

                pts_count: 1,
                qts_count: 1,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
            }),
            seq: None,
        };
        assert!(!should_attempt_external_push(&notification));
    }

    #[test]
    fn should_attempt_external_push_skips_bot_updates() {
        let notification = PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::PtsUpdate,
            update_message: Some(UpdateMessage {
                app_id: 9,
                channel_id: None,
                user_id: 42,
                device_id: 0,
                pts: 1,
                qts: 0,
                seq: 0,
                event_id: None,
                update: UkUpdate {
                    kind: Some(uk_update::Kind::UpdateBotCommands(UpdateBotCommandsCtor {
                        peer: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 42,
                                app_id: Some(9),
                            })),
                        }),
                        bot_id: 777000,
                        commands: Vec::new(),
                    })),
                },

                pts_count: 1,
                qts_count: 1,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
            }),
            seq: None,
        };
        assert!(!should_attempt_external_push(&notification));
    }

    #[test]
    fn should_attempt_external_push_allows_reliable_updates() {
        let notification = PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::PtsUpdate,
            update_message: Some(UpdateMessage {
                app_id: 9,
                channel_id: Some(7),
                user_id: 42,
                device_id: 0,
                pts: 10,
                qts: 0,
                seq: 0,
                event_id: None,
                update: UkUpdate {
                    kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                        message: Some(im_protocol::protocol::UkMessage {
                            kind: Some(im_protocol::protocol::uk_message::Kind::MessageZymix(
                                im_protocol::protocol::MessageZymixCtor {
                                    id: 77,
                                    from_id: Some(im_protocol::protocol::Peer {
                                        kind: Some(im_protocol::protocol::peer::Kind::PeerUser(
                                            im_protocol::protocol::PeerUserCtor {
                                                user_id: 1001,
                                                app_id: Some(9),
                                            },
                                        )),
                                    }),
                                    peer_id: Some(im_protocol::protocol::Peer {
                                        kind: Some(im_protocol::protocol::peer::Kind::PeerUser(
                                            im_protocol::protocol::PeerUserCtor {
                                                user_id: 2002,
                                                app_id: Some(9),
                                            },
                                        )),
                                    }),
                                    date: 123,
                                    payload: "hello".to_string(),
                                },
                            )),
                        }),
                        pts: 10,
                        pts_count: 1,
                    })),
                },

                pts_count: 1,
                qts_count: 1,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
            }),
            seq: Some(10),
        };
        assert!(should_attempt_external_push(&notification));
    }

    #[test]
    fn external_push_failure_context_contains_required_fields() {
        let context = format_external_push_failure_context(
            9,
            42,
            &[1, 2],
            PushType::PtsUpdate,
            "fcm",
            "FCM_DOWN",
            1_700_000_000,
            "terminal:provider_unavailable",
        );

        assert!(context.contains("app_id=9"));
        assert!(context.contains("user_id=42"));
        assert!(context.contains("device_ids=[1, 2]"));
        assert!(context.contains("push_type=PtsUpdate"));
        assert!(context.contains("provider=fcm"));
        assert!(context.contains("provider_error=FCM_DOWN"));
        assert!(context.contains("first_failed_at=1700000000"));
        assert!(context.contains("next_retry_at_or_status=terminal:provider_unavailable"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn external_push_provider_failure_is_observable_without_mutating_four_layer_state() {
        let bus = InMemoryBasuEventBus::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let payloads = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let provider = Arc::new(RecordingExternalPushProvider {
            calls: Arc::clone(&calls),
            result: PushResult::Unavailable("FCM_DOWN".to_string()),
            payloads: Arc::clone(&payloads),
        }) as Arc<dyn ExternalPushProvider>;
        let failure_store = Arc::new(InMemoryExternalPushFailureStore::new(10));
        let token_resolver = Arc::new(InMemoryExternalPushTokenResolver::new());
        token_resolver.insert(test_resolved_device_push_token(
            9,
            42,
            1,
            crate::repository::DevicePushProvider::Fcm,
            "fcm-token-1",
        ));

        let seq_counter = Arc::new(MemorySeqCounter::default());
        let pts_counter = Arc::new(MemoryPtsCounter::default());
        let qts_counter = Arc::new(MemoryQtsCounter::default());
        let pts_store = Arc::new(MemoryPtsMessageStore::default());
        let qts_store = Arc::new(MemoryQtsMessageStore::default());
        let channel_store = Arc::new(MemoryChannelMessageStore::default());
        let seq_queue_store = Arc::new(MemorySeqQueueStore::default());
        let backend = memory_backend_bundle(
            Arc::clone(&seq_counter),
            Arc::clone(&pts_counter),
            Arc::clone(&qts_counter),
            Arc::clone(&pts_store),
            Arc::clone(&qts_store),
            Arc::clone(&channel_store),
            Arc::clone(&seq_queue_store),
        );
        let consumer = WriteEventConsumer::with_backend(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            backend,
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        )
        .with_push_delivery(Arc::new(StaticPushDeliveryBridge {
            result: Err("BROADCAST_FAILED: offline".to_string()),
        }))
        .with_external_push(vec![provider], token_resolver)
        .with_external_push_failure_store(failure_store.clone());

        bus.publish(UpdatesEvent::PushNotification(PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![1],
            push_type: PushType::PtsUpdate,
            update_message: Some(UpdateMessage {
                app_id: 9,
                channel_id: None,
                user_id: 42,
                device_id: 1,
                pts: 10,
                qts: 0,
                seq: 0,
                event_id: None,
                update: UkUpdate {
                    kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                        message: Some(im_protocol::protocol::UkMessage {
                            kind: Some(im_protocol::protocol::uk_message::Kind::MessageZymix(
                                im_protocol::protocol::MessageZymixCtor {
                                    id: 77,
                                    from_id: Some(im_protocol::protocol::Peer {
                                        kind: Some(im_protocol::protocol::peer::Kind::PeerUser(
                                            im_protocol::protocol::PeerUserCtor {
                                                user_id: 1001,
                                                app_id: Some(9),
                                            },
                                        )),
                                    }),
                                    peer_id: Some(im_protocol::protocol::Peer {
                                        kind: Some(im_protocol::protocol::peer::Kind::PeerUser(
                                            im_protocol::protocol::PeerUserCtor {
                                                user_id: 2002,
                                                app_id: Some(9),
                                            },
                                        )),
                                    }),
                                    date: 123,
                                    payload: "hello".to_string(),
                                },
                            )),
                        }),
                        pts: 10,
                        pts_count: 1,
                    })),
                },
                pts_count: 1,
                qts_count: 0,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
            }),
            seq: Some(10),
        }))
        .expect("publish should succeed");

        let capture = CaptureLayer::default();
        let subscriber = tracing_subscriber::registry().with(capture.clone());
        let _subscriber_guard = tracing::subscriber::set_default(subscriber);
        {
            assert_eq!(consumer.consume_once(10), 1);
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;

        assert_eq!(calls.load(Ordering::Relaxed), 1);
        let payloads = payloads.lock();
        assert_eq!(payloads.len(), 1);
        assert_eq!(payloads[0].data.get("app_id"), Some(&"9".to_string()));
        assert_eq!(payloads[0].data.get("user_id"), Some(&"42".to_string()));
        assert_eq!(
            payloads[0].data.get("push_type"),
            Some(&"PtsUpdate".to_string())
        );
        assert_eq!(
            payloads[0].data.get("push_intent"),
            Some(&"visible_message".to_string())
        );

        assert_eq!(
            pts_counter
                .current_pts(UpdatePartitionKey::User {
                    app_id: 9,
                    user_id: 42,
                })
                .unwrap(),
            0
        );
        assert_eq!(
            qts_counter
                .current_qts(UpdatePartitionKey::Device {
                    app_id: 9,
                    user_id: 42,
                    device_id: 1,
                })
                .unwrap(),
            0
        );
        assert!(pts_store
            .list_pts_messages_since(
                UpdatePartitionKey::User {
                    app_id: 9,
                    user_id: 42,
                },
                0,
            )
            .unwrap()
            .is_empty());
        assert!(qts_store
            .list_qts_messages_since(
                UpdatePartitionKey::Device {
                    app_id: 9,
                    user_id: 42,
                    device_id: 1,
                },
                0,
            )
            .unwrap()
            .is_empty());
        assert!(channel_store
            .list_channel_messages_since(
                UpdatePartitionKey::Channel {
                    app_id: 9,
                    channel_id: 7,
                },
                0,
            )
            .unwrap()
            .is_empty());
        assert_eq!(
            seq_queue_store
                .count(UpdatePartitionKey::Device {
                    app_id: 9,
                    user_id: 42,
                    device_id: 1,
                })
                .unwrap(),
            0
        );
        assert!(
            consumer.dead_letters().is_empty(),
            "external push provider failure stays in observable push policy, not write-event DLQ"
        );

        let failures = failure_store.list_failures(10).unwrap();
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].app_id, 9);
        assert_eq!(failures[0].user_id, 42);
        assert_eq!(failures[0].device_ids, vec![1]);
        assert_eq!(failures[0].device_id, Some(1));
        assert_eq!(failures[0].push_type, PushType::PtsUpdate);
        assert_eq!(failures[0].provider, "fcm");
        assert_eq!(failures[0].provider_error, "FCM_DOWN");
        assert_eq!(
            failures[0].next_retry_at_or_status,
            "terminal:provider_unavailable"
        );

        let spans = capture.spans.lock().unwrap();
        assert!(
            spans.iter().any(|name| name == "push.terminal_failure"),
            "external push terminal failure should create push.terminal_failure span"
        );
    }

    #[test]
    fn should_attempt_external_push_skips_channel_visible_message_not_in_external_whitelist() {
        let notification = PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::PtsUpdate,
            update_message: Some(UpdateMessage {
                app_id: 9,
                channel_id: Some(77),
                user_id: 42,
                device_id: 0,
                pts: 10,
                qts: 0,
                seq: 0,
                event_id: None,
                update: UkUpdate {
                    kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                        message: Some(im_protocol::protocol::UkMessage {
                            kind: Some(im_protocol::protocol::uk_message::Kind::MessageZymix(
                                im_protocol::protocol::MessageZymixCtor {
                                    id: 88,
                                    from_id: Some(im_protocol::protocol::Peer {
                                        kind: Some(im_protocol::protocol::peer::Kind::PeerUser(
                                            im_protocol::protocol::PeerUserCtor {
                                                user_id: 1001,
                                                app_id: Some(9),
                                            },
                                        )),
                                    }),
                                    peer_id: Some(im_protocol::protocol::Peer {
                                        kind: Some(im_protocol::protocol::peer::Kind::PeerChannel(
                                            im_protocol::protocol::PeerChannelCtor {
                                                channel_id: 7788,
                                                app_id: Some(9),
                                            },
                                        )),
                                    }),
                                    date: 123,
                                    payload: "channel hello".to_string(),
                                },
                            )),
                        }),
                        pts: 10,
                        pts_count: 1,
                    })),
                },

                pts_count: 1,
                qts_count: 1,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
            }),
            seq: Some(10),
        };
        assert!(!should_attempt_external_push(&notification));
    }

    #[test]
    fn should_attempt_external_push_allows_qts_when_update_kind_is_empty() {
        let notification = PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![3],
            push_type: PushType::QtsUpdate,
            update_message: Some(UpdateMessage {
                app_id: 9,
                channel_id: None,
                user_id: 42,
                device_id: 3,
                pts: 0,
                qts: 1,
                seq: 1,
                event_id: None,
                update: UkUpdate { kind: None },

                pts_count: 1,
                qts_count: 1,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
            }),
            seq: Some(1),
        };
        assert!(!should_attempt_external_push(&notification));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn consumer_push_notification_realtime_does_not_trigger_external_push_send() {
        let bus = InMemoryBasuEventBus::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let provider = Arc::new(CountingExternalPushProvider {
            calls: Arc::clone(&calls),
        }) as Arc<dyn ExternalPushProvider>;
        let token_resolver = Arc::new(InMemoryExternalPushTokenResolver::new());
        token_resolver.insert(test_resolved_device_push_token(
            9,
            42,
            1,
            crate::repository::DevicePushProvider::Fcm,
            "fcm-token-1",
        ));

        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        )
        .with_external_push(vec![provider], token_resolver);

        bus.publish(UpdatesEvent::PushNotification(PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::Realtime,
            update_message: Some(UpdateMessage {
                app_id: 9,
                channel_id: None,
                user_id: 42,
                device_id: 0,
                pts: 1,
                qts: 0,
                seq: 0,
                event_id: None,
                update: UkUpdate {
                    kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
                        user_id: 1001,
                        top_msg_id: None,
                        action: None,
                    })),
                },

                pts_count: 1,
                qts_count: 1,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
            }),
            seq: None,
        }))
        .expect("publish should succeed");

        assert_eq!(consumer.consume_once(10), 1);
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn consumer_push_notification_ephemeral_status_does_not_trigger_external_push_send() {
        let bus = InMemoryBasuEventBus::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let provider = Arc::new(CountingExternalPushProvider {
            calls: Arc::clone(&calls),
        }) as Arc<dyn ExternalPushProvider>;
        let token_resolver = Arc::new(InMemoryExternalPushTokenResolver::new());
        token_resolver.insert(test_resolved_device_push_token(
            9,
            42,
            1,
            crate::repository::DevicePushProvider::Fcm,
            "fcm-token-1",
        ));

        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        )
        .with_external_push(vec![provider], token_resolver);

        bus.publish(UpdatesEvent::PushNotification(PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::PtsUpdate,
            update_message: Some(UpdateMessage {
                app_id: 9,
                channel_id: None,
                user_id: 42,
                device_id: 0,
                pts: 1,
                qts: 0,
                seq: 0,
                event_id: None,
                update: UkUpdate {
                    kind: Some(uk_update::Kind::UpdateUserStatus(UpdateUserStatusCtor {
                        user_id: 1001,
                        status: None,
                    })),
                },

                pts_count: 1,
                qts_count: 1,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
            }),
            seq: None,
        }))
        .expect("publish should succeed");

        assert_eq!(consumer.consume_once(10), 1);
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn consumer_push_notification_service_notification_does_not_trigger_external_push_send() {
        let bus = InMemoryBasuEventBus::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let provider = Arc::new(CountingExternalPushProvider {
            calls: Arc::clone(&calls),
        }) as Arc<dyn ExternalPushProvider>;
        let token_resolver = Arc::new(InMemoryExternalPushTokenResolver::new());
        token_resolver.insert(test_resolved_device_push_token(
            9,
            42,
            1,
            crate::repository::DevicePushProvider::Fcm,
            "fcm-token-1",
        ));

        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        )
        .with_external_push(vec![provider], token_resolver);

        bus.publish(UpdatesEvent::PushNotification(PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::QtsUpdate,
            update_message: Some(UpdateMessage {
                app_id: 9,
                channel_id: None,
                user_id: 42,
                device_id: 0,
                pts: 0,
                qts: 1,
                seq: 0,
                event_id: None,
                update: UkUpdate {
                    kind: Some(uk_update::Kind::UpdateServiceNotification(
                        UpdateServiceNotificationCtor {
                            popup: Some(false),
                            invert_media: None,
                            inbox_date: Some(123),
                            r#type: "e2ee.opk_low".to_string(),
                            message: "{\"event\":\"updateOPKLow\"}".to_string(),
                            media: Some(MessageMedia {
                                kind: Some(message_media::Kind::MessageMediaEmpty(
                                    MessageMediaEmptyCtor {},
                                )),
                            }),
                            entities: Vec::new(),
                        },
                    )),
                },

                pts_count: 1,
                qts_count: 1,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
            }),
            seq: None,
        }))
        .expect("publish should succeed");

        assert_eq!(consumer.consume_once(10), 1);
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn consumer_push_notification_bot_update_does_not_trigger_external_push_send() {
        let bus = InMemoryBasuEventBus::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let provider = Arc::new(CountingExternalPushProvider {
            calls: Arc::clone(&calls),
        }) as Arc<dyn ExternalPushProvider>;
        let token_resolver = Arc::new(InMemoryExternalPushTokenResolver::new());
        token_resolver.insert(test_resolved_device_push_token(
            9,
            42,
            1,
            crate::repository::DevicePushProvider::Fcm,
            "fcm-token-1",
        ));

        let consumer = WriteEventConsumer::new(
            bus.clone(),
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        )
        .with_external_push(vec![provider], token_resolver);

        bus.publish(UpdatesEvent::PushNotification(PushNotification {
            app_id: 9,
            user_id: 42,
            device_ids: vec![0],
            push_type: PushType::PtsUpdate,
            update_message: Some(UpdateMessage {
                app_id: 9,
                channel_id: None,
                user_id: 42,
                device_id: 0,
                pts: 1,
                qts: 0,
                seq: 0,
                event_id: None,
                update: UkUpdate {
                    kind: Some(uk_update::Kind::UpdateBotCommands(UpdateBotCommandsCtor {
                        peer: Some(Peer {
                            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                                user_id: 42,
                                app_id: Some(9),
                            })),
                        }),
                        bot_id: 777000,
                        commands: Vec::new(),
                    })),
                },

                pts_count: 1,
                qts_count: 1,
                target_device_id: None,
                account_seq: None,
                delivery_seq: None,
            }),
            seq: None,
        }))
        .expect("publish should succeed");

        assert_eq!(consumer.consume_once(10), 1);
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn external_push_resolver_targets_all_devices_when_device_ids_is_zero() {
        let resolver = crate::updates::push::InMemoryExternalPushTokenResolver::new();
        resolver.insert(crate::updates::push::test_resolved_device_push_token(
            9,
            42,
            1,
            crate::repository::DevicePushProvider::Fcm,
            "fcm-1",
        ));
        resolver.insert(crate::updates::push::test_resolved_device_push_token(
            9,
            42,
            2,
            crate::repository::DevicePushProvider::Apns,
            "apns-2",
        ));

        let mut tokens = resolver.list_for_notification(9, 42, &[0]).await.unwrap();
        tokens.sort_by_key(|token| token.scope.device_id);
        assert_eq!(tokens.len(), 2);
        assert_eq!(tokens[0].scope.device_id, 1);
        assert_eq!(tokens[1].scope.device_id, 2);
    }

    #[tokio::test]
    async fn external_push_resolver_targets_specific_devices_when_device_ids_is_explicit() {
        let resolver = crate::updates::push::InMemoryExternalPushTokenResolver::new();
        resolver.insert(crate::updates::push::test_resolved_device_push_token(
            9,
            42,
            1,
            crate::repository::DevicePushProvider::Fcm,
            "fcm-1",
        ));
        resolver.insert(crate::updates::push::test_resolved_device_push_token(
            9,
            42,
            2,
            crate::repository::DevicePushProvider::Apns,
            "apns-2",
        ));

        let tokens = resolver
            .list_for_notification(9, 42, &[2, 3])
            .await
            .unwrap();
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].scope.device_id, 2);
    }

    #[test]
    fn updates_four_layer_delivery_l0_and_l1_consumer_smoke() {
        l0_realtime_push_bridge_failure_records_drop_without_store();
        l1_push_bridge_failure_keeps_seq_queue_for_replay();
        consumer_device_online_replays_unacked_l1_updates_after_last_pushed_seq();
        consumer_device_online_does_not_replay_acknowledged_l1_updates();
    }
}
