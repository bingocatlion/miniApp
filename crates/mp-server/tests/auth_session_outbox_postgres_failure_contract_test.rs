#![cfg(feature = "diesel-backend")]

use std::env;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{Duration as ChronoDuration, Utc};
use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::{sql_query, RunQueryDsl};
use mp_server::db::DbConnection;
use mp_server::errors::ErrorCode;
use mp_server::repository::diesel_impl::DieselAuthRefreshSessionRepository;
use mp_server::repository::{
    AuthRefreshSessionRepository, AuthSessionOutboxRepository, AuthSessionScope,
    NewAuthRefreshSessionEntity,
};
use mp_server::services::auth::AuthService;
use std::sync::Arc;
use uuid::Uuid;

fn database_url() -> Option<String> {
    match env::var("DATABASE_URL") {
        Ok(value) => Some(value),
        Err(_)
            if env::var("AUTH_SESSION_OUTBOX_POSTGRES_FAILURE_REQUIRED").as_deref() == Ok("1") =>
        {
            panic!("DATABASE_URL is required for the PostgreSQL Outbox failure contract")
        }
        Err(_) => None,
    }
}

fn pool(database_url: &str, max_size: u32, timeout: Duration) -> mp_server::db::DbPool {
    Pool::builder()
        .max_size(max_size)
        .min_idle(Some(0))
        .connection_timeout(timeout)
        .build(ConnectionManager::<DbConnection>::new(database_url))
        .expect("build PostgreSQL contract pool")
}

fn unique_app_id() -> i64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before unix epoch")
        .as_millis() as i64;
    970_000_000 + (millis % 10_000_000) + i64::from(std::process::id() % 10_000)
}

fn prepare_schema(pool: &mp_server::db::DbPool) {
    let mut connection = pool.get().expect("get PostgreSQL migration connection");
    for migration in [
        include_str!("../migrations/2026-05-05-000025_create_auth_refresh_sessions/up.sql"),
        include_str!("../migrations/2026-07-14-000026_create_auth_session_outbox/up.sql"),
    ] {
        connection
            .batch_execute(migration)
            .expect("apply PostgreSQL auth-session Outbox migration");
    }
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
            token_prefix: "postgres-outbox-failure".to_string(),
            user_agent: None,
            platform_id: None,
            ip: None,
            expires_at: Utc::now() + ChronoDuration::days(1),
        })
        .await
        .expect("seed active PostgreSQL session");
}

fn cleanup_scope(pool: &mp_server::db::DbPool, app_id: i64) {
    let mut connection = pool.get().expect("get PostgreSQL cleanup connection");
    sql_query("DELETE FROM auth_session_outbox WHERE app_id = $1")
        .bind::<diesel::sql_types::BigInt, _>(app_id)
        .execute(&mut connection)
        .expect("clean PostgreSQL Outbox rows");
    sql_query("DELETE FROM auth_refresh_sessions WHERE app_id = $1")
        .bind::<diesel::sql_types::BigInt, _>(app_id)
        .execute(&mut connection)
        .expect("clean PostgreSQL refresh-session rows");
}

#[tokio::test]
async fn postgres_native_outbox_pool_exhaustion_maps_to_service_unavailable_without_revoking() {
    let Some(database_url) = database_url() else {
        eprintln!("skipping PostgreSQL Outbox failure contract: DATABASE_URL not set");
        return;
    };
    let seed_pool = pool(&database_url, 2, Duration::from_secs(2));
    prepare_schema(&seed_pool);

    let app_id = unique_app_id();
    let scope = AuthSessionScope {
        tenant_id: Uuid::new_v4(),
        app_id,
        user_id: app_id + 1,
        device_id: app_id + 2,
        protocol_session_id: app_id + 3,
        auth_session_id: Uuid::new_v4(),
    };
    let seed_repository = DieselAuthRefreshSessionRepository::new(seed_pool.clone());
    seed_active_session(
        &seed_repository,
        &scope,
        format!("postgres-outbox-failure-{app_id}"),
    )
    .await;

    let constrained_pool = pool(&database_url, 1, Duration::from_millis(250));
    let repository = Arc::new(DieselAuthRefreshSessionRepository::new(
        constrained_pool.clone(),
    ));
    let auth = AuthService::new().with_auth_session_outbox_repository(repository.clone());
    let held_connection = constrained_pool
        .get()
        .expect("hold the only PostgreSQL Outbox connection");

    assert_eq!(
        auth.revoke_current_session_with_outbox(&scope, "test_pool_exhaustion")
            .await,
        Err(ErrorCode::ServiceUnavailable),
        "native PostgreSQL Outbox pool failure must fail closed at the service boundary"
    );
    drop(held_connection);

    assert!(
        seed_repository
            .validate_active(&scope)
            .await
            .expect("read PostgreSQL session after releasing held connection"),
        "a failed Outbox transaction must not revoke the authorization session"
    );
    assert!(
        seed_repository
            .list_by_authorization_session(scope.app_id, scope.auth_session_id)
            .await
            .expect("read PostgreSQL Outbox after releasing held connection")
            .is_empty(),
        "a failed Outbox transaction must not leave partial delivery intents"
    );
    cleanup_scope(&seed_pool, app_id);
}
