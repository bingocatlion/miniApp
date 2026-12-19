//! Foundation contracts for the Rust platform SDK entry point.

#![cfg(not(target_arch = "wasm32"))]

use std::sync::Arc;

use mp_kernel::host_key::GeneratedHostKey;
use mp_sdk_core::{MpConfig, MpSdkBuilder};
use zeroize::Zeroizing;

/// Requesting a module the artifact lacks fails before reserving the instance.
#[cfg(not(feature = "im"))]
#[tokio::test]
async fn should_reject_uncompiled_im_before_starting_foundation() {
    use mp_sdk_core::{ModuleSet, SdkModule};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let root = tempfile::tempdir().unwrap();
    let storage_root = root.path().join("sdk");
    let host = GeneratedHostKey::generate().unwrap();
    let builder = || {
        MpSdkBuilder::new(MpConfig {
            host_key: host.host_key.clone(),
            host_secret: host.secret.clone(),
            base_url: format!("http://{}", listener.local_addr().unwrap()),
            storage_root: storage_root.clone(),
        })
    };

    let failure = builder()
        .modules(ModuleSet::empty().with(SdkModule::Im))
        .build()
        .await;
    assert!(matches!(
        failure,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 9012, .. },
            ..
        })
    ));
    assert!(builder().build().await.is_ok());
    assert!(!storage_root.exists());
    assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
}

/// Concurrent builds reuse one SDK without opening a connection or creating storage.
#[tokio::test(flavor = "multi_thread")]
async fn should_reuse_the_foundation_without_network_or_disk_io() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("sdk");
    let credentials = GeneratedHostKey::generate().unwrap();
    let build = |secret: &str| {
        tokio::spawn(
            MpSdkBuilder::new(MpConfig {
                host_key: credentials.host_key.clone(),
                host_secret: Zeroizing::new(secret.to_owned()),
                base_url: base_url.clone(),
                storage_root: root.clone(),
            })
            .build(),
        )
    };

    let builds: Vec<_> = (0..5).map(|_| build(&credentials.secret)).collect();
    let instances = futures::future::join_all(builds).await;
    let mut instances = instances
        .into_iter()
        .map(|instance| instance.unwrap().unwrap());
    let first = instances.next().unwrap();
    assert!(instances.all(|instance| Arc::ptr_eq(&first, &instance)));
    assert_eq!(
        first.readiness().foundation,
        mp_sdk_core::readiness::FoundationState::Ready
    );
    assert_eq!(
        first.readiness().account,
        mp_sdk_core::readiness::AccountState::Unbound
    );
    let other_credentials = GeneratedHostKey::generate().unwrap();
    let conflict = build(&other_credentials.secret).await.unwrap();
    assert!(matches!(
        conflict,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::AlreadyInitialized,
            ..
        })
    ));
    assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    assert!(!root.exists());
}

/// Live SDKs can share a storage root only when their selected modules also match.
#[cfg(feature = "store")]
#[tokio::test]
async fn should_reject_module_changes_for_an_owned_storage_root() {
    use mp_sdk_core::{ModuleSet, SdkModule};

    let temp = tempfile::tempdir().unwrap();
    let host = GeneratedHostKey::generate().unwrap();
    let builder = |modules| {
        MpSdkBuilder::new(MpConfig {
            host_key: host.host_key.clone(),
            host_secret: host.secret.clone(),
            base_url: "https://platform.example.test".into(),
            storage_root: temp.path().join("sdk"),
        })
        .modules(modules)
    };
    let store = ModuleSet::empty().with(SdkModule::Store);
    let first = builder(store).build().await.unwrap();
    let repeated = builder(store).build().await.unwrap();
    let conflict = builder(ModuleSet::empty()).build().await;

    assert!(Arc::ptr_eq(&first, &repeated));
    assert!(matches!(
        conflict,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::AlreadyInitialized,
            ..
        })
    ));
    first.shutdown().await.unwrap();
    let restarted = builder(ModuleSet::empty()).build().await.unwrap();
    assert_eq!(restarted.modules(), ModuleSet::empty());
}

/// Different deployments coexist under separate roots and cannot reserve the same root.
#[cfg(unix)]
#[tokio::test]
async fn should_isolate_deployments_and_resolve_storage_root_aliases() {
    let temp = tempfile::tempdir().unwrap();
    let real_parent = temp.path().join("real");
    std::fs::create_dir(&real_parent).unwrap();
    let alias_parent = temp.path().join("alias");
    std::os::unix::fs::symlink(&real_parent, &alias_parent).unwrap();
    let root = real_parent.join("sdk");
    let credentials = GeneratedHostKey::generate().unwrap();
    let build = |base_url: &str, storage_root: std::path::PathBuf| {
        MpSdkBuilder::new(MpConfig {
            host_key: credentials.host_key.clone(),
            host_secret: credentials.secret.clone(),
            base_url: base_url.into(),
            storage_root,
        })
        .build()
    };
    let base_url = "https://one.example.test";
    let other_url = "https://two.example.test";

    let first = build(base_url, root.clone()).await.unwrap();
    let alias = build("https://one.example.test:443/", alias_parent.join("sdk"))
        .await
        .unwrap();
    assert!(Arc::ptr_eq(&first, &alias));
    assert_eq!(first.base_url().as_str(), "https://one.example.test/");
    assert_eq!(
        first.storage_root(),
        real_parent.canonicalize().unwrap().join("sdk")
    );
    let conflict = build(other_url, root.clone()).await;
    assert!(matches!(
        conflict,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::AlreadyInitialized,
            ..
        })
    ));
    let other = build(other_url, temp.path().join("other")).await.unwrap();
    assert!(!Arc::ptr_eq(&first, &other));
    assert_ne!(first.storage_root(), other.storage_root());
    drop(first);
    drop(alias);
    assert!(build(other_url, root).await.is_ok());
}

