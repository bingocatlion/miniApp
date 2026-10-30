#![cfg(feature = "scylla-backend")]

use chrono::{Duration as ChronoDuration, Utc};
use mp_server::repository::scylla_impl::ScyllaAuthRefreshSessionRepository;
use mp_server::repository::{AuthRefreshSessionRepository, NewAuthRefreshSessionEntity};
use scylla::client::session::Session;
use scylla::client::session_builder::SessionBuilder;
use std::env;
use std::sync::Arc;
use uuid::Uuid;

fn unique_i64(offset: i64) -> i64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let bounded = (nanos % 9_000_000_000_000_000_000u128) as i64;
    bounded.saturating_add(offset).saturating_add(1_000_000)
}

fn keyspace_name() -> String {
    format!("uak_auth_refresh_session_{}", unique_i64(0))
}

async fn scylla_session() -> Option<(Arc<Session>, String)> {
    let require_scylla = env::var("AUTH_REFRESH_SESSION_SCYLLA_REQUIRED")
        .or_else(|_| env::var("P2P_CALL_SCYLLA_REQUIRED"))
        .is_ok();
    let contact_points =
        env::var("SCYLLA_CONTACT_POINTS").unwrap_or_else(|_| "127.0.0.1:9042".to_string());
    let nodes: Vec<&str> = contact_points.split(',').collect();
    let admin_session = match SessionBuilder::new().known_nodes(&nodes).build().await {
        Ok(session) => session,
        Err(err) => {
            if require_scylla {
                panic!("Scylla refresh session test requires a live database: {err:?}");
            }
            println!("Skipping Scylla refresh session test: {err:?}");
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
        .expect("create scylla refresh session keyspace");

    let session = SessionBuilder::new()
        .known_nodes(&nodes)
        .use_keyspace(&keyspace, true)
        .build()
        .await
        .expect("create scylla refresh session session");
    Some((Arc::new(session), keyspace))
}

/// Scylla-only: every refresh session is mirrored into the `auth_refresh_sessions_all` admin-listing bucket.
/// The CRUD contract (upsert keeps created_at, touch, prefix lookup, filtered list, user revoke) runs on
/// PostgreSQL and ScyllaDB in storage_parity_contract_test (ADR-0022 O-6).
#[tokio::test]
async fn auth_refresh_session_scylla_indexes_every_session_in_the_all_bucket() {
    let Some((session, keyspace)) = scylla_session().await else {
        return;
    };
    let repo = ScyllaAuthRefreshSessionRepository::new(session.clone());
    let suffix = unique_i64(30);
    let token = format!("scylla_refresh_hash_{suffix}_alpha");
    repo.upsert(NewAuthRefreshSessionEntity {
        tenant_id: Uuid::new_v4(),
        app_id: unique_i64(21),
        user_id: unique_i64(10),
        device_id: unique_i64(23),
        protocol_session_id: unique_i64(25),
        auth_session_id: Uuid::new_v4(),
        token_hash: token.clone(),
        token_prefix: format!("scylla_prefix_{suffix}_a"),
        user_agent: None,
        platform_id: None,
        ip: None,
        expires_at: Utc::now() + ChronoDuration::hours(1),
    })
    .await
    .expect("insert scylla refresh session");

    let all_index = session
        .query_unpaged(
            "SELECT token_hash FROM auth_refresh_sessions_all WHERE bucket = ?",
            (0i8,),
        )
        .await
        .expect("query scylla refresh all index");
    let indexed = all_index
        .into_rows_result()
        .expect("read scylla refresh all index rows")
        .rows::<(String,)>()
        .expect("decode scylla refresh all index rows")
        .map(|row| row.expect("decode scylla refresh all index row").0)
        .collect::<Vec<_>>();
    assert!(indexed.iter().any(|item| item == &token));

    session
        .query_unpaged(format!("DROP KEYSPACE IF EXISTS {keyspace}"), &[])
        .await
        .expect("drop scylla refresh session keyspace");
}
