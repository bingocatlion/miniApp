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
    use mp_server::updates::backends::diesel_unified_backend::{
        DieselDeliverySeqCounterFacade, DieselUpdatesBackend,
    };
    use std::sync::Arc;
    use std::time::Duration;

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

    /// The production PostgreSQL allocator reserves the whole batch in one increment.
    #[test]
    fn postgres_delivery_seq_ranges_contract() {
        let url = pg_test_db::fresh_database_url("upd_delivery_range");
        let backend = Arc::new(DieselUpdatesBackend::from_url(&url).expect("open Updates backend"));
        contract::delivery_seq_ranges_contract(&DieselDeliverySeqCounterFacade::new(backend));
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

    /// Both PostgreSQL adapters read and delete scoped ranges on migrated relations.
    #[test]
    fn postgres_delivery_receipt_ranges_contract() {
        let direct = backend("upd_receipt");
        contract::delivery_receipt_range_contract(direct.as_ref(), direct.as_ref());
        let pool = pg_test_db::fresh_pool("upd_receipt_unified", 4);
        pg_test_db::bind_test_apps(&pool, &[contract::DELIVERY_RECEIPT_APP_ID]);
        let unified = DieselUpdatesBackend::new(pool, Duration::from_secs(300));
        contract::delivery_receipt_range_contract(&unified, &unified);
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

    /// A concurrent lease on ScyllaDB cannot reuse any position of another batch.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_delivery_seq_ranges_contract() {
        let Some(backend) = backend("delivery_range").await else {
            return;
        };
        contract::delivery_seq_ranges_contract(&backend);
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

    /// ScyllaDB deletes the bounded delivery range even when clustering keys differ.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scylla_delivery_receipt_ranges_contract() {
        let Some(backend) = backend("receipt").await else {
            return;
        };
        contract::delivery_receipt_range_contract(&backend, &backend);
    }
}

#[cfg(feature = "redis-cache")]
mod redis {
    use super::contract;
    use mp_server::updates::backends::redis_counter::RedisCounterStore;

    /// Redis allocates each delivery batch using one increment on its device key.
    #[test]
    fn redis_delivery_seq_ranges_contract() {
        let url = match std::env::var("UPDATES_REDIS_URL") {
            Ok(url) => url,
            Err(_) if std::env::var("STORAGE_PARITY_REDIS_REQUIRED").as_deref() == Ok("1") => {
                panic!("UPDATES_REDIS_URL is required for the Redis delivery range contract")
            }
            Err(_) => return,
        };
        let counter =
            RedisCounterStore::new(&url, format!("updates:parity:{}", contract::unique_id()))
                .expect("connect Redis counter");
        contract::delivery_seq_ranges_contract(&counter);
    }
}
