use std::fs;
use std::path::PathBuf;

const FOUR_LAYER_MESSAGE_FIELDS: &[&str] = &[
    "pts_count",
    "qts_count",
    "target_device_id",
    "account_seq",
    "delivery_seq",
];

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(relative_path: &str) -> String {
    fs::read_to_string(repo_root().join(relative_path))
        .unwrap_or_else(|err| panic!("read {relative_path}: {err}"))
}

#[test]
fn updates_postgres_migrations_cover_four_layer_message_fields() {
    let create_updates = read("migrations-im/2026-04-11-000018_create_updates_tables/up.sql");
    let four_layer_migration =
        read("migrations-im/2026-06-29-000001_add_updates_four_layer_fields/up.sql");
    let combined = format!("{create_updates}\n{four_layer_migration}");

    for table in [
        "pts_messages",
        "qts_messages",
        "channel_pts_messages",
        "seq_queue",
    ] {
        assert!(
            combined.contains(table),
            "PostgreSQL updates migrations must define {table}"
        );
    }
    for field in FOUR_LAYER_MESSAGE_FIELDS {
        assert!(
            combined.contains(field),
            "PostgreSQL updates migrations missing four-layer field {field}"
        );
    }
}

#[test]
fn updates_postgres_migrations_cover_delivery_msg_id_map() {
    let migration = read("migrations-im/2026-06-29-000001_add_updates_four_layer_fields/up.sql");

    for required in [
        "delivery_msg_id_map",
        "app_id",
        "user_id",
        "device_id",
        "msg_id",
        "delivery_seq",
        "created_at",
        "expires_at",
    ] {
        assert!(
            migration.contains(required),
            "PostgreSQL delivery msg_id map migration missing {required}"
        );
    }
    assert!(
        migration.contains("PRIMARY KEY (app_id, user_id, device_id, msg_id)"),
        "delivery_msg_id_map must use app/user/device/msg primary key"
    );
}

#[test]
fn updates_postgres_migrations_cover_event_dedup() {
    let migration = read("migrations-im/2026-06-29-000001_add_updates_four_layer_fields/up.sql");

    for required in [
        "CREATE TABLE IF NOT EXISTS event_dedup",
        "event_id TEXT PRIMARY KEY",
        "expires_at BIGINT NOT NULL",
        "created_at BIGINT NOT NULL",
        "idx_event_dedup_expires_at",
    ] {
        assert!(
            migration.contains(required),
            "PostgreSQL event_dedup migration missing {required}"
        );
    }
}

/// Keeps the deployed dead-letter lifecycle columns and due index in the migration.
#[test]
fn updates_postgres_migration_installs_dead_letter_lifecycle() {
    let migration = read("../../db/migrations/im/2026-10-30-000100_0100_ab_im_baseline/up.sql");
    let (_, table_and_rest) = migration
        .split_once("CREATE TABLE ab_im.updates_dead_letters (")
        .expect("the IM migration creates the canonical dead-letter table");
    let (table, _) = table_and_rest
        .split_once("\n);")
        .expect("end of dead-letter table");
    for column in [
        "app_id",
        "tenant_id",
        "status",
        "attempt_count",
        "last_attempt_at",
        "next_retry_at",
        "resolved_at",
        "last_error",
        "claim_status",
        "watermark_may_have_advanced",
        "delivery_seq_may_have_advanced",
        "replayed_from_event_id",
    ] {
        assert!(
            table
                .lines()
                .any(|line| line.trim_start().starts_with(&format!("{column} "))),
            "the canonical dead-letter table must include {column}"
        );
    }
    assert!(migration.contains(
        "CREATE INDEX idx_updates_dead_letters_due ON ab_im.updates_dead_letters USING btree (status, next_retry_at, created_at)"
    ));
}

#[test]
fn updates_postgres_migrations_cover_independent_account_and_delivery_seq_counters() {
    let up = read("migrations-im/2026-06-29-000001_add_updates_four_layer_fields/up.sql");
    let down = read("migrations-im/2026-06-29-000001_add_updates_four_layer_fields/down.sql");

    for table in ["account_seq_counters", "delivery_seq_counters"] {
        assert!(
            up.contains(&format!("CREATE TABLE IF NOT EXISTS {table}")),
            "PostgreSQL migration must create independent {table}"
        );
        assert!(
            up.contains("partition_key TEXT PRIMARY KEY"),
            "{table} must use partition_key primary key"
        );
        assert!(
            up.contains("counter_value BIGINT NOT NULL DEFAULT 0"),
            "{table} must store counter_value"
        );
        assert!(
            down.contains(&format!("DROP TABLE IF EXISTS {table}")),
            "PostgreSQL rollback must drop {table}"
        );
    }
}

#[test]
fn updates_postgres_migrations_cover_external_push_failures_table() {
    let up = read("migrations-im/2026-06-29-000001_add_updates_four_layer_fields/up.sql");
    let down = read("migrations-im/2026-06-29-000001_add_updates_four_layer_fields/down.sql");

    for required in [
        "CREATE TABLE IF NOT EXISTS external_push_failures",
        "failure_id TEXT PRIMARY KEY",
        "app_id BIGINT NOT NULL",
        "user_id BIGINT NOT NULL",
        "device_id BIGINT NULL",
        "device_ids JSONB NOT NULL",
        "push_type TEXT NOT NULL",
        "provider TEXT NOT NULL",
        "provider_error TEXT NOT NULL",
        "event_id_or_msg_id TEXT NULL",
        "attempt_count INT NOT NULL DEFAULT 0",
        "first_failed_at BIGINT NOT NULL",
        "last_failed_at BIGINT NOT NULL",
        "next_retry_at BIGINT NULL",
        "status TEXT NOT NULL",
        "last_error TEXT NULL",
        "next_retry_at_or_status TEXT NOT NULL",
        "idx_external_push_failures_due",
        "uq_external_push_failures_scope",
    ] {
        assert!(
            up.contains(required),
            "PostgreSQL external_push_failures migration missing {required}"
        );
    }

    assert!(
        up.contains("WHERE status IN ('pending', 'retrying')"),
        "external_push_failures due index must only scan retryable statuses"
    );
    assert!(
        down.contains("DROP TABLE IF EXISTS external_push_failures"),
        "PostgreSQL rollback must drop external_push_failures"
    );
}

#[test]
fn external_push_failure_endpoint_identity_migrations_cover_native_sql_backends() {
    {
        let path =
            "migrations-im/2026-08-21-000032_add_external_push_failure_endpoint_identity/up.sql";
        let migration = read(path);
        assert!(
            migration.contains("endpoint_identity TEXT NULL"),
            "{path} must add the nullable endpoint identity column"
        );
    }
}
