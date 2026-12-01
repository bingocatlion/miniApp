#![cfg(feature = "mq-nats")]

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use actix_web::body::to_bytes;
use actix_web::dev::Service;
use actix_web::{test, web, App, HttpMessage};
#[cfg(feature = "mq-nats")]
use actix_web::{Error as ActixError, HttpRequest, HttpResponse};
#[cfg(feature = "mq-nats")]
use actix_web_actors::ws;
use async_trait::async_trait;
#[cfg(feature = "mq-nats")]
use awc::ws::{Frame as WsFrame, Message as WsMessage};
use casbin::{CoreApi, MgmtApi};
use chrono::Utc;
use futures_util::stream;
#[cfg(feature = "mq-nats")]
use futures_util::{SinkExt, StreamExt};
use im_protocol::protocol::{
    updates_difference, ApiMethodId, UkUpdate, UpdatesDifference, UpdatesGetDifferenceRequest,
    UpdatesGetDifferenceResponse,
};
use im_protocol::server::{
    DeviceContext, DeviceRecord, InMemoryServerStorage, MessageServer, RpcHandler, ServerConfig,
    ServerStorage,
};
#[cfg(feature = "mq-nats")]
use im_protocol::transport::Connection;
use im_protocol::RpcContext;
use jsonwebtoken::{encode, EncodingKey, Header};
use mp_server::i18n::I18n;
#[cfg(feature = "mq-nats")]
use mp_server::messaging::connection_adapter::{ConnectionAdapterConfig, WsConnectionHandler};
#[cfg(feature = "mq-nats")]
use mp_server::messaging::connection_manager::ConnectionManager;
use mp_server::messaging::protocol_server::{ProtocolServer, ProtocolServerConfig};
use mp_server::messaging::protocol_storage::SharedServerStorage;
use mp_server::messaging::push_bridge::ConnectionManagerPushBridge;
use mp_server::messaging::update_state::UpdateStateManager;
use mp_server::messaging::updates_handlers::UpdatesGetDifferenceHandler;
use mp_server::middleware::{
    tenant_status, AuthMiddleware, AuthenticatedUser, TenantContext, TenantIsolationMiddleware,
    SYSTEM_ADMIN_TENANT_ID,
};
use mp_server::monitoring::SystemMetrics;
#[cfg(feature = "mq-nats")]
use mp_server::mq::NatsAdapter;
use mp_server::mq::{
    HealthCheck, HealthStatus, Message, MessageQueueAdapter, MessageStream, MqBackend, MqConfig,
    MqError, MqResult, NatsConfig, Offset, PartitionInfo, ReceivedMessage, TopicManager,
};
use mp_server::updates::backends::memory::{
    MemoryChannelMessageStore, MemoryCleanupTaskStore, MemoryDeliveryMsgIdMapStore,
    MemoryDevicePushProgress, MemoryEventDedupStore, MemoryPtsCounter, MemoryPtsMessageStore,
    MemoryQtsCounter, MemoryQtsMessageStore, MemorySeqCounter, MemorySeqQueueStore,
};
use mp_server::updates::backends::{UpdatesEventBusRuntime, UpdatesTraitBundle};
use mp_server::updates::backlog::MqBacklogSnapshot;
use mp_server::updates::config::{UpdatesConfig, UpdatesStorageBackend};
use mp_server::updates::event_bus::consumer::WriteEventConsumer;
use mp_server::updates::event_bus::mq_adapter::{MqEventConsumerAdapter, MqEventProducerAdapter};
use mp_server::updates::manager::UpdatesManager;
use mp_server::updates::traits::cleanup::CleanupTaskStore;
use mp_server::updates::traits::counters::{
    AccountSeqCounter, DeliverySeqCounter, PtsCounter, QtsCounter, SeqCounter,
};
use mp_server::updates::traits::delivery_msg_id_map::DeliveryMsgIdMapStore;
use mp_server::updates::traits::event_bus::{UpdatesEventConsumer, UpdatesEventProducer};
use mp_server::updates::traits::event_dedup::EventDedupStore;
use mp_server::updates::traits::message_stores::{
    ChannelMessageStore, PtsMessageStore, QtsMessageStore,
};
use mp_server::updates::traits::push_delivery::PushDeliveryBridge;
use mp_server::updates::traits::push_progress::DevicePushProgress;
use mp_server::updates::traits::seq_queue::SeqQueueStore;
use mp_server::updates::types::{PushNotification, UpdatePartitionKey, UpdatesEvent};
use prost::Message as ProstMessage;
use serde_json::Value;
use uuid::Uuid;

use mp_server::repository::{
    AuthRefreshSessionEntity, AuthRefreshSessionFilter, AuthRefreshSessionRepository,
    AuthSessionScope, AuthorizationPolicyEntity, AuthorizationPolicyScope,
    NewAuthRefreshSessionEntity, NewTenantEntity, PagedResult, Pagination, RepositoryError,
    TenantEntity, TenantFilter, TenantRepository, UpdateTenantEntity,
};
use mp_server::services::AuthService;
use mp_server::services::TenantService;

const TOPIC: &str = "updates.shared-mq-two-node";
const APP_ID: i64 = 9;
const USER_ID: i64 = 42;
const DEVICE_ID: i64 = 3;

fn prometheus_backlog_labels(snapshot: &MqBacklogSnapshot) -> String {
    fn escape_label(value: &str) -> String {
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
    }

    format!(
        "backend=\"{}\",topic=\"{}\",consumer_group=\"{}\"",
        escape_label(snapshot.backend),
        escape_label(&snapshot.topic),
        escape_label(snapshot.consumer_group.as_deref().unwrap_or(""))
    )
}

async fn assert_backlog_snapshot_reaches_admin_json_and_prometheus(
    snapshot: &MqBacklogSnapshot,
    metrics: &SystemMetrics,
) {
    assert!(snapshot.supported);
    let backlog = snapshot
        .backlog
        .expect("real broker snapshot should expose proven backlog");
    let lag = snapshot
        .lag
        .expect("real broker snapshot should expose proven lag");
    let message_count = snapshot
        .message_count
        .expect("real broker snapshot should expose diagnostic message_count");

    let admin_json = serde_json::to_value(
        mp_server::api::admin::AdminUpdatesMqBacklogDiagnostic::from(snapshot.clone()),
    )
    .expect("admin MQ backlog diagnostic should serialize to JSON");
    assert_eq!(admin_json["backend"], serde_json::json!(snapshot.backend));
    assert_eq!(admin_json["topic"], serde_json::json!(snapshot.topic));
    assert_eq!(
        admin_json["consumer_group"],
        serde_json::json!(snapshot.consumer_group)
    );
    assert_eq!(admin_json["supported"], serde_json::json!(true));
    assert_eq!(admin_json["backlog"], serde_json::json!(backlog));
    assert_eq!(admin_json["lag"], serde_json::json!(lag));
    assert_eq!(
        admin_json["message_count"],
        serde_json::json!(message_count)
    );
    assert_eq!(
        admin_json["partitions"][0]["partition_id"],
        serde_json::json!(snapshot.partitions[0].partition_id)
    );
    assert_eq!(
        admin_json["partitions"][0]["lag"],
        serde_json::json!(snapshot.partitions[0].lag)
    );

    metrics.set_updates_backlog_snapshot(snapshot.clone());
    let response = metrics.metrics_endpoint().await;
    assert!(response.status().is_success());
    let body = to_bytes(response.into_body())
        .await
        .expect("prometheus body should be readable");
    let text = std::str::from_utf8(&body).expect("prometheus body should be utf8");
    let labels = prometheus_backlog_labels(snapshot);
    assert!(text.contains(&format!("updates_backlog_current {backlog}")));
    assert!(text.contains(&format!("updates_backlog_snapshot_supported{{{labels}}} 1")));
    assert!(text.contains(&format!(
        "updates_backlog_snapshot_message_count{{{labels}}} {message_count}"
    )));
    assert!(text.contains(&format!(
        "updates_backlog_snapshot_current{{{labels}}} {backlog}"
    )));
    assert!(text.contains(&format!("updates_backlog_snapshot_lag{{{labels}}} {lag}")));
    assert!(text.contains(&format!(
        "updates_backlog_snapshot_sampled_at_ms{{{labels}}} {}",
        snapshot.sampled_at_ms
    )));
}

fn i18n_data() -> web::Data<I18n> {
    let locales_dir = format!("{}/locales", env!("CARGO_MANIFEST_DIR"));
    let i18n = I18n::new(&locales_dir).expect("i18n should load locale files");
    web::Data::new(i18n)
}

fn system_admin_ctx() -> TenantContext {
    TenantContext {
        tenant_id: Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).expect("valid admin tenant id"),
        tenant_domain: "system".to_string(),
        tenant_status: tenant_status::ACTIVE.to_string(),
        is_system_admin: true,
    }
}

#[derive(Clone)]
struct StaticTenantRepository {
    tenant: TenantEntity,
}

#[async_trait]
impl TenantRepository for StaticTenantRepository {
    async fn find_by_id(&self, id: Uuid) -> Result<Option<TenantEntity>, RepositoryError> {
        Ok((self.tenant.id == id).then(|| self.tenant.clone()))
    }

    async fn find_by_domain(&self, domain: &str) -> Result<Option<TenantEntity>, RepositoryError> {
        Ok((self.tenant.domain == domain).then(|| self.tenant.clone()))
    }

    async fn create(&self, _tenant: NewTenantEntity) -> Result<TenantEntity, RepositoryError> {
        Err(RepositoryError::Validation(
            "static tenant repository is read-only".to_string(),
        ))
    }

    async fn update(
        &self,
        _id: Uuid,
        _update: UpdateTenantEntity,
    ) -> Result<TenantEntity, RepositoryError> {
        Err(RepositoryError::Validation(
            "static tenant repository is read-only".to_string(),
        ))
    }

    async fn delete(&self, _id: Uuid) -> Result<(), RepositoryError> {
        Err(RepositoryError::Validation(
            "static tenant repository is read-only".to_string(),
        ))
    }

