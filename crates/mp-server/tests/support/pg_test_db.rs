//! Throwaway PostgreSQL databases for repository contract tests (migration S2, decision Q7-A).
//!
//! Replaces the in-memory SQLite pools the upstream contract tests used. Each call creates a fresh
//! database on the server named by `DATABASE_URL` (or `TEST_DATABASE_URL`), applies every
//! `migrations/*/up.sql` in lexical order, and returns a diesel r2d2 pool bound to it. Databases are
//! isolated per call, so tests never observe each other's rows. A test cannot drop its own database (its pool lives
//! until the process ends); instead the first fresh database of every test process reclaims the `mp_t_*` databases
//! of test processes that have exited ([`reclaim_orphan_databases`]; keep them with `MP_TEST_KEEP_DBS=1`).
//!
//! Missing `DATABASE_URL` is a hard failure: these contract tests must not silently pass without a
//! database. Start one with `eval "$(scripts/migrate/test-env.sh up)"`.
//!
//! Load rules (PG-PARITY, 2026-10-28; contract: tests/pg_test_db_harness_contract_test.rs):
//! * Creating and migrating a database is serialized per test process ([`FRESH_DB_GATE`]). Test threads used to
//!   migrate their databases all at once (15 in the storage parity suite); on a starved Docker VM that burst took
//!   15-30 minutes and the pools timed out. The gate covers only setup; the tests themselves still run in parallel.
//! * A pool waits [`POOL_CHECKOUT_FACTOR`] x the libpq `connect_timeout` for a connection, so a slow connect ends
//!   with libpq's own error instead of an r2d2 `Error(None)`.
//! * A pool larger than the server can serve fails before the test starts, and a checkout that times out reports
//!   pool and server state ([`checkout`], [`checkout_within`]).

#![allow(dead_code)]

use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::{Connection, PgConnection};
use mp_server::db::{DbConnection, DbPool};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Serializes database creation + migration within one test process (see the module docs).
static FRESH_DB_GATE: Mutex<()> = Mutex::new(());

/// libpq `connect_timeout` (seconds) added to test URLs that do not set one.
pub const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 10;

/// A pool checkout waits this many libpq connect timeouts: one slow connect plus retries before giving up.
pub const POOL_CHECKOUT_FACTOR: u32 = 3;

/// Connection checkout type of the test pools.
pub type TestConnection = diesel::r2d2::PooledConnection<ConnectionManager<DbConnection>>;

/// Adds libpq `connect_timeout=10` unless the URL sets one: an unreachable test server must fail the test fast
/// instead of hanging the whole suite (P2-IM, observed when the Docker test containers stopped responding).
fn with_connect_timeout(url: String) -> String {
    if url.contains("connect_timeout=") {
        return url;
    }
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}connect_timeout={DEFAULT_CONNECT_TIMEOUT_SECS}")
}

/// libpq `connect_timeout` of a URL (the default when absent or not a number).
fn connect_timeout_of(url: &str) -> Duration {
    let secs = url
        .split(['?', '&'])
        .find_map(|kv| kv.strip_prefix("connect_timeout="))
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(DEFAULT_CONNECT_TIMEOUT_SECS);
    Duration::from_secs(secs.max(1))
}

/// Pool checkout timeout for a database URL: always longer than libpq's `connect_timeout` (PG-PARITY: a 5 s
/// checkout under a 10 s connect timeout gave up before libpq reported anything, hence `Error(None)`).
fn pool_checkout_timeout(url: &str) -> Duration {
    connect_timeout_of(url) * POOL_CHECKOUT_FACTOR
}

/// Server URL for the throwaway PostgreSQL instance.
pub fn server_url() -> String {
    with_connect_timeout(
        std::env::var("TEST_DATABASE_URL")
            .or_else(|_| std::env::var("DATABASE_URL"))
            .expect(
                "DATABASE_URL (or TEST_DATABASE_URL) must point at a throwaway PostgreSQL server; \
             run `eval \"$(scripts/migrate/test-env.sh up)\"`",
            ),
    )
}

