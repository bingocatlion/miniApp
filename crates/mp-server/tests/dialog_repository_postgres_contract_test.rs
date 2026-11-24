#![cfg(feature = "diesel-backend")]

mod common;
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use common::dialog_repository_contract::exercise_owner_crud_sort_folder_delete_and_count_contract;
use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager, Pool};
use mp_server::db::DbConnection;
use mp_server::repository::dialog_repository::{DialogData, DialogRepository};
use mp_server::repository::diesel_impl::DieselDialogRepository;
use std::env;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tracing_subscriber::fmt::MakeWriter;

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

    fn clear(&self) {
        self.bytes
            .lock()
            .expect("captured logs mutex poisoned")
            .clear();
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

fn postgres_required() -> bool {
    env::var("DIALOG_REPOSITORY_POSTGRES_REQUIRED")
        .or_else(|_| env::var("P2P_CALL_POSTGRES_REQUIRED"))
        .is_ok()
}

fn unique_app_id() -> i64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before unix epoch")
        .as_millis() as i64;
    730_000_000 + (millis % 10_000_000) + i64::from(std::process::id() % 10_000)
}

fn postgres_pool_with_max_size(max_size: u32) -> Option<mp_server::db::DbPool> {
    // A throwaway database migrated like the server (core + im under feature `im`), not the shared DATABASE_URL
    // database: IM rows need the ab_im schema and a tenant-bound app (S4-C02).
    let database_url = match env::var("DATABASE_URL") {
        Ok(_) => pg_test_db::fresh_database_url("dialog_repo"),
        Err(_) if postgres_required() => {
            panic!("DATABASE_URL must be set when DIALOG_REPOSITORY_POSTGRES_REQUIRED=1")
        }
        Err(_) => return None,
    };
    let manager = ConnectionManager::<DbConnection>::new(database_url);
    match Pool::builder()
        .max_size(max_size)
        .min_idle(Some(0))
        .connection_timeout(Duration::from_secs(2))
        .build(manager)
    {
        Ok(pool) => Some(pool),
        Err(err) if postgres_required() => {
            panic!("PostgreSQL dialog repository test requires a live database: {err:?}")
        }
        Err(err) => {
            println!("Skipping PostgreSQL dialog repository test: {err:?}");
            None
        }
    }
}

fn postgres_pool() -> Option<mp_server::db::DbPool> {
    postgres_pool_with_max_size(2)
}

fn prepare_postgres_schema(pool: &mp_server::db::DbPool) -> bool {
    let result = pool
        .get()
        .map_err(|err| err.to_string())
        .and_then(|mut conn| {
            conn.batch_execute(
                r#"
                CREATE TABLE IF NOT EXISTS dialogs (
                    app_id BIGINT NOT NULL,
                    owner_user_id BIGINT,
                    peer_type VARCHAR(20) NOT NULL,
                    peer_id BIGINT NOT NULL,
                    top_message BIGINT NOT NULL DEFAULT 0,
                    read_inbox_max BIGINT NOT NULL DEFAULT 0,
                    unread_count INTEGER NOT NULL DEFAULT 0,
                    pts BIGINT NOT NULL DEFAULT 0,
                    folder_id INTEGER NOT NULL DEFAULT 0,
                    pinned_order INTEGER,
                    notify_settings JSONB,
                    notify_settings_from BIGINT,
                    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                    deleted_at TIMESTAMPTZ
                );

                ALTER TABLE dialogs
                    ADD COLUMN IF NOT EXISTS owner_user_id BIGINT;
                ALTER TABLE dialogs DROP CONSTRAINT IF EXISTS dialogs_pkey;

                CREATE INDEX IF NOT EXISTS idx_dialogs_owner_user
                ON dialogs(app_id, owner_user_id, peer_type, peer_id)
                WHERE deleted_at IS NULL;

                CREATE INDEX IF NOT EXISTS idx_dialogs_folder_pinned
                ON dialogs(app_id, folder_id, pinned_order)
                WHERE deleted_at IS NULL;

                CREATE UNIQUE INDEX IF NOT EXISTS uq_dialogs_owner_identity
                ON dialogs(app_id, COALESCE(owner_user_id, 0), peer_type, peer_id)
                WHERE deleted_at IS NULL;
                "#,
            )
            .map_err(|err| err.to_string())
        });

    match result {
        Ok(()) => true,
        Err(err) if postgres_required() => {
            panic!("PostgreSQL dialog repository schema preparation failed: {err}")
        }
        Err(err) => {
            println!("Skipping PostgreSQL dialog repository test: {err}");
            false
        }
    }
}

