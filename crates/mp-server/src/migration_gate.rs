//! Startup migration assertion (services/mp-server.md §3 step 6, f2 task 6.14, spec schema-migrations "启动迁移断言").
//!
//! Runs after the database manager is created and before anything binds a port. When a migration compiled into this
//! build is not applied (`db/migrations/core`, plus `db/migrations/im` with the `im` feature), the process exits with
//! code 3 and serves nothing: the `mp-migrate up` job must run first. There is no switch to skip it (mp-server.md §3
//! defines none). Services never migrate; the check needs only read access to `__diesel_schema_migrations`.

/// Process exit code while migrations are pending (`mp_migrations::EXIT_PENDING`).
pub const EXIT_PENDING: i32 = mp_migrations::EXIT_PENDING;

/// Why the server must not start: the process exit code (3 = pending, 1 = any other failure) and a message without
/// the database URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateFailure {
    pub exit_code: i32,
    pub message: String,
}

/// Asserts that no compiled-in migration is pending on `database_url`.
///
/// The migration runner uses a blocking connection (diesel-async wrapper), so it runs on its own OS thread, outside
/// the actix / tokio runtime of the caller.
pub fn assert_no_pending(database_url: &str) -> Result<(), GateFailure> {
    let url = database_url.to_owned();
    let joined = std::thread::Builder::new()
        .name("migration-gate".into())
        .spawn(move || mp_migrations::runner::assert_no_pending(&url))
        .map_err(|e| GateFailure {
            exit_code: 1,
            message: format!("migration assertion thread: {e}"),
        })?
        .join()
        .map_err(|_| GateFailure {
            exit_code: 1,
            message: "migration assertion panicked".into(),
        })?;
    joined.map_err(|e| GateFailure {
        exit_code: e.exit_code(),
        message: e.to_string(),
    })
}

/// Asserts that `database_url` connects as a serving role, not a superuser or table owner (f2 task 7.6,
/// `tenant-isolation` spec「应用永不以表属主连接」): owners and superusers bypass RLS. Exit code 1 on failure.
pub fn assert_serving_role(database_url: &str) -> Result<(), GateFailure> {
    let url = database_url.to_owned();
    let joined = std::thread::Builder::new()
        .name("serving-role-gate".into())
        .spawn(move || mp_migrations::runner::assert_serving_role(&url))
        .map_err(|e| GateFailure {
            exit_code: 1,
            message: format!("serving role assertion thread: {e}"),
        })?
        .join()
        .map_err(|_| GateFailure {
            exit_code: 1,
            message: "serving role assertion panicked".into(),
        })?;
    joined.map_err(|e| GateFailure {
        exit_code: 1,
        message: e.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_use_exit_code_3_for_pending_migrations() {
        assert_eq!(EXIT_PENDING, 3);
    }

    #[test]
    fn should_fail_with_exit_code_1_when_database_unreachable() {
        // Port 1 on loopback: connection refused at once; never a real server.
        let f = assert_no_pending("postgres://mp:x@127.0.0.1:1/mp_platform?sslmode=disable")
            .expect_err("unreachable database");
        assert_eq!(f.exit_code, 1, "{f:?}");
        assert!(!f.message.contains("mp:x@"), "no URL in the message: {f:?}");
    }
}
