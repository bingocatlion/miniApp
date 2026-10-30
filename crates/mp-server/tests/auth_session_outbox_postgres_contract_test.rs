#![cfg(feature = "diesel-backend")]

use std::env;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{Duration as ChronoDuration, Utc};
use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::{sql_query, Connection, QueryableByName, RunQueryDsl};
use mp_server::db::DbConnection;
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

fn postgres_pool() -> Option<mp_server::db::DbPool> {
    let database_url = match env::var("DATABASE_URL") {
        Ok(value) => value,
        Err(_) if env::var("AUTH_SESSION_OUTBOX_POSTGRES_REQUIRED").as_deref() == Ok("1") => {
            panic!("DATABASE_URL is required for PostgreSQL auth-session outbox contract")
        }
        Err(_) => return None,
    };
    let manager = ConnectionManager::<DbConnection>::new(database_url);
    Some(
        Pool::builder()
            .max_size(2)
            .min_idle(Some(0))
            .build(manager)
            .expect("build PostgreSQL contract pool"),
    )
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
    let Some(pool) = postgres_pool() else {
        eprintln!("skipping PostgreSQL auth-session outbox contract: DATABASE_URL not set");
        return;
    };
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
    let Some(pool) = postgres_pool() else {
        eprintln!("skipping PostgreSQL auth-session outbox contract: DATABASE_URL not set");
        return;
    };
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
