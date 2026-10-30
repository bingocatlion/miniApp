#![cfg(feature = "scylla-backend")]

use std::env;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use mp_server::messaging::protocol_id_allocator::{ProtocolIdAllocator, USER_MIN_ID};
use mp_server::repository::DatabaseManager;
use scylla::client::session::Session;
use scylla::client::session_builder::SessionBuilder;

fn unique_i64() -> i64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before unix epoch")
        .as_nanos();
    (nanos % 9_000_000_000_000_000_000_u128) as i64 + 1_000_000
}

async fn create_isolated_keyspace() -> Option<(Arc<Session>, String)> {
    let required = env::var("PROTOCOL_ID_ALLOCATOR_SCYLLA_REQUIRED").is_ok();
    let contact_points =
        env::var("SCYLLA_CONTACT_POINTS").unwrap_or_else(|_| "127.0.0.1:9042".to_string());
    let nodes = contact_points
        .split(',')
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let admin = match SessionBuilder::new().known_nodes(&nodes).build().await {
        Ok(session) => session,
        Err(error) if required => {
            panic!("Scylla allocator contract requires a live database: {error:?}")
        }
        Err(error) => {
            eprintln!("skipping Scylla allocator contract: {error:?}");
            return None;
        }
    };
    let keyspace = format!("uak_protocol_ids_{}", unique_i64());
    admin
        .query_unpaged(
            format!(
                "CREATE KEYSPACE {keyspace} WITH replication =
                 {{'class': 'SimpleStrategy', 'replication_factor': 1}}"
            ),
            &[],
        )
        .await
        .expect("create isolated Scylla allocator keyspace");
    Some((Arc::new(admin), keyspace))
}

#[tokio::test]
async fn scylla_protocol_id_allocator_is_app_scoped_and_monotonic() {
    let Some((admin_session, keyspace)) = create_isolated_keyspace().await else {
        return;
    };
    let old_backend = env::var("DATABASE_BACKEND").ok();
    let old_keyspace = env::var("SCYLLA_KEYSPACE").ok();
    env::set_var("DATABASE_BACKEND", "scylladb");
    env::set_var("SCYLLA_KEYSPACE", &keyspace);

    let manager = DatabaseManager::from_env()
        .await
        .expect("build Scylla DatabaseManager for allocator");
    let allocator = ProtocolIdAllocator::from_database_manager(&manager)
        .expect("build allocator from Scylla DatabaseManager");
    let app_id = unique_i64();
    allocator
        .ensure_schema(app_id)
        .await
        .expect("initialize Scylla allocator ranges");
    assert_eq!(
        allocator
            .allocate_user_id(app_id)
            .await
            .expect("allocate first Scylla user id"),
        USER_MIN_ID
    );
    assert_eq!(
        allocator
            .allocate_user_id(app_id)
            .await
            .expect("allocate consecutive Scylla user id"),
        USER_MIN_ID + 1
    );
    assert_eq!(
        allocator
            .allocate_user_id(app_id + 1)
            .await
            .expect("allocate isolated Scylla app user id"),
        USER_MIN_ID
    );

    if let Some(value) = old_backend {
        env::set_var("DATABASE_BACKEND", value);
    } else {
        env::remove_var("DATABASE_BACKEND");
    }
    if let Some(value) = old_keyspace {
        env::set_var("SCYLLA_KEYSPACE", value);
    } else {
        env::remove_var("SCYLLA_KEYSPACE");
    }
    admin_session
        .query_unpaged(format!("DROP KEYSPACE {keyspace}"), &[])
        .await
        .expect("drop isolated Scylla allocator keyspace");
}