/// Replace the database name in a `postgres://.../<db>?...` URL.
fn with_database(url: &str, db: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (url, None),
    };
    let cut = base.rfind('/').expect("database URL must contain a path");
    let mut out = format!("{}/{}", &base[..cut], db);
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    out
}

/// Ordered list of `up.sql` files: `db/migrations/core`, then `db/migrations/im` in builds with feature `im`
/// (f2 design Decision 1 phase 2, task 6.15; ADR-0007 for the im baseline).
///
/// `MP_TEST_MIGRATION_SET=core` forces the core group only, also in `im` builds.
fn migration_files() -> Vec<PathBuf> {
    // MP_TEST_MIGRATIONS_DIR (optional): an alternative migrations directory, used to record RED evidence of
    // schema contract tests against a subset of the migrations without touching the shared tree.
    let roots: Vec<PathBuf> = match std::env::var_os("MP_TEST_MIGRATIONS_DIR") {
        Some(dir) => vec![PathBuf::from(dir)],
        None => {
            let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../db/migrations");
            let mut roots = vec![base.join("core")];
            if cfg!(feature = "im")
                && std::env::var("MP_TEST_MIGRATION_SET").as_deref() != Ok("core")
            {
                roots.push(base.join("im"));
            }
            roots
        }
    };
    let mut files = Vec::new();
    for dir in roots {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&dir)
            .expect("read migrations dir")
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.join("up.sql").is_file())
            .collect();
        dirs.sort();
        files.extend(dirs.into_iter().map(|d| d.join("up.sql")));
    }
    files
}

/// Replace the database name of a URL (exposed for harness contract tests).
pub fn with_database_for_tests(url: &str, db: &str) -> String {
    with_database(url, db)
}

/// Name prefix of every throwaway database this harness creates (see [`fresh_database_url`]).
pub const TEST_DB_PREFIX: &str = "mp_t_";

/// Set to keep every throwaway database (post-mortem debugging); disables [`reclaim_orphan_databases`].
pub const KEEP_DBS_ENV: &str = "MP_TEST_KEEP_DBS";

/// Reclaim runs once per test process, before its first fresh database.
static RECLAIM_ONCE: std::sync::Once = std::sync::Once::new();

/// PID of the test process that created an `mp_t_<label>_<pid>_<nanos>_<counter>` database, if the name has one.
/// The label may contain `_`, so the PID is the third segment from the end.
pub fn owner_pid(name: &str) -> Option<u32> {
    let rest = name.strip_prefix(TEST_DB_PREFIX)?;
    let mut tail = rest.rsplitn(4, '_');
    let counter = tail.next()?;
    let nanos = tail.next()?;
    let pid = tail.next()?;
    tail.next()?; // a label must precede the PID
    if counter.parse::<u64>().is_err() || nanos.parse::<u64>().is_err() {
        return None;
    }
    pid.parse::<u32>().ok()
}

/// Whether a process with this PID exists (`kill -0`). Unknown is treated as alive, so a database is never
/// dropped on a guess.
fn process_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(true)
}

/// Drops the `mp_t_*` databases of test processes that have exited and returns how many were dropped.
///
/// Test pools live until their process ends, so a test cannot drop its own database; without this sweep a pass A
/// left ~60 migrated databases (~1.3 GB of tmpfs in the test VM) behind. Databases of the current process, of
/// live processes, and anything without [`TEST_DB_PREFIX`] are kept. `DROP ... WITH (FORCE)` ends sessions a dead
/// process may have left behind. Disabled by [`KEEP_DBS_ENV`].
pub fn reclaim_orphan_databases() -> usize {
    if std::env::var_os(KEEP_DBS_ENV).is_some() {
        tracing::debug!(env = KEEP_DBS_ENV, "throwaway database reclaim disabled");
        return 0;
    }
    #[derive(diesel::QueryableByName)]
    struct Name {
        #[diesel(sql_type = diesel::sql_types::Text)]
        datname: String,
    }
    let mut admin = match PgConnection::establish(&server_url()) {
        Ok(conn) => conn,
        Err(e) => {
            tracing::warn!(error = %e, "throwaway database reclaim skipped: cannot connect");
            return 0;
        }
    };
    let query = diesel::sql_query("SELECT datname FROM pg_database WHERE starts_with(datname, $1)")
        .bind::<diesel::sql_types::Text, _>(TEST_DB_PREFIX);
    let names: Vec<Name> = match diesel::RunQueryDsl::load::<Name>(query, &mut admin) {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!(error = %e, "throwaway database reclaim skipped: cannot list databases");
            return 0;
        }
    };
    let me = std::process::id();
    let mut dropped = 0;
    for Name { datname } in names {
        let Some(pid) = owner_pid(&datname) else {
            continue;
        };
        if pid == me || process_alive(pid) {
            continue;
        }
        match admin.batch_execute(&format!(
            "DROP DATABASE IF EXISTS \"{datname}\" WITH (FORCE)"
        )) {
            Ok(()) => dropped += 1,
            Err(e) => {
                tracing::warn!(database = %datname, error = %e, "could not drop orphan test database")
            }
        }
    }
    tracing::debug!(
        dropped,
        "reclaimed throwaway databases of exited test processes"
    );
    dropped
}

