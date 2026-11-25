//! CT-07 PostgreSQL contracts for host apps, keys and administrators.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

#[macro_use]
#[path = "support/tenant_rls_cases.rs"]
mod tenant_rls_cases;

use diesel::{connection::SimpleConnection, Connection, PgConnection};
use mp_server::repository::{
    diesel_impl::host_app::DieselHostAppRepository, HostAppRepository, NewHostApp,
};
use serde_json::json;
use uuid::Uuid;

const TENANT_A: Uuid = Uuid::from_u128(0x4_1001);
const TENANT_B: Uuid = Uuid::from_u128(0x4_1002);
const HOST_REF: &str = "fixture-host";

/// Prepare a migrated database and a non-owner login that inherits only the requested role.
fn database(label: &str, membership: &str) -> (PgConnection, PgConnection) {
    let connection = pg_test_db::fresh_database_url(label);
    let mut admin = PgConnection::establish(&connection).unwrap();
    let role = format!("host_repo_{}", Uuid::new_v4().simple());
    admin
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS; GRANT {membership} TO {role};
             INSERT INTO public.tenants(id, name, domain, state) VALUES
              ('{TENANT_A}', 'Host tenant A', 'host-a.test', 'active'),
              ('{TENANT_B}', 'Host tenant B', 'host-b.test', 'active')"
        ))
        .unwrap();
    let mut url = reqwest::Url::parse(&connection).unwrap();
    url.set_username(&role).unwrap();
    url.set_password(None).unwrap();
    (admin, PgConnection::establish(url.as_str()).unwrap())
}

/// Known base values for a new repository row.
fn new_host() -> NewHostApp {
    NewHostApp {
        host_ref: HOST_REF.into(),
        name: "Host fixture".into(),
        platforms: vec!["android".into(), "ios".into()],
        bundle_ids: json!({"ios": "test.fixture"}),
        user_source: "host".into(),
    }
}

/// Create and resolve a public host reference under the owner's real application role.
#[test]
fn should_create_and_find_a_host_only_in_its_tenant() {
    let (_admin, mut db) = database("host_repo_create", "mp_identity_app");
    let repo = DieselHostAppRepository;
    let host = repo.create_host(&mut db, TENANT_A, &new_host()).unwrap();
    assert_eq!(host.id.get_version_num(), 7);
    assert_eq!(host.tenant_id, TENANT_A);
    assert_eq!(host.host_ref, HOST_REF);
    assert_eq!(host.platforms, new_host().platforms);
    assert_eq!(host.bundle_ids, new_host().bundle_ids);
    assert_eq!(host.state, "active");
    assert_eq!(host.revision, 1);
    let own = repo
        .find_host(&mut db, TENANT_A, HOST_REF)
        .unwrap()
        .unwrap();
    assert_eq!(own.id, host.id);
    assert_eq!(own.name, new_host().name);
    assert_eq!(own.user_source, "host");
    assert!(repo
        .find_host(&mut db, TENANT_B, HOST_REF)
        .unwrap()
        .is_none());
    assert!(matches!(
        repo.create_host(&mut db, TENANT_A, &new_host()),
        Err(mp_server::repository::RepositoryError::AlreadyExists(_))
    ));
}