    async fn list(
        &self,
        _filter: TenantFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<TenantEntity>, RepositoryError> {
        Ok(PagedResult::new(vec![self.tenant.clone()], 1, &pagination))
    }
}

fn active_test_tenant(tenant_id: Uuid, domain: &str) -> TenantEntity {
    let now = chrono::Utc::now();
    TenantEntity {
        id: tenant_id,
        name: "Admin Updates Test Tenant".to_string(),
        domain: domain.to_string(),
        config: None,
        status: Some(tenant_status::ACTIVE.to_string()),
        created_at: now,
        updated_at: now,
    }
}

async fn allow_admin_updates_diagnostic_enforcer(
    user_id: i64,
    tenant_id: Uuid,
) -> Arc<tokio::sync::RwLock<casbin::Enforcer>> {
    allow_admin_updates_diagnostic_enforcer_for_domain(user_id, tenant_id.to_string()).await
}

async fn allow_admin_updates_diagnostic_enforcer_for_domain(
    user_id: i64,
    domain: String,
) -> Arc<tokio::sync::RwLock<casbin::Enforcer>> {
    let model = casbin::DefaultModel::from_str(
        r#"
        [request_definition]
        r = sub, dom, obj, act

        [policy_definition]
        p = sub, dom, obj, act

        [policy_effect]
        e = some(where (p.eft == allow))

        [matchers]
        m = r.sub == p.sub && r.dom == p.dom && keyMatch2(r.obj, p.obj) && (r.act == p.act || p.act == "*")
    "#,
    )
    .await
    .expect("admin diagnostics permission model should build");

    let mut enforcer = casbin::Enforcer::new(model, casbin::MemoryAdapter::default())
        .await
        .expect("admin diagnostics enforcer should build");
    enforcer
        .add_policy(vec![
            user_id.to_string(),
            domain,
            "/api/v1/admin/protocol/updates".to_string(),
            "read".to_string(),
        ])
        .await
        .expect("admin diagnostics policy should be installed");

    Arc::new(tokio::sync::RwLock::new(enforcer))
}

#[actix_rt::test]
async fn admin_updates_route_accepts_jwt_through_auth_and_tenant_middleware() {
    let _jwt_secret = EnvVarGuard::set("JWT_SECRET", Some("default-secret"));
    let user_id = 1002_i64;
    let tenant_id = Uuid::parse_str("00000000-0000-0000-0000-000000000123")
        .expect("test tenant id should be valid");
    let tenant_domain = "tenant-admin-updates-test";
    let scope = AuthSessionScope {
        tenant_id,
        user_id,
        app_id: 1,
        device_id: 1,
        protocol_session_id: 1,
        auth_session_id: Uuid::new_v4(),
    };
    let auth_service = Arc::new(AuthService::new().with_refresh_session_repository(Arc::new(
        ExactActiveRefreshSessionRepository {
            active_scope: scope.clone(),
        },
    )));
    let token = build_test_access_token(&scope);
    let tenant_service = Arc::new(TenantService::new(Arc::new(StaticTenantRepository {
        tenant: active_test_tenant(tenant_id, tenant_domain),
    })));
    let enforcer =
        allow_admin_updates_diagnostic_enforcer_for_domain(user_id, tenant_domain.to_string())
            .await;
    let updates_manager = Arc::new(UpdatesManager::from_legacy_state(Arc::new(
        UpdateStateManager::new(),
    )));

    let app = test::init_service(
        App::new()
            .app_data(i18n_data())
            .app_data(web::Data::new(enforcer))
            .app_data(web::Data::new(tenant_service))
            .app_data(web::Data::new(updates_manager))
            .wrap(TenantIsolationMiddleware)
            .wrap(AuthMiddleware::new(auth_service))
            .service(mp_server::api::admin::get_admin_updates_diagnostic_state),
    )
    .await;

    let request = test::TestRequest::get()
        .uri("/api/v1/admin/protocol/updates")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .to_request();
    let response = test::call_service(&app, request).await;
    assert!(
        response.status().is_success(),
        "admin updates diagnostic route should accept JWT through auth and tenant middleware, got {}",
        response.status()
    );
    let body: Value = test::read_body_json(response).await;
    assert_eq!(
        body["code"].as_i64(),
        Some(0),
        "unexpected response: {body}"
    );
    assert_eq!(body.pointer("/data/backend/mq_backlog"), Some(&Value::Null));
    assert_eq!(
        body.pointer("/data/backend/memory_storage_instantiated")
            .and_then(Value::as_bool),
        Some(false),
        "legacy-state UpdatesManager should be reported without instantiated memory storage"
    );
}

async fn assert_backlog_snapshot_reaches_authenticated_admin_route(
    updates_manager: Arc<UpdatesManager>,
    expected: &MqBacklogSnapshot,
) {
    let user_id = 1001_i64;
    let tenant_id = Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).expect("valid admin tenant id");
    let auth_user = AuthenticatedUser { user_id, tenant_id };
    let tenant_ctx = system_admin_ctx();
    let enforcer = allow_admin_updates_diagnostic_enforcer(user_id, tenant_id).await;

    let app = test::init_service(
        App::new()
            .app_data(i18n_data())
            .app_data(web::Data::new(enforcer))
            .app_data(web::Data::new(updates_manager))
            .wrap_fn(move |req, srv| {
                req.extensions_mut().insert(auth_user.clone());
                req.extensions_mut().insert(tenant_ctx.clone());
                srv.call(req)
            })
            .service(mp_server::api::admin::get_admin_updates_diagnostic_state),
    )
    .await;

    let request = test::TestRequest::get()
        .uri("/api/v1/admin/protocol/updates")
        .to_request();
    let response = test::call_service(&app, request).await;
    assert!(
        response.status().is_success(),
        "admin updates diagnostic route should return 2xx, got {}",
        response.status()
    );
    let body: Value = test::read_body_json(response).await;
    assert_eq!(
        body["code"].as_i64(),
        Some(0),
        "unexpected response: {body}"
    );
    let mq_backlog = body
        .pointer("/data/backend/mq_backlog")
        .expect("authenticated admin route should include mq_backlog");

    assert_eq!(mq_backlog["backend"], serde_json::json!(expected.backend));
    assert_eq!(mq_backlog["topic"], serde_json::json!(expected.topic));
    assert_eq!(
        mq_backlog["consumer_group"],
        serde_json::json!(expected.consumer_group)
    );
    assert_eq!(mq_backlog["supported"], serde_json::json!(true));
    assert_eq!(mq_backlog["backlog"], serde_json::json!(expected.backlog));
    assert_eq!(mq_backlog["lag"], serde_json::json!(expected.lag));
    assert_eq!(
        mq_backlog["message_count"],
        serde_json::json!(expected.message_count)
    );
    assert_eq!(
        mq_backlog["partitions"][0]["partition_id"],
        serde_json::json!(expected.partitions[0].partition_id)
    );
    assert_eq!(
        mq_backlog["partitions"][0]["lag"],
        serde_json::json!(expected.partitions[0].lag)
    );
}

struct EnvVarGuard {
    key: String,
    old: Option<String>,
}

impl EnvVarGuard {
    fn set(key: &str, value: Option<&str>) -> Self {
        let old = std::env::var(key).ok();
        match value {
            Some(value) => unsafe {
                std::env::set_var(key, value);
            },
            None => unsafe {
                std::env::remove_var(key);
            },
        }
        Self {
            key: key.to_string(),
            old,
        }
    }
}

impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        match self.old.as_deref() {
            Some(value) => unsafe {
                std::env::set_var(&self.key, value);
            },
            None => unsafe {
                std::env::remove_var(&self.key);
            },
        }
    }
}

#[derive(Default)]
struct SharedMockMqAdapter {
    connected: AtomicBool,
    topics: Mutex<HashSet<String>>,
    sent: Mutex<Vec<(String, Message)>>,
}

#[async_trait]
impl HealthCheck for SharedMockMqAdapter {
    async fn check_health(&self) -> MqResult<HealthStatus> {
        Ok(HealthStatus::healthy())
    }
}

#[async_trait]
impl TopicManager for SharedMockMqAdapter {
    async fn create_topic(&self, name: &str, _partitions: u32, _replicas: u32) -> MqResult<()> {
        self.topics
            .lock()
            .expect("topics mutex should not be poisoned")
            .insert(name.to_string());
        Ok(())
    }

    async fn delete_topic(&self, name: &str) -> MqResult<()> {
        self.topics
            .lock()
            .expect("topics mutex should not be poisoned")
            .remove(name);
        Ok(())
    }

    async fn list_topics(&self) -> MqResult<Vec<String>> {
        Ok(self
            .topics
            .lock()
            .expect("topics mutex should not be poisoned")
            .iter()
            .cloned()
            .collect())
    }

    async fn topic_exists(&self, name: &str) -> MqResult<bool> {
        Ok(self
            .topics
            .lock()
            .expect("topics mutex should not be poisoned")
            .contains(name))
    }

    async fn get_partition_info(&self, topic: &str) -> MqResult<Vec<PartitionInfo>> {
        let sent_count = self
            .sent
            .lock()
            .expect("sent mutex should not be poisoned")
            .iter()
            .filter(|(sent_topic, _)| sent_topic == topic)
            .count();
        Ok(vec![PartitionInfo {
            id: 0,
            leader: None,
            replicas: Vec::new(),
            in_sync_replicas: Vec::new(),
            beginning_offset: Offset::new(0),
            end_offset: Offset::new(sent_count as u64),
        }])
    }
}

#[async_trait]
impl MessageQueueAdapter for SharedMockMqAdapter {
    async fn connect(&mut self) -> MqResult<()> {
        self.connected.store(true, Ordering::Relaxed);
        Ok(())
    }

    async fn disconnect(&mut self) -> MqResult<()> {
        self.connected.store(false, Ordering::Relaxed);
        Ok(())
    }

    async fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    async fn send_message(&self, topic: &str, message: Message) -> MqResult<Offset> {
        if !self.topic_exists(topic).await? {
            return Err(MqError::topic_error(format!("topic not found: {topic}")));
        }
        let mut sent = self.sent.lock().expect("sent mutex should not be poisoned");
        let offset = Offset::new(sent.len() as u64);
        sent.push((topic.to_string(), message));
        Ok(offset)
    }

    async fn send_messages_batch(
        &self,
        topic: &str,
        messages: Vec<Message>,
    ) -> MqResult<Vec<Offset>> {
        let mut offsets = Vec::with_capacity(messages.len());
        for message in messages {
            offsets.push(self.send_message(topic, message).await?);
        }
        Ok(offsets)
    }

    async fn subscribe(&self, topic: &str) -> MqResult<MessageStream> {
        if !self.topic_exists(topic).await? {
            return Err(MqError::topic_error(format!("topic not found: {topic}")));
        }
        let messages = self
            .sent
            .lock()
            .expect("sent mutex should not be poisoned")
            .iter()
            .filter(|(sent_topic, _)| sent_topic == topic)
            .enumerate()
            .map(|(idx, (_, message))| {
                Ok(ReceivedMessage::new(
                    message.clone(),
                    topic.to_string(),
                    Some(0),
                    Offset::new(idx as u64),
                ))
            })
            .collect::<Vec<_>>();
        Ok(Box::pin(stream::iter(messages)))
    }

    fn backend_name(&self) -> &'static str {
        "shared-mock"
    }
}

#[derive(Default)]
struct RecordingPushBridge {
    delivered: AtomicUsize,
    notifications: Mutex<Vec<PushNotification>>,
}

impl RecordingPushBridge {
    fn delivered_count(&self) -> usize {
        self.delivered.load(Ordering::Relaxed)
    }

    fn notifications(&self) -> Vec<PushNotification> {
        self.notifications
            .lock()
            .expect("notifications mutex should not be poisoned")
            .clone()
    }
}

