//! Real PostgreSQL contracts for transactional host registration and credential creation.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::{connection::SimpleConnection, Connection, PgConnection};
use mp_server::{
    db::DbPool,
    errors::ErrorCode,
    repository::diesel_impl::host_app::DieselHostAppRepository,
    security::kms::LocalKmsEnvelope,
    services::host_app::{CreateHostApp, HostAppService},
};
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

const TENANT: Uuid = Uuid::from_u128(0x4_2001);
const OTHER: Uuid = Uuid::from_u128(0x4_2002);
const KEY_REF: &str = "local:host-service-fixture";

/// Seed two tenants and use a non-owner application login for the service pool.
fn fixture(label: &str) -> (PgConnection, DbPool, Arc<LocalKmsEnvelope>) {
    let database = pg_test_db::fresh_database_url(label);
    let mut admin = PgConnection::establish(&database).unwrap();
    let role = format!("host_service_{}", Uuid::new_v4().simple());
    admin
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_identity_app TO {role};
         INSERT INTO public.tenants(id, name, domain, state) VALUES
           ('{TENANT}', 'Fixture A', 'service-a.test', 'active'),
           ('{OTHER}', 'Fixture B', 'service-b.test', 'active');"
        ))
        .unwrap();
    let mut url = reqwest::Url::parse(&database).unwrap();
    url.set_username(&role).unwrap();
    url.set_password(None).unwrap();
    let pool = DbPool::builder()
        .max_size(4)
        .build(diesel::r2d2::ConnectionManager::new(url.as_str()))
        .unwrap();
    let key_dir = tempfile::tempdir().unwrap();
    let path = key_dir.path().join("kms.key");
    std::fs::write(&path, [0x53; 32]).unwrap();
    let kms = Arc::new(LocalKmsEnvelope::from_file("development", &path).unwrap());
    (admin, pool, kms)
}

/// Valid host registration input with no caller-supplied identity.
fn profile(name: &str) -> CreateHostApp {
    CreateHostApp {
        name: name.into(),
        platforms: vec!["ios".into()],
        bundle_ids: json!({"ios": "test.fixture"}),
        user_source: "host".into(),
    }
}

/// Independent requests for the same tenant share the one-slot basic allowance.
#[actix_web::test]
async fn should_serialize_the_realtime_host_count_and_insert() {
    let (_admin, pool, kms) = fixture("host_service_quota");
    let service = HostAppService::new(pool, Arc::new(DieselHostAppRepository), kms, KEY_REF);
    let (first, second) = tokio::join!(
        service.create(TENANT, profile("first")),
        service.create(TENANT, profile("second")),
    );
    let (host, error) = match (first, second) {
        (Ok(host), Err(error)) | (Err(error), Ok(host)) => (host, error),
        _ => panic!("exactly one host must be registered under the basic quota"),
    };
    assert_eq!(host.tenant_id, TENANT);
    assert_eq!(host.id.get_version_num(), 7);
    assert_eq!(host.host_ref.len(), 34);
    assert!(host.host_ref.starts_with("mp_host_"));
    assert_eq!(error.code, ErrorCode::TenantQuotaExceeded);
    assert_eq!(
        error.details.unwrap()["quota"],
        json!({"name":"max_host_apps","limit":1,"used":1})
    );
    assert!(service.create(OTHER, profile("independent")).await.is_ok());
}

