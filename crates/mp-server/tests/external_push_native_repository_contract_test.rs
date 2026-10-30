use std::fs;

fn source(relative_path: &str) -> String {
    fs::read_to_string(format!("{}/{}", env!("CARGO_MANIFEST_DIR"), relative_path))
        .unwrap_or_else(|error| panic!("read {relative_path}: {error}"))
}

#[test]
fn production_push_assembly_uses_the_native_token_resolver() {
    let protocol_server = source("src/messaging/protocol_server.rs");
    let integration = source("src/messaging/integration.rs");
    let runtime = source("src/updates/push/external_push_runtime.rs");
    let resolver = source("src/updates/push/external_push_token_resolver.rs");

    let assembly_start = protocol_server
        .find("fn build_external_push_runtime_parts")
        .expect("production push assembly must exist");
    let assembly = format!("{}\n{}", &protocol_server[assembly_start..], integration);
    assert!(assembly.contains("ExternalPushTokenResolver"));
    assert!(assembly.contains("EndpointExternalPushTokenResolver"));
    assert!(assembly.contains("device_token_endpoint_repository"));
    assert!(!assembly.contains("build_sql_device_token_store"));
    assert!(!assembly.contains("SqlDeviceTokenStore"));
    assert!(!assembly.contains("StateBacked"));

    assert!(runtime.contains("ExternalPushTokenResolver"));
    assert!(!runtime.contains("DeviceTokenStore"));

    // S4-C08 (P2-IM): the plaintext RepositoryExternalPushTokenResolver (DevicePushTokenUserScope,
    // remove_exact) is retired; the trusted tenant derivation now lives in the endpoint resolver, which resolves
    // sealed endpoints only through the complete owner scope.
    assert!(!resolver.contains("RepositoryExternalPushTokenResolver"));
    assert!(resolver.contains("find_by_id(user_id)"));
    assert!(resolver.contains("TenantAppMappingFilter"));
    assert!(resolver.contains("list_for_owner(&owner_scope)"));
}