impl PushDeliveryBridge for RecordingPushBridge {
    fn deliver_push(&self, notification: &PushNotification) -> Result<(), String> {
        self.delivered.fetch_add(1, Ordering::Relaxed);
        self.notifications
            .lock()
            .expect("notifications mutex should not be poisoned")
            .push(notification.clone());
        Ok(())
    }
}

#[derive(Clone)]
struct RecordingConnection {
    connection_id: String,
    sent_count: Arc<AtomicUsize>,
}

impl RecordingConnection {
    fn new(device_id: i64, sent_count: Arc<AtomicUsize>) -> Self {
        Self {
            connection_id: format!("shared-mq-final-mile-device-{device_id}"),
            sent_count,
        }
    }
}

/// Test capture sink: records serialized wire2 messages.
impl im_protocol::server::SecureSink for RecordingConnection {}

#[async_trait]
impl Connection for RecordingConnection {
    async fn send(&mut self, _data: &[u8]) -> im_protocol::ProtocolResult<()> {
        self.sent_count.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    async fn receive(&mut self) -> im_protocol::ProtocolResult<Vec<u8>> {
        Ok(Vec::new())
    }

    async fn close(&mut self) -> im_protocol::ProtocolResult<()> {
        Ok(())
    }

    fn is_connected(&self) -> bool {
        true
    }

    fn connection_id(&self) -> String {
        self.connection_id.clone()
    }

    fn remote_addr(&self) -> Option<String> {
        Some("127.0.0.1:19190".to_string())
    }
}

struct VecEventConsumer {
    events: Mutex<Option<Vec<UpdatesEvent>>>,
}

impl VecEventConsumer {
    fn new(events: Vec<UpdatesEvent>) -> Self {
        Self {
            events: Mutex::new(Some(events)),
        }
    }
}

impl UpdatesEventConsumer for VecEventConsumer {
    fn poll_batch(
        &self,
        _limit: usize,
    ) -> Result<Vec<UpdatesEvent>, mp_server::updates::types::UpdatesStorageError> {
        Ok(self
            .events
            .lock()
            .expect("vec events mutex should not be poisoned")
            .take()
            .unwrap_or_default())
    }
}

fn difference_request_from_zero() -> UpdatesGetDifferenceRequest {
    UpdatesGetDifferenceRequest {
        pts: 0,
        pts_limit: None,
        pts_total_limit: None,
        date: 0,
        qts: 0,
        qts_limit: None,
        ..Default::default()
    }
}

fn rpc_context() -> RpcContext {
    RpcContext::builder()
        .connection_id("updates-shared-mq-two-node-test".to_string())
        .session_id(1)
        .device_id(DEVICE_ID)
        .user_id(Some(USER_ID))
        .app_id(Some(APP_ID))
        .request_id(1)
        .method_id(ApiMethodId::ApiUpdatesGetdifference as i32)
        .build()
}

fn decode_difference(bytes: Vec<u8>) -> UpdatesDifference {
    UpdatesGetDifferenceResponse::decode(bytes.as_slice())
        .expect("difference response should decode")
        .result
        .expect("difference response should include result")
}

fn assert_difference_update_count(difference: UpdatesDifference, expected: usize) {
    let actual = match difference.kind {
        Some(updates_difference::Kind::UpdatesDifference(value)) => value.other_updates.len(),
        Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => value.other_updates.len(),
        Some(updates_difference::Kind::UpdatesDifferenceEmpty(_)) => 0,
        other => panic!("unexpected difference kind: {other:?}"),
    };
    assert_eq!(actual, expected);
}

fn test_message_server() -> (
    Arc<tokio::sync::RwLock<MessageServer<SharedServerStorage>>>,
    Arc<SharedServerStorage>,
) {
    let storage = Arc::new(SharedServerStorage::new(Arc::new(
        InMemoryServerStorage::new(),
    )));
    let server = MessageServer::new(Arc::clone(&storage), ServerConfig::default());
    (Arc::new(tokio::sync::RwLock::new(server)), storage)
}

async fn register_online_device(
    server: &Arc<tokio::sync::RwLock<MessageServer<SharedServerStorage>>>,
    storage: &Arc<SharedServerStorage>,
    user_id: i64,
    device_id: i64,
    sent_count: Arc<AtomicUsize>,
) {
    register_online_device_in_app(server, storage, APP_ID, user_id, device_id, sent_count).await;
}

/// Registers an authenticated live socket under the requested application.
async fn register_online_device_in_app(
    server: &Arc<tokio::sync::RwLock<MessageServer<SharedServerStorage>>>,
    storage: &Arc<SharedServerStorage>,
    app_id: i64,
    user_id: i64,
    device_id: i64,
    sent_count: Arc<AtomicUsize>,
) {
    storage
        .store_device_record(DeviceRecord {
            device_id,
            symmetric_key: vec![7u8; 32],
            device_info: Some(format!("shared-mq-final-mile-device-{device_id}")),
            user_id: Some(user_id),
            created_at: 0,
            expires_at: i64::MAX,
        })
        .await
        .expect("store device record");

    let mut context =
        DeviceContext::new(device_id, RecordingConnection::new(device_id, sent_count));
    context.app_id = Some(app_id);
    let guard = server.read().await;
    guard.online_registry().register_device(context);
    guard
        .online_registry()
        .update_user_id(device_id, user_id)
        .expect("associate device with user");
    guard
        .online_registry()
        .mark_connection_role(
            &format!("shared-mq-final-mile-device-{device_id}"),
            im_protocol::server::ConnectionRole::Normal,
        )
        .expect("mark shared MQ test device connection as normal");
}

fn shared_memory_trait_bundle() -> UpdatesTraitBundle {
    let legacy_seq_counter = Arc::new(MemorySeqCounter::default());
    let account_seq_counter = Arc::new(MemorySeqCounter::default());
    let delivery_seq_counter = Arc::new(MemorySeqCounter::default());
    UpdatesTraitBundle {
        pts_counter: Arc::new(MemoryPtsCounter::default()) as Arc<dyn PtsCounter>,
        seq_counter: legacy_seq_counter as Arc<dyn SeqCounter>,
        account_seq_counter: account_seq_counter as Arc<dyn AccountSeqCounter>,
        delivery_seq_counter: delivery_seq_counter as Arc<dyn DeliverySeqCounter>,
        qts_counter: Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        pts_message_store: Arc::new(MemoryPtsMessageStore::default()) as Arc<dyn PtsMessageStore>,
        qts_message_store: Arc::new(MemoryQtsMessageStore::default()) as Arc<dyn QtsMessageStore>,
        channel_message_store: Arc::new(MemoryChannelMessageStore::default())
            as Arc<dyn ChannelMessageStore>,
        seq_queue_store: Arc::new(MemorySeqQueueStore::default()) as Arc<dyn SeqQueueStore>,
        cleanup_task_store: Arc::new(MemoryCleanupTaskStore::default())
            as Arc<dyn CleanupTaskStore>,
        device_push_progress: Arc::new(MemoryDevicePushProgress::default())
            as Arc<dyn DevicePushProgress>,
        delivery_msg_id_map_store: Arc::new(MemoryDeliveryMsgIdMapStore::default())
            as Arc<dyn DeliveryMsgIdMapStore>,
        event_dedup_store: Arc::new(MemoryEventDedupStore::default()) as Arc<dyn EventDedupStore>,
        external_push_failure_store: Some(Arc::new(
            mp_server::updates::push::external_push_failure_store::InMemoryExternalPushFailureStore::new(2000),
        )
            as Arc<
                dyn mp_server::updates::push::external_push_failure_store::ExternalPushFailureStore,
            >),
    }
}

fn shared_backend_node_manager(shared_backend: UpdatesTraitBundle) -> Arc<UpdatesManager> {
    Arc::new(UpdatesManager::with_shared_backend(
        Arc::new(UpdateStateManager::new()),
        UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            async_write_enabled: true,
            ..UpdatesConfig::default()
        },
        shared_backend,
    ))
}

#[cfg(feature = "mq-nats")]
#[derive(Clone)]
struct WsAuthFixture {
    tenant_id: Uuid,
    app_id: i64,
    user_id: i64,
    device_id: i64,
    session_id: i64,
    auth_session_id: Uuid,
}

#[cfg(feature = "mq-nats")]
impl WsAuthFixture {
    fn new(user_id: i64, device_id: i64, session_id: i64) -> Self {
        Self {
            tenant_id: Uuid::new_v4(),
            app_id: 1,
            user_id,
            device_id,
            session_id,
            auth_session_id: Uuid::new_v4(),
        }
    }

    fn scope(&self) -> AuthSessionScope {
        AuthSessionScope {
            tenant_id: self.tenant_id,
            app_id: self.app_id,
            user_id: self.user_id,
            device_id: self.device_id,
            protocol_session_id: self.session_id,
            auth_session_id: self.auth_session_id,
        }
    }
}

#[cfg(feature = "mq-nats")]
struct ExactActiveRefreshSessionRepository {
    active_scope: AuthSessionScope,
}

#[cfg(feature = "mq-nats")]
#[async_trait]
impl AuthRefreshSessionRepository for ExactActiveRefreshSessionRepository {
    async fn upsert(
        &self,
        _session: NewAuthRefreshSessionEntity,
    ) -> Result<AuthRefreshSessionEntity, RepositoryError> {
        Err(RepositoryError::Validation(
            "test authorization repository is read-only".to_string(),
        ))
    }

    async fn touch(&self, _token_hash: &str) -> Result<bool, RepositoryError> {
        Ok(false)
    }

    async fn revoke_by_hash(&self, _token_hash: &str) -> Result<bool, RepositoryError> {
        Ok(false)
    }

    async fn revoke_for_user(&self, _user_id: i64) -> Result<usize, RepositoryError> {
        Ok(0)
    }

    async fn find_active_by_scope(
        &self,
        scope: &AuthSessionScope,
    ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
        Ok(
            (scope == &self.active_scope).then(|| AuthRefreshSessionEntity {
                tenant_id: scope.tenant_id,
                app_id: scope.app_id,
                user_id: scope.user_id,
                device_id: scope.device_id,
                protocol_session_id: scope.protocol_session_id,
                auth_session_id: scope.auth_session_id,
                token_hash: "test-active-session".to_string(),
                token_prefix: "test-active".to_string(),
                user_agent: None,
                platform_id: None,
                ip: None,
                created_at: Utc::now(),
                last_seen_at: Utc::now(),
                expires_at: Utc::now() + chrono::Duration::hours(1),
                revoked_at: None,
            }),
        )
    }

    async fn validate_active(&self, scope: &AuthSessionScope) -> Result<bool, RepositoryError> {
        Ok(scope == &self.active_scope)
    }

    async fn revoke_current_session(
        &self,
        _scope: &AuthSessionScope,
        _reason: &str,
    ) -> Result<bool, RepositoryError> {
        Ok(false)
    }

    async fn get_by_token_prefix(
        &self,
        _token_prefix: &str,
    ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
        Ok(None)
    }

