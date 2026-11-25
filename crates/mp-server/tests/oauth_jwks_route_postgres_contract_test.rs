//! Public JWKS routing and tenant isolation against live PostgreSQL.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{collections::BTreeSet, sync::Arc};

use actix_web::{http::header::HOST, test, web, App};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{DateTime, Duration, TimeZone, Utc};
use diesel::{
    connection::SimpleConnection,
    r2d2::{ConnectionManager, Pool},
    Connection, PgConnection,
};
use ed25519_dalek::{Signer, SigningKey};
use mp_kernel::{
    device_certificate::{
        DeviceCertificateClaims, DeviceCertificatePayload, SignedDeviceCertificate,
        DEVICE_CERTIFICATE_VERSION,
    },
    ids::PublicIdKind,
};
use mp_server::{
    repository::diesel_impl::device_certificate_keys::DeviceCertificateKeyRepository,
    roles::Surface,
    surfaces::{self, oauth_jwks::JwksRuntime},
    worker::Clock,
};
use serde_json::Value;
use uuid::Uuid;

struct FixedClock(DateTime<Utc>);

impl Clock for FixedClock {
    /// Returns the fixture's key overlap time.
    fn now(&self) -> DateTime<Utc> {
        self.0
    }
}

/// Publishes both device keys during overlap without exposing another issuer's RSA keys.
#[actix_web::test]
async fn should_publish_retained_device_keys_at_the_oauth_issuer() {
    let db_url = pg_test_db::fresh_database_url("oauth_jwks");
    let mut admin = PgConnection::establish(&db_url).unwrap();
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let suspended = Uuid::new_v4();
    let role = format!("certificate_jwks_{}", Uuid::new_v4().simple());
    let now = Utc.timestamp_opt(Utc::now().timestamp(), 0).unwrap();
    admin.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_auth_app TO {role};
         INSERT INTO public.tenants(id,name,domain,tenant_ref) VALUES
           ('{first}','Issuer A','site-a.example','mp_tnt_a'),
           ('{second}','Issuer B','site-b.example','mp_tnt_b'),
           ('{suspended}','Issuer C','site-c.example','mp_tnt_c');
         UPDATE public.tenants SET state='suspended' WHERE id='{suspended}';
         INSERT INTO mp_saas.tenant_domain(tenant_id,kind,domain,state,verify_token)
           VALUES ('{first}','auth_issuer','auth-a.example','active','issuer-domain-fixture');
         INSERT INTO mp_auth.signing_key(kid,tenant_id,alg,public_jwk,kms_ref,state) VALUES
           ('rsa-a','{first}','RS256','{{\"n\":\"AQAB\",\"e\":\"AQAB\",\"d\":\"private-field\"}}','fixture:a','current'),
           ('rsa-next','{first}','RS256','{{\"n\":\"AQAD\",\"e\":\"AQAB\"}}','fixture:next','next'),
           ('rsa-shared',NULL,'RS256','{{\"n\":\"AgAB\",\"e\":\"AQAB\"}}','fixture:shared','current');
         INSERT INTO mp_auth.signing_key(kid,tenant_id,alg,public_jwk,kms_ref,state,retired_at) VALUES
           ('rsa-last-week','{first}','RS256','{{\"n\":\"AwAB\",\"e\":\"AQAB\"}}','fixture:last-week','retired','{now}'::timestamptz - interval '7 days'),
           ('rsa-expired','{first}','RS256','{{\"n\":\"BAAB\",\"e\":\"AQAB\"}}','fixture:expired','retired','{now}'::timestamptz - interval '7 days 1 second');",
    )).unwrap();
    let mut restricted = reqwest::Url::parse(&db_url).unwrap();
    restricted.set_username(&role).unwrap();
    restricted.set_password(None).unwrap();
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(restricted.as_str()))
        .unwrap();
    let signer = SigningKey::from_bytes(&[0x40; 32]);
    let key_a = signer.verifying_key();
    let key_b = SigningKey::from_bytes(&[0x41; 32]).verifying_key();
    let old = DeviceCertificateKeyRepository::activate(
        &mut pool.get().unwrap(),
        "fixture:certificate-old",
        key_a.as_bytes(),
        now - Duration::hours(13),
    )
    .unwrap();
    let claims = DeviceCertificateClaims {
        version: DEVICE_CERTIFICATE_VERSION,
        serial: [0x55; 16],
        tenant_ref: PublicIdKind::Tenant.encode(first.as_u128()),
        host_ref: PublicIdKind::Host.encode(2),
        device_key_ref: PublicIdKind::DeviceKey.encode(3),
        user_ref: PublicIdKind::EndUser.encode(4),
        public_key: SigningKey::from_bytes(&[0x44; 32])
            .verifying_key()
            .to_bytes(),
        not_before: (now - Duration::hours(13)).timestamp(),
        not_after: (now + Duration::hours(11)).timestamp(),
        kid: old.clone(),
    };
    let payload = DeviceCertificatePayload::from_claims(claims.clone()).unwrap();
    let signature = signer.sign(&payload.signing_input()).to_bytes();
    let certificate = SignedDeviceCertificate { payload, signature };
    let current = DeviceCertificateKeyRepository::activate(
        &mut pool.get().unwrap(),
        "fixture:certificate-current",
        key_b.as_bytes(),
        now - Duration::hours(12),
    )
    .unwrap();
    let runtime = JwksRuntime::new(
        pool,
        Arc::new(FixedClock(now)),
        Some("platform.example".into()),
    );
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(runtime))
            .configure(|cfg| {
                surfaces::configure(
                    cfg,
                    &BTreeSet::from([Surface::WellKnown]),
                    &surfaces::SurfaceChains::offline(),
                    surfaces::mount_all,
                );
            }),
    )
    .await;
    let request = |host: &str| {
        test::TestRequest::get()
            .uri("/.well-known/jwks.json")
            .insert_header((HOST, host))
            .to_request()
    };
    for (host, rsa) in [
        (
            "AUTH-A.EXAMPLE:443",
            &["rsa-a", "rsa-last-week", "rsa-next"][..],
        ),
        ("auth.mp_tnt_b.platform.example", &["rsa-shared"][..]),
    ] {
        let response = test::call_service(&app, request(host)).await;
        assert_eq!(response.status().as_u16(), 200);
        let body: Value = test::read_body_json(response).await;
        let keys = body["keys"].as_array().unwrap();
        let found = keys
            .iter()
            .map(|key| key["kid"].as_str().unwrap())
            .collect::<BTreeSet<_>>();
        let expected = rsa.iter().copied().chain([old.as_str(), current.as_str()]);
        assert_eq!(found, expected.collect::<BTreeSet<_>>());
        let retired = keys.iter().find(|key| key["kid"] == old).unwrap();
        let published: [u8; 32] = URL_SAFE_NO_PAD
            .decode(retired["x"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap();
        assert!(certificate
            .verify(
                &published,
                &claims.tenant_ref,
                &claims.host_ref,
                now.timestamp(),
            )
            .is_ok());
        assert!(!body.to_string().contains("private-field"));
        assert!(!body.to_string().contains("fixture:"));
    }
    let wrong_issuer = test::call_service(&app, request("auth.mp_tnt_a.platform.example")).await;
    assert_eq!(wrong_issuer.status().as_u16(), 404);
    let suspended_issuer =
        test::call_service(&app, request("auth.mp_tnt_c.platform.example")).await;
    let error: Value = test::read_body_json(suspended_issuer).await;
    assert_eq!(error["code"], 1301);
}
