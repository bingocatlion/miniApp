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
    services::upload_session::{CreateUploadSession, UploadSessionScope, UploadSessionService},
    storage::{FileStorage, ObjectKey, StorageBackend},
};
use tempfile::TempDir;
use uuid::Uuid;

const MIB: u64 = 1024 * 1024;
const TENANT: Uuid = Uuid::from_u128(100);
const APP: Uuid = Uuid::from_u128(101);
const VERSION: Uuid = Uuid::from_u128(102);
const BUCKET: &str = "packages";
const PACKAGE_SCOPE: UploadSessionScope = UploadSessionScope {
    tenant_id: TENANT,
    miniapp_id: APP,
    purpose: UploadPurpose::Package,
    user_id: None,
};
const FILE_SCOPE: UploadSessionScope = UploadSessionScope {
    purpose: UploadPurpose::UserFile,
    ..PACKAGE_SCOPE
};

/// Creates a private local bucket and a pool restricted to the file app role.
fn fixture(signed: bool) -> (DbPool, TempDir, FileStorage) {
    fixture_with_pool_size(signed, 1)
}

/// Assigns the restricted file role to each independent connection.
fn fixture_with_pool_size(signed: bool, pool_size: u32) -> (DbPool, TempDir, FileStorage) {
    let pool = pg_test_db::fresh_pool("upload_session_service", pool_size);
    {
        let mut connections: Vec<_> = (0..pool_size).map(|_| pool.get().unwrap()).collect();
        for connection in &mut connections {
            connection.batch_execute("SET ROLE mp_file_app").unwrap();
        }
    }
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

/// Looks up the session through the file app's tenant transaction.
fn read_session(
    pool: &DbPool,
    id: Uuid,
) -> mp_server::repository::diesel_impl::upload_session::UploadSession {
    UploadSessionRepository::find(&mut pool.get().unwrap(), TENANT, id)
        .unwrap()
        .unwrap()
}

/// Missing uploads remain open with the existing parts available for retry.
#[tokio::test]
async fn should_leave_an_upload_open_when_a_part_is_missing() {
    // given
    let (pool, _scratch, storage) = fixture(true);
    let backend = storage.backend();
    let service = UploadSessionService::new(pool.clone(), backend.clone());
    let request = package();
    let key = request.key.clone();
    let created = service.create(TENANT, request).await.unwrap();
    let upload_id = read_session(&pool, created.id)
        .data
        .storage_upload_id
        .unwrap();
    let first = backend
        .upload_part(
            BUCKET,
            key.as_str(),
            &upload_id,
            1,
            vec![1; 8 * MIB as usize],
        )
        .await
        .unwrap();
    let third = backend
        .upload_part(
            BUCKET,
            key.as_str(),
            &upload_id,
            3,
            vec![3; 4 * MIB as usize],
        )
        .await
        .unwrap();

    // when
    let error = service
        .complete(
            PACKAGE_SCOPE,
            created.id,
            vec![first.etag, third.etag],
            |_, _, _| {
                panic!("incomplete uploads never reach the business callback");
            },
        )
        .await
        .unwrap_err();

    // then
    assert_eq!(error.code.code(), 1603);
    assert_eq!(
        read_session(&pool, created.id).state,
        UploadSessionState::Open
    );
    assert_eq!(
        backend
            .list_parts(BUCKET, key.as_str(), &upload_id)
            .await
            .unwrap()
            .len(),
        2
    );
    assert!(!backend.exists(BUCKET, key.as_str()).await.unwrap());
}

/// Valid receipts for bytes of the wrong length leave the multipart upload available.
#[tokio::test]
async fn should_leave_an_upload_open_when_its_parts_have_the_wrong_total_size() {
    // given
    let (pool, _scratch, storage) = fixture(true);
    let backend = storage.backend();
    let service = UploadSessionService::new(pool.clone(), backend.clone());
    let request = CreateUploadSession {
        total_size: 4,
        sha256: None,
        ..package()
    };
    let key = request.key.clone();
    let created = service.create(TENANT, request).await.unwrap();
    let upload_id = read_session(&pool, created.id)
        .data
        .storage_upload_id
        .unwrap();
    let part = backend
        .upload_part(BUCKET, key.as_str(), &upload_id, 1, b"bad".to_vec())
        .await
        .unwrap();

    // when
    let error = service
        .complete(PACKAGE_SCOPE, created.id, vec![part.etag], |_, _, _| {
            panic!("a wrong-sized upload cannot publish");
        })
        .await
        .unwrap_err();

    // then
    assert_eq!(error.code.code(), 1603);
    assert_eq!(
        read_session(&pool, created.id).state,
        UploadSessionState::Open
    );
    assert_eq!(
        backend
            .list_parts(BUCKET, key.as_str(), &upload_id)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(!backend.exists(BUCKET, key.as_str()).await.unwrap());
}

/// A checksum mismatch removes the merged object before returning the client error.
#[tokio::test]
async fn should_remove_the_merged_object_when_its_sha256_does_not_match() {
    // given
    let (pool, _scratch, storage) = fixture(true);
    let backend = storage.backend();
    let service = UploadSessionService::new(pool.clone(), backend.clone());
    let request = CreateUploadSession {
        total_size: 4,
        ..package()
    };
    let key = request.key.clone();
    let created = service.create(TENANT, request).await.unwrap();
    let upload_id = read_session(&pool, created.id)
        .data
        .storage_upload_id
        .unwrap();
    let part = backend
        .upload_part(BUCKET, key.as_str(), &upload_id, 1, b"data".to_vec())
        .await
        .unwrap();

    // when
    let error = service
        .complete(PACKAGE_SCOPE, created.id, vec![part.etag], |_, _, _| {
            panic!("mismatched objects never reach the business callback");
        })
        .await
        .unwrap_err();

    // then
    assert_eq!(error.code.code(), 1001);
    assert!(!backend.exists(BUCKET, key.as_str()).await.unwrap());
    assert!(backend
        .list_parts(BUCKET, key.as_str(), &upload_id)
        .await
        .is_err());
}

/// Updates a genuine tenant quota row on the completion transaction.
fn add_quota(conn: &mut PgConnection, size: u64) -> Result<(), mp_server::errors::JsonApiError> {
    use diesel::sql_types::{BigInt, Uuid as SqlUuid};
    use mp_server::errors::{ErrorCode, JsonApiError};

    diesel::sql_query(concat!(
        "INSERT INTO mp_file.file_quota_usage (tenant_id, miniapp_id, used_bytes, file_count) ",
        "VALUES ($1, $2, $3, 1) ON CONFLICT (tenant_id, miniapp_id) DO UPDATE ",
        "SET used_bytes = file_quota_usage.used_bytes + EXCLUDED.used_bytes, ",
        "file_count = file_quota_usage.file_count + 1",
    ))
    .bind::<SqlUuid, _>(TENANT)
    .bind::<SqlUuid, _>(APP)
    .bind::<BigInt, _>(size as i64)
    .execute(conn)
    .map_err(|_| JsonApiError::new(ErrorCode::ServiceUnavailable))?;
    Ok(())
}

/// Reads the scope's counters from the same PostgreSQL role used by the service.
fn read_quota(pool: &DbPool) -> Option<(i64, i64)> {
    use mp_server::{
        repository::diesel_impl::TenantTx, schema::mp_file::file_quota_usage as table,
    };

    TenantTx::run(&mut pool.get().unwrap(), TENANT, |conn| {
        Ok(table::table
            .filter(table::tenant_id.eq(TENANT))
            .filter(table::miniapp_id.eq(APP))
            .select((table::used_bytes, table::file_count))
            .first(conn)
            .optional()?)
    })
    .unwrap()
}

/// Uploads one part to the backing store for a scoped user file.
async fn prepare_user_file(
    pool: &DbPool,
    service: &UploadSessionService,
    backend: &dyn StorageBackend,
    file_id: Uuid,
    size: u64,
) -> (Uuid, ObjectKey, String) {
    let key = ObjectKey::user_file(TENANT, APP, "_app", &file_id.to_string()).unwrap();
    let session = service
        .create(
            TENANT,
            CreateUploadSession {
                purpose: UploadPurpose::UserFile,
                file_id: Some(file_id),
                key: key.clone(),
                total_size: size,
                sha256: None,
                ..package()
            },
        )
        .await
        .unwrap();
    let native_id = read_session(pool, session.id)
        .data
        .storage_upload_id
        .unwrap();
    let part = backend
        .upload_part(BUCKET, key.as_str(), &native_id, 1, vec![0; size as usize])
        .await
        .unwrap();
    (session.id, key, part.etag)
}

/// The Open file reference locates only its own tenant, app, and end-user upload.
#[actix_web::test]
async fn should_complete_a_signed_upload_by_file_reference_with_its_own_scope() {
    use actix_web::{test, App};
    use mp_kernel::ids::PublicIdKind;

    let (pool, _scratch, storage) = fixture(true);
    let backend = storage.backend();
    let service = UploadSessionService::new(pool.clone(), backend.clone());
    let owner = Uuid::from_u128(421);
    let file = Uuid::from_u128(422);
    let reference = PublicIdKind::File.encode(file.as_u128());
    let key = ObjectKey::user_file(TENANT, APP, "o_fixture_owner", &reference).unwrap();
    let created = service
        .create(
            TENANT,
            CreateUploadSession {
                purpose: UploadPurpose::UserFile,
                file_id: Some(file),
                user_id: Some(owner),
                key: key.clone(),
                total_size: 4,
                sha256: None,
                ..package()
            },
        )
        .await
        .unwrap();
    let app = test::init_service(App::new().configure(|cfg| storage.configure_transfer(cfg))).await;
    let signed = url::Url::parse(&created.parts[0].transfer.url).unwrap();
    let location = format!("{}?{}", signed.path(), signed.query().unwrap());
    let response = test::call_service(
        &app,
        test::TestRequest::put()
            .uri(&location)
            .set_payload("file")
            .to_request(),
    )
    .await;
    assert!(response.status().is_success());
    let receipt = response
        .headers()
        .get("etag")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let owner_scope = UploadSessionScope {
        user_id: Some(owner),
        ..FILE_SCOPE
    };
    let other_scopes = [
        UploadSessionScope {
            tenant_id: Uuid::from_u128(999),
            ..owner_scope
        },
        UploadSessionScope {
            miniapp_id: Uuid::from_u128(999),
            ..owner_scope
        },
        UploadSessionScope {
            user_id: Some(Uuid::from_u128(999)),
            ..owner_scope
        },
    ];
    for foreign in other_scopes {
        let error = service
            .complete_file_by_ref(
                foreign,
                &reference,
                vec![receipt.clone()],
                100,
                |_, _, _| {
                    panic!("foreign grants must not publish the file");
                },
            )
            .await
            .unwrap_err();
        assert_eq!(error.code.code(), 1002);
    }
    let session_as_file = PublicIdKind::File.encode(created.id.as_u128());
    let error = service
        .complete_file_by_ref(
            owner_scope,
            &session_as_file,
            vec![receipt.clone()],
            100,
            |_, _, _| {
                panic!("the file ID and upload session ID are different namespaces");
            },
        )
        .await
        .unwrap_err();
    assert_eq!(error.code.code(), 1002);
    assert_eq!(
        read_session(&pool, created.id).state,
        UploadSessionState::Open
    );
    assert_eq!(read_quota(&pool), None);

    let reply = service
        .complete_file_by_ref(
            owner_scope,
            &reference,
            vec![receipt.clone()],
            100,
            move |_, session, object| {
                assert_eq!(session.data.file_id, Some(file));
                assert_eq!(session.data.user_id, Some(owner));
                assert_eq!(object.size, 4);
                Ok(serde_json::json!({"file": file}))
            },
        )
        .await
        .unwrap();
    let repeated = service
        .complete_file_by_ref(FILE_SCOPE, &reference, vec![receipt], 100, |_, _, _| {
            panic!("an app-scoped replay must not publish twice");
        })
        .await
        .unwrap();
    assert_eq!(repeated, reply);
    assert_eq!(
        read_session(&pool, created.id).state,
        UploadSessionState::Completed
    );
    assert_eq!(
        backend.download(BUCKET, key.as_str()).await.unwrap(),
        b"file"
    );
    assert_eq!(read_quota(&pool), Some((4, 1)));
}

/// CT-25: concurrent completion keeps the winning objects and removes each rejected merge.
#[tokio::test]
async fn should_complete_only_two_of_five_files_when_ten_megabytes_remain() {
    // given
    const FILE_SIZE: u64 = 4_000_000;
    const USED: u64 = 12_000_000;
    const LIMIT: u64 = USED + 10_000_000;
    let (pool, _scratch, storage) = fixture_with_pool_size(true, 5);
    let backend = storage.backend();
    let service = UploadSessionService::new(pool.clone(), backend.clone());
    mp_server::repository::diesel_impl::TenantTx::run_with(
        &mut pool.get().unwrap(),
        TENANT,
        |conn| add_quota(conn, USED).map_err(|_| diesel::result::Error::RollbackTransaction),
    )
    .unwrap();
    let mut uploads = Vec::new();
    for n in 0..5 {
        uploads.push(
            prepare_user_file(
                &pool,
                &service,
                backend.as_ref(),
                Uuid::from_u128(300 + n),
                FILE_SIZE,
            )
            .await,
        );
    }

    // when
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(uploads.len()));
    let mut completions = tokio::task::JoinSet::new();
    for (id, key, etag) in uploads {
        let service = service.clone();
        let barrier = barrier.clone();
        completions.spawn(async move {
            barrier.wait().await;
            let result = service
                .complete_file(FILE_SCOPE, id, vec![etag], LIMIT, |_, session, object| {
                    Ok(serde_json::json!({"session": session.id, "size": object.size}))
                })
                .await;
            (id, key, result)
        });
    }

    // then
    let mut won = 0;
    let mut rejected = 0;
    while let Some(completion) = completions.join_next().await {
        let (id, key, result) = completion.unwrap();
        let row = read_session(&pool, id);
        match result {
            Ok(reply) => {
                won += 1;
                assert_eq!(reply["size"], FILE_SIZE);
                assert_eq!(row.state, UploadSessionState::Completed);
                assert!(backend.exists(BUCKET, key.as_str()).await.unwrap());
            }
            Err(error) => {
                rejected += 1;
                assert_eq!(error.code.code(), 3700);
                assert_eq!(row.state, UploadSessionState::Aborted);
                assert!(row.parts_done.is_empty());
                assert!(!backend.exists(BUCKET, key.as_str()).await.unwrap());
            }
        }
    }
    assert_eq!((won, rejected), (2, 3));
    assert_eq!(read_quota(&pool), Some(((USED + 2 * FILE_SIZE) as i64, 3)));
}

/// A tenant-wide quota rejection undoes the per-app reservation and the publication writes.
#[tokio::test]
async fn should_undo_publication_when_the_business_callback_returns_quota_exceeded() {
    use mp_server::errors::{ErrorCode, JsonApiError};

    // given
    let (pool, _scratch, storage) = fixture(true);
    let backend = storage.backend();
    let service = UploadSessionService::new(pool.clone(), backend.clone());
    let (id, key, etag) =
        prepare_user_file(&pool, &service, backend.as_ref(), Uuid::from_u128(800), 4).await;

    // when
    let error = service
        .complete_file(FILE_SCOPE, id, vec![etag], 10, |conn, _, object| {
            add_quota(conn, object.size)?;
            Err(JsonApiError::new(ErrorCode::FileQuotaExceeded))
        })
        .await
        .unwrap_err();

    // then
    assert_eq!(error.code.code(), 3700);
    assert_eq!(read_quota(&pool), None);
    assert_eq!(read_session(&pool, id).state, UploadSessionState::Aborted);
    assert!(!backend.exists(BUCKET, key.as_str()).await.unwrap());
}

/// A retry publishes an already merged object once, and completed calls replay the committed reply.
#[tokio::test]
async fn should_recover_a_merged_object_and_replay_completion_without_charging_twice() {
    use mp_server::errors::{ErrorCode, JsonApiError};
    use sha2::{Digest, Sha256};

    // given
    let (pool, _scratch, storage) = fixture(true);
    let backend = storage.backend();
    let service = UploadSessionService::new(pool.clone(), backend.clone());
    let request = CreateUploadSession {
        total_size: 4,
        sha256: Some(Sha256::digest(b"data").into()),
        ..package()
    };
    let key = request.key.clone();
    let created = service.create(TENANT, request).await.unwrap();
    let upload_id = read_session(&pool, created.id)
        .data
        .storage_upload_id
        .unwrap();
    let part = backend
        .upload_part(BUCKET, key.as_str(), &upload_id, 1, b"data".to_vec())
        .await
        .unwrap();

    // when
    let error = mp_server::assert_tenant_predicate!(pool, {
        service
            .complete(
                PACKAGE_SCOPE,
                created.id,
                vec![part.etag.clone()],
                |conn, _, object| {
                    add_quota(conn, object.size)?;
                    Err(JsonApiError::new(ErrorCode::ServiceUnavailable))
                },
            )
            .await
            .unwrap_err()
    });

    // then
    assert_eq!(error.code.code(), 1003);
    assert!(read_quota(&pool).is_none());
    assert_eq!(
        read_session(&pool, created.id).state,
        UploadSessionState::Open
    );
    assert_eq!(
        backend.download(BUCKET, key.as_str()).await.unwrap(),
        b"data"
    );
    let reply = service
        .complete(
            PACKAGE_SCOPE,
            created.id,
            vec![part.etag],
            |conn, session, object| {
                add_quota(conn, object.size)?;
                Ok(serde_json::json!({"id": session.id, "size": object.size}))
            },
        )
        .await
        .unwrap();

    assert_eq!(reply, serde_json::json!({"id": created.id, "size": 4}));
    let replay = service
        .complete(PACKAGE_SCOPE, created.id, Vec::new(), |_, _, _| {
            panic!("completed replay cannot execute the business callback");
        })
        .await
        .unwrap();
    assert_eq!(replay, reply);
    assert_eq!(read_quota(&pool), Some((4, 1)));
    let stored = read_session(&pool, created.id);
    assert_eq!(stored.state, UploadSessionState::Completed);
    assert_eq!(stored.parts_done, [1]);
}

/// Competing connections commit one set of business writes and share the same response.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_publish_once_when_two_connections_complete_the_same_upload() {
    // given
    let (pool, _scratch, storage) = fixture_with_pool_size(true, 2);
    let backend = storage.backend();
    let service = UploadSessionService::new(pool.clone(), backend.clone());
    let request = CreateUploadSession {
        total_size: 4,
        sha256: None,
        ..package()
    };
    let key = request.key.clone();
    let created = service.create(TENANT, request).await.unwrap();
    let upload_id = read_session(&pool, created.id)
        .data
        .storage_upload_id
        .unwrap();
    let part = backend
        .upload_part(BUCKET, key.as_str(), &upload_id, 1, b"data".to_vec())
        .await
        .unwrap();

    // when
    let (left, right) = tokio::join!(
        service.complete(
            PACKAGE_SCOPE,
            created.id,
            vec![part.etag.clone()],
            |conn, _, object| {
                add_quota(conn, object.size)?;
                Ok(serde_json::json!({"publisher": 1}))
            }
        ),
        service.complete(
            PACKAGE_SCOPE,
            created.id,
            vec![part.etag],
            |conn, _, object| {
                add_quota(conn, object.size)?;
                Ok(serde_json::json!({"publisher": 2}))
            }
        ),
    );

    // then
    assert_eq!(left.unwrap(), right.unwrap());
    assert_eq!(read_quota(&pool), Some((4, 1)));
    assert_eq!(
        read_session(&pool, created.id).state,
        UploadSessionState::Completed
    );
}

