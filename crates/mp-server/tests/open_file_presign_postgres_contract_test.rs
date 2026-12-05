//! Authorization and policy checks against the migrated Open file store.
#![cfg(feature = "miniapp-sdk-oauth")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{collections::BTreeSet, sync::Arc};

use actix_web::{test, web, App};
use diesel::{connection::SimpleConnection, prelude::*, r2d2::ConnectionManager};
use mp_contract::{OpenFilesCompleteRequest, OpenFilesPresignRequest};
use mp_kernel::ids::{OpaqueToken, PublicIdKind, TokenPrefix};
use mp_server::{
    config::{
        BucketConfig, BucketPolicy, FileSystemConfig, StorageModeConfig, StorageTransferConfig,
    },
    db::DbPool,
    idempotency::{store::PgIdempotencyStore, IdempotencyDeps},
    middleware::RequestIdMiddleware,
    repository::{
        diesel_impl::{
            upload_session::{UploadSessionRepository, UploadSessionState},
            DieselFileRepository,
        },
        FileRepository,
    },
    roles::Surface,
    security::kms::LocalKmsEnvelope,
    services::{open_file_upload::OpenFileUploadService, tenant_key::TenantKeyService},
    storage::FileStorage,
    surfaces::{self, SurfaceChains},
    worker::SystemClock,
};
use uuid::Uuid;

const HOST: &str = "files.fixture.test";
const BUCKET: &str = "private";
const GIB: i64 = 1 << 30;

