//! PostgreSQL and storage contracts for creating platform upload sessions.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::{connection::SimpleConnection, prelude::*};
use mp_server::{
    config::{
        BucketConfig, BucketPolicy, FileSystemConfig, StorageModeConfig, StorageTransferConfig,
    },
    db::DbPool,
    repository::diesel_impl::upload_session::{
        UploadPurpose, UploadSessionRepository, UploadSessionState,
    },
    schema::mp_file::upload_session,
    services::upload_session::{CreateUploadSession, UploadSessionService},
    storage::{FileStorage, ObjectKey},
};
use tempfile::TempDir;
use uuid::Uuid;

const MIB: u64 = 1024 * 1024;
const TENANT: Uuid = Uuid::from_u128(100);
const APP: Uuid = Uuid::from_u128(101);
const VERSION: Uuid = Uuid::from_u128(102);
const BUCKET: &str = "packages";

/// Creates a private local bucket and a pool restricted to the file app role.
fn fixture(signed: bool) -> (DbPool, TempDir, FileStorage) {
    let pool = pg_test_db::fresh_pool("upload_session_service", 1);
    pool.get()
        .unwrap()
        .batch_execute("SET ROLE mp_file_app")
        .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let mut filesystem = FileSystemConfig {
        storage_mode: StorageModeConfig::Local,
        ..Default::default()
    };
    filesystem.local.base_path = scratch.path().to_str().unwrap().into();
    filesystem.local.buckets = vec![BucketConfig {
        name: BUCKET.into(),
        policy: BucketPolicy::Private,
    }];
    let transfer = if signed {
        StorageTransferConfig {
            base_url: Some("http://127.0.0.1:40967".into()),
            signing_key: Some(format!("{}{}", Uuid::new_v4(), Uuid::new_v4()).into()),
        }
    } else {
        StorageTransferConfig::default()
    };
    (
        pool,
        scratch,
        FileStorage::new(&filesystem, &transfer).unwrap(),
    )
}

/// Describes a 20 MiB package under its canonical tenant and application key.
fn package() -> CreateUploadSession {
    CreateUploadSession {
        miniapp_id: APP,
        user_id: None,
        file_id: None,
        purpose: UploadPurpose::Package,
        bucket: BUCKET.into(),
        key: ObjectKey::package(TENANT, APP, VERSION),
        content_type: Some("application/zip".into()),
        total_size: 20 * MIB,
        part_size: None,
        max_total_size: u64::MAX,
        sha256: Some([0x22; 32]),
        meta: Default::default(),
    }
}

/// Checks that rejected requests leave the database and local multipart state untouched.
fn assert_no_uploads(pool: &DbPool, scratch: &TempDir) {
    use mp_server::repository::diesel_impl::TenantTx;

    let mut conn = pool.get().unwrap();
    let count = TenantTx::run(&mut conn, TENANT, |conn| {
        Ok(upload_session::table
            .filter(upload_session::tenant_id.eq(TENANT))
            .count()
            .get_result::<i64>(conn)?)
    })
    .unwrap();
    assert_eq!(count, 0);
    let parts = scratch.path().join(BUCKET).join(".parts");
    if parts.exists() {
        assert!(std::fs::read_dir(parts).unwrap().next().is_none());
    }
}

/// Part sizes outside the contract fail before anything is persisted or allocated.
#[tokio::test]
async fn should_reject_four_mib_parts_without_starting_an_upload() {
    let (pool, scratch, storage) = fixture(false);
    let service = UploadSessionService::new(pool.clone(), storage.backend());
    let request = CreateUploadSession {
        part_size: Some(4 * MIB),
        ..package()
    };

    let error = service.create(TENANT, request).await.err().unwrap();

    assert_eq!(error.code.code(), 1001);
    assert_no_uploads(&pool, &scratch);
}

/// A permissive tenant upload policy cannot raise the platform's package ceiling.
#[tokio::test]
async fn should_reject_101_mb_packages_without_starting_an_upload() {
    let (pool, scratch, storage) = fixture(false);
    let service = UploadSessionService::new(pool.clone(), storage.backend());
    let request = CreateUploadSession {
        total_size: 101_000_000,
        ..package()
    };

    let error = service.create(TENANT, request).await.err().unwrap();

    assert_eq!(error.code.code(), 1601);
    assert_no_uploads(&pool, &scratch);
}

