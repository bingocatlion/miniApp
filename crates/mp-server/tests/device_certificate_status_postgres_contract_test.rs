//! Online certificate status after revocation and re-binding on live PostgreSQL.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::sync::{
    atomic::{AtomicI64, Ordering},
    Arc,
};
use std::time::Duration as StdDuration;

use actix_web::{test, web, App};
use chrono::{DateTime, Duration, Utc};
use diesel::{
    connection::SimpleConnection,
    r2d2::{ConnectionManager, Pool},
    sql_types::{Bool, Text},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use ed25519_dalek::SigningKey;
use mp_kernel::device_certificate::SignedDeviceCertificate;
use mp_server::{
    config::AppConfig,
    db::DbPool,
    errors::ErrorCode,
    monitoring::{self, SystemMetrics},
    repository::diesel_impl::{
        device_binding::DeviceBindingRepository,
        device_key::{DeviceKeyRepository, DeviceScope},
        host_session::{HostSessionRepository, HostSessionRequest},
    },
    security::kms::DeviceCertificateSigningKey,
    services::device_certificate::{
        DeviceCertificateService, DeviceCertificateStatus, DeviceCertificateStatusService,
    },
    worker::Clock,
};
use uuid::Uuid;

struct TestClock(AtomicI64);

#[derive(QueryableByName)]
struct SqlCheck {
    #[diesel(sql_type = Bool)]
    ok: bool,
}

#[derive(QueryableByName)]
struct SqlDetails {
    #[diesel(sql_type = Text)]
    details: String,
}

/// Reads one assertion from the physical standby test connection.
fn sql_check(connection: &mut PgConnection, statement: &str) -> bool {
    diesel::sql_query(statement)
        .get_result::<SqlCheck>(connection)
        .unwrap()
        .ok
}

/// Reads fixture WAL and query details for a failed standby assertion.
fn sql_details(connection: &mut PgConnection, statement: &str) -> String {
    diesel::sql_query(statement)
        .get_result::<SqlDetails>(connection)
        .unwrap()
        .details
}

/// Opens an optional physical standby fixture and tags the restricted service connections.
fn standby_fixture(database: &str, role: &str) -> Option<(PgConnection, DbPool)> {
    let configured = std::env::var("MP_TEST_CERT_STANDBY_URL").ok()?;
    let mut url = reqwest::Url::parse(&configured).unwrap();
    url.set_path(reqwest::Url::parse(database).unwrap().path());
    let mut admin = PgConnection::establish(url.as_str()).unwrap();
    assert!(sql_check(&mut admin, "SELECT pg_is_in_recovery() AS ok"));
    url.set_username(role).unwrap();
    url.set_password(None).unwrap();
    url.query_pairs_mut()
        .append_pair("application_name", "mp-cert-status-test-standby");
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(url.as_str()))
        .unwrap();
    Some((admin, pool))
}

/// Pauses the physical fixture and waits until PostgreSQL confirms recovery is paused.
async fn pause_replay(connection: &mut PgConnection) {
    connection
        .batch_execute("SELECT pg_wal_replay_pause()")
        .unwrap();
    tokio::time::timeout(StdDuration::from_secs(3), async {
        while !sql_check(
            connection,
            "SELECT pg_get_wal_replay_pause_state() = 'paused' AS ok",
        ) {
            tokio::time::sleep(StdDuration::from_millis(10)).await;
        }
    })
    .await
    .expect("physical standby pauses replay");
}

/// Waits until replay includes the primary WAL position before testing the healthy route.
async fn wait_for_replay(primary: &mut PgConnection, replica: &mut PgConnection) {
    let required = sql_details(
        primary,
        "SELECT pg_current_wal_insert_lsn()::text AS details",
    );
    tokio::time::timeout(StdDuration::from_secs(3), async {
        loop {
            let ready = diesel::sql_query("SELECT pg_last_wal_replay_lsn() >= $1::pg_lsn AS ok")
                .bind::<Text, _>(&required)
                .get_result::<SqlCheck>(replica)
                .unwrap();
            if ready.ok {
                break;
            }
            tokio::time::sleep(StdDuration::from_millis(10)).await;
        }
    })
    .await
    .expect("physical standby catches up to the fixture WAL position");
}