/// Changing the trusted IM destination cannot reuse an existing SDK instance.
#[cfg(all(feature = "im", feature = "updates"))]
#[tokio::test]
async fn should_include_the_expected_im_endpoint_in_foundation_identity() {
    let temp = tempfile::tempdir().unwrap();
    let credentials = GeneratedHostKey::generate().unwrap();
    let builder = || {
        MpSdkBuilder::new(MpConfig {
            host_key: credentials.host_key.clone(),
            host_secret: credentials.secret.clone(),
            base_url: "https://platform.example.test".into(),
            storage_root: temp.path().join("sdk"),
        })
    };
    let configured = |endpoint: &str| {
        builder().im_wire2_with_expected_gateway("sample-host", [27; 32], endpoint.parse().unwrap())
    };
    let first = configured("wss://first.example.test/ws")
        .unwrap()
        .build()
        .await
        .unwrap();
    let repeated = configured("wss://first.example.test:443/ws")
        .unwrap()
        .build()
        .await
        .unwrap();
    assert!(Arc::ptr_eq(&first, &repeated));
    assert!(matches!(
        configured("wss://second.example.test/ws")
            .unwrap()
            .build()
            .await,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::AlreadyInitialized,
            ..
        })
    ));
    assert!(matches!(
        builder().im_wire2("sample-host", [27; 32]).build().await,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::AlreadyInitialized,
            ..
        })
    ));
    assert!(matches!(
        configured("wss://first.example.test/ws?extra=true"),
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::ConfigurationError(_),
            ..
        })
    ));
}

/// Interleaved initialization does not reuse the host runtime or poison it on drop.
#[tokio::test]
async fn should_hold_the_requested_runtime_for_each_foundation() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let temp = tempfile::tempdir().unwrap();
    let credentials = GeneratedHostKey::generate().unwrap();
    let config = |name: &str| MpConfig {
        host_key: credentials.host_key.clone(),
        host_secret: credentials.secret.clone(),
        base_url: "https://platform.example.test".into(),
        storage_root: temp.path().join(name),
    };
    let owned = MpSdkBuilder::new(config("owned")).build().await.unwrap();
    let host = tokio::runtime::Handle::current();
    assert_ne!(owned.runtime().id(), host.id());
    assert!(matches!(
        MpSdkBuilder::new(config("owned"))
            .runtime(host.clone())
            .build()
            .await,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::AlreadyInitialized,
            ..
        })
    ));
    let ran = Arc::new(AtomicBool::new(false));
    let marker = Arc::clone(&ran);
    owned
        .runtime()
        .spawn(async move { marker.store(true, Ordering::Release) })
        .await
        .unwrap();
    assert!(ran.load(Ordering::Acquire));
    drop(owned);

    let borrowed = MpSdkBuilder::new(config("borrowed"))
        .runtime(host.clone())
        .build()
        .await
        .unwrap();
    assert_eq!(borrowed.runtime().id(), host.id());
    drop(borrowed);
    assert_eq!(host.spawn(async { 42 }).await.unwrap(), 42);
}

/// An owned SDK stops its own runtime and leaves the injected host executor usable.
#[tokio::test]
async fn should_not_affect_other_instance_when_one_shutdown() {
    use std::time::Duration;

    let temp = tempfile::tempdir().unwrap();
    let owned_key = GeneratedHostKey::generate().unwrap();
    let host_key = GeneratedHostKey::generate().unwrap();
    let config = |key: &GeneratedHostKey, name: &str| MpConfig {
        host_key: key.host_key.clone(),
        host_secret: key.secret.clone(),
        base_url: "https://platform.example.test".into(),
        storage_root: temp.path().join(name),
    };
    let owned = MpSdkBuilder::new(config(&owned_key, "owned"))
        .build()
        .await
        .unwrap();
    let host = tokio::runtime::Handle::current();
    let borrowed = MpSdkBuilder::new(config(&host_key, "borrowed"))
        .runtime(host.clone())
        .build()
        .await
        .unwrap();
    let (started, started_worker) = tokio::sync::oneshot::channel();
    let worker = owned.runtime().spawn(async {
        started
            .send(std::thread::current().name().unwrap().to_owned())
            .unwrap();
        std::future::pending::<()>().await;
    });
    assert!(started_worker.await.unwrap().starts_with("mp-sdk-"));

    tokio::time::timeout(Duration::from_secs(5), owned.shutdown())
        .await
        .unwrap()
        .unwrap();
    assert!(worker.await.unwrap_err().is_cancelled());
    assert_eq!(
        owned.readiness().foundation,
        mp_sdk_core::readiness::FoundationState::Stopped
    );
    assert_eq!(borrowed.runtime().spawn(async { 41 }).await.unwrap(), 41);
    owned.shutdown().await.unwrap();
    let rebuilt = MpSdkBuilder::new(config(&owned_key, "owned"))
        .build()
        .await
        .unwrap();
    assert!(!Arc::ptr_eq(&owned, &rebuilt));

    borrowed.shutdown().await.unwrap();
    assert_eq!(
        borrowed.readiness().foundation,
        mp_sdk_core::readiness::FoundationState::Stopped
    );
    assert_eq!(host.spawn(async { 42 }).await.unwrap(), 42);
    assert_eq!(rebuilt.runtime().spawn(async { 43 }).await.unwrap(), 43);
    let calling_on_own_runtime = Arc::clone(&rebuilt);
    rebuilt
        .runtime()
        .spawn(async move { calling_on_own_runtime.shutdown().await })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        rebuilt.readiness().foundation,
        mp_sdk_core::readiness::FoundationState::Stopped
    );
}