/// An upload session cannot publish over or cancel a pre-existing destination.
#[tokio::test]
async fn should_preserve_the_preexisting_object_when_an_upload_uses_its_key() {
    // given
    let (pool, _scratch, storage) = fixture(true);
    let backend = storage.backend();
    let service = UploadSessionService::new(pool.clone(), backend.clone());
    let request = CreateUploadSession {
        total_size: 4,
        sha256: None,
        ..package()
    };
    let key = request.key.clone();
    backend
        .upload(BUCKET, key.as_str(), b"old!".to_vec(), None)
        .await
        .unwrap();
    let created = service.create(TENANT, request).await.unwrap();
    let upload_id = read_session(&pool, created.id)
        .data
        .storage_upload_id
        .unwrap();
    let part = backend
        .upload_part(BUCKET, key.as_str(), &upload_id, 1, b"new!".to_vec())
        .await
        .unwrap();

    // when
    let error = service
        .complete(PACKAGE_SCOPE, created.id, vec![part.etag], |_, _, _| {
            panic!("a conflicting upload cannot publish");
        })
        .await
        .unwrap_err();
    service.abort(PACKAGE_SCOPE, created.id).await.unwrap();

    // then
    assert_eq!(error.code.code(), 3900);
    assert_eq!(
        read_session(&pool, created.id).state,
        UploadSessionState::Aborted
    );
    assert_eq!(
        backend.download(BUCKET, key.as_str()).await.unwrap(),
        b"old!"
    );
}

