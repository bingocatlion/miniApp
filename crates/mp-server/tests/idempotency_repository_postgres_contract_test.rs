//! CT-05 (f2 task 9.1): `mp_platform.idempotency_key` repository — same key + same hash replays the first
//! response, a different hash is detectable, expired records are ignored (and hold their key until cleaned), the
//! app roles write without UPDATE; plus the shared RLS cases.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use chrono::{Duration, Utc};
use mp_server::assert_tenant_predicate;
use mp_server::idempotency::store::{self, InsertOutcome};
use mp_server::idempotency::IdempotencyKey;
use mp_server::repository::diesel_impl::TenantTx;
use uuid::Uuid;

const T: Uuid = Uuid::from_u128(0x91_0001);

fn key(principal: &str) -> IdempotencyKey {
    IdempotencyKey {
        tenant_id: T,
        surface: "tenant".into(),
        principal: principal.into(),
        request_id: Uuid::from_u128(0x0192_0000_0000_7000_8000_0000_0000_0001),
    }
}

fn pool() -> mp_server::db::DbPool {
    pg_test_db::fresh_pool_with_setup("idempotency_repo", 1, "")
}

#[test]
fn same_key_same_hash_returns_the_first_response() {
    let pool = pool();
    let k = key("u:1");
    let hash = vec![7u8; 32];
    let body = serde_json::json!({"code": 0, "data": {"id": "x"}});
    let stored = assert_tenant_predicate!(pool, {
        let mut conn = pool.get().unwrap();
        TenantTx::run(&mut conn, T, |c| {
            assert_eq!(
                store::insert(c, &k, &hash, 201, &body, Utc::now())?,
                InsertOutcome::Inserted
            );
            Ok(())
        })
        .unwrap();
        TenantTx::run(&mut conn, T, |c| store::find(c, &k, Utc::now())).unwrap()
    });
    let stored = stored.expect("record saved");
    assert_eq!(stored.request_hash, hash);
    assert_eq!(stored.status_code, 201);
    assert_eq!(stored.response, body);
    assert!(stored.expires_at > Utc::now() + Duration::hours(23));
}

#[test]
fn second_insert_of_a_live_key_conflicts_and_keeps_the_first_hash() {
    let pool = pool();
    let mut conn = pool.get().unwrap();
    let k = key("u:1");
    TenantTx::run(&mut conn, T, |c| {
        store::insert(
            c,
            &k,
            &[1u8; 32],
            200,
            &serde_json::json!({"first": true}),
            Utc::now(),
        )
    })
    .unwrap();
    let outcome = TenantTx::run(&mut conn, T, |c| {
        store::insert(
            c,
            &k,
            &[2u8; 32],
            200,
            &serde_json::json!({"second": true}),
            Utc::now(),
        )
    })
    .unwrap();
    assert_eq!(outcome, InsertOutcome::Conflict);
    let stored = TenantTx::run(&mut conn, T, |c| store::find(c, &k, Utc::now()))
        .unwrap()
        .unwrap();
    assert_eq!(
        stored.request_hash,
        vec![1u8; 32],
        "different hash is detectable by the caller (3900)"
    );
    assert_eq!(stored.response, serde_json::json!({"first": true}));
}

#[test]
fn expired_record_is_ignored_and_still_holds_its_key() {
    let pool = pool();
    let mut conn = pool.get().unwrap();
    let k = key("u:1");
    let long_ago = Utc::now() - Duration::hours(25);
    TenantTx::run(&mut conn, T, |c| {
        store::insert(
            c,
            &k,
            &[1u8; 32],
            200,
            &serde_json::json!({"old": true}),
            long_ago,
        )
    })
    .unwrap();
    assert!(
        TenantTx::run(&mut conn, T, |c| store::find(c, &k, Utc::now()))
            .unwrap()
            .is_none(),
        "expired record is not replayed"
    );
    // No UPDATE / DELETE for the app roles: the key stays taken until ttl_cleaner removes the row.
    let outcome = TenantTx::run(&mut conn, T, |c| {
        store::insert(
            c,
            &k,
            &[3u8; 32],
            200,
            &serde_json::json!({"new": true}),
            Utc::now(),
        )
    })
    .unwrap();
    assert_eq!(outcome, InsertOutcome::Conflict);
}

#[test]
fn different_principals_do_not_share_a_request_id() {
    let pool = pool();
    let mut conn = pool.get().unwrap();
    TenantTx::run(&mut conn, T, |c| {
        store::insert(
            c,
            &key("u:1"),
            &[1u8; 32],
            200,
            &serde_json::json!({}),
            Utc::now(),
        )
    })
    .unwrap();
    assert!(
        TenantTx::run(&mut conn, T, |c| store::find(c, &key("u:2"), Utc::now()))
            .unwrap()
            .is_none()
    );
}

#[macro_use]
#[path = "support/tenant_rls_cases.rs"]
mod tenant_rls_cases;

tenant_rls_shared_cases! {
    idempotency_key_rls,
    table: "mp_platform.idempotency_key",
    role: "mp_platform_app",
    key: "tenant_id",
    seed: |t: uuid::Uuid, n: i64| format!(
        "INSERT INTO mp_platform.idempotency_key \
         (tenant_id, surface, principal, request_id, request_hash, status_code, response, expires_at) \
         VALUES ('{t}', 'tenant', 'u:{n}', '{}', sha256('x'::bytea), 200, '{{}}', now() + interval '1 day')",
        uuid::Uuid::from_u128(0x91_1000 + n as u128)
    ),
}

/// Production connects as `mp_<d>_app`; every domain except platform holds only SELECT and INSERT on the table
/// (db/roles.sql), so the insert must not need UPDATE or DELETE.
#[test]
fn insert_and_conflict_work_as_the_app_roles() {
    for role in ["mp_platform_app", "mp_review_app", "mp_release_app"] {
        insert_and_conflict_as(role);
    }
}

fn insert_and_conflict_as(role: &str) {
    use diesel::connection::SimpleConnection;
    let pool = pool();
    let mut conn = pool.get().unwrap();
    let k = key(&format!("u:{role}"));
    let as_app =
        |c: &mut diesel::pg::PgConnection| -> Result<(), mp_server::repository::RepositoryError> {
            c.batch_execute(&format!("SET LOCAL ROLE {role}"))
                .map_err(Into::into)
        };
    let first = TenantTx::run(&mut conn, T, |c| {
        as_app(c)?;
        store::insert(c, &k, &[1u8; 32], 200, &serde_json::json!({}), Utc::now())
    })
    .unwrap();
    assert_eq!(first, InsertOutcome::Inserted);
    let second = TenantTx::run(&mut conn, T, |c| {
        as_app(c)?;
        store::insert(c, &k, &[1u8; 32], 200, &serde_json::json!({}), Utc::now())
    })
    .unwrap();
    assert_eq!(second, InsertOutcome::Conflict);
}
