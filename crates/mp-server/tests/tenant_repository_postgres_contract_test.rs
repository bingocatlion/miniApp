//! Ported from the upstream PostgreSQL contract test (migration S2, decision Q7-A): same assertions and the same
//! setup SQL, run against a throwaway, fully migrated PostgreSQL database (tests/support/pg_test_db.rs) with
//! foreign-key enforcement relaxed exactly like PostgreSQL's default `foreign_keys = OFF`.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use mp_server::repository::diesel_impl::DieselTenantRepository;
use mp_server::repository::{NewTenantEntity, TenantRepository};
use serde_json::json;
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
    fn text(&self) -> String {
        let bytes = self.bytes.lock().expect("captured logs mutex poisoned");
        String::from_utf8(bytes.clone()).expect("captured logs should be utf-8")
    }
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
const SETUP_SQL: &str = r#"
            CREATE TABLE IF NOT EXISTS public.tenants (
                id TEXT PRIMARY KEY DEFAULT (lower(hex(randomblob(4))) || '-' ||
                    lower(hex(randomblob(2))) || '-4' ||
                    substr(lower(hex(randomblob(2))), 2) || '-' ||
                    substr('89ab', abs(random()) % 4 + 1, 1) ||
                    substr(lower(hex(randomblob(2))), 2) || '-' ||
                    lower(hex(randomblob(6)))),
                name VARCHAR(100) NOT NULL,
                domain VARCHAR(100) UNIQUE NOT NULL,
                config TEXT DEFAULT '{}',
                status VARCHAR(20) DEFAULT 'active',
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            );
            "#;

fn pg_pool() -> mp_server::db::DbPool {
    // max_size(1) is kept so slow-query tests can hold the only connection.
    pg_test_db::fresh_pool_with_setup("tenant_repository_po", 1, SETUP_SQL)
}

#[test]
fn postgres_tenant_repository_real_diesel_path_emits_slow_query_log() {
    let previous_threshold = std::env::var("TENANT_REPOSITORY_SLOW_QUERY_MS").ok();
    std::env::set_var("TENANT_REPOSITORY_SLOW_QUERY_MS", "1");

    let tenant_id =
        Uuid::parse_str("018fd2ea-1b4c-7c11-8b77-00000000bb01").expect("tenant id should be valid");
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
            .expect("build tenant repository test runtime");
        let pool = pg_pool();
        let held_connection = pool.get().expect("hold postgres connection");
        let release_handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            drop(held_connection);
        });

        let repo = DieselTenantRepository::new(pool);
        let result = runtime.block_on(repo.create(NewTenantEntity {
            id: tenant_id,
            name: "Commercial Launch Tenant".to_string(),
            domain: "commercial-launch.example".to_string(),
            config: Some(json!({"max_users": 2048, "region": "ap-southeast"})),
            status: Some("active".to_string()),
        }));
        release_handle
            .join()
            .expect("release postgres connection holder");
        result
    });

    match previous_threshold {
        Some(value) => std::env::set_var("TENANT_REPOSITORY_SLOW_QUERY_MS", value),
        None => std::env::remove_var("TENANT_REPOSITORY_SLOW_QUERY_MS"),
    }

    let tenant = result.expect("postgres diesel tenant create should succeed");
    assert_eq!(tenant.name, "Commercial Launch Tenant");
    assert_eq!(tenant.domain, "commercial-launch.example");
    assert_eq!(tenant.status.as_deref(), Some("active"));
    assert_eq!(
        tenant.config,
        Some(json!({"max_users": 2048, "region": "ap-southeast"}))
    );

    let output = captured.text();
    assert!(
        output.contains("\"target\":\"repository_slow_query\""),
        "postgres diesel tenant repository must emit to shared slow-query target: {output}"
    );
    assert!(output.contains("\"message\":\"repository slow query\""));
    assert!(output.contains("\"backend\":\"diesel\""));
    assert!(output.contains("\"repository\":\"tenant\""));
    assert!(output.contains("\"op_name\":\"tenant_repository.diesel.create\""));
    assert!(output.contains("\"threshold_ms\":1"));
    assert!(
        !output.contains("018fd2ea-1b4c-7c11-8b77-00000000bb01")
            && !output.contains("Commercial Launch Tenant")
            && !output.contains("commercial-launch.example")
            && !output.contains("max_users")
            && !output.contains("ap-southeast")
            && !output.contains("active")
            && !output.contains("INSERT")
            && !output.contains("tenants")
            && !output.contains("domain"),
        "postgres diesel tenant slow-query logs must stay sanitized: {output}"
    );
}

// f2 task 7.5: the shared RLS cases for public.tenants.
#[macro_use]
#[path = "support/tenant_rls_cases.rs"]
mod tenant_rls_cases;

tenant_rls_shared_cases! {
    tenants_rls,
    table: "public.tenants",
    role: "mp_saas_app",
    key: "id",
    seed: |_t: uuid::Uuid, n: i64| format!("INSERT INTO public.tenants (id, name, domain) VALUES ('{}', 'rls t{n}', 'rls-t{n}.test')", uuid::Uuid::from_u128(0xc0_0000 + n as u128)),
}
