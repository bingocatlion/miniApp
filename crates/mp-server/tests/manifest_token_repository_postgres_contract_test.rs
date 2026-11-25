//! PostgreSQL contracts for manifest credentials (CT-31).
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use chrono::{DateTime, Duration, TimeZone, Utc};
use diesel::{
    connection::SimpleConnection,
    sql_types::{Binary, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_server::repository::{
    diesel_impl::{
        manifest_token::{ManifestTokenBinding, ManifestTokenRepository, ManifestTokenStatus},
        TenantTx,
    },
    RepositoryError,
};
use uuid::Uuid;

struct Device {
    tenant: Uuid,
    host: Uuid,
    id: Uuid,
}

/// MF-08 exercises the real credential decorator on the generated manifest route.
#[actix_web::test]
async fn should_accept_manifest_with_mt_only_and_ignore_ts_sign() {
    use actix_web::{test, App, HttpMessage, HttpRequest};
    use mp_contract::{
        server::{mount, Handle},
        DistManifestGet, DistManifestGetRequest,
    };
    use mp_server::{
        db::DbPool,
        errors::JsonApiError,
        middleware::{rate_limit::RateLimitCredential, TenantContext},
        surfaces::{
            credentials::{Credential, WithCredential},
            manifest_token::{ManifestDeviceContext, ManifestTokenVerifier},
            Envelope,
        },
        worker::SystemClock,
    };
    use std::sync::Arc;

    #[derive(Clone, Copy)]
    struct Probe {
        tenant: Uuid,
        host: Uuid,
        device: Uuid,
        digest: [u8; 32],
    }
    impl Handle<DistManifestGet> for Probe {
        type Error = JsonApiError;

        /// Check the trusted credential and tenant context passed to a manifest handler.
        async fn handle(
            &self,
            req: HttpRequest,
            _: Vec<String>,
            _: DistManifestGetRequest,
        ) -> Result<serde_json::Value, Self::Error> {
            let headers = req.extensions();
            let credential = headers.get::<Credential>().unwrap();
            assert_eq!(credential.tenant_id, Some(self.tenant));
            let tenant = headers.get::<TenantContext>().unwrap();
            assert_eq!(tenant.tenant_id, self.tenant);
            assert_eq!(tenant.tenant_domain, "manifest-http.example");
            assert!(!tenant.is_system_admin);
            let device = headers.get::<ManifestDeviceContext>().unwrap();
            assert_eq!(device.host_app_id, self.host);
            assert_eq!(device.device_key_id, self.device);
            assert_eq!(device.device_hash, [0xaa; 32]);
            assert_eq!(device.platform.as_deref(), Some("ios"));
            let rate = headers.get::<RateLimitCredential>().unwrap();
            assert!(rate.identifier == hex::encode(self.digest));
            Ok(serde_json::json!({"verified": true}))
        }
    }

    let (mut admin, url) = fixture_url("manifest_http");
    let device = seed_device(&mut admin, "manifest-http");
    let mut conn = PgConnection::establish(url.as_str()).unwrap();
    let issued = ManifestTokenRepository::issue(
        &mut conn,
        device.tenant,
        device.host,
        device.id,
        Utc::now(),
    )
    .unwrap();
    let pool = DbPool::builder()
        .max_size(2)
        .build(diesel::r2d2::ConnectionManager::new(url.as_str()))
        .unwrap();
    let verifier = Arc::new(ManifestTokenVerifier::new(pool, Arc::new(SystemClock)));
    let probe = Probe {
        tenant: device.tenant,
        host: device.host,
        device: device.id,
        digest: issued.token.hash(),
    };
    let app = test::init_service(App::new().configure(|cfg| {
        mount::<DistManifestGet, _, _>(cfg, WithCredential::new(probe, verifier.clone()), Envelope);
    }))
    .await;

    for suffix in ["", "&ts=bad-time&sign=bad-signature"] {
        let request = test::TestRequest::get()
            .uri(&format!(
                "/v1/dist/apps/test/manifest?mt={}{suffix}",
                issued.token.expose()
            ))
            .to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(response.status().as_u16(), 200);
        let body: serde_json::Value = test::read_body_json(response).await;
        assert_eq!(body["data"]["verified"], true);
    }
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while last_used(&mut admin, issued.token.hash()).is_none() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("verified request records usage asynchronously");
}

/// MF-09 preserves the contract reasons through generated routing and the authentication decorator.
#[actix_web::test]
async fn should_reject_manifest_when_mt_revoked_or_expired() {
    use actix_web::{test, App, HttpRequest};
    use mp_contract::{
        server::{mount, Handle},
        DistManifestGet, DistManifestGetRequest,
    };
    use mp_kernel::ids::{OpaqueToken, TokenPrefix};
    use mp_server::{
        db::DbPool,
        errors::JsonApiError,
        surfaces::{credentials::WithCredential, manifest_token::ManifestTokenVerifier, Envelope},
        worker::Clock,
    };
    use std::sync::Arc;

    struct FixedClock(DateTime<Utc>);
    impl Clock for FixedClock {
        /// Return a fixed instant for exact expiration tests.
        fn now(&self) -> DateTime<Utc> {
            self.0
        }
    }
    #[derive(Clone, Copy)]
    struct Probe;
    impl Handle<DistManifestGet> for Probe {
        type Error = JsonApiError;

        /// An invalid credential must never reach the manifest handler.
        async fn handle(
            &self,
            _: HttpRequest,
            _: Vec<String>,
            _: DistManifestGetRequest,
        ) -> Result<serde_json::Value, Self::Error> {
            panic!("invalid credential reached the manifest handler")
        }
    }

    let (mut admin, url) = fixture_url("manifest_http_errors");
    let mut conn = PgConnection::establish(url.as_str()).unwrap();
    let now = Utc.with_ymd_and_hms(2026, 11, 25, 12, 0, 0).unwrap();
    let owner = seed_device(&mut admin, "manifest-owner");
    let device_revoked = seed_device(&mut admin, "manifest-device-revoked");
    let host_suspended = seed_device(&mut admin, "manifest-host-suspended");
    let mismatched = seed_device(&mut admin, "manifest-host-mismatch");
    let issue = |conn: &mut PgConnection, device: &Device, at| {
        ManifestTokenRepository::issue(conn, device.tenant, device.host, device.id, at)
            .unwrap()
            .token
    };
    let expired = issue(&mut conn, &owner, now - Duration::days(30));
    let revoked = issue(&mut conn, &owner, now);
    let device_token = issue(&mut conn, &device_revoked, now);
    let host_token = issue(&mut conn, &host_suspended, now);
    let mismatch_token = issue(&mut conn, &mismatched, now);
    let unknown = OpaqueToken::generate(TokenPrefix::Manifest).unwrap();
    let wrong_family = OpaqueToken::generate(TokenPrefix::LaunchTicket).unwrap();

    diesel::sql_query("UPDATE mp_dist.manifest_token SET revoked_at = $1 WHERE token_hash = $2")
        .bind::<Timestamptz, _>(now)
        .bind::<Binary, _>(revoked.hash().as_slice())
        .execute(&mut admin)
        .unwrap();
    admin
        .batch_execute(&format!(
            "UPDATE mp_auth.device_key SET state='revoked' WHERE id='{}';
         UPDATE mp_identity.host_app SET state='suspended' WHERE id='{}';",
            device_revoked.id, host_suspended.host
        ))
        .unwrap();
    diesel::sql_query("UPDATE mp_dist.manifest_token SET host_app_id = $1 WHERE token_hash = $2")
        .bind::<SqlUuid, _>(owner.host)
        .bind::<Binary, _>(mismatch_token.hash().as_slice())
        .execute(&mut admin)
        .unwrap();

    let pool = DbPool::builder()
        .max_size(2)
        .build(diesel::r2d2::ConnectionManager::new(url.as_str()))
        .unwrap();
    let verifier = Arc::new(ManifestTokenVerifier::new(pool, Arc::new(FixedClock(now))));
    let app = test::init_service(App::new().configure(|cfg| {
        mount::<DistManifestGet, _, _>(cfg, WithCredential::new(Probe, verifier.clone()), Envelope);
    }))
    .await;
    for (query, status, code, reason) in [
        (String::new(), 401, 3404, Some("invalid")),
        ("?mt=".into(), 401, 3404, Some("invalid")),
        (
            "?mt=mpmt_invalid&ts=123&sign=x".into(),
            401,
            3404,
            Some("invalid"),
        ),
        (
            format!("?mt={}&%6Dt={}", unknown.expose(), revoked.expose()),
            401,
            3404,
            Some("invalid"),
        ),
        (
            format!("?mt={}", wrong_family.expose()),
            401,
            3404,
            Some("invalid"),
        ),
        (
            format!("?mt={}", unknown.expose()),
            401,
            3404,
            Some("invalid"),
        ),
        (
            format!("?mt={}", expired.expose()),
            401,
            3404,
            Some("expired"),
        ),
        (
            format!("?mt={}", revoked.expose()),
            401,
            3404,
            Some("revoked"),
        ),
        (
            format!("?mt={}", device_token.expose()),
            401,
            3404,
            Some("device_revoked"),
        ),
        (
            format!("?mt={}", mismatch_token.expose()),
            401,
            3404,
            Some("host_mismatch"),
        ),
        (format!("?mt={}", host_token.expose()), 403, 3403, None),
    ] {
        let request = test::TestRequest::get()
            .uri(&format!("/v1/dist/apps/test/manifest{query}"))
            .to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(response.status().as_u16(), status);
        let body: serde_json::Value = test::read_body_json(response).await;
        assert_eq!(body["code"], code);
        assert_eq!(body["details"]["reason"].as_str(), reason);
    }
    for token in [expired, revoked, device_token, mismatch_token, host_token] {
        assert_eq!(last_used(&mut admin, token.hash()), None);
    }
}

/// Prepare a real login that inherits only the distribution application role.
fn fixture(label: &str) -> (PgConnection, PgConnection) {
    let (admin, app_url) = fixture_url(label);
    (admin, PgConnection::establish(app_url.as_str()).unwrap())
}

/// Supply the restricted login URL for contracts requiring multiple SQL connections.
fn fixture_url(label: &str) -> (PgConnection, reqwest::Url) {
    let url = pg_test_db::fresh_database_url(label);
    let mut admin = PgConnection::establish(&url).unwrap();
    let role = format!("manifest_contract_{}", Uuid::new_v4().simple());
    admin
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS; GRANT mp_dist_app TO {role}"
        ))
        .unwrap();
    let mut app_url = reqwest::Url::parse(&url).unwrap();
    app_url.set_username(&role).unwrap();
    app_url.set_password(None).unwrap();
    (admin, app_url)
}

