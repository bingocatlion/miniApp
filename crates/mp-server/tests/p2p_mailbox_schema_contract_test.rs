//! Contract for the IM-only PostgreSQL mailbox migration (ADR-0001).

const MIGRATION: &str =
    include_str!("../../../db/migrations/im/2026-11-25-000105_0105_ab_im_p2p/up.sql");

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
    "tenant_id",
];

/// Verifies that the scoped table retains the upstream key and encrypted payload layout.
#[test]
fn p2p_mailbox_schema_preserves_the_device_key_and_binds_the_app_to_its_tenant() {
    let body = MIGRATION
        .split_once("CREATE TABLE ab_im.p2p_mailbox_items (")
        .expect("the IM migration defines the mailbox")
        .1
        .split_once("\n);")
        .expect("mailbox table block")
        .0;
    for column in REQUIRED_COLUMNS {
        assert!(
            body.lines()
                .any(|line| line.split_whitespace().next() == Some(column)),
            "missing p2p mailbox column {column}"
        );
    }
    assert!(body.contains("PRIMARY KEY (app_id, target_account_id, target_device_id, item_id)"));
    assert!(
        body.contains("FOREIGN KEY (tenant_id, app_id) REFERENCES ab_im.tenant_app_id_mappings")
    );
}
