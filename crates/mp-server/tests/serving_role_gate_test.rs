//! f2 task 7.6 (`tenant-isolation` spec「应用永不以表属主连接」): the startup role assertion called by `main` refuses
//! superusers and members of the table owner, and accepts a plain application login.
//!
//!   scripts/migrate/test-env.sh run -- cargo test -p mp-server --test serving_role_gate_test

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use mp_server::migration_gate::assert_serving_role;

/// `url` with its user replaced (test-env PostgreSQL trusts local connections).
fn as_user(url: &str, user: &str) -> String {
    let (scheme, rest) = url.split_once("://").expect("postgres url");
    let host = rest.rsplit_once('@').map(|(_, h)| h).unwrap_or(rest);
    format!("{scheme}://{user}@{host}")
}

/// Fresh migrated database where `mp_migrator` owns `mp_platform.async_job`, plus two login roles.
fn setup(tag: &str) -> (String, String, String) {
    let url = pg_test_db::fresh_database_url(&format!("serving_role_{tag}"));
    let owner_login = format!("t76_owner_{tag}");
    let app_login = format!("t76_app_{tag}");
    let mut conn = PgConnection::establish(&url).expect("connect as superuser");
    conn.batch_execute(&format!(
        "ALTER TABLE mp_platform.async_job OWNER TO mp_migrator; \
         DO $$ BEGIN \
           IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{owner_login}') THEN CREATE ROLE {owner_login} LOGIN; END IF; \
           IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{app_login}') THEN CREATE ROLE {app_login} LOGIN; END IF; \
         END $$; \
         GRANT mp_migrator TO {owner_login}; \
         GRANT mp_platform_app TO {app_login};"
    ))
    .expect("prepare roles");
    let owner = as_user(&url, &owner_login);
    let app = as_user(&url, &app_login);
    (url, owner, app)
}

#[test]
fn should_fail_startup_when_connection_role_owns_tables() {
    let (superuser, owner, _) = setup("owner");
    let err = assert_serving_role(&owner).expect_err("owner member must be refused");
    assert_eq!(err.exit_code, 1);
    assert!(
        err.message.contains("connection role must not own tables"),
        "{err:?}"
    );
    assert!(err.message.contains("mp_migrator"), "{err:?}");

    let err = assert_serving_role(&superuser).expect_err("superuser must be refused");
    assert!(err.message.contains("is a superuser"), "{err:?}");
}

#[test]
fn application_login_may_serve() {
    let (_, _, app) = setup("app");
    assert_serving_role(&app).expect("plain application role serves");
}