/// Add a host and an active device in a new tenant.
fn seed_device(admin: &mut PgConnection, label: &str) -> Device {
    let device = Device {
        tenant: Uuid::new_v4(),
        host: Uuid::new_v4(),
        id: Uuid::new_v4(),
    };
    let Device { tenant, host, id } = device;
    admin
        .batch_execute(&format!(
            "INSERT INTO public.tenants(id,name,domain) VALUES ('{tenant}','{label}','{label}.example');
             INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms)
             VALUES ('{host}','{tenant}','{label}','{label}',ARRAY['ios']);
             INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key,platform)
             VALUES ('{id}','{tenant}','{host}',decode(repeat('a',64),'hex'),decode(repeat('b',64),'hex'),'ios');"
        ))
        .unwrap();
    device
}

/// Add a second device to an existing host without crossing its tenant boundary.
fn seed_peer(admin: &mut PgConnection, device: &Device) -> Uuid {
    let id = Uuid::new_v4();
    admin.batch_execute(&format!(
        "INSERT INTO mp_auth.device_key (id, tenant_id, host_app_id, device_hash, public_key, platform)
         VALUES ('{id}', '{}', '{}', decode(repeat('c',64),'hex'), decode(repeat('d',64),'hex'), 'ios')",
        device.tenant, device.host
    )).unwrap();
    id
}

