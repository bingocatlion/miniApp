//! Migration S2: PostgreSQL-only — MySQL/SQLite/MongoDB/Scylla schema artifact checks removed with those backends.
use std::path::Path;

#[test]
fn device_token_endpoint_has_native_sql_migrations_for_each_sql_dialect() {
    {
        let path = "migrations-im/2026-08-20-000031_create_device_token_endpoints/up.sql";
        assert!(
            Path::new(env!("CARGO_MANIFEST_DIR")).join(path).is_file(),
            "missing device-token endpoint migration: {path}"
        );
    }
}

#[test]
fn device_token_endpoint_sql_rollbacks_drop_the_transaction_lock_table() {
    {
        let path = "migrations-im/2026-08-20-000031_create_device_token_endpoints/down.sql";
        let contents = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(path))
            .expect("read device-token endpoint rollback migration");
        assert!(
            contents.contains("DROP TABLE IF EXISTS device_token_endpoint_locks"),
            "rollback leaves endpoint transaction locks behind: {path}"
        );
    }
}