/// Create a fresh, fully migrated database and return its URL.
pub fn fresh_database_url(label: &str) -> String {
    fresh_database_with(label, false, None)
}

/// Uses the real migration runner and its ledger for contracts that start a service process.
pub fn fresh_database_url_with_runner(label: &str) -> String {
    fresh_database_with(label, true, None)
}

/// Builds the schema immediately before a data migration so contracts can seed legacy rows.
pub fn fresh_database_url_before_migration(label: &str, migration: &str) -> String {
    fresh_database_with(label, false, Some(migration))
}

/// Shares database allocation and fixture post-processing between migration strategies.
fn fresh_database_with(label: &str, use_runner: bool, stop_before: Option<&str>) -> String {
    RECLAIM_ONCE.call_once(|| {
        reclaim_orphan_databases();
    });
    let server = server_url();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let name = format!(
        "mp_t_{}_{}_{}_{}",
        label
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .take(24)
            .collect::<String>()
            .to_lowercase(),
        std::process::id(),
        nanos % 1_000_000_000,
        COUNTER.fetch_add(1, Ordering::SeqCst)
    );
    // A panicking holder only poisons the gate; the next test may still create its database.
    let waited = Instant::now();
    let _gate = FRESH_DB_GATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let started = Instant::now();
    {
        let mut admin =
            PgConnection::establish(&server).expect("connect to PostgreSQL test server");
        admin
            .batch_execute(&format!("CREATE DATABASE \"{name}\""))
            .expect("create throwaway test database");
    }
    let url = with_database(&server, &name);
    let mut conn = PgConnection::establish(&url).expect("connect to throwaway test database");
    if use_runner {
        migrate_with_runner(&url, &name, &mut conn);
    } else {
        let mut files = migration_files();
        if let Some(migration) = stop_before {
            let position = files
                .iter()
                .position(|file| {
                    file.parent()
                        .and_then(Path::file_name)
                        .is_some_and(|name| name == migration)
                })
                .expect("upgrade fixture migration exists");
            files.truncate(position);
        }
        for file in files {
            let sql = std::fs::read_to_string(&file).expect("read migration");
            conn.batch_execute(&sql)
                .unwrap_or_else(|e| panic!("apply {}: {e}", file.display()));
        }
        if std::env::var_os("MP_TEST_MIGRATIONS_DIR").is_none() {
            apply_roles_and_rls(&server, &mut conn);
        }
    }
    bind_default_test_apps(&mut conn);
    // IM code names ab_im tables unqualified; in deployments the ab_im_app / ab_im_worker roles default to
    // `search_path = ab_im, public` (db/roles.sql, ADR-0007). Tests connect as the superuser, so the throwaway
    // database carries the same default (new connections only; set after the migrations ran).
    if cfg!(feature = "im") && std::env::var("MP_TEST_MIGRATION_SET").as_deref() != Ok("core") {
        conn.batch_execute(&format!(
            "ALTER DATABASE \"{name}\" SET search_path = ab_im, public"
        ))
        .expect("set ab_im search_path on the throwaway database");
    }
    tracing::debug!(
        database = %name,
        gate_wait_ms = started.duration_since(waited).as_millis() as u64,
        migrate_ms = started.elapsed().as_millis() as u64,
        "throwaway PostgreSQL test database migrated"
    );
    url
}

