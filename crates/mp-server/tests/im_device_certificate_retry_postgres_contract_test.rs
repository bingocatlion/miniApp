//! OAuth IM credential issuance across a device certificate's UTC second boundary.
#![cfg(all(feature = "im", feature = "diesel-backend"))]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{
    collections::BTreeSet,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use actix_web::{
    http::{header, StatusCode},
    test, web, App,
};
use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use diesel::{
    connection::SimpleConnection,
    r2d2::{ConnectionManager, Pool},
    Connection, PgConnection,
};
use ed25519_dalek::{Signer, SigningKey};
use mp_kernel::{
    device_certificate::SignedDeviceCertificate,
    ids::{OpaqueToken, PublicIdKind, TokenPrefix},
};
use mp_server::{
    errors::ErrorCode,
    roles::Surface,
    security::kms::{DeviceCertificateSigningError, DeviceCertificateSigningKey, LocalKmsEnvelope},
    services::{
        device_certificate::DeviceCertificateService,
        im_credentials::{ImCredentialService, ImCredentialSettings},
        tenant_key::TenantKeyService,
    },
    surfaces::{self, device_session::DeviceSessionVerifier, SurfaceChains},
    worker::Clock,
};
use tokio::time::Instant;
use uuid::Uuid;

struct VirtualUtcClock {
    started_at: DateTime<Utc>,
    timer: Instant,
    clock_fault: Option<(Duration, DateTime<Utc>)>,
}

impl Clock for VirtualUtcClock {
    /// Advances UTC in step with the test runtime's paused timers.
    fn now(&self) -> DateTime<Utc> {
        let elapsed = Duration::from_std(self.timer.elapsed()).unwrap();
        if let Some((when, faulty_now)) = self.clock_fault {
            if elapsed >= when {
                return faulty_now;
            }
        }
        self.started_at + elapsed
    }
}

struct LocalCertificateSigner {
    key: SigningKey,
    advertised_key: [u8; 32],
    calls: AtomicUsize,
}

#[async_trait]
impl DeviceCertificateSigningKey for LocalCertificateSigner {
    /// Exposes the independent fixture key's public half for verification.
    fn public_key(&self) -> [u8; 32] {
        self.advertised_key
    }

