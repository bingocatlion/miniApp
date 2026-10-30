//! Process-level PostgreSQL recovery contract for the moderation report outbox.
//!
//! `create` and `recover` are intentionally invoked by separate OS processes.

#[cfg(all(feature = "diesel-backend", feature = "mq-nats"))]
mod enabled {
    use std::env;
    use std::sync::Arc;
    use std::time::Duration;

    use chrono::Utc;
    use diesel::connection::SimpleConnection;
    use diesel::r2d2::{ConnectionManager, Pool};
    use im_protocol::server::InMemoryServerStorage;
    use mp_server::db::DbConnection;
    use mp_server::messaging::protocol_server::{ProtocolServer, ProtocolServerConfig};
    use mp_server::mq::{MqBackend, MqConfig, NatsAdapter, NatsConfig, TopicManager};
    use mp_server::repository::diesel_impl::DieselModerationReportOutboxRepository;
    use mp_server::repository::{
        ModerationReportOutboxRepository, ModerationReportOutboxStatus, NewReportEntity,
    };
    use uuid::Uuid;

    const TOPIC: &str = "updates.events";

    fn required(name: &str) -> String {
        env::var(name).unwrap_or_else(|_| panic!("{name} is required"))
    }

    fn repository() -> Arc<DieselModerationReportOutboxRepository> {
        let pool = Pool::builder()
            .max_size(1)
            .build(ConnectionManager::<DbConnection>::new(required(
                "DATABASE_URL",
            )))
            .expect("open isolated PostgreSQL database");
        apply_migrations(&pool);
        Arc::new(DieselModerationReportOutboxRepository::new_postgres(pool))
    }

    fn apply_migrations(pool: &mp_server::db::DbPool) {
        let mut connection = pool.get().expect("get PostgreSQL migration connection");
        for migration in [
            include_str!("../../migrations-im/2026-02-16-000006_create_moderation_reports/up.sql"),
            include_str!("../../migrations-im/2026-07-23-000001_scope_moderation_reports/up.sql"),
            include_str!(
                "../../migrations-im/2026-07-25-000001_create_moderation_report_outbox/up.sql"
            ),
        ] {
            connection
                .batch_execute(migration)
                .expect("apply PostgreSQL moderation outbox migration");
        }
    }

    async fn new_server() -> ProtocolServer {
        let storage = Arc::new(
            mp_server::messaging::protocol_storage::SharedServerStorage::new(Arc::new(
                InMemoryServerStorage::new(),
            )),
        );
        ProtocolServer::new_with_storage(ProtocolServerConfig::default(), storage)
            .await
            .expect("create ProtocolServer")
    }

    async fn create(tenant_id: Uuid, app_id: i64, report_key: &str) {
        let repository = repository();
        let mut server = new_server().await;
        server
            .start()
            .await
            .expect("start create process ProtocolServer");
        let (report, created) = repository
            .create_report_with_outbox(NewReportEntity {
                tenant_id,
                app_id,
                reporter_user_id: Some(42),
                idempotency_key: report_key.to_owned(),
                target_type: "user".to_owned(),
                target_id: Some("99".to_owned()),
                reason: Some("spam".to_owned()),
                details: Some(serde_json::json!({ "source": "postgres-process-restart-contract" })),
            })
            .await
            .expect("persist native PostgreSQL report and intent");
        assert!(created, "first process must create exactly one intent");
        let intents = repository
            .list_by_report(tenant_id, app_id, report.id)
            .await
            .expect("read persisted intent");
        assert_eq!(intents.len(), 1);
        assert_eq!(intents[0].status, ModerationReportOutboxStatus::Pending);
        server
            .request_shutdown()
            .await
            .expect("stop create process ProtocolServer");
        println!("created pid={} report_id={}", std::process::id(), report.id);
    }

    async fn ensure_topic(endpoint: String, subject_prefix: String) {
        let config = MqConfig::builder()
            .backend(MqBackend::Nats)
            .endpoint(endpoint)
            .client_id(format!(
                "uakweb-moderation-postgres-process-contract-{}",
                std::process::id()
            ))
            .nats(NatsConfig {
                subject_prefix: Some(subject_prefix),
                use_jetstream: true,
                ..NatsConfig::default()
            })
            .build()
            .expect("build JetStream config");
        let adapter = NatsAdapter::new(&config).await.expect("connect JetStream");
        adapter
            .create_topic(TOPIC, 1, 1)
            .await
            .expect("create JetStream topic");
    }

    async fn recover(tenant_id: Uuid, app_id: i64, report_id: i64) {
        ensure_topic(
            required("EVENT_BUS_NATS_URL"),
            required("EVENT_BUS_NATS_SUBJECT_PREFIX"),
        )
        .await;
        let repository = repository();
        let mut server = new_server().await;
        server.set_moderation_report_outbox_repository(
            Arc::clone(&repository) as Arc<dyn ModerationReportOutboxRepository>
        );
        server
            .start()
            .await
            .expect("start recovery process ProtocolServer");
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let intents = repository
                    .list_by_report(tenant_id, app_id, report_id)
                    .await
                    .expect("read recovered intent");
                if intents.len() == 1
                    && intents[0].status == ModerationReportOutboxStatus::Delivered
                {
                    assert_eq!(intents[0].retry_count, 0);
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("restarted ProtocolServer must deliver the persisted PostgreSQL intent after JetStream ACK");
        server
            .request_shutdown()
            .await
            .expect("stop recovery process ProtocolServer");
        println!(
            "recovered pid={} report_id={report_id} delivered_at={}",
            std::process::id(),
            Utc::now()
        );
    }

    pub async fn run() {
        let phase = required("MODERATION_REPORT_OUTBOX_PROCESS_PHASE");
        let tenant_id = Uuid::parse_str(&required("MODERATION_REPORT_OUTBOX_TENANT_ID"))
            .expect("parse tenant UUID");
        let app_id = required("MODERATION_REPORT_OUTBOX_APP_ID")
            .parse::<i64>()
            .expect("parse positive app ID");
        assert!(app_id > 0, "app ID must be positive");
        match phase.as_str() {
            "create" => create(tenant_id, app_id, &required("MODERATION_REPORT_OUTBOX_KEY")).await,
            "recover" => {
                recover(
                    tenant_id,
                    app_id,
                    required("MODERATION_REPORT_OUTBOX_REPORT_ID")
                        .parse()
                        .expect("parse report ID"),
                )
                .await
            }
            _ => panic!("unsupported MODERATION_REPORT_OUTBOX_PROCESS_PHASE={phase}"),
        }
    }
}

#[cfg(all(feature = "diesel-backend", feature = "mq-nats"))]
#[tokio::main]
async fn main() {
    enabled::run().await;
}

#[cfg(not(all(feature = "diesel-backend", feature = "mq-nats")))]
fn main() {
    panic!("moderation_report_outbox_postgres_process_contract requires diesel-backend,mq-nats");
}
