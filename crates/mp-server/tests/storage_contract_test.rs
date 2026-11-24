//! Shared local, proxy S3 and direct S3 object storage contract.

#[path = "contract/storage.rs"]
mod storage_contract;

use mp_server::{
    config::{BucketConfig, BucketPolicy, FileSystemConfig, StorageModeConfig},
    storage::{create_storage_backend, StorageBackend},
};
use rstest::rstest;
use std::sync::Arc;
use tempfile::TempDir;

const BUCKET: &str = "mp-test-storage";

/// Selects the production backend and provides a disposable local directory or MinIO bucket.
fn fixture(mode: StorageModeConfig) -> (Arc<dyn StorageBackend>, TempDir) {
    let scratch = tempfile::tempdir().unwrap();
    let bucket = BucketConfig {
        name: BUCKET.into(),
        policy: BucketPolicy::Private,
    };
    let mut config = FileSystemConfig {
        storage_mode: mode,
        ..Default::default()
    };
    config.local.base_path = scratch.path().to_string_lossy().into_owned();
    config.local.buckets = vec![bucket.clone()];
    config.s3.buckets = vec![bucket];
    #[cfg(feature = "s3-storage")]
    if !matches!(config.storage_mode, StorageModeConfig::Local) {
        config.s3.endpoint = std::env::var("MP_TEST_S3_ENDPOINT").expect("isolated MinIO fixture");
        let endpoint = reqwest::Url::parse(&config.s3.endpoint).unwrap();
        assert!(endpoint
            .socket_addrs(|| None)
            .unwrap()
            .iter()
            .all(|addr| addr.ip().is_loopback()));
        config.s3.access_key = std::env::var("MP_TEST_S3_ACCESS_KEY")
            .unwrap_or_else(|_| "mp_test_only".into())
            .into();
        config.s3.secret_key = std::env::var("MP_TEST_S3_SECRET_KEY")
            .unwrap_or_else(|_| "mp_test_only_password".into())
            .into();
    }
    (create_storage_backend(&config), scratch)
}

/// Ensures an unavailable object is reported consistently through every read entry point.
#[rstest]
#[case::local(StorageModeConfig::Local)]
#[cfg_attr(feature = "s3-storage", case::proxy_s3(StorageModeConfig::ProxyS3))]
#[cfg_attr(feature = "s3-storage", case::direct_s3(StorageModeConfig::DirectS3))]
#[tokio::test]
async fn should_report_a_missing_object_after_an_idempotent_delete(
    #[case] mode: StorageModeConfig,
) {
    let (backend, _scratch) = fixture(mode);
    let key = format!("contract-{}.txt", uuid::Uuid::new_v4().simple());
    storage_contract::missing_object(backend.as_ref(), BUCKET, &key).await;
}

/// Tests identical byte-range semantics through all three registered storage modes.
#[rstest]
#[case::local(StorageModeConfig::Local)]
#[cfg_attr(feature = "s3-storage", case::proxy_s3(StorageModeConfig::ProxyS3))]
#[cfg_attr(feature = "s3-storage", case::direct_s3(StorageModeConfig::DirectS3))]
#[tokio::test]
async fn should_read_the_same_bytes_and_validate_ranges(#[case] mode: StorageModeConfig) {
    let (backend, _scratch) = fixture(mode);
    let key = format!("contract-{}.bin", uuid::Uuid::new_v4().simple());
    storage_contract::streaming_and_ranges(backend.as_ref(), BUCKET, &key).await;
}

/// Exercises the same multipart lifecycle in every storage mode.
#[rstest]
#[case::local(StorageModeConfig::Local)]
#[cfg_attr(feature = "s3-storage", case::proxy_s3(StorageModeConfig::ProxyS3))]
#[cfg_attr(feature = "s3-storage", case::direct_s3(StorageModeConfig::DirectS3))]
#[tokio::test]
async fn should_complete_and_abort_multipart_uploads(#[case] mode: StorageModeConfig) {
    let (backend, _scratch) = fixture(mode);
    let key = format!("contract-{}.bin", uuid::Uuid::new_v4().simple());
    storage_contract::multipart_lifecycle(backend.as_ref(), BUCKET, &key).await;
}

/// Confirms the direct backend's native signatures against a real S3-compatible endpoint.
#[cfg(feature = "s3-storage")]
#[tokio::test]
async fn should_use_native_presigned_urls_with_direct_s3() {
    let (backend, _scratch) = fixture(StorageModeConfig::DirectS3);
    let key = format!("signed/object-{}.bin", uuid::Uuid::new_v4().simple());
    storage_contract::presigned_transfers(backend.as_ref(), BUCKET, &key).await;
}
