//! Ported from the upstream PostgreSQL contract test (migration S2, decision Q7-A): same assertions and the same
//! setup SQL, run against a throwaway, fully migrated PostgreSQL database (tests/support/pg_test_db.rs) with
//! foreign-key enforcement relaxed exactly like PostgreSQL's default `foreign_keys = OFF`.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager, Pool};
use mp_server::db::DbConnection;
use mp_server::repository::diesel_impl::DieselTenantAppMappingRepository;
use mp_server::repository::TenantAppMappingRepository;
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
const SETUP_SQL: &str = r#"
            CREATE TABLE IF NOT EXISTS public.tenants (
                id TEXT PRIMARY KEY,
                name VARCHAR(100) NOT NULL,
                domain VARCHAR(100) UNIQUE NOT NULL,
                config TEXT DEFAULT '{}',
                status VARCHAR(20) DEFAULT 'active',
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            );

            CREATE TABLE IF NOT EXISTS tenant_app_id_mappings (
                tenant_id TEXT NOT NULL,
                app_id BIGINT NOT NULL,
                label VARCHAR(128),
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                PRIMARY KEY (tenant_id, app_id),
                FOREIGN KEY (tenant_id) REFERENCES tenants(id) ON DELETE CASCADE
            );

            INSERT INTO tenants (id, name, domain, config, status)
            VALUES (
                '018fd2ea-1b4c-7c11-8b77-00000000cc01',
                'Commercial Launch Tenant',
                'tenant-app-mapping.example',
                '{}',
                'active'
            );
            "#;

fn pg_pool() -> mp_server::db::DbPool {
    // max_size(1) is kept so slow-query tests can hold the only connection.
    pg_test_db::fresh_pool_with_setup("tenant_app_mapping_r", 1, SETUP_SQL)
}

#[test]
fn postgres_tenant_app_mapping_repository_real_diesel_path_emits_slow_query_log() {
    let previous_threshold = std::env::var("TENANT_APP_MAPPING_REPOSITORY_SLOW_QUERY_MS").ok();
    std::env::set_var("TENANT_APP_MAPPING_REPOSITORY_SLOW_QUERY_MS", "1");

    let tenant_id =
        Uuid::parse_str("018fd2ea-1b4c-7c11-8b77-00000000cc01").expect("tenant id should be valid");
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
            .expect("build tenant app mapping repository test runtime");
        let pool = pg_pool();
        let held_connection = pool.get().expect("hold postgres connection");
        let release_handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            drop(held_connection);
        });

        let repo = DieselTenantAppMappingRepository::new(pool);
        let result = runtime.block_on(repo.upsert(
            tenant_id,
            424242,
            Some("Commercial Launch App".to_string()),
        ));
        release_handle
            .join()
            .expect("release postgres connection holder");
        result
    });

    match previous_threshold {
        Some(value) => std::env::set_var("TENANT_APP_MAPPING_REPOSITORY_SLOW_QUERY_MS", value),
        None => std::env::remove_var("TENANT_APP_MAPPING_REPOSITORY_SLOW_QUERY_MS"),
    }

    result.expect("postgres diesel tenant app mapping upsert should succeed");

    let output = captured.text();
    assert!(
        output.contains("\"target\":\"repository_slow_query\""),
        "postgres diesel tenant app mapping repository must emit to shared slow-query target: {output}"
    );
    assert!(output.contains("\"message\":\"repository slow query\""));
    assert!(output.contains("\"backend\":\"diesel\""));
    assert!(output.contains("\"repository\":\"tenant_app_mapping\""));
    assert!(output.contains("\"op_name\":\"tenant_app_mapping_repository.diesel.upsert\""));
    assert!(output.contains("\"threshold_ms\":1"));
    assert!(
        !output.contains("018fd2ea-1b4c-7c11-8b77-00000000cc01")
            && !output.contains("424242")
            && !output.contains("Commercial Launch App")
            && !output.contains("INSERT")
            && !output.contains("tenant_app_id_mappings")
            && !output.contains("tenant_id")
            && !output.contains("app_id")
            && !output.contains("label"),
        "postgres diesel tenant app mapping slow-query logs must stay sanitized: {output}"
    );
}