/// A second active key in one environment is a 1304 response, independent of another environment.
#[actix_web::test]
async fn should_return_1304_when_active_key_exists() {
    use mp_server::services::host_app::HostKeyEnvironment::{Production, Sandbox};

    let (_admin, pool, kms) = fixture("host_service_duplicate_key");
    let service = HostAppService::new(pool, Arc::new(DieselHostAppRepository), kms, KEY_REF);
    let host = service.create(TENANT, profile("test host")).await.unwrap();
    let issued = service
        .create_key(TENANT, host.id, Production)
        .await
        .unwrap();
    assert_eq!(issued.key.state, "active");
    assert_eq!(issued.key.environment, "production");
    assert_eq!(issued.secret.expose().len(), 43);
    let error = service
        .create_key(TENANT, host.id, Production)
        .await
        .err()
        .expect("duplicate key");
    assert_eq!(error.code, ErrorCode::TenantQuotaExceeded);
    assert_eq!(
        error.details.unwrap()["quota"],
        json!({"name":"host_keys","limit":1,"used":1})
    );
    let sandbox = service.create_key(TENANT, host.id, Sandbox).await.unwrap();
    assert_eq!(sandbox.key.environment, "sandbox");
    assert_ne!(sandbox.key.host_key, issued.key.host_key);
}

/// Read each plan at write time and count suspended hosts until they are tombstoned.
#[actix_web::test]
async fn should_apply_the_assigned_plan_and_count_only_live_hosts() {
    let (mut admin, pool, kms) = fixture("host_service_plan");
    let limited = Uuid::from_u128(0x4_2031);
    let unlimited = Uuid::from_u128(0x4_2032);
    admin
        .batch_execute(&format!(
            "INSERT INTO mp_saas.tenant_plan(id, name, is_default, max_host_apps) VALUES
           ('{limited}', 'Limited', false, 2), ('{unlimited}', 'Unlimited', false, NULL),
           ('{}', 'Default', true, 0);
         UPDATE public.tenants SET plan_id = '{limited}' WHERE id = '{TENANT}';",
            Uuid::from_u128(0x4_2033)
        ))
        .unwrap();
    assert!(pool
        .get()
        .unwrap()
        .batch_execute("SELECT max_orgs FROM mp_saas.tenant_plan")
        .is_err());
    let service = HostAppService::new(pool, Arc::new(DieselHostAppRepository), kms, KEY_REF);
    let first = service.create(TENANT, profile("first")).await.unwrap();
    let second = service.create(TENANT, profile("second")).await.unwrap();
    admin
        .batch_execute(&format!(
            "UPDATE mp_identity.host_app SET state = 'suspended' WHERE id = '{}'",
            first.id
        ))
        .unwrap();
    let error = service
        .create(TENANT, profile("denied"))
        .await
        .err()
        .unwrap();
    assert_eq!(error.code, ErrorCode::TenantQuotaExceeded);
    assert_eq!(
        error.details.unwrap()["quota"],
        json!({"name":"max_host_apps","limit":2,"used":2})
    );
    admin
        .batch_execute(&format!(
            "UPDATE mp_identity.host_app SET state = 'tombstoned' WHERE id = '{}'",
            second.id
        ))
        .unwrap();
    service
        .create(TENANT, profile("replacement"))
        .await
        .unwrap();
    admin
        .batch_execute(&format!(
            "UPDATE public.tenants SET plan_id = '{unlimited}' WHERE id = '{TENANT}'"
        ))
        .unwrap();
    for name in ["above previous quota", "another unlimited host"] {
        service.create(TENANT, profile(name)).await.unwrap();
    }
    let default = service
        .create(OTHER, profile("zero-capacity default"))
        .await
        .err()
        .unwrap();
    assert_eq!(default.code, ErrorCode::TenantQuotaExceeded);
    assert_eq!(
        default.details.unwrap()["quota"],
        json!({"name":"max_host_apps","limit":0,"used":0})
    );
    admin
        .batch_execute(&format!(
            "UPDATE public.tenants SET plan_id = '{}' WHERE id = '{TENANT}'",
            Uuid::new_v4()
        ))
        .unwrap();
    assert_eq!(
        service
            .create(TENANT, profile("invalid assignment"))
            .await
            .err()
            .unwrap()
            .code,
        ErrorCode::ServiceUnavailable
    );
}

