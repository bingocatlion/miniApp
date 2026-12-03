#![cfg(feature = "diesel-backend")]

use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{Duration as ChronoDuration, Utc};
use diesel::connection::SimpleConnection;
use diesel::{sql_query, Connection, QueryableByName, RunQueryDsl};
use mp_server::repository::diesel_impl::DieselAuthRefreshSessionRepository;
use mp_server::repository::{
    AuthRefreshSessionRepository, AuthSessionOutboxRepository, AuthSessionOutboxStatus,
    AuthSessionScope, NewAuthRefreshSessionEntity,
};
use uuid::Uuid;

#[derive(QueryableByName)]
struct PostgresPlanRow {
    #[diesel(sql_type = diesel::sql_types::Text)]
    #[diesel(column_name = "QUERY PLAN")]
    plan: String,
}

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

/// Fresh migrated throwaway database per test (tests/support/pg_test_db.rs): `claim_due` is node-global, so the
/// two contracts must not share outbox rows. A missing DATABASE_URL fails the contract instead of skipping it.
fn postgres_pool(label: &str) -> mp_server::db::DbPool {
    pg_test_db::fresh_pool(label, 2)
}

fn unique_app_id() -> i64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before unix epoch")
        .as_millis() as i64;
    990_000_000 + (millis % 10_000_000) + i64::from(std::process::id() % 10_000)
}

fn prepare_outbox_schema(pool: &mp_server::db::DbPool) {
    let mut connection = pool.get().expect("get PostgreSQL migration connection");
    for migration in [
        include_str!("../migrations/2026-05-05-000025_create_auth_refresh_sessions/up.sql"),
        include_str!("../migrations/2026-07-14-000026_create_auth_session_outbox/up.sql"),
    ] {
        connection
            .batch_execute(migration)
            .expect("apply PostgreSQL auth-session contract migration");
    }
}

fn clear_previous_contract_rows(pool: &mp_server::db::DbPool) {
    let mut connection = pool
        .get()
        .expect("get PostgreSQL contract cleanup connection");
    sql_query("DELETE FROM auth_session_outbox WHERE payload_reason = 'postgres_contract'")
        .execute(&mut connection)
        .expect("clear interrupted PostgreSQL outbox contract rows");
    sql_query("DELETE FROM auth_refresh_sessions WHERE token_hash LIKE 'postgres-outbox-%'")
        .execute(&mut connection)
        .expect("clear interrupted PostgreSQL refresh-session contract rows");
}

async fn seed_active_session(
    repository: &DieselAuthRefreshSessionRepository,
    scope: &AuthSessionScope,
    token_hash: String,
) {
    repository
        .upsert(NewAuthRefreshSessionEntity {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            user_id: scope.user_id,
            device_id: scope.device_id,
            protocol_session_id: scope.protocol_session_id,
            auth_session_id: scope.auth_session_id,
            token_hash,
            token_prefix: "postgres-outbox".to_string(),
            user_agent: None,
            platform_id: None,
            ip: None,
            expires_at: Utc::now() + ChronoDuration::days(1),
        })
        .await
        .expect("seed active PostgreSQL session");
}

