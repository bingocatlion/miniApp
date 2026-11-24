//! Real startup and HTTP readiness checks for the database audit backend.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{fs, path::Path, sync::Arc, time::Duration};

use actix_web::{test as atest, web, App};
use diesel::{
    connection::SimpleConnection, sql_query, sql_types::Text, Connection, PgConnection, RunQueryDsl,
};
use mp_server::{
    audit::AuditLogManager,
    config::AuditConfig,
    db::DbPool,
    health::{self, HealthProbes},
};

/// Prepares a restricted login and migration receipts matching the already migrated fixture.
fn fixture() -> (PgConnection, String, DbPool) {
    let url = pg_test_db::fresh_database_url("audit_readiness");
    let mut admin = PgConnection::establish(&url).unwrap();
    admin
        .batch_execute(
            "DO $$ BEGIN CREATE ROLE mp_audit_probe_contract LOGIN;
         EXCEPTION WHEN duplicate_object THEN NULL; END $$;
         GRANT mp_audit_app TO mp_audit_probe_contract;",
        )
        .unwrap();
    let mut runtime = reqwest::Url::parse(&url).unwrap();
    runtime.set_username("mp_audit_probe_contract").unwrap();
    runtime.set_password(None).unwrap();
    let pool = DbPool::builder()
        .max_size(2)
        .build(diesel::r2d2::ConnectionManager::new(runtime.as_str()))
        .unwrap();
    (admin, runtime.to_string(), pool)
}

/// Applies migration tracking metadata for the existing fixture using the embedded inventory.
fn record_fixture_migrations(admin: &mut PgConnection) {
    admin
        .batch_execute(
            "CREATE TABLE public.__diesel_schema_migrations (
            version varchar(50) PRIMARY KEY, run_on timestamp NOT NULL DEFAULT now()
         );
         GRANT SELECT ON public.__diesel_schema_migrations TO mp_audit_probe_contract;",
        )
        .unwrap();
    for (path, _) in mp_migrations::embedded::EMBEDDED_FILES {
        let Some((set, migration)) = path
            .strip_suffix("/up.sql")
            .and_then(|name| name.split_once('/'))
        else {
            continue;
        };
        if set == "im" && !cfg!(feature = "im") {
            continue;
        }
        let version = migration.split_once('_').unwrap().0.replace('-', "");
        sql_query("INSERT INTO public.__diesel_schema_migrations(version) VALUES ($1)")
            .bind::<Text, _>(version)
            .execute(admin)
            .unwrap();
    }
}

/// Creates the current enabled database audit settings.
fn audit_config() -> AuditConfig {
    AuditConfig {
        enabled: true,
        backend: "db".into(),
        ..Default::default()
    }
}

/// An already running audit backend detects loss and restoration of INSERT under the runtime role.
#[actix_web::test]
async fn should_fail_readiness_when_audit_can_read_but_cannot_append() {
    let (mut admin, _, pool) = fixture();
    let manager = Arc::new(
        AuditLogManager::with_config(&audit_config(), Some(pool))
            .await
            .unwrap(),
    );
    let app = atest::init_service(
        App::new()
            .app_data(web::Data::new(HealthProbes(vec![health::audit_probe(
                Some(manager),
            )])))
            .configure(health::configure),
    )
    .await;
    for (permission, expected, state) in [
        (
            "GRANT INSERT ON mp_audit.audit_log TO mp_audit_app",
            200,
            "ok",
        ),
        (
            "REVOKE USAGE ON mp_audit.audit_log_id_seq FROM mp_audit_app",
            503,
            "down",
        ),
        (
            "GRANT USAGE ON mp_audit.audit_log_id_seq TO mp_audit_app",
            200,
            "ok",
        ),
        (
            "REVOKE INSERT ON mp_audit.audit_log FROM mp_audit_app",
            503,
            "down",
        ),
        (
            "GRANT INSERT ON mp_audit.audit_log TO mp_audit_app",
            200,
            "ok",
        ),
    ] {
        admin.batch_execute(permission).unwrap();
        let request = atest::TestRequest::get()
            .uri("/api/v1/health/ready")
            .to_request();
        let response = atest::call_service(&app, request).await;
        assert_eq!(response.status().as_u16(), expected);
        let body: serde_json::Value = atest::read_body_json(response).await;
        assert_eq!(body["checks"]["audit"]["status"], state);
    }
}

/// The real server process exits at audit initialization when the write grant is absent.
#[tokio::test]
async fn should_exit_before_serving_without_audit_append_permission() {
    let (mut admin, url, _) = fixture();
    record_fixture_migrations(&mut admin);
    admin
        .batch_execute("REVOKE INSERT ON mp_audit.audit_log FROM mp_audit_app")
        .unwrap();
    let gate_url = url.clone();
    tokio::task::spawn_blocking(move || {
        mp_migrations::runner::assert_no_pending(&gate_url).unwrap();
        mp_migrations::runner::assert_serving_role(&gate_url).unwrap();
    })
    .await
    .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let locale_dir = dir.path().join("locales");
    fs::create_dir(&locale_dir).unwrap();
    for name in ["zh-CN.toml", "en-US.toml", "ja-JP.toml"] {
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("locales")
                .join(name),
            locale_dir.join(name),
        )
        .unwrap();
    }
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_mp-server"));
    command
        .env_clear()
        .current_dir(dir.path())
        .env("DATABASE_URL", url)
        .env(
            "CASBIN_MODEL_PATH",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("casbin/model.conf"),
        )
        .env("MP_ROLE", "api")
        .env("AUDIT_BACKEND", "db")
        .env("APP__AUDIT__ENABLED", "true")
        .args(["serve", "--host", "127.0.0.1", "--port", "0"])
        .kill_on_drop(true);
    for name in [
        "DYLD_LIBRARY_PATH",
        "DYLD_FALLBACK_LIBRARY_PATH",
        "LD_LIBRARY_PATH",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let result = tokio::time::timeout(Duration::from_secs(8), command.output())
        .await
        .expect("audit startup gate stopped the process")
        .unwrap();
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success());
    assert!(error.contains("audit initialization failed"), "{error}");
}