/// Only the returned receipt carries the plaintext secret. The persisted values are a verifier and an envelope.
#[actix_web::test]
async fn should_persist_an_argon2id_verifier_and_wrapped_signing_key() {
    use argon2::{Argon2, PasswordHash, PasswordVerifier};
    use diesel::{
        sql_types::{Binary, Text, Uuid as SqlUuid},
        QueryableByName, RunQueryDsl,
    };
    use mp_kernel::host_key::derive_sign_key;
    use mp_server::{
        repository::HostAppRepository, security::kms::KmsEnvelope,
        services::host_app::HostKeyEnvironment::Production,
    };

    #[derive(QueryableByName)]
    struct StoredMaterials {
        #[diesel(sql_type = Text)]
        secret_hash: String,
        #[diesel(sql_type = Binary)]
        sign_key_enc: Vec<u8>,
    }

    let (mut admin, pool, kms) = fixture("host_service_wrapping");
    let service = HostAppService::new(
        pool.clone(),
        Arc::new(DieselHostAppRepository),
        kms.clone(),
        KEY_REF,
    );
    let host = service.create(TENANT, profile("host")).await.unwrap();
    let issued = service
        .create_key(TENANT, host.id, Production)
        .await
        .unwrap();
    let stored = diesel::sql_query(
        "SELECT secret_hash, sign_key_enc FROM mp_identity.host_app_key WHERE id = $1",
    )
    .bind::<SqlUuid, _>(issued.key.id)
    .get_result::<StoredMaterials>(&mut admin)
    .unwrap();
    let secret = issued.secret.expose().as_str();
    let hash = PasswordHash::new(&stored.secret_hash).unwrap();
    assert_eq!(hash.algorithm.as_str(), "argon2id");
    assert!(Argon2::default()
        .verify_password(secret.as_bytes(), &hash)
        .is_ok());
    assert!(!stored.secret_hash.contains(secret));
    let signing_key = derive_sign_key(&issued.key.host_key, secret);
    assert!(stored.sign_key_enc.as_slice() != signing_key.as_slice());
    let opened = kms.unwrap(KEY_REF, &stored.sign_key_enc).await.unwrap();
    assert!(opened.as_slice() == signing_key.as_slice());
    let listed = DieselHostAppRepository
        .list_keys(&mut pool.get().unwrap(), TENANT, host.id)
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, issued.key.id);
    assert_eq!(format!("{:?}", issued.secret), "[REDACTED]");
}

/// Both parallel requests prepare an envelope before the final row-locked slot check.
#[actix_web::test]
async fn should_commit_only_one_active_key_for_concurrent_requests() {
    use mp_server::{
        repository::HostAppRepository,
        security::kms::{KmsEnvelope, KmsEnvelopeError},
        services::host_app::HostKeyEnvironment::Production,
    };
    use std::time::Duration;
    use tokio::sync::Barrier;
    use zeroize::Zeroizing;

    struct GatedKms {
        kms: Arc<LocalKmsEnvelope>,
        gate: Barrier,
    }

    #[async_trait::async_trait]
    impl KmsEnvelope for GatedKms {
        /// Synchronize issuance attempts after both have passed the preliminary slot check.
        async fn wrap(&self, key_ref: &str, plaintext: &[u8]) -> Result<Vec<u8>, KmsEnvelopeError> {
            self.gate.wait().await;
            self.kms.wrap(key_ref, plaintext).await
        }

        /// Preserve the real development KMS behaviour.
        async fn unwrap(
            &self,
            key_ref: &str,
            envelope: &[u8],
        ) -> Result<Zeroizing<Vec<u8>>, KmsEnvelopeError> {
            self.kms.unwrap(key_ref, envelope).await
        }
    }

    let (_admin, pool, kms) = fixture("host_service_concurrent_key");
    let gated = GatedKms {
        kms,
        gate: Barrier::new(2),
    };
    let service = HostAppService::new(
        pool.clone(),
        Arc::new(DieselHostAppRepository),
        Arc::new(gated),
        KEY_REF,
    );
    let host = service.create(TENANT, profile("host")).await.unwrap();
    let (first, second) = tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(
            service.create_key(TENANT, host.id, Production),
            service.create_key(TENANT, host.id, Production)
        )
    })
    .await
    .expect("both attempts complete");
    let winner = match (first, second) {
        (Ok(key), Err(error)) | (Err(error), Ok(key)) => {
            assert_eq!(error.code, ErrorCode::TenantQuotaExceeded);
            key
        }
        _ => panic!("one active key must win"),
    };
    let keys = DieselHostAppRepository
        .list_keys(&mut pool.get().unwrap(), TENANT, host.id)
        .unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].id, winner.key.id);
}