impl TestClock {
    /// Advances the fixture without waiting on the wall clock.
    fn set(&self, now: DateTime<Utc>) {
        self.0.store(now.timestamp(), Ordering::Relaxed);
    }
}

impl Clock for TestClock {
    /// Returns the current fixture time for issuance and status checks.
    fn now(&self) -> DateTime<Utc> {
        DateTime::from_timestamp(self.0.load(Ordering::Relaxed), 0).unwrap()
    }
}

/// Proves R5 prevents old certificate reuse on re-binding and R4 denies the replacement certificate.
#[actix_web::test]
async fn should_revoke_certificates_after_host_and_device_revocation() {
    let url = pg_test_db::fresh_database_url("device_certificate_status");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let device = Uuid::now_v7();
    let role = format!("cert_status_{}", Uuid::new_v4().simple());
    let device_key = SigningKey::from_bytes(&[0x15; 32])
        .verifying_key()
        .to_bytes();
    let device_public = hex::encode(device_key);
    owner.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_auth_app TO {role};
         CREATE ROLE {role}_reader LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_auth_readonly TO {role}_reader;
         ALTER ROLE {role}_reader SET default_transaction_read_only TO on;
         INSERT INTO public.tenants(id,name,domain) VALUES ('{tenant}','Status','cert-status.example');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms) VALUES
           ('{host}','{tenant}','cert-status-host','Status',ARRAY['web']);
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
    restricted.set_username(&format!("{role}_reader")).unwrap();
    let reader = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(restricted.as_str()))
        .unwrap();
    let scope = DeviceScope {
        tenant_id: tenant,
        host_app_id: host,
    };
    let started = DateTime::from_timestamp(Utc::now().timestamp(), 0).unwrap();
    let clock = Arc::new(TestClock(AtomicI64::new(started.timestamp())));
    let keys = tempfile::tempdir().unwrap();
    let file = keys.path().join("platform-signing.key");
    std::fs::write(&file, [0x45; 32]).unwrap();
    let cfg = AppConfig::load_from(
        keys.path(),
        &[
            ("KMS_BACKEND".to_owned(), "local".to_owned()),
            (
                "DEVICE_CERT_SIGNING_KEY_REF".to_owned(),
                format!("local:{}", file.display()),
            ),
        ]
        .into_iter()
        .collect(),
    )
    .unwrap();
    let signer = cfg
        .kms
        .open_device_certificate_key("development")
        .unwrap()
        .unwrap();
    let public = signer.public_key();
    let issuer = DeviceCertificateService::new(pool, Arc::new(signer), clock.clone());
    let mut standby = standby_fixture(&url, &format!("{role}_reader"));
    let mut status = DeviceCertificateStatusService::new(reader, clock.clone());
    if let Some((_, replica)) = &standby {
        status = status.with_read_replica(replica.clone());
    }
    let host_user = "host-account";
    let bind = |conn: &mut PgConnection, now| {
        let host_session = HostSessionRepository::issue(
            conn,
            scope,
            HostSessionRequest {
                host_user_id: host_user,
                profile: None,
                ttl_secs: None,
            },
            now,
        )
        .unwrap();
        DeviceBindingRepository::issue(
            conn,
            scope,
            device,
            &device_key,
            Some(&host_session.token.hash()),
            "production",
            now,
        )
        .unwrap()
    };
    let original_session = bind(&mut conn, started);
    let first_wire = issuer.issue(original_session.token.expose()).await.unwrap();
    let first = SignedDeviceCertificate::decode(&first_wire).unwrap();
    let original = first.payload.claims();
    let verified_before = first
        .verify(
            &public,
            &original.tenant_ref,
            &original.host_ref,
            started.timestamp(),
        )
        .unwrap();
    if let Some((monitor, _)) = &mut standby {
        wait_for_replay(&mut owner, monitor).await;
    }
    assert_eq!(
        status.status(&verified_before).await.unwrap(),
        DeviceCertificateStatus::Valid
    );
    if let Some((monitor, _)) = &mut standby {
        assert!(
            sql_check(
                monitor,
                "SELECT EXISTS (
                SELECT FROM pg_stat_activity
                WHERE application_name = 'mp-cert-status-test-standby'
                  AND state = 'idle' AND query = 'COMMIT'
             ) AS ok",
            ),
            "the caught-up standby served a tenant status transaction, primary {}, standby {}",
            sql_details(
                &mut owner,
                "SELECT concat(pg_current_wal_insert_lsn(), '/', pg_current_wal_flush_lsn()) AS details",
            ),
            sql_details(
                monitor,
                "SELECT concat(pg_last_wal_replay_lsn(), ' ', (
                    SELECT string_agg(concat(state, ': ', query), ' | ')
                    FROM pg_stat_activity WHERE application_name = 'mp-cert-status-test-standby'
                )) AS details",
            ),
        );
    }

    let logged_out = started + Duration::seconds(10);
    clock.set(logged_out);
    assert!(HostSessionRepository::revoke(&mut conn, scope, host_user, clock.now()).unwrap());
    assert_eq!(
        status.status(&verified_before).await.unwrap(),
        DeviceCertificateStatus::Revoked
    );
    let new_session = bind(&mut conn, logged_out);
    assert_eq!(original_session.user_id, new_session.user_id);
    assert_eq!(
        issuer
            .issue(new_session.token.expose())
            .await
            .unwrap_err()
            .code,
        ErrorCode::ServiceUnavailable,
    );
    clock.set(logged_out + Duration::seconds(5));
    assert_eq!(
        status.status(&verified_before).await.unwrap(),
        DeviceCertificateStatus::Revoked
    );
    let fresh_wire = issuer.issue(new_session.token.expose()).await.unwrap();
    let fresh = SignedDeviceCertificate::decode(&fresh_wire).unwrap();
    let fresh_verified = fresh
        .verify(
            &public,
            &original.tenant_ref,
            &original.host_ref,
            clock.now().timestamp(),
        )
        .unwrap();
    assert_eq!(
        status.status(&fresh_verified).await.unwrap(),
        DeviceCertificateStatus::Valid
    );
    if let Some((monitor, _)) = &mut standby {
        pause_replay(monitor).await;
        conn.batch_execute("SET synchronous_commit TO local")
            .unwrap();
    }
    assert!(DeviceKeyRepository::revoke(&mut conn, scope, device, clock.now()).unwrap());
    clock.set(logged_out + Duration::seconds(9));
    assert_eq!(
        status.status(&fresh_verified).await.unwrap(),
        DeviceCertificateStatus::Valid,
        "the cached result remains usable until the five-second boundary",
    );
    clock.set(logged_out + Duration::seconds(10));
    if let Some((_, replica)) = &standby {
        let stale = DeviceCertificateStatusService::new(replica.clone(), clock.clone());
        assert_eq!(
            stale.status(&fresh_verified).await.unwrap(),
            DeviceCertificateStatus::Valid,
            "the paused standby still has the old status",
        );
    }
    assert_eq!(
        status.status(&fresh_verified).await.unwrap(),
        DeviceCertificateStatus::Revoked
    );
    if let Some((monitor, _)) = &mut standby {
        monitor
            .batch_execute("SELECT pg_wal_replay_resume()")
            .unwrap();
    }
    assert_eq!(
        status.status(&fresh_verified).await.unwrap(),
        DeviceCertificateStatus::Revoked
    );
    let metrics = test::init_service(
        App::new()
            .app_data(web::Data::new(SystemMetrics::default()))
            .configure(|cfg| monitoring::configure_with_path(cfg, "/metrics")),
    )
    .await;
    let request = test::TestRequest::get().uri("/metrics").to_request();
    let body = test::call_and_read_body(&metrics, request).await;
    assert!(std::str::from_utf8(&body)
        .unwrap()
        .contains("mp_device_cert_revoked_hits_total 4\n"));
}