/// Three real signed PUTs share the persisted session and expire one hour after signing.
#[actix_web::test]
async fn should_create_three_upload_links_and_a_24_hour_session_for_a_20_mib_package() {
    use actix_web::{http::StatusCode, test, App};
    use chrono::{TimeDelta, Utc};

    let (pool, _scratch, storage) = fixture(true);
    let backend = storage.backend();
    let service = UploadSessionService::new(pool.clone(), backend.clone());
    let request = package();
    let key = request.key.clone();
    let before = Utc::now();

    let created = service.create(TENANT, request).await.unwrap();

    let after = Utc::now();
    let ttl = TimeDelta::hours(24);
    assert!((before + ttl..=after + ttl).contains(&created.expires_at));
    assert_eq!(created.parts.len(), 3);
    let session = {
        let mut conn = pool.get().unwrap();
        UploadSessionRepository::find(&mut conn, TENANT, created.id)
            .unwrap()
            .unwrap()
    };
    assert_eq!(session.state, UploadSessionState::Open);
    assert_eq!(session.data.expires_at, created.expires_at);
    assert_eq!(session.data.total_size, 20 * MIB as i64);
    assert_eq!(session.data.part_size, 8 * MIB as i32);
    assert_eq!(session.data.sha256, Some([0x22; 32]));
    assert_eq!(session.data.meta["bucket"], BUCKET);
    assert_eq!(session.data.meta["storage_key"], key.as_str());
    let upload_id = session.data.storage_upload_id.unwrap();

    let app = test::init_service(App::new().configure(|cfg| storage.configure_transfer(cfg))).await;
    for (index, part) in created.parts.into_iter().enumerate() {
        assert_eq!(part.part_number, index as i32 + 1);
        assert_eq!(part.transfer.method, "PUT");
        let link_ttl = (before.timestamp() + 3600)..=(after.timestamp() + 3600);
        assert!(link_ttl.contains(&part.transfer.expires_at));
        let url = reqwest::Url::parse(&part.transfer.url).unwrap();
        let response = test::call_service(
            &app,
            test::TestRequest::put()
                .uri(&format!("{}?{}", url.path(), url.query().unwrap()))
                .set_payload(vec![1_u8; index + 1])
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.headers().contains_key("etag"));
    }
    let uploaded = backend
        .list_parts(BUCKET, key.as_str(), &upload_id)
        .await
        .unwrap();
    assert_eq!(
        uploaded.iter().map(|part| part.size).collect::<Vec<_>>(),
        [1, 2, 3]
    );
}

/// Failed signing or database insertion must cancel the initialized multipart upload.
#[tokio::test]
async fn should_abort_the_upload_when_signing_or_persistence_fails() {
    for signed in [false, true] {
        // given
        let (pool, scratch, storage) = fixture(signed);
        if signed {
            pool.get()
                .unwrap()
                .batch_execute(concat!(
                    "RESET ROLE; ",
                    "REVOKE INSERT ON mp_file.upload_session FROM mp_file_app; ",
                    "SET ROLE mp_file_app"
                ))
                .unwrap();
        }
        let service = UploadSessionService::new(pool.clone(), storage.backend());

        // when
        let error = service.create(TENANT, package()).await.err().unwrap();

        // then
        assert_eq!(error.code.code(), 1003);
        assert_no_uploads(&pool, &scratch);
    }
}

/// Callers supply separate limits for each purpose and can only create their tenant's keys.
#[tokio::test]
async fn should_apply_the_purpose_limit_and_object_scope_before_allocating_storage() {
    // given
    let (pool, scratch, storage) = fixture(false);
    let service = UploadSessionService::new(pool.clone(), storage.backend());
    let file_key = ObjectKey::user_file(TENANT, APP, "_app", "file.bin").unwrap();
    let export_key = ObjectKey::export(TENANT, "report.csv").unwrap();
    let requests = [
        (
            CreateUploadSession {
                max_total_size: 19 * MIB,
                ..package()
            },
            3101,
        ),
        (
            CreateUploadSession {
                purpose: UploadPurpose::UserFile,
                key: file_key.clone(),
                max_total_size: 19 * MIB,
                ..package()
            },
            3701,
        ),
        (
            CreateUploadSession {
                purpose: UploadPurpose::Sticker,
                key: file_key,
                max_total_size: 19 * MIB,
                ..package()
            },
            1601,
        ),
        (
            CreateUploadSession {
                purpose: UploadPurpose::Export,
                key: export_key,
                part_size: Some(5 * MIB),
                total_size: 10_001 * 5 * MIB,
                ..package()
            },
            1601,
        ),
        (
            CreateUploadSession {
                key: ObjectKey::package(Uuid::from_u128(200), APP, VERSION),
                ..package()
            },
            1001,
        ),
    ];

    // when / then
    for (request, code) in requests {
        let error = service.create(TENANT, request).await.err().unwrap();
        assert_eq!(error.code.code(), code);
        assert_no_uploads(&pool, &scratch);
    }
}