/// Exercises tenant mutations and worker claims through the normal non-owner PostgreSQL role.
#[tokio::test]
async fn auth_session_outbox_methods_carry_tenant_predicates() {
    use diesel::{
        pg::PgConnection,
        r2d2::{ConnectionManager, Pool},
    };
    use mp_server::{assert_tenant_predicate, db::DbPool, repository::RepositoryError};

    let database = pg_test_db::fresh_database_url("auth_outbox_rls_scope");
    let mut owner = PgConnection::establish(&database).unwrap();
    let scope = AuthSessionScope {
        tenant_id: Uuid::now_v7(),
        app_id: 91,
        user_id: 201,
        device_id: 301,
        protocol_session_id: 401,
        auth_session_id: Uuid::now_v7(),
    };
    let other = AuthSessionScope {
        tenant_id: Uuid::now_v7(),
        user_id: 202,
        auth_session_id: Uuid::now_v7(),
        ..scope.clone()
    };
    let login = format!("auth_outbox_scope_{}", Uuid::new_v4().simple());
    owner.batch_execute(&format!(
        "CREATE ROLE {login} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_identity_app TO {login};
         INSERT INTO public.auth_refresh_sessions (token_hash,tenant_id,app_id,user_id,device_id,protocol_session_id,auth_session_id,token_prefix,expires_at) VALUES
         ('outbox-scope-a','{}',91,201,301,401,'{}','fixture',now()+interval '1 hour'),
         ('outbox-scope-b','{}',91,202,301,401,'{}','fixture',now()+interval '1 hour');",
         scope.tenant_id, scope.auth_session_id, other.tenant_id, other.auth_session_id,
    )).unwrap();
    let mut url = reqwest::Url::parse(&database).unwrap();
    url.set_username(&login).unwrap();
    url.set_password(None).unwrap();
    let pool: DbPool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::new(url.as_str()))
        .unwrap();
    let outbox = DieselAuthRefreshSessionRepository::new(pool.clone());
    let dispatcher = "outbox-scope-worker";
    let lease = std::time::Duration::from_secs(30);

    assert_tenant_predicate!(pool, {
        let wrong_scope = AuthSessionScope {
            tenant_id: other.tenant_id,
            ..scope.clone()
        };
        assert!(!outbox
            .revoke_current_session_with_outbox(&wrong_scope, "logout")
            .await
            .unwrap());
        assert!(outbox
            .revoke_current_session_with_outbox(&scope, "logout")
            .await
            .unwrap());
        assert!(outbox
            .revoke_current_session_with_outbox(&other, "logout")
            .await
            .unwrap());
        assert!(!outbox
            .revoke_current_session_with_outbox(&scope, "logout")
            .await
            .unwrap());
        owner
            .batch_execute(
                "DELETE FROM public.auth_refresh_sessions WHERE token_hash='outbox-scope-a'",
            )
            .unwrap();
        let intents = outbox
            .list_by_authorization_session(scope.app_id, scope.auth_session_id)
            .await
            .unwrap();
        assert_eq!(intents.len(), 2);
        assert!(intents
            .iter()
            .all(|intent| intent.tenant_id == scope.tenant_id));
        assert!(outbox
            .list_by_authorization_session(scope.app_id + 1, scope.auth_session_id)
            .await
            .unwrap()
            .is_empty());
        let now = Utc::now();
        assert!(outbox.claim_due(dispatcher, now, lease, 4).await.is_err());
        owner
            .batch_execute(&format!(
                "GRANT mp_platform_worker TO {login} WITH INHERIT FALSE, SET TRUE"
            ))
            .unwrap();
        let claimed = outbox.claim_due(dispatcher, now, lease, 4).await.unwrap();
        assert_eq!(claimed.len(), 4);
        assert_eq!(
            claimed
                .iter()
                .filter(|event| event.tenant_id == scope.tenant_id)
                .count(),
            2
        );
        assert_eq!(
            claimed
                .iter()
                .filter(|event| event.tenant_id == other.tenant_id)
                .count(),
            2
        );
        let item = &claimed[0];
        let token = item.lease_token.unwrap().to_string();
        assert!(matches!(
            outbox
                .mark_delivered(item.app_id + 1, item.event_id, dispatcher, &token)
                .await,
            Err(RepositoryError::NotFound(_))
        ));
        outbox
            .mark_delivery_failed(
                item.app_id,
                item.event_id,
                dispatcher,
                &token,
                "fixture failure",
                now + ChronoDuration::seconds(2),
            )
            .await
            .unwrap();
        let retried = outbox
            .claim_due(dispatcher, now + ChronoDuration::seconds(3), lease, 4)
            .await
            .unwrap();
        assert_eq!(retried.len(), 1);
        assert_eq!(retried[0].event_id, item.event_id);
        assert_eq!(retried[0].retry_count, 1);
        assert!(matches!(
            outbox
                .mark_delivered(item.app_id, item.event_id, dispatcher, &token)
                .await,
            Err(RepositoryError::NotFound(_))
        ));
        outbox
            .mark_delivered(
                item.app_id,
                item.event_id,
                dispatcher,
                &retried[0].lease_token.unwrap().to_string(),
            )
            .await
            .unwrap();
        assert!(outbox
            .list_by_authorization_session(item.app_id, item.auth_session_id)
            .await
            .unwrap()
            .iter()
            .any(|event| event.event_id == item.event_id
                && event.status == AuthSessionOutboxStatus::Delivered));
    });
    assert!(
        mp_server::repository::diesel_impl::tenant_tx::current_tenant(&mut pool.get().unwrap())
            .unwrap()
            .is_none()
    );
}

