//! Runs the embedded migrations as `mp_migrator` over diesel-async's `AsyncConnectionWrapper` (no libpq), plus the
//! local bootstrap/reset, `status`, `check` and the service startup assertion. Raw SQL here is limited to role
//! switching, catalog reads and the embedded ops scripts.

use std::collections::BTreeSet;

use diesel::connection::SimpleConnection;
use diesel::migration::{Migration, MigrationSource};
use diesel::pg::Pg;
use diesel::sql_types::{BigInt, Bool, Text};
use diesel::{Connection, QueryableByName, RunQueryDsl};
use diesel_async::async_connection_wrapper::AsyncConnectionWrapper;
use diesel_async::AsyncPgConnection;
use diesel_migrations::{embed_migrations, EmbeddedMigrations, MigrationHarness};

use crate::{bootstrap, embedded, guard, lock, rls, LOCAL_DATABASE, MIGRATOR_ROLE};

/// Blocking connection over diesel-async (tokio-postgres underneath; no libpq).
pub type Conn = AsyncConnectionWrapper<AsyncPgConnection, TimedRuntime>;

/// Current-thread tokio runtime with IO **and timers** for [`Conn`]: diesel-async's default enables IO only, so a URL
/// carrying libpq `connect_timeout` panicked inside tokio-postgres ("timers are disabled").
pub struct TimedRuntime(tokio::runtime::Runtime);

impl diesel_async::async_connection_wrapper::BlockOn for TimedRuntime {
    fn block_on<F>(&self, f: F) -> F::Output
    where
        F: std::future::Future,
    {
        self.0.block_on(f)
    }

    fn get_runtime() -> Self {
        Self(
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build migration runtime"),
        )
    }
}

/// `db/migrations/core` (0000+), always compiled in.
pub static CORE: EmbeddedMigrations = embed_migrations!("../../../db/migrations/core");
/// `db/migrations/im` (0100+ `ab_im`), only with the `im` feature.
#[cfg(feature = "im")]
pub static IM: EmbeddedMigrations = embed_migrations!("../../../db/migrations/im");

/// Which migration sets `up` runs (`mp-migrate up --set core|core,im`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationSet {
    Core,
    CoreIm,
}

impl MigrationSet {
    /// Parses `core` or `core,im`.
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "core" => Ok(Self::Core),
            "core,im" => Ok(Self::CoreIm),
            other => Err(format!(
                "unknown migration set {other}; expected core or core,im"
            )),
        }
    }

    /// Every set compiled into this build: what `check`, `status` and the startup assertion count as pending.
    pub fn compiled() -> Self {
        if cfg!(feature = "im") {
            Self::CoreIm
        } else {
            Self::Core
        }
    }

    /// The diesel source of this set; `core,im` needs a build with the `im` feature.
    pub fn source(self) -> Result<Sets, RunError> {
        match self {
            Self::Core => Ok(Sets(vec![&CORE])),
            #[cfg(feature = "im")]
            Self::CoreIm => Ok(Sets(vec![&CORE, &IM])),
            #[cfg(not(feature = "im"))]
            Self::CoreIm => Err(RunError::Db(
                "--set core,im needs a build with the `im` feature (cargo build -p mp-migrate --features im)".into(),
            )),
        }
    }
}

