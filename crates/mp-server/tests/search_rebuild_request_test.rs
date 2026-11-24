//! PostgreSQL contract for durable search rebuild requests.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::{
    connection::SimpleConnection,
    sql_query,
    sql_types::{BigInt, Bool},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_server::{
    repository::RepositoryError, search::rebuild::request_rebuild, search_index::IndexKind,
};
use std::{
    process::{Command, Output},
    sync::Barrier,
};
use uuid::Uuid;

const FIRST_TENANT: Uuid = Uuid::from_u128(701);
const SECOND_TENANT: Uuid = Uuid::from_u128(702);

/// Runs the supported operator command against the disposable database.
fn rebuild_cli(database_url: &str, tenant: &str, index: &str) -> Output {
    let working_dir = tempfile::tempdir().unwrap();
    Command::new(env!("CARGO_BIN_EXE_mp-server"))
        .current_dir(working_dir.path())
        .env_clear()
        .env("DATABASE_URL", database_url)
        .env("RUN_MODE", "test")
        .args(["index", "rebuild", "--tenant", tenant, "--index", index])
        .output()
        .unwrap()
}

/// Submits typed requests by tenant ref as a non-owner operator and prints the job ID.
#[test]
fn should_request_search_rebuilds_from_the_operator_cli() {
    let admin_url = pg_test_db::fresh_database_url("search_rebuild_cli");
    let mut conn = PgConnection::establish(&admin_url).unwrap();
    conn.batch_execute(
        "DO $$ BEGIN
           CREATE ROLE mp_rebuild_cli_contract LOGIN;
         EXCEPTION WHEN duplicate_object THEN NULL; END $$;
         GRANT mp_ops_readonly, mp_search_app TO mp_rebuild_cli_contract;
         INSERT INTO public.tenants (id, name, domain, tenant_ref)
         VALUES ('00000000-0000-0000-0000-0000000002bd', 'Rebuild CLI', 'rebuild-cli.test', 'tenant_rebuild_cli');",
    ).unwrap();
    let mut cli_url = reqwest::Url::parse(&admin_url).unwrap();
    cli_url.set_username("mp_rebuild_cli_contract").unwrap();
    cli_url.set_password(None).unwrap();

    for (index, generation) in [("orgs", 1), ("orgs", 2), ("versions", 1)] {
        let response = rebuild_cli(cli_url.as_str(), "tenant_rebuild_cli", index);
        assert!(
            response.status.success(),
            "{}",
            String::from_utf8_lossy(&response.stderr)
        );
        let expected = format!("tenant_rebuild_cli:{index}:{generation}");
        assert!(String::from_utf8_lossy(&response.stdout)
            .lines()
            .any(|line| line == expected));
    }
    for (tenant, index) in [("tenant_missing", "orgs"), ("tenant_rebuild_cli", "outbox")] {
        assert!(!rebuild_cli(cli_url.as_str(), tenant, index)
            .status
            .success());
    }

    let state = sql_query(
        "SELECT rebuild_generation, watermark, (last_ok_at IS NOT NULL) AS original_last_ok
         FROM mp_search.index_state ORDER BY index",
    )
    .load::<IndexState>(&mut conn)
    .unwrap();
    let generations = state
        .into_iter()
        .map(|row| (row.rebuild_generation, row.watermark))
        .collect::<Vec<_>>();
    assert_eq!(generations, [(2, 0), (1, 0)]);
}

#[derive(QueryableByName)]
struct IndexState {
    #[diesel(sql_type = BigInt)]
    rebuild_generation: i64,
    #[diesel(sql_type = BigInt)]
    watermark: i64,
    #[diesel(sql_type = Bool)]
    original_last_ok: bool,
}

/// Requests preserve existing search watermarks and increment each tenant/index independently.
#[test]
fn should_request_distinct_generations_as_the_search_app_role() {
    let pool = pg_test_db::fresh_pool("search_rebuild_request", 4);
    {
        let mut conn = pool.get().unwrap();
        conn.batch_execute(
            "INSERT INTO public.tenants (id, name, domain)
             VALUES ('00000000-0000-0000-0000-0000000002bd', 'Rebuild A', 'rebuild-a.test'),
                    ('00000000-0000-0000-0000-0000000002be', 'Rebuild B', 'rebuild-b.test');
             INSERT INTO mp_search.index_state
               (tenant_id, \"index\", watermark, rebuild_generation, last_ok_at)
             VALUES ('00000000-0000-0000-0000-0000000002be', 'miniapps', 17, 3,
                     '2026-10-30T12:00:00Z');",
        )
        .unwrap();
    }

    let barrier = Barrier::new(4);
    let checkouts = (0..4)
        .map(|_| {
            let mut conn = pool.get().unwrap();
            conn.batch_execute("SET ROLE mp_search_app").unwrap();
            conn
        })
        .collect::<Vec<_>>();
    let mut generations = std::thread::scope(|scope| {
        checkouts
            .into_iter()
            .map(|mut conn| {
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    let result = request_rebuild(&mut conn, FIRST_TENANT, IndexKind::MiniApps);
                    conn.batch_execute("RESET ROLE").unwrap();
                    result.unwrap()
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect::<Vec<_>>()
    });
    generations.sort_unstable();
    assert_eq!(generations, [1, 2, 3, 4]);

    let mut conn = pool.get().unwrap();
    conn.batch_execute("SET ROLE mp_search_app").unwrap();
    assert_eq!(
        request_rebuild(&mut conn, FIRST_TENANT, IndexKind::Versions).unwrap(),
        1
    );
    assert_eq!(
        request_rebuild(&mut conn, SECOND_TENANT, IndexKind::MiniApps).unwrap(),
        4
    );
    assert!(matches!(
        request_rebuild(&mut conn, Uuid::from_u128(703), IndexKind::MiniApps),
        Err(RepositoryError::NotFound(_))
    ));
    conn.batch_execute("RESET ROLE").unwrap();

    let states = sql_query(
        "SELECT rebuild_generation, watermark,
                (last_ok_at IS NOT DISTINCT FROM TIMESTAMPTZ '2026-10-30T12:00:00Z') AS original_last_ok
         FROM mp_search.index_state
         ORDER BY tenant_id, \"index\"",
    )
    .load::<IndexState>(&mut conn)
    .unwrap();
    let values = states
        .into_iter()
        .map(|state| {
            (
                state.rebuild_generation,
                state.watermark,
                state.original_last_ok,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(values, [(4, 0, false), (1, 0, false), (4, 17, true)]);
}
