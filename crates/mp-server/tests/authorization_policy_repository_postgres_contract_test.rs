#![cfg(feature = "diesel-backend")]
//! PostgreSQL-only authorization-policy behaviour (transaction rollback). The backend-generic policy, policy-event
//! outbox and expiry contracts run on PostgreSQL and ScyllaDB in storage_parity_contract_test (ADR-0022 O-6).

use std::env;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{Duration as ChronoDuration, Utc};
use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::sql_types::{BigInt, Integer, Text};
use diesel::{sql_query, OptionalExtension, RunQueryDsl};
use mp_server::db::DbConnection;
use mp_server::repository::diesel_impl::{
    DieselAuthRefreshSessionRepository, PostgresAuthorizationPolicyRepository,
};
use mp_server::repository::{
    AuthRefreshSessionRepository, AuthSessionScope, AuthorizationPolicyRepository,
    AuthorizationPolicyScope, NewAuthRefreshSessionEntity,
};
use uuid::Uuid;

fn postgres_pool() -> Option<mp_server::db::DbPool> {
    let database_url = match env::var("DATABASE_URL") {
        Ok(value) => value,
        Err(_) if env::var("AUTHORIZATION_POLICY_POSTGRES_REQUIRED").as_deref() == Ok("1") => {
            panic!("DATABASE_URL is required for the PostgreSQL authorization-policy contract")
        }
        Err(_) => return None,
    };
    Some(
        Pool::builder()
            .max_size(2)
            .min_idle(Some(0))
            .build(ConnectionManager::<DbConnection>::new(database_url))
            .expect("build PostgreSQL contract pool"),
    )
}

fn unique_app_id() -> i64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time must be after the unix epoch")
        .as_millis() as i64;
    970_000_000 + (millis % 10_000_000) + i64::from(std::process::id() % 10_000)
}

fn apply_schema(pool: &mp_server::db::DbPool) {
    let mut connection = pool.get().expect("get PostgreSQL migration connection");
    for migration in [
        include_str!("../migrations/2026-05-05-000025_create_auth_refresh_sessions/up.sql"),
        include_str!("../migrations/2026-07-14-000026_create_auth_session_outbox/up.sql"),
        include_str!("../migrations-im/2026-08-04-000025_create_authorization_policies/up.sql"),
        include_str!(
            "../migrations-im/2026-08-06-000026_create_authorization_policy_event_outbox/up.sql"
        ),
        include_str!(
            "../migrations-im/2026-08-09-000027_create_authorization_policy_expiry/up.sql"
        ),
    ] {
        connection
            .batch_execute(migration)
            .expect("apply PostgreSQL authorization-policy migration");
    }
}

/// The outbox lease is intentionally global, so each contract test needs a
/// clean queue instead of accidentally claiming an earlier test's event.
fn reset_contract_tables(pool: &mp_server::db::DbPool) {
    let mut connection = pool
        .get()
        .expect("get PostgreSQL contract reset connection");
    connection
        .batch_execute(
            "TRUNCATE TABLE \
             auth_session_outbox, authorization_policy_event_outbox, authorization_policy_audit, \
             authorization_policy_expiry, authorization_policies, auth_refresh_sessions",
        )
        .expect("reset PostgreSQL authorization-policy contract tables");
}

fn policy_scope(app_id: i64) -> AuthorizationPolicyScope {
    AuthorizationPolicyScope {
        tenant_id: Uuid::new_v4(),
        app_id,
        user_id: app_id + 1,
    }
}

fn session_scope(policy: &AuthorizationPolicyScope, device_offset: i64) -> AuthSessionScope {
    AuthSessionScope {
        tenant_id: policy.tenant_id,
        app_id: policy.app_id,
        user_id: policy.user_id,
        device_id: policy.app_id + device_offset,
        protocol_session_id: policy.app_id + 10_000 + device_offset,
        auth_session_id: Uuid::new_v4(),
    }
}

async fn seed_session(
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
            token_prefix: "postgres-policy".to_string(),
            user_agent: None,
            platform_id: None,
            ip: None,
            expires_at: Utc::now() + ChronoDuration::days(365),
        })
        .await
        .expect("seed PostgreSQL authorization session");
}

fn set_last_seen_at(
    pool: &mp_server::db::DbPool,
    token_hash: &str,
    last_seen_at: chrono::DateTime<Utc>,
) {
    let mut connection = pool.get().expect("get PostgreSQL connection");
    sql_query(
        "UPDATE auth_refresh_sessions SET last_seen_at = $1::timestamptz WHERE token_hash = $2",
    )
    .bind::<diesel::sql_types::Text, _>(last_seen_at.to_rfc3339())
    .bind::<diesel::sql_types::Text, _>(token_hash)
    .execute(&mut connection)
    .expect("set PostgreSQL session last seen time");
}