#[derive(QueryableByName)]
struct StoredToken {
    #[diesel(sql_type = Binary)]
    token_hash: Vec<u8>,
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    host_app_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    device_key_id: Uuid,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
    #[diesel(sql_type = Timestamptz)]
    expires_at: DateTime<Utc>,
    #[diesel(sql_type = Text)]
    serialized: String,
}

#[derive(QueryableByName)]
struct TokenTimes {
    #[diesel(sql_type = Timestamptz)]
    expires_at: DateTime<Utc>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    revoked_at: Option<DateTime<Utc>>,
}

/// Read the exact stored usage timestamp without going through the write guarded by the test.
fn last_used(conn: &mut PgConnection, digest: [u8; 32]) -> Option<DateTime<Utc>> {
    #[derive(QueryableByName)]
    struct Usage {
        #[diesel(sql_type = Nullable<Timestamptz>)]
        last_used_at: Option<DateTime<Utc>>,
    }
    diesel::sql_query("SELECT last_used_at FROM mp_dist.manifest_token WHERE token_hash = $1")
        .bind::<Binary, _>(digest.as_slice())
        .get_result::<Usage>(conn)
        .unwrap()
        .last_used_at
}

/// Separate serving connections share the same one-minute usage floor and respect expiry.
#[test]
fn should_write_manifest_usage_at_most_once_per_minute() {
    let (mut admin, url) = fixture_url("manifest_usage");
    let mut first = PgConnection::establish(url.as_str()).unwrap();
    let mut second = PgConnection::establish(url.as_str()).unwrap();
    let device = seed_device(&mut admin, "usage-token");
    let now = Utc.with_ymd_and_hms(2026, 11, 25, 12, 0, 0).unwrap();
    let issued =
        ManifestTokenRepository::issue(&mut first, device.tenant, device.host, device.id, now)
            .unwrap();
    let digest = issued.token.hash();
    ManifestTokenRepository::mark_used(&mut second, Uuid::new_v4(), &digest, now).unwrap();
    assert_eq!(last_used(&mut admin, digest), None);
    ManifestTokenRepository::mark_used(&mut first, device.tenant, &digest, now).unwrap();
    ManifestTokenRepository::mark_used(
        &mut second,
        device.tenant,
        &digest,
        now + Duration::seconds(59),
    )
    .unwrap();
    assert_eq!(last_used(&mut admin, digest), Some(now));
    let second_write = now + Duration::seconds(60);
    ManifestTokenRepository::mark_used(&mut second, device.tenant, &digest, second_write).unwrap();
    ManifestTokenRepository::mark_used(&mut first, device.tenant, &digest, issued.expires_at)
        .unwrap();
    assert_eq!(last_used(&mut admin, digest), Some(second_write));
}