/// Prepares the disposable database owner and lets Diesel execute and record each migration.
fn migrate_with_runner(url: &str, name: &str, conn: &mut PgConnection) {
    use mp_migrations::runner::{up, MigrationSet};

    conn.batch_execute(&format!(
        "DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='mp_migrator') THEN
           CREATE ROLE mp_migrator NOLOGIN CREATEROLE;
         END IF; END $$;
         ALTER DATABASE \"{name}\" OWNER TO mp_migrator;
         CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public;"
    ))
    .expect("prepare throwaway migration owner");
    let set = MigrationSet::compiled();
    if let Some(executable) = std::env::var_os("MP_TEST_MIGRATE_BIN") {
        let group = match set {
            MigrationSet::Core => "core",
            MigrationSet::CoreIm => "core,im",
        };
        let status = std::process::Command::new(executable)
            .args(["up", "--set", group, "--url", url])
            .status()
            .expect("start the packaged migration executable");
        assert!(status.success(), "packaged migrations failed with {status}");
        return;
    }
    let url = url.to_owned();
    std::thread::spawn(move || {
        up(&url, set).expect("apply recorded platform migrations");
    })
    .join()
    .expect("recorded migrations finished");
}

/// Server limits for diagnostics: `max_connections=N reserved=R in_use=U` (or why they could not be read).
fn server_connection_summary() -> String {
    #[derive(diesel::QueryableByName)]
    struct Limits {
        #[diesel(sql_type = diesel::sql_types::Integer)]
        max_connections: i32,
        #[diesel(sql_type = diesel::sql_types::Integer)]
        reserved: i32,
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        in_use: i64,
    }
    use diesel::RunQueryDsl;
    let limits = PgConnection::establish(&server_url()).map_err(|e| e.to_string()).and_then(|mut conn| {
        diesel::sql_query(
            "SELECT current_setting('max_connections')::int AS max_connections, \
                    current_setting('superuser_reserved_connections')::int AS reserved, \
                    (SELECT count(*) FROM pg_stat_activity WHERE backend_type = 'client backend') AS in_use",
        )
        .get_result::<Limits>(&mut conn)
        .map_err(|e| e.to_string())
    });
    match limits {
        Ok(l) => format!(
            "max_connections={} reserved={} in_use={}",
            l.max_connections, l.reserved, l.in_use
        ),
        Err(e) => format!("max_connections=unknown (server unreachable: {e})"),
    }
}

/// Fails before the test starts when the server cannot serve `max_size` more connections (instead of an opaque
/// pool timeout in the middle of the test).
fn ensure_server_can_serve(max_size: u32) {
    #[derive(diesel::QueryableByName)]
    struct Free {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        free: i64,
    }
    use diesel::RunQueryDsl;
    let mut conn =
        PgConnection::establish(&server_url()).expect("connect to PostgreSQL test server");
    let free = diesel::sql_query(
        "SELECT (current_setting('max_connections')::int - current_setting('superuser_reserved_connections')::int \
                 - (SELECT count(*) FROM pg_stat_activity WHERE backend_type = 'client backend'))::bigint AS free",
    )
    .get_result::<Free>(&mut conn)
    .expect("read PostgreSQL connection limits")
    .free;
    drop(conn);
    if i64::from(max_size) > free {
        panic!(
            "PostgreSQL test server cannot serve a pool of max_size={max_size}: only {free} connections free ({}); \
             lower the pool size or raise max_connections of the throwaway server",
            server_connection_summary()
        );
    }
}

/// Builds the r2d2 pool of a migrated test database (checkout timeout derived from the URL's connect timeout).
fn build_pool(
    url: String,
    max_size: u32,
    customizer: Option<
        Box<dyn diesel::r2d2::CustomizeConnection<DbConnection, diesel::r2d2::Error>>,
    >,
) -> DbPool {
    let mut builder = Pool::builder()
        .max_size(max_size)
        .min_idle(Some(0))
        .connection_timeout(pool_checkout_timeout(&url));
    if let Some(customizer) = customizer {
        builder = builder.connection_customizer(customizer);
    }
    builder
        .build(ConnectionManager::<DbConnection>::new(url))
        .expect("build PostgreSQL test pool")
}

