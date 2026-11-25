//! Real PostgreSQL and KMS envelope contract for stable tenant derivation keys.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::time::Duration;

use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::sql_types::{Nullable, Uuid as SqlUuid};
use diesel::{Connection, PgConnection, QueryableByName, RunQueryDsl};
use mp_server::security::kms::{KmsEnvelope, KmsEnvelopeError, LocalKmsEnvelope};
use mp_server::services::tenant_key::{TenantKeyError, TenantKeyService};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(QueryableByName)]
struct KeyRow {
    #[diesel(sql_type = Nullable<diesel::sql_types::Binary>)]
    tenant_key_enc: Option<Vec<u8>>,
}

/// Forces the two cold services to reach real KMS wrapping before either can save a key.
struct ConcurrentKms {
    local: LocalKmsEnvelope,
    wraps: AtomicUsize,
    first_two: tokio::sync::Barrier,
}

#[async_trait::async_trait]
impl KmsEnvelope for ConcurrentKms {
    /// Coordinates the first pair of calls and wraps using the development KMS.
    async fn wrap(&self, key_ref: &str, plaintext: &[u8]) -> Result<Vec<u8>, KmsEnvelopeError> {
        if self.wraps.fetch_add(1, Ordering::Relaxed) < 2 {
            self.first_two.wait().await;
        }
        self.local.wrap(key_ref, plaintext).await
    }

    /// Opens the durable winner's envelope using the development KMS.
    async fn unwrap(
        &self,
        key_ref: &str,
        envelope: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, KmsEnvelopeError> {
        self.local.unwrap(key_ref, envelope).await
    }
}

/// Concurrent cold starts return one key and store only its KMS envelope.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn should_generate_tenant_key_once_under_10_concurrent_callers() {
    let url = pg_test_db::fresh_database_url("tenant_derivation_key");
    let mut owner = PgConnection::establish(&url).expect("fixture owner connection");
    let tenant = Uuid::now_v7();
    let other = Uuid::now_v7();
    owner
        .batch_execute(&format!(
            "INSERT INTO public.tenants (id, name, domain) VALUES
          ('{tenant}', 'Tenant A', 'tenant-key-a.example'),
          ('{other}', 'Tenant B', 'tenant-key-b.example')"
        ))
        .unwrap();
    let separator = if url.contains('?') { '&' } else { '?' };
    let pool = Pool::builder()
        .max_size(6)
        .build(ConnectionManager::<PgConnection>::new(format!(
            "{url}{separator}options=-c%20role%3Dmp_auth_app"
        )))
        .expect("auth app pool");
    let fixture = tempfile::tempdir().expect("test KMS directory");
    let path = fixture.path().join("key.bin");
    std::fs::write(&path, [0x7a; 32]).unwrap();
    let kms = Arc::new(ConcurrentKms {
        local: LocalKmsEnvelope::from_file("development", &path).unwrap(),
        wraps: AtomicUsize::new(0),
        first_two: tokio::sync::Barrier::new(2),
    });
    let first = TenantKeyService::new(pool.clone(), kms.clone(), "tenant-derivation");
    let second = TenantKeyService::new(pool.clone(), kms.clone(), "tenant-derivation");
    let requests = (0..10).map(|index| {
        let service = if index % 2 == 0 { &first } else { &second };
        service.get_or_init(tenant)
    });
    let results = tokio::time::timeout(
        Duration::from_secs(5),
        futures_util::future::join_all(requests),
    )
    .await
    .expect("all requests observe the durable winner");
    assert_eq!(kms.wraps.load(Ordering::Relaxed), 2);
    let keys = results.into_iter().map(Result::unwrap).collect::<Vec<_>>();
    for key in &keys {
        assert!(key.expose().as_slice() == keys[0].expose().as_slice());
    }
    assert_eq!(format!("{:?}", keys[0]), "[REDACTED]");
    assert!(Arc::ptr_eq(
        &keys[0],
        &first.get_or_init(tenant).await.unwrap()
    ));
    let restart = TenantKeyService::new(pool.clone(), kms.clone(), "tenant-derivation");
    assert!(
        restart
            .get_or_init(tenant)
            .await
            .unwrap()
            .expose()
            .as_slice()
            == keys[0].expose().as_slice()
    );
    assert!(
        restart
            .get_or_init(other)
            .await
            .unwrap()
            .expose()
            .as_slice()
            != keys[0].expose().as_slice()
    );
    assert!(matches!(
        restart.get_or_init(Uuid::now_v7()).await,
        Err(TenantKeyError::NotFound)
    ));
    let unavailable = TenantKeyService::new(pool, kms, "wrong-wrapping-key-reference");
    assert!(matches!(
        unavailable.get_or_init(tenant).await,
        Err(TenantKeyError::Unavailable)
    ));
    let envelope = diesel::sql_query("SELECT tenant_key_enc FROM public.tenants WHERE id = $1")
        .bind::<SqlUuid, _>(tenant)
        .get_result::<KeyRow>(&mut owner)
        .unwrap()
        .tenant_key_enc
        .expect("persisted envelope");
    assert!(envelope.len() > 32);
    assert!(!envelope
        .windows(32)
        .any(|window| window == keys[0].expose().as_slice()));

    owner.batch_execute("SET ROLE mp_auth_app").unwrap();
    let unscoped = owner
        .batch_execute(&format!(
            "SELECT mp_auth.initialize_tenant_key('{tenant}', decode('aa', 'hex'))"
        ))
        .unwrap_err();
    assert!(unscoped
        .to_string()
        .contains("tenant derivation key scope mismatch"));
    owner
        .batch_execute(&format!(
            "SELECT set_config('ab.tenant_id', '{tenant}', false)"
        ))
        .unwrap();
    let cross_tenant = owner
        .batch_execute(&format!(
            "SELECT mp_auth.initialize_tenant_key('{other}', decode('aa', 'hex'))"
        ))
        .unwrap_err();
    assert!(cross_tenant
        .to_string()
        .contains("tenant derivation key scope mismatch"));
    let direct = owner
        .batch_execute(&format!(
            "UPDATE public.tenants SET tenant_key_enc = NULL WHERE id = '{tenant}'"
        ))
        .unwrap_err();
    assert!(direct.to_string().contains("permission denied"));

    owner.batch_execute("RESET ROLE").unwrap();
    let overwrite = owner
        .batch_execute(&format!(
            "UPDATE public.tenants SET tenant_key_enc = NULL WHERE id = '{tenant}'"
        ))
        .unwrap_err();
    assert!(overwrite
        .to_string()
        .contains("tenant derivation key is immutable"));
    assert!(
        diesel::sql_query("SELECT tenant_key_enc FROM public.tenants WHERE id = $1")
            .bind::<SqlUuid, _>(tenant)
            .get_result::<KeyRow>(&mut owner)
            .unwrap()
            .tenant_key_enc
            .is_some_and(|stored| stored == envelope)
    );
}
