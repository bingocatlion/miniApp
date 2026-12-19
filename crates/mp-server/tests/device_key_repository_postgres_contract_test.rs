//! PostgreSQL contracts for platform device identity (CT-18).
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::sync::Barrier;

use chrono::{Duration, TimeZone, Utc};
use diesel::{
    connection::SimpleConnection,
    sql_types::{Bool, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_server::repository::{
    diesel_impl::{
        device_key::{DeviceKeyRepository, DeviceRegistration, DeviceScope},
        device_session::{DeviceSessionProof, DeviceSessionRepository},
        manifest_token::{ManifestTokenRepository, ManifestTokenStatus},
    },
    RepositoryError,
};
use uuid::Uuid;

#[derive(QueryableByName)]
struct Check {
    #[diesel(sql_type = Bool)]
    ok: bool,
}

/// Verifies the authoritative state across the device and all four credential stores.
fn assert_revocation_state(conn: &mut PgConnection, device: Uuid, revoked: bool) {
    let row = diesel::sql_query(
        "SELECT (d.state = 'revoked') = $2 AND (f.state = 'revoked') = $2
              AND (a.revoked_at IS NOT NULL) = $2 AND (s.revoked_at IS NOT NULL) = $2
              AND (m.revoked_at IS NOT NULL) = $2 AS ok
         FROM mp_auth.device_key d
         JOIN mp_auth.refresh_family f ON f.device_key_id = d.id AND f.tenant_id = d.tenant_id
         JOIN mp_auth.access_token a ON a.refresh_family_id = f.id AND a.tenant_id = d.tenant_id
         JOIN mp_auth.device_session s ON s.device_key_id = d.id AND s.tenant_id = d.tenant_id
         JOIN mp_dist.manifest_token m ON m.device_key_id = d.id AND m.tenant_id = d.tenant_id
         WHERE d.id = $1",
    )
    .bind::<SqlUuid, _>(device)
    .bind::<Bool, _>(revoked)
    .get_result::<Check>(conn)
    .unwrap();
    assert!(row.ok);
}

/// Proves scoped R4 revocation, rollback and idempotency against real credential rows.
#[test]
fn should_cascade_device_revocation_and_commit_only_one_job() {
    let url = pg_test_db::fresh_database_url("platform_device_revoke");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant_id = Uuid::now_v7();
    let host_app_id = Uuid::now_v7();
    let device = Uuid::now_v7();
    let sibling = Uuid::now_v7();
    owner.batch_execute(&format!(
        "INSERT INTO public.tenants (id,name,domain) VALUES ('{tenant_id}','R4','device-revoke.example');
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms)
           VALUES ('{host_app_id}','{tenant_id}','r4-device-host','R4',ARRAY['web']);
         INSERT INTO mp_auth.device_key (id,tenant_id,host_app_id,device_hash,public_key) VALUES
           ('{device}','{tenant_id}','{host_app_id}',decode(repeat('01',32),'hex'),decode(repeat('a1',32),'hex')),
           ('{sibling}','{tenant_id}','{host_app_id}',decode(repeat('02',32),'hex'),decode(repeat('a2',32),'hex'));"
    )).unwrap();
    for (id, fixture_byte) in [(device, "51"), (sibling, "52")] {
        let family = Uuid::now_v7();
        owner.batch_execute(&format!(
            "INSERT INTO mp_auth.refresh_family (id,tenant_id,client_id,device_key_id,absolute_expires_at)
               VALUES ('{family}','{tenant_id}','fixture-client','{id}',now()+interval '30 days');
             INSERT INTO mp_auth.access_token (token_hash,tenant_id,kind,client_id,scopes,refresh_family_id,expires_at)
               VALUES (decode(repeat('{fixture_byte}',32),'hex'),'{tenant_id}','user','fixture-client',ARRAY['im.session'],
                       '{family}',now()+interval '1 hour');
             INSERT INTO mp_auth.device_session (token_hash,tenant_id,device_key_id,expires_at)
               VALUES (decode(repeat('{fixture_byte}',32),'hex'),'{tenant_id}','{id}',now()+interval '24 hours');
             INSERT INTO mp_dist.manifest_token (token_hash,tenant_id,host_app_id,device_key_id,expires_at)
               VALUES (decode(repeat('{fixture_byte}',32),'hex'),'{tenant_id}','{host_app_id}','{id}',now()+interval '30 days');"
        )).unwrap();
    }
    let mut conn = PgConnection::establish(&url).unwrap();
    conn.batch_execute("SET ROLE mp_auth_app").unwrap();
    let scope = DeviceScope {
        tenant_id,
        host_app_id,
    };
    let now = Utc::now();
    let foreign_host = DeviceScope {
        host_app_id: Uuid::now_v7(),
        ..scope
    };
    assert!(!DeviceKeyRepository::revoke(&mut conn, foreign_host, device, now).unwrap());
    let rollback = conn.transaction::<(), RepositoryError, _>(|conn| {
        assert!(DeviceKeyRepository::revoke(conn, scope, device, now)?);
        Err(RepositoryError::Validation("fixture outer rollback".into()))
    });
    assert!(matches!(rollback, Err(RepositoryError::Validation(_))));
    assert_revocation_state(&mut owner, device, false);
    assert!(
        diesel::sql_query("SELECT count(*) = 0 AS ok FROM mp_auth.revocation_job")
            .get_result::<Check>(&mut owner)
            .unwrap()
            .ok
    );

    assert!(DeviceKeyRepository::revoke(&mut conn, scope, device, now).unwrap());
    assert!(!DeviceKeyRepository::revoke(&mut conn, scope, device, now).unwrap());
    let unscoped = conn.batch_execute(&format!(
        "SELECT mp_auth.revoke_device_manifest_credentials('{tenant_id}', '{host_app_id}', '{device}', now())"
    )).unwrap_err();
    assert!(unscoped
        .to_string()
        .contains("device manifest revocation scope mismatch"));
    assert_revocation_state(&mut owner, device, true);
    assert_revocation_state(&mut owner, sibling, false);
    let job = diesel::sql_query(
        "SELECT count(*) = 1 AND bool_and(state = 'done' AND done_at IS NOT NULL AND reason = 'device_revoked'
                                         AND scope->>'device_key_id' = $1::uuid::text) AS ok
         FROM mp_auth.revocation_job",
    ).bind::<SqlUuid, _>(device).get_result::<Check>(&mut owner).unwrap();
    assert!(job.ok);
}

