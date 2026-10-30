#![cfg(feature = "scylla-backend")]

mod common;

use common::dialog_repository_contract::exercise_owner_crud_sort_folder_delete_and_count_contract;
use mp_server::repository::dialog_repository::{DialogData, DialogRepository};
use mp_server::repository::scylla_impl::ScyllaDialogRepository;
use scylla::client::session::Session;
use scylla::client::session_builder::SessionBuilder;
use std::env;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use tracing_subscriber::fmt::MakeWriter;

#[derive(Clone, Default)]
struct CapturedLogs {
    bytes: Arc<Mutex<Vec<u8>>>,
}

impl CapturedLogs {
    fn text(&self) -> String {
        let bytes = self.bytes.lock().expect("captured logs mutex poisoned");
        String::from_utf8(bytes.clone()).expect("captured logs should be utf-8")
    }

    fn clear(&self) {
        self.bytes
            .lock()
            .expect("captured logs mutex poisoned")
            .clear();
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

fn unique_i64(offset: i64) -> i64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let bounded = (nanos % 9_000_000_000_000_000_000u128) as i64;
    bounded.saturating_add(offset).saturating_add(1_000_000)
}

fn keyspace_name() -> String {
    format!("uak_dialog_repository_{}", unique_i64(0))
}

async fn scylla_session() -> Option<(Arc<Session>, String)> {
    let require_scylla = env::var("DIALOG_REPOSITORY_SCYLLA_REQUIRED")
        .or_else(|_| env::var("P2P_CALL_SCYLLA_REQUIRED"))
        .is_ok();
    let contact_points =
        env::var("SCYLLA_CONTACT_POINTS").unwrap_or_else(|_| "127.0.0.1:9042".to_string());
    let nodes: Vec<&str> = contact_points.split(',').collect();
    let admin_session = match SessionBuilder::new().known_nodes(&nodes).build().await {
        Ok(session) => session,
        Err(err) => {
            if require_scylla {
                panic!("Scylla dialog repository test requires a live database: {err:?}");
            }
            println!("Skipping Scylla dialog repository test: {err:?}");
            return None;
        }
    };

    let keyspace = keyspace_name();
    admin_session
        .query_unpaged(
            format!(
                "CREATE KEYSPACE IF NOT EXISTS {keyspace} \
                 WITH replication = {{'class': 'SimpleStrategy', 'replication_factor': 1}}"
            ),
            &[],
        )
        .await
        .expect("create scylla dialog repository keyspace");

    let session = SessionBuilder::new()
        .known_nodes(&nodes)
        .use_keyspace(&keyspace, true)
        .build()
        .await
        .expect("create scylla dialog repository session");
    Some((Arc::new(session), keyspace))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scylla_dialog_repository_owner_crud_sort_folder_delete_and_count_contract() {
    let Some((session, keyspace)) = scylla_session().await else {
        return;
    };
    let repo = ScyllaDialogRepository::new(session.clone());

    exercise_owner_crud_sort_folder_delete_and_count_contract(&repo, unique_i64(42));

    session
        .query_unpaged(format!("DROP KEYSPACE IF EXISTS {keyspace}"), &[])
        .await
        .expect("drop scylla dialog repository keyspace");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scylla_dialog_repository_real_path_emits_slow_query_log() {
    let Some((session, keyspace)) = scylla_session().await else {
        return;
    };

    let previous_threshold = env::var("DIALOG_REPOSITORY_SLOW_QUERY_MS").ok();
    env::set_var("DIALOG_REPOSITORY_SLOW_QUERY_MS", "1");

    let captured = CapturedLogs::default();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(captured.clone())
        .finish();

    let app_id = unique_i64(2026);
    let result: im_protocol::error::ProtocolResult<()> =
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(
                target: "repository_slow_query",
                backend = "scylladb",
                repository = "dialog",
                op_name = "dialog_repository.scylladb.capture_probe",
                elapsed_ms = 1_u64,
                threshold_ms = 1_u64,
                "repository slow query"
            );
            assert!(
                captured
                    .text()
                    .contains("dialog_repository.scylladb.capture_probe"),
                "scylladb slow-query test log capture must receive tracing events"
            );
            captured.clear();

            let repo = ScyllaDialogRepository::new(session.clone());
            repo.upsert_dialog(&DialogData {
                app_id,
                owner_user_id: Some(9701),
                peer_type: "user".to_string(),
                peer_id: 9702,
                top_message: 9703,
                read_inbox_max: 9700,
                unread_count: 1,
                pts: 9703,
                folder_id: 0,
                pinned_order: None,
                notify_settings: Some(serde_json::json!({
                    "mute_until": 456789,
                    "padding": "x".repeat(8 * 1024)
                })),
                notify_settings_from: Some(9701),
                updated_at: 1_700_900_001,
            })
        });

    match previous_threshold {
        Some(value) => env::set_var("DIALOG_REPOSITORY_SLOW_QUERY_MS", value),
        None => env::remove_var("DIALOG_REPOSITORY_SLOW_QUERY_MS"),
    }

    session
        .query_unpaged(format!("DROP KEYSPACE IF EXISTS {keyspace}"), &[])
        .await
        .expect("drop scylla dialog repository slow-query keyspace");

    result.expect("scylladb dialog upsert should succeed");
    let output = captured.text();
    assert!(
        output.contains("\"target\":\"repository_slow_query\""),
        "scylladb dialog repository must emit to the shared slow-query target: {output}"
    );
    assert!(output.contains("\"message\":\"repository slow query\""));
    assert!(output.contains("\"backend\":\"scylladb\""));
    assert!(output.contains("\"repository\":\"dialog\""));
    assert!(output.contains("\"op_name\":\"dialog_repository.scylladb.upsert_dialog\""));
    assert!(output.contains("\"threshold_ms\":1"));
    assert!(
        !output.contains("notify_settings")
            && !output.contains("mute_until")
            && !output.contains("9702")
            && !output.contains("INSERT INTO")
            && !output.contains("dialogs"),
        "scylladb dialog slow-query logs must stay sanitized: {output}"
    );
}