/// Persisting child rows checks both the scoped host and the administrator's owning tenant.
#[test]
fn should_scope_key_writes_and_admin_assignments_to_the_host_tenant() {
    use mp_server::repository::{
        diesel_impl::sql_audit::{statements_missing_tenant_predicate, SqlCapture},
        NewHostKey, RepositoryError,
    };

    let (mut admin, mut db) = database("host_repo_children", "mp_identity_app");
    admin
        .batch_execute(&format!(
            "INSERT INTO public.users(id, tenant_id, username, email, password_hash) VALUES
          (41001, '{TENANT_A}', 'tenant-owner', 'owner@host-a.test', 'fixture'),
          (41002, '{TENANT_B}', 'foreign-user', 'member@host-b.test', 'fixture')"
        ))
        .unwrap();
    let repo = DieselHostAppRepository;
    let capture = SqlCapture::install(&mut db);
    let host = repo.create_host(&mut db, TENANT_A, &new_host()).unwrap();
    let key = NewHostKey {
        host_key: "fixture-child-key".into(),
        secret_hash: "fixture-hash".to_string().into(),
        sign_key_enc: vec![12, 34, 56].into(),
        environment: "sandbox".into(),
        expires_at: None,
    };

    let inserted = repo.insert_key(&mut db, TENANT_A, host.id, &key).unwrap();
    assert_eq!(inserted.id.get_version_num(), 7);
    assert_eq!(inserted.host_app_id, host.id);
    assert_eq!(inserted.host_key, key.host_key);
    assert_eq!(inserted.environment, "sandbox");
    assert_eq!(inserted.state, "active");
    assert_eq!(inserted.last_used_at, None);
    let keys = repo.list_keys(&mut db, TENANT_A, host.id).unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].id, inserted.id);
    assert!(repo
        .list_keys(&mut db, TENANT_B, host.id)
        .unwrap()
        .is_empty());
    assert!(matches!(
        repo.insert_key(&mut db, TENANT_B, host.id, &key),
        Err(RepositoryError::NotFound(_))
    ));

    assert!(repo.grant_admin(&mut db, TENANT_A, host.id, 41001).unwrap());
    assert!(!repo.grant_admin(&mut db, TENANT_A, host.id, 41001).unwrap());
    assert!(!repo.grant_admin(&mut db, TENANT_A, host.id, 41002).unwrap());
    assert!(!repo.grant_admin(&mut db, TENANT_B, host.id, 41002).unwrap());
    assert!(!repo.grant_admin(&mut db, TENANT_A, host.id, 99999).unwrap());
    // An old invalid assignment must never be read as authorization.
    admin
        .batch_execute(&format!(
            "INSERT INTO mp_identity.host_app_admin(host_app_id, user_id) VALUES ('{}', 41002)",
            host.id
        ))
        .unwrap();
    assert_eq!(
        repo.admin_ids(&mut db, TENANT_A, host.id).unwrap(),
        vec![41001]
    );
    assert!(repo
        .admin_ids(&mut db, TENANT_B, host.id)
        .unwrap()
        .is_empty());
    assert!(!repo
        .revoke_admin(&mut db, TENANT_B, host.id, 41001)
        .unwrap());
    assert!(repo
        .revoke_admin(&mut db, TENANT_A, host.id, 41001)
        .unwrap());
    assert!(!repo
        .revoke_admin(&mut db, TENANT_A, host.id, 41001)
        .unwrap());
    assert!(repo
        .admin_ids(&mut db, TENANT_A, host.id)
        .unwrap()
        .is_empty());
    let statements = capture.finish(&mut db);
    let missing = statements_missing_tenant_predicate(&statements);
    assert!(missing.is_empty(), "{missing:?}");
    let key_insert = statements
        .iter()
        .find(|sql| sql.starts_with("INSERT INTO mp_identity.host_app_key"))
        .unwrap();
    assert_eq!(key_insert.matches("[REDACTED]").count(), 3);
    assert!(!key_insert.contains(&key.host_key));
    assert!(!key_insert.contains(key.secret_hash.expose()));
}