fn assert_scope_query_uses_app_auth_index(
    connection: &mut mp_server::db::DbConnection,
    scope: &AuthSessionScope,
) {
    connection
        .transaction::<_, diesel::result::Error, _>(|connection| {
            sql_query("SET LOCAL enable_seqscan = off").execute(connection)?;
            let plan = sql_query(
                "EXPLAIN (COSTS OFF) SELECT token_hash FROM auth_refresh_sessions \
                 WHERE app_id = $1 AND auth_session_id = $2::uuid",
            )
            .bind::<diesel::sql_types::BigInt, _>(scope.app_id)
            .bind::<diesel::sql_types::Text, _>(scope.auth_session_id.to_string())
            .load::<PostgresPlanRow>(connection)?
            .into_iter()
            .map(|row| row.plan)
            .collect::<Vec<_>>()
            .join("\n");
            assert!(
                plan.contains("idx_auth_refresh_sessions_app_auth"),
                "scope lookup must use app/auth-session index, got:\n{plan}"
            );
            Ok(())
        })
        .expect("explain PostgreSQL app/auth-session scope lookup");
}

#[tokio::test]
async fn postgres_outbox_revoke_claim_and_lease_cas_contract() {
    let pool = postgres_pool("auth_outbox_cas");
    prepare_outbox_schema(&pool);
    // `claim_due` is intentionally node-global. Remove rows left by an
    // interrupted earlier run so this isolated contract owns its due batch.
    clear_previous_contract_rows(&pool);

    let app_id = unique_app_id();
    let scope = AuthSessionScope {
        tenant_id: Uuid::new_v4(),
        app_id,
        user_id: app_id + 1,
        device_id: app_id + 2,
        protocol_session_id: app_id + 3,
        auth_session_id: Uuid::new_v4(),
    };
    let repository = DieselAuthRefreshSessionRepository::new(pool.clone());
    seed_active_session(&repository, &scope, format!("postgres-outbox-{app_id}")).await;
    assert_scope_query_uses_app_auth_index(
        &mut pool.get().expect("get PostgreSQL query-plan connection"),
        &scope,
    );

    assert!(repository
        .revoke_current_session_with_outbox(&scope, "postgres_contract")
        .await
        .expect("atomically revoke and persist intents"));
    assert!(!repository
        .validate_active(&scope)
        .await
        .expect("revoked PostgreSQL session is inactive"));
    let intents = repository
        .list_by_authorization_session(app_id, scope.auth_session_id)
        .await
        .expect("read PostgreSQL outbox intents");
    assert_eq!(intents.len(), 2);
    assert!(intents
        .iter()
        .all(|intent| intent.status == AuthSessionOutboxStatus::Pending));

    let claimed = repository
        .claim_due(
            "postgres-contract",
            Utc::now(),
            std::time::Duration::from_secs(30),
            2,
        )
        .await
        .expect("claim PostgreSQL outbox intents with row locks");
    assert_eq!(claimed.len(), 2);
    let first = claimed.first().expect("first claimed intent");
    repository
        .mark_delivered(
            app_id,
            first.event_id,
            "postgres-contract",
            &first.lease_token.expect("lease token").to_string(),
        )
        .await
        .expect("acknowledge PostgreSQL leased intent by CAS");

    let persisted = repository
        .list_by_authorization_session(app_id, scope.auth_session_id)
        .await
        .expect("read delivered PostgreSQL intent");
    assert_eq!(
        persisted
            .iter()
            .filter(|intent| intent.status == AuthSessionOutboxStatus::Delivered)
            .count(),
        1
    );

    let mut connection = pool.get().expect("get cleanup connection");
    sql_query("DELETE FROM auth_session_outbox WHERE app_id = $1")
        .bind::<diesel::sql_types::BigInt, _>(app_id)
        .execute(&mut connection)
        .expect("clean PostgreSQL outbox rows");
    sql_query("DELETE FROM auth_refresh_sessions WHERE app_id = $1")
        .bind::<diesel::sql_types::BigInt, _>(app_id)
        .execute(&mut connection)
        .expect("clean PostgreSQL refresh session rows");
}

