//! Ported from the upstream PostgreSQL contract test (migration S2, decision Q7-A): same assertions and the same
//! setup SQL, run against a throwaway, fully migrated PostgreSQL database (tests/support/pg_test_db.rs) with
//! foreign-key enforcement relaxed exactly like PostgreSQL's default `foreign_keys = OFF`.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager, Pool};
use mp_server::db::DbConnection;
use mp_server::repository::diesel_impl::DieselDocumentRepository;
use mp_server::repository::{DocumentRepository, DocumentType, NewDocumentEntity};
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
            CREATE TABLE IF NOT EXISTS public.documents (
                id TEXT PRIMARY KEY,
                document_id VARCHAR(200) NOT NULL,
                file_id TEXT NOT NULL,
                decrypt_key VARCHAR(500),
                doc_type TEXT NOT NULL,
                creator_id BIGINT NOT NULL,
                metadata TEXT,
                description TEXT,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                deleted_at TEXT,
                app_id BIGINT NOT NULL DEFAULT 0
            );
            "#;

fn pg_pool() -> mp_server::db::DbPool {
    // max_size(1) is kept so slow-query tests can hold the only connection.
    pg_test_db::fresh_pool_with_setup("document_repository_", 1, SETUP_SQL)
}

#[test]
fn postgres_document_repository_real_diesel_path_emits_slow_query_log() {
    let previous_threshold = std::env::var("DOCUMENT_REPOSITORY_SLOW_QUERY_MS").ok();
    std::env::set_var("DOCUMENT_REPOSITORY_SLOW_QUERY_MS", "1");

    let document_id =
        Uuid::parse_str("018fd2ea-1b4c-7c11-8b77-00000000dd01").expect("valid document uuid");
    let file_id = Uuid::parse_str("018fd2ea-1b4c-7c11-8b77-00000000dd02").expect("valid file uuid");
    let metadata = json!({
        "title": "Commercial Launch Document",
        "ocr_text": "sensitive launch checklist",
        "labels": ["commercial", "launch"]
    });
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
            .expect("build document repository test runtime");
        let pool = pg_pool();
        let held_connection = pool.get().expect("hold postgres connection");
        let release_handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            drop(held_connection);
        });

        let repo = DieselDocumentRepository::new(pool);
        let result = runtime.block_on(repo.create(NewDocumentEntity {
            id: document_id,
            app_id: 42,
            document_id: "commercial-launch-document-dd01".to_string(),
            file_id,
            decrypt_key: Some("doc-decrypt-key-dd01".to_string()),
            doc_type: DocumentType::Pdf,
            creator_id: 84,
            metadata: Some(metadata),
            description: Some("Commercial launch document description".to_string()),
        }));
        release_handle
            .join()
            .expect("release postgres connection holder");
        result
    });

    match previous_threshold {
        Some(value) => std::env::set_var("DOCUMENT_REPOSITORY_SLOW_QUERY_MS", value),
        None => std::env::remove_var("DOCUMENT_REPOSITORY_SLOW_QUERY_MS"),
    }

    let document = result.expect("postgres diesel document create should succeed");
    assert_eq!(document.id, document_id);
    assert_eq!(document.app_id, 42);
    assert_eq!(document.document_id, "commercial-launch-document-dd01");
    assert_eq!(document.file_id, file_id);
    assert_eq!(
        document.decrypt_key.as_deref(),
        Some("doc-decrypt-key-dd01")
    );
    assert_eq!(document.doc_type, DocumentType::Pdf);
    assert_eq!(document.creator_id, 84);
    assert_eq!(
        document.description.as_deref(),
        Some("Commercial launch document description")
    );
    assert_eq!(
        document
            .metadata
            .as_ref()
            .and_then(|value| value.get("title")),
        Some(&json!("Commercial Launch Document"))
    );

    let output = captured.text();
    assert!(
        output.contains("\"target\":\"repository_slow_query\""),
        "postgres diesel document repository must emit to shared slow-query target: {output}"
    );
    assert!(output.contains("\"message\":\"repository slow query\""));
    assert!(output.contains("\"backend\":\"diesel\""));
    assert!(output.contains("\"repository\":\"document\""));
    assert!(output.contains("\"op_name\":\"document_repository.diesel.create\""));
    assert!(output.contains("\"threshold_ms\":1"));
    assert!(
        !output.contains("018fd2ea-1b4c-7c11-8b77-00000000dd01")
            && !output.contains("018fd2ea-1b4c-7c11-8b77-00000000dd02")
            && !output.contains("commercial-launch-document-dd01")
            && !output.contains("doc-decrypt-key-dd01")
            && !output.contains("Commercial Launch Document")
            && !output.contains("sensitive launch checklist")
            && !output.contains("commercial")
            && !output.contains("Commercial launch document description")
            && !output.contains("INSERT")
            && !output.contains("documents")
            && !output.contains("document_id")
            && !output.contains("file_id")
            && !output.contains("decrypt_key")
            && !output.contains("creator_id")
            && !output.contains("metadata"),
        "postgres diesel document slow-query logs must stay sanitized: {output}"
    );
}
