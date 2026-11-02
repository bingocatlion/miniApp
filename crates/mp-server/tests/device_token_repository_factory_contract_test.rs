//! S4-C08 (P2-IM): the legacy plaintext push token stores are retired. Push endpoints are only persisted sealed
//! (`device_token_endpoints`, DeviceTokenEndpointRepository); no factory, repository or SQL store for plaintext
//! device tokens remains, and the migrations drop both legacy tables. Replaces the S2 factory contract of the
//! retired DeviceTokenRepository.
use std::fs;

fn read(relative: &str) -> String {
    fs::read_to_string(format!("{}/{}", env!("CARGO_MANIFEST_DIR"), relative))
        .unwrap_or_else(|error| panic!("read {relative}: {error}"))
}

#[test]
fn plaintext_device_token_stores_are_retired() {
    // DatabaseManager's IM factories live in repository/im_factory.rs (f2 copy, `im` gated).
    let manager = format!(
        "{}{}",
        read("src/repository/mod.rs"),
        read("src/repository/im_factory.rs")
    );
    assert!(
        !manager.contains("pub fn device_token_repository"),
        "no plaintext token factory"
    );
    assert!(
        manager.contains("pub fn device_token_endpoint_repository"),
        "sealed endpoint factory remains"
    );
    for retired in [
        "src/repository/diesel_impl/device_token.rs",
        "src/repository/scylla_impl/device_token.rs",
        "src/updates/push/token_store_sql.rs",
    ] {
        assert!(
            !std::path::Path::new(&format!("{}/{}", env!("CARGO_MANIFEST_DIR"), retired)).exists(),
            "{retired} must be removed"
        );
    }
    assert!(!read("src/repository/traits.rs").contains("pub trait DeviceTokenRepository"));
    let migration = read("migrations-im/2026-10-27-100005_ab_im_push_devices/up.sql");
    assert!(migration.contains("DROP TABLE IF EXISTS ab_im.device_push_tokens;"));
    assert!(migration.contains("DROP TABLE IF EXISTS device_push_token_records;"));
}
