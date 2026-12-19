//! f2 task 9.3: the handler transaction saves its idempotency record before commit — 10 concurrent duplicates
//! execute once (1 business row, 9 replays with the same body), a rolled-back first attempt is re-executed, a
//! different hash that loses the key race is 3900.

#[path = "support/console_doubles.rs"]
mod console_doubles;
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use actix_web::{http::StatusCode, test as atest, App, HttpRequest};
use diesel::sql_types::{BigInt, Text, Uuid as SqlUuid};
use diesel::{QueryableByName, RunQueryDsl};
use mp_contract::server::Handle;
use mp_contract::{MethodSpec, Surface, TenantAppsSuspend};
use mp_server::errors::{ErrorCode, JsonApiError};
use mp_server::idempotency::store::PgIdempotencyStore;
use mp_server::idempotency::tx::{self, IdempotencyCtx, TxOutcome};
use mp_server::idempotency::{IdempotencyDeps, IdempotencyKey};
use mp_server::middleware::RequestIdMiddleware;
use mp_server::repository::diesel_impl::TenantTx;
use mp_server::repository::RepositoryError;
use mp_server::roles::Surface as RoleSurface;
use mp_server::surfaces::idempotent::{replay_response, settle, tx_context, REPLAY_HEADER};
use mp_server::surfaces::{self, SurfaceChains};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

const PROBE: &str = "CREATE TABLE IF NOT EXISTS public.idem_probe \
                     (id bigserial PRIMARY KEY, tenant_id uuid NOT NULL, note text NOT NULL)";

fn pool(label: &str, size: u32) -> mp_server::db::DbPool {
    pg_test_db::fresh_pool_with_setup(label, size, PROBE)
}

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

fn probe_rows(pool: &mp_server::db::DbPool) -> i64 {
    let mut conn = pool.get().unwrap();
    diesel::sql_query("SELECT count(*) AS n FROM public.idem_probe /* system */")
        .get_result::<Count>(&mut conn)
        .unwrap()
        .n
}

fn insert_probe(
    c: &mut diesel::pg::PgConnection,
    tenant: Uuid,
    note: &str,
) -> Result<(), RepositoryError> {
    diesel::sql_query("INSERT INTO public.idem_probe (tenant_id, note) VALUES ($1, $2)")
        .bind::<SqlUuid, _>(tenant)
        .bind::<Text, _>(note)
        .execute(c)?;
    Ok(())
}

fn ctx(tenant: Uuid, hash: u8) -> IdempotencyCtx {
    IdempotencyCtx {
        key: IdempotencyKey {
            tenant_id: tenant,
            surface: "tenant".into(),
            principal: "u:1".into(),
            request_id: Uuid::now_v7(),
        },
        request_hash: vec![hash; 32],
        message: "ok".into(),
    }
}

/// Handler of `tenant.apps.suspend` that writes one probe row in an idempotent transaction and holds the
/// transaction open briefly, so concurrent duplicates overlap.
#[derive(Clone)]
struct Suspend {
    pool: mp_server::db::DbPool,
}

impl Handle<TenantAppsSuspend> for Suspend {
    type Error = JsonApiError;
    async fn handle(
        &self,
        req: HttpRequest,
        path: Vec<String>,
        _: <TenantAppsSuspend as MethodSpec>::Req,
    ) -> Result<serde_json::Value, JsonApiError> {
        let ctx = tx_context::<TenantAppsSuspend>(&req);
        let pool = self.pool.clone();
        let app = path.first().cloned().unwrap_or_default();
        let outcome = tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            tx::run(&mut conn, console_doubles::TENANT, ctx.as_ref(), |c| {
                insert_probe(c, console_doubles::TENANT, &app)?;
                std::thread::sleep(Duration::from_millis(150));
                Ok(serde_json::json!({ "app": app, "state": "suspended" }))
            })
        })
        .await
        .map_err(|_| JsonApiError::new(ErrorCode::General))?
        .map_err(|e| JsonApiError::new(ErrorCode::from(e)))?;
        settle(&req, outcome)
    }
}

