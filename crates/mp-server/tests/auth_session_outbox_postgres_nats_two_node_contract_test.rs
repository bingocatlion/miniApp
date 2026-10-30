#![cfg(all(feature = "diesel-backend", feature = "mq-nats"))]

use std::env;
use std::sync::Arc;
use std::time::Duration;

use actix::prelude::*;
use chrono::{Duration as ChronoDuration, Utc};
use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager as DieselConnectionManager, Pool};
use diesel::{sql_query, RunQueryDsl};
use mp_server::db::DbConnection;
use mp_server::messaging::connection_manager::{Connection, ConnectionManager, ConnectionRole};
use mp_server::messaging::models::Message as BackendMessage;
use mp_server::messaging::update_state::UpdateStateManager;
use mp_server::mq::{
    MessageQueueAdapter, MqBackend, MqConfig, NatsAdapter, NatsConfig, TopicManager,
};
use mp_server::repository::diesel_impl::DieselAuthRefreshSessionRepository;
use mp_server::repository::{
    AuthRefreshSessionRepository, AuthSessionOutboxRepository, AuthSessionOutboxStatus,
    AuthSessionScope, NewAuthRefreshSessionEntity,
};
use mp_server::services::auth_session_outbox_dispatcher::AuthSessionOutboxDispatcher;
use mp_server::updates::backends::memory::{MemoryCleanupTaskStore, MemoryQtsCounter};
use mp_server::updates::config::{EventBusBackend, EventBusConfig, UpdatesConfig};
use mp_server::updates::event_bus::consumer::WriteEventConsumer;
use mp_server::updates::event_bus::mq_adapter::MqEventConsumerAdapter;
use mp_server::updates::manager::UpdatesManager;
use mp_server::updates::traits::cleanup::CleanupTaskStore;
use mp_server::updates::traits::counters::QtsCounter;
use uuid::Uuid;

const TOPIC: &str = "updates.events";

struct EnvVarGuard {
    key: String,
    old: Option<String>,
}

impl EnvVarGuard {
    fn set(key: &str, value: &str) -> Self {
        let old = env::var(key).ok();
        unsafe { env::set_var(key, value) };
        Self {
            key: key.to_owned(),
            old,
        }
    }
}

impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        match self.old.as_deref() {
            Some(value) => unsafe { env::set_var(&self.key, value) },
            None => unsafe { env::remove_var(&self.key) },
        }
    }
}

struct DisconnectSink;

impl Actor for DisconnectSink {
    type Context = Context<Self>;
}

impl Handler<BackendMessage> for DisconnectSink {
    type Result = ();

    fn handle(&mut self, _message: BackendMessage, _context: &mut Self::Context) {}
}

fn postgres_pool() -> mp_server::db::DbPool {
    let database_url = env::var("DATABASE_URL")
        .expect("DATABASE_URL is required for PostgreSQL/NATS logout outbox contract");
    Pool::builder()
        .max_size(2)
        .min_idle(Some(0))
        .build(DieselConnectionManager::<DbConnection>::new(database_url))
        .expect("build PostgreSQL pool")
}

fn apply_migrations(pool: &mp_server::db::DbPool) {
    let mut connection = pool.get().expect("get PostgreSQL migration connection");
    for migration in [
        include_str!("../migrations/2026-05-05-000025_create_auth_refresh_sessions/up.sql"),
        include_str!("../migrations/2026-07-14-000026_create_auth_session_outbox/up.sql"),
    ] {
        connection
            .batch_execute(migration)
            .expect("apply PostgreSQL auth-session outbox migration");
    }
}

fn nats_updates_manager() -> Arc<UpdatesManager> {
    Arc::new(UpdatesManager::with_config(
        Arc::new(UpdateStateManager::new()),
        UpdatesConfig {
            event_bus: EventBusConfig {
                backend: EventBusBackend::Nats,
                ..EventBusConfig::default()
            },
            ..UpdatesConfig::default()
        },
    ))
}

fn scope() -> AuthSessionScope {
    let app_id = 950_000_000 + (Utc::now().timestamp_millis() % 10_000_000);
    AuthSessionScope {
        tenant_id: Uuid::new_v4(),
        app_id,
        user_id: app_id + 1,
        device_id: app_id + 2,
        protocol_session_id: app_id + 3,
        auth_session_id: Uuid::new_v4(),
    }
}

async fn seed_active_session(
    repository: &DieselAuthRefreshSessionRepository,
    scope: &AuthSessionScope,
) {
    repository
        .upsert(NewAuthRefreshSessionEntity {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            user_id: scope.user_id,
            device_id: scope.device_id,
            protocol_session_id: scope.protocol_session_id,
            auth_session_id: scope.auth_session_id,
            token_hash: format!("postgres-nats-outbox-{}", scope.auth_session_id),
            token_prefix: "postgres-nats-outbox".to_owned(),
            user_agent: None,
            platform_id: None,
            ip: None,
            expires_at: Utc::now() + ChronoDuration::days(1),
        })
        .await
        .expect("seed active PostgreSQL authorization session");
}

