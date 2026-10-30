//! Process-level PostgreSQL recovery contract for authorization-policy events.
//!
//! Each phase is run in a separate operating-system process: create a durable
//! intent, retry while JetStream is stopped, then recover it after restart.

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
    use mp_server::repository::diesel_impl::PostgresAuthorizationPolicyRepository;
    use mp_server::repository::{
        AuthorizationPolicyEventOutboxRepository, AuthorizationPolicyEventOutboxStatus,
        AuthorizationPolicyRepository, AuthorizationPolicyScope,
    };
    use uuid::Uuid;

    const TOPIC: &str = "updates.events";

    fn required(name: &str) -> String {
        env::var(name).unwrap_or_else(|_| panic!("{name} is required"))
    }

    fn scope() -> AuthorizationPolicyScope {
        AuthorizationPolicyScope {
            tenant_id: Uuid::parse_str(&required("AUTHORIZATION_POLICY_POSTGRES_TENANT_ID"))
                .expect("parse tenant UUID"),
            app_id: required("AUTHORIZATION_POLICY_POSTGRES_APP_ID")
                .parse()
                .expect("parse app ID"),
            user_id: required("AUTHORIZATION_POLICY_POSTGRES_USER_ID")
                .parse()
                .expect("parse user ID"),
        }
    }

    fn repository() -> Arc<PostgresAuthorizationPolicyRepository> {
        let pool = Pool::builder()
            .max_size(2)
            .build(ConnectionManager::<DbConnection>::new(required(
                "DATABASE_URL",
            )))
            .expect("open isolated PostgreSQL database");
        let mut connection = pool.get().expect("get PostgreSQL migration connection");
        for migration in [
            include_str!("../../migrations/2026-05-05-000025_create_auth_refresh_sessions/up.sql"),
            include_str!("../../migrations/2026-07-14-000026_create_auth_session_outbox/up.sql"),
            include_str!("../../migrations-im/2026-08-04-000025_create_authorization_policies/up.sql"),
            include_str!("../../migrations-im/2026-08-06-000026_create_authorization_policy_event_outbox/up.sql"),
        ] {
            connection
                .batch_execute(migration)
                .expect("apply PostgreSQL authorization-policy migrations");
        }
        Arc::new(PostgresAuthorizationPolicyRepository::new(pool))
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
                "uakweb-policy-postgres-process-contract-{}",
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

    async fn create(scope: AuthorizationPolicyScope) {
        let repository = repository();
        let outcome = repository
            .set_policy_and_revoke_expired_sessions(&scope, None, 30, Uuid::new_v4(), Utc::now())
            .await
            .expect("persist native PostgreSQL policy event")
            .expect("initial PostgreSQL policy must commit");
        let intents = repository
            .policy_event_outbox_repository()
            .list_by_policy(&scope, outcome.policy.version)
            .await
            .expect("read pending durable policy event");
        assert_eq!(intents.len(), 1);
        assert_eq!(
            intents[0].status,
            AuthorizationPolicyEventOutboxStatus::Pending
        );
        println!(
            "created pid={} policy_version={}",
            std::process::id(),
            outcome.policy.version
        );
    }

    async fn wait_for_status(
        events: &impl AuthorizationPolicyEventOutboxRepository,
        scope: &AuthorizationPolicyScope,
        status: AuthorizationPolicyEventOutboxStatus,
        require_retry: bool,
    ) {
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                let intents = events
                    .list_by_policy(scope, 1)
                    .await
                    .expect("read PostgreSQL policy-event delivery state");
                if intents.len() == 1
                    && intents[0].status == status
                    && (!require_retry || intents[0].retry_count == 1)
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("PostgreSQL policy-event dispatcher must reach expected durable state");
    }

    async fn fail_publish(scope: AuthorizationPolicyScope) {
        let repository = repository();
        let outbox = repository.policy_event_outbox_repository();
        let mut server = new_server().await;
        server.set_authorization_policy_event_outbox_repository(
            Arc::new(outbox) as Arc<dyn AuthorizationPolicyEventOutboxRepository>
        );
        server
            .start()
            .await
            .expect("start broker-outage ProtocolServer");
        wait_for_status(
            &repository.policy_event_outbox_repository(),
            &scope,
            AuthorizationPolicyEventOutboxStatus::Pending,
            true,
        )
        .await;
        server
            .request_shutdown()
            .await
            .expect("stop broker-outage ProtocolServer");
        println!("failed_publish pid={}", std::process::id());
    }

    async fn recover(scope: AuthorizationPolicyScope) {
        ensure_topic(
            required("EVENT_BUS_NATS_URL"),
            required("EVENT_BUS_NATS_SUBJECT_PREFIX"),
        )
        .await;
        let repository = repository();
        let outbox = repository.policy_event_outbox_repository();
        let mut server = new_server().await;
        server.set_authorization_policy_event_outbox_repository(
            Arc::new(outbox) as Arc<dyn AuthorizationPolicyEventOutboxRepository>
        );
        server.start().await.expect("start node-two ProtocolServer");
        wait_for_status(
            &repository.policy_event_outbox_repository(),
            &scope,
            AuthorizationPolicyEventOutboxStatus::Delivered,
            true,
        )
        .await;
        server
            .request_shutdown()
            .await
            .expect("stop node-two ProtocolServer");
        println!("recovered pid={}", std::process::id());
    }

    pub async fn run() {
        let scope = scope();
        assert!(scope.app_id > 0 && scope.user_id > 0);
        match required("AUTHORIZATION_POLICY_POSTGRES_PROCESS_PHASE").as_str() {
            "create" => create(scope).await,
            "fail_publish" => fail_publish(scope).await,
            "recover" => recover(scope).await,
            phase => panic!("unsupported AUTHORIZATION_POLICY_POSTGRES_PROCESS_PHASE={phase}"),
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
    panic!("authorization_policy_postgres_process_contract requires diesel-backend,mq-nats");
}
