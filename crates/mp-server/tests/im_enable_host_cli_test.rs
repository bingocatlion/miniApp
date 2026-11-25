//! Live contract for enrolling a host app in the IM protocol through the operator CLI.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::process::{Command, Output};

use diesel::connection::SimpleConnection;
use diesel::sql_types::{BigInt, Text, Uuid as SqlUuid};
use diesel::{Connection, PgConnection, QueryableByName, RunQueryDsl};
use uuid::Uuid;

/// Runs the operator command with an isolated environment and disposable PostgreSQL URL.
fn enable_host(url: &str, host: &str, environment: &str) -> Output {
    let cwd = tempfile::tempdir().unwrap();
    Command::new(env!("CARGO_BIN_EXE_mp-server"))
        .current_dir(cwd.path())
        .env_clear()
        .env("DATABASE_URL", url)
        .env("RUN_MODE", "test")
        .args(["im", "enable-host", host, "--env", environment])
        .output()
        .unwrap()
}

/// Reads the app ID printed in the operator command's success receipt.
fn app_id(output: Output, environment: &str) -> i64 {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let prefix = format!("host_im_contract:{environment}:");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("missing host enrollment receipt in {:?}", output.stdout))
        .parse::<i64>()
        .unwrap()
}

#[derive(QueryableByName)]
struct Binding {
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    ab_app_id: Uuid,
    #[diesel(sql_type = BigInt)]
    app_id: i64,
    #[diesel(sql_type = Text)]
    environment: String,
}

/// Confirms per-environment idempotency and authorization using a non-owner login.
#[test]
fn enable_host_creates_stable_bindings_for_active_host_per_environment() {
    let admin_url = pg_test_db::fresh_database_url("enable_im_host");
    let mut conn = PgConnection::establish(&admin_url).unwrap();
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    conn.batch_execute(&format!(
        "DO $$ BEGIN
           CREATE ROLE mp_im_cli_contract LOGIN;
         EXCEPTION WHEN duplicate_object THEN NULL; END $$;
         GRANT mp_identity_worker, ab_im_app TO mp_im_cli_contract;
         INSERT INTO public.tenants (id, name, domain) VALUES ('{tenant}', 'IM CLI', 'im-cli.example');
         INSERT INTO mp_identity.host_app (id, tenant_id, host_ref, name, platforms, state)
         VALUES ('{host}', '{tenant}', 'host_im_contract', 'IM host', ARRAY['web'], 'active'),
                (mp_platform.uuid_v7(), '{tenant}', 'host_im_suspended', 'Suspended', ARRAY['web'], 'suspended');
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant}', 2, mp_platform.uuid_v7(), 'sandbox');"
    ))
    .unwrap();
    let mut url = reqwest::Url::parse(&admin_url).unwrap();
    url.set_username("mp_im_cli_contract").unwrap();
    url.set_password(None).unwrap();

    let test_app = std::thread::scope(|scope| {
        let enroll = || {
            app_id(
                enable_host(url.as_str(), "host_im_contract", "sandbox"),
                "sandbox",
            )
        };
        let first = scope.spawn(enroll);
        let second = scope.spawn(enroll);
        let app = first.join().unwrap();
        assert_eq!(second.join().unwrap(), app);
        app
    });
    assert!(test_app > 2);
    assert_eq!(
        app_id(
            enable_host(url.as_str(), "host_im_contract", "sandbox"),
            "sandbox"
        ),
        test_app
    );
    let live_app = app_id(
        enable_host(url.as_str(), "host_im_contract", "production"),
        "production",
    );
    assert_ne!(live_app, test_app);
    for (host_ref, environment) in [
        ("host_im_unknown", "sandbox"),
        ("host_im_suspended", "sandbox"),
        ("host_im_contract", "preview"),
    ] {
        assert!(!enable_host(url.as_str(), host_ref, environment)
            .status
            .success());
    }

    let rows = diesel::sql_query(
        "SELECT tenant_id, ab_app_id, app_id, environment::text AS environment
         FROM ab_im.tenant_app_id_mappings WHERE ab_app_id = $1 ORDER BY environment",
    )
    .bind::<SqlUuid, _>(host)
    .load::<Binding>(&mut conn)
    .unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows
        .iter()
        .all(|binding| binding.tenant_id == tenant && binding.ab_app_id == host));
    assert_eq!(
        (&*rows[0].environment, rows[0].app_id),
        ("production", live_app)
    );
    assert_eq!(
        (&*rows[1].environment, rows[1].app_id),
        ("sandbox", test_app)
    );
}
