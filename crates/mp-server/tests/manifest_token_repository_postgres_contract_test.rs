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