/// Rejected requests avoid KMS, and a failed envelope write leaves the key slot unchanged.
#[actix_web::test]
async fn should_leave_the_slot_unchanged_when_wrapping_fails() {
    use mp_server::{
        repository::HostAppRepository,
        security::kms::{KmsEnvelope, KmsEnvelopeError},
        services::host_app::HostKeyEnvironment::{Production, Sandbox},
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use zeroize::Zeroizing;

    #[derive(Default)]
    struct FailingKms(AtomicUsize);

    #[async_trait::async_trait]
    impl KmsEnvelope for FailingKms {
        /// Fail and count only actual wrapping attempts.
        async fn wrap(
            &self,
            _key_ref: &str,
            _plaintext: &[u8],
        ) -> Result<Vec<u8>, KmsEnvelopeError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Err(KmsEnvelopeError::EncryptionUnavailable)
        }

        /// This provider cannot decrypt.
        async fn unwrap(
            &self,
            _key_ref: &str,
            _envelope: &[u8],
        ) -> Result<Zeroizing<Vec<u8>>, KmsEnvelopeError> {
            Err(KmsEnvelopeError::BackendUnavailable)
        }
    }

    let (mut admin, pool, kms) = fixture("host_service_kms_failure");
    let good = HostAppService::new(
        pool.clone(),
        Arc::new(DieselHostAppRepository),
        kms,
        KEY_REF,
    );
    let host = good.create(TENANT, profile("host")).await.unwrap();
    good.create_key(TENANT, host.id, Production).await.unwrap();
    let kms = Arc::new(FailingKms::default());
    let service = HostAppService::new(
        pool.clone(),
        Arc::new(DieselHostAppRepository),
        kms.clone(),
        KEY_REF,
    );
    for (tenant, environment, expected) in [
        (TENANT, Production, ErrorCode::TenantQuotaExceeded),
        (OTHER, Sandbox, ErrorCode::ResourceNotFound),
    ] {
        assert_eq!(
            service
                .create_key(tenant, host.id, environment)
                .await
                .err()
                .unwrap()
                .code,
            expected
        );
    }
    assert_eq!(kms.0.load(Ordering::Relaxed), 0);
    assert_eq!(
        service
            .create_key(TENANT, host.id, Sandbox)
            .await
            .err()
            .unwrap()
            .code,
        ErrorCode::ServiceUnavailable
    );
    assert_eq!(kms.0.load(Ordering::Relaxed), 1);
    assert_eq!(
        DieselHostAppRepository
            .list_keys(&mut pool.get().unwrap(), TENANT, host.id)
            .unwrap()
            .len(),
        1
    );
    admin
        .batch_execute(&format!(
            "UPDATE mp_identity.host_app SET state='suspended' WHERE id='{}'",
            host.id
        ))
        .unwrap();
    assert_eq!(
        service
            .create_key(TENANT, host.id, Sandbox)
            .await
            .err()
            .unwrap()
            .code,
        ErrorCode::HostAppSuspended
    );
    assert_eq!(kms.0.load(Ordering::Relaxed), 1);
}