/// CT-07 loads and verifies both accepted keys with a real pre-authentication login.
#[actix_web::test]
async fn should_verify_active_and_rotating_host_keys_and_reject_revoked_keys() {
    use chrono::{TimeDelta, Utc};
    use mp_server::{
        repository::{NewHostKey, RepositoryError},
        security::{
            host_signature::{sign, verify, HostSignatureRequest},
            kms::{KmsEnvelope, LocalKmsEnvelope},
        },
    };

    let (mut owner, mut dist) = database("host_repo_signing", "mp_dist_app");
    let directory = tempfile::tempdir().unwrap();
    let wrapping_key = directory.path().join("test-kms.key");
    std::fs::write(&wrapping_key, [0x41; 32]).unwrap();
    let kms = LocalKmsEnvelope::from_file("development", &wrapping_key).unwrap();
    let key_ref = "local:host-repo-fixture";
    let now = chrono::DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
    let deadline = now + TimeDelta::days(7);
    let mut material = Vec::new();
    for (reference, bytes, expires_at) in [
        ("fixture-active", [0x42; 32], None),
        ("fixture-rotating", [0x43; 32], Some(deadline)),
        ("fixture-revoked", [0x44; 32], None),
        ("fixture-incomplete-rotation", [0x45; 32], None),
        ("fixture-expired-active", [0x46; 32], Some(now)),
    ] {
        material.push((
            NewHostKey {
                host_key: reference.into(),
                secret_hash: "fixture-password-verifier".to_string().into(),
                sign_key_enc: kms.wrap(key_ref, &bytes).await.unwrap().into(),
                environment: "production".into(),
                expires_at,
            },
            bytes,
        ));
    }
    let repo = DieselHostAppRepository;
    let host = owner
        .transaction::<_, RepositoryError, _>(|conn| {
            conn.batch_execute("SET LOCAL ROLE mp_identity_app")?;
            let host = repo.create_host(conn, TENANT_A, &new_host())?;
            for (key, _) in &material {
                repo.insert_key(conn, TENANT_A, host.id, key)?;
            }
            Ok(host)
        })
        .unwrap();
    owner
        .batch_execute(
            "UPDATE mp_identity.host_app_key SET state = 'rotating'
          WHERE host_key IN ('fixture-rotating', 'fixture-incomplete-rotation');
         UPDATE mp_identity.host_app_key SET state = 'revoked' WHERE host_key = 'fixture-revoked';",
        )
        .unwrap();

    let request = HostSignatureRequest {
        method: "POST",
        path: "/v1/dist/events:batch",
        query: "",
        timestamp: "1800000000",
        body: br#"{"events":[]}"#,
    };
    for ((input, signing_key), state) in material.iter().zip(["active", "rotating"]) {
        let row = repo
            .find_signing_key(&mut dist, &input.host_key, now)
            .unwrap()
            .unwrap();
        assert_eq!(row.tenant_id, TENANT_A);
        assert_eq!(row.tenant_domain, "host-a.test");
        assert_eq!(row.tenant_state, "active");
        assert_eq!(row.host_state, "active");
        assert_eq!(row.key.host_app_id, host.id);
        assert_eq!(row.key.environment, "production");
        assert_eq!(row.key.host_key, input.host_key);
        assert_eq!(row.key.state, state);
        assert_eq!(row.key.expires_at, input.expires_at);
        let unwrapped = kms
            .unwrap(key_ref, row.sign_key_enc.expose())
            .await
            .unwrap();
        let expected_tag = sign(signing_key, &request).unwrap();
        assert!(verify(
            unwrapped.as_slice().try_into().unwrap(),
            &request,
            &expected_tag
        )
        .unwrap());
    }
    for reference in [
        "fixture-revoked",
        "fixture-incomplete-rotation",
        "fixture-expired-active",
        "fixture-missing",
    ] {
        assert!(repo
            .find_signing_key(&mut dist, reference, now)
            .unwrap()
            .is_none());
    }
    assert!(repo
        .find_signing_key(
            &mut dist,
            "fixture-rotating",
            deadline - TimeDelta::microseconds(1)
        )
        .unwrap()
        .is_some());
    assert!(repo
        .find_signing_key(&mut dist, "fixture-rotating", deadline)
        .unwrap()
        .is_none());
    assert!(dist
        .batch_execute("SELECT sign_key_enc, secret_hash FROM mp_identity.host_app_key")
        .is_err());
    assert!(dist
        .batch_execute("UPDATE mp_identity.host_app SET state = 'suspended'")
        .is_err());
    let auth_lookup = owner
        .transaction::<_, RepositoryError, _>(|conn| {
            conn.batch_execute("SET LOCAL ROLE mp_auth_app")?;
            repo.find_signing_key(conn, "fixture-active", now)
        })
        .unwrap()
        .unwrap();
    assert_eq!(auth_lookup.tenant_id, TENANT_A);
    assert_eq!(auth_lookup.key.host_app_id, host.id);
    assert!(owner
        .transaction::<_, RepositoryError, _>(|conn| {
            conn.batch_execute("SET LOCAL ROLE mp_auth_app")?;
            conn.batch_execute("SELECT sign_key_enc, secret_hash FROM mp_identity.host_app_key")?;
            Ok(())
        })
        .is_err());
    for role in ["mp_identity_app", "mp_dist_readonly", "mp_auth_readonly"] {
        assert!(
            owner
                .transaction::<_, RepositoryError, _>(|conn| {
                    conn.batch_execute(&format!("SET LOCAL ROLE {role}"))?;
                    repo.find_signing_key(conn, "fixture-active", now)
                })
                .is_err(),
            "{role} unexpectedly called the signing lookup"
        );
    }

    owner
        .batch_execute("UPDATE mp_identity.host_app SET state = 'suspended'")
        .unwrap();
    assert_eq!(
        repo.find_signing_key(&mut dist, "fixture-active", now)
            .unwrap()
            .unwrap()
            .host_state,
        "suspended"
    );
    owner
        .batch_execute("UPDATE mp_identity.host_app SET state = 'tombstoned'")
        .unwrap();
    assert!(repo
        .find_signing_key(&mut dist, "fixture-active", now)
        .unwrap()
        .is_none());
}

