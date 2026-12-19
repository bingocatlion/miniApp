//! Isolated database and API process shared by readiness contracts.

use diesel::{
    connection::SimpleConnection, sql_query, sql_types::Text, Connection, PgConnection, RunQueryDsl,
};
use std::{fs, path::Path};

use super::pg_test_db;

/// Opens a restricted serving database whose schema and migration receipts agree.
pub fn serving_database(label: &str) -> String {
    let url = pg_test_db::fresh_database_url(label);
    let mut admin = PgConnection::establish(&url).unwrap();
    // The serving login reads policies and assumes the identity role for the
    // startup catalog lookup and seed. Keep it separate from database ownership.
    admin
        .batch_execute(concat!(
            "DO $$ BEGIN CREATE ROLE mp_adapter_probe_contract LOGIN; ",
            "EXCEPTION WHEN duplicate_object OR unique_violation THEN NULL; END $$; ",
            "GRANT mp_identity_readonly, mp_identity_app TO mp_adapter_probe_contract; ",
            "CREATE TABLE public.__diesel_schema_migrations (",
            "version varchar(50) PRIMARY KEY, run_on timestamp NOT NULL DEFAULT now()); ",
            "GRANT SELECT ON public.__diesel_schema_migrations TO mp_adapter_probe_contract;"
        ))
        .unwrap();
    for (path, _) in mp_migrations::embedded::EMBEDDED_FILES {
        let Some((set, name)) = path
            .strip_suffix("/up.sql")
            .and_then(|name| name.split_once('/'))
        else {
            continue;
        };
        if set == "im" && !cfg!(feature = "im") {
            continue;
        }
        sql_query("INSERT INTO public.__diesel_schema_migrations(version) VALUES ($1)")
            .bind::<Text, _>(name.split_once('_').unwrap().0.replace('-', ""))
            .execute(&mut admin)
            .unwrap();
    }
    let mut runtime = reqwest::Url::parse(&url).unwrap();
    runtime.set_username("mp_adapter_probe_contract").unwrap();
    runtime.set_password(None).unwrap();
    runtime.to_string()
}

/// Boots the isolated API process with the selected adapter settings.
pub fn spawn_server(
    directory: &Path,
    database_url: &str,
    port: u16,
    adapter_env: &[(&str, &str)],
) -> tokio::process::Child {
    let project = Path::new(env!("CARGO_MANIFEST_DIR"));
    let locales = directory.join("locales");
    fs::create_dir(&locales).unwrap();
    for name in ["zh-CN.toml", "en-US.toml", "ja-JP.toml"] {
        fs::copy(project.join("locales").join(name), locales.join(name)).unwrap();
    }
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_mp-server"));
    command
        .env_clear()
        .current_dir(directory)
        .env("DATABASE_URL", database_url)
        .env("CASBIN_MODEL_PATH", project.join("casbin/model.conf"))
        .env("MP_ROLE", "api")
        .env("AUDIT_BACKEND", "none")
        .env("STORAGE_BACKEND", "local")
        .envs(adapter_env.iter().copied())
        .args(["--log-level", "debug"])
        .args(["serve", "--host", "127.0.0.1", "--port", &port.to_string()])
        .stdout(fs::File::create(directory.join("stdout.log")).unwrap())
        .stderr(fs::File::create(directory.join("stderr.log")).unwrap())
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
    command.spawn().unwrap()
}