/// Verifies that only the authenticated scope can register a device and refresh its metadata.
#[test]
fn should_register_one_active_device_per_host_and_preserve_its_public_key() {
    let url = pg_test_db::fresh_database_url("platform_device_key");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let other = Uuid::now_v7();
    let host = Uuid::now_v7();
    let other_host = Uuid::now_v7();
    owner.batch_execute(&format!(
        "INSERT INTO public.tenants (id,name,domain) VALUES
           ('{tenant}','First','device-key-first.example'), ('{other}','Second','device-key-second.example');
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms) VALUES
           ('{host}','{tenant}','first-device-host','First',ARRAY['web']),
           ('{other_host}','{other}','second-device-host','Second',ARRAY['web']);"
    )).unwrap();
    let mut conn = PgConnection::establish(&url).unwrap();
    conn.batch_execute("SET ROLE mp_auth_app").unwrap();
    let now = Utc.timestamp_micros(Utc::now().timestamp_micros()).unwrap();
    let write = |conn: &mut PgConnection, tenant_id, host_app_id, hash, key, sdk_version, time| {
        DeviceKeyRepository::register(
            conn,
            DeviceScope {
                tenant_id,
                host_app_id,
            },
            DeviceRegistration {
                device_hash: hash,
                public_key: key,
                platform: "web",
                sdk_version,
            },
            time,
        )
    };
    let barrier = Barrier::new(4);
    let ids = std::thread::scope(|scope| {
        let attempts = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let mut conn = PgConnection::establish(&url).unwrap();
                    conn.batch_execute("SET ROLE mp_auth_app").unwrap();
                    barrier.wait();
                    write(&mut conn, tenant, host, &[1; 32], &[2; 32], "1.0", now).unwrap()
                })
            })
            .collect::<Vec<_>>();
        attempts
            .into_iter()
            .map(|attempt| attempt.join().unwrap())
            .collect::<Vec<_>>()
    });
    let id = ids[0];
    assert!(ids.iter().all(|registered| *registered == id));
    let refreshed_at = now + Duration::seconds(1);
    assert_eq!(
        write(
            &mut conn,
            tenant,
            host,
            &[1; 32],
            &[2; 32],
            "1.1",
            refreshed_at
        )
        .unwrap(),
        id
    );
    assert!(matches!(
        write(
            &mut conn,
            tenant,
            host,
            &[1; 32],
            &[3; 32],
            "2.0",
            refreshed_at
        ),
        Err(RepositoryError::AlreadyExists(_))
    ));
    assert!(matches!(
        write(&mut conn, tenant, other_host, &[4; 32], &[2; 32], "1.0", now),
        Err(RepositoryError::NotFound(_))
    ));
    let foreign_id = write(&mut conn, other, other_host, &[1; 32], &[2; 32], "1.0", now).unwrap();
    assert_ne!(id, foreign_id);
    assert_eq!(
        write(&mut conn, tenant, host, &[1; 32], &[2; 32], "older", now).unwrap(),
        id
    );
    let visible_without_scope =
        diesel::sql_query("SELECT count(*) = 0 AS ok FROM mp_auth.device_key")
            .get_result::<Check>(&mut conn)
            .unwrap();
    assert!(visible_without_scope.ok);
    let row_check = diesel::sql_query(format!(
        "SELECT (SELECT count(*) FROM mp_auth.device_key) = 2 AND EXISTS (
           SELECT 1 FROM mp_auth.device_key WHERE id = '{id}' AND sdk_version = '1.1'
             AND last_seen_at = '{refreshed_at}'::timestamptz AND public_key = decode(repeat('02',32),'hex')
         ) AS ok"
    )).get_result::<Check>(&mut owner).unwrap();
    assert!(row_check.ok);
}

