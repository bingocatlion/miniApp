//! Ported from the upstream PostgreSQL contract test (migration S2, decision Q7-A): same assertions and the same
//! setup SQL, run against a throwaway, fully migrated PostgreSQL database (tests/support/pg_test_db.rs) with
//! foreign-key enforcement relaxed exactly like PostgreSQL's default `foreign_keys = OFF`.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use chrono::{Duration as ChronoDuration, Utc};
use diesel::prelude::*;
use diesel::sql_types::Text;
use mp_server::repository::diesel_impl::DieselAuthRefreshSessionRepository;
use mp_server::repository::{AuthRefreshSessionRepository, NewAuthRefreshSessionEntity};
use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tracing_subscriber::fmt::MakeWriter;
use uuid::Uuid;

#[derive(Clone, Default)]
struct CapturedLogs {
    bytes: Arc<Mutex<Vec<u8>>>,
}

impl CapturedLogs {
    /// Captured JSON log text with the per-event `"timestamp":"…"` field removed: the timestamp is not log
    /// content, and its digits (e.g. `…47.770127Z`) can collide with the IDs the sanitization asserts reject.
    fn text(&self) -> String {
        let bytes = self.bytes.lock().expect("captured logs mutex poisoned");
        let raw = String::from_utf8(bytes.clone()).expect("captured logs should be utf-8");
        strip_json_timestamps(&raw)
    }
}