/// Tenant that owns the default protocol apps of a migrated test database (the upstream default tenant id).
pub const DEFAULT_TEST_TENANT: &str = "00000000-0000-0000-0000-000000000001";

/// Registers the protocol apps the ported upstream fixtures write with (app 0 = column default, the configured
/// default app) to [`DEFAULT_TEST_TENANT`]. Since S4-C02 every IM row needs an app bound to a tenant
/// (ab_im.derive_tenant_id fails closed otherwise); real deployments register apps through provisioning. Skipped
/// when the alignment migrations are absent (MP_TEST_MIGRATIONS_DIR subsets).
/// Applies `db/roles.sql` then `db/rls.sql`, as `mp-migrate up` does after the migrations (f2 task 6.15).
///
/// Roles and role memberships are cluster-wide, so concurrent test processes serialize on an advisory lock taken
/// in the server's admin database (advisory locks are per database).
fn apply_roles_and_rls(server: &str, conn: &mut PgConnection) {
    const ROLES_LOCK: i64 = 7_230_615;
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../db");
    let mut admin = PgConnection::establish(server).expect("connect to PostgreSQL test server");
    admin
        .batch_execute(&format!("SELECT pg_advisory_lock({ROLES_LOCK})"))
        .expect("take roles advisory lock");
    for file in ["roles.sql", "rls.sql"] {
        let sql = std::fs::read_to_string(base.join(file)).expect("read db sql");
        conn.batch_execute(&sql)
            .unwrap_or_else(|e| panic!("apply db/{file}: {e}"));
    }
    admin
        .batch_execute(&format!("SELECT pg_advisory_unlock({ROLES_LOCK})"))
        .expect("release roles advisory lock");
}

fn bind_default_test_apps(conn: &mut PgConnection) {
    let default_app = mp_server::config::get_default_app_id();
    let sql = format!(
        "DO $$ BEGIN IF to_regproc('ab_im.legacy_ab_app_id') IS NOT NULL THEN \
           INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, label, ab_app_id, environment) \
           SELECT '{DEFAULT_TEST_TENANT}'::uuid, a, 'test default app', ab_im.legacy_ab_app_id('{DEFAULT_TEST_TENANT}'::uuid, a), 'sandbox' \
             FROM unnest(ARRAY[0, {default_app}]::bigint[]) AS a ON CONFLICT DO NOTHING; END IF; END $$;"
    );
    conn.batch_execute(&sql).expect("bind default test apps");
}

/// Binds extra protocol apps of a fixture to [`DEFAULT_TEST_TENANT`] (S4-C02: IM rows need a bound app).
pub fn bind_test_apps(pool: &DbPool, app_ids: &[i64]) {
    let mut conn = checkout(pool, "bind test apps");
    for app_id in app_ids {
        conn.batch_execute(&format!(
            "INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, label, ab_app_id, environment) \
             VALUES ('{DEFAULT_TEST_TENANT}', {app_id}, 'test app', ab_im.legacy_ab_app_id('{DEFAULT_TEST_TENANT}', {app_id}), 'sandbox') \
             ON CONFLICT DO NOTHING"
        ))
        .expect("bind test app");
    }
}

/// URL variant that applies `session_replication_role = replica` to every connection (libpq
/// `options`), for code paths that build their own pool from `DATABASE_URL` (e.g. DatabaseManager).
pub fn with_relaxed_foreign_keys(url: &str) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}options=-c%20session_replication_role%3Dreplica")
}

/// Checks a connection out of a test pool within the pool's checkout timeout; see [`checkout_within`].
pub fn checkout(pool: &DbPool, purpose: &str) -> TestConnection {
    checkout_within(pool, purpose, pool.connection_timeout())
}