/// The first token, same-key registration and replacement are all scoped to the signed host.
#[test]
fn should_register_issue_and_replace_a_device_key_atomically() {
    let url = pg_test_db::fresh_database_url("platform_device_registration");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant_id = Uuid::now_v7();
    let host_app_id = Uuid::now_v7();
    let user_id = Uuid::now_v7();
    owner
        .batch_execute(&format!(
            "INSERT INTO public.tenants (id,name,domain)
               VALUES ('{tenant_id}','Register','device-registration.example');
             INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms)
               VALUES ('{host_app_id}','{tenant_id}','register-device-host','Register',ARRAY['web']);
             INSERT INTO mp_auth.mp_user (id,tenant_id,user_ref,source)
               VALUES ('{user_id}','{tenant_id}','device-registration-user','native');"
        ))
        .unwrap();
    let mut conn = PgConnection::establish(&url).unwrap();
    conn.batch_execute("SET ROLE mp_auth_app").unwrap();
    let scope = DeviceScope {
        tenant_id,
        host_app_id,
    };
    let now = Utc.timestamp_micros(Utc::now().timestamp_micros()).unwrap();
    let original_key = [0xa1; 32];
    let replacement_key = [0xa2; 32];
    let register = |conn: &mut PgConnection, public_key, now| {
        DeviceKeyRepository::register_and_issue(
            conn,
            scope,
            DeviceRegistration {
                device_hash: &[0x34; 32],
                public_key,
                platform: "web",
                sdk_version: "1.2",
            },
            now,
        )
    };
    let first = register(&mut conn, &original_key, now).unwrap();
    let id = first.device_key_id;
    assert_eq!(first.manifest.expires_at, now + Duration::days(30));
    assert!(first.manifest.token.expose().starts_with("mpmt_"));
    owner
        .batch_execute(&format!(
            "UPDATE mp_auth.device_key SET user_id = '{user_id}' WHERE id = '{id}'"
        ))
        .unwrap();
    let old_session = DeviceSessionRepository::issue(
        &mut conn,
        scope,
        DeviceSessionProof {
            device_key_id: id,
            public_key: &original_key,
            host_session_id: None,
            host_key_environment: "production",
        },
        now,
    )
    .unwrap();
    let later = now + Duration::seconds(2);
    let same = register(&mut conn, &original_key, later).unwrap();
    assert_eq!(same.device_key_id, id);
    assert_eq!(
        DeviceSessionRepository::lookup(&mut conn, old_session.token.expose(), later)
            .unwrap()
            .unwrap()
            .user_id,
        Some(user_id)
    );
    let rollback = conn.transaction::<(), RepositoryError, _>(|conn| {
        let changed = register(conn, &replacement_key, later)?;
        assert_eq!(changed.device_key_id, id);
        Err(RepositoryError::Validation("fixture outer rollback".into()))
    });
    assert!(matches!(rollback, Err(RepositoryError::Validation(_))));
    assert!(
        DeviceSessionRepository::lookup(&mut conn, old_session.token.expose(), later)
            .unwrap()
            .is_some()
    );
    let first_digest = first.manifest.token.hash();
    let same_digest = same.manifest.token.hash();
    assert!(matches!(
        ManifestTokenRepository::lookup(&mut owner, &first_digest, later).unwrap(),
        ManifestTokenStatus::Active(_)
    ));

    let changed = register(&mut conn, &replacement_key, later).unwrap();
    assert_eq!(changed.device_key_id, id);
    assert_eq!(changed.manifest.expires_at, later + Duration::days(30));
    assert!(
        DeviceSessionRepository::lookup(&mut conn, old_session.token.expose(), later)
            .unwrap()
            .is_none()
    );
    for digest in [first_digest, same_digest] {
        assert_eq!(
            ManifestTokenRepository::lookup(&mut owner, &digest, later).unwrap(),
            ManifestTokenStatus::Revoked
        );
    }
    assert!(matches!(
        ManifestTokenRepository::lookup(&mut owner, &changed.manifest.token.hash(), later).unwrap(),
        ManifestTokenStatus::Active(binding) if binding.device_key_id == id
    ));
    let state = diesel::sql_query(format!(
        "SELECT (SELECT count(*) FROM mp_auth.device_key) = 1
           AND (SELECT count(*) FROM mp_dist.manifest_token) = 3
           AND (SELECT count(*) FROM mp_auth.revocation_job) = 1
           AND EXISTS (SELECT 1 FROM mp_auth.device_key WHERE id = '{id}' AND user_id IS NULL
                       AND state = 'active' AND public_key = decode(repeat('a2',32),'hex')) AS ok",
    ))
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(state.ok);
}
