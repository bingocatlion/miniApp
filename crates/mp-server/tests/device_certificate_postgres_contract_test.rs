//! PostgreSQL contracts for certificate eligibility and platform signing.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use actix_web::{test, web, App};
use async_trait::async_trait;
use chrono::{DateTime, Duration, TimeZone, Utc};
use diesel::{
    connection::SimpleConnection,
    r2d2::{ConnectionManager, Pool},
    sql_types::{BigInt, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use ed25519_dalek::{Signature, SigningKey, VerifyingKey};
use mp_kernel::{device_certificate::SignedDeviceCertificate, ids::PublicIdKind};
use mp_server::{
    config::AppConfig,
    errors::ErrorCode,
    monitoring::{self, SystemMetrics},
    repository::diesel_impl::{
        device_binding::DeviceBindingRepository,
        device_key::{DeviceKeyRepository, DeviceScope},
        device_session::{DeviceSessionProof, DeviceSessionRepository},
        host_session::{HostSessionRepository, HostSessionRequest},
    },
    security::kms::{DeviceCertificateSigningError, DeviceCertificateSigningKey},
    services::device_certificate::DeviceCertificateService,
    worker::Clock,
};
use uuid::Uuid;

#[derive(QueryableByName)]
struct AuditCount {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

/// Counts audit records for the fixture tenant around high-frequency certificate operations.
fn audit_count(conn: &mut PgConnection, tenant: Uuid) -> i64 {
    diesel::sql_query("SELECT count(*) AS count FROM mp_audit.audit_log WHERE tenant_id = $1")
        .bind::<SqlUuid, _>(tenant)
        .get_result::<AuditCount>(conn)
        .unwrap()
        .count
}

/// Reads the Prometheus exposition through the actual metrics handler.
async fn prometheus_metrics() -> String {
    let metrics = test::init_service(
        App::new()
            .app_data(web::Data::new(SystemMetrics::default()))
            .configure(|cfg| monitoring::configure_with_path(cfg, "/metrics")),
    )
    .await;
    let request = test::TestRequest::get().uri("/metrics").to_request();
    let body = test::call_and_read_body(&metrics, request).await;
    String::from_utf8(body.to_vec()).unwrap()
}

struct FixedClock(DateTime<Utc>);

impl Clock for FixedClock {
    /// Returns the fixed instant chosen for the remaining device-session lifetime.
    fn now(&self) -> DateTime<Utc> {
        self.0
    }
}

struct FixtureSigningKey {
    signer: Arc<dyn DeviceCertificateSigningKey>,
    calls: AtomicUsize,
    advertised_key: Option<[u8; 32]>,
}

#[async_trait]
impl DeviceCertificateSigningKey for FixtureSigningKey {
    /// Exposes the public half of the fixture's Ed25519 signing key.
    fn public_key(&self) -> [u8; 32] {
        self.advertised_key
            .unwrap_or_else(|| self.signer.public_key())
    }

    /// Exercises the signing boundary with a real Ed25519 signature.
    async fn sign(&self, payload: &[u8]) -> Result<[u8; 64], DeviceCertificateSigningError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.signer.sign(payload).await
    }
}

/// Builds the development signing capability from the same configuration used by a caller.
fn local_signing_key(
    directory: &std::path::Path,
    name: &str,
    seed: [u8; 32],
) -> Arc<dyn DeviceCertificateSigningKey> {
    let file = directory.join(name);
    std::fs::write(&file, seed).unwrap();
    let config = AppConfig::load_from(
        directory,
        &[
            ("KMS_BACKEND".into(), "local".into()),
            (
                "DEVICE_CERT_SIGNING_KEY_REF".into(),
                format!("local:{}", file.display()),
            ),
        ]
        .into_iter()
        .collect(),
    )
    .unwrap();
    Arc::new(
        config
            .kms
            .open_device_certificate_key("development")
            .unwrap()
            .unwrap(),
    )
}

/// Checks the authoritative device session and tenant policy before any attempt to sign.
#[actix_web::test]
async fn should_issue_only_for_a_live_bound_p2p_device() {
    let url = pg_test_db::fresh_database_url("device_certificate_issuer");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let device = Uuid::now_v7();
    let role = format!("device_cert_{}", Uuid::new_v4().simple());
    let device_key = SigningKey::from_bytes(&[0x42; 32])
        .verifying_key()
        .to_bytes();
    let device_public = hex::encode(device_key);
    owner.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_auth_app TO {role};
         INSERT INTO public.tenants(id,name,domain) VALUES ('{tenant}','Cert','device-cert.example');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms) VALUES
           ('{host}','{tenant}','cert-host','Cert',ARRAY['web']);
         INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key)
           VALUES ('{device}','{tenant}','{host}',decode(repeat('01',32),'hex'),decode('{device_public}','hex'));"
    )).unwrap();
    let mut restricted = reqwest::Url::parse(&url).unwrap();
    restricted.set_username(&role).unwrap();
    restricted.set_password(None).unwrap();
    let mut conn = PgConnection::establish(restricted.as_str()).unwrap();
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(restricted.as_str()))
        .unwrap();
    let started = Utc.timestamp_opt(Utc::now().timestamp(), 0).unwrap();
    let now = started + Duration::hours(22);
    let scope = DeviceScope {
        tenant_id: tenant,
        host_app_id: host,
    };
    let guest = DeviceSessionRepository::issue(
        &mut conn,
        scope,
        DeviceSessionProof {
            device_key_id: device,
            public_key: &device_key,
            host_session_id: None,
            host_key_environment: "production",
        },
        started,
    )
    .unwrap();
    let keys = tempfile::tempdir().unwrap();
    let signer = Arc::new(FixtureSigningKey {
        signer: local_signing_key(keys.path(), "issuer.key", [0x41; 32]),
        calls: AtomicUsize::new(0),
        advertised_key: None,
    });
    let clock = Arc::new(FixedClock(now));
    let service = DeviceCertificateService::new(pool.clone(), signer.clone(), clock.clone());
    let host_token = HostSessionRepository::issue(
        &mut conn,
        scope,
        HostSessionRequest {
            host_user_id: "private-host-account",
            profile: None,
            ttl_secs: None,
        },
        started,
    )
    .unwrap();
    let session = DeviceBindingRepository::issue(
        &mut conn,
        scope,
        device,
        &device_key,
        Some(&host_token.token.hash()),
        "production",
        started,
    )
    .unwrap();
    let user = session.user_id.unwrap();
    owner
        .batch_execute(&format!(
            "UPDATE mp_auth.mp_user SET email='private@example.test', phone_e164='+8613812345678'
         WHERE tenant_id='{tenant}' AND id='{user}';",
        ))
        .unwrap();
    let audit_before = audit_count(&mut owner, tenant);
    let denied = service.issue(guest.token.expose()).await.unwrap_err();
    assert_eq!(denied.code, ErrorCode::PermissionDenied);
    assert_eq!(signer.calls.load(Ordering::Relaxed), 0);
    let wire = service.issue(session.token.expose()).await.unwrap();
    let certificate = SignedDeviceCertificate::decode(&wire).unwrap();
    let claims = certificate.payload.claims();
    assert_eq!(
        claims.tenant_ref,
        PublicIdKind::Tenant.encode(tenant.as_u128())
    );
    assert_eq!(claims.host_ref, PublicIdKind::Host.encode(host.as_u128()));
    assert_eq!(
        claims.device_key_ref,
        PublicIdKind::DeviceKey.encode(device.as_u128())
    );
    assert_eq!(
        claims.user_ref,
        PublicIdKind::EndUser.encode(user.as_u128())
    );
    assert_eq!(claims.public_key, device_key);
    assert_eq!(claims.kid, "TKJNFNKKTJKAFXR6");
    assert_eq!(claims.not_before, now.timestamp());
    assert_eq!(claims.not_after, session.expires_at.timestamp());
    let input = certificate.payload.signing_input();
    let public = VerifyingKey::from_bytes(&signer.public_key()).unwrap();
    public
        .verify_strict(&input, &Signature::from_bytes(&certificate.signature))
        .unwrap();
    let payload = String::from_utf8_lossy(&input);
    for pii in [
        "private-host-account",
        "private@example.test",
        "+8613812345678",
    ] {
        assert!(!payload.contains(pii));
    }
    let host_expires = now + Duration::hours(1);
    owner.batch_execute(&format!(
        "UPDATE mp_dist.host_session SET expires_at='{host_expires}' WHERE tenant_id='{tenant}' AND user_id='{user}';",
    )).unwrap();
    let another =
        SignedDeviceCertificate::decode(&service.issue(session.token.expose()).await.unwrap())
            .unwrap();
    assert_ne!(another.payload.claims().serial, claims.serial);
    assert_eq!(another.payload.claims().not_after, host_expires.timestamp());
    service.issue(session.token.expose()).await.unwrap();
    assert_eq!(audit_count(&mut owner, tenant), audit_before);
    let metrics = prometheus_metrics().await;
    assert!(metrics.contains("mp_device_cert_issued_total{result=\"ok\"} 3\n"));
    assert!(metrics.contains("mp_device_cert_issued_total{result=\"denied\"} 1\n"));
    let wrong_key = Arc::new(FixtureSigningKey {
        signer: local_signing_key(keys.path(), "unexpected.key", [0x44; 32]),
        calls: AtomicUsize::new(0),
        advertised_key: Some(signer.public_key()),
    });
    let mismatch = DeviceCertificateService::new(pool, wrong_key.clone(), clock);
    assert_eq!(
        mismatch
            .issue(session.token.expose())
            .await
            .unwrap_err()
            .code,
        ErrorCode::ServiceUnavailable
    );
    assert_eq!(wrong_key.calls.load(Ordering::Relaxed), 1);

    owner
        .batch_execute(&format!(
            "INSERT INTO mp_saas.tenant_settings(tenant_id,auth_policy)
         VALUES ('{tenant}','{{\"disabled_scopes\":[\"p2p\"]}}');",
        ))
        .unwrap();
    let disabled = service.issue(session.token.expose()).await.unwrap_err();
    assert_eq!(disabled.code, ErrorCode::PermissionDenied);
    assert_eq!(disabled.details.unwrap()["reason"], "p2p_disabled");
    assert!(DeviceKeyRepository::revoke(&mut conn, scope, device, now).unwrap());
    let revoked = service.issue(session.token.expose()).await.unwrap_err();
    assert_eq!(revoked.code, ErrorCode::OAuthTokenRevoked);
    assert_eq!(signer.calls.load(Ordering::Relaxed), 3);
    let metrics = prometheus_metrics().await;
    assert!(metrics.contains("mp_device_cert_issued_total{result=\"ok\"} 3\n"));
    assert!(metrics.contains("mp_device_cert_issued_total{result=\"denied\"} 3\n"));
    assert!(metrics.contains("mp_device_cert_issued_total{result=\"error\"} 1\n"));
}
