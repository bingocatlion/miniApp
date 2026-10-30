//! Ported from the upstream PostgreSQL contract test (migration S2, decision Q7-A): same assertions and the same
//! setup SQL, run against a throwaway, fully migrated PostgreSQL database (tests/support/pg_test_db.rs) with
//! foreign-key enforcement relaxed exactly like PostgreSQL's default `foreign_keys = OFF`.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager, Pool};
use mp_server::db::DbConnection;
use mp_server::repository::diesel_impl::DieselFileRepository;
use mp_server::repository::{
    AttachmentEncryptType, FileContentType, FileRepository, NewFileEntity, StorageMode,
    UploadStatus,
};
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
            CREATE TABLE IF NOT EXISTS public.files (
                id TEXT PRIMARY KEY,
                uploader_id BIGINT NOT NULL,
                file_id VARCHAR(200) NOT NULL,
                original_name VARCHAR(255) NOT NULL,
                file_size BIGINT NOT NULL,
                md5_hash VARCHAR(32) NOT NULL,
                mime_type VARCHAR(100),
                encrypt_type TEXT NOT NULL,
                content_type TEXT NOT NULL,
                storage_mode TEXT NOT NULL,
                bucket VARCHAR(100) NOT NULL,
                storage_path VARCHAR(500) NOT NULL,
                is_multipart BOOLEAN,
                multipart_upload_id VARCHAR(200),
                total_parts INTEGER,
                uploaded_parts INTEGER,
                upload_status TEXT NOT NULL,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                completed_at TEXT,
                deleted_at TEXT,
                encryption_key VARCHAR(128),
                app_id BIGINT NOT NULL DEFAULT 0,
                media_role VARCHAR(32),
                relation_flags INTEGER,
                variant_type VARCHAR(64),
                variant_param_hash BIGINT,
                source_uuid VARCHAR(64),
                source_file_id VARCHAR(256),
                cover_file_id VARCHAR(256),
                cover_params_json TEXT,
                media_metadata_json TEXT,
                processing_status VARCHAR(32),
                processing_error_json TEXT
            );
            "#;

fn pg_pool() -> mp_server::db::DbPool {
    // max_size(1) is kept so slow-query tests can hold the only connection.
    pg_test_db::fresh_pool_with_setup("file_repository_post", 1, SETUP_SQL)
}

#[test]
fn postgres_file_repository_real_diesel_path_emits_slow_query_log() {
    let previous_threshold = std::env::var("FILE_REPOSITORY_SLOW_QUERY_MS").ok();
    std::env::set_var("FILE_REPOSITORY_SLOW_QUERY_MS", "1");

    let file_uuid =
        Uuid::parse_str("018fd2ea-1b4c-7c11-8b77-00000000ff01").expect("valid file uuid");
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
            .expect("build file repository test runtime");
        let pool = pg_pool();
        let held_connection = pool.get().expect("hold postgres connection");
        let release_handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            drop(held_connection);
        });

        let repo = DieselFileRepository::new(pool);
        let result = runtime.block_on(repo.create(NewFileEntity {
            id: file_uuid,
            app_id: 42,
            uploader_id: 84,
            file_id: "commercial-launch-file-ff01".to_string(),
            original_name: "Commercial Launch File.pdf".to_string(),
            file_size: 4096,
            md5_hash: "0123456789abcdef0123456789abcdef".to_string(),
            mime_type: Some("application/pdf".to_string()),
            encrypt_type: AttachmentEncryptType::AesGcm,
            content_type: FileContentType::Document,
            storage_mode: StorageMode::Local,
            bucket: "launch-private-bucket".to_string(),
            storage_path: "tenant/42/private/commercial-launch-file.pdf".to_string(),
            is_multipart: Some(false),
            multipart_upload_id: Some("multipart-upload-ff01".to_string()),
            total_parts: Some(1),
            uploaded_parts: Some(1),
            upload_status: UploadStatus::Completed,
            encryption_key: Some("file-encryption-key-ff01".to_string()),
            media_role: Some("source".to_string()),
            relation_flags: Some(7),
            variant_type: Some("original".to_string()),
            variant_param_hash: Some(9001),
            source_uuid: Some("source-uuid-ff01".to_string()),
            source_file_id: Some("source-file-ff01".to_string()),
            cover_file_id: Some("cover-file-ff01".to_string()),
            cover_params_json: Some(r#"{"crop":"sensitive-cover"}"#.to_string()),
            media_metadata_json: Some(r#"{"title":"Sensitive File Metadata"}"#.to_string()),
            processing_status: Some("completed".to_string()),
            processing_error_json: Some(r#"{"error":"must-not-leak"}"#.to_string()),
        }));
        release_handle
            .join()
            .expect("release postgres connection holder");
        result
    });

    match previous_threshold {
        Some(value) => std::env::set_var("FILE_REPOSITORY_SLOW_QUERY_MS", value),
        None => std::env::remove_var("FILE_REPOSITORY_SLOW_QUERY_MS"),
    }

    let file = result.expect("postgres diesel file create should succeed");
    assert_eq!(file.id, file_uuid);
    assert_eq!(file.app_id, 42);
    assert_eq!(file.uploader_id, 84);
    assert_eq!(file.file_id, "commercial-launch-file-ff01");
    assert_eq!(file.original_name, "Commercial Launch File.pdf");
    assert_eq!(file.file_size, 4096);
    assert_eq!(file.md5_hash, "0123456789abcdef0123456789abcdef");
    assert_eq!(file.encrypt_type, AttachmentEncryptType::AesGcm);
    assert_eq!(file.content_type, FileContentType::Document);
    assert_eq!(file.storage_mode, StorageMode::Local);
    assert_eq!(file.bucket, "launch-private-bucket");
    assert_eq!(
        file.storage_path,
        "tenant/42/private/commercial-launch-file.pdf"
    );
    assert_eq!(file.upload_status, UploadStatus::Completed);

    let output = captured.text();
    assert!(
        output.contains("\"target\":\"repository_slow_query\""),
        "postgres diesel file repository must emit to shared slow-query target: {output}"
    );
    assert!(output.contains("\"message\":\"repository slow query\""));
    assert!(output.contains("\"backend\":\"diesel\""));
    assert!(output.contains("\"repository\":\"file\""));
    assert!(output.contains("\"op_name\":\"file_repository.diesel.create\""));
    assert!(output.contains("\"threshold_ms\":1"));
    assert!(
        !output.contains("018fd2ea-1b4c-7c11-8b77-00000000ff01")
            && !output.contains("commercial-launch-file-ff01")
            && !output.contains("Commercial Launch File.pdf")
            && !output.contains("0123456789abcdef0123456789abcdef")
            && !output.contains("application/pdf")
            && !output.contains("launch-private-bucket")
            && !output.contains("tenant/42/private/commercial-launch-file.pdf")
            && !output.contains("multipart-upload-ff01")
            && !output.contains("file-encryption-key-ff01")
            && !output.contains("source-uuid-ff01")
            && !output.contains("source-file-ff01")
            && !output.contains("cover-file-ff01")
            && !output.contains("sensitive-cover")
            && !output.contains("Sensitive File Metadata")
            && !output.contains("must-not-leak")
            && !output.contains("INSERT")
            && !output.contains("files")
            && !output.contains("file_id")
            && !output.contains("uploader_id")
            && !output.contains("storage_path")
            && !output.contains("encryption_key")
            && !output.contains("media_metadata_json"),
        "postgres diesel file slow-query logs must stay sanitized: {output}"
    );
}