/// Read persisted timestamps independently of the token repository.
fn token_times(conn: &mut PgConnection, digest: [u8; 32]) -> TokenTimes {
    diesel::sql_query(
        "SELECT expires_at, revoked_at FROM mp_dist.manifest_token WHERE token_hash = $1",
    )
    .bind::<Binary, _>(digest.as_slice())
    .get_result(conn)
    .unwrap()
}

/// Rotation preserves a shorter expiry, caps overlap at seven days, and retains issue order.
#[test]
fn should_rotate_with_exact_overlap_and_revoke_the_oldest() {
    let (mut admin, mut app) = fixture("manifest_rotate");
    let device = seed_device(&mut admin, "rotate-token");
    let now = Utc.with_ymd_and_hms(2026, 3, 7, 12, 0, 0).unwrap();
    app.batch_execute("SET TIME ZONE 'America/New_York'")
        .unwrap();
    let first = ManifestTokenRepository::issue(
        &mut app,
        device.tenant,
        device.host,
        device.id,
        now - Duration::days(25),
    )
    .unwrap()
    .token
    .hash();

    let rotate = |conn: &mut PgConnection| {
        ManifestTokenRepository::rotate(conn, device.tenant, device.host, device.id, now).unwrap()
    };
    let rolled_back = TenantTx::run(&mut app, device.tenant, |conn| {
        rotate(conn);
        Err::<(), _>(RepositoryError::Internal("rotation cancelled".into()))
    });
    assert!(matches!(rolled_back, Err(RepositoryError::Internal(_))));
    let second = rotate(&mut app);
    let first_still_valid = token_times(&mut admin, first);
    assert_eq!(first_still_valid.expires_at, now + Duration::days(5));
    assert_eq!(first_still_valid.revoked_at, None);
    assert_eq!(second.expires_at, now + Duration::days(30));

    let third = rotate(&mut app);
    assert_eq!(token_times(&mut admin, first).revoked_at, Some(now));
    let overlap = token_times(&mut admin, second.token.hash());
    assert_eq!(overlap.expires_at, now + Duration::days(7));
    assert_eq!(overlap.revoked_at, None);

    let fourth = rotate(&mut app);
    assert_eq!(
        token_times(&mut admin, second.token.hash()).revoked_at,
        Some(now)
    );
    assert_eq!(token_times(&mut admin, third.token.hash()).revoked_at, None);
    assert_eq!(
        token_times(&mut admin, fourth.token.hash()).revoked_at,
        None
    );
    assert_eq!(
        token_times(&mut admin, fourth.token.hash()).expires_at,
        now + Duration::days(30)
    );
}