/// Audit row shape; the rollback test only checks that no row exists.
#[allow(dead_code)]
#[derive(diesel::QueryableByName)]
struct AuditRow {
    #[diesel(sql_type = Integer)]
    old_ttl_days: i32,
    #[diesel(sql_type = Integer)]
    new_ttl_days: i32,
    #[diesel(sql_type = BigInt)]
    policy_version: i64,
    #[diesel(sql_type = Text)]
    actor_session_id: String,
}

fn load_audit_row(
    pool: &mp_server::db::DbPool,
    scope: &AuthorizationPolicyScope,
) -> Option<AuditRow> {
    let mut connection = pool.get().expect("get PostgreSQL audit connection");
    sql_query(
        "SELECT old_ttl_days, new_ttl_days, policy_version, actor_session_id::text AS actor_session_id \
         FROM authorization_policy_audit \
         WHERE tenant_id = $1::uuid AND app_id = $2 AND user_id = $3",
    )
    .bind::<Text, _>(scope.tenant_id.to_string())
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .get_result::<AuditRow>(&mut connection)
    .optional()
    .expect("load PostgreSQL policy audit row")
}

fn count_scope_outbox_rows(pool: &mp_server::db::DbPool, scope: &AuthSessionScope) -> i64 {
    let mut connection = pool.get().expect("get PostgreSQL outbox count connection");
    sql_query(
        "SELECT COUNT(*) AS count FROM auth_session_outbox \
         WHERE tenant_id = $1::uuid AND app_id = $2 AND user_id = $3 AND device_id = $4 \
           AND protocol_session_id = $5 AND auth_session_id = $6::uuid",
    )
    .bind::<Text, _>(scope.tenant_id.to_string())
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<BigInt, _>(scope.device_id)
    .bind::<BigInt, _>(scope.protocol_session_id)
    .bind::<Text, _>(scope.auth_session_id.to_string())
    .get_result::<CountRow>(&mut connection)
    .expect("count PostgreSQL scoped outbox rows")
    .count
}

#[derive(diesel::QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[tokio::test]
async fn should_roll_back_postgres_policy_audit_and_session_revocation_when_outbox_write_fails() {
    let Some(pool) = postgres_pool() else {
        eprintln!("skipping PostgreSQL authorization-policy contract: DATABASE_URL not set");
        return;
    };
    apply_schema(&pool);
    reset_contract_tables(&pool);
    let policies = PostgresAuthorizationPolicyRepository::new(pool.clone());
    let sessions = DieselAuthRefreshSessionRepository::new(pool.clone());
    let primary = policy_scope(unique_app_id());
    let actor_session_id = Uuid::new_v4();
    let initial = policies
        .compare_and_set(&primary, None, 90, actor_session_id)
        .await
        .expect("create PostgreSQL policy")
        .expect("initial policy must match absence");
    let expired = session_scope(&primary, 100);
    let token_hash = format!("postgres-policy-rollback-{}", expired.auth_session_id);
    seed_session(&sessions, &expired, token_hash.clone()).await;
    let now = Utc::now();
    set_last_seen_at(&pool, &token_hash, now - ChronoDuration::days(2));
    {
        let mut connection = pool.get().expect("get PostgreSQL trigger connection");
        connection
            .batch_execute(
                "CREATE OR REPLACE FUNCTION fail_authorization_policy_outbox() \
                 RETURNS trigger LANGUAGE plpgsql AS $$ \
                 BEGIN RAISE EXCEPTION 'forced authorization-policy outbox failure'; END; $$; \
                 CREATE TRIGGER fail_authorization_policy_outbox \
                 BEFORE INSERT ON auth_session_outbox \
                 FOR EACH ROW EXECUTE FUNCTION fail_authorization_policy_outbox();",
            )
            .expect("install failing PostgreSQL outbox trigger");
    }

    let error = policies
        .set_policy_and_revoke_expired_sessions(
            &primary,
            Some(initial.version),
            1,
            actor_session_id,
            now,
        )
        .await
        .expect_err("outbox write failure must abort the PostgreSQL aggregate transaction");

    assert!(matches!(
        error,
        mp_server::repository::RepositoryError::Query(_)
    ));
    assert_eq!(policies.get(&primary).await.unwrap(), Some(initial));
    assert!(sessions
        .find_active_by_scope(&expired)
        .await
        .unwrap()
        .is_some());
    assert!(load_audit_row(&pool, &primary).is_none());
    assert_eq!(count_scope_outbox_rows(&pool, &expired), 0);
}
