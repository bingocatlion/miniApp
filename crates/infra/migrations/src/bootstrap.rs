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

/// Role patterns the local service login joins after `up` (roles.sql leaves memberships to IaC): every domain
/// writer and worker, the operator reader, and the IM writer / worker when the `im` set is installed. Never the
/// owner `mp_migrator` (`mp-migrate check` refuses a service connected as the owner).
pub const SERVICE_ROLE_PATTERNS: &[&str] = &["mp\\_%\\_app", "mp\\_%\\_worker"];

/// Grants the local service login membership in the runtime roles that exist now (run after `up`, idempotent:
/// existing memberships are skipped). Superuser connection on any database (roles are cluster-wide).
pub fn service_membership_statement() -> String {
    let patterns = SERVICE_ROLE_PATTERNS
        .iter()
        .map(|p| format!("rolname LIKE '{p}'"))
        .collect::<Vec<_>>()
        .join(" OR ");
    format!(
        "DO $$ DECLARE r text; BEGIN \
           FOR r IN SELECT rolname FROM pg_roles \
             WHERE ({patterns} OR rolname IN ('mp_ops_readonly', 'ab_im_app', 'ab_im_worker')) \
               AND rolname <> 'mp_migrator' ORDER BY 1 LOOP \
             IF NOT pg_has_role('{svc}', r, 'MEMBER') THEN \
               EXECUTE format('GRANT %I TO {svc}', r); \
             END IF; \
           END LOOP; \
         END $$",
        svc = crate::LOCAL_SERVICE_ROLE
    )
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

    #[test]
    fn should_grant_runtime_roles_but_never_the_owner_to_the_service_login() {
        let s = service_membership_statement();
        assert!(s.contains("rolname LIKE 'mp\\_%\\_app'"), "{s}");
        assert!(s.contains("rolname LIKE 'mp\\_%\\_worker'"), "{s}");
        assert!(s.contains("'mp_ops_readonly', 'ab_im_app', 'ab_im_worker'"));
        assert!(s.contains("rolname <> 'mp_migrator'"));
        assert!(s.contains("GRANT %I TO mp_service_local"));
        assert!(
            s.contains("pg_has_role('mp_service_local', r, 'MEMBER')"),
            "idempotent"
        );
    }
}