    /// Signs the production certificate payload without any simulated signature.
    async fn sign(&self, payload: &[u8]) -> Result<[u8; 64], DeviceCertificateSigningError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok(self.key.sign(payload).to_bytes())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExchangeCase {
    Rebound,
    Expired,
    StillSuperseded,
    ClockStalled,
    ClockRegressed,
    SigningFailure,
    DatabaseFailure,
}

struct ExchangeResult {
    status: StatusCode,
    retired_status: StatusCode,
    body: serde_json::Value,
    boundary: DateTime<Utc>,
    observed_at: DateTime<Utc>,
    elapsed: Duration,
    current_user: Uuid,
    device: Uuid,
    issuer_key: [u8; 32],
    signer_calls: usize,
}

/// Exercises the actual OAuth route with a native rebind or an unrelated issuer failure.
async fn exchange(case: ExchangeCase) -> ExchangeResult {
    let url = pg_test_db::fresh_database_url("im_certificate_retry");
    let mut admin = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let device = Uuid::now_v7();
    let retired_user = Uuid::now_v7();
    let current_user = Uuid::now_v7();
    let retired = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let current = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let retired_digest = hex::encode(retired.hash());
    let current_digest = hex::encode(current.hash());
    let device_signer = SigningKey::from_bytes(&[0x42; 32]);
    let public_key = hex::encode(device_signer.verifying_key().to_bytes());
    let started_at = DateTime::from_timestamp(Utc::now().timestamp(), 0).unwrap();
    let superseded = !matches!(
        case,
        ExchangeCase::SigningFailure | ExchangeCase::DatabaseFailure
    );
    let retired_session_at = if superseded {
        started_at
    } else {
        started_at - Duration::seconds(1)
    };
    let retired_at = retired_session_at + Duration::milliseconds(200);
    let rebound_at = started_at + Duration::milliseconds(300);
    let requested_at = started_at + Duration::milliseconds(900);
    let boundary = started_at + Duration::seconds(1);
    let retired_expires_at = started_at + Duration::hours(1);
    let expires_at = if case == ExchangeCase::Expired {
        boundary
    } else {
        retired_expires_at
    };
    admin.batch_execute(&format!(
        "INSERT INTO public.tenants (id,name,domain) VALUES ('{tenant}','IM certificate','im-certificate.example');
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms,user_source)
         VALUES ('{host}','{tenant}','hosts_im_certificate','IM certificate',ARRAY['web'],'native');
         INSERT INTO mp_auth.mp_user (id,tenant_id,user_ref,source) VALUES
         ('{retired_user}','{tenant}','im-certificate-retired','native'),
         ('{current_user}','{tenant}','im-certificate-current','native');
         INSERT INTO mp_auth.device_key (id,tenant_id,host_app_id,user_id,device_hash,public_key)
         VALUES ('{device}','{tenant}','{host}','{current_user}',decode(repeat('01',32),'hex'),decode('{public_key}','hex'));
         INSERT INTO mp_auth.device_session (token_hash,tenant_id,device_key_id,user_id,created_at,expires_at,revoked_at) VALUES
         (decode('{retired_digest}','hex'),'{tenant}','{device}','{retired_user}','{retired_session_at}','{retired_expires_at}','{retired_at}'),
         (decode('{current_digest}','hex'),'{tenant}','{device}','{current_user}','{rebound_at}','{expires_at}',NULL);
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id,app_id,ab_app_id,environment)
         VALUES ('{tenant}',714,'{host}','production');"
    )).unwrap();
    if case == ExchangeCase::StillSuperseded {
        admin.batch_execute(&format!(
            "INSERT INTO mp_auth.revocation_job (tenant_id,reason,scope,state,created_at,done_at)
             VALUES ('{tenant}','device_revoked','{{\"device_key_id\":\"{device}\"}}','done','{boundary}','{boundary}');"
        )).unwrap();
    }
    if case == ExchangeCase::DatabaseFailure {
        admin.batch_execute(
            "REVOKE EXECUTE ON FUNCTION mp_auth.read_device_certificate_status(uuid,uuid,uuid,uuid,bytea,timestamptz,timestamptz)
             FROM mp_auth_app;",
        ).unwrap();
    }

    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(format!(
            "{url}&options=-c%20role%3Dmp_auth_app"
        )))
        .unwrap();
    let keys = tempfile::tempdir().unwrap();
    let wrap_key_file = keys.path().join("wrapper");
    std::fs::write(&wrap_key_file, [0x17; 32]).unwrap();
    let kms = Arc::new(LocalKmsEnvelope::from_file("development", &wrap_key_file).unwrap());
    let signer_key = SigningKey::from_bytes(&[0x41; 32]);
    let issuer_key = if case == ExchangeCase::SigningFailure {
        SigningKey::from_bytes(&[0x44; 32])
            .verifying_key()
            .to_bytes()
    } else {
        signer_key.verifying_key().to_bytes()
    };
    let signer = Arc::new(LocalCertificateSigner {
        key: signer_key,
        advertised_key: issuer_key,
        calls: AtomicUsize::new(0),
    });
    let settings = ImCredentialSettings::new(
        "wss://im.example.test/ws".into(),
        [0x53; 32],
        "production",
        900,
    )
    .unwrap();
    tokio::time::pause();
    let clock = Arc::new(VirtualUtcClock {
        started_at: requested_at,
        timer: Instant::now(),
        clock_fault: match case {
            ExchangeCase::ClockStalled => Some((boundary - requested_at, requested_at)),
            ExchangeCase::ClockRegressed => Some((boundary - requested_at, started_at)),
            _ => None,
        },
    });
    let standalone = DeviceCertificateService::new(pool.clone(), signer.clone(), clock.clone());
    let service = ImCredentialService::new(
        pool.clone(),
        TenantKeyService::new(pool.clone(), kms, "im-test-wrap"),
        DeviceCertificateService::new(pool.clone(), signer.clone(), clock.clone()),
        &[0x31; 32],
        settings,
        clock.clone(),
    );
    let mut chains = SurfaceChains::offline();
    chains.features.im = true;
    let served = BTreeSet::from([Surface::OAuth]);
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(DeviceSessionVerifier::new(
                pool,
                clock.clone(),
            )))
            .app_data(web::Data::new(service))
            .configure(|cfg| surfaces::configure(cfg, &served, &chains, surfaces::mount_all)),
    )
    .await;
    let request = |token: &OpaqueToken| {
        let noise_key = im_protocol::wire2::keys::x25519_public(&[0x7a; 32]);
        let input = mp_kernel::im_device_proof::signing_input(&token.hash(), &noise_key);
        test::TestRequest::post()
            .uri("/oauth2/im:credentials")
            .insert_header((header::AUTHORIZATION, format!("Device {}", token.expose())))
            .insert_header(("X-Wire2-Device-Key", hex::encode(noise_key)))
            .insert_header((
                "X-Wire2-Device-Proof",
                hex::encode(device_signer.sign(&input).to_bytes()),
            ))
            .set_json(serde_json::json!({}))
            .to_request()
    };
    if superseded {
        assert_eq!(
            standalone.issue(current.expose()).await.unwrap_err().code,
            ErrorCode::ServiceUnavailable
        );
    }
    let response = test::call_service(&app, request(&current)).await;
    let status = response.status();
    let observed_at = clock.now();
    let elapsed = Duration::from_std(clock.timer.elapsed()).unwrap();
    let body = test::read_body_json(response).await;
    let prior = test::call_service(&app, request(&retired)).await;
    ExchangeResult {
        status,
        retired_status: prior.status(),
        body,
        boundary,
        observed_at,
        elapsed,
        current_user,
        device,
        issuer_key,
        signer_calls: signer.calls.load(Ordering::Relaxed),
    }
}

