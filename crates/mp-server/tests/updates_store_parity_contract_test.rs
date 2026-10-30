//! Shared PostgreSQL / ScyllaDB Updates store contracts (ADR-0022 O-2): every contract in
//! `support/updates_store_parity_contract.rs` runs with identical assertions on both Updates backends.
//!
//! * PostgreSQL: always compiled (default `diesel-backend`); needs TEST_DATABASE_URL/DATABASE_URL (throwaway
//!   server from `scripts/migrate/test-env.sh`; each test gets a fresh migrated database).
//! * ScyllaDB: compiled with `--features scylla-backend`; needs SCYLLA_CONTACT_POINTS (test-env.sh with
//!   MP_TEST_ENV_SCYLLA=1). Each test creates its own Updates keyspace via `ensure_updates_schema`. Without
//!   contact points the Scylla tests skip, unless STORAGE_PARITY_SCYLLA_REQUIRED=1 (run-scylla-tests.sh).

#[path = "support/updates_store_parity_contract.rs"]
mod contract;

#[cfg(feature = "diesel-backend")]
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

#[cfg(feature = "diesel-backend")]
mod postgres {
    use super::{contract, pg_test_db};
    use mp_server::updates::backends::diesel_pg_backend::{
        DieselPgCounters, DieselPgUpdatesBackend,
    };
    use std::sync::Arc;

    /// PG Updates backend on a fresh migrated database.
    fn backend(label: &str) -> Arc<DieselPgUpdatesBackend> {
        Arc::new(DieselPgUpdatesBackend::new(
            pg_test_db::fresh_pool_with_auto_registered_apps(label, 4),
        ))
    }

    #[test]
    fn postgres_updates_counters_contract() {
        let counters = DieselPgCounters::new(backend("upd_counters"));
        contract::counters_contract(&counters, &counters, &counters);
    }

    #[test]
    fn postgres_updates_pts_message_store_contract() {
        contract::pts_message_store_contract(backend("upd_pts").as_ref());
    }

    #[test]
    fn postgres_updates_qts_message_store_contract() {
        contract::qts_message_store_contract(backend("upd_qts").as_ref());
    }

    #[test]
    fn postgres_updates_channel_message_store_contract() {
        contract::channel_message_store_contract(backend("upd_channel").as_ref());
    }

    #[test]
    fn postgres_updates_push_progress_contract() {
        contract::push_progress_contract(backend("upd_push").as_ref());
    }

    #[test]
    fn postgres_updates_delivery_msg_id_map_contract() {
        contract::delivery_msg_id_map_contract(backend("upd_msgid").as_ref());
    }
}

#[cfg(feature = "scylla-backend")]
mod scylla {
    use super::contract;
    use mp_server::updates::backends::scylla_backend::{
        ensure_updates_schema, ScyllaUpdatesBackend,
    };
    use scylla::client::session_builder::SessionBuilder;
    use std::sync::Arc;

    /// Scylla Updates backend on a fresh keyspace (runtime DDL), or None to skip.
    async fn backend(label: &str) -> Option<ScyllaUpdatesBackend> {
        let points = match std::env::var("SCYLLA_CONTACT_POINTS") {
            Ok(points) => points,
            Err(_) if std::env::var("STORAGE_PARITY_SCYLLA_REQUIRED").as_deref() == Ok("1") => {
                panic!("SCYLLA_CONTACT_POINTS is required for the Scylla Updates parity contracts")
            }
            Err(_) => return None,
        };
        let nodes: Vec<&str> = points.split(',').collect();
        let session = SessionBuilder::new()
            .known_nodes(&nodes)
            .build()
            .await
            .expect("connect ScyllaDB");
        let keyspace = format!("upd_{label}_{}", contract::unique_id());
        ensure_updates_schema(&session, &keyspace)
            .await
            .expect("ensure updates schema");
        Some(
            ScyllaUpdatesBackend::new(Arc::new(session), keyspace)
                .expect("create Scylla Updates backend"),
        )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_updates_counters_contract() {
        let Some(backend) = backend("counters").await else {
            return;
        };
        contract::counters_contract(&backend, &backend, &backend);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_updates_pts_message_store_contract() {
        let Some(backend) = backend("pts").await else {
            return;
        };
        contract::pts_message_store_contract(&backend);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_updates_qts_message_store_contract() {
        let Some(backend) = backend("qts").await else {
            return;
        };
        contract::qts_message_store_contract(&backend);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_updates_channel_message_store_contract() {
        let Some(backend) = backend("channel").await else {
            return;
        };
        contract::channel_message_store_contract(&backend);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_updates_push_progress_contract() {
        let Some(backend) = backend("push").await else {
            return;
        };
        contract::push_progress_contract(&backend);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_updates_delivery_msg_id_map_contract() {
        let Some(backend) = backend("msgid").await else {
            return;
        };
        contract::delivery_msg_id_map_contract(&backend);
    }
}