#[test]
fn postgres_dialog_repository_owner_crud_sort_folder_delete_and_count_contract() {
    let Some(pool) = postgres_pool() else {
        println!("Skipping PostgreSQL dialog repository test: DATABASE_URL not set");
        return;
    };
    if !prepare_postgres_schema(&pool) {
        return;
    }
    let app_id = unique_app_id();
    pg_test_db::bind_test_apps(&pool, &[app_id]);
    let repo = DieselDialogRepository::new(pool);
    exercise_owner_crud_sort_folder_delete_and_count_contract(&repo, app_id);
}

#[test]
fn postgres_dialog_repository_real_diesel_path_emits_slow_query_log() {
    let Some(pool) = postgres_pool_with_max_size(1) else {
        println!("Skipping PostgreSQL dialog repository slow-query test: DATABASE_URL not set");
        return;
    };
    if !prepare_postgres_schema(&pool) {
        return;
    }

    // Delay inside the actual write so the test cannot miss the threshold if the host
    // deschedules this thread before the repository operation starts.
    pool.get()
        .expect("install PostgreSQL slow-query fixture")
        .batch_execute(
            "CREATE FUNCTION public.dialog_test_delay_insert() RETURNS trigger
             LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(0.02); RETURN NEW; END $$;
             CREATE TRIGGER dialog_test_delay_insert BEFORE INSERT ON dialogs
             FOR EACH ROW EXECUTE FUNCTION public.dialog_test_delay_insert();",
        )
        .expect("create trigger delaying the test insert");

    let previous_threshold = env::var("DIALOG_REPOSITORY_SLOW_QUERY_MS").ok();
    env::set_var("DIALOG_REPOSITORY_SLOW_QUERY_MS", "1");

    let captured = CapturedLogs::default();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(captured.clone())
        .finish();

    let app_id = unique_app_id();
    pg_test_db::bind_test_apps(&pool, &[app_id]);
    let result: im_protocol::error::ProtocolResult<()> =
        tracing::subscriber::with_default(subscriber, || {
            tracing::callsite::rebuild_interest_cache();
            tracing::warn!(
                target: "repository_slow_query",
                backend = "diesel",
                repository = "dialog",
                op_name = "dialog_repository.diesel.capture_probe",
                elapsed_ms = 1_u64,
                threshold_ms = 1_u64,
                "repository slow query"
            );
            assert!(
                captured
                    .text()
                    .contains("dialog_repository.diesel.capture_probe"),
                "postgres slow-query test log capture must receive tracing events"
            );
            captured.clear();

            let repo = DieselDialogRepository::new(pool);
            repo.upsert_dialog(&DialogData {
                app_id,
                owner_user_id: Some(8801),
                peer_type: "user".to_string(),
                peer_id: 8802,
                top_message: 8803,
                read_inbox_max: 8800,
                unread_count: 1,
                pts: 8803,
                folder_id: 0,
                pinned_order: None,
                notify_settings: Some(serde_json::json!({"mute_until": 456789})),
                notify_settings_from: Some(8801),
                updated_at: 1_700_800_001,
            })
        });

    match previous_threshold {
        Some(value) => env::set_var("DIALOG_REPOSITORY_SLOW_QUERY_MS", value),
        None => env::remove_var("DIALOG_REPOSITORY_SLOW_QUERY_MS"),
    }

    result.expect("postgres diesel dialog upsert should succeed");
    let output = captured.text();
    assert!(
        output.contains("\"target\":\"repository_slow_query\""),
        "postgres diesel dialog repository must emit to the shared slow-query target: {output}"
    );
    assert!(output.contains("\"message\":\"repository slow query\""));
    assert!(output.contains("\"backend\":\"diesel\""));
    assert!(output.contains("\"repository\":\"dialog\""));
    assert!(output.contains("\"op_name\":\"dialog_repository.diesel.upsert_dialog\""));
    assert!(output.contains("\"threshold_ms\":1"));
    assert!(
        !output.contains("notify_settings")
            && !output.contains("mute_until")
            && !output.contains("8802")
            && !output.contains("INSERT")
            && !output.contains("UPDATE")
            && !output.contains("dialogs"),
        "postgres diesel dialog slow-query logs must stay sanitized: {output}"
    );
}
