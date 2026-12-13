//! Actual CLI/PostgreSQL contracts for the isolated native browser fixture.
#![cfg(all(feature = "diesel-backend", feature = "im"))]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use argon2::{Argon2, PasswordHash, PasswordVerifier};
use diesel::{sql_query, sql_types::Text, Connection, PgConnection, QueryableByName, RunQueryDsl};
use serde_json::Value;
use std::{path::Path, process::Command};

/// Invokes the shipped operator command with only isolated fixture configuration.
fn seed(url: &str, directory: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_mp-server"))
        .current_dir(directory)
        .env_clear()
        .env("RUN_MODE", "development")
        .env("DATABASE_URL", url)
        .env("KMS_BACKEND", "local")
        .env("KMS_LOCAL_KEY_FILE", directory.join("wrapper"))
        .env("KMS_TENANT_KEY_WRAP_REF", "web-im-tenant")
        .env("KMS_HOST_KEY_WRAP_REF", "web-im-host")
        .args(["seed", "standalone-web-im"])
        .output()
        .unwrap()
}

#[derive(QueryableByName)]
struct Account {
    #[diesel(sql_type = Text)]
    user_ref: String,
    #[diesel(sql_type = Text)]
    login_id: String,
    #[diesel(sql_type = Text)]
    password_hash: String,
}

/// The repeatable fixture preserves identities and returns one-time credentials only on creation.
#[test]
fn should_create_three_native_accounts_once_when_seed_is_repeated() {
    // given
    let url = pg_test_db::fresh_database_url("web_im_seed");
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("wrapper"), [0x17; 32]).unwrap();
    // when
    let first = seed(&url, directory.path());
    // then
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let first: Value = serde_json::from_slice(&first.stdout).unwrap();
    let mut conn = PgConnection::establish(&url).unwrap();
    let accounts: Vec<Account> = sql_query("SELECT user_ref, login_id, password_hash FROM mp_auth.mp_user WHERE source='native' ORDER BY login_id")
        .load(&mut conn).unwrap();
    assert_eq!(accounts.len(), 3);
    assert!(first["app_id"].as_i64().unwrap() > 0);
    assert_eq!(first["auth_issuer"], "https://127.0.0.1");
    assert_eq!(first["host_signing_key_hex"].as_str().unwrap().len(), 64);
    for (account, returned) in accounts.iter().zip(first["users"].as_array().unwrap()) {
        assert_eq!(account.login_id, returned["login_id"]);
        assert_eq!(account.user_ref, returned["user_ref"]);
        Argon2::default()
            .verify_password(
                returned["password"].as_str().unwrap().as_bytes(),
                &PasswordHash::new(&account.password_hash).unwrap(),
            )
            .unwrap();
    }
    let repeated = seed(&url, directory.path());
    assert!(
        repeated.status.success(),
        "{}",
        String::from_utf8_lossy(&repeated.stderr)
    );
    let repeated: Value = serde_json::from_slice(&repeated.stdout).unwrap();
    assert_eq!(repeated["tenant_ref"], first["tenant_ref"]);
    assert_eq!(repeated["host_ref"], first["host_ref"]);
    assert_eq!(repeated["host_key"], first["host_key"]);
    assert_eq!(repeated["app_id"], first["app_id"]);
    assert!(repeated.get("host_signing_key_hex").is_none());
    for (old, new) in first["users"]
        .as_array()
        .unwrap()
        .iter()
        .zip(repeated["users"].as_array().unwrap())
    {
        assert_eq!(old["user_ref"], new["user_ref"]);
        assert!(new.get("password").is_none());
    }
    assert_eq!(
        sql_query(
            "SELECT user_ref, login_id, password_hash FROM mp_auth.mp_user WHERE source='native'"
        )
        .load::<Account>(&mut conn)
        .unwrap()
        .len(),
        3
    );
}