/// Exercises authorization, presigning, object verification and atomic publication.
#[actix_web::test]
async fn should_publish_once_for_a_live_file_write_grant_within_the_plan() {
    let database = pg_test_db::fresh_database_url("open_file_presign");
    let mut database_owner = PgConnection::establish(&database).unwrap();
    let tenant = Uuid::new_v4();
    let plan = Uuid::new_v4();
    let org = Uuid::new_v4();
    let app = Uuid::new_v4();
    let user = Uuid::new_v4();
    let app_ref = PublicIdKind::MiniApp.encode(app.as_u128());
    let user_token = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let unscoped = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let client = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let retired = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let role = format!("mp_open_file_{}", Uuid::new_v4().simple());
    database_owner.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_auth_app, mp_file_app TO {role};
         INSERT INTO mp_saas.tenant_plan (id, name, is_default, max_file_mb, file_quota_gb)
             VALUES ('{plan}', 'file-contract', true, 1, 1);
         INSERT INTO public.tenants (id, name, domain)
             VALUES ('{tenant}', 'File contract', '{HOST}');
         INSERT INTO mp_saas.tenant_domain (tenant_id, kind, domain, state, verify_token)
             VALUES ('{tenant}', 'auth_issuer', '{HOST}', 'active', 'fixture');
         INSERT INTO public.users (id, tenant_id, username, email, password_hash)
             VALUES (504, '{tenant}', 'file-contract', 'file@example.test', 'fixture');
         INSERT INTO mp_developer.developer_org (id, tenant_id, org_ref, name, owner_user_id, state)
             VALUES ('{org}', '{tenant}', 'org-file-contract', 'File contract', 504, 'active');
         INSERT INTO mp_miniapp.miniapp (id, tenant_id, org_id, app_id, name, state, approved_scopes)
             VALUES ('{app}', '{tenant}', '{org}', '{app_ref}', 'File contract', 'active', ARRAY['file.write']);
         INSERT INTO mp_auth.mp_user (id, tenant_id, user_ref, source)
             VALUES ('{user}', '{tenant}', 'file-contract-user', 'native');
         INSERT INTO mp_auth.oauth_client (tenant_id, miniapp_id, environment, client_id, webhook_url, webhook_events)
             VALUES ('{tenant}', '{app}', 'production', 'files-fixture-client',
                     'http://127.0.0.1:49122/webhook', ARRAY['file.uploaded']);
         INSERT INTO mp_auth.scope_catalog (scope, title_i18n, description_i18n, consent_required, tenant_disableable)
             VALUES ('file.write', '{{}}', '{{}}', true, true) ON CONFLICT (scope) DO NOTHING;
         INSERT INTO mp_auth.consent (tenant_id, user_id, miniapp_id, scopes)
             VALUES ('{tenant}', '{user}', '{app}', ARRAY['file.write']);
         INSERT INTO mp_platform.platform_settings (key, value)
             VALUES ('file_content_types', '[\"text/plain\"]');
         INSERT INTO mp_auth.access_token (token_hash, tenant_id, kind, client_id, user_id, scopes, expires_at) VALUES
             (decode('{}','hex'),'{tenant}','user','{app_ref}.sdk','{user}',ARRAY['file.write'],now()+interval '1 hour'),
             (decode('{}','hex'),'{tenant}','user','{app_ref}.sdk','{user}',ARRAY['openid'],now()+interval '1 hour'),
             (decode('{}','hex'),'{tenant}','client','files-fixture-client',NULL,ARRAY['file.write'],now()+interval '1 hour'),
             (decode('{}','hex'),'{tenant}','user','{app_ref}.sdk','{user}',ARRAY['file.write'],now()-interval '1 minute');",
        hex::encode(user_token.hash()), hex::encode(unscoped.hash()), hex::encode(client.hash()), hex::encode(retired.hash()),
    )).unwrap();

    let mut url = url::Url::parse(&database).unwrap();
    url.set_username(&role).unwrap();
    url.set_password(None).unwrap();
    let pool = DbPool::builder()
        .max_size(2)
        .build(ConnectionManager::new(url.as_str()))
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("objects");
    let mut config = FileSystemConfig::default();
    config.local.base_path = root.to_str().unwrap().into();
    config.local.buckets = vec![BucketConfig {
        name: BUCKET.into(),
        policy: BucketPolicy::Private,
    }];
    let transfer = StorageTransferConfig {
        base_url: Some("http://127.0.0.1:49121".into()),
        signing_key: Some(Uuid::new_v4().simple().to_string().into()),
    };
    let storage = FileStorage::new(&config, &transfer).unwrap();
    let backend = storage.backend();
    let key_file = dir.path().join("local-kms.key");
    std::fs::write(&key_file, "12345678901234567890123456789012").unwrap();
    let kms = Arc::new(LocalKmsEnvelope::from_file("development", &key_file).unwrap());
    let keys = Arc::new(TenantKeyService::new(pool.clone(), kms, "development"));
    let service = OpenFileUploadService::new(
        pool.clone(),
        storage.backend(),
        BUCKET.into(),
        StorageModeConfig::Local,
        keys,
        Arc::new(SystemClock),
        None,
    );

    for (host, digest, request, code) in [
        (
            "unregistered.fixture.test",
            user_token.hash(),
            file("text/plain", 4),
            3414,
        ),
        (HOST, retired.hash(), file("text/plain", 4), 1101),
        (HOST, unscoped.hash(), file("text/plain", 4), 3419),
        (HOST, user_token.hash(), file("application/pdf", 4), 1602),
        (
            HOST,
            user_token.hash(),
            file("text/plain", (1 << 20) + 1),
            3701,
        ),
    ] {
        let error = service.presign(host, digest, request).await.unwrap_err();
        assert_eq!(error.code.code(), code);
    }
    database_owner
        .batch_execute(&format!(
            "INSERT INTO mp_file.file_quota_usage (tenant_id, miniapp_id, used_bytes)
         VALUES ('{tenant}', '{app}', {});",
            GIB - 3
        ))
        .unwrap();
    let error = service
        .presign(HOST, client.hash(), file("text/plain", 4))
        .await
        .unwrap_err();
    assert_eq!(error.code.code(), 3700);
    assert!(!root.join(BUCKET).join(".parts").exists());
    database_owner
        .batch_execute("DELETE FROM mp_file.file_quota_usage")
        .unwrap();

    for (bearer, owner) in [(&user_token, Some(user)), (&client, None)] {
        let result = service
            .presign(HOST, bearer.hash(), file("text/plain", 4))
            .await
            .unwrap();
        let session = UploadSessionRepository::find(
            &mut pool.get().unwrap(),
            tenant,
            Uuid::parse_str(&result.upload_session_ref).unwrap(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(session.data.miniapp_id, app);
        assert_eq!(session.data.user_id, owner);
        assert_eq!(session.data.total_size, 4);
        assert_eq!(session.data.part_size, 8 * (1 << 20));
        let file_ref = PublicIdKind::File.encode(session.data.file_id.unwrap().as_u128());
        assert_eq!(
            result.complete_url,
            format!("/v1/open/files/{file_ref}:complete")
        );
        assert_eq!(result.parts.len(), 1);
        assert_eq!(result.parts[0].n, 1);
        let key = session.data.meta["storage_key"].as_str().unwrap();
        assert!(key.starts_with(&format!("files/{tenant}/{app}/")));
        assert!(key.ends_with(&format!("/{file_ref}")));
        assert_eq!(key.contains("/_app/"), owner.is_none());

        let part = backend
            .upload_part(
                BUCKET,
                key,
                session.data.storage_upload_id.as_deref().unwrap(),
                1,
                b"note".to_vec(),
            )
            .await
            .unwrap();
        let request = OpenFilesCompleteRequest {
            etags: vec![part.etag],
        };
        let completed = service
            .complete(HOST, bearer.hash(), &file_ref, request.clone())
            .await
            .unwrap();
        assert_eq!(completed["file_ref"], file_ref);
        let replayed = service
            .complete(HOST, bearer.hash(), &file_ref, request)
            .await
            .unwrap();
        assert_eq!(completed, replayed);
        assert_eq!(backend.download(BUCKET, key).await.unwrap(), b"note");
        assert!(read_check(&mut database_owner, &format!(
            "SELECT count(*) = 1 AS ok FROM public.files WHERE tenant_id='{tenant}' AND app_id='{app}'
             AND file_id='{file_ref}' AND uploader_id IS NULL AND md5_hash IS NULL AND scope='miniapp_user'
             AND original_name='note.txt' AND file_size=4 AND upload_status='completed'
             AND owner_user_id IS NOT DISTINCT FROM {}",
            owner.map_or("NULL::uuid".to_owned(), |owner| format!("'{owner}'::uuid"))
        )));

        let legacy_pool = DbPool::builder()
            .max_size(1)
            .build(ConnectionManager::new(&database))
            .unwrap();
        let legacy = DieselFileRepository::new(legacy_pool);
        assert!(legacy.find_by_file_id(&file_ref).await.unwrap().is_none());
    }

    assert!(read_check(&mut database_owner, &format!(
        "SELECT count(*) = 2 AND count(*) FILTER (WHERE payload ? 'openid') = 1 AS ok
         FROM mp_notify.webhook_delivery WHERE tenant_id='{tenant}'
         AND event='file.uploaded' AND client_id='files-fixture-client'
         AND payload->>'content_type'='text/plain' AND payload->>'size'='4' AND payload ? 'file_ref'"
    )));
    assert!(read_check(
        &mut database_owner,
        &format!(
            "SELECT used_bytes=8 AND file_count=2 AS ok FROM mp_file.file_quota_usage
         WHERE tenant_id='{tenant}' AND miniapp_id='{app}'"
        )
    ));
    assert!(read_check(
        &mut database_owner,
        &format!(
            "SELECT used=8 AS ok FROM mp_saas.quota_usage
         WHERE tenant_id='{tenant}' AND quota='storage_bytes' AND period=DATE '1970-01-01'"
        )
    ));

    let plan_reply = service
        .presign(HOST, client.hash(), file("text/plain", 4))
        .await
        .unwrap();
    let session_id = Uuid::parse_str(&plan_reply.upload_session_ref).unwrap();
    let session = UploadSessionRepository::find(&mut pool.get().unwrap(), tenant, session_id)
        .unwrap()
        .unwrap();
    let key = session.data.meta["storage_key"].as_str().unwrap();
    let part = backend
        .upload_part(
            BUCKET,
            key,
            session.data.storage_upload_id.as_deref().unwrap(),
            1,
            b"note".to_vec(),
        )
        .await
        .unwrap();
    database_owner
        .batch_execute(&format!(
            "UPDATE mp_saas.tenant_plan SET storage_quota_gb=0 WHERE id='{plan}'"
        ))
        .unwrap();
    let file_ref = PublicIdKind::File.encode(session.data.file_id.unwrap().as_u128());
    let quota = service
        .complete(
            HOST,
            client.hash(),
            &file_ref,
            OpenFilesCompleteRequest {
                etags: vec![part.etag],
            },
        )
        .await
        .unwrap_err();
    assert_eq!(quota.code.code(), 1304);
    assert!(!backend.exists(BUCKET, key).await.unwrap());
    assert_eq!(
        UploadSessionRepository::find(&mut pool.get().unwrap(), tenant, session_id)
            .unwrap()
            .unwrap()
            .state,
        UploadSessionState::Aborted
    );
    assert!(read_check(
        &mut database_owner,
        &format!(
            "SELECT count(*)=0 AS ok FROM public.files WHERE id='{}'",
            session.data.file_id.unwrap()
        )
    ));
    assert!(read_check(&mut database_owner, &format!(
        "SELECT used_bytes=8 AND file_count=2 AS ok FROM mp_file.file_quota_usage WHERE tenant_id='{tenant}' AND miniapp_id='{app}'"
    )));
    assert!(read_check(&mut database_owner, &format!(
        "SELECT used=8 AS ok FROM mp_saas.quota_usage WHERE tenant_id='{tenant}' AND quota='storage_bytes'"
    )));
    assert!(read_check(&mut database_owner, &format!(
        "SELECT count(*)=2 AS ok FROM mp_notify.webhook_delivery WHERE tenant_id='{tenant}' AND event='file.uploaded'"
    )));
    let rollback = database_owner.transaction::<(), diesel::result::Error, _>(|conn| {
        conn.batch_execute(include_str!(
            "../../../db/migrations/core/2026-12-05-000099_0099_open_file_publication/down.sql"
        ))
    });
    assert!(matches!(
        rollback,
        Err(diesel::result::Error::DatabaseError(
            diesel::result::DatabaseErrorKind::NotNullViolation,
            _
        ))
    ));
    assert!(read_check(&mut database_owner, &format!(
        "SELECT count(*)=2 AS ok FROM public.files WHERE tenant_id='{tenant}' AND scope='miniapp_user'"
    )));

    database_owner
        .batch_execute(&format!(
            "UPDATE mp_saas.tenant_plan SET storage_quota_gb=10, max_file_mb=16 WHERE id='{plan}'"
        ))
        .unwrap();
    let chains = SurfaceChains {
        idempotency: Some(Arc::new(IdempotencyDeps::new(
            Arc::new(PgIdempotencyStore::new(pool.clone())),
            b"fixture",
        ))),
        ..SurfaceChains::offline()
    };
    let http = test::init_service(
        App::new()
            .app_data(web::Data::new(service))
            .configure(|cfg| {
                storage.configure_transfer(cfg);
                surfaces::configure(
                    cfg,
                    &BTreeSet::from([Surface::Open]),
                    &chains,
                    surfaces::mount_all,
                );
            })
            .wrap(RequestIdMiddleware),
    )
    .await;
    let presign_id = Uuid::now_v7();
    let http_request = |path: &str, id: Uuid, body: serde_json::Value| {
        test::TestRequest::post()
            .uri(path)
            .insert_header(("Host", HOST))
            .insert_header(("Authorization", format!("Bearer {}", user_token.expose())))
            .insert_header(("X-Request-Id", id.to_string()))
            .set_json(body)
            .to_request()
    };
    let presign_path = "/v1/open/files:presign";
    let body = serde_json::to_value(file("text/plain", 4)).unwrap();
    let (first, second) = tokio::join!(
        test::call_service(&http, http_request(presign_path, presign_id, body.clone())),
        test::call_service(&http, http_request(presign_path, presign_id, body.clone())),
    );
    assert_eq!(first.status().as_u16(), 200);
    assert_eq!(second.status().as_u16(), 200);
    assert_eq!(first.headers().get("cache-control").unwrap(), "no-store");
    assert_eq!(second.headers().get("cache-control").unwrap(), "no-store");
    assert_ne!(
        first.headers().contains_key("x-idempotent-replay"),
        second.headers().contains_key("x-idempotent-replay")
    );
    let plan: serde_json::Value = test::read_body_json(first).await;
    assert_eq!(
        plan,
        test::read_body_json::<serde_json::Value, _>(second).await
    );
    let conflicting: serde_json::Value = test::call_and_read_body_json(
        &http,
        http_request(
            presign_path,
            presign_id,
            serde_json::to_value(file("text/plain", 5)).unwrap(),
        ),
    )
    .await;
    assert_eq!(conflicting["code"], 3900);

    let mut renew_body = body.clone();
    renew_body["upload_session_ref"] = plan["data"]["upload_session_ref"].clone();
    let pending: serde_json::Value = test::call_and_read_body_json(
        &http,
        http_request(presign_path, Uuid::now_v7(), renew_body.clone()),
    )
    .await;
    assert_eq!(pending["code"], 0);
    assert_eq!(
        pending["data"]["upload_session_ref"],
        plan["data"]["upload_session_ref"]
    );
    assert_eq!(pending["data"]["uploaded_parts"], serde_json::json!([]));
    assert_eq!(pending["data"]["parts"][0]["n"], 1);
    let signed_path = signed_part_path(&pending["data"]["parts"][0]);
    let part = test::call_service(
        &http,
        test::TestRequest::put()
            .uri(&signed_path)
            .set_payload("http")
            .to_request(),
    )
    .await;
    assert_eq!(part.status().as_u16(), 200);
    let receipt = part.headers().get("etag").unwrap().to_str().unwrap();
    let renewal_id = Uuid::now_v7();
    let renewed: serde_json::Value = test::call_and_read_body_json(
        &http,
        http_request(presign_path, renewal_id, renew_body.clone()),
    )
    .await;
    assert_eq!(renewed["code"], 0);
    assert_eq!(
        renewed["data"]["upload_session_ref"],
        plan["data"]["upload_session_ref"]
    );
    assert_eq!(
        renewed["data"]["complete_url"],
        plan["data"]["complete_url"]
    );
    assert_eq!(renewed["data"]["parts"], serde_json::json!([]));
    assert_eq!(renewed["data"]["uploaded_parts"][0]["n"], 1);
    assert_eq!(
        renewed["data"]["uploaded_parts"][0]["etag"]
            .as_str()
            .unwrap()
            .trim_matches('"'),
        receipt.trim_matches('"')
    );
    let replay: serde_json::Value = test::call_and_read_body_json(
        &http,
        http_request(presign_path, renewal_id, renew_body.clone()),
    )
    .await;
    assert_eq!(renewed, replay);
    let mut changed_body = renew_body.clone();
    changed_body["size"] = 5.into();
    let mismatched: serde_json::Value = test::call_and_read_body_json(
        &http,
        http_request(presign_path, Uuid::now_v7(), changed_body),
    )
    .await;
    assert_eq!(mismatched["code"], 1001);
    let complete_id = Uuid::now_v7();
    let complete_path = plan["data"]["complete_url"].as_str().unwrap();
    let complete_body = serde_json::json!({"etags": [receipt]});
    let (first, second) = tokio::join!(
        test::call_service(
            &http,
            http_request(complete_path, complete_id, complete_body.clone())
        ),
        test::call_service(
            &http,
            http_request(complete_path, complete_id, complete_body.clone())
        ),
    );
    assert_eq!(first.status().as_u16(), 200);
    assert_eq!(second.status().as_u16(), 200);
    assert_ne!(
        first.headers().contains_key("x-idempotent-replay"),
        second.headers().contains_key("x-idempotent-replay")
    );
    let completed: serde_json::Value = test::read_body_json(first).await;
    assert_eq!(
        completed,
        test::read_body_json::<serde_json::Value, _>(second).await
    );
    let read_token = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let client_reader = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let other_reader = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let other_app_reader = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let other_user = Uuid::new_v4();
    let other_app = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    let other_app_ref = PublicIdKind::MiniApp.encode(other_app.as_u128());
    database_owner.batch_execute(&format!(
        "INSERT INTO public.tenants (id, name, domain)
             VALUES ('{other_tenant}','Other file issuer','other-files.fixture.test');
         INSERT INTO mp_saas.tenant_domain (tenant_id, kind, domain, state, verify_token)
             VALUES ('{other_tenant}','auth_issuer','other-files.fixture.test','active','fixture');
         UPDATE mp_miniapp.miniapp SET approved_scopes=ARRAY['file.read','file.write'] WHERE id='{app}';
         UPDATE mp_auth.consent SET scopes=ARRAY['file.read','file.write']
             WHERE tenant_id='{tenant}' AND miniapp_id='{app}' AND user_id='{user}';
         INSERT INTO mp_miniapp.miniapp (id, tenant_id, org_id, app_id, name, state, approved_scopes)
             VALUES ('{other_app}','{tenant}','{org}','{other_app_ref}','Other application','active',ARRAY['file.read']);
         INSERT INTO mp_auth.mp_user (id, tenant_id, user_ref, source)
             VALUES ('{other_user}','{tenant}','another-file-user','native');
         INSERT INTO mp_auth.consent (tenant_id, miniapp_id, user_id, scopes) VALUES
             ('{tenant}','{app}','{other_user}',ARRAY['file.read']),
             ('{tenant}','{other_app}','{user}',ARRAY['file.read']);
         INSERT INTO mp_auth.access_token (token_hash, tenant_id, kind, client_id, user_id, scopes, expires_at) VALUES
             (decode('{}','hex'),'{tenant}','user','{app_ref}.sdk','{user}',ARRAY['file.read'],now()+interval '1 hour'),
             (decode('{}','hex'),'{tenant}','client','files-fixture-client',NULL,ARRAY['file.read'],now()+interval '1 hour'),
             (decode('{}','hex'),'{tenant}','user','{app_ref}.sdk','{other_user}',ARRAY['file.read'],now()+interval '1 hour'),
             (decode('{}','hex'),'{tenant}','user','{other_app_ref}.sdk','{user}',ARRAY['file.read'],now()+interval '1 hour');",
        hex::encode(read_token.hash()),
        hex::encode(client_reader.hash()),
        hex::encode(other_reader.hash()),
        hex::encode(other_app_reader.hash()),
    )).unwrap();
    let file_ref = completed["data"]["file_ref"].as_str().unwrap();
    let resource = format!("/v1/open/files/{file_ref}");
    let download_path = format!("{resource}:download");
    let open_get = |host: &str, bearer: &OpaqueToken, path: &str| {
        test::TestRequest::get()
            .uri(path)
            .insert_header(("Host", host))
            .insert_header(("Authorization", format!("Bearer {}", bearer.expose())))
            .to_request()
    };
    let download = test::call_service(&http, open_get(HOST, &read_token, &download_path)).await;
    assert_eq!(
        download.status().as_u16(),
        302,
        "the Open file download route must issue a redirect"
    );
    assert_eq!(download.headers().get("cache-control").unwrap(), "no-store");
    assert_eq!(
        download.headers().get("referrer-policy").unwrap(),
        "no-referrer"
    );
    let signed = download
        .headers()
        .get("location")
        .unwrap()
        .to_str()
        .unwrap();
    let signed: actix_web::http::Uri = signed.parse().unwrap();
    let body = test::call_and_read_body(
        &http,
        test::TestRequest::get()
            .uri(signed.path_and_query().unwrap().as_str())
            .to_request(),
    )
    .await;
    assert_eq!(body.as_ref(), b"http");
    let metadata: serde_json::Value =
        test::call_and_read_body_json(&http, open_get(HOST, &read_token, &resource)).await;
    assert_eq!(metadata["data"]["file_ref"], file_ref);
    assert_eq!(metadata["data"]["filename"], "note.txt");
    assert_eq!(metadata["data"]["size"], 4);
    assert_eq!(metadata["data"]["content_type"], "text/plain");
    assert!(metadata["data"].get("storage_path").is_none());
    let app_download =
        test::call_service(&http, open_get(HOST, &client_reader, &download_path)).await;
    assert_eq!(app_download.status().as_u16(), 302);
    for (issuer, token, code) in [
        (HOST, &user_token, 3419),
        (HOST, &other_reader, 1002),
        (HOST, &other_app_reader, 1002),
        ("other-files.fixture.test", &read_token, 3414),
        ("unregistered.fixture.test", &read_token, 3414),
    ] {
        let denied = test::call_service(&http, open_get(issuer, token, &download_path)).await;
        assert!(!denied.headers().contains_key("location"));
        let failure: serde_json::Value = test::read_body_json(denied).await;
        assert_eq!(failure["code"], code);
    }
    database_owner
        .batch_execute(&format!(
            "UPDATE public.files SET deleted_at=now() WHERE file_id='{file_ref}';",
        ))
        .unwrap();
    let deleted: serde_json::Value =
        test::call_and_read_body_json(&http, open_get(HOST, &read_token, &resource)).await;
    assert_eq!(deleted["code"], 1002);
    let deleted: serde_json::Value =
        test::call_and_read_body_json(&http, open_get(HOST, &read_token, &download_path)).await;
    assert_eq!(deleted["code"], 1002);
    database_owner
        .batch_execute(&format!(
            "UPDATE public.files SET deleted_at=NULL WHERE file_id='{file_ref}';
         UPDATE mp_auth.consent SET scopes=ARRAY['file.write']
             WHERE tenant_id='{tenant}' AND miniapp_id='{app}' AND user_id='{user}';",
        ))
        .unwrap();
    let revoked: serde_json::Value =
        test::call_and_read_body_json(&http, open_get(HOST, &read_token, &download_path)).await;
    assert_eq!(revoked["code"], 3419);

    let bad: serde_json::Value = test::call_and_read_body_json(
        &http,
        http_request(
            complete_path,
            complete_id,
            serde_json::json!({"etags": ["other"]}),
        ),
    )
    .await;
    assert_eq!(bad["code"], 3900);
    let closed: serde_json::Value = test::call_and_read_body_json(
        &http,
        http_request(presign_path, Uuid::now_v7(), renew_body.clone()),
    )
    .await;
    assert_eq!(closed["code"], 1001);
    assert_eq!(closed["details"]["reason"], "session_not_open");

    let mut partial_body = serde_json::to_value(file("text/plain", 8 * (1 << 20) + 4)).unwrap();
    let partial_plan: serde_json::Value = test::call_and_read_body_json(
        &http,
        http_request(presign_path, Uuid::now_v7(), partial_body.clone()),
    )
    .await;
    assert_eq!(partial_plan["code"], 0);
    let parts = partial_plan["data"]["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 2);
    for part in parts {
        let response = test::call_service(
            &http,
            test::TestRequest::put()
                .uri(&signed_part_path(part))
                .set_payload("part")
                .to_request(),
        )
        .await;
        assert_eq!(response.status().as_u16(), 200);
    }
    partial_body["upload_session_ref"] = partial_plan["data"]["upload_session_ref"].clone();
    let partial_renewal: serde_json::Value = test::call_and_read_body_json(
        &http,
        http_request(presign_path, Uuid::now_v7(), partial_body.clone()),
    )
    .await;
    assert_eq!(partial_renewal["code"], 0);
    let pending_parts = partial_renewal["data"]["parts"].as_array().unwrap();
    let confirmed_parts = partial_renewal["data"]["uploaded_parts"]
        .as_array()
        .unwrap();
    assert_eq!(pending_parts.len(), 1);
    assert_eq!(pending_parts[0]["n"], 1);
    assert_eq!(confirmed_parts.len(), 1);
    assert_eq!(confirmed_parts[0]["n"], 2);
    let elapsed_session =
        Uuid::parse_str(partial_body["upload_session_ref"].as_str().unwrap()).unwrap();
    database_owner.batch_execute(&format!(
        "UPDATE mp_file.upload_session SET expires_at=now()-interval '1 second' WHERE id='{elapsed_session}'"
    )).unwrap();
    let elapsed: serde_json::Value = test::call_and_read_body_json(
        &http,
        http_request(presign_path, Uuid::now_v7(), partial_body),
    )
    .await;
    assert_eq!(elapsed["code"], 1001);
    assert_eq!(elapsed["details"]["reason"], "session_not_open");

    database_owner.batch_execute(&format!("UPDATE mp_auth.consent SET revoked_at=now() WHERE tenant_id='{tenant}' AND miniapp_id='{app}'")).unwrap();
    let revoked: serde_json::Value = test::call_and_read_body_json(
        &http,
        http_request(complete_path, complete_id, complete_body),
    )
    .await;
    assert_eq!(revoked["code"], 3414);
    let revoked_renewal: serde_json::Value =
        test::call_and_read_body_json(&http, http_request(presign_path, renewal_id, renew_body))
            .await;
    assert_eq!(revoked_renewal["code"], 3414);
    assert!(read_check(
        &mut database_owner,
        &format!("SELECT count(*)=5 AS ok FROM mp_file.upload_session WHERE tenant_id='{tenant}'")
    ));
    assert!(read_check(&mut database_owner, &format!(
        "SELECT used_bytes=12 AND file_count=3 AS ok FROM mp_file.file_quota_usage WHERE tenant_id='{tenant}' AND miniapp_id='{app}'"
    )));
}

/// Converts a fixture-signed part URL into the HTTP path dispatched to the test service.
fn signed_part_path(part: &serde_json::Value) -> String {
    let url = url::Url::parse(part["url"].as_str().unwrap()).unwrap();
    format!("{}?{}", url.path(), url.query().unwrap())
}

/// Runs one assertion against the actual committed database state.
fn read_check(conn: &mut PgConnection, query: &str) -> bool {
    #[derive(QueryableByName)]
    struct Check {
        #[diesel(sql_type = diesel::sql_types::Bool)]
        ok: bool,
    }
    diesel::sql_query(query)
        .get_result::<Check>(conn)
        .unwrap()
        .ok
}

/// Creates a minimal file request with the chosen policy inputs.
fn file(content_type: &str, size: i64) -> OpenFilesPresignRequest {
    OpenFilesPresignRequest {
        filename: "note.txt".into(),
        size,
        content_type: content_type.into(),
        sha256: None,
        upload_session_ref: None,
    }
}
