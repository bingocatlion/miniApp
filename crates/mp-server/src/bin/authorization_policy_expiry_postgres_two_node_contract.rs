//! PostgreSQL natural-expiry lease recovery contract.

#[cfg(feature = "diesel-backend")]
mod enabled {
    use std::env;
    use std::sync::Arc;
    use std::time::Duration;

    use diesel::connection::SimpleConnection;
    use diesel::r2d2::{ConnectionManager, Pool};
    use diesel::RunQueryDsl;
    use mp_server::db::{DbConnection, DbPool};
    use mp_server::messaging::protocol_server::{ProtocolServer, ProtocolServerConfig};
    use mp_server::repository::diesel_impl::{
        DieselAuthRefreshSessionRepository, PostgresAuthorizationPolicyRepository,
    };
    use mp_server::repository::{
        AuthRefreshSessionRepository, AuthSessionScope, AuthorizationPolicyExpiryRepository,
        AuthorizationPolicyRepository, AuthorizationPolicyScope, NewAuthRefreshSessionEntity,
    };
    use uuid::Uuid;

    fn required(name: &str) -> String {
        env::var(name).unwrap_or_else(|_| panic!("{name} is required"))
    }

    fn scope() -> AuthorizationPolicyScope {
        AuthorizationPolicyScope {
            tenant_id: Uuid::parse_str(&required("AUTHORIZATION_POLICY_EXPIRY_POSTGRES_TENANT_ID"))
                .expect("tenant UUID"),
            app_id: required("AUTHORIZATION_POLICY_EXPIRY_POSTGRES_APP_ID")
                .parse()
                .expect("app id"),
            user_id: required("AUTHORIZATION_POLICY_EXPIRY_POSTGRES_USER_ID")
                .parse()
                .expect("user id"),
        }
    }

    fn session(scope: &AuthorizationPolicyScope) -> AuthSessionScope {
        AuthSessionScope {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            user_id: scope.user_id,
            device_id: 7,
            protocol_session_id: 8,
            auth_session_id: Uuid::parse_str(&required(
                "AUTHORIZATION_POLICY_EXPIRY_POSTGRES_SESSION_ID",
            ))
            .expect("session UUID"),
        }
    }

    fn pool() -> DbPool {
        Pool::builder()
            .max_size(2)
            .build(ConnectionManager::<DbConnection>::new(required(
                "DATABASE_URL",
            )))
            .expect("PostgreSQL expiry pool")
    }

    fn apply_migrations(pool: &DbPool) {
        let mut connection = pool.get().expect("PostgreSQL migration connection");
        for migration in [
            include_str!("../../migrations/2026-05-05-000025_create_auth_refresh_sessions/up.sql"),
            include_str!("../../migrations/2026-07-14-000026_create_auth_session_outbox/up.sql"),
            include_str!("../../migrations-im/2026-08-04-000025_create_authorization_policies/up.sql"),
            include_str!("../../migrations-im/2026-08-06-000026_create_authorization_policy_event_outbox/up.sql"),
            include_str!("../../migrations-im/2026-08-09-000027_create_authorization_policy_expiry/up.sql"),
        ] {
            connection.batch_execute(migration).expect("apply migration");
        }
    }

