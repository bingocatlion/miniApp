//! Process-level PostgreSQL recovery contract for the authorization-session outbox.
//!
//! The runner invokes `create`, `fail_publish`, and `recover` in separate
//! operating-system processes so recovery cannot reuse in-process worker state.

#[cfg(all(feature = "diesel-backend", feature = "mq-nats"))]
mod enabled {
    use std::env;
    use std::sync::Arc;
    use std::time::Duration;

    use chrono::{Duration as ChronoDuration, Utc};
    use diesel::connection::SimpleConnection;
    use diesel::r2d2::{ConnectionManager, Pool};
    use im_protocol::server::InMemoryServerStorage;
    use mp_server::db::DbConnection;
    use mp_server::messaging::protocol_server::{ProtocolServer, ProtocolServerConfig};
    use mp_server::mq::{MqBackend, MqConfig, NatsAdapter, NatsConfig, TopicManager};
    use mp_server::repository::diesel_impl::DieselAuthRefreshSessionRepository;
    use mp_server::repository::{
        AuthRefreshSessionRepository, AuthSessionOutboxRepository, AuthSessionOutboxStatus,
        AuthSessionScope, NewAuthRefreshSessionEntity,
    };
    use uuid::Uuid;

    const TOPIC: &str = "updates.events";

    fn required(name: &str) -> String {
        env::var(name).unwrap_or_else(|_| panic!("{name} is required"))
    }

    fn repository() -> Arc<DieselAuthRefreshSessionRepository> {
        let pool = Pool::builder()
            .max_size(1)
            .build(ConnectionManager::<DbConnection>::new(required(
                "DATABASE_URL",
            )))
            .expect("open isolated PostgreSQL database");
        let mut connection = pool.get().expect("get PostgreSQL migration connection");
        for migration in [
            include_str!("../../migrations/2026-05-05-000025_create_auth_refresh_sessions/up.sql"),
            include_str!("../../migrations/2026-07-14-000026_create_auth_session_outbox/up.sql"),
        ] {
            connection
                .batch_execute(migration)
                .expect("apply isolated auth-session migration");
        }
        Arc::new(DieselAuthRefreshSessionRepository::new(pool))
    }

