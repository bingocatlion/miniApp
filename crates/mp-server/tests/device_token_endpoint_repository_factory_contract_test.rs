//! Migration S2: PostgreSQL-only — non-PG branch/adapter expectations removed with those backends.
use std::fs;

#[test]
fn device_token_endpoint_factory_selects_only_native_adapters_and_fails_closed() {
    let source = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/repository/im_factory.rs"
    ))
    .expect("read the IM repository factories of DatabaseManager");
    let start = source
        .find("pub fn device_token_endpoint_repository")
        .expect("device-token endpoint factory must exist");
    let tail = &source[start..];
    let end = tail
        .find("    /// 获取群聊 Repository")
        .expect("device-token endpoint factory boundary");
    let factory = &tail[..end];

    {
        let backend = "DatabaseBackend::Diesel";
        assert!(
            factory.contains(backend),
            "missing native branch: {backend}"
        );
    }
    {
        let adapter = "DieselDeviceTokenEndpointRepository";
        assert!(
            factory.contains(adapter),
            "missing native adapter: {adapter}"
        );
    }
    assert!(factory.contains("RepositoryError::Configuration"));
    assert!(!factory.contains("StateBacked"));
    assert!(!factory.contains("unwrap()"));
}