/// Removes every `"timestamp":"<value>",` member emitted by the tracing JSON formatter.
fn strip_json_timestamps(raw: &str) -> String {
    const KEY: &str = "\"timestamp\":\"";
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find(KEY) {
        out.push_str(&rest[..start]);
        let after = &rest[start + KEY.len()..];
        let end = after.find('"').map(|i| i + 1).unwrap_or(after.len());
        let mut tail = &after[end..];
        if let Some(stripped) = tail.strip_prefix(',') {
            tail = stripped;
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

struct CapturedLogWriter {
    bytes: Arc<Mutex<Vec<u8>>>,
}

impl Write for CapturedLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes
            .lock()
            .expect("captured logs mutex poisoned")
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for CapturedLogs {
    type Writer = CapturedLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        CapturedLogWriter {
            bytes: Arc::clone(&self.bytes),
        }
    }
}

/// Original PostgreSQL setup SQL (tables already exist from migrations; seed rows are inserted).
/// Serializes the tests in this binary: the slow-query test installs a thread-local tracing subscriber,
/// and a concurrently running test can register the same `repository_slow_query` callsite on another
/// thread without a subscriber, caching `Interest::never` (tracing callsite cache). Pre-existing race in the
/// SQLite original, exposed by PostgreSQL latency.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Checks all refresh operations using the serving role and a reused RLS connection.
#[tokio::test]
#[allow(clippy::await_holding_lock)] // This suite serializes its repository trace collector.
async fn refresh_repository_methods_carry_tenant_predicates() {
    use diesel::{
        connection::SimpleConnection,
        r2d2::{ConnectionManager, Pool},
    };
    use mp_server::{
        assert_tenant_predicate,
        db::DbPool,
        repository::{
            AuthRefreshSessionFilter, AuthSessionScope, DevicePushTokenScope, Pagination,
            RepositoryError,
        },
    };

    let _serial = SERIAL.lock().unwrap_or_else(|error| error.into_inner());
    let database = pg_test_db::fresh_database_url("auth_refresh_scope");
    let mut owner = PgConnection::establish(&database).unwrap();
    let tenant = Uuid::now_v7();
    let foreign = Uuid::now_v7();
    let scope = AuthSessionScope {
        tenant_id: tenant,
        app_id: 31,
        user_id: 501,
        device_id: 601,
        protocol_session_id: 701,
        auth_session_id: Uuid::now_v7(),
    };
    let other = AuthSessionScope {
        tenant_id: foreign,
        user_id: 502,
        auth_session_id: Uuid::now_v7(),
        ..scope.clone()
    };
    let login = format!("refresh_scope_{}", Uuid::new_v4().simple());
    owner.batch_execute(&format!(
        "CREATE ROLE {login} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_identity_app TO {login};
         INSERT INTO public.tenants (id,name,domain) VALUES ('{tenant}','Refresh tenant','refresh.fixture.test');
         INSERT INTO public.auth_refresh_sessions (token_hash,tenant_id,app_id,user_id,device_id,protocol_session_id,auth_session_id,token_prefix,expires_at) VALUES
         ('scope-hash-a','{tenant}',31,501,601,701,'{}','scope-prefix',now()+interval '1 hour'),
         ('scope-hash-b','{foreign}',31,502,601,701,'{}','scope-prefix',now()+interval '1 hour');",
        scope.auth_session_id, other.auth_session_id,
    )).unwrap();
    let mut runtime = reqwest::Url::parse(&database).unwrap();
    runtime.set_username(&login).unwrap();
    runtime.set_password(None).unwrap();
    let pool: DbPool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::new(runtime.as_str()))
        .unwrap();
    let repo = DieselAuthRefreshSessionRepository::new(pool.clone());

    assert_tenant_predicate!(pool, {
        let active = repo
            .find_active_by_scope(&scope)
            .await
            .unwrap()
            .expect("the serving role must read its exact refresh scope");
        assert_eq!(active.tenant_id, tenant);
        assert!(!repo
            .validate_active(&AuthSessionScope {
                tenant_id: foreign,
                ..scope.clone()
            })
            .await
            .unwrap());
        let device = DevicePushTokenScope {
            tenant_id: tenant,
            app_id: 31,
            user_id: 501,
            device_id: 601,
        };
        assert!(repo.has_active_device_owner(&device).await.unwrap());
        assert!(!repo
            .has_active_device_owner(&DevicePushTokenScope {
                tenant_id: foreign,
                ..device
            })
            .await
            .unwrap());
        assert!(repo.touch("scope-hash-a").await.unwrap());
        assert!(!repo.touch("missing-hash").await.unwrap());
        assert!(matches!(
            repo.get_by_token_prefix("scope-prefix").await,
            Err(RepositoryError::Query(_))
        ));
        assert_eq!(
            repo.get_by_token_prefix("scope-hash-a")
                .await
                .unwrap()
                .unwrap()
                .tenant_id,
            tenant
        );
        let attempted = NewAuthRefreshSessionEntity {
            tenant_id: tenant,
            app_id: 31,
            user_id: 501,
            device_id: 602,
            protocol_session_id: 702,
            auth_session_id: Uuid::now_v7(),
            token_hash: "scope-hash-a2".into(),
            token_prefix: "another-prefix".into(),
            expires_at: Utc::now() + ChronoDuration::hours(1),
            user_agent: None,
            platform_id: None,
            ip: None,
        };
        assert!(repo
            .upsert(NewAuthRefreshSessionEntity {
                token_hash: "scope-hash-b".into(),
                ..attempted.clone()
            })
            .await
            .is_err());
        assert_eq!(repo.upsert(attempted).await.unwrap().tenant_id, tenant);
        let page = Pagination::new(1, 20);
        let local = repo
            .list(
                AuthRefreshSessionFilter {
                    tenant_id: Some(tenant),
                    ..Default::default()
                },
                page.clone(),
            )
            .await
            .unwrap();
        assert_eq!(local.total, 2);
        assert!(local
            .items
            .iter()
            .all(|session| session.tenant_id == tenant));
        assert!(repo
            .list(AuthRefreshSessionFilter::default(), page.clone())
            .await
            .is_err());
        owner
            .batch_execute(&format!(
                "GRANT mp_ops_readonly TO {login} WITH INHERIT FALSE, SET TRUE"
            ))
            .unwrap();
        assert_eq!(
            repo.list(AuthRefreshSessionFilter::default(), page)
                .await
                .unwrap()
                .total,
            3
        );
        assert!(repo.revoke_current_session(&scope, "logout").await.unwrap());
        assert!(!repo.revoke_current_session(&scope, "logout").await.unwrap());
        assert!(!repo.validate_active(&scope).await.unwrap());
        assert!(repo.revoke_by_hash("scope-hash-a2").await.unwrap());
        assert!(!repo.revoke_by_hash("scope-hash-a2").await.unwrap());
        assert_eq!(repo.revoke_for_user(501).await.unwrap(), 0);
        assert!(repo.validate_active(&other).await.unwrap());
        assert_eq!(repo.revoke_for_user(502).await.unwrap(), 1);

        // Older session rows can share a numeric account ID across tenant boundaries.
        let alias = AuthSessionScope {
            tenant_id: foreign,
            auth_session_id: Uuid::now_v7(),
            ..scope.clone()
        };
        let restored = AuthSessionScope {
            auth_session_id: Uuid::now_v7(),
            ..scope.clone()
        };
        owner.batch_execute(&format!(
            "INSERT INTO public.auth_refresh_sessions (token_hash,tenant_id,app_id,user_id,device_id,protocol_session_id,auth_session_id,token_prefix,expires_at) VALUES
             ('scope-alias','{foreign}',31,501,601,701,'{}','alias',now()+interval '1 hour'),
             ('scope-restored','{tenant}',31,501,601,701,'{}','restored',now()+interval '1 hour');",
            alias.auth_session_id, restored.auth_session_id,
        )).unwrap();
        assert!(matches!(
            repo.revoke_for_user(501).await,
            Err(RepositoryError::Query(_))
        ));
        owner.batch_execute(&format!("INSERT INTO public.users (id,tenant_id,username,email,password_hash) VALUES (501,'{tenant}','refresh-owner','refresh@fixture.test','fixture')")).unwrap();
        assert_eq!(repo.revoke_for_user(501).await.unwrap(), 1);
        assert!(!repo.validate_active(&restored).await.unwrap());
        assert!(repo.validate_active(&alias).await.unwrap());
    });
    assert!(
        mp_server::repository::diesel_impl::tenant_tx::current_tenant(&mut pool.get().unwrap())
            .unwrap()
            .is_none()
    );
}

const SETUP_SQL: &str = r#""#;

fn pg_pool() -> mp_server::db::DbPool {
    // max_size(1) is kept so slow-query tests can hold the only connection.
    pg_test_db::fresh_pool_with_setup("auth_refresh_session", 1, SETUP_SQL)
}

#[derive(QueryableByName)]
struct PgIndexName {
    #[diesel(sql_type = Text)]
    name: String,
}

#[tokio::test]
// Test-only: the std Mutex serializes env/DB state for the whole async test body by design.
#[allow(clippy::await_holding_lock)]
async fn postgres_auth_refresh_session_schema_creates_exact_scope_indexes() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let pool = pg_pool();
    let repo = DieselAuthRefreshSessionRepository::new(pool.clone());
    repo.upsert(NewAuthRefreshSessionEntity {
        tenant_id: Uuid::new_v4(),
        app_id: 1001,
        user_id: 424242,
        device_id: 2002,
        protocol_session_id: 3003,
        auth_session_id: Uuid::new_v4(),
        token_hash: "schema-index-refresh-token-hash".to_string(),
        token_prefix: "schema-index".to_string(),
        user_agent: None,
        platform_id: None,
        ip: None,
        expires_at: Utc::now() + ChronoDuration::days(7),
    })
    .await
    .expect("refresh session schema initialization should succeed");

    let mut connection = pool.get().expect("get postgres connection");
    let indexes = diesel::sql_query(
        // PostgreSQL catalog equivalent of the PostgreSQL `postgres_master` index listing.
        "SELECT indexname AS name FROM pg_indexes WHERE tablename = 'auth_refresh_sessions'",
    )
    .load::<PgIndexName>(&mut connection)
    .expect("list auth refresh session indexes")
    .into_iter()
    .map(|index| index.name)
    .collect::<Vec<_>>();

    assert!(
        indexes
            .iter()
            .any(|name| name == "idx_auth_refresh_sessions_app_auth"),
        "schema must enforce one authorization session per app: {indexes:?}"
    );
    assert!(
        indexes
            .iter()
            .any(|name| name == "idx_auth_refresh_sessions_scope"),
        "schema must index complete session scope: {indexes:?}"
    );
}