/// A host fixture whose primary key equals its owner's UUID for the common RLS probes.
fn rls_host(tenant: Uuid, n: i64) -> String {
    format!(
        "INSERT INTO mp_identity.host_app(id, tenant_id, host_ref, name, platforms)
         VALUES ('{tenant}', '{tenant}', 'host-rls-{n}', 'Host {n}', ARRAY['ios']);"
    )
}

/// An administrator owned by the same tenant as the parent fixture.
fn rls_admin_prereq(tenant: Uuid, n: i64) -> String {
    format!(
        "{} INSERT INTO public.users(id, tenant_id, username, email, password_hash)
         VALUES ({n}, '{tenant}', 'user-{n}', 'user-{n}@example.test', 'fixture');",
        rls_host(tenant, n)
    )
}

tenant_rls_shared_cases! {
    hosts,
    table: "mp_identity.host_app",
    role: "mp_identity_app",
    key: "tenant_id",
    seed: super::rls_host,
}

tenant_rls_shared_cases! {
    keys,
    table: "mp_identity.host_app_key",
    role: "mp_identity_app",
    key: "host_app_id",
    seed: |tenant, n| format!(
        "INSERT INTO mp_identity.host_app_key(host_app_id, host_key, secret_hash, sign_key_enc)
         VALUES ('{tenant}', 'host-key-{n}', 'fixture-hash', decode('01', 'hex'));"
    ),
    prereq: super::rls_host,
}

tenant_rls_shared_cases! {
    administrators,
    table: "mp_identity.host_app_admin",
    role: "mp_identity_app",
    key: "host_app_id",
    seed: |tenant, n| format!(
        "INSERT INTO mp_identity.host_app_admin(host_app_id, user_id) VALUES ('{tenant}', {n});"
    ),
    prereq: super::rls_admin_prereq,
}

/// A caller's rollback undoes a host and key written through nested tenant transactions.
#[test]
fn should_roll_back_host_and_key_with_the_callers_transaction() {
    use mp_server::repository::{NewHostKey, RepositoryError};

    let (_owner, mut db) = database("host_repo_rollback", "mp_identity_app");
    let repo = DieselHostAppRepository;
    let mut pending_host_id = None;
    let outcome = db.transaction::<(), RepositoryError, _>(|conn| {
        let host = repo.create_host(conn, TENANT_A, &new_host())?;
        pending_host_id = Some(host.id);
        let key = NewHostKey {
            host_key: "fixture-rollback-key".into(),
            secret_hash: "fixture-rollback-hash".to_string().into(),
            sign_key_enc: vec![7, 8, 9].into(),
            environment: "production".into(),
            expires_at: None,
        };
        repo.insert_key(conn, TENANT_A, host.id, &key)?;
        assert_eq!(repo.list_keys(conn, TENANT_A, host.id)?.len(), 1);
        Err(RepositoryError::Validation(
            "fixture requests rollback".into(),
        ))
    });
    assert!(matches!(outcome, Err(RepositoryError::Validation(_))));
    assert!(repo
        .find_host(&mut db, TENANT_A, HOST_REF)
        .unwrap()
        .is_none());
    assert!(repo
        .list_keys(&mut db, TENANT_A, pending_host_id.unwrap())
        .unwrap()
        .is_empty());
}
