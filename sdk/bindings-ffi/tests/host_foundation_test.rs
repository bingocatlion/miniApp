//! Contract for initializing the native platform host through its UniFFI entry point.

#![cfg(feature = "host")]

use std::sync::{Arc, Mutex};

use mp_sdk_ffi::{
    BridgeCallError, ConsentCallback, ConsentPrompt, EventListener, LaunchCheckError, LogLevel,
    LoggingConfig, MpConfig, MpSdkBuilder, PlatformConsentUi, PlatformDeviceSigner,
    PlatformSecureCredentialStore, SdkError, SdkLogSink, SdkModule, SecureStorage,
    StorageBackendType,
};

struct NoNetworkSigner;

struct LogCollector(tokio::sync::mpsc::UnboundedSender<(LogLevel, String, String)>);

impl SdkLogSink for LogCollector {
    /// Receives the event through the native host callback port.
    fn log(&self, level: LogLevel, target: String, message: String) {
        let _ = self.0.send((level, target, message));
    }
}

struct NoConsentPrompt;

#[derive(Default)]
struct LogoutCredentialStore {
    deleted_namespaces: Mutex<Vec<String>>,
}

#[derive(Default)]
struct KeyedLogoutStore(Mutex<Vec<(String, String)>>);

impl SecureStorage for KeyedLogoutStore {
    /// Foundation setup and logout must not load stored credential data.
    fn get(&self, _: String, _: String) -> Result<Option<Vec<u8>>, SdkError> {
        panic!("no credential read during setup or logout");
    }

    /// Foundation setup and logout must never persist new records.
    fn put(&self, _: String, _: String, _: Vec<u8>) -> Result<(), SdkError> {
        panic!("no credential write during setup or logout");
    }

    /// Records the exact pair used for SDK logout.
    fn delete(&self, namespace: String, key: String) -> Result<(), SdkError> {
        self.0.lock().unwrap().push((namespace, key));
        Ok(())
    }
}

impl PlatformSecureCredentialStore for LogoutCredentialStore {
    /// Construction and logout must not decode the protected record.
    fn read_credential(&self, _: String) -> Result<Option<Vec<u8>>, SdkError> {
        panic!("foundation construction and logout must not read the vault");
    }

    /// Construction and logout must not generate a protected record.
    fn write_credential(&self, _: String, _: Vec<u8>) -> Result<(), SdkError> {
        panic!("foundation construction and logout must not write the vault");
    }

    /// Records the device vault removed by the host logout path.
    fn delete_credential(&self, namespace: String) -> Result<(), SdkError> {
        self.deleted_namespaces.lock().unwrap().push(namespace);
        Ok(())
    }
}

impl PlatformConsentUi for NoConsentPrompt {
    /// Foundation initialization must not ask the user to approve any scopes.
    fn show_consent(&self, _: ConsentPrompt, _: Arc<ConsentCallback>) {
        panic!("initializing the foundation must not present consent");
    }
}

impl PlatformDeviceSigner for NoNetworkSigner {
    /// Foundation initialization must never request a device signature.
    fn sign_device(&self, _input: Vec<u8>) -> Result<Vec<u8>, SdkError> {
        panic!("initializing the foundation must not sign network requests");
    }
}

/// Supplies a host configuration capable of local authorization checks without network access.
fn offline_host_config(storage_root: &std::path::Path) -> MpConfig {
    MpConfig {
        host_key: format!("hk_{}", "A".repeat(24)),
        host_secret: "A".repeat(43),
        base_url: "http://127.0.0.1:1".into(),
        auth_issuer: None,
        storage_root: storage_root.display().to_string(),
        device_id: "ffi-host-contract".into(),
        platform: "ios".into(),
        device_public_key: vec![2; 32],
        virtual_file_prefix: None,
        #[cfg(feature = "im")]
        im: None,
    }
}

/// Uses the selected module set for registration and freezes it at the first successful build.
#[tokio::test]
async fn should_advertise_only_the_selected_native_bridge_modules() {
    let storage = tempfile::tempdir().unwrap();
    let builder = MpSdkBuilder::new(
        offline_host_config(storage.path()),
        Arc::new(NoNetworkSigner),
    )
    .unwrap();
    builder
        .set_modules(vec![SdkModule::File, SdkModule::File])
        .unwrap();
    let sdk = builder.build().await.unwrap();
    let readiness: serde_json::Value =
        serde_json::from_str(&sdk.readiness_json().unwrap()).unwrap();
    assert_eq!(
        readiness["modules"],
        serde_json::json!(["MPAuth", "MPFile"])
    );
    assert!(matches!(
        builder.set_modules(vec![SdkModule::Store]),
        Err(SdkError::AlreadyExists { .. })
    ));
    assert!(Arc::ptr_eq(&sdk, &builder.build().await.unwrap()));
    sdk.shutdown().await.unwrap();
}