    async fn create_expired(scope: AuthorizationPolicyScope) {
        let pool = pool();
        apply_migrations(&pool);
        let repository = Arc::new(PostgresAuthorizationPolicyRepository::new(pool.clone()));
        repository
            .compare_and_set(&scope, None, 1, Uuid::new_v4())
            .await
            .expect("create policy")
            .expect("initial policy commit");
        let sessions = DieselAuthRefreshSessionRepository::new(pool.clone());
        let target = session(&scope);
        sessions
            .upsert(NewAuthRefreshSessionEntity {
                tenant_id: target.tenant_id,
                app_id: target.app_id,
                user_id: target.user_id,
                device_id: target.device_id,
                protocol_session_id: target.protocol_session_id,
                auth_session_id: target.auth_session_id,
                token_hash: "expiry-postgres-two-node-target".to_string(),
                token_prefix: "expiry-postgres-two-node".to_string(),
                user_agent: None,
                platform_id: None,
                ip: None,
                expires_at: chrono::Utc::now() + chrono::Duration::days(30),
            })
            .await
            .expect("seed active session");
        let mut connection = pool.get().expect("PostgreSQL session connection");
        diesel::sql_query(
            "UPDATE auth_refresh_sessions SET last_seen_at = $1::timestamptz WHERE token_hash = $2",
        )
        .bind::<diesel::sql_types::Text, _>(
            (chrono::Utc::now() - chrono::Duration::days(2)).to_rfc3339(),
        )
        .bind::<diesel::sql_types::Text, _>("expiry-postgres-two-node-target")
        .execute(&mut connection)
        .expect("make session naturally expired");
        println!("created pid={}", std::process::id());
    }

    async fn node_a_claim(scope: AuthorizationPolicyScope) {
        let repository = PostgresAuthorizationPolicyRepository::new(pool());
        let claimed = repository
            .policy_expiry_repository()
            .claim_due(
                "postgres-expiry-node-a",
                chrono::Utc::now(),
                Duration::from_secs(3),
                1,
            )
            .await
            .expect("node-a expiry claim");
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].scope, scope);
        println!(
            "node_a_claimed pid={} lease_token={}",
            std::process::id(),
            claimed[0].lease_token
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    async fn node_b_probe() {
        let repository = PostgresAuthorizationPolicyRepository::new(pool());
        let claimed = repository
            .policy_expiry_repository()
            .claim_due(
                "postgres-expiry-node-b",
                chrono::Utc::now(),
                Duration::from_secs(3),
                1,
            )
            .await
            .expect("node-b expiry probe");
        assert!(
            claimed.is_empty(),
            "node-b must not steal active expiry lease"
        );
        println!("node_b_probe pid={} claimed=0", std::process::id());
    }

    async fn recover(scope: AuthorizationPolicyScope) {
        let pool = pool();
        let repository = Arc::new(PostgresAuthorizationPolicyRepository::new(pool.clone()));
        let target = session(&scope);
        let sessions = DieselAuthRefreshSessionRepository::new(pool);
        let expiry = Arc::new(repository.policy_expiry_repository());
        let mut server = ProtocolServer::new(ProtocolServerConfig::default())
            .await
            .expect("create recovery ProtocolServer");
        server.set_authorization_policy_expiry_repository(
            expiry as Arc<dyn AuthorizationPolicyExpiryRepository>,
        );
        server
            .start_shared()
            .await
            .expect("start recovery ProtocolServer");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if !sessions
                    .validate_active(&target)
                    .await
                    .expect("read recovered session state")
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("node-b ProtocolServer must recover expired lease and revoke target");
        server
            .request_shutdown()
            .await
            .expect("stop recovery ProtocolServer");
        println!(
            "recovered pid={} node={}",
            std::process::id(),
            required("UPDATES_CLUSTER_NODE_ID")
        );
    }

    pub async fn run() {
        let policy_scope = scope();
        match required("AUTHORIZATION_POLICY_EXPIRY_POSTGRES_TWO_NODE_PHASE").as_str() {
            "create_expired" => create_expired(policy_scope).await,
            "node_a_claim" => node_a_claim(policy_scope).await,
            "node_b_probe" => node_b_probe().await,
            "recover" => recover(policy_scope).await,
            phase => panic!("unsupported PostgreSQL expiry two-node phase {phase}"),
        }
    }
}

#[cfg(feature = "diesel-backend")]
#[tokio::main]
async fn main() {
    enabled::run().await;
}

#[cfg(not(feature = "diesel-backend"))]
fn main() {
    panic!("authorization_policy_expiry_postgres_two_node_contract requires diesel-backend");
}