/// AUTH-005/006: an exact logout scope must not revoke sibling devices or apps,
/// and an idempotent retry must not create a second durable side effect.
#[tokio::test]
async fn postgres_logout_scope_isolated_across_app_and_device_and_is_idempotent() {
    let pool = postgres_pool("auth_outbox_scope");
    prepare_outbox_schema(&pool);
    clear_previous_contract_rows(&pool);

    let app_a = unique_app_id();
    let tenant_id = Uuid::new_v4();
    let user_id = app_a + 1;
    let target = AuthSessionScope {
        tenant_id,
        app_id: app_a,
        user_id,
        device_id: app_a + 2,
        protocol_session_id: app_a + 3,
        auth_session_id: Uuid::new_v4(),
    };
    let sibling_device = AuthSessionScope {
        device_id: app_a + 4,
        protocol_session_id: app_a + 5,
        auth_session_id: Uuid::new_v4(),
        ..target.clone()
    };
    let sibling_app = AuthSessionScope {
        app_id: app_a + 10_000_000,
        protocol_session_id: app_a + 6,
        auth_session_id: Uuid::new_v4(),
        ..target.clone()
    };
    let repository = DieselAuthRefreshSessionRepository::new(pool.clone());
    seed_active_session(&repository, &target, format!("postgres-target-{app_a}")).await;
    seed_active_session(
        &repository,
        &sibling_device,
        format!("postgres-sibling-device-{app_a}"),
    )
    .await;
    seed_active_session(
        &repository,
        &sibling_app,
        format!("postgres-sibling-app-{app_a}"),
    )
    .await;
    assert_scope_query_uses_app_auth_index(
        &mut pool.get().expect("get PostgreSQL query-plan connection"),
        &target,
    );

    assert!(repository
        .revoke_current_session_with_outbox(&target, "postgres_scope_contract")
        .await
        .expect("revoke target PostgreSQL session"));
    assert!(!repository
        .revoke_current_session_with_outbox(&target, "postgres_scope_contract")
        .await
        .expect("repeat PostgreSQL logout is idempotent"));
    assert!(!repository
        .validate_active(&target)
        .await
        .expect("target is inactive"));
    assert!(repository
        .validate_active(&sibling_device)
        .await
        .expect("same-app sibling device remains active"));
    assert!(repository
        .validate_active(&sibling_app)
        .await
        .expect("same-user sibling app remains active"));
    assert_eq!(
        repository
            .list_by_authorization_session(target.app_id, target.auth_session_id)
            .await
            .expect("target outbox intents")
            .len(),
        2
    );
    assert!(repository
        .list_by_authorization_session(sibling_device.app_id, sibling_device.auth_session_id)
        .await
        .expect("sibling-device outbox intents")
        .is_empty());
    assert!(repository
        .list_by_authorization_session(sibling_app.app_id, sibling_app.auth_session_id)
        .await
        .expect("sibling-app outbox intents")
        .is_empty());

    let mut connection = pool.get().expect("get cleanup connection");
    for scope in [&target, &sibling_device, &sibling_app] {
        sql_query("DELETE FROM auth_session_outbox WHERE app_id = $1")
            .bind::<diesel::sql_types::BigInt, _>(scope.app_id)
            .execute(&mut connection)
            .expect("clean PostgreSQL outbox rows");
        sql_query("DELETE FROM auth_refresh_sessions WHERE app_id = $1")
            .bind::<diesel::sql_types::BigInt, _>(scope.app_id)
            .execute(&mut connection)
            .expect("clean PostgreSQL refresh session rows");
    }
}

// f2 task 7.5: the shared RLS cases for public.auth_session_outbox.
#[macro_use]
#[path = "support/tenant_rls_cases.rs"]
mod tenant_rls_cases;

tenant_rls_shared_cases! {
    auth_session_outbox_rls,
    table: "public.auth_session_outbox",
    role: "mp_identity_app",
    key: "tenant_id",
    seed: |t: uuid::Uuid, n: i64| format!("INSERT INTO public.auth_session_outbox (event_id, tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id, event_kind, payload_reason, status, next_attempt_at_ms, created_at_ms) VALUES ('{}', '{t}', 1, {n}, 1, 1, '{}', 'revoke', 'logout', 'pending', 0, 0)", uuid::Uuid::from_u128(0xe0_0000 + n as u128), uuid::Uuid::from_u128(0xe1_0000 + n as u128)),
}
