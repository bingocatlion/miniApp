//! Contract for initializing the native platform host through its UniFFI entry point.

#![cfg(feature = "host")]

use std::sync::Arc;

use mp_sdk_ffi::{MpConfig, MpSdkBuilder, PlatformDeviceSigner, SdkError};

struct NoNetworkSigner;

impl PlatformDeviceSigner for NoNetworkSigner {
    /// Foundation initialization must never request a device signature.
    fn sign_device(&self, _input: Vec<u8>) -> Result<Vec<u8>, SdkError> {
        panic!("initializing the foundation must not sign network requests");
    }
}

/// Builds, reuses, rejects incompatible configuration and closes a native foundation.
#[tokio::test]
async fn should_initialize_and_close_the_native_host_without_network() {
    let storage = tempfile::tempdir().unwrap();
    let config = MpConfig {
        host_key: format!("hk_{}", "A".repeat(24)),
        host_secret: "A".repeat(43),
        base_url: "http://127.0.0.1:1".into(),
        auth_issuer: None,
        storage_root: storage.path().display().to_string(),
        device_id: "ffi-host-contract".into(),
        platform: "ios".into(),
        device_public_key: vec![2; 32],
        virtual_file_prefix: None,
        #[cfg(feature = "im")]
        im: None,
    };
    let builder = MpSdkBuilder::new(config.clone(), Arc::new(NoNetworkSigner)).unwrap();
    let first = builder.build().await.unwrap();
    let second = builder.build().await.unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    let readiness: serde_json::Value =
        serde_json::from_str(&first.readiness_json().unwrap()).unwrap();
    assert_eq!(readiness["foundation"], "ready");
    assert_eq!(
        readiness["modules"],
        serde_json::json!(mp_sdk_core::bridge::compiled_bridge_modules())
    );
    let different = MpConfig {
        device_id: "different-device".into(),
        ..config
    };
    let conflict = MpSdkBuilder::new(different, Arc::new(NoNetworkSigner)).unwrap();
    assert!(matches!(
        conflict.build().await,
        Err(SdkError::AlreadyExists)
    ));
    first.shutdown().await.unwrap();
    second.shutdown().await.unwrap();
    let after: serde_json::Value = serde_json::from_str(&second.readiness_json().unwrap()).unwrap();
    assert_eq!(after["foundation"], "stopped");
    assert!(matches!(
        builder.build().await,
        Err(SdkError::AlreadyExists)
    ));
}

/// Generates both host bindings directly from the feature-filtered UDL outside a crate.
#[test]
fn should_generate_native_host_bindings_offline_from_filtered_udl() {
    let temporary = tempfile::tempdir().unwrap();
    let udl = temporary.path().join("api.udl");
    std::fs::write(&udl, include_str!(concat!(env!("OUT_DIR"), "/api.udl"))).unwrap();
    let generated = temporary.path().join("bindings");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_uniffi-bindgen"))
        .arg("generate")
        .arg(udl)
        .args(["--language", "swift", "--language", "kotlin", "--out-dir"])
        .arg(&generated)
        .env("CARGO_NET_OFFLINE", "true")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let swift = std::fs::read_to_string(generated.join("MpSdk.swift")).unwrap();
    let kotlin = std::fs::read_to_string(generated.join("co/mp/sdk/mp_sdk_ffi.kt"))
        .unwrap()
        .replace('`', "");
    for entry in [
        "prepareLaunch",
        "verifyLaunchTicket",
        "bridgeInvoke",
        "bridgeSubscribe",
    ] {
        assert!(
            swift.contains(&format!("func {entry}(")),
            "Swift missing {entry}"
        );
        assert!(
            kotlin.contains(&format!("fun {entry}(")),
            "Kotlin missing {entry}"
        );
    }
    for (swift_entry, kotlin_entry) in [
        ("class SdkClient", "class SdkClient"),
        ("func createClient(", "fun createClient("),
        ("class ImClient", "class ImClient"),
        ("struct MpWire2Config", "class MpWire2Config"),
        ("func im() async throws", "suspend fun im(): ImClient"),
        ("func subscribeImMessages(", "fun subscribeImMessages("),
        ("protocol ImMessageListener", "interface ImMessageListener"),
        (
            "func history(conversation:",
            "suspend fun history(conversation:",
        ),
        ("func registerPushToken(", "fun registerPushToken("),
    ] {
        assert_eq!(
            swift.contains(swift_entry),
            cfg!(feature = "im"),
            "{swift_entry}"
        );
        assert_eq!(
            kotlin.contains(kotlin_entry),
            cfg!(feature = "im"),
            "{kotlin_entry}"
        );
    }
    assert!(swift.contains("protocol PlatformMediaProcessor"));
    assert!(kotlin.contains("interface PlatformMediaProcessor"));
    for entry in [
        "class P2pClient",
        "class P2pPeerSubscription",
        "class P2pMailboxBatch",
    ] {
        assert_eq!(
            swift.contains(entry),
            cfg!(feature = "p2p"),
            "Swift {entry} gate"
        );
        assert_eq!(
            kotlin.contains(entry),
            cfg!(feature = "p2p"),
            "Kotlin {entry} gate"
        );
    }
    #[cfg(feature = "p2p")]
    for entry in ["onPeer", "mailboxSync"] {
        assert!(
            swift.contains(&format!("func {entry}(")),
            "Swift missing {entry}"
        );
        assert!(
            kotlin.contains(&format!("fun {entry}(")),
            "Kotlin missing {entry}"
        );
    }
}