/// Exchanges a newly bound device bearer without reviving the retired account's authority.
#[actix_web::test]
async fn should_issue_im_credentials_after_the_retired_binding_leaves_the_certificate_second() {
    let response = exchange(ExchangeCase::Rebound).await;
    assert_eq!(response.status, StatusCode::OK);
    assert!(
        response.observed_at >= response.boundary,
        "the issuer waited for the actual clock boundary"
    );
    let certificate = SignedDeviceCertificate::decode(
        response.body["data"]["device_certificate"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let claims = certificate.payload.claims();
    assert_eq!(claims.not_before, response.boundary.timestamp());
    assert_eq!(
        claims.user_ref,
        PublicIdKind::EndUser.encode(response.current_user.as_u128())
    );
    assert_eq!(
        claims.device_key_ref,
        PublicIdKind::DeviceKey.encode(response.device.as_u128())
    );
    certificate
        .verify(
            &response.issuer_key,
            &claims.tenant_ref,
            &claims.host_ref,
            response.boundary.timestamp(),
        )
        .unwrap();
    assert_eq!(response.retired_status, StatusCode::UNAUTHORIZED);
    assert_eq!(response.signer_calls, 1);
}

/// A single boundary wait must never authorize a bearer or clock that cannot be verified afterward.
#[rstest::rstest]
#[case::expired(ExchangeCase::Expired, StatusCode::UNAUTHORIZED, 3414)]
#[case::still_superseded(ExchangeCase::StillSuperseded, StatusCode::SERVICE_UNAVAILABLE, 1003)]
#[case::stalled_clock(ExchangeCase::ClockStalled, StatusCode::SERVICE_UNAVAILABLE, 1003)]
#[case::regressed_clock(ExchangeCase::ClockRegressed, StatusCode::SERVICE_UNAVAILABLE, 1003)]
#[actix_web::test]
async fn should_reject_unusable_authority_after_one_certificate_boundary_wait(
    #[case] case: ExchangeCase,
    #[case] status: StatusCode,
    #[case] code: i64,
) {
    let response = exchange(case).await;
    assert_eq!(response.status, status);
    assert_eq!(response.body["code"], code);
    assert_eq!(response.signer_calls, 0);
    assert!(response.elapsed >= Duration::milliseconds(100));
    assert!(response.elapsed < Duration::seconds(1));
}

/// Generic Auth 503 errors outside a superseded binding do not wait or repeat work.
#[rstest::rstest]
#[case::signing(ExchangeCase::SigningFailure, 1)]
#[case::database(ExchangeCase::DatabaseFailure, 0)]
#[actix_web::test]
async fn should_not_retry_an_unrelated_certificate_failure(
    #[case] case: ExchangeCase,
    #[case] signer_calls: usize,
) {
    let response = exchange(case).await;
    assert_eq!(response.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.body["code"], 1003);
    assert_eq!(response.signer_calls, signer_calls);
    assert_eq!(response.elapsed, Duration::zero());
}