/// Writes a usable redacted file through the native callback setup and rejects an escaping path.
#[tokio::test]
async fn should_deliver_filtered_native_logs_and_write_the_requested_private_file() {
    let storage = tempfile::tempdir().unwrap();
    let builder = MpSdkBuilder::new(
        offline_host_config(storage.path()),
        Arc::new(NoNetworkSigner),
    )
    .unwrap();
    let (send, mut logs) = tokio::sync::mpsc::unbounded_channel();
    builder.set_log_sink(Arc::new(LogCollector(send))).unwrap();
    let config = |name: &str| LoggingConfig {
        level: LogLevel::Info,
        enable_file_logging: true,
        log_file_path: Some(name.into()),
        enable_json_format: true,
    };
    builder.set_logging(config("../outside.jsonl")).unwrap();
    assert!(matches!(
        builder.build().await,
        Err(SdkError::ConfigurationError { .. })
    ));
    builder.set_logging(config("sdk-instance.jsonl")).unwrap();
    let sdk = builder.build().await.unwrap();
    let (level, target, startup) =
        tokio::time::timeout(std::time::Duration::from_secs(3), logs.recv())
            .await
            .unwrap()
            .unwrap();
    assert!(matches!(level, LogLevel::Info));
    assert_eq!(target, "mp_sdk_core::facade");
    assert_eq!(startup, "initialized platform SDK foundation");
    let file = std::fs::read_to_string(storage.path().join("sdk-instance.jsonl")).unwrap();
    let event: serde_json::Value = serde_json::from_str(file.trim_end()).unwrap();
    assert_eq!(event["message"], startup);
    assert_eq!(event["level"], "INFO");
    assert!(matches!(
        builder.set_logging(config("other.jsonl")),
        Err(SdkError::AlreadyExists { .. })
    ));
    sdk.shutdown().await.unwrap();
    let (_, _, stopped) = tokio::time::timeout(std::time::Duration::from_secs(3), logs.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(stopped.starts_with("published SDK foundation shutdown result"));
}

/// Rejects a browser-only backend and keeps the native mode fixed for a live storage root.
#[tokio::test]
async fn should_validate_the_native_store_backend_and_keep_it_fixed_after_build() {
    let storage = tempfile::tempdir().unwrap();
    let make_builder = || {
        MpSdkBuilder::new(
            offline_host_config(storage.path()),
            Arc::new(NoNetworkSigner),
        )
        .unwrap()
    };
    let builder = make_builder();
    let error = builder
        .set_storage_backend(StorageBackendType::IndexedDb)
        .unwrap_err();
    assert_eq!(error.failure().code, 9012);
    builder
        .set_storage_backend(StorageBackendType::Memory)
        .unwrap();
    let sdk = builder.build().await.unwrap();
    assert!(matches!(
        builder.set_storage_backend(StorageBackendType::Sqlite),
        Err(SdkError::AlreadyExists { .. })
    ));
    assert!(matches!(
        make_builder().build().await,
        Err(SdkError::AlreadyExists { .. })
    ));
    assert!(!storage.path().join("app-kv.sqlite3").exists());
    sdk.shutdown().await.unwrap();
}

/// Invalid locales leave the builder available for a corrected configuration.
#[tokio::test]
async fn should_reject_invalid_native_locale_without_reserving_the_foundation() {
    let temporary = tempfile::tempdir().unwrap();
    let storage = temporary.path().join("sdk");
    let config = || offline_host_config(&storage);
    let builder = MpSdkBuilder::new(config(), Arc::new(NoNetworkSigner)).unwrap();
    for invalid in ["", "en_US", "en-US,de", "en\r\nX-Language: de", "en--US"] {
        builder.set_locale(invalid.into()).unwrap();
        assert!(matches!(
            builder.build().await,
            Err(SdkError::ConfigurationError { .. })
        ));
        assert!(!storage.exists());
    }
    builder.set_locale("zh-Hant-TW".into()).unwrap();
    let sdk = builder.build().await.unwrap();
    assert!(matches!(
        builder.set_locale("ja-JP".into()),
        Err(SdkError::AlreadyExists { .. })
    ));
    let conflict = MpSdkBuilder::new(config(), Arc::new(NoNetworkSigner)).unwrap();
    conflict.set_locale("ja-JP".into()).unwrap();
    assert!(matches!(
        conflict.build().await,
        Err(SdkError::AlreadyExists { .. })
    ));
    sdk.shutdown().await.unwrap();
}

/// Rejects unsupported module configuration before creating the SDK and permits a corrected retry.
#[tokio::test]
async fn should_validate_native_module_selection_before_building_foundation() {
    let temporary = tempfile::tempdir().unwrap();
    let storage = temporary.path().join("sdk");
    let builder =
        MpSdkBuilder::new(offline_host_config(&storage), Arc::new(NoNetworkSigner)).unwrap();
    builder.set_modules(vec![SdkModule::P2p]).unwrap();
    assert!(matches!(builder.build().await, Err(err) if err.failure().code == 9012));
    assert!(!storage.exists());
    #[cfg(not(feature = "im"))]
    {
        builder.set_modules(vec![SdkModule::Im]).unwrap();
        assert!(matches!(builder.build().await, Err(err) if err.failure().code == 9012));
    }
    builder.set_modules(vec![]).unwrap();
    let sdk = builder.build().await.unwrap();
    let readiness: serde_json::Value =
        serde_json::from_str(&sdk.readiness_json().unwrap()).unwrap();
    assert_eq!(readiness["modules"], serde_json::json!(["MPAuth"]));
    sdk.shutdown().await.unwrap();
}

/// An unused Wire2 configuration does not prevent an IM-capable build from running as Store only.
#[cfg(feature = "im")]
#[tokio::test]
async fn should_skip_wire2_configuration_when_native_im_is_disabled() {
    let storage = tempfile::tempdir().unwrap();
    let mut config = offline_host_config(storage.path());
    config.im = Some(mp_sdk_ffi::MpWire2Config {
        app_ref: " ".into(),
        noise_private_key: vec![3; 32],
    });
    let builder = MpSdkBuilder::new(config, Arc::new(NoNetworkSigner)).unwrap();
    builder.set_modules(vec![SdkModule::Im]).unwrap();
    assert!(builder.build().await.is_err());
    builder.set_modules(vec![SdkModule::Store]).unwrap();
    let sdk = builder.build().await.unwrap();
    let readiness: serde_json::Value =
        serde_json::from_str(&sdk.readiness_json().unwrap()).unwrap();
    assert_eq!(
        readiness["modules"],
        serde_json::json!(["MPAuth", "MPStore"])
    );
    assert_eq!(sdk.readiness().im, mp_sdk_ffi::ReadinessIm::Disabled);
    sdk.shutdown().await.unwrap();
}

/// Builds, reuses, rejects incompatible configuration and closes a native foundation.
#[tokio::test]
async fn should_initialize_and_close_the_native_host_without_network() {
    let storage = tempfile::tempdir().unwrap();
    let config = offline_host_config(storage.path());
    let builder = MpSdkBuilder::new(config.clone(), Arc::new(NoNetworkSigner)).unwrap();
    builder.set_consent_ui(Arc::new(NoConsentPrompt)).unwrap();
    let credentials = Arc::new(LogoutCredentialStore::default());
    builder
        .set_secure_credential_store(credentials.clone())
        .unwrap();
    let first = builder.build().await.unwrap();
    let second = builder.build().await.unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert!(matches!(
        builder.set_consent_ui(Arc::new(NoConsentPrompt)),
        Err(SdkError::AlreadyExists { .. })
    ));
    assert!(matches!(
        builder.set_secure_credential_store(credentials.clone()),
        Err(SdkError::AlreadyExists { .. })
    ));
    let readiness: serde_json::Value =
        serde_json::from_str(&first.readiness_json().unwrap()).unwrap();
    let typed = first.readiness();
    assert_eq!(typed.foundation, mp_sdk_ffi::ReadinessFoundation::Ready);
    assert_eq!(typed.account, mp_sdk_ffi::ReadinessAccount::Unbound);
    assert_eq!(typed, serde_json::from_value(readiness.clone()).unwrap());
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
        Err(SdkError::AlreadyExists { .. })
    ));
    assert!(credentials.deleted_namespaces.lock().unwrap().is_empty());
    first.on_host_logout().await.unwrap();
    first.shutdown().await.unwrap();
    second.shutdown().await.unwrap();
    let deleted = credentials.deleted_namespaces.lock().unwrap();
    let [namespace] = deleted.as_slice() else {
        panic!("only host logout must delete the protected record");
    };
    assert_eq!(namespace.strip_prefix("app-refresh-v1-").unwrap().len(), 64);
    let after: serde_json::Value = serde_json::from_str(&second.readiness_json().unwrap()).unwrap();
    assert_eq!(
        second.readiness().foundation,
        mp_sdk_ffi::ReadinessFoundation::Stopped
    );
    assert_eq!(after["foundation"], "stopped");
    assert!(matches!(
        builder.build().await,
        Err(SdkError::AlreadyExists { .. })
    ));
}

