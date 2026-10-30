//! S4-C08 (P2-IM): admin device push views read and revoke through the sealed `device_token_endpoints`
//! (DeviceTokenEndpointRepository, owner-scoped); the retired plaintext token stores (`device_push_tokens`,
//! `device_push_token_records`, DeviceTokenRepository) are not used. Replaces the S2 contract that pinned the
//! plaintext repository (retired by design, detailed-design/db/im-alignment.md S4-C08).
use std::fs;

fn source(relative_path: &str) -> String {
    fs::read_to_string(format!("{}/{}", env!("CARGO_MANIFEST_DIR"), relative_path))
        .unwrap_or_else(|error| panic!("read {relative_path}: {error}"))
}

#[test]
fn admin_device_paths_use_the_sealed_endpoint_repository() {
    let common = source("src/api/admin_impl/common.rs");
    let users = source("src/api/admin_impl/admin_users.rs");

    assert!(common.contains("device_token_endpoint_repository()"));
    assert!(common.contains("list_for_owner(&scope)"));
    assert!(common.contains(".unregister(&endpoint.key, scope.owner"));
    for retired in [
        "device_token_repository()",
        "device_push_token_records",
        "remove_exact(",
        "list_for_user(",
    ] {
        assert!(
            !common.contains(retired),
            "admin common.rs must not use retired `{retired}`"
        );
    }
    assert!(!common.contains("FROM device_push_tokens"));
    assert!(!users.contains("seed_admin_user_devices_from_push_tokens"));
    assert!(!users.contains("FROM device_push_tokens"));
    assert!(
        !users.contains("'push_revoked'"),
        "device revocation uses the catalog status `revoked`"
    );
}
