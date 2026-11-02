//! Migration S2: PostgreSQL-only — SQLite/MySQL schema files removed; upstream `full_schema.sql` dump was not
//! migrated (diesel migrations are the schema source of truth).
// The contract is compiled out until f5 task 7.1 rebuilds the mailbox (see below); its helpers stay for that rewrite.
#![allow(dead_code)]
use std::fs;
use std::path::PathBuf;

const REQUIRED_COLUMNS: &[&str] = &[
    "app_id",
    "item_id",
    "sender_account_id",
    "sender_device_id",
    "target_account_id",
    "target_device_id",
    "payload_type",
    "encrypted_payload",
    "encrypted_file_refs",
    "size_bytes",
    "route",
    "delivery_state",
    "trace_id",
    "created_at",
    "expires_at",
];

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn assert_schema_file_contains_contract(relative_path: &str) {
    let content = fs::read_to_string(repo_root().join(relative_path)).expect("read schema file");
    assert!(
        content.contains("p2p_mailbox_items"),
        "{relative_path} must define p2p_mailbox_items"
    );
    for column in REQUIRED_COLUMNS {
        assert!(
            content.contains(column),
            "{relative_path} missing p2p mailbox column {column}"
        );
    }
    assert!(
        content.contains("app_id, target_account_id, target_device_id, item_id"),
        "{relative_path} must keep app/account/device/item primary key ordering"
    );
}

// ADR-0001: the public-schema p2p_mailbox_items chain is not migrated; the mailbox is rebuilt as ab_im_p2p by f5
// task 7.1, which rewrites this contract against that migration (docs/migration/im-legacy-keep.md).
#[cfg(any())]
#[test]
fn p2p_mailbox_schema_is_consistent_across_sql_backends() {
    for relative_path in [
        "src/schema.rs",
        "migrations/2026-05-23-000001_create_p2p_mailbox_items/up.sql",
    ] {
        assert_schema_file_contains_contract(relative_path);
    }
}