#[actix_web::test]
async fn should_execute_once_when_10_concurrent_duplicates() {
    let pool = pool("idem_tx_concurrent", 12);
    let deps = Arc::new(IdempotencyDeps::new(
        Arc::new(PgIdempotencyStore::new(pool.clone())),
        b"test-secret",
    ));
    let served = BTreeSet::from([RoleSurface::Console]);
    let chains = SurfaceChains {
        idempotency: Some(deps),
        ..console_doubles::chains(Arc::default())
    };
    let handler = Suspend { pool: pool.clone() };
    let app = atest::init_service(
        App::new()
            .configure(|cfg| {
                surfaces::configure(cfg, &served, &chains, |surface, prefix, c| {
                    if surface == Surface::Tenant {
                        surfaces::mount_method::<TenantAppsSuspend, _>(c, prefix, handler.clone());
                    }
                })
            })
            .wrap(RequestIdMiddleware),
    )
    .await;
    let id = Uuid::now_v7().to_string();
    let calls = (0..10).map(|_| {
        let req = atest::TestRequest::post()
            .uri("/api/v1/tenant/apps/app1:suspend")
            .insert_header(("Authorization", "Bearer tenant-admin"))
            .insert_header(("content-type", "application/json"))
            .set_payload(format!(r#"{{"request_id":"{id}","reason":"spam"}}"#))
            .to_request();
        atest::call_service(&app, req)
    });
    let mut replays = 0;
    let mut bodies = Vec::new();
    for res in futures_util::future::join_all(calls).await {
        assert_eq!(res.status().as_u16(), 200);
        if res
            .headers()
            .get(REPLAY_HEADER)
            .is_some_and(|v| v == "true")
        {
            replays += 1;
        }
        let body: serde_json::Value = serde_json::from_slice(&atest::read_body(res).await).unwrap();
        bodies.push(body);
    }
    assert_eq!(probe_rows(&pool), 1, "business table has one row");
    assert_eq!(replays, 9, "one execution, nine replays");
    assert!(
        bodies.iter().all(|b| *b == bodies[0]),
        "every response has the same body"
    );
    assert_eq!(bodies[0]["code"], 0);
    assert_eq!(bodies[0]["data"]["state"], "suspended");
}

#[test]
fn should_reexecute_when_first_attempt_rolled_back() {
    let pool = pool("idem_tx_rollback", 2);
    let mut conn = pool.get().unwrap();
    let tenant = Uuid::from_u128(0x93_0001);
    let ctx = ctx(tenant, 1);
    let first: Result<TxOutcome<()>, _> = tx::run(&mut conn, tenant, Some(&ctx), |c| {
        insert_probe(c, tenant, "first")?;
        Err(RepositoryError::Validation(
            "revision conflict (3901)".into(),
        ))
    });
    assert!(first.is_err());
    assert_eq!(probe_rows(&pool), 0, "failed attempt left no business row");
    let saved = TenantTx::run(&mut conn, tenant, |c| {
        mp_server::idempotency::store::find(c, &ctx.key, chrono::Utc::now())
    })
    .unwrap();
    assert!(saved.is_none(), "failed attempt left no idempotency record");
    let second = tx::run(&mut conn, tenant, Some(&ctx), |c| {
        insert_probe(c, tenant, "second")?;
        Ok(serde_json::json!({"ok": true}))
    })
    .unwrap();
    assert_eq!(second, TxOutcome::Done(serde_json::json!({"ok": true})));
    assert_eq!(probe_rows(&pool), 1);
}

#[test]
fn committed_key_replays_and_rolls_back_the_duplicate() {
    let pool = pool("idem_tx_replay", 2);
    let mut conn = pool.get().unwrap();
    let tenant = Uuid::from_u128(0x93_0002);
    let ctx = ctx(tenant, 1);
    let first = tx::run(&mut conn, tenant, Some(&ctx), |c| {
        insert_probe(c, tenant, "first")?;
        Ok(serde_json::json!({"n": 1}))
    })
    .unwrap();
    assert_eq!(first, TxOutcome::Done(serde_json::json!({"n": 1})));
    // The middleware lookup would normally answer this one; the transaction must cope when it does not.
    let second = tx::run(&mut conn, tenant, Some(&ctx), |c| {
        insert_probe(c, tenant, "second")?;
        Ok(serde_json::json!({"n": 2}))
    })
    .unwrap();
    match second {
        TxOutcome::Replay(stored) => {
            assert_eq!(stored.status_code, tx::SUCCESS_STATUS);
            assert_eq!(
                stored.response,
                serde_json::json!({"code": 0, "message": "ok", "data": {"n": 1}})
            );
        }
        other => panic!("expected replay, got {other:?}"),
    }
    assert_eq!(probe_rows(&pool), 1, "duplicate's write rolled back");
}

#[test]
fn different_hash_losing_the_race_is_conflict() {
    let pool = pool("idem_tx_conflict", 2);
    let mut conn = pool.get().unwrap();
    let tenant = Uuid::from_u128(0x93_0003);
    let a = ctx(tenant, 1);
    let mut b = a.clone();
    b.request_hash = vec![2; 32];
    tx::run(&mut conn, tenant, Some(&a), |c| {
        insert_probe(c, tenant, "a")
    })
    .unwrap();
    let outcome = tx::run(&mut conn, tenant, Some(&b), |c| {
        insert_probe(c, tenant, "b")
    })
    .unwrap();
    assert_eq!(outcome, TxOutcome::Conflict);
    assert_eq!(probe_rows(&pool), 1);
}

#[test]
fn without_context_is_a_plain_tenant_transaction() {
    let pool = pool("idem_tx_plain", 2);
    let mut conn = pool.get().unwrap();
    let tenant = Uuid::from_u128(0x93_0004);
    for _ in 0..2 {
        let out = tx::run(&mut conn, tenant, None, |c| insert_probe(c, tenant, "x")).unwrap();
        assert_eq!(out, TxOutcome::Done(()));
    }
    assert_eq!(probe_rows(&pool), 2, "no idempotency without a context");
}

#[test]
fn key_tenant_must_match_transaction_tenant() {
    let pool = pool("idem_tx_mismatch", 2);
    let mut conn = pool.get().unwrap();
    let ctx = ctx(Uuid::from_u128(0x93_0005), 1);
    let err = tx::run(&mut conn, Uuid::from_u128(0x93_0006), Some(&ctx), |c| {
        insert_probe(c, Uuid::from_u128(0x93_0006), "x")
    })
    .unwrap_err();
    assert!(matches!(err, RepositoryError::Validation(_)));
    assert_eq!(probe_rows(&pool), 0);
}

#[test]
fn reuse_after_expiry_is_conflict_until_cleaned() {
    let pool = pool("idem_tx_expired", 2);
    let mut conn = pool.get().unwrap();
    let tenant = Uuid::from_u128(0x93_0007);
    let ctx = ctx(tenant, 1);
    TenantTx::run(&mut conn, tenant, |c| {
        mp_server::idempotency::store::insert(
            c,
            &ctx.key,
            &ctx.request_hash,
            200,
            &serde_json::json!({}),
            chrono::Utc::now() - chrono::Duration::hours(25),
        )
    })
    .unwrap();
    let outcome = tx::run(&mut conn, tenant, Some(&ctx), |c| {
        insert_probe(c, tenant, "late")
    })
    .unwrap();
    assert_eq!(outcome, TxOutcome::Conflict);
    assert_eq!(
        probe_rows(&pool),
        0,
        "the late duplicate's write rolled back"
    );
}

/// Saves the approval creation and the exact pending response together.
#[actix_web::test]
async fn should_replay_accepted_approval_envelope() {
    let pool = pool("idem_tx_approval_pending", 2);
    let tenant = console_doubles::TENANT;
    let ctx = ctx(tenant, 11);
    let approval_id = Uuid::now_v7();
    let pending = serde_json::json!({
        "code": 3902,
        "error_key": "error.request.second_approval",
        "message": "Requires a second approver",
        "request_id": ctx.key.request_id,
        "details": {"approval_id": approval_id}
    });
    let mut conn = pool.get().unwrap();
    let first = tx::run_http(&mut conn, tenant, Some(&ctx), |c| {
        insert_probe(c, tenant, "new approval")?;
        Ok(tx::HttpWriteResponse {
            status: StatusCode::ACCEPTED,
            body: pending.clone(),
        })
    })
    .unwrap();
    let TxOutcome::Done(first) = first else {
        panic!("the first request must commit");
    };
    assert_eq!(first.status, StatusCode::ACCEPTED);
    assert_eq!(first.body, pending);
    let retry = |c: &mut diesel::pg::PgConnection| {
        insert_probe(c, tenant, "duplicate approval")?;
        Ok(tx::HttpWriteResponse {
            status: StatusCode::ACCEPTED,
            body: serde_json::json!({}),
        })
    };
    let replay = tx::run_http(&mut conn, tenant, Some(&ctx), retry).unwrap();
    let TxOutcome::Replay(replay) = replay else {
        panic!("same request must replay the persisted approval response");
    };
    assert_eq!(replay.status_code, 202);
    assert_eq!(replay.response, pending);
    let response = replay_response(&replay);
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_eq!(response.headers().get(REPLAY_HEADER).unwrap(), "true");
    let body = actix_web::body::to_bytes(response.into_body())
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
        pending
    );
    let changed_request = IdempotencyCtx {
        request_hash: vec![12; 32],
        ..ctx
    };
    assert!(matches!(
        tx::run_http(&mut conn, tenant, Some(&changed_request), retry).unwrap(),
        TxOutcome::Conflict
    ));
    assert_eq!(probe_rows(&pool), 1);
}