/// Canceling removes the scoped upload or a merged object awaiting its transaction.
#[tokio::test]
async fn should_abort_the_scoped_upload_and_reject_later_completion() {
    use mp_server::errors::{ErrorCode, JsonApiError};

    let (pool, _scratch, storage) = fixture(true);
    let backend = storage.backend();
    let service = UploadSessionService::new(pool.clone(), backend.clone());
    for merged in [false, true] {
        // given
        let request = CreateUploadSession {
            total_size: 4,
            sha256: None,
            ..package()
        };
        let key = request.key.clone();
        let created = service.create(TENANT, request).await.unwrap();
        let upload_id = read_session(&pool, created.id)
            .data
            .storage_upload_id
            .unwrap();
        let part = backend
            .upload_part(BUCKET, key.as_str(), &upload_id, 1, b"data".to_vec())
            .await
            .unwrap();
        if merged {
            let failure = service
                .complete(PACKAGE_SCOPE, created.id, vec![part.etag], |_, _, _| {
                    Err(JsonApiError::new(ErrorCode::ServiceUnavailable))
                })
                .await
                .unwrap_err();
            assert_eq!(failure.code.code(), 1003);
            assert!(backend.exists(BUCKET, key.as_str()).await.unwrap());
        }
        let other_app = UploadSessionScope {
            miniapp_id: Uuid::from_u128(201),
            ..PACKAGE_SCOPE
        };
        assert_eq!(
            service
                .abort(other_app, created.id)
                .await
                .unwrap_err()
                .code
                .code(),
            1002
        );

        // when
        service.abort(PACKAGE_SCOPE, created.id).await.unwrap();

        // then
        service.abort(PACKAGE_SCOPE, created.id).await.unwrap();
        assert_eq!(
            read_session(&pool, created.id).state,
            UploadSessionState::Aborted
        );
        assert!(backend
            .list_parts(BUCKET, key.as_str(), &upload_id)
            .await
            .is_err());
        assert!(!backend.exists(BUCKET, key.as_str()).await.unwrap());
        let error = service
            .complete(PACKAGE_SCOPE, created.id, Vec::new(), |_, _, _| {
                panic!("an aborted upload cannot publish");
            })
            .await
            .unwrap_err();
        assert_eq!(error.code.code(), 1001);
        assert_eq!(error.details.unwrap()["reason"], "session_not_open");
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