/// A keyed host can reopen the same credential slot that the original setter used.
#[tokio::test]
async fn should_reopen_the_same_refresh_namespace_with_keyed_secure_storage() {
    let storage = tempfile::tempdir().unwrap();
    let config = offline_host_config(storage.path());
    let old_store = Arc::new(LogoutCredentialStore::default());
    let legacy_builder = MpSdkBuilder::new(config.clone(), Arc::new(NoNetworkSigner)).unwrap();
    legacy_builder
        .set_secure_credential_store(old_store.clone())
        .unwrap();
    let legacy = legacy_builder.build().await.unwrap();
    legacy.on_host_logout().await.unwrap();
    legacy.shutdown().await.unwrap();
    let old_namespace = old_store.deleted_namespaces.lock().unwrap()[0].clone();

    let keyed = Arc::new(KeyedLogoutStore::default());
    let builder = MpSdkBuilder::new(config.clone(), Arc::new(NoNetworkSigner)).unwrap();
    builder.set_secure_storage(keyed.clone()).unwrap();
    let sdk = builder.build().await.unwrap();
    assert!(matches!(
        builder.set_secure_storage(keyed.clone()),
        Err(SdkError::AlreadyExists { .. })
    ));
    sdk.shutdown().await.unwrap();
    assert!(keyed.0.lock().unwrap().is_empty());

    let reopened = MpSdkBuilder::new(config, Arc::new(NoNetworkSigner)).unwrap();
    reopened.set_secure_storage(keyed.clone()).unwrap();
    let sdk = reopened.build().await.unwrap();
    sdk.on_host_logout().await.unwrap();
    sdk.shutdown().await.unwrap();
    assert_eq!(*keyed.0.lock().unwrap(), [(old_namespace, "grants".into())]);
}