/// A second SQL connection cannot rotate while the first holds the device lock.
#[test]
fn should_serialize_rotation_and_keep_the_newest_legacy_token() {
    let (mut admin, url) = fixture_url("manifest_rotation_concurrency");
    let mut first_connection = PgConnection::establish(url.as_str()).unwrap();
    let mut second_connection = PgConnection::establish(url.as_str()).unwrap();
    second_connection
        .batch_execute("SET lock_timeout = '100ms'")
        .unwrap();
    let device = seed_device(&mut admin, "same-time-rotation");
    let now = Utc.with_ymd_and_hms(2026, 11, 25, 12, 0, 0).unwrap();
    let mut legacy = Vec::new();
    for days in [2, 1] {
        let issued = ManifestTokenRepository::issue(
            &mut first_connection,
            device.tenant,
            device.host,
            device.id,
            now - Duration::days(days),
        )
        .unwrap();
        legacy.push(issued.token.hash());
    }
    admin
        .batch_execute("UPDATE mp_dist.manifest_token SET issue_order = NULL")
        .unwrap();
    let rotate = |conn: &mut PgConnection| {
        ManifestTokenRepository::rotate(conn, device.tenant, device.host, device.id, now)
    };
    let first = TenantTx::run(&mut first_connection, device.tenant, |conn| {
        let first = rotate(conn)?;
        let blocked = rotate(&mut second_connection).unwrap_err();
        assert!(blocked.to_string().contains("lock timeout"));
        Ok(first)
    })
    .unwrap();
    assert_eq!(token_times(&mut admin, legacy[0]).revoked_at, Some(now));
    assert_eq!(token_times(&mut admin, legacy[1]).revoked_at, None);
    let second = rotate(&mut second_connection).unwrap();
    assert_eq!(token_times(&mut admin, legacy[1]).revoked_at, Some(now));
    assert_eq!(token_times(&mut admin, first.token.hash()).revoked_at, None);
    assert_eq!(
        token_times(&mut admin, second.token.hash()).revoked_at,
        None
    );
}

