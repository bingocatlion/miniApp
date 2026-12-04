//! The local service login after `grant-local-service`: member of every runtime role (it can act as any domain
//! writer and worker, e.g. the worker framework's `SET LOCAL ROLE mp_<d>_worker`), never of the owner, and still
//! accepted by `mp-migrate check`.
//!   scripts/migrate/test-env.sh run -- cargo test -p mp-migrations --test service_login_test -- --ignored --test-threads=1
// Core-set contract for the default build (an im build also requires the im set in `check`).
#![cfg(not(feature = "im"))]

mod common;

use common::*;
use diesel::connection::SimpleConnection;
use mp_migrations::runner;

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn service_login_joins_runtime_roles_but_not_the_owner() {
    fresh_up();
    // Before the grant the service login cannot act as a worker.
    let mut svc = runner::connect(&service_url()).expect("service login");
    assert!(svc.batch_execute("SET ROLE mp_review_worker").is_err());

    let n = runner::grant_local_service(&admin_url()).expect("grant");
    // 14 domains x (app + worker) + mp_ops_readonly, plus ab_im_app / ab_im_worker when an im run on this
    // (cluster-wide) server created them.
    let mut c = runner::connect(&super_url()).expect("superuser");
    let im_roles = ["ab_im_app", "ab_im_worker"]
        .iter()
        .filter(|r| {
            yes(
                &mut c,
                &format!("EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{r}')"),
            )
        })
        .count();
    assert_eq!(n, 29 + im_roles);
    assert_eq!(
        runner::grant_local_service(&admin_url()).expect("again"),
        n,
        "idempotent"
    );

    let mut svc = runner::connect(&service_url()).expect("service login");
    for role in ["mp_review_worker", "mp_platform_app", "mp_ops_readonly"] {
        svc.batch_execute(&format!("SET ROLE {role}; RESET ROLE"))
            .unwrap_or_else(|e| panic!("{role}: {e}"));
    }
    assert!(
        svc.batch_execute("SET ROLE mp_migrator").is_err(),
        "never the owner"
    );
    svc.batch_execute("SELECT count(*) FROM mp_platform.worker_lease")
        .expect("lease table readable through mp_platform_app");
    svc.batch_execute("SELECT revision FROM mp_identity.casbin_policy_revision")
        .expect("policy revision readable by the service login");
    assert!(
        svc.batch_execute("UPDATE mp_identity.casbin_policy_revision SET revision = revision + 1")
            .is_err(),
        "policy revision advances through the owner-run trigger"
    );
    runner::check(&service_url()).expect("still a valid service login");
}
