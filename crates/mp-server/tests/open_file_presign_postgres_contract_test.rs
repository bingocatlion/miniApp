//! Authorization and policy checks against the migrated Open file store.
#![cfg(feature = "miniapp-sdk-oauth")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::sync::Arc;

use diesel::{connection::SimpleConnection, prelude::*, r2d2::ConnectionManager};
use mp_contract::OpenFilesPresignRequest;
use mp_kernel::ids::{OpaqueToken, PublicIdKind, TokenPrefix};
use mp_server::{
    config::{BucketConfig, BucketPolicy, FileSystemConfig, StorageTransferConfig},
    db::DbPool,
    repository::diesel_impl::upload_session::UploadSessionRepository,
    security::kms::LocalKmsEnvelope,
    services::{open_file_upload::OpenFileUploadService, tenant_key::TenantKeyService},
    storage::FileStorage,
    worker::SystemClock,
};
use uuid::Uuid;

const HOST: &str = "files.fixture.test";
const BUCKET: &str = "private";
const GIB: i64 = 1 << 30;

/// Exercises the exact OAuth and policy backing for a presign request.
#[tokio::test]
async fn should_presign_only_for_a_live_file_write_grant_within_the_plan() {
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
         INSERT INTO mp_auth.oauth_client (tenant_id, miniapp_id, environment, client_id)
             VALUES ('{tenant}', '{app}', 'production', 'files-fixture-client');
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
    let key_file = dir.path().join("local-kms.key");
    std::fs::write(&key_file, "12345678901234567890123456789012").unwrap();
    let kms = Arc::new(LocalKmsEnvelope::from_file("development", &key_file).unwrap());
    let keys = Arc::new(TenantKeyService::new(pool.clone(), kms, "development"));
    let service = OpenFileUploadService::new(
        pool.clone(),
        storage.backend(),
        BUCKET.into(),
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
    }
}

/// Creates a minimal file request with the chosen policy inputs.
fn file(content_type: &str, size: i64) -> OpenFilesPresignRequest {
    OpenFilesPresignRequest {
        filename: "note.txt".into(),
        size,
        content_type: content_type.into(),
        sha256: None,
    }
}