/// A stopped host is rejected immediately, and durable revocation covers only its credentials.
#[test]
fn should_resolve_expiry_and_cascade_revocation_from_a_suspended_host() {
    let (mut admin, mut app) = fixture("manifest_host_revoke");
    let own = seed_device(&mut admin, "revoke-own");
    let other = seed_device(&mut admin, "revoke-other");
    let peer = seed_peer(&mut admin, &own);
    let now = Utc.with_ymd_and_hms(2026, 11, 25, 12, 0, 0).unwrap();
    let issue = |conn: &mut PgConnection, tenant, host, device| {
        ManifestTokenRepository::issue(conn, tenant, host, device, now)
            .unwrap()
            .token
            .hash()
    };
    let own_digest = issue(&mut app, own.tenant, own.host, own.id);
    let peer_digest = issue(&mut app, own.tenant, own.host, peer);
    let other_digest = issue(&mut app, other.tenant, other.host, other.id);
    let lookup = |conn: &mut PgConnection, digest: &[u8; 32], at| {
        ManifestTokenRepository::lookup(conn, digest, at).unwrap()
    };
    let expires_at = now + Duration::days(30);
    assert_eq!(
        lookup(
            &mut app,
            &own_digest,
            expires_at - Duration::microseconds(1)
        ),
        ManifestTokenStatus::Active(ManifestTokenBinding {
            tenant_id: own.tenant,
            host_app_id: own.host,
            device_key_id: own.id,
            expires_at,
        })
    );
    assert_eq!(
        lookup(&mut app, &own_digest, expires_at),
        ManifestTokenStatus::Expired
    );
    assert_eq!(
        lookup(&mut app, &[0; 32], now),
        ManifestTokenStatus::Missing
    );

    TenantTx::run(&mut admin, own.tenant, |conn| {
        conn.batch_execute("SET LOCAL ROLE mp_identity_app")?;
        diesel::sql_query(
            "UPDATE mp_identity.host_app SET state = 'suspended' WHERE tenant_id = $1 AND id = $2",
        )
        .bind::<SqlUuid, _>(own.tenant)
        .bind::<SqlUuid, _>(own.host)
        .execute(conn)?;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        lookup(&mut app, &own_digest, now),
        ManifestTokenStatus::HostSuspended
    );
    assert_eq!(
        ManifestTokenRepository::revoke_for_host(&mut app, other.tenant, own.host, now).unwrap(),
        0
    );
    assert_eq!(
        ManifestTokenRepository::revoke_for_host(&mut app, own.tenant, own.host, now).unwrap(),
        2
    );
    assert_eq!(
        ManifestTokenRepository::revoke_for_host(
            &mut app,
            own.tenant,
            own.host,
            now + Duration::seconds(1)
        )
        .unwrap(),
        0
    );
    for digest in [own_digest, peer_digest] {
        assert_eq!(lookup(&mut app, &digest, now), ManifestTokenStatus::Revoked);
        assert_eq!(token_times(&mut admin, digest).revoked_at, Some(now));
    }
    assert!(matches!(
        lookup(&mut app, &other_digest, now),
        ManifestTokenStatus::Active(_)
    ));
}

/// Device revocation leaves the host's other devices intact and rejects inconsistent legacy rows.
#[test]
fn should_revoke_only_one_device_and_reject_mismatched_bindings() {
    let (mut admin, mut app) = fixture("manifest_device_revoke");
    let own = seed_device(&mut admin, "device-revoke");
    let other = seed_device(&mut admin, "device-other");
    let peer = seed_peer(&mut admin, &own);
    let now = Utc.with_ymd_and_hms(2026, 11, 25, 12, 0, 0).unwrap();
    let issue = |conn: &mut PgConnection, id| {
        ManifestTokenRepository::issue(conn, own.tenant, own.host, id, now)
            .unwrap()
            .token
            .hash()
    };
    let own_digest = issue(&mut app, own.id);
    let peer_digest = issue(&mut app, peer);
    admin
        .batch_execute(&format!(
            "UPDATE mp_auth.device_key SET state='revoked' WHERE id='{}'",
            own.id
        ))
        .unwrap();
    assert_eq!(
        ManifestTokenRepository::lookup(&mut app, &own_digest, now).unwrap(),
        ManifestTokenStatus::DeviceRevoked
    );
    assert_eq!(
        ManifestTokenRepository::revoke_for_device(&mut app, own.tenant, other.host, own.id, now)
            .unwrap(),
        0
    );
    assert_eq!(
        ManifestTokenRepository::revoke_for_device(&mut app, own.tenant, own.host, own.id, now)
            .unwrap(),
        1
    );
    assert_eq!(
        ManifestTokenRepository::lookup(&mut app, &own_digest, now).unwrap(),
        ManifestTokenStatus::Revoked
    );
    assert!(matches!(
        ManifestTokenRepository::lookup(&mut app, &peer_digest, now).unwrap(),
        ManifestTokenStatus::Active(_)
    ));

    diesel::sql_query("UPDATE mp_dist.manifest_token SET host_app_id = $1 WHERE token_hash = $2")
        .bind::<SqlUuid, _>(other.host)
        .bind::<Binary, _>(peer_digest.as_slice())
        .execute(&mut admin)
        .unwrap();
    assert_eq!(
        ManifestTokenRepository::lookup(&mut app, &peer_digest, now).unwrap(),
        ManifestTokenStatus::HostMismatch
    );
}

/// Verify exact expiry, digest-only persistence and composition with device registration.
#[test]
fn should_issue_and_persist_only_the_digest_in_the_callers_transaction() {
    let (mut admin, mut app) = fixture("manifest_issue");
    let device = seed_device(&mut admin, "issue-token");
    let now = Utc.with_ymd_and_hms(2026, 3, 7, 12, 0, 0).unwrap();
    app.batch_execute("SET TIME ZONE 'America/New_York'")
        .unwrap();

    let rolled_back = TenantTx::run(&mut app, device.tenant, |conn| {
        ManifestTokenRepository::issue(conn, device.tenant, device.host, device.id, now)?;
        Err::<(), _>(RepositoryError::Internal(
            "device registration rejected".into(),
        ))
    });
    assert!(matches!(rolled_back, Err(RepositoryError::Internal(_))));
    let issued =
        ManifestTokenRepository::issue(&mut app, device.tenant, device.host, device.id, now)
            .unwrap();
    assert!(issued.token.expose().starts_with("mpmt_"));
    assert_eq!(issued.expires_at, now + Duration::days(30));

    let rows = diesel::sql_query(
        "SELECT m.*, to_jsonb(m)::text AS serialized FROM mp_dist.manifest_token AS m",
    )
    .load::<StoredToken>(&mut admin)
    .unwrap();
    let [stored] = rows.as_slice() else {
        panic!("only the committed token should exist")
    };
    assert!(stored.token_hash == issued.token.hash());
    assert_eq!(stored.tenant_id, device.tenant);
    assert_eq!(stored.host_app_id, device.host);
    assert_eq!(stored.device_key_id, device.id);
    assert_eq!(stored.created_at, now);
    assert_eq!(stored.expires_at, issued.expires_at);
    assert!(!stored.serialized.contains(issued.token.expose()));
}

/// A caller may only issue for an active device on an active host in the pinned tenant.
#[test]
fn should_reject_mismatched_or_inactive_bindings() {
    let (mut admin, mut app) = fixture("manifest_scope");
    let own = seed_device(&mut admin, "scope-own");
    let other = seed_device(&mut admin, "scope-other");
    let sibling_host = Uuid::new_v4();
    admin
        .batch_execute(&format!(
            "INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms)
             VALUES ('{sibling_host}','{}','sibling','sibling',ARRAY['ios']);",
            own.tenant
        ))
        .unwrap();
    let now = Utc.with_ymd_and_hms(2026, 11, 25, 12, 0, 0).unwrap();

    for (tenant, host, device) in [
        (own.tenant, sibling_host, own.id),
        (own.tenant, own.host, other.id),
        (own.tenant, other.host, other.id),
        (other.tenant, own.host, own.id),
        (own.tenant, own.host, Uuid::new_v4()),
    ] {
        assert!(matches!(
            ManifestTokenRepository::issue(&mut app, tenant, host, device, now),
            Err(RepositoryError::NotFound(_))
        ));
    }
    for (sql, device) in [
        (
            format!(
                "UPDATE mp_auth.device_key SET state='revoked' WHERE id='{}'",
                own.id
            ),
            own,
        ),
        (
            format!(
                "UPDATE mp_identity.host_app SET state='suspended' WHERE id='{}'",
                other.host
            ),
            other,
        ),
    ] {
        admin.batch_execute(&sql).unwrap();
        assert!(matches!(
            ManifestTokenRepository::issue(&mut app, device.tenant, device.host, device.id, now),
            Err(RepositoryError::NotFound(_))
        ));
    }

    let rows = diesel::sql_query(
        "SELECT m.*, to_jsonb(m)::text AS serialized FROM mp_dist.manifest_token AS m",
    )
    .load::<StoredToken>(&mut admin)
    .unwrap();
    assert!(rows.is_empty());
}

/// Row locks keep revocation and key replacement from passing an in-flight issuance.
#[test]
fn should_hold_host_and_device_locks_until_the_outer_commit() {
    let (mut admin, mut app) = fixture("manifest_lock");
    let device = seed_device(&mut admin, "lock-token");
    let now = Utc.with_ymd_and_hms(2026, 11, 25, 12, 0, 0).unwrap();
    let suspend = format!(
        "UPDATE mp_identity.host_app SET state='suspended' WHERE id='{}'",
        device.host
    );
    let revoke = format!(
        "UPDATE mp_auth.device_key SET state='revoked' WHERE id='{}'",
        device.id
    );
    admin.batch_execute("SET lock_timeout = '100ms'").unwrap();

    TenantTx::run(&mut app, device.tenant, |conn| {
        ManifestTokenRepository::issue(conn, device.tenant, device.host, device.id, now)?;
        for sql in [&suspend, &revoke] {
            let error = admin.batch_execute(sql).unwrap_err();
            assert!(error.to_string().contains("lock timeout"), "{error}");
        }
        Ok(())
    })
    .unwrap();
    admin.batch_execute(&suspend).unwrap();
    admin.batch_execute(&revoke).unwrap();

    // Direct SQL with the runtime login must still present an explicit tenant scope.
    let result = diesel::sql_query(
        "SELECT mp_dist.issue_manifest_token($1, $2, $3, decode(repeat('c',64),'hex'), $4)",
    )
    .bind::<SqlUuid, _>(device.tenant)
    .bind::<SqlUuid, _>(device.host)
    .bind::<SqlUuid, _>(device.id)
    .bind::<Timestamptz, _>(now)
    .execute(&mut app);
    let error = result.unwrap_err();
    assert!(error.to_string().contains("requires the current tenant"));
}
