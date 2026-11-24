//! PostgreSQL policy-event two-node ownership contract.

#[cfg(all(feature = "diesel-backend", feature = "mq-nats"))]
mod enabled {
    use std::env;
    use std::sync::Arc;
    use std::time::Duration;

    use diesel::connection::SimpleConnection;
    use diesel::r2d2::{ConnectionManager, Pool};
    use im_protocol::server::InMemoryServerStorage;
    use mp_server::db::DbConnection;
    use mp_server::messaging::protocol_server::{ProtocolServer, ProtocolServerConfig};
    use mp_server::repository::diesel_impl::PostgresAuthorizationPolicyRepository;
    use mp_server::repository::{
        AuthorizationPolicyEventOutboxRepository, AuthorizationPolicyEventOutboxStatus,
        AuthorizationPolicyRepository, AuthorizationPolicyScope,
    };
    use uuid::Uuid;

    fn required(name: &str) -> String {
        env::var(name).unwrap_or_else(|_| panic!("{name} is required"))
    }

    fn scope() -> AuthorizationPolicyScope {
        AuthorizationPolicyScope {
            tenant_id: Uuid::parse_str(&required("AUTHORIZATION_POLICY_POSTGRES_TENANT_ID"))
                .expect("tenant UUID"),
            app_id: required("AUTHORIZATION_POLICY_POSTGRES_APP_ID")
                .parse()
                .expect("app id"),
            user_id: required("AUTHORIZATION_POLICY_POSTGRES_USER_ID")
                .parse()
                .expect("user id"),
        }
    }

    fn repository() -> Arc<PostgresAuthorizationPolicyRepository> {
        let pool = Pool::builder()
            .max_size(2)
            .build(ConnectionManager::<DbConnection>::new(required(
                "DATABASE_URL",
            )))
            .expect("postgres pool");
        let mut connection = pool.get().expect("migration connection");
        for migration in [
            include_str!("../../migrations/2026-05-05-000025_create_auth_refresh_sessions/up.sql"),
            include_str!("../../migrations/2026-07-14-000026_create_auth_session_outbox/up.sql"),
            include_str!("../../migrations-im/2026-08-04-000025_create_authorization_policies/up.sql"),
            include_str!("../../migrations-im/2026-08-06-000026_create_authorization_policy_event_outbox/up.sql"),
        ] {
            connection.batch_execute(migration).expect("apply migrations");
        }
        Arc::new(PostgresAuthorizationPolicyRepository::new(pool))
    }

    async fn server_with_events(
        repository: Arc<PostgresAuthorizationPolicyRepository>,
    ) -> ProtocolServer {
        let storage = Arc::new(
            mp_server::messaging::protocol_storage::SharedServerStorage::new(Arc::new(
                InMemoryServerStorage::new(),
            )),
        );
        let mut server = ProtocolServer::new_with_storage(ProtocolServerConfig::default(), storage)
            .await
            .expect("create ProtocolServer");
        let events = repository.policy_event_outbox_repository();
        server.set_authorization_policy_event_outbox_repository(
            Arc::new(events) as Arc<dyn AuthorizationPolicyEventOutboxRepository>
        );
        server
    }

    async fn create(scope: AuthorizationPolicyScope) {
        let repository = repository();
        let outcome = repository
            .set_policy_and_revoke_expired_sessions(
                &scope,
                None,
                30,
                Uuid::new_v4(),
                chrono::Utc::now(),
            )
            .await
            .expect("create policy")
            .expect("policy commit");
        assert_eq!(outcome.policy.version, 1);
        println!("created pid={} policy_version=1", std::process::id());
    }

    async fn node_a_claim(_scope: AuthorizationPolicyScope) {
        let repository = repository();
        let mut server = server_with_events(Arc::clone(&repository)).await;
        // Start the real lifecycle before the explicit lease probe. The probe
        // leaves the lease fenced while this node remains alive.
        server.start().await.expect("start node-a ProtocolServer");
        let events = repository.policy_event_outbox_repository();
        let claimed = events
            .claim_due(
                "postgres-policy-node-a",
                chrono::Utc::now(),
                Duration::from_secs(3),
                1,
            )
            .await
            .expect("node-a claim");
        assert_eq!(claimed.len(), 1);
        assert_eq!(
            claimed[0].status,
            AuthorizationPolicyEventOutboxStatus::Leased
        );
        assert!(claimed[0].lease_token.is_some());
        println!(
            "node_a_claimed pid={} event_id={}",
            std::process::id(),
            claimed[0].event_id
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
        server.request_shutdown().await.expect("stop node-a");
    }

    async fn node_b_probe(scope: AuthorizationPolicyScope) {
        let repository = repository();
        let mut server = server_with_events(Arc::clone(&repository)).await;
        server.start().await.expect("start node-b ProtocolServer");
        let events = repository.policy_event_outbox_repository();
        let claimed = events
            .claim_due(
                "postgres-policy-node-b",
                chrono::Utc::now(),
                Duration::from_secs(3),
                1,
            )
            .await
            .expect("node-b probe");
        assert!(
            claimed.is_empty(),
            "node-b must not steal an active node-a lease"
        );
        println!("node_b_probe pid={} claimed=0", std::process::id());
        server.request_shutdown().await.expect("stop node-b");
        let _ = scope;
    }

    async fn recover(scope: AuthorizationPolicyScope) {
        let repository = repository();
        let events = repository.policy_event_outbox_repository();
        let mut server = server_with_events(Arc::clone(&repository)).await;
        server
            .start()
            .await
            .expect("start recovery node-b ProtocolServer");
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                let rows = events
                    .list_by_policy(&scope, 1)
                    .await
                    .expect("read recovery state");
                if rows.len() == 1
                    && rows[0].status == AuthorizationPolicyEventOutboxStatus::Delivered
                {
                    assert!(rows[0].delivered_at.is_some());
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("node-b must recover after lease expiry");
        server
            .request_shutdown()
            .await
            .expect("stop recovery node-b");
        println!("recovered pid={}", std::process::id());
    }

    pub async fn run() {
        let scope = scope();
        match required("AUTHORIZATION_POLICY_POSTGRES_TWO_NODE_PHASE").as_str() {
            "create" => create(scope).await,
            "node_a_claim" => node_a_claim(scope).await,
            "node_b_probe" => node_b_probe(scope).await,
            "recover" => recover(scope).await,
            phase => panic!("unsupported phase {phase}"),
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
    panic!("requires diesel-backend,mq-nats");
}
