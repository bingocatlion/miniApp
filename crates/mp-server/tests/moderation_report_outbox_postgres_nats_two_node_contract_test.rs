#![cfg(all(feature = "diesel-backend", feature = "mq-nats"))]

use std::env;
use std::sync::Arc;
use std::time::Duration;

use chrono::{Duration as ChronoDuration, Utc};
use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager, Pool};
use mp_server::db::DbConnection;
use mp_server::messaging::update_state::UpdateStateManager;
use mp_server::mq::{
    MessageQueueAdapter, MqBackend, MqConfig, NatsAdapter, NatsConfig, TopicManager,
};
use mp_server::repository::diesel_impl::DieselModerationReportOutboxRepository;
use mp_server::repository::{
    ModerationReportOutboxRepository, ModerationReportOutboxStatus, NewReportEntity,
};
use mp_server::services::ModerationReportOutboxDispatcher;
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

fn postgres_pool() -> mp_server::db::DbPool {
    let database_url = env::var("DATABASE_URL")
        .expect("DATABASE_URL is required for PostgreSQL/NATS broker contract");
    Pool::builder()
        .max_size(2)
        .min_idle(Some(0))
        .build(ConnectionManager::<DbConnection>::new(database_url))
        .expect("build native PostgreSQL moderation outbox pool")
}

fn apply_migrations(pool: &mp_server::db::DbPool) {
    let mut connection = pool.get().expect("get PostgreSQL migration connection");
    for migration in [
        include_str!("../migrations-im/2026-02-16-000006_create_moderation_reports/up.sql"),
        include_str!("../migrations-im/2026-07-23-000001_scope_moderation_reports/up.sql"),
        include_str!("../migrations-im/2026-07-25-000001_create_moderation_report_outbox/up.sql"),
    ] {
        connection
            .batch_execute(migration)
            .expect("apply native PostgreSQL moderation outbox migration");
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

/// Proves a PostgreSQL transactionally persisted report intent survives a
/// broker failure and is acknowledged only after real JetStream delivery.
#[tokio::test]
#[ignore = "requires PostgreSQL and NATS JetStream; run moderation-report-outbox-postgres-nats-docker-test.sh"]
async fn postgres_outbox_retries_through_real_nats_and_is_consumed_by_node_two() {
    let endpoint =
        env::var("UAKWEB_TEST_NATS_URL").unwrap_or_else(|_| "nats://127.0.0.1:4222".to_owned());
    let run_id = Uuid::new_v4().simple().to_string();
    let subject_prefix = format!("uakweb.moderation-outbox.postgres.{run_id}");
    let tenant_id = Uuid::new_v4();
    let app_id = 975_000_000 + (Utc::now().timestamp_millis() % 10_000_000);
    let pool = postgres_pool();
    apply_migrations(&pool);
    let repository = Arc::new(DieselModerationReportOutboxRepository::new_postgres(pool));

    let _event_bus = EnvVarGuard::set("UPDATES_EVENT_BUS_BACKEND", "nats");
    let _event_prefix = EnvVarGuard::set("EVENT_BUS_NATS_SUBJECT_PREFIX", &subject_prefix);
    let _event_js = EnvVarGuard::set("EVENT_BUS_NATS_JETSTREAM", "true");

    let (report, created) = repository
        .create_report_with_outbox(NewReportEntity {
            tenant_id,
            app_id,
            reporter_user_id: Some(42),
            idempotency_key: "c".repeat(64),
            target_type: "user".to_owned(),
            target_id: Some("99".to_owned()),
            reason: Some("spam".to_owned()),
            details: Some(serde_json::json!({ "source": "postgres-nats-two-node-contract" })),
        })
        .await
        .expect("persist native PostgreSQL report and durable intent");
    assert!(created);

    let failed_at = Utc::now();
    let unreachable_url = EnvVarGuard::set("EVENT_BUS_NATS_URL", "nats://127.0.0.1:1");
    let failed_dispatcher = ModerationReportOutboxDispatcher::new(
        Arc::clone(&repository) as Arc<dyn ModerationReportOutboxRepository>,
        nats_updates_manager(),
    );
    assert_eq!(
        failed_dispatcher.dispatch_due(failed_at, 10).await.unwrap(),
        0
    );
    let pending = repository
        .list_by_report(tenant_id, app_id, report.id)
        .await
        .expect("read native PostgreSQL retryable intent");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].status, ModerationReportOutboxStatus::Pending);
    assert_eq!(pending[0].retry_count, 1);
    assert!(pending[0]
        .last_error
        .as_deref()
        .unwrap_or_default()
        .contains("Basu fallback"));
    drop(unreachable_url);

    let config = MqConfig::builder()
        .backend(MqBackend::Nats)
        .endpoint(endpoint.clone())
        .client_id(format!(
            "uakweb-moderation-outbox-postgres-node-two-{run_id}"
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

    let recovered_dispatcher = ModerationReportOutboxDispatcher::new(
        Arc::clone(&repository) as Arc<dyn ModerationReportOutboxRepository>,
        nats_updates_manager(),
    );
    assert_eq!(
        recovered_dispatcher
            .dispatch_due(failed_at + ChronoDuration::seconds(6), 10)
            .await
            .expect("PostgreSQL retryable intent should publish through JetStream"),
        1
    );

    let node_two_state = Arc::new(UpdateStateManager::new());
    let node_two_consumer = MqEventConsumerAdapter::new(
        node_two_adapter.clone() as Arc<dyn MessageQueueAdapter>,
        TOPIC,
        Some(format!("moderation-postgres-node-two-{run_id}")),
    );
    let consumer = WriteEventConsumer::new(
        node_two_consumer,
        Arc::clone(&node_two_state),
        Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
    );
    let consumed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let count = consumer.consume_once_async(10).await;
            if count == 1 {
                return count;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("node two must consume the durable PostgreSQL moderation observation");
    assert_eq!(consumed, 1);
    assert!(node_two_state.get_state_for_app_user(app_id, 42).is_none());
    assert!(node_two_state.updates_since(42, 0).updates.is_empty());
    assert!(node_two_state
        .qts_updates_since_for_app_device(app_id, 42, 0, 0)
        .updates
        .is_empty());
    assert!(consumer.dead_letters().is_empty());

    let delivered = repository
        .list_by_report(tenant_id, app_id, report.id)
        .await
        .expect("read delivered native PostgreSQL intent");
    assert_eq!(delivered[0].status, ModerationReportOutboxStatus::Delivered);
    assert_eq!(delivered[0].retry_count, 1);
    node_two_adapter
        .delete_topic(TOPIC)
        .await
        .expect("delete isolated JetStream topic");
}