/// Distinguishes a missing offline decision from input failure and keeps the legacy API stable.
#[tokio::test]
async fn should_preserve_no_cache_launch_code_in_native_host() {
    let storage = tempfile::tempdir().unwrap();
    let sdk = MpSdkBuilder::new(
        offline_host_config(storage.path()),
        Arc::new(NoNetworkSigner),
    )
    .unwrap()
    .build()
    .await
    .unwrap();
    let app_id = "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ";
    assert!(matches!(
        sdk.prepare_launch_with_details(app_id.into()).await,
        Err(LaunchCheckError::Platform { code: 9001 })
    ));
    assert!(matches!(
        sdk.prepare_launch_with_details(String::new()).await,
        Err(LaunchCheckError::Sdk {
            reason: SdkError::InvalidInput { .. }
        })
    ));
    assert!(matches!(
        sdk.prepare_launch(app_id.into()).await,
        Err(SdkError::ApiError { .. })
    ));
    sdk.shutdown().await.unwrap();
}

/// Checks that an explicit device enrollment failure still reaches the typed launch wrapper.
#[tokio::test]
async fn should_preserve_platform_launch_rejection_code() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::Duration,
    };

    let storage = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let sdk = MpSdkBuilder::new(
        MpConfig {
            base_url: format!("http://{}", listener.local_addr().unwrap()),
            ..offline_host_config(storage.path())
        },
        Arc::new(NoNetworkSigner),
    )
    .unwrap()
    .build()
    .await
    .unwrap();
    let reply = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut buffer = [0; 2048];
        let mut request = Vec::new();
        while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            let count = socket.read(&mut buffer).unwrap();
            assert!(count > 0);
            request.extend_from_slice(&buffer[..count]);
        }
        assert!(request.starts_with(b"POST /v1/dist/device:register HTTP/1.1\r\n"));
        let body = r#"{"code":1206,"error_key":"error.user.device_limit","request_id":"fixture-native-launch"}"#;
        write!(socket, "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let result = sdk
        .prepare_launch_with_details("mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ".into())
        .await;
    assert!(matches!(
        result,
        Err(LaunchCheckError::Platform { code: 1206 })
    ));
    reply.join().unwrap();
    sdk.shutdown().await.unwrap();
}