    async fn list(
        &self,
        _filter: AuthRefreshSessionFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<AuthRefreshSessionEntity>, RepositoryError> {
        Ok(PagedResult::new(Vec::new(), 0, &pagination))
    }
}

#[cfg(feature = "mq-nats")]
/// Signs a token matching the active test session used by HTTP and wire2 authentication.
fn build_test_access_token(scope: &AuthSessionScope) -> String {
    let now = Utc::now().timestamp();
    let claims = mp_server::services::auth::Claims {
        sub: scope.user_id.to_string(),
        tenant_id: scope.tenant_id.to_string(),
        app_id: scope.app_id,
        device_id: scope.device_id,
        protocol_session_id: scope.protocol_session_id,
        auth_session_id: scope.auth_session_id.to_string(),
        exp: now + 3600,
        iat: now,
        token_type: "access".to_string(),
    };

    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(b"default-secret"),
    )
    .expect("failed to build test access token")
}

#[cfg(feature = "mq-nats")]
async fn build_test_message_auth_service_for_ws(
) -> Arc<mp_server::services::message_auth::MessageAuthService> {
    use casbin::CoreApi;

    let enforcer = Arc::new(
        casbin::Enforcer::new(
            casbin::DefaultModel::from_str(
                r#"
                [request_definition]
                r = sub, obj

                [policy_definition]
                p = sub, obj

                [policy_effect]
                e = some(where (p.eft == allow))

                [matchers]
                m = r.sub == p.sub && r.obj == p.obj
            "#,
            )
            .await
            .expect("model should build"),
            casbin::MemoryAdapter::default(),
        )
        .await
        .expect("enforcer should build"),
    );
    Arc::new(mp_server::services::message_auth::MessageAuthService::new(
        enforcer,
    ))
}

#[cfg(feature = "mq-nats")]
#[derive(Clone)]
struct TestWsRouteDeps {
    protocol_server: Arc<ProtocolServer>,
    connection_manager: Arc<ConnectionManager>,
    message_auth_service: Arc<mp_server::services::message_auth::MessageAuthService>,
}

#[cfg(feature = "mq-nats")]
async fn test_ws_route(
    req: HttpRequest,
    stream: web::Payload,
    deps: web::Data<TestWsRouteDeps>,
) -> Result<HttpResponse, ActixError> {
    let handler = WsConnectionHandler::new(
        None,
        ConnectionAdapterConfig::default(),
        Arc::clone(&deps.protocol_server),
        Arc::clone(&deps.connection_manager),
        Arc::clone(&deps.message_auth_service),
    );

    ws::start(handler, &req, stream)
}

#[cfg(feature = "mq-nats")]
async fn start_protocol_ws_test_server(
    protocol_server: Arc<ProtocolServer>,
) -> (actix_test::TestServer, Arc<ConnectionManager>) {
    let connection_manager = Arc::new(ConnectionManager::new());
    let deps = TestWsRouteDeps {
        protocol_server,
        connection_manager: Arc::clone(&connection_manager),
        message_auth_service: build_test_message_auth_service_for_ws().await,
    };
    let srv = actix_test::start(move || {
        App::new()
            .app_data(web::Data::new(deps.clone()))
            .route("/ws", web::get().to(test_ws_route))
    });

    (srv, connection_manager)
}

async fn shared_producer(metrics: Arc<SystemMetrics>) -> MqEventProducerAdapter {
    let adapter = Arc::new(SharedMockMqAdapter::default());
    adapter
        .create_topic(TOPIC, 1, 1)
        .await
        .expect("shared test topic should be created");
    MqEventProducerAdapter::new(adapter, TOPIC).with_metrics(metrics)
}

/// Shares the writer's store with the node's difference reader.
fn node2_write_consumer<C: UpdatesEventConsumer>(
    events: C,
    backend: UpdatesTraitBundle,
    metrics: Arc<SystemMetrics>,
) -> WriteEventConsumer<C> {
    let qts = Arc::clone(&backend.qts_counter);
    WriteEventConsumer::with_backend(events, Arc::new(UpdateStateManager::new()), backend, qts)
        .with_metrics(metrics)
        .with_total_shards(2)
}

#[cfg(feature = "mq-nats")]
async fn nats_jetstream_producer(
    metrics: Arc<SystemMetrics>,
) -> (String, MqConfig, Arc<NatsAdapter>, MqEventProducerAdapter) {
    let endpoint =
        std::env::var("MP_TEST_NATS_URL").unwrap_or_else(|_| "nats://127.0.0.1:4222".to_string());
    let run_id = uuid::Uuid::new_v4().simple().to_string();
    let topic = format!("{TOPIC}.{run_id}");
    let config = MqConfig::builder()
        .backend(MqBackend::Nats)
        .endpoint(endpoint)
        .client_id(format!("mp-updates-shared-mq-test-{run_id}"))
        .nats(NatsConfig {
            subject_prefix: Some(format!("mp.test.{run_id}")),
            use_jetstream: true,
            ..NatsConfig::default()
        })
        .build()
        .expect("NATS test MQ config should be valid");
    let adapter = Arc::new(
        NatsAdapter::new(&config)
            .await
            .expect("NATS broker should be reachable"),
    );
    adapter
        .create_topic(&topic, 1, 1)
        .await
        .expect("NATS JetStream topic should be created");

    (
        topic.clone(),
        config,
        Arc::clone(&adapter),
        MqEventProducerAdapter::new(adapter, topic).with_metrics(metrics),
    )
}

