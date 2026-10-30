//! Local bootstrap SQL (ops/cicd-and-migrations.md §6.1): run by a superuser, idempotent, creates only mp objects.

/// Statements for the admin connection (cluster level): roles. `CREATE DATABASE` cannot run in a DO block, so the
/// caller checks `pg_database` and runs [`create_database`] or [`adopt_database`] separately.
pub fn cluster_statements(login_password: &str) -> Vec<String> {
    let pw = login_password.replace('\'', "''");
    vec![
        "DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'mp_migrator') THEN CREATE ROLE mp_migrator NOLOGIN CREATEROLE; END IF; END $$".into(),
        format!("DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'mp_migrate_local') THEN CREATE ROLE mp_migrate_local LOGIN PASSWORD '{pw}'; END IF; END $$"),
        "GRANT mp_migrator TO mp_migrate_local".into(),
        format!("DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'mp_service_local') THEN CREATE ROLE mp_service_local LOGIN PASSWORD '{pw}'; END IF; END $$"),
    ]
}

/// `CREATE DATABASE mp_platform OWNER mp_migrator`.
pub fn create_database() -> String {
    format!(
        "CREATE DATABASE {} OWNER {}",
        crate::LOCAL_DATABASE,
        crate::MIGRATOR_ROLE
    )
}

/// An existing `mp_platform` (e.g. created by the container entrypoint) is handed to the migrator, which then owns
/// the `public` schema (`pg_database_owner`) and may create schemas.
pub fn adopt_database() -> String {
    format!(
        "ALTER DATABASE {} OWNER TO {}",
        crate::LOCAL_DATABASE,
        crate::MIGRATOR_ROLE
    )
}

/// Statements inside `mp_platform` as superuser: the extension migration 0005 uses (trusted, so this only saves the
/// migrator the CREATE when a superuser is at hand).
pub fn database_statements() -> Vec<String> {
    vec!["CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public".into()]
}

/// Drop statements of `reset-local`: only the platform database.
pub fn reset_statements() -> Vec<String> {
    vec![format!(
        "DROP DATABASE IF EXISTS {} WITH (FORCE)",
        crate::LOCAL_DATABASE
    )]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_create_roles_idempotently_with_migrator_owning_and_login_as_member() {
        let s = cluster_statements("pw'1").join("\n");
        assert!(
            s.contains("rolname = 'mp_migrator'")
                && s.contains("CREATE ROLE mp_migrator NOLOGIN CREATEROLE")
        );
        assert!(
            s.contains("rolname = 'mp_migrate_local'")
                && s.contains("CREATE ROLE mp_migrate_local LOGIN")
        );
        assert!(s.contains("PASSWORD 'pw''1'"), "password is SQL-quoted");
        assert!(s.contains("GRANT mp_migrator TO mp_migrate_local"));
        assert!(
            s.contains("CREATE ROLE mp_service_local LOGIN")
                && !s.contains("GRANT mp_migrator TO mp_service_local"),
            "the service login is never the owner"
        );
        assert!(
            !s.to_uppercase().contains("SUPERUSER"),
            "no role gets superuser"
        );
    }

    #[test]
    fn should_create_or_adopt_the_platform_database_owned_by_the_migrator() {
        assert_eq!(
            create_database(),
            "CREATE DATABASE mp_platform OWNER mp_migrator"
        );
        assert_eq!(
            adopt_database(),
            "ALTER DATABASE mp_platform OWNER TO mp_migrator"
        );
    }

    #[test]
    fn should_pre_create_pg_trgm() {
        assert_eq!(
            database_statements(),
            vec!["CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public".to_string()]
        );
    }

    #[test]
    fn should_reset_only_the_platform_database() {
        assert_eq!(
            reset_statements(),
            vec!["DROP DATABASE IF EXISTS mp_platform WITH (FORCE)".to_string()]
        );
    }
}