struct NoBridgeEvents;

impl EventListener for NoBridgeEvents {
    /// A rejected subscription never attaches a listener.
    fn on_event(&self, _event_json: String) {
        panic!("rejected bridge subscription delivered an event");
    }
}

/// Checks the exact bridge envelope across both native admission APIs.
#[tokio::test]
async fn should_preserve_structured_native_bridge_rejections() {
    use serde_json::{json, Value};

    let storage = tempfile::tempdir().unwrap();
    let sdk = MpSdkBuilder::new(
        offline_host_config(storage.path()),
        Arc::new(NoNetworkSigner),
    )
    .unwrap()
    .build()
    .await
    .unwrap();
    let catalog: Value =
        serde_json::from_str(include_str!("../../tests/bridge-fixtures/catalog.json")).unwrap();
    let mut envelope = catalog["envelope"].clone();
    envelope["ticket"] = json!("missing");
    let app_id = envelope["appId"].as_str().unwrap().to_owned();
    let data = json!({ "__mp": envelope }).to_string();
    let reject = sdk
        .bridge_invoke_with_details(
            "MPUpdate".into(),
            "MPUpdate.watch".into(),
            data.clone(),
            Some(app_id.clone()),
        )
        .await
        .unwrap_err();
    let mut expected = catalog["failures"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "ticket_mismatch")
        .unwrap()["result"]
        .clone();
    let BridgeCallError::Rejected { failure_json } = reject else {
        panic!("expected an invocation rejection with the wire body");
    };
    assert_eq!(
        serde_json::from_str::<Value>(&failure_json).unwrap(),
        expected
    );

    let reject = sdk
        .bridge_subscribe_with_details(
            "MPUpdate".into(),
            "missing".into(),
            Arc::new(NoBridgeEvents),
            Some(app_id.clone()),
        )
        .err()
        .unwrap();
    let BridgeCallError::Rejected { failure_json } = reject else {
        panic!("expected a subscription rejection with the wire body");
    };
    expected["request_id"] = Value::Null;
    expected["errMsg"] = json!("MPUpdate.onEvent:fail ticket mismatch");
    assert_eq!(
        serde_json::from_str::<Value>(&failure_json).unwrap(),
        expected
    );

    assert!(matches!(
        sdk.bridge_invoke(
            "MPUpdate".into(),
            "MPUpdate.watch".into(),
            data,
            Some(app_id)
        )
        .await,
        Err(SdkError::ApiError { .. })
    ));
    sdk.shutdown().await.unwrap();
}