    fn scope() -> AuthSessionScope {
        AuthSessionScope {
            tenant_id: Uuid::parse_str(&required("AUTH_SESSION_OUTBOX_TENANT_ID"))
                .expect("parse tenant UUID"),
            app_id: required("AUTH_SESSION_OUTBOX_APP_ID")
                .parse()
                .expect("parse positive app ID"),
            user_id: required("AUTH_SESSION_OUTBOX_USER_ID")
                .parse()
                .expect("parse positive user ID"),
            device_id: required("AUTH_SESSION_OUTBOX_DEVICE_ID")
                .parse()
                .expect("parse positive device ID"),
            protocol_session_id: required("AUTH_SESSION_OUTBOX_PROTOCOL_SESSION_ID")
                .parse()
                .expect("parse positive protocol session ID"),
            auth_session_id: Uuid::parse_str(&required("AUTH_SESSION_OUTBOX_AUTH_SESSION_ID"))
                .expect("parse authorization session UUID"),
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

    async fn ensure_topic(endpoint: String, subject_prefix: String) {
        let config = MqConfig::builder()
            .backend(MqBackend::Nats)
            .endpoint(endpoint)
            .client_id(format!(
                "uakweb-auth-session-postgres-process-contract-{}",
                std::process::id()
            ))
            .nats(NatsConfig {
                subject_prefix: Some(subject_prefix),
                use_jetstream: true,
                ..NatsConfig::default()
            })
            .build()
            .expect("build JetStream config");
        NatsAdapter::new(&config)
            .await
            .expect("connect JetStream")
            .create_topic(TOPIC, 1, 1)
            .await
            .expect("create isolated JetStream topic");
    }

    async fn create(scope: AuthSessionScope) {
        let repository = repository();
        let mut server = new_server().await;
        server.start().await.expect("start create ProtocolServer");
        repository
            .upsert(NewAuthRefreshSessionEntity {
                tenant_id: scope.tenant_id,
                app_id: scope.app_id,
                user_id: scope.user_id,
                device_id: scope.device_id,
                protocol_session_id: scope.protocol_session_id,
                auth_session_id: scope.auth_session_id,
                token_hash: format!("postgres-process-restart-{}", scope.auth_session_id),
                token_prefix: "postgres-process-restart".to_owned(),
                user_agent: None,
                platform_id: None,
                ip: None,
                expires_at: Utc::now() + ChronoDuration::days(1),
            })
            .await
            .expect("seed native PostgreSQL authorization session");
        assert!(repository
            .revoke_current_session_with_outbox(&scope, "postgres_process_restart_contract")
            .await
            .expect("persist native PostgreSQL revoke and intents"));
        let intents = repository
            .list_by_authorization_session(scope.app_id, scope.auth_session_id)
            .await
            .expect("read durable pending intents");
        assert_eq!(intents.len(), 2);
        assert!(intents.iter().all(
            |event| event.status == AuthSessionOutboxStatus::Pending && event.retry_count == 0
        ));
        server
            .request_shutdown()
            .await
            .expect("stop create ProtocolServer");
        println!(
            "created pid={} app_id={} auth_session_id={}",
            std::process::id(),
            scope.app_id,
            scope.auth_session_id
        );
    }

    async fn recover(scope: AuthSessionScope) {
        ensure_topic(
            required("EVENT_BUS_NATS_URL"),
            required("EVENT_BUS_NATS_SUBJECT_PREFIX"),
        )
        .await;
        let repository = repository();
        let mut server = new_server().await;
        server.set_auth_session_outbox_repository(
            Arc::clone(&repository) as Arc<dyn AuthSessionOutboxRepository>
        );
        server.start().await.expect("start recovery ProtocolServer");
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let intents = repository
                    .list_by_authorization_session(scope.app_id, scope.auth_session_id)
                    .await
                    .expect("read recovery delivery state");
                if intents.len() == 2
                    && intents.iter().all(|event| {
                        event.status == AuthSessionOutboxStatus::Delivered && event.retry_count == 1
                    })
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("restarted ProtocolServer must ACK-deliver both PostgreSQL logout intents");
        server
            .request_shutdown()
            .await
            .expect("stop recovery ProtocolServer");
        println!(
            "recovered pid={} app_id={} auth_session_id={} delivered_at={}",
            std::process::id(),
            scope.app_id,
            scope.auth_session_id,
            Utc::now()
        );
    }

    async fn fail_publish(scope: AuthSessionScope) {
        let repository = repository();
        let mut server = new_server().await;
        server.set_auth_session_outbox_repository(
            Arc::clone(&repository) as Arc<dyn AuthSessionOutboxRepository>
        );
        server.start().await.expect("start failing ProtocolServer");
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let intents = repository
                    .list_by_authorization_session(scope.app_id, scope.auth_session_id)
                    .await
                    .expect("read failed delivery state");
                if intents.len() == 2
                    && intents.iter().all(|event| {
                        event.status == AuthSessionOutboxStatus::Pending
                            && event.retry_count == 1
                            && event.last_error.is_some()
                    })
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("failing ProtocolServer must persist retryable PostgreSQL logout intents");
        server
            .request_shutdown()
            .await
            .expect("stop failing ProtocolServer");
        println!(
            "failed_publish pid={} app_id={} auth_session_id={}",
            std::process::id(),
            scope.app_id,
            scope.auth_session_id
        );
    }

    pub async fn run() {
        let scope = scope();
        assert!(scope.app_id > 0 && scope.user_id > 0 && scope.device_id > 0);
        assert!(scope.protocol_session_id > 0);
        match required("AUTH_SESSION_OUTBOX_PROCESS_PHASE").as_str() {
            "create" => create(scope).await,
            "fail_publish" => fail_publish(scope).await,
            "recover" => recover(scope).await,
            phase => panic!("unsupported AUTH_SESSION_OUTBOX_PROCESS_PHASE={phase}"),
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
    panic!("auth_session_outbox_postgres_process_contract requires diesel-backend,mq-nats");
}