#[test]
fn postgres_auth_refresh_session_repository_real_diesel_path_emits_slow_query_log() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let previous_threshold = std::env::var("AUTH_REFRESH_SESSION_REPOSITORY_SLOW_QUERY_MS").ok();
    std::env::set_var("AUTH_REFRESH_SESSION_REPOSITORY_SLOW_QUERY_MS", "1");

    let tenant_id =
        Uuid::parse_str("018fd2ea-1b4c-7c11-8b77-00000000af01").expect("tenant id should be valid");
    let captured = CapturedLogs::default();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(captured.clone())
        .finish();

    let result = tracing::subscriber::with_default(subscriber, || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("build auth refresh session repository test runtime");
        let pool = pg_pool();
        let held_connection = pool.get().expect("hold postgres connection");
        let release_handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            drop(held_connection);
        });

        let repo = DieselAuthRefreshSessionRepository::new(pool);
        let result = runtime.block_on(repo.upsert(NewAuthRefreshSessionEntity {
            tenant_id,
            app_id: 1001,
            user_id: 424242,
            device_id: 2002,
            protocol_session_id: 3003,
            auth_session_id: Uuid::new_v4(),
            token_hash: "commercial-launch-refresh-token-hash".to_string(),
            token_prefix: "commercial-pr".to_string(),
            user_agent: Some("Commercial Launch Browser/1.0".to_string()),
            platform_id: Some("ios-commercial-launch".to_string()),
            ip: Some("203.0.113.42".to_string()),
            expires_at: Utc::now() + ChronoDuration::days(7),
        }));
        release_handle
            .join()
            .expect("release postgres connection holder");
        result
    });

    match previous_threshold {
        Some(value) => std::env::set_var("AUTH_REFRESH_SESSION_REPOSITORY_SLOW_QUERY_MS", value),
        None => std::env::remove_var("AUTH_REFRESH_SESSION_REPOSITORY_SLOW_QUERY_MS"),
    }

    let session = result.expect("postgres diesel auth refresh session upsert should succeed");
    assert_eq!(session.tenant_id, tenant_id);
    assert_eq!(session.user_id, 424242);
    assert_eq!(session.token_hash, "commercial-launch-refresh-token-hash");
    assert_eq!(session.token_prefix, "commercial-pr");
    assert_eq!(
        session.user_agent.as_deref(),
        Some("Commercial Launch Browser/1.0")
    );
    assert_eq!(
        session.platform_id.as_deref(),
        Some("ios-commercial-launch")
    );
    assert_eq!(session.ip.as_deref(), Some("203.0.113.42"));

    let output = captured.text();
    assert!(
        output.contains("\"target\":\"repository_slow_query\""),
        "postgres diesel auth refresh session repository must emit to shared slow-query target: {output}"
    );
    assert!(output.contains("\"message\":\"repository slow query\""));
    assert!(output.contains("\"backend\":\"diesel\""));
    assert!(output.contains("\"repository\":\"auth_refresh_session\""));
    assert!(output.contains("\"op_name\":\"auth_refresh_session_repository.diesel.upsert\""));
    assert!(output.contains("\"threshold_ms\":1"));
    assert!(
        !output.contains("018fd2ea-1b4c-7c11-8b77-00000000af01")
            && !output.contains("424242")
            && !output.contains("commercial-launch-refresh-token-hash")
            && !output.contains("commercial-pr")
            && !output.contains("Commercial Launch Browser/1.0")
            && !output.contains("ios-commercial-launch")
            && !output.contains("203.0.113.42")
            && !output.contains("INSERT")
            && !output.contains("auth_refresh_sessions")
            && !output.contains("token_hash")
            && !output.contains("token_prefix")
            && !output.contains("tenant_id")
            && !output.contains("user_id")
            && !output.contains("client_ip")
            && !output.contains("user_agent")
            && !output.contains("platform_id"),
        "postgres diesel auth refresh session slow-query logs must stay sanitized: {output}"
    );
}

// f2 task 7.5: the shared RLS cases for public.auth_refresh_sessions.
#[macro_use]
#[path = "support/tenant_rls_cases.rs"]
mod tenant_rls_cases;

tenant_rls_shared_cases! {
    auth_refresh_sessions_rls,
    table: "public.auth_refresh_sessions",
    role: "mp_identity_app",
    key: "tenant_id",
    seed: |t: uuid::Uuid, n: i64| format!("INSERT INTO public.auth_refresh_sessions (token_hash, tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id, token_prefix, expires_at) VALUES ('rls-hash-{n}', '{t}', 1, {n}, 1, 1, '{}', 'rls{n}', now() + interval '1 day')", uuid::Uuid::from_u128(0xa5_0000 + n as u128)),
}