/// Generates both host bindings directly from the feature-filtered UDL outside a crate.
/// Keeps local media usable without a network client or a shared cache root.
#[tokio::test]
async fn should_open_and_reopen_native_local_media_without_authentication() {
    let directory = tempfile::tempdir().unwrap();
    let storage = directory.path().join("local-media").display().to_string();
    let files = mp_sdk_ffi::FileManager::open_local(storage.clone())
        .await
        .unwrap();
    let source = directory.path().join("media.webm");
    std::fs::write(&source, b"local media").unwrap();
    let file_id = files
        .import_local_media_file(source.display().to_string(), Some("local-media".to_owned()))
        .await
        .unwrap();
    let error = files
        .upload_large_file(b"remote".to_vec(), "remote.txt".into(), None)
        .await
        .unwrap_err();
    assert_eq!(error.failure().code, 9012);
    drop(files);
    let reopened = mp_sdk_ffi::FileManager::open_local(storage).await.unwrap();
    let cached = reopened
        .probe_cached_file_json(file_id, None)
        .await
        .unwrap();
    let cached: serde_json::Value = serde_json::from_str(&cached).unwrap();
    let cached_path = std::path::Path::new(cached["local_path"].as_str().unwrap());
    assert!(cached_path.starts_with(directory.path().join("local-media")));
    assert_eq!(std::fs::read(cached_path).unwrap(), b"local media");
}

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
    assert!(
        swift.contains("func setLogSink(sink: SdkLogSink) throws"),
        "Swift needs an instance log sink callback"
    );
    assert!(swift.contains("func setLogging(config: LoggingConfig) throws"));
    assert!(kotlin.contains("fun setLogSink(sink: SdkLogSink)"));
    assert!(kotlin.contains("fun setLogging(config: LoggingConfig)"));
    assert!(
        swift.contains("func setStorageBackend(backend: StorageBackendType) throws"),
        "Swift needs the typed native Store backend selection"
    );
    assert!(kotlin.contains("fun setStorageBackend(backend: StorageBackendType)"));
    assert!(swift.contains("func setStoreLimitBytes(limitBytes: UInt64) throws"));
    assert!(swift.contains("func info() async throws  -> StoreInfo"));
    assert!(kotlin.contains("fun setStoreLimitBytes(limitBytes: kotlin.ULong)"));
    assert!(kotlin.contains("suspend fun info(): StoreInfo"));
    assert!(
        swift.contains("func setLocale(locale: String) throws"),
        "Swift needs a native host locale configuration"
    );
    assert!(
        kotlin.contains("fun setLocale(locale: kotlin.String)"),
        "Kotlin needs a native host locale configuration"
    );
    assert!(
        swift.contains("func setModules(modules: [SdkModule]) throws"),
        "Swift needs a typed host module selection"
    );
    assert!(
        kotlin.contains("fun setModules(modules: List<SdkModule>)"),
        "Kotlin needs a typed host module selection"
    );
    assert!(
        swift.contains("func file() throws  -> AppFileClient"),
        "Swift needs the application-scoped file client"
    );
    assert!(
        kotlin.contains("fun file(): AppFileClient"),
        "Kotlin needs the application-scoped file client"
    );
    assert!(
        swift.contains("struct ReadinessVector")
            && swift.contains("func readiness() throws  -> ReadinessVector"),
        "Swift needs a typed application readiness snapshot"
    );
    assert!(
        kotlin.contains("data class ReadinessVector")
            && kotlin.contains("fun readiness(): ReadinessVector"),
        "Kotlin needs a typed readiness snapshot"
    );
    for has_manager in [
        swift.contains("open class AnimationManager"),
        kotlin.contains("open class AnimationManager"),
    ] {
        assert_eq!(has_manager, cfg!(feature = "animation"));
    }
    assert_eq!(
        swift.contains("func animation() throws  -> AnimationManager"),
        cfg!(feature = "animation"),
        "Swift MediaClient animation entry"
    );
    assert_eq!(
        kotlin.contains("fun animation(): AnimationManager"),
        cfg!(feature = "animation"),
        "Kotlin MediaClient animation entry"
    );
    assert_eq!(
        swift.contains("func imWithDetails() async throws"),
        cfg!(feature = "im")
    );
    assert_eq!(
        kotlin.contains("suspend fun imWithDetails()"),
        cfg!(feature = "im")
    );
    assert_eq!(
        swift.contains("func resolvePrivatePushPeer(sessionRef: String) async throws  -> Int64?"),
        cfg!(feature = "im")
    );
    assert_eq!(
        kotlin.contains(
            "suspend fun resolvePrivatePushPeer(sessionRef: kotlin.String): kotlin.Long?"
        ),
        cfg!(feature = "im")
    );
    assert_eq!(
        swift.contains("case PlatformRejected(failure: PlatformRequestFailure"),
        cfg!(feature = "im")
    );
    assert_eq!(
        kotlin.contains("class PlatformRejected("),
        cfg!(feature = "im")
    );
    for name in [
        "SdkClient",
        "SdkConfig",
        "createClient(",
        "newWithStorageConfig(",
        "class AuthManager",
        "class FileClient",
    ] {
        assert_eq!(
            swift.contains(name),
            cfg!(feature = "legacy-client"),
            "Swift {name}"
        );
        assert_eq!(
            kotlin.contains(name),
            cfg!(feature = "legacy-client"),
            "Kotlin {name}"
        );
    }
    for (swift_entry, kotlin_entry) in [
        ("func auth() throws", "fun auth(): AuthClient"),
        ("func media() throws", "fun media(): MediaClient"),
        (
            "func setMediaProcessor(processor: PlatformMediaProcessor) throws",
            "fun setMediaProcessor(processor: PlatformMediaProcessor)",
        ),
        (
            "func setMediaCompositionProcessor(processor: PlatformMediaCompositionProcessor) throws",
            "fun setMediaCompositionProcessor(processor: PlatformMediaCompositionProcessor)",
        ),
        (
            "func compressVideo(options: CompressVideoOptions) async throws",
            "suspend fun compressVideo(options: CompressVideoOptions): AppVideoTask",
        ),
        (
            "func transcodeVideo(options: TranscodeVideoOptions) async throws",
            "suspend fun transcodeVideo(options: TranscodeVideoOptions): AppVideoTask",
        ),
        (
            "func composeVideoJson(compositionJson: String) async throws",
            "suspend fun composeVideoJson(compositionJson: kotlin.String): AppVideoTask",
        ),
        (
            "func videoTask(taskId: String) throws",
            "fun videoTask(taskId: kotlin.String): AppVideoTask",
        ),
        (
            "func cancelVideoTask(taskId: String) throws",
            "fun cancelVideoTask(taskId: kotlin.String): AppVideoTask",
        ),
        (
            "func compressImage(options: CompressImageOptions) async throws",
            "suspend fun compressImage(options: CompressImageOptions): CompressedImage",
        ),
        (
            "func setPathResolver(resolver: VirtualPathResolver) throws",
            "fun setPathResolver(resolver: VirtualPathResolver)",
        ),
        (
            "func resolveVirtualPath(path: String) async throws",
            "suspend fun resolveVirtualPath(path: kotlin.String): kotlin.String",
        ),
        (
            "func toVirtualPath(path: String) async throws",
            "suspend fun toVirtualPath(path: kotlin.String): kotlin.String",
        ),
        ("func request() throws", "fun request(): RequestClient"),
        ("func track() throws", "fun track(): TrackClient"),
        (
            "func trackBatch(events: [LaunchTrackEvent]) async throws",
            "suspend fun trackBatch(events: List<LaunchTrackEvent>): kotlin.UInt",
        ),
        (
            "func flush() async throws",
            "suspend fun flush(): TrackFlushResult",
        ),
        (
            "func send(options: TrustedRequestOptions) async throws",
            "suspend fun send(options: TrustedRequestOptions): TrustedRequestResponse",
        ),
        (
            "func authorize(scopes: [String], prompt: AuthPrompt) async throws",
            "suspend fun authorize(scopes: List<kotlin.String>, prompt: AuthPrompt): AuthorizeResult",
        ),
        (
            "func login() async throws",
            "suspend fun login(): AuthorizeResult",
        ),
        (
            "class AuthorizeResult",
            "open class AuthorizeResult",
        ),
        (
            "func getUserInfo(withScopes: [String]) async throws",
            "suspend fun getUserInfo(withScopes: List<kotlin.String>): UserInfo",
        ),
        (
            "func getAuthorizations() async throws",
            "suspend fun getAuthorizations(): List<Authorization>",
        ),
        (
            "func uploadFile(filename: String, contentType: String, data: Data) async throws",
            "suspend fun uploadFile(filename: kotlin.String, contentType: kotlin.String, data: kotlin.ByteArray): kotlin.String",
        ),
        (
            "func openFileQueue() async throws",
            "suspend fun openFileQueue(): OpenFileQueue",
        ),
        (
            "func openLocal(storageRoot: String)async throws",
            "suspend fun openLocal(storageRoot: kotlin.String) : FileManager",
        ),
        (
            "func fileMetadata(fileRef: String) async throws",
            "suspend fun fileMetadata(fileRef: kotlin.String): OpenFileMetadata",
        ),
        (
            "func downloadFileToPath(fileRef: String, destination: String) async throws",
            "suspend fun downloadFileToPath(fileRef: kotlin.String, destination: kotlin.String): OpenFileMetadata",
        ),
        (
            "func enqueueUpload(filename: String, contentType: String, data: Data) async throws",
            "suspend fun enqueueUpload(filename: kotlin.String, contentType: kotlin.String, data: kotlin.ByteArray): FileTransferTask",
        ),
        (
            "func resumeTask(taskId: String) async throws",
            "suspend fun resumeTask(taskId: kotlin.String)",
        ),
        ("func store() throws", "fun store(): StoreClient"),
        (
            "func get(key: String) async throws",
            "suspend fun get(key: kotlin.String): kotlin.ByteArray?",
        ),
        (
            "func set(key: String, value: Data, ttlSecs: UInt64?) async throws",
            "suspend fun set(key: kotlin.String, value: kotlin.ByteArray, ttlSecs: kotlin.ULong?)",
        ),
        (
            "func delete(key: String) async throws",
            "suspend fun delete(key: kotlin.String)",
        ),
        (
            "func query(prefix: String, limit: UInt32, cursor: String?) async throws",
            "suspend fun query(prefix: kotlin.String, limit: kotlin.UInt, cursor: kotlin.String?): KvPage",
        ),
        ("func clear() async throws", "suspend fun clear(): kotlin.ULong"),
        (
            "func setSecureCredentialStore(",
            "fun setSecureCredentialStore(",
        ),
        (
            "protocol PlatformSecureCredentialStore",
            "interface PlatformSecureCredentialStore",
        ),
        ("func setSecureStorage(", "fun setSecureStorage("),
        ("protocol SecureStorage : AnyObject", "interface SecureStorage {"),
        ("func setConsentUi(", "fun setConsentUi("),
        ("protocol PlatformConsentUi", "interface PlatformConsentUi"),
        ("func showConsent(", "fun showConsent("),
        ("func forMappedAccount(", "fun forMappedAccount("),
        (
            "protocol PlatformHostUserTokenProvider",
            "interface PlatformHostUserTokenProvider",
        ),
        ("func currentToken()", "fun currentToken()"),
        (
            "func requestRefresh(reason: HostTokenRefreshReason)",
            "fun requestRefresh(reason: HostTokenRefreshReason)",
        ),
    ] {
        assert!(swift.contains(swift_entry), "Swift missing {swift_entry}");
        assert!(
            kotlin.contains(kotlin_entry),
            "Kotlin missing {kotlin_entry}"
        );
    }
    for entry in [
        "prepareLaunch",
        "prepareLaunchWithDetails",
        "verifyLaunchTicket",
        "bridgeInvoke",
        "bridgeSubscribe",
        "bridgeInvokeWithDetails",
        "bridgeSubscribeWithDetails",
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
        (
            "func bindNativeApp(appId: String, launchTicket: String) async throws",
            "suspend fun bindNativeApp(appId: kotlin.String, launchTicket: kotlin.String): AppSession",
        ),
        (
            "func requestNativeOtp(loginId: String, purpose: NativeOtpPurpose) async throws",
            "suspend fun requestNativeOtp(loginId: kotlin.String, purpose: NativeOtpPurpose): kotlin.ULong",
        ),
        (
            "func registerNativeAccount(loginId:",
            "suspend fun registerNativeAccount(loginId:",
        ),
        (
            "func loginNativeAccount(loginId: String, proof: NativeLoginProof) async throws",
            "suspend fun loginNativeAccount(loginId: kotlin.String, proof: NativeLoginProof): kotlin.String",
        ),
        ("enum NativeAccountError", "class NativeAccountException"),
    ] {
        assert!(swift.contains(swift_entry), "Swift missing {swift_entry}");
        assert!(
            kotlin.contains(kotlin_entry),
            "Kotlin missing {kotlin_entry}"
        );
    }
    for (swift_entry, kotlin_entry) in [
        ("class ImClient", "class ImClient"),
        (
            "func forWire2(serverUrl:",
            "suspend fun forWire2(serverUrl:",
        ),
        ("struct MpWire2Config", "class MpWire2Config"),
        ("func im() async throws", "suspend fun im(): ImClient"),
        (
            "func imWithConsent() async throws",
            "suspend fun imWithConsent(): ImClient",
        ),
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

/// Reads the exact mixed colour and source time through the exported animation manager.
#[cfg(feature = "animation")]
#[test]
fn should_render_apng_through_the_native_animation_manager() {
    let fixture = include_bytes!("../../core/tests/fixtures/media/apng-variable-delay.png");
    let manager = mp_sdk_ffi::AnimationManager::new();
    let metadata = manager.load_animation_json(fixture.to_vec(), None).unwrap();
    let metadata: serde_json::Value = serde_json::from_str(&metadata).unwrap();
    assert_eq!(metadata["format"], "apng");
    assert_eq!(metadata["duration_ms"], 225);
    let player = manager
        .create_player_json(metadata["asset_id"].as_str().unwrap().into(), None)
        .unwrap();
    let player: serde_json::Value = serde_json::from_str(&player).unwrap();
    let id = player["player_id"].as_str().unwrap();
    manager.seek(id.into(), 2).unwrap();
    let frame = manager.render_current_frame_json(id.into()).unwrap();
    let frame: serde_json::Value = serde_json::from_str(&frame).unwrap();
    assert_eq!(
        frame["bytes"],
        serde_json::json!([127, 0, 128, 255, 0, 0, 0, 0])
    );
}
