//! Shared local, proxy S3 and direct S3 object storage contract.

#[path = "contract/storage.rs"]
mod storage_contract;

use actix_web::{dev::ServerHandle, App, HttpServer};
use mp_server::{
    config::{AppConfig, BucketConfig, BucketPolicy, FileSystemConfig, StorageModeConfig},
    middleware::{CorsConfig, SurfaceCors},
    storage::{create_storage_backend, FileStorage, ObjectKey, StorageBackend},
};
use rstest::rstest;
use std::sync::Arc;
use tempfile::TempDir;

const BUCKET: &str = "mp-test-storage";

/// Provides a disposable local directory or MinIO bucket.
fn fixture_config(mode: StorageModeConfig) -> (FileSystemConfig, TempDir) {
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
    (config, scratch)
}

/// Selects the production storage backend for the shared contract.
fn fixture(mode: StorageModeConfig) -> (Arc<dyn StorageBackend>, TempDir) {
    let (config, scratch) = fixture_config(mode);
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

/// Exercises the real S3 requests against a deterministic two-page listing.
#[cfg(feature = "s3-storage")]
#[rstest]
#[case::proxy_s3(StorageModeConfig::ProxyS3)]
#[case::direct_s3(StorageModeConfig::DirectS3)]
#[actix_web::test]
async fn should_list_all_multipart_parts_when_s3_paginates(#[case] mode: StorageModeConfig) {
    use actix_web::{web, HttpRequest, HttpResponse};

    // given
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = HttpServer::new(|| {
        App::new().route("/{bucket}/{object}", web::get().to(|request: HttpRequest| async move {
            let second = request.query_string().split('&')
                .any(|param| param == "part-number-marker=1");
            let (number, truncated, next) = if second {
                (2, "false", "")
            } else {
                (1, "true", "<NextPartNumberMarker>1</NextPartNumberMarker>")
            };
            HttpResponse::Ok().content_type("application/xml").body(format!(
                "<ListPartsResult><IsTruncated>{truncated}</IsTruncated>{next}<Part><PartNumber>{number}</PartNumber><ETag>part-{number}</ETag><Size>1</Size></Part></ListPartsResult>"
            ))
        }))
    })
    .workers(1)
    .listen(listener)
    .unwrap()
    .run();
    let handle = server.handle();
    actix_web::rt::spawn(server);
    let mut config = FileSystemConfig {
        storage_mode: mode,
        ..Default::default()
    };
    config.s3.endpoint = endpoint;
    config.s3.access_key = "fixture_access".to_owned().into();
    config.s3.secret_key = "fixture_secret".to_owned().into();
    config.s3.buckets = vec![BucketConfig {
        name: BUCKET.into(),
        policy: BucketPolicy::Private,
    }];
    let backend = create_storage_backend(&config);

    // when
    let parts = backend
        .list_parts(BUCKET, "parts.bin", "fixture-upload")
        .await
        .unwrap();
    handle.stop(false).await;

    // then
    assert_eq!(
        parts
            .iter()
            .map(|part| part.part_number)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(
        parts
            .iter()
            .map(|part| part.etag.as_str())
            .collect::<Vec<_>>(),
        ["part-1", "part-2"]
    );
}

/// Serves the same storage configuration and CORS middleware used by the runtime.
fn transfer_server(
    mode: StorageModeConfig,
    upload_limit: Option<u64>,
) -> (Arc<dyn StorageBackend>, ServerHandle, TempDir) {
    let (mut filesystem, scratch) = fixture_config(mode);
    if let Some(limit) = upload_limit {
        filesystem.upload.max_file_size = limit;
    }
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let settings = AppConfig::load_from(
        scratch.path(),
        &[
            (
                "APP__STORAGE_TRANSFER__BASE_URL".into(),
                format!("http://{addr}"),
            ),
            (
                "APP__STORAGE_TRANSFER__SIGNING_KEY".into(),
                format!(
                    "{}{}",
                    uuid::Uuid::new_v4().simple(),
                    uuid::Uuid::new_v4().simple()
                ),
            ),
        ]
        .into_iter()
        .collect(),
    )
    .unwrap();
    let storage = FileStorage::new(&filesystem, &settings.storage_transfer).unwrap();
    let backend = storage.backend();
    let server = HttpServer::new(move || {
        let cors = CorsConfig {
            allowed_origins: vec!["http://localhost:5555".into()],
            allowed_methods: "GET, PUT".into(),
            allowed_headers: "content-type".into(),
            supports_credentials: false,
            max_age_secs: 300,
        };
        App::new().wrap(SurfaceCors::new(cors)).configure(|cfg| {
            storage.configure_transfer(cfg);
            mp_server::api::configure(cfg);
        })
    })
    .workers(1)
    .listen(listener)
    .unwrap()
    .run();
    let handle = server.handle();
    actix_web::rt::spawn(server);
    (backend, handle, scratch)
}

/// Uses each backend's configured HTTP path for the same three signed operations.
#[rstest]
#[case::local(StorageModeConfig::Local)]
#[cfg_attr(feature = "s3-storage", case::proxy_s3(StorageModeConfig::ProxyS3))]
#[cfg_attr(feature = "s3-storage", case::direct_s3(StorageModeConfig::DirectS3))]
#[actix_web::test]
async fn should_transfer_objects_with_presigned_urls(#[case] mode: StorageModeConfig) {
    let (backend, server, _scratch) = transfer_server(mode, None);
    let key = ObjectKey::user_file(
        uuid::Uuid::new_v4(),
        uuid::Uuid::new_v4(),
        "_app",
        &format!("{}.bin", uuid::Uuid::new_v4().simple()),
    )
    .unwrap();
    storage_contract::presigned_transfers(backend, BUCKET, &key).await;
    server.stop(false).await;
}

/// Verifies that the application data plane enforces capability and upload limits.
#[actix_web::test]
async fn should_enforce_method_expiry_and_upload_limits_on_served_transfers() {
    use reqwest::StatusCode;
    use std::time::Duration;

    let (backend, server, _scratch) = transfer_server(StorageModeConfig::Local, Some(16));
    backend.init().await.unwrap();
    let http = reqwest::Client::new();
    let key = "signed/boundary.bin";
    let upload = backend
        .generate_presigned_upload_url(BUCKET, key, 60)
        .await
        .unwrap();

    let wrong_method = http.get(&upload.url).send().await.unwrap();
    assert_eq!(wrong_method.status(), StatusCode::FORBIDDEN);
    let oversized = http
        .put(&upload.url)
        .body(vec![1; 17])
        .send()
        .await
        .unwrap();
    assert_eq!(oversized.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(!backend.exists(BUCKET, key).await.unwrap());

    let upload_id = backend.init_multipart(BUCKET, key, None).await.unwrap();
    let part = backend
        .generate_presigned_part_url(BUCKET, key, &upload_id, 1, 60)
        .await
        .unwrap();
    let browser = http
        .put(part.url)
        .header("origin", "http://localhost:5555")
        .body(vec![1; 16])
        .send()
        .await
        .unwrap();
    assert_eq!(browser.status(), StatusCode::OK);
    assert_eq!(
        browser.headers()["access-control-allow-origin"],
        "http://localhost:5555"
    );
    assert!(browser.headers()["access-control-expose-headers"]
        .to_str()
        .unwrap()
        .split(',')
        .any(|header| header.trim().eq_ignore_ascii_case("etag")));
    assert!(browser.headers().contains_key("etag"));
    let parts = backend.list_parts(BUCKET, key, &upload_id).await.unwrap();
    backend
        .complete_multipart(BUCKET, key, &upload_id, parts)
        .await
        .unwrap();

    let expired = backend
        .generate_presigned_download_url(BUCKET, key, 1)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while chrono::Utc::now().timestamp() < expired.expires_at {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        http.get(expired.url).send().await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(backend.download(BUCKET, key).await.unwrap(), vec![1; 16]);
    server.stop(false).await;
}