/// Checks a connection out of a test pool within `timeout`. On failure panics with the purpose, the pool state
/// (`max_size`, open and idle connections) and the server's connection limits, instead of r2d2's `Error(None)`.
pub fn checkout_within(pool: &DbPool, purpose: &str, timeout: Duration) -> TestConnection {
    pool.get_timeout(timeout).unwrap_or_else(|e| {
        let state = pool.state();
        panic!(
            "PostgreSQL test pool could not serve a connection for {purpose:?} within {timeout:?} \
             (pool: max_size={} open={} idle={}; server: {}): {e}",
            pool.max_size(),
            state.connections,
            state.idle_connections,
            server_connection_summary()
        )
    })
}

/// Fresh migrated database wrapped in a diesel r2d2 pool.
pub fn fresh_pool(label: &str, max_size: u32) -> DbPool {
    ensure_server_can_serve(max_size);
    build_pool(fresh_database_url(label), max_size, None)
}

/// Disables foreign-key/trigger enforcement for every pooled connection
/// (`session_replication_role = replica`). Used only by tests ported from SQLite, whose
/// in-memory databases ran with SQLite's default `foreign_keys = OFF`; this keeps the original
/// minimal seed data meaningful against the full PostgreSQL schema. Requires a superuser test role.
#[derive(Debug, Clone, Copy)]
struct ReplicaRoleCustomizer;

impl diesel::r2d2::CustomizeConnection<DbConnection, diesel::r2d2::Error>
    for ReplicaRoleCustomizer
{
    fn on_acquire(&self, conn: &mut DbConnection) -> Result<(), diesel::r2d2::Error> {
        conn.batch_execute("SET session_replication_role = replica")
            .map_err(diesel::r2d2::Error::QueryError)
    }
}

/// Fresh migrated database with SQLite-equivalent FK semantics, after running the original
/// test's setup SQL (its `CREATE TABLE IF NOT EXISTS` statements are no-ops on the migrated
/// schema; its seed rows are inserted).
pub fn fresh_pool_with_setup(label: &str, max_size: u32, setup_sql: &str) -> DbPool {
    ensure_server_can_serve(max_size);
    let pool = build_pool(
        fresh_database_url(label),
        max_size,
        Some(Box::new(ReplicaRoleCustomizer)),
    );
    if !setup_sql.trim().is_empty() {
        let mut conn = checkout(&pool, "run ported test setup SQL");
        conn.batch_execute(setup_sql)
            .expect("run ported test setup SQL");
    }
    pool
}

/// Fresh migrated pool in which every protocol app_id is treated as provisioned for [`DEFAULT_TEST_TENANT`]:
/// `ab_im.app_tenant_id()` registers an unknown app on first use. For backend-neutral contract suites
/// (storage parity) that generate random app ids and cannot provision apps on the Scylla side. Tests of the
/// fail-closed behaviour for unbound apps use [`fresh_pool`] instead.
pub fn fresh_pool_with_auto_registered_apps(label: &str, max_size: u32) -> DbPool {
    let pool = fresh_pool(label, max_size);
    let mut conn = checkout(&pool, "install auto-registering test app binding");
    conn.batch_execute(&format!(
        "CREATE OR REPLACE FUNCTION ab_im.app_tenant_id(p_app_id bigint) RETURNS uuid LANGUAGE plpgsql VOLATILE \
           SECURITY DEFINER SET search_path = ab_im, pg_temp AS $f$ \
         DECLARE v uuid; BEGIN \
           SELECT tenant_id INTO v FROM ab_im.tenant_app_id_mappings WHERE app_id = p_app_id; \
           IF v IS NULL THEN \
             INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, label, ab_app_id, environment) \
             VALUES ('{DEFAULT_TEST_TENANT}', p_app_id, 'auto test app', \
                     ab_im.legacy_ab_app_id('{DEFAULT_TEST_TENANT}', p_app_id), 'sandbox') \
             ON CONFLICT DO NOTHING; \
             SELECT tenant_id INTO v FROM ab_im.tenant_app_id_mappings WHERE app_id = p_app_id; \
           END IF; RETURN v; END $f$;"
    ))
    .expect("install auto-registering test app binding");
    drop(conn);
    pool
}
