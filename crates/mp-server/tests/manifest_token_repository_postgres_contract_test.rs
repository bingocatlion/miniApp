//! PostgreSQL contracts for manifest credentials (CT-31).
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use chrono::{DateTime, Duration, TimeZone, Utc};
use diesel::{
    connection::SimpleConnection,
    sql_types::{Binary, Text, Timestamptz, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_server::repository::{
    diesel_impl::{manifest_token::ManifestTokenRepository, TenantTx},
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
    (admin, PgConnection::establish(app_url.as_str()).unwrap())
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