/// Several embedded sets run as one diesel source (versions are unique across sets: core 0000–0099, im 0100+).
pub struct Sets(Vec<&'static EmbeddedMigrations>);

impl MigrationSource<Pg> for Sets {
    fn migrations(&self) -> diesel::migration::Result<Vec<Box<dyn Migration<Pg>>>> {
        let mut all = Vec::new();
        for s in &self.0 {
            all.extend(MigrationSource::<Pg>::migrations(*s)?);
        }
        Ok(all)
    }
}

impl Sets {
    /// `(version, name)` of every migration, in order.
    pub fn names(&self) -> Result<Vec<(String, String)>, RunError> {
        Ok(MigrationSource::<Pg>::migrations(self)
            .map_err(db)?
            .iter()
            .map(|m| (m.name().version().to_string(), m.name().to_string()))
            .collect())
    }
}

/// Runner failure.
#[derive(Debug)]
pub enum RunError {
    /// The hash gate refused (nothing ran).
    Lock(crate::lock::LockError),
    /// A local-only command got a shared target.
    Guard(crate::guard::GuardError),
    /// Connection, SQL or migration error (message only; never the URL).
    Db(String),
    /// `check` found the database not ready: one line per reason; `pending` > 0 maps to exit code 3.
    NotReady {
        pending: usize,
        reasons: Vec<String>,
    },
}

impl RunError {
    /// Process exit code: 3 when migrations are pending (services must not start), 1 otherwise.
    pub fn exit_code(&self) -> i32 {
        match self {
            RunError::NotReady { pending, .. } if *pending > 0 => crate::EXIT_PENDING,
            _ => 1,
        }
    }
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::Lock(e) => write!(f, "migrations.lock.json gate: {e:?}"),
            RunError::Guard(e) => write!(f, "refused target: {e:?}"),
            RunError::Db(m) => write!(f, "database: {m}"),
            RunError::NotReady { reasons, .. } => {
                write!(f, "not ready:")?;
                for r in reasons {
                    write!(f, "\n  {r}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for RunError {}

/// Result of `up`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpReport {
    /// Versions applied by this run (empty when already current).
    pub applied: Vec<String>,
}

/// Observed state of the platform database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub applied: usize,
    /// Names of the compiled-in migrations not yet applied.
    pub pending: Vec<String>,
    /// `mp_*` roles present.
    pub roles: usize,
    /// `mp_*` / `ab_im` schemas not owned by `mp_migrator` (must be empty).
    pub foreign_owned_schemas: Vec<String>,
    /// Tables with row level security enabled in the checked schemas.
    pub rls_tables: usize,
}

pub(crate) fn db<E: std::fmt::Display>(e: E) -> RunError {
    RunError::Db(e.to_string())
}

/// Opens a connection (no URL in errors).
pub fn connect(url: &str) -> Result<Conn, RunError> {
    Conn::establish(url).map_err(db)
}

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

#[derive(QueryableByName)]
struct Name {
    #[diesel(sql_type = Text)]
    name: String,
}

fn count(conn: &mut Conn, sql: &str) -> Result<usize, RunError> {
    let rows: Vec<Count> = diesel::sql_query(sql).load(conn).map_err(db)?;
    Ok(rows
        .first()
        .map_or(0, |r| usize::try_from(r.n).unwrap_or(0)))
}

fn names(conn: &mut Conn, sql: &str) -> Result<Vec<String>, RunError> {
    let rows: Vec<Name> = diesel::sql_query(sql).load(conn).map_err(db)?;
    Ok(rows.into_iter().map(|r| r.name).collect())
}

/// Schemas `check` scans: every `mp_*`, `ab_im` when present, and `public` (kept tables).
const CHECKED_SCHEMAS: &str = "(n.nspname LIKE 'mp\\_%' OR n.nspname IN ('ab_im', 'public'))";

/// Bootstraps the local cluster (superuser `admin_url` on database `postgres`, loopback only).
pub fn bootstrap_local(admin_url: &str, login_password: &str) -> Result<(), RunError> {
    guard::local_target(admin_url, "postgres").map_err(RunError::Guard)?;
    let mut admin = connect(admin_url)?;
    for st in bootstrap::cluster_statements(login_password) {
        admin.batch_execute(&st).map_err(db)?;
    }
    let exists = count(
        &mut admin,
        &format!("SELECT count(*) AS n FROM pg_database WHERE datname = '{LOCAL_DATABASE}'"),
    )?;
    let st = if exists == 0 {
        bootstrap::create_database()
    } else {
        bootstrap::adopt_database()
    };
    admin.batch_execute(&st).map_err(db)?;
    let mut mp =
        connect(&guard::with_database(admin_url, LOCAL_DATABASE).map_err(RunError::Guard)?)?;
    for st in bootstrap::database_statements() {
        mp.batch_execute(&st).map_err(db)?;
    }
    tracing::info!(
        database = LOCAL_DATABASE,
        created = exists == 0,
        "local bootstrap done"
    );
    Ok(())
}

/// Gate, then the pending migrations of `set` as `mp_migrator`, then `roles.sql` and `rls.sql`.
pub fn up(url: &str, set: MigrationSet) -> Result<UpReport, RunError> {
    lock::verify(embedded::EMBEDDED_FILES, embedded::LOCK_JSON).map_err(RunError::Lock)?;
    let source = set.source()?;
    let mut conn = connect(url)?;
    conn.batch_execute(&format!("SET ROLE {MIGRATOR_ROLE}"))
        .map_err(db)?;
    let applied: Vec<String> = conn
        .run_pending_migrations(source)
        .map_err(db)?
        .iter()
        .map(ToString::to_string)
        .collect();
    tracing::info!(applied = applied.len(), "migrations applied");
    apply_roles_and_rls(&mut conn)?;
    Ok(UpReport { applied })
}

/// `roles.sql` then `rls.sql` (both idempotent) on an open connection.
pub fn apply_roles_and_rls(conn: &mut Conn) -> Result<(), RunError> {
    conn.batch_execute(embedded::ROLES_SQL).map_err(db)?;
    conn.batch_execute(embedded::RLS_SQL).map_err(db)?;
    tracing::info!("roles.sql and rls.sql applied");
    Ok(())
}

/// Versions recorded in `__diesel_schema_migrations` (empty when the table does not exist). Read directly instead
/// of through diesel's harness, which would try to create the table: non-owner roles only read it.
fn applied_versions(conn: &mut Conn) -> Result<BTreeSet<String>, RunError> {
    let exists = count(
        conn,
        "SELECT count(*) AS n FROM pg_class WHERE oid = to_regclass('public.__diesel_schema_migrations')",
    )?;
    if exists == 0 {
        return Ok(BTreeSet::new());
    }
    Ok(names(
        conn,
        "SELECT version AS name FROM public.__diesel_schema_migrations",
    )?
    .into_iter()
    .collect())
}

/// Names of the migrations of `set` that are not applied.
pub fn pending(conn: &mut Conn, set: MigrationSet) -> Result<Vec<String>, RunError> {
    let applied = applied_versions(conn)?;
    Ok(set
        .source()?
        .names()?
        .into_iter()
        .filter(|(v, _)| !applied.contains(v))
        .map(|(_, n)| n)
        .collect())
}

/// Reads applied/pending migrations (compiled-in sets), roles, schema owners and RLS coverage counts.
pub fn status(url: &str) -> Result<Status, RunError> {
    let mut conn = connect(url)?;
    status_on(&mut conn)
}

fn status_on(conn: &mut Conn) -> Result<Status, RunError> {
    let applied = applied_versions(conn)?.len();
    let pending = pending(conn, MigrationSet::compiled())?;
    let roles = count(
        conn,
        "SELECT count(*) AS n FROM pg_roles WHERE rolname LIKE 'mp\\_%'",
    )?;
    let foreign_owned_schemas = names(
        conn,
        &format!(
            "SELECT n.nspname AS name FROM pg_namespace n JOIN pg_roles r ON r.oid = n.nspowner \
             WHERE (n.nspname LIKE 'mp\\_%' OR n.nspname = 'ab_im') AND r.rolname <> '{MIGRATOR_ROLE}' ORDER BY 1"
        ),
    )?;
    let rls_tables = count(
        conn,
        &format!(
            "SELECT count(*) AS n FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE {CHECKED_SCHEMAS} AND c.relrowsecurity"
        ),
    )?;
    Ok(Status {
        applied,
        pending,
        roles,
        foreign_owned_schemas,
        rls_tables,
    })
}

#[derive(QueryableByName)]
struct TableRow {
    #[diesel(sql_type = Text)]
    name: String,
    #[diesel(sql_type = Bool)]
    rls: bool,
    #[diesel(sql_type = Text)]
    policies: String,
}

/// Every table and partition of the checked schemas with its RLS state and policy names.
fn tables(conn: &mut Conn) -> Result<Vec<rls::TableInfo>, RunError> {
    let rows: Vec<TableRow> = diesel::sql_query(format!(
        "SELECT n.nspname || '.' || c.relname AS name, c.relrowsecurity AS rls, \
                coalesce((SELECT string_agg(p.polname, ',' ORDER BY p.polname) FROM pg_policy p WHERE p.polrelid = c.oid), '') AS policies \
           FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
          WHERE {CHECKED_SCHEMAS} AND c.relkind IN ('r', 'p') \
            AND NOT (n.nspname = 'public' AND c.relname = '__diesel_schema_migrations') \
            AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.deptype = 'e') \
          ORDER BY 1"
    ))
    .load(conn)
    .map_err(db)?;
    Ok(rows
        .into_iter()
        .map(|r| rls::TableInfo {
            name: r.name,
            rls_enabled: r.rls,
            policies: r
                .policies
                .split(',')
                .filter(|p| !p.is_empty())
                .map(str::to_string)
                .collect(),
        })
        .collect())
}

/// Reasons the connecting role may not serve: superuser, or owner (member of the owner) of a checked table.
fn owner_reasons(conn: &mut Conn) -> Result<Vec<String>, RunError> {
    let mut out = Vec::new();
    let me = names(conn, "SELECT current_user::text AS name")?
        .pop()
        .unwrap_or_default();
    if count(
        conn,
        "SELECT count(*) AS n FROM pg_roles WHERE rolname = current_user AND rolsuper",
    )? > 0
    {
        out.push(format!(
            "connection role must not own tables: {me} is a superuser (bypasses RLS)"
        ));
    }
    let owners = names(
        conn,
        &format!(
            "SELECT DISTINCT r.rolname::text AS name FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
               JOIN pg_roles r ON r.oid = c.relowner \
              WHERE {CHECKED_SCHEMAS} AND c.relkind IN ('r', 'p') AND pg_has_role(current_user, c.relowner, 'MEMBER') \
                AND NOT (SELECT rolsuper FROM pg_roles WHERE rolname = current_user) ORDER BY 1"
        ),
    )?;
    if !owners.is_empty() {
        out.push(format!(
            "connection role must not own tables: {me} is (a member of) the owner {} (owners bypass RLS; no FORCE)",
            owners.join(",")
        ));
    }
    Ok(out)
}

/// Readiness (`mp-migrate check`): lock gate, pending = 0, every `mp_*`/`ab_im` schema owned by `mp_migrator`, RLS
/// coverage against `rls-exempt.json`, and the connecting role is neither the owner nor a superuser.
pub fn check(url: &str) -> Result<Status, RunError> {
    lock::verify(embedded::EMBEDDED_FILES, embedded::LOCK_JSON).map_err(RunError::Lock)?;
    let exemptions = rls::Exemptions::embedded().map_err(RunError::Db)?;
    let mut conn = connect(url)?;
    let s = status_on(&mut conn)?;
    let mut reasons = Vec::new();
    if !s.pending.is_empty() {
        reasons.push(format!(
            "pending={}: {}",
            s.pending.len(),
            s.pending.join(",")
        ));
    }
    if !s.foreign_owned_schemas.is_empty() {
        reasons.push(format!(
            "schemas not owned by {MIGRATOR_ROLE}: {}",
            s.foreign_owned_schemas.join(",")
        ));
    }
    let present: BTreeSet<String> = names(
        &mut conn,
        &format!("SELECT n.nspname::text AS name FROM pg_namespace n WHERE {CHECKED_SCHEMAS}"),
    )?
    .into_iter()
    .collect();
    reasons.extend(rls::coverage(&tables(&mut conn)?, &exemptions, &present));
    reasons.extend(owner_reasons(&mut conn)?);
    if reasons.is_empty() {
        Ok(s)
    } else {
        Err(RunError::NotReady {
            pending: s.pending.len(),
            reasons,
        })
    }
}

/// Service startup assertion (mp-server.md §3 step 6): `Err` with exit code 3 when any compiled-in migration is
/// pending. Needs only read access to `__diesel_schema_migrations` (granted to PUBLIC by roles.sql).
pub fn assert_no_pending(url: &str) -> Result<(), RunError> {
    let mut conn = connect(url)?;
    assert_no_pending_on(&mut conn)
}

/// [`assert_no_pending`] on an open connection.
pub fn assert_no_pending_on(conn: &mut Conn) -> Result<(), RunError> {
    let p = pending(conn, MigrationSet::compiled())?;
    if p.is_empty() {
        Ok(())
    } else {
        Err(RunError::NotReady {
            pending: p.len(),
            reasons: vec![format!("pending={}: {}", p.len(), p.join(","))],
        })
    }
}

/// Service startup assertion (`tenant-isolation` spec「应用永不以表属主连接」, f2 task 7.6): the connecting role is
/// neither a superuser nor (a member of) the owner of a checked table. Fails with exit code 1.
pub fn assert_serving_role(url: &str) -> Result<(), RunError> {
    let mut conn = connect(url)?;
    let reasons = owner_reasons(&mut conn)?;
    if reasons.is_empty() {
        Ok(())
    } else {
        Err(RunError::NotReady {
            pending: 0,
            reasons,
        })
    }
}

/// Drops only `mp_platform` (superuser `admin_url` on database `postgres`, loopback only).
/// After `up`: makes the local service login a member of every runtime role (`bootstrap::SERVICE_ROLE_PATTERNS`),
/// as IaC does in deployments. Loopback superuser only; returns the number of roles the login is now a member of.
pub fn grant_local_service(admin_url: &str) -> Result<usize, RunError> {
    guard::local_target(admin_url, "postgres").map_err(RunError::Guard)?;
    let mut admin = connect(admin_url)?;
    admin
        .batch_execute(&bootstrap::service_membership_statement())
        .map_err(db)?;
    let n = count(
        &mut admin,
        &format!(
            "SELECT count(*) AS n FROM pg_auth_members m JOIN pg_roles s ON s.oid = m.member \
             WHERE s.rolname = '{}'",
            crate::LOCAL_SERVICE_ROLE
        ),
    )?;
    tracing::info!(
        role = crate::LOCAL_SERVICE_ROLE,
        memberships = n,
        "local service memberships granted"
    );
    Ok(n)
}

pub fn reset_local(admin_url: &str) -> Result<(), RunError> {
    guard::local_target(admin_url, "postgres").map_err(RunError::Guard)?;
    let mut admin = connect(admin_url)?;
    for st in bootstrap::reset_statements() {
        admin.batch_execute(&st).map_err(db)?;
    }
    tracing::info!(database = LOCAL_DATABASE, "local database dropped");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_parse_sets_and_refuse_im_without_the_feature() {
        assert_eq!(MigrationSet::parse("core"), Ok(MigrationSet::Core));
        assert_eq!(MigrationSet::parse("core,im"), Ok(MigrationSet::CoreIm));
        assert!(MigrationSet::parse("im").is_err());
        let core = MigrationSet::Core
            .source()
            .expect("core")
            .names()
            .expect("names");
        let embedded = |prefix: &str| {
            let mut names: Vec<_> = crate::embedded::EMBEDDED_FILES
                .iter()
                .filter_map(|(path, _)| path.strip_prefix(prefix)?.strip_suffix("/up.sql"))
                .collect();
            names.sort_unstable();
            names
        };
        let ordered_names = |migrations: &[(String, String)]| {
            let mut names: Vec<_> = migrations.iter().map(|(_, name)| name.clone()).collect();
            names.sort_unstable();
            names
        };
        assert_eq!(ordered_names(&core), embedded("core/"));
        assert!(core.iter().all(|(_, n)| !n.contains("ab_im")));
        if cfg!(feature = "im") {
            assert_eq!(MigrationSet::compiled(), MigrationSet::CoreIm);
            let all = MigrationSet::CoreIm
                .source()
                .expect("im")
                .names()
                .expect("names");
            let mut expected = embedded("core/");
            expected.extend(embedded("im/"));
            expected.sort_unstable();
            assert_eq!(ordered_names(&all), expected);
        } else {
            assert_eq!(MigrationSet::compiled(), MigrationSet::Core);
            assert!(
                matches!(MigrationSet::CoreIm.source(), Err(RunError::Db(m)) if m.contains("im"))
            );
        }
    }

    #[test]
    fn should_map_pending_to_exit_code_3_and_other_failures_to_1() {
        let pending = RunError::NotReady {
            pending: 1,
            reasons: vec!["pending=1: x".into()],
        };
        assert_eq!(pending.exit_code(), crate::EXIT_PENDING);
        assert_eq!(pending.exit_code(), 3);
        let rls = RunError::NotReady {
            pending: 0,
            reasons: vec!["mp_saas.foo: not isolated".into()],
        };
        assert_eq!(rls.exit_code(), 1);
        assert_eq!(RunError::Db("x".into()).exit_code(), 1);
    }
}