/// Proves PostgreSQL's durable logout intents remain retryable until JetStream
/// accepts them, then invalidate only the matching node-two authorization session.
#[actix_rt::test]
#[ignore = "requires PostgreSQL and NATS JetStream; run backend/scripts/auth-session-outbox-postgres-nats-docker-test.sh"]
async fn postgres_nats_two_node_logout_outbox_retries_and_closes_only_matching_session() {
    let endpoint =
        env::var("UAKWEB_TEST_NATS_URL").unwrap_or_else(|_| "nats://127.0.0.1:4222".to_owned());
    let run_id = Uuid::new_v4().simple().to_string();
    let subject_prefix = format!("uakweb.auth-session-outbox.postgres.{run_id}");
    let pool = postgres_pool();
    apply_migrations(&pool);
    let repository = Arc::new(DieselAuthRefreshSessionRepository::new(pool.clone()));
    let scope = scope();
    seed_active_session(repository.as_ref(), &scope).await;

    let _event_bus = EnvVarGuard::set("UPDATES_EVENT_BUS_BACKEND", "nats");
    let _event_prefix = EnvVarGuard::set("EVENT_BUS_NATS_SUBJECT_PREFIX", &subject_prefix);
    let _event_js = EnvVarGuard::set("EVENT_BUS_NATS_JETSTREAM", "true");
    assert!(repository
        .revoke_current_session_with_outbox(&scope, "postgres_nats_two_node_contract")
        .await
        .expect("persist PostgreSQL revoked session and two durable intents"));

    let _unreachable_url = EnvVarGuard::set("EVENT_BUS_NATS_URL", "nats://127.0.0.1:1");
    let failed_dispatcher = AuthSessionOutboxDispatcher::new(
        Arc::clone(&repository) as Arc<dyn AuthSessionOutboxRepository>,
        nats_updates_manager(),
    );
    assert_eq!(
        failed_dispatcher
            .dispatch_due(Utc::now(), 10)
            .await
            .unwrap(),
        0
    );
    let retryable = repository
        .list_by_authorization_session(scope.app_id, scope.auth_session_id)
        .await
        .expect("read retryable PostgreSQL intents");
    assert_eq!(retryable.len(), 2);
    assert!(retryable.iter().all(|intent| {
        intent.status == AuthSessionOutboxStatus::Pending
            && intent.retry_count == 1
            && intent
                .last_error
                .as_deref()
                .unwrap_or_default()
                .contains("Basu fallback")
    }));
    drop(_unreachable_url);

    let config = MqConfig::builder()
        .backend(MqBackend::Nats)
        .endpoint(endpoint.clone())
        .client_id(format!(
            "uakweb-auth-session-outbox-postgres-node-two-{run_id}"
        ))
        .nats(NatsConfig {
            subject_prefix: Some(subject_prefix),
            use_jetstream: true,
            ..NatsConfig::default()
        })
        .build()
        .expect("NATS config should be valid");
    let node_two_adapter = Arc::new(
        NatsAdapter::new(&config)
            .await
            .expect("NATS JetStream must be reachable"),
    );
    node_two_adapter
        .create_topic(TOPIC, 1, 1)
        .await
        .expect("create isolated JetStream topic");
    let _reachable_url = EnvVarGuard::set("EVENT_BUS_NATS_URL", &endpoint);

    let node_two_connections = Arc::new(ConnectionManager::new());
    node_two_connections.register_connection_entry(
        scope.user_id,
        Connection::new_with_metadata(
            "revoked-session",
            scope.device_id,
            ConnectionRole::Normal,
            DisconnectSink.start().recipient(),
        )
        .with_authorization_session(scope.app_id, scope.auth_session_id),
    );
    node_two_connections.register_connection_entry(
        scope.user_id,
        Connection::new_with_metadata(
            "sibling-session",
            scope.device_id,
            ConnectionRole::Normal,
            DisconnectSink.start().recipient(),
        )
        .with_authorization_session(scope.app_id, Uuid::new_v4()),
    );

    let recovered_dispatcher = AuthSessionOutboxDispatcher::new(
        Arc::clone(&repository) as Arc<dyn AuthSessionOutboxRepository>,
        nats_updates_manager(),
    );
    assert_eq!(
        recovered_dispatcher
            .dispatch_due(Utc::now() + ChronoDuration::seconds(6), 10)
            .await
            .unwrap(),
        2
    );
    let consumer = WriteEventConsumer::new(
        MqEventConsumerAdapter::new(
            node_two_adapter.clone() as Arc<dyn MessageQueueAdapter>,
            TOPIC,
            Some(format!("auth-session-postgres-node-two-{run_id}")),
        ),
        Arc::new(UpdateStateManager::new()),
        Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
    )
    .with_connection_manager(Arc::clone(&node_two_connections));
    let consumed = tokio::time::timeout(Duration::from_secs(5), async {
        let mut total = 0;
        loop {
            total += consumer.consume_once_async(10).await;
            if total == 2 {
                return total;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("node two must consume both PostgreSQL durable intents");
    assert_eq!(consumed, 2);
    assert!(node_two_connections
        .connection_metadata("revoked-session")
        .is_none());
    assert!(node_two_connections
        .connection_metadata("sibling-session")
        .is_some());

    let delivered = repository
        .list_by_authorization_session(scope.app_id, scope.auth_session_id)
        .await
        .expect("read delivered PostgreSQL intents");
    assert!(delivered.iter().all(
        |intent| intent.status == AuthSessionOutboxStatus::Delivered && intent.retry_count == 1
    ));
    node_two_adapter
        .delete_topic(TOPIC)
        .await
        .expect("delete isolated JetStream topic");
    let mut connection = pool.get().expect("get PostgreSQL cleanup connection");
    sql_query("DELETE FROM auth_session_outbox WHERE app_id = $1")
        .bind::<diesel::sql_types::BigInt, _>(scope.app_id)
        .execute(&mut connection)
        .expect("clean PostgreSQL outbox rows");
    sql_query("DELETE FROM auth_refresh_sessions WHERE app_id = $1")
        .bind::<diesel::sql_types::BigInt, _>(scope.app_id)
        .execute(&mut connection)
        .expect("clean PostgreSQL refresh-session rows");
}