#[cfg(feature = "mq-nats")]
async fn wait_for_nats_backlog_snapshot(
    consumer: &MqEventConsumerAdapter,
    expected_lag: u64,
) -> mp_server::updates::backlog::MqBacklogSnapshot {
    let mut last_snapshot = None;
    for _ in 0..50 {
        let snapshot = consumer
            .backlog_snapshot()
            .await
            .expect("NATS backlog snapshot should be readable");
        if snapshot.supported
            && snapshot.backlog == Some(expected_lag)
            && snapshot.lag == Some(expected_lag)
        {
            return snapshot;
        }
        last_snapshot = Some(snapshot);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    panic!(
        "NATS backlog snapshot did not reach lag {expected_lag}; last snapshot: {last_snapshot:?}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn node2_consumes_node1_realtime_push_from_shared_mq_without_difference_persistence() {
    let metrics = Arc::new(SystemMetrics::default());
    let node1_producer = shared_producer(Arc::clone(&metrics)).await;
    let backend = shared_memory_trait_bundle();
    let node2_manager = shared_backend_node_manager(backend.clone());
    let bridge = Arc::new(RecordingPushBridge::default());

    node1_producer
        .publish(UpdatesEvent::PushNotification(PushNotification {
            app_id: APP_ID,
            user_id: USER_ID,
            device_ids: vec![DEVICE_ID],
            push_type: mp_server::updates::types::PushType::Realtime,
            update_message: None,
            seq: Some(1),
        }))
        .expect("node-1 realtime push publish should succeed");
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;

    let consumer = node2_write_consumer(
        node1_producer.build_consumer(),
        backend,
        Arc::clone(&metrics),
    )
    .with_push_delivery(bridge.clone() as Arc<dyn PushDeliveryBridge>);

    assert_eq!(consumer.consume_once(10), 1);
    assert_eq!(bridge.delivered_count(), 1);
    let notifications = bridge.notifications();
    assert_eq!(notifications.len(), 1);
    assert_eq!(notifications[0].app_id, APP_ID);
    assert_eq!(notifications[0].user_id, USER_ID);
    assert_eq!(notifications[0].device_ids, vec![DEVICE_ID]);

    let handler = UpdatesGetDifferenceHandler::new(Arc::clone(&node2_manager));
    let difference = decode_difference(
        handler
            .handle(
                &rpc_context(),
                &difference_request_from_zero().encode_to_vec(),
            )
            .expect("realtime push should not persist into difference"),
    );
    assert_difference_update_count(difference, 0);

    assert_eq!(
        metrics
            .updates
            .event_bus_published_total
            .load(Ordering::Relaxed),
        1
    );
    assert_eq!(
        metrics
            .updates
            .event_bus_consumed_total
            .load(Ordering::Relaxed),
        1
    );
    assert_eq!(
        metrics.updates.push_delivered_total.load(Ordering::Relaxed),
        1
    );
    assert_eq!(metrics.updates.push_failed_total.load(Ordering::Relaxed), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn node2_consumes_node1_pts_write_from_shared_mq_for_offline_difference_idempotently() {
    let metrics = Arc::new(SystemMetrics::default());
    let node1_producer = shared_producer(Arc::clone(&metrics)).await;
    let backend = shared_memory_trait_bundle();
    let node2_manager = shared_backend_node_manager(backend.clone());

    let message = mp_server::updates::types::UpdateMessage {
        app_id: APP_ID,
        channel_id: None,
        user_id: USER_ID,
        device_id: DEVICE_ID,
        pts: 1,
        qts: 0,
        seq: 1,
        event_id: None,
        update: UkUpdate { kind: None },

        pts_count: 1,
        qts_count: 1,
        target_device_id: None,
        account_seq: None,
        delivery_seq: None,
    };

    node1_producer
        .publish(UpdatesEvent::WritePts(message.clone()))
        .expect("node-1 write pts publish should succeed");
    node1_producer
        .publish(UpdatesEvent::WritePts(message))
        .expect("duplicate node-1 write pts publish should succeed");
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;

    let handler = UpdatesGetDifferenceHandler::new(Arc::clone(&node2_manager));
    let before_consume = decode_difference(
        handler
            .handle(
                &rpc_context(),
                &difference_request_from_zero().encode_to_vec(),
            )
            .expect("difference before shared MQ consume should return a result"),
    );
    assert_difference_update_count(before_consume, 0);

    let consumer = node2_write_consumer(
        node1_producer.build_consumer(),
        backend,
        Arc::clone(&metrics),
    );

    assert_eq!(consumer.consume_once(10), 2);

    let after_consume = decode_difference(
        handler
            .handle(
                &rpc_context(),
                &difference_request_from_zero().encode_to_vec(),
            )
            .expect("difference after shared MQ consume should read node-2 backend store"),
    );
    assert_difference_update_count(after_consume, 1);

    assert_eq!(consumer.consume_once(10), 2);
    let after_duplicate_poll = decode_difference(
        handler
            .handle(
                &rpc_context(),
                &difference_request_from_zero().encode_to_vec(),
            )
            .expect("difference after duplicate shared MQ poll should stay idempotent"),
    );
    assert_difference_update_count(after_duplicate_poll, 1);

    assert_eq!(
        metrics
            .updates
            .event_bus_published_total
            .load(Ordering::Relaxed),
        2
    );
    assert_eq!(
        metrics
            .updates
            .event_bus_consumed_total
            .load(Ordering::Relaxed),
        4
    );
}

#[tokio::test(flavor = "current_thread")]
async fn reader_node_get_difference_reads_pts_from_writer_consumer_shared_backend() {
    let metrics = Arc::new(SystemMetrics::default());
    let shared_backend = shared_memory_trait_bundle();
    let reader_manager = shared_backend_node_manager(shared_backend.clone());
    let handler = UpdatesGetDifferenceHandler::new(Arc::clone(&reader_manager));

    let before_consume = decode_difference(
        handler
            .handle(
                &rpc_context(),
                &difference_request_from_zero().encode_to_vec(),
            )
            .expect("shared backend difference before consume should return a result"),
    );
    assert_difference_update_count(before_consume, 0);

    let message = mp_server::updates::types::UpdateMessage {
        app_id: APP_ID,
        channel_id: None,
        user_id: USER_ID,
        device_id: DEVICE_ID,
        pts: 1,
        qts: 0,
        seq: 1,
        event_id: None,
        update: UkUpdate { kind: None },

        pts_count: 1,
        qts_count: 1,
        target_device_id: None,
        account_seq: None,
        delivery_seq: None,
    };
    let consumer = WriteEventConsumer::with_backend(
        VecEventConsumer::new(vec![
            UpdatesEvent::WritePts(message.clone()),
            UpdatesEvent::WritePts(message),
        ]),
        Arc::new(UpdateStateManager::new()),
        shared_backend.clone(),
        Arc::clone(&shared_backend.qts_counter),
    )
    .with_metrics(metrics)
    .with_total_shards(2);

    assert_eq!(consumer.consume_once(10), 2);

    let after_consume = decode_difference(
        handler
            .handle(
                &rpc_context(),
                &difference_request_from_zero().encode_to_vec(),
            )
            .expect("reader node should read writer consumer message from shared backend"),
    );
    assert_difference_update_count(after_consume, 1);

    let key = UpdatePartitionKey::User {
        app_id: APP_ID,
        user_id: USER_ID,
    };
    assert_eq!(shared_backend.pts_counter.current_pts(key).unwrap(), 1);
    assert_eq!(shared_backend.pts_message_store.count_pts(key).unwrap(), 1);
}

#[cfg(feature = "mq-nats")]
#[tokio::test(flavor = "current_thread")]
#[ignore = "slow: requires a real NATS broker with JetStream; run crates/mp-server/scripts/updates-shared-mq-nats-docker-test.sh"]
async fn node2_consumes_node1_updates_from_real_nats_jetstream() {
    let metrics = Arc::new(SystemMetrics::default());
    let (topic, config, node1_adapter, node1_producer) =
        nats_jetstream_producer(Arc::clone(&metrics)).await;
    let backend = shared_memory_trait_bundle();
    let node2_manager = shared_backend_node_manager(backend.clone());
    let bridge = Arc::new(RecordingPushBridge::default());
    let handler = UpdatesGetDifferenceHandler::new(Arc::clone(&node2_manager));

    let before_consume = decode_difference(
        handler
            .handle(
                &rpc_context(),
                &difference_request_from_zero().encode_to_vec(),
            )
            .expect("difference before real broker consume should return a result"),
    );
    assert_difference_update_count(before_consume, 0);

    node1_producer
        .publish(UpdatesEvent::PushNotification(PushNotification {
            app_id: APP_ID,
            user_id: USER_ID,
            device_ids: vec![DEVICE_ID],
            push_type: mp_server::updates::types::PushType::Realtime,
            update_message: None,
            seq: Some(1),
        }))
        .expect("node-1 realtime push publish should succeed");

    let message = mp_server::updates::types::UpdateMessage {
        app_id: APP_ID,
        channel_id: None,
        user_id: USER_ID,
        device_id: DEVICE_ID,
        pts: 1,
        qts: 0,
        seq: 1,
        event_id: None,
        update: UkUpdate { kind: None },

        pts_count: 1,
        qts_count: 1,
        target_device_id: None,
        account_seq: None,
        delivery_seq: None,
    };
    node1_producer
        .publish(UpdatesEvent::WritePts(message.clone()))
        .expect("node-1 write pts publish should succeed");
    node1_producer
        .publish(UpdatesEvent::WritePts(message))
        .expect("duplicate node-1 write pts publish should succeed");
    for _ in 0..50 {
        if node1_adapter
            .get_message_count(&topic)
            .await
            .expect("NATS JetStream message count should be readable")
            >= 3
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(
        node1_adapter
            .get_message_count(&topic)
            .await
            .expect("NATS JetStream message count should be readable"),
        3
    );

    let node2_adapter = Arc::new(
        NatsAdapter::new(&config)
            .await
            .expect("node-2 NATS broker connection should be reachable"),
    );
    let events = MqEventConsumerAdapter::new(node2_adapter, topic.clone(), None)
        .poll_batch_async(10)
        .await
        .expect("NATS JetStream consumer should poll published updates");
    assert_eq!(events.len(), 3);

    let consumer =
        node2_write_consumer(VecEventConsumer::new(events), backend, Arc::clone(&metrics))
            .with_push_delivery(bridge.clone() as Arc<dyn PushDeliveryBridge>);

    assert_eq!(consumer.consume_once(10), 3);
    assert_eq!(bridge.delivered_count(), 1);

    let after_consume = decode_difference(
        handler
            .handle(
                &rpc_context(),
                &difference_request_from_zero().encode_to_vec(),
            )
            .expect("difference after real broker consume should read node-2 backend store"),
    );
    assert_difference_update_count(after_consume, 1);

    assert_eq!(
        metrics
            .updates
            .event_bus_published_total
            .load(Ordering::Relaxed),
        3
    );
    assert_eq!(
        metrics.updates.push_delivered_total.load(Ordering::Relaxed),
        1
    );
    assert_eq!(metrics.updates.push_failed_total.load(Ordering::Relaxed), 0);

    node1_adapter
        .delete_topic(&topic)
        .await
        .expect("NATS JetStream test stream should be deleted");
}

/// A durable subscription still owns a decoded write until the shared dispatcher settles it.
#[cfg(feature = "mq-nats")]
#[tokio::test(flavor = "current_thread")]
#[ignore = "slow: requires a real NATS broker with JetStream; run crates/mp-server/scripts/updates-shared-mq-nats-docker-test.sh"]
async fn should_settle_durable_nats_delivery_after_updates_write() {
    use mp_im::updates::event_bus::batch::process_pending_batch;
    use mp_im::updates::event_bus::write_events::{WriteEventApplier, WriteEventStorage};

    // given
    let (topic, _, adapter, producer) =
        nats_jetstream_producer(Arc::new(SystemMetrics::default())).await;
    let consumer = Arc::new(MqEventConsumerAdapter::new(
        adapter.clone(),
        topic.clone(),
        Some("settlement-test".into()),
    ));
    let event_source: Arc<dyn UpdatesEventConsumer> = consumer.clone();
    producer
        .publish_with_broker_ack(UpdatesEvent::WritePts(
            mp_server::updates::types::UpdateMessage::with_legacy_defaults(
                APP_ID,
                None,
                USER_ID,
                DEVICE_ID,
                1,
                0,
                1,
                UkUpdate::default(),
            ),
        ))
        .await
        .unwrap();
    let state = UpdateStateManager::new();
    let applier = WriteEventApplier::new(WriteEventStorage::Legacy(&state), None, &|_| {});
    let batch = event_source.poll_pending_batch_async(1).await.unwrap();
    assert_eq!(batch.event_count(), 1);
    wait_for_nats_backlog_snapshot(&consumer, 1).await;

    // when
    let processed = process_pending_batch(
        batch,
        0,
        |event| match event {
            UpdatesEvent::WritePts(message) => applier.write_pts(message),
            other => panic!("unexpected fixture event {other:?}"),
        },
        |record| panic!("unexpected fixture dead letter {record:?}"),
    );

    // then
    assert_eq!(
        state.get_state_for_app_user(APP_ID, USER_ID).unwrap().pts,
        1
    );
    wait_for_nats_backlog_snapshot(&consumer, 1).await;
    assert_eq!(processed.acknowledge().await, 1);
    wait_for_nats_backlog_snapshot(&consumer, 0).await;
    adapter.delete_topic(&topic).await.unwrap();
}

#[cfg(feature = "mq-nats")]
#[tokio::test(flavor = "current_thread")]
#[ignore = "slow: requires a real NATS broker with JetStream; run crates/mp-server/scripts/updates-shared-mq-nats-docker-test.sh"]
async fn real_nats_jetstream_backlog_snapshot_tracks_durable_consumer_lag() {
    let metrics = Arc::new(SystemMetrics::default());
    let (topic, _config, node1_adapter, node1_producer) =
        nats_jetstream_producer(Arc::clone(&metrics)).await;
    let consumer_group = format!("updates-writer-{}", Uuid::new_v4().simple());
    let node2_adapter: Arc<dyn MessageQueueAdapter> = node1_adapter.clone();
    let node2_consumer =
        MqEventConsumerAdapter::new(node2_adapter, topic.clone(), Some(consumer_group.clone()));

    assert!(
        node2_consumer
            .poll_batch_async(1)
            .await
            .expect("empty NATS durable consumer poll should succeed")
            .is_empty(),
        "initial durable consumer poll should only create the consumer"
    );
    let empty_snapshot = wait_for_nats_backlog_snapshot(&node2_consumer, 0).await;
    assert_eq!(empty_snapshot.backend, "nats");
    assert_eq!(empty_snapshot.topic, topic);
    assert_eq!(
        empty_snapshot.consumer_group.as_deref(),
        Some(consumer_group.as_str())
    );
    assert_eq!(empty_snapshot.message_count, Some(0));
    assert_eq!(empty_snapshot.partitions.len(), 1);

    node1_producer
        .publish(UpdatesEvent::PushNotification(PushNotification {
            app_id: APP_ID,
            user_id: USER_ID,
            device_ids: vec![DEVICE_ID],
            push_type: mp_server::updates::types::PushType::Realtime,
            update_message: None,
            seq: Some(1),
        }))
        .expect("node-1 realtime push publish should succeed");

    let message = mp_server::updates::types::UpdateMessage {
        app_id: APP_ID,
        channel_id: None,
        user_id: USER_ID,
        device_id: DEVICE_ID,
        pts: 1,
        qts: 0,
        seq: 1,
        event_id: None,
        update: UkUpdate { kind: None },

        pts_count: 1,
        qts_count: 1,
        target_device_id: None,
        account_seq: None,
        delivery_seq: None,
    };
    node1_producer
        .publish(UpdatesEvent::WritePts(message.clone()))
        .expect("node-1 write pts publish should succeed");
    node1_producer
        .publish(UpdatesEvent::WritePts(message))
        .expect("duplicate node-1 write pts publish should succeed");

    for _ in 0..50 {
        if node1_adapter
            .get_message_count(&topic)
            .await
            .expect("NATS JetStream message count should be readable")
            >= 3
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let pending_snapshot = wait_for_nats_backlog_snapshot(&node2_consumer, 3).await;
    assert_eq!(pending_snapshot.message_count, Some(3));
    assert_eq!(pending_snapshot.partitions.len(), 1);
    assert_eq!(pending_snapshot.partitions[0].lag, Some(3));
    assert_backlog_snapshot_reaches_admin_json_and_prometheus(&pending_snapshot, &metrics).await;

    let events = node2_consumer
        .poll_batch_async(10)
        .await
        .expect("NATS durable consumer should poll published updates");
    assert_eq!(events.len(), 3);

    let drained_snapshot = wait_for_nats_backlog_snapshot(&node2_consumer, 0).await;
    assert_eq!(drained_snapshot.message_count, Some(3));
    assert_eq!(drained_snapshot.partitions.len(), 1);
    assert_eq!(drained_snapshot.partitions[0].lag, Some(0));

    node1_adapter
        .delete_topic(&topic)
        .await
        .expect("NATS JetStream test stream should be deleted");
}

#[cfg(feature = "mq-nats")]
#[tokio::test(flavor = "current_thread")]
#[ignore = "slow: requires a real NATS broker with JetStream; run crates/mp-server/scripts/updates-shared-mq-nats-docker-test.sh"]
async fn node2_real_nats_push_reaches_message_server_online_device() {
    let metrics = Arc::new(SystemMetrics::default());
    let (topic, config, node1_adapter, node1_producer) =
        nats_jetstream_producer(Arc::clone(&metrics)).await;
    let node2_state = Arc::new(UpdateStateManager::new());
    let (message_server, storage) = test_message_server();
    let delivered = Arc::new(AtomicUsize::new(0));
    register_online_device(
        &message_server,
        &storage,
        USER_ID,
        DEVICE_ID,
        Arc::clone(&delivered),
    )
    .await;

    node1_producer
        .publish(UpdatesEvent::PushNotification(PushNotification {
            app_id: APP_ID,
            user_id: USER_ID,
            device_ids: vec![DEVICE_ID],
            push_type: mp_server::updates::types::PushType::Realtime,
            update_message: None,
            seq: Some(7),
        }))
        .expect("node-1 realtime push publish should succeed");

    for _ in 0..50 {
        if node1_adapter
            .get_message_count(&topic)
            .await
            .expect("NATS JetStream message count should be readable")
            >= 1
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(
        node1_adapter
            .get_message_count(&topic)
            .await
            .expect("NATS JetStream message count should be readable"),
        1
    );

    let node2_adapter = Arc::new(
        NatsAdapter::new(&config)
            .await
            .expect("node-2 NATS broker connection should be reachable"),
    );
    let node2_consumer = MqEventConsumerAdapter::new(node2_adapter, topic.clone(), None);
    let consumer = WriteEventConsumer::new(
        node2_consumer,
        node2_state,
        Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
    )
    .with_push_delivery(Arc::new(ConnectionManagerPushBridge::new(Arc::clone(
        &message_server,
    ))) as Arc<dyn PushDeliveryBridge>)
    .with_metrics(Arc::clone(&metrics))
    .with_total_shards(2);

    assert_eq!(consumer.consume_once_async(10).await, 1);
    assert_eq!(delivered.load(Ordering::Relaxed), 1);
    assert_eq!(
        metrics
            .updates
            .event_bus_published_total
            .load(Ordering::Relaxed),
        1
    );
    assert_eq!(
        metrics
            .updates
            .event_bus_consumed_total
            .load(Ordering::Relaxed),
        1
    );
    assert_eq!(
        metrics.updates.push_delivered_total.load(Ordering::Relaxed),
        1
    );
    assert_eq!(metrics.updates.push_failed_total.load(Ordering::Relaxed), 0);

    let excluded_device = DEVICE_ID + 1;
    let excluded = Arc::new(AtomicUsize::new(0));
    register_online_device(
        &message_server,
        &storage,
        USER_ID,
        excluded_device,
        Arc::clone(&excluded),
    )
    .await;
    let other_application = Arc::new(AtomicUsize::new(0));
    register_online_device_in_app(
        &message_server,
        &storage,
        APP_ID + 1,
        USER_ID,
        DEVICE_ID + 2,
        Arc::clone(&other_application),
    )
    .await;

    use im_protocol::protocol::{
        send_message_action, uk_update, SendMessageAction, SendMessageTypingActionCtor,
        UpdateUserTypingCtor,
    };
    let typing = UkUpdate {
        kind: Some(uk_update::Kind::UpdateUserTyping(UpdateUserTypingCtor {
            user_id: USER_ID + 1,
            action: Some(SendMessageAction {
                kind: Some(send_message_action::Kind::SendMessageTypingAction(
                    SendMessageTypingActionCtor {},
                )),
            }),
            top_msg_id: None,
        })),
    };
    let account_event =
        mp_im::updates::computation::realtime_push::build_account_realtime_push_event(
            APP_ID,
            USER_ID,
            Some(excluded_device),
            typing,
        );
    node1_producer
        .publish(account_event)
        .expect("node-1 account typing publish should succeed");

    let consumed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let count = consumer.consume_once_async(10).await;
            if count != 0 {
                break count;
            }
        }
    })
    .await
    .expect("node-2 must receive the account typing event");
    assert_eq!(consumed, 1);
    assert_eq!(delivered.load(Ordering::Relaxed), 2);
    assert_eq!(excluded.load(Ordering::Relaxed), 0);
    assert_eq!(other_application.load(Ordering::Relaxed), 0);
    assert_eq!(metrics.updates.push_failed_total.load(Ordering::Relaxed), 0);

    node1_adapter
        .delete_topic(&topic)
        .await
        .expect("NATS JetStream test stream should be deleted");
}

#[cfg(feature = "mq-nats")]
#[tokio::test(flavor = "current_thread")]
#[ignore = "slow: requires a real NATS broker with JetStream; run crates/mp-server/scripts/updates-shared-mq-nats-docker-test.sh"]
async fn protocol_server_background_consumer_delivers_real_nats_push_to_online_device() {
    let metrics = Arc::new(SystemMetrics::default());
    let endpoint =
        std::env::var("MP_TEST_NATS_URL").unwrap_or_else(|_| "nats://127.0.0.1:4222".to_string());
    let run_id = uuid::Uuid::new_v4().simple().to_string();
    let subject_prefix = format!("mp.protocol-server.test.{run_id}");

    let _protocol_storage = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
    let _updates_storage = EnvVarGuard::set("UPDATES_STORAGE_BACKEND", Some("memory"));
    let _updates_event_bus = EnvVarGuard::set("UPDATES_EVENT_BUS_BACKEND", Some("nats"));
    let _updates_async = EnvVarGuard::set("UPDATES_ASYNC_WRITE_ENABLED", Some("true"));
    let _updates_batch = EnvVarGuard::set("UPDATES_CONSUMER_BATCH_SIZE", Some("10"));
    let _updates_poll = EnvVarGuard::set("UPDATES_CONSUMER_POLL_INTERVAL_MS", Some("10"));
    let _updates_shards = EnvVarGuard::set("UPDATES_CLUSTER_TOTAL_SHARDS", Some("2"));
    let _event_url = EnvVarGuard::set("EVENT_BUS_NATS_URL", Some(&endpoint));
    let _event_prefix = EnvVarGuard::set("EVENT_BUS_NATS_SUBJECT_PREFIX", Some(&subject_prefix));
    let _event_js = EnvVarGuard::set("EVENT_BUS_NATS_JETSTREAM", Some("true"));
    let _mq_endpoint = EnvVarGuard::set("MQ__ENDPOINT", Some(&endpoint));
    let _mq_prefix = EnvVarGuard::set("MQ__NATS__SUBJECT_PREFIX", Some(&subject_prefix));
    let _mq_js = EnvVarGuard::set("MQ__NATS__USE_JETSTREAM", Some("true"));

    let config = MqConfig::builder()
        .backend(MqBackend::Nats)
        .endpoint(endpoint)
        .client_id(format!("mp-protocol-server-nats-test-{run_id}"))
        .nats(NatsConfig {
            subject_prefix: Some(subject_prefix),
            use_jetstream: true,
            ..NatsConfig::default()
        })
        .build()
        .expect("NATS config should build");
    let node1_adapter = Arc::new(
        NatsAdapter::new(&config)
            .await
            .expect("node-1 NATS broker connection should be reachable"),
    );
    node1_adapter
        .create_topic("updates.events", 1, 1)
        .await
        .expect("ProtocolServer NATS stream should be created");
    let producer_adapter: Arc<dyn MessageQueueAdapter> = node1_adapter.clone();
    let node1_producer = MqEventProducerAdapter::new(producer_adapter, "updates.events")
        .with_metrics(Arc::clone(&metrics));

    let storage = Arc::new(SharedServerStorage::new(Arc::new(
        InMemoryServerStorage::new(),
    )));
    let mut node2_server =
        ProtocolServer::new_with_storage(ProtocolServerConfig::default(), Arc::clone(&storage))
            .await
            .expect("protocol server should build with NATS updates event bus");
    assert_eq!(
        node2_server.updates_manager().backend_selection().event_bus,
        UpdatesEventBusRuntime::Nats
    );
    assert!(
        node2_server.updates_manager().basu_event_bus().is_none(),
        "ProtocolServer should not fall back to Basu when NATS is reachable"
    );
    node2_server.initialize().await.expect("initialize node-2");
    node2_server.set_updates_system_metrics(Arc::clone(&metrics));

    let delivered = Arc::new(AtomicUsize::new(0));
    register_online_device(
        node2_server.message_server(),
        &storage,
        USER_ID,
        DEVICE_ID,
        Arc::clone(&delivered),
    )
    .await;

    node2_server.start().await.expect("start node-2 server");

    node1_producer
        .publish(UpdatesEvent::PushNotification(PushNotification {
            app_id: APP_ID,
            user_id: USER_ID,
            device_ids: vec![DEVICE_ID],
            push_type: mp_server::updates::types::PushType::Realtime,
            update_message: None,
            seq: Some(11),
        }))
        .expect("node-1 realtime push publish should succeed");

    for _ in 0..50 {
        if node1_adapter
            .get_message_count("updates.events")
            .await
            .expect("ProtocolServer NATS message count should be readable")
            >= 1
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(
        node1_adapter
            .get_message_count("updates.events")
            .await
            .expect("ProtocolServer NATS message count should be readable"),
        1
    );

    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if delivered.load(Ordering::Relaxed) >= 1 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("ProtocolServer background consumer should deliver the NATS push event");

    assert_eq!(delivered.load(Ordering::Relaxed), 1);
    assert_eq!(
        metrics
            .updates
            .event_bus_published_total
            .load(Ordering::Relaxed),
        1
    );
    assert!(
        metrics
            .updates
            .event_bus_consumed_total
            .load(Ordering::Relaxed)
            >= 1
    );
    assert_eq!(
        metrics.updates.push_delivered_total.load(Ordering::Relaxed),
        1
    );
    assert_eq!(metrics.updates.push_failed_total.load(Ordering::Relaxed), 0);

    node2_server
        .request_shutdown()
        .await
        .expect("stop node-2 server");
    node1_adapter
        .delete_topic("updates.events")
        .await
        .expect("ProtocolServer NATS stream should be deleted");
}

#[cfg(feature = "mq-nats")]
#[tokio::test(flavor = "current_thread")]
#[ignore = "slow: requires a real NATS broker with JetStream; run crates/mp-server/scripts/updates-shared-mq-nats-docker-test.sh"]
async fn protocol_servers_invalidate_only_the_target_authorization_policy_cache_scope() {
    let endpoint =
        std::env::var("MP_TEST_NATS_URL").unwrap_or_else(|_| "nats://127.0.0.1:4222".to_string());
    let run_id = Uuid::new_v4().simple().to_string();
    let subject_prefix = format!("mp.policy-cache.test.{run_id}");
    let group_a = format!("policy-cache-node-a-{run_id}");
    let group_b = format!("policy-cache-node-b-{run_id}");

    let _protocol_storage = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
    let _updates_storage = EnvVarGuard::set("UPDATES_STORAGE_BACKEND", Some("memory"));
    let _updates_event_bus = EnvVarGuard::set("UPDATES_EVENT_BUS_BACKEND", Some("nats"));
    let _updates_async = EnvVarGuard::set("UPDATES_ASYNC_WRITE_ENABLED", Some("true"));
    let _updates_batch = EnvVarGuard::set("UPDATES_CONSUMER_BATCH_SIZE", Some("10"));
    let _updates_poll = EnvVarGuard::set("UPDATES_CONSUMER_POLL_INTERVAL_MS", Some("10"));
    let _event_url = EnvVarGuard::set("EVENT_BUS_NATS_URL", Some(&endpoint));
    let _event_prefix = EnvVarGuard::set("EVENT_BUS_NATS_SUBJECT_PREFIX", Some(&subject_prefix));
    let _event_js = EnvVarGuard::set("EVENT_BUS_NATS_JETSTREAM", Some("true"));
    let _node_group = EnvVarGuard::set("EVENT_BUS_NODE_CONSUMER_GROUP", Some(&group_a));

    let config = MqConfig::builder()
        .backend(MqBackend::Nats)
        .endpoint(endpoint)
        .client_id(format!("mp-policy-cache-publisher-{run_id}"))
        .nats(NatsConfig {
            subject_prefix: Some(subject_prefix),
            use_jetstream: true,
            ..NatsConfig::default()
        })
        .build()
        .expect("NATS config should build");
    let publisher = Arc::new(
        NatsAdapter::new(&config)
            .await
            .expect("NATS broker should be reachable"),
    );
    publisher
        .create_topic("updates.events", 1, 1)
        .await
        .expect("policy cache stream should be created");

    let storage = Arc::new(SharedServerStorage::new(Arc::new(
        InMemoryServerStorage::new(),
    )));
    let mut node_a =
        ProtocolServer::new_with_storage(ProtocolServerConfig::default(), storage.clone())
            .await
            .expect("node A should build with real NATS");
    let tenant_id = Uuid::new_v4();
    let target = AuthorizationPolicyScope {
        tenant_id,
        app_id: 71,
        user_id: 101,
    };
    let sibling = AuthorizationPolicyScope {
        app_id: 72,
        ..target.clone()
    };
    for cache in [node_a.updates_manager().authorization_policy_cache()] {
        cache.put(AuthorizationPolicyEntity::new(
            target.clone(),
            30,
            3,
            Uuid::new_v4(),
        ));
        cache.put(AuthorizationPolicyEntity::new(
            sibling.clone(),
            30,
            3,
            Uuid::new_v4(),
        ));
    }
    tokio::time::timeout(std::time::Duration::from_secs(5), node_a.initialize())
        .await
        .expect("node A initialization must not block")
        .expect("initialize node A");
    tokio::time::timeout(std::time::Duration::from_secs(5), node_a.start())
        .await
        .expect("node A start must not block")
        .expect("start node A");

    let _node_group_b = EnvVarGuard::set("EVENT_BUS_NODE_CONSUMER_GROUP", Some(&group_b));
    let mut node_b = ProtocolServer::new_with_storage(ProtocolServerConfig::default(), storage)
        .await
        .expect("node B should build with an independent NATS consumer group");
    for cache in [node_b.updates_manager().authorization_policy_cache()] {
        cache.put(AuthorizationPolicyEntity::new(
            target.clone(),
            30,
            3,
            Uuid::new_v4(),
        ));
        cache.put(AuthorizationPolicyEntity::new(
            sibling.clone(),
            30,
            3,
            Uuid::new_v4(),
        ));
    }
    tokio::time::timeout(std::time::Duration::from_secs(5), node_b.initialize())
        .await
        .expect("node B initialization must not block")
        .expect("initialize node B");
    tokio::time::timeout(std::time::Duration::from_secs(5), node_b.start())
        .await
        .expect("node B start must not block")
        .expect("start node B");

    let producer = MqEventProducerAdapter::new(
        publisher.clone() as Arc<dyn MessageQueueAdapter>,
        "updates.events",
    );
    producer
        .publish(UpdatesEvent::AuthorizationPolicyChanged {
            tenant_id: tenant_id.to_string(),
            app_id: target.app_id,
            user_id: target.user_id,
            policy_version: 3,
            request_id: format!("policy-cache-{run_id}"),
            origin_node_id: Some("policy-cache-publisher".to_string()),
        })
        .expect("policy event publish should succeed");

    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if node_a
                .updates_manager()
                .authorization_policy_cache()
                .get(&target)
                .is_none()
                && node_b
                    .updates_manager()
                    .authorization_policy_cache()
                    .get(&target)
                    .is_none()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("both production ProtocolServer consumers must invalidate the target cache");

    for server in [&node_a, &node_b] {
        assert!(
            server
                .updates_manager()
                .authorization_policy_cache()
                .get(&sibling)
                .is_some(),
            "target invalidation must not evict the sibling app scope"
        );
    }

    node_a.request_shutdown().await.expect("stop node A");
    node_b.request_shutdown().await.expect("stop node B");
    publisher
        .delete_topic("updates.events")
        .await
        .expect("policy cache stream should be deleted");
}

#[cfg(feature = "mq-nats")]
#[actix_rt::test]
#[ignore = "slow: requires a real NATS broker with JetStream; run crates/mp-server/scripts/updates-shared-mq-nats-docker-test.sh"]
async fn protocol_server_background_consumer_delivers_real_nats_push_to_actix_websocket() {
    let metrics = Arc::new(SystemMetrics::default());
    let endpoint =
        std::env::var("MP_TEST_NATS_URL").unwrap_or_else(|_| "nats://127.0.0.1:4222".to_string());
    let run_id = uuid::Uuid::new_v4().simple().to_string();
    let subject_prefix = format!("mp.protocol-ws.test.{run_id}");

    let _protocol_storage = EnvVarGuard::set("PROTOCOL_STORAGE_BACKEND", Some("memory"));
    let _updates_storage = EnvVarGuard::set("UPDATES_STORAGE_BACKEND", Some("memory"));
    let _updates_event_bus = EnvVarGuard::set("UPDATES_EVENT_BUS_BACKEND", Some("nats"));
    let _updates_async = EnvVarGuard::set("UPDATES_ASYNC_WRITE_ENABLED", Some("true"));
    let _updates_batch = EnvVarGuard::set("UPDATES_CONSUMER_BATCH_SIZE", Some("10"));
    let _updates_poll = EnvVarGuard::set("UPDATES_CONSUMER_POLL_INTERVAL_MS", Some("10"));
    let _updates_shards = EnvVarGuard::set("UPDATES_CLUSTER_TOTAL_SHARDS", Some("2"));
    let _jwt_secret = EnvVarGuard::set("JWT_SECRET", Some("default-secret"));
    let _event_url = EnvVarGuard::set("EVENT_BUS_NATS_URL", Some(&endpoint));
    let _event_prefix = EnvVarGuard::set("EVENT_BUS_NATS_SUBJECT_PREFIX", Some(&subject_prefix));
    let _event_js = EnvVarGuard::set("EVENT_BUS_NATS_JETSTREAM", Some("true"));
    let _mq_endpoint = EnvVarGuard::set("MQ__ENDPOINT", Some(&endpoint));
    let _mq_prefix = EnvVarGuard::set("MQ__NATS__SUBJECT_PREFIX", Some(&subject_prefix));
    let _mq_js = EnvVarGuard::set("MQ__NATS__USE_JETSTREAM", Some("true"));

    let config = MqConfig::builder()
        .backend(MqBackend::Nats)
        .endpoint(endpoint)
        .client_id(format!("mp-protocol-ws-nats-test-{run_id}"))
        .nats(NatsConfig {
            subject_prefix: Some(subject_prefix),
            use_jetstream: true,
            ..NatsConfig::default()
        })
        .build()
        .expect("NATS config should build");
    let node1_adapter = Arc::new(
        NatsAdapter::new(&config)
            .await
            .expect("node-1 NATS broker connection should be reachable"),
    );
    node1_adapter
        .create_topic("updates.events", 1, 1)
        .await
        .expect("ProtocolServer NATS stream should be created");
    let producer_adapter: Arc<dyn MessageQueueAdapter> = node1_adapter.clone();
    let node1_producer = MqEventProducerAdapter::new(producer_adapter, "updates.events")
        .with_metrics(Arc::clone(&metrics));

    let storage = Arc::new(SharedServerStorage::new(Arc::new(
        InMemoryServerStorage::new(),
    )));
    let mut node2_server =
        ProtocolServer::new_with_storage(ProtocolServerConfig::default(), Arc::clone(&storage))
            .await
            .expect("protocol server should build with NATS updates event bus");
    assert_eq!(
        node2_server.updates_manager().backend_selection().event_bus,
        UpdatesEventBusRuntime::Nats
    );
    assert!(
        node2_server.updates_manager().basu_event_bus().is_none(),
        "ProtocolServer should not fall back to Basu when NATS is reachable"
    );
    node2_server.initialize().await.expect("initialize node-2");
    node2_server.set_updates_system_metrics(Arc::clone(&metrics));

    // wire2 binds the token device to the Noise static key (wire2-spec §11): derive the device from the key
    const WS_CLIENT_KEY: [u8; 32] = [0x4e; 32];
    let ws_device_id = im_protocol::wire2::device_id_for_static_key(
        &im_protocol::wire2::keys::x25519_public(&WS_CLIENT_KEY),
    );
    let auth_fixture = WsAuthFixture::new(USER_ID, ws_device_id, 3001);
    let protocol_user_id = auth_fixture.user_id;
    let device_id = auth_fixture.device_id;
    node2_server.set_auth_service(Arc::new(
        AuthService::new().with_refresh_session_repository(Arc::new(
            ExactActiveRefreshSessionRepository {
                active_scope: auth_fixture.scope(),
            },
        )),
    ));
    storage
        .store_device_record(DeviceRecord {
            device_id,
            symmetric_key: vec![7u8; 32],
            device_info: Some("protocol-ws-nats-test-device".to_string()),
            user_id: Some(protocol_user_id),
            created_at: 0,
            expires_at: i64::MAX,
        })
        .await
        .expect("device key should be stored before websocket auth");

    node2_server.start().await.expect("start node-2 server");
    let node2_server = Arc::new(node2_server);
    let (srv, connection_manager) = start_protocol_ws_test_server(Arc::clone(&node2_server)).await;

    let (_resp, mut framed) = awc::Client::new()
        .ws(srv.url("/ws"))
        .connect()
        .await
        .expect("websocket should connect");

    // wire2 (ADR-0019): Noise XK handshake with node-2's pinned key; the access token travels in msg3
    let wire2_session = {
        let pinned = node2_server
            .message_server()
            .read()
            .await
            .key_manager()
            .pinned_key()
            .expect("active wire2 key");
        let config = im_protocol::wire2::ClientHandshakeConfig {
            server_key: pinned,
            app_ref: "app_test".into(),
            client_build: "two-node-test".into(),
            transport: im_protocol::wire2::TransportKind::Wss,
            client_static_private: WS_CLIENT_KEY,
            offer: Default::default(),
            rekey: Default::default(),
        };
        let auth = im_protocol::wire2::control::ClientAuth {
            access_token: build_test_access_token(&auth_fixture.scope()),
            ..Default::default()
        };
        let (mut endpoint, init) =
            im_protocol::wire2::ClientEndpoint::connect(config, auth).expect("HS_INIT");
        framed
            .send(WsMessage::Binary(init.into()))
            .await
            .expect("HS_INIT should send");
        loop {
            let frame = tokio::time::timeout(std::time::Duration::from_secs(3), framed.next())
                .await
                .expect("handshake / SESSION frame in time")
                .expect("handshake frame")
                .expect("valid handshake frame");
            let WsFrame::Binary(bytes) = frame else {
                continue;
            };
            let (event, out) = endpoint.on_frame(&bytes).expect("wire2 frame accepted");
            for f in out {
                framed
                    .send(WsMessage::Binary(f.into()))
                    .await
                    .expect("HS_FINISH should send");
            }
            if let im_protocol::wire2::ClientEvent::Messages(messages) = event {
                let state = messages
                    .iter()
                    .find_map(im_protocol::wire2::auth::decode_session_state)
                    .map(|(s, _)| s);
                if let Some(state) = state {
                    assert_eq!(
                        state,
                        im_protocol::wire2::control::session_state::AUTHENTICATED
                    );
                    break endpoint.session().expect("established");
                }
            }
        }
    };
    assert_eq!(connection_manager.get_connection_count().await, 1);
    let baseline_event_count = node1_adapter
        .get_message_count("updates.events")
        .await
        .expect("ProtocolServer NATS baseline message count should be readable");

    node1_producer
        .publish(UpdatesEvent::PushNotification(PushNotification {
            app_id: auth_fixture.app_id,
            user_id: protocol_user_id,
            device_ids: vec![device_id],
            push_type: mp_server::updates::types::PushType::Realtime,
            update_message: None,
            seq: Some(23),
        }))
        .expect("node-1 realtime push publish should succeed");

    for _ in 0..50 {
        if node1_adapter
            .get_message_count("updates.events")
            .await
            .expect("ProtocolServer NATS message count should be readable")
            >= baseline_event_count + 1
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(
        node1_adapter
            .get_message_count("updates.events")
            .await
            .expect("ProtocolServer NATS message count should be readable"),
        baseline_event_count + 1
    );

    let payload = tokio::time::timeout(std::time::Duration::from_secs(8), async {
        loop {
            match framed.next().await {
                Some(Ok(WsFrame::Binary(bytes))) => return bytes.to_vec(),
                Some(Ok(WsFrame::Ping(bytes))) => {
                    framed
                        .send(WsMessage::Pong(bytes))
                        .await
                        .expect("pong should be sent");
                }
                Some(Ok(WsFrame::Text(_))) | Some(Ok(WsFrame::Pong(_))) => {}
                Some(Ok(other)) => panic!("unexpected websocket frame before push: {other:?}"),
                Some(Err(err)) => panic!("websocket frame error before push: {err}"),
                None => panic!("websocket stream ended before push"),
            }
        }
    })
    .await
    .expect("websocket binary push frame should arrive in time");
    let opened = wire2_session
        .open(&payload)
        .expect("websocket push record should open");
    let push = opened
        .messages
        .into_iter()
        .next()
        .expect("one PUSH message");
    let container = im_protocol::wire2::uk::message_container_view(&push)
        .expect("websocket push should decode");
    assert_eq!(container.message_count, 1);
    assert_eq!(container.messages.len(), 1);
    assert!(
        metrics
            .updates
            .event_bus_consumed_total
            .load(Ordering::Relaxed)
            >= 1
    );
    assert_eq!(
        metrics.updates.push_delivered_total.load(Ordering::Relaxed),
        1
    );
    assert_eq!(metrics.updates.push_failed_total.load(Ordering::Relaxed), 0);

    let _ = framed.send(WsMessage::Close(None)).await;
    node2_server
        .request_shutdown()
        .await
        .expect("stop node-2 server");
    node1_adapter
        .delete_topic("updates.events")
        .await
        .expect("ProtocolServer NATS stream should be deleted");
}

#[cfg(feature = "mq-nats")]
#[actix_rt::test]
#[ignore = "slow: requires a real NATS broker with JetStream; run crates/mp-server/scripts/updates-shared-mq-nats-docker-test.sh"]
async fn authenticated_admin_updates_route_reports_real_nats_backlog_snapshot() {
    let endpoint =
        std::env::var("MP_TEST_NATS_URL").unwrap_or_else(|_| "nats://127.0.0.1:4222".to_string());
    let run_id = uuid::Uuid::new_v4().simple().to_string();
    let subject_prefix = format!("mp.admin-route.test.{run_id}");
    let consumer_group = format!("updates-writer-{run_id}");

    let _updates_storage = EnvVarGuard::set("UPDATES_STORAGE_BACKEND", Some("memory"));
    let _updates_event_bus = EnvVarGuard::set("UPDATES_EVENT_BUS_BACKEND", Some("nats"));
    let _updates_async = EnvVarGuard::set("UPDATES_ASYNC_WRITE_ENABLED", Some("true"));
    let _event_url = EnvVarGuard::set("EVENT_BUS_NATS_URL", Some(&endpoint));
    let _event_prefix = EnvVarGuard::set("EVENT_BUS_NATS_SUBJECT_PREFIX", Some(&subject_prefix));
    let _event_group = EnvVarGuard::set("EVENT_BUS_NATS_WRITE_QUEUE_GROUP", Some(&consumer_group));
    let _event_node_group =
        EnvVarGuard::set("EVENT_BUS_NODE_CONSUMER_GROUP", Some(&consumer_group));
    let _event_js = EnvVarGuard::set("EVENT_BUS_NATS_JETSTREAM", Some("true"));
    let _mq_endpoint = EnvVarGuard::set("MQ__ENDPOINT", Some(&endpoint));
    let _mq_prefix = EnvVarGuard::set("MQ__NATS__SUBJECT_PREFIX", Some(&subject_prefix));
    let _mq_group = EnvVarGuard::set("MQ__NATS__QUEUE_GROUP", Some(&consumer_group));
    let _mq_js = EnvVarGuard::set("MQ__NATS__USE_JETSTREAM", Some("true"));

    let updates_manager = Arc::new(UpdatesManager::with_config(
        Arc::new(UpdateStateManager::new()),
        UpdatesConfig {
            storage_backend: UpdatesStorageBackend::Memory,
            event_bus: mp_server::updates::config::EventBusConfig {
                backend: mp_server::updates::config::EventBusBackend::Nats,
                nats_url: Some(endpoint.clone()),
                nats_subject_prefix: subject_prefix.clone(),
                nats_write_queue_group: consumer_group.clone(),
                nats_jetstream: true,
                ..mp_server::updates::config::EventBusConfig::default()
            },
            ..UpdatesConfig::default()
        },
    ));
    assert_eq!(
        updates_manager.backend_selection().event_bus,
        UpdatesEventBusRuntime::Nats
    );
    assert!(
        updates_manager.basu_event_bus().is_none(),
        "Admin route backlog gate must use real NATS, not Basu fallback"
    );

    let producer = updates_manager
        .event_bus_producer()
        .expect("NATS updates manager should expose event bus producer");
    let consumer = updates_manager
        .build_event_consumer()
        .expect("NATS updates manager should build event consumer");
    assert!(
        consumer.consume_once_async(1).await == 0,
        "initial poll should create durable consumer without pending events"
    );

    for seq in 1..=3 {
        producer
            .publish(UpdatesEvent::WritePts(
                mp_server::updates::types::UpdateMessage {
                    app_id: APP_ID,
                    channel_id: None,
                    user_id: USER_ID,
                    device_id: DEVICE_ID,
                    pts: seq,
                    qts: 0,
                    seq,
                    event_id: None,
                    update: UkUpdate { kind: None },
                    pts_count: 1,
                    qts_count: 1,
                    target_device_id: None,
                    account_seq: None,
                    delivery_seq: None,
                },
            ))
            .expect("NATS admin route backlog event publish should succeed");
    }

    let mut last_snapshot = None;
    let mut pending_snapshot = None;
    for _ in 0..80 {
        if let Some(snapshot) = updates_manager.mq_backlog_snapshot().await {
            if snapshot.supported
                && snapshot.backlog == Some(3)
                && snapshot.lag == Some(3)
                && snapshot.message_count == Some(3)
            {
                pending_snapshot = Some(snapshot);
                break;
            }
            last_snapshot = Some(snapshot);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let pending_snapshot = pending_snapshot.unwrap_or_else(|| {
        panic!("NATS admin route backlog snapshot did not reach lag 3; last snapshot: {last_snapshot:?}")
    });
    assert_eq!(pending_snapshot.backend, "nats");
    assert_eq!(pending_snapshot.topic, "updates.events");
    assert_eq!(
        pending_snapshot.consumer_group.as_deref(),
        Some(consumer_group.as_str())
    );
    assert_eq!(pending_snapshot.message_count, Some(3));
    assert_eq!(pending_snapshot.partitions.len(), 1);
    assert_eq!(pending_snapshot.partitions[0].lag, Some(3));
    assert_backlog_snapshot_reaches_authenticated_admin_route(
        Arc::clone(&updates_manager),
        &pending_snapshot,
    )
    .await;

    assert_eq!(consumer.consume_once_async(10).await, 3);
    let drained_snapshot = updates_manager
        .mq_backlog_snapshot()
        .await
        .expect("NATS backlog snapshot should be readable after drain");
    assert_eq!(drained_snapshot.backlog, Some(0));
    assert_eq!(drained_snapshot.lag, Some(0));
}
