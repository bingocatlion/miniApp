//! SQL audit of tenant transactions (feature `tenant-audit`, f2 tasks 7.3 / 7.4, design §4).
//!
//! A diesel `Instrumentation` captures every statement a connection runs inside a [`super::tenant_tx::TenantTx`]
//! transaction; `pg_query` parses them so callers can assert on write targets (system transactions may only write
//! the whitelist) and on tenant predicates. Enabled in this crate's tests (self dev-dependency) and optionally in
//! staging; production builds do not carry the parser.

use diesel::connection::{Connection, InstrumentationEvent};
use diesel::pg::PgConnection;
use std::sync::{Arc, Mutex};

/// Captured statements of one connection, shared by nested captures (`run_system` inside
/// `assert_tenant_predicate!`).
type Sink = Arc<Mutex<Vec<String>>>;

/// Active sinks by connection address (a pooled connection keeps its address across checkouts).
fn sinks() -> &'static Mutex<std::collections::HashMap<usize, Sink>> {
    static SINKS: std::sync::OnceLock<Mutex<std::collections::HashMap<usize, Sink>>> =
        std::sync::OnceLock::new();
    SINKS.get_or_init(Default::default)
}

/// Statements captured on one connection between [`SqlCapture::install`] and [`SqlCapture::finish`].
///
/// The outermost capture owns the instrumentation; a nested capture on the same connection reuses it and only
/// returns the statements recorded after it started.
pub struct SqlCapture {
    key: usize,
    sink: Sink,
    start: usize,
    owner: bool,
}

impl SqlCapture {
    /// Starts capturing on `conn` (or joins the capture already active on it).
    pub fn install(conn: &mut PgConnection) -> Self {
        let key = conn as *const PgConnection as usize;
        let mut map = sinks().lock().unwrap_or_else(|p| p.into_inner());
        if let Some(sink) = map.get(&key) {
            let start = sink.lock().map(|v| v.len()).unwrap_or(0);
            return Self {
                key,
                sink: sink.clone(),
                start,
                owner: false,
            };
        }
        let sink: Sink = Arc::default();
        map.insert(key, sink.clone());
        let writer = sink.clone();
        conn.set_instrumentation(move |event: InstrumentationEvent<'_>| {
            let entry = match event {
                InstrumentationEvent::StartQuery { query, .. } => Some(query.to_string()),
                InstrumentationEvent::CommitTransaction { depth, .. }
                | InstrumentationEvent::RollbackTransaction { depth, .. }
                    if depth.get() == 1 =>
                {
                    Some(TX_END.to_string())
                }
                event => {
                    crate::db::observe_rls_query(event);
                    None
                }
            };
            if let (Some(entry), Ok(mut v)) = (entry, writer.lock()) {
                v.push(entry);
            }
        });
        Self {
            key,
            sink,
            start: 0,
            owner: true,
        }
    }

    /// Returns the captured statements and restores the query observer after the outermost capture.
    pub fn finish(self, conn: &mut PgConnection) -> Vec<String> {
        let recorded: Vec<String> = self
            .sink
            .lock()
            .map(|v| v.get(self.start..).unwrap_or_default().to_vec())
            .unwrap_or_default();
        if self.owner {
            conn.set_instrumentation(crate::db::observe_rls_query);
            sinks()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&self.key);
        }
        recorded
    }
}

/// Pseudo statement recorded when an outermost transaction commits or rolls back.
pub const TX_END: &str = "-- <transaction end>";

/// Strips diesel's `-- binds: [...]` debug suffix from a captured statement.
fn sql_text(captured: &str) -> &str {
    captured
        .rsplit_once(" -- binds: ")
        .map(|(sql, _)| sql)
        .unwrap_or(captured)
}

/// `schema.table` targets of INSERT / UPDATE / DELETE in `sql` (unqualified names count as `public`).
pub fn dml_targets(captured: &str) -> Result<Vec<String>, String> {
    let parsed = pg_query::parse(sql_text(captured), pg_query::ParserOptions::DEFAULT)
        .map_err(|e| e.to_string())?;
    Ok(parsed
        .dml_tables()
        .into_iter()
        .map(|t| {
            if t.contains('.') {
                t
            } else {
                format!("public.{t}")
            }
        })
        .collect())
}

/// First write target outside `whitelist` among `statements`, if any.
pub fn first_write_outside(statements: &[String], whitelist: &[&str]) -> Option<(String, String)> {
    statements
        .iter()
        .filter(|s| s.as_str() != TX_END)
        .find_map(|stmt| {
            let targets = match dml_targets(stmt) {
                Ok(t) => t,
                // An unparseable statement cannot be proven safe.
                Err(e) => return Some((format!("<unparseable: {e}>"), stmt.clone())),
            };
            targets
                .into_iter()
                .find(|t| !whitelist.contains(&t.as_str()))
                .map(|t| (t, stmt.clone()))
        })
}

/// Marker that exempts a statement from the tenant-predicate check (system / cross-tenant queries).
pub const SYSTEM_MARKER: &str = "/* system */";

const RLS_EXEMPT_JSON: &str =
    include_str!("../../../../../docs/detailed-design/db/rls-exempt.json");

fn qualify(name: &str) -> String {
    if name.contains('.') {
        name.to_string()
    } else {
        format!("public.{name}")
    }
}

/// Tables without a tenant column (`rls-exempt.json` `exempt`), qualified.
fn exempt_tables() -> &'static std::collections::BTreeSet<String> {
    static SET: std::sync::OnceLock<std::collections::BTreeSet<String>> =
        std::sync::OnceLock::new();
    SET.get_or_init(|| {
        let doc: serde_json::Value =
            serde_json::from_str(RLS_EXEMPT_JSON).expect("rls-exempt.json parses");
        doc["exempt"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str())
            .map(qualify)
            .collect()
    })
}

/// Child tables isolated through a parent (`parent_policy`): table → parent key column, when the policy names one
/// (`"<schema>.<parent>(<column>)"`).
fn parent_keys() -> &'static std::collections::BTreeMap<String, String> {
    static MAP: std::sync::OnceLock<std::collections::BTreeMap<String, String>> =
        std::sync::OnceLock::new();
    MAP.get_or_init(|| {
        let doc: serde_json::Value =
            serde_json::from_str(RLS_EXEMPT_JSON).expect("rls-exempt.json parses");
        doc["parent_policy"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(table, policy)| {
                let p = policy.as_str()?;
                let (_, rest) = p.split_once('(')?;
                let (col, _) = rest.split_once(')')?;
                let col = col.trim();
                (!col.is_empty() && col.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
                    .then(|| (qualify(table), col.to_string()))
            })
            .collect()
    })
}

/// Column names referenced by an expression (last name part of each `ColumnRef`), for JOIN conditions, which
/// `ParseResult::filter_columns` does not cover.
fn expr_columns(node: Option<&pg_query::protobuf::Node>, out: &mut Vec<String>) {
    use pg_query::protobuf::node::Node as N;
    let Some(inner) = node.and_then(|n| n.node.as_ref()) else {
        return;
    };
    match inner {
        N::ColumnRef(c) => {
            if let Some(N::String(s)) = c.fields.last().and_then(|f| f.node.as_ref()) {
                out.push(s.sval.clone());
            }
        }
        N::AExpr(e) => {
            expr_columns(e.lexpr.as_deref(), out);
            expr_columns(e.rexpr.as_deref(), out);
        }
        N::BoolExpr(b) => b.args.iter().for_each(|a| expr_columns(Some(a), out)),
        N::TypeCast(t) => expr_columns(t.arg.as_deref(), out),
        N::NullTest(t) => expr_columns(t.arg.as_deref(), out),
        N::FuncCall(f) => f.args.iter().for_each(|a| expr_columns(Some(a), out)),
        N::List(l) => l.items.iter().for_each(|a| expr_columns(Some(a), out)),
        _ => {}
    }
}

/// Columns used in JOIN … ON conditions anywhere in the statement.
fn join_columns(parsed: &pg_query::ParseResult) -> Vec<String> {
    let mut out = Vec::new();
    for (node, ..) in parsed.protobuf.nodes() {
        if let pg_query::NodeRef::JoinExpr(j) = node {
            expr_columns(j.quals.as_deref(), &mut out);
        }
    }
    out
}

/// Tables whose own key is the tenant (`public.tenants.id`).
const TENANT_KEYED_TABLES: &[(&str, &str)] = &[("public.tenants", "id")];

/// Why `stmt` lacks a tenant predicate, or `None` when it is fine.
///
/// SELECT / UPDATE / DELETE touching a tenant table must filter on `tenant_id` (WHERE or JOIN), or on the parent
/// key of a `parent_policy` child table, or carry [`SYSTEM_MARKER`]. INSERTs are left to RLS `WITH CHECK` and
/// `NOT NULL tenant_id`.
pub fn missing_tenant_predicate(stmt: &str) -> Option<String> {
    if stmt.contains(SYSTEM_MARKER) {
        return None;
    }
    let parsed = match pg_query::parse(sql_text(stmt), pg_query::ParserOptions::DEFAULT) {
        Ok(p) => p,
        Err(e) => return Some(format!("unparseable statement: {e}")),
    };
    let kinds = parsed.statement_types();
    if !kinds
        .iter()
        .any(|k| matches!(*k, "SelectStmt" | "UpdateStmt" | "DeleteStmt"))
    {
        return None;
    }
    let tenant_tables: Vec<String> = parsed
        .tables()
        .into_iter()
        .map(|t| qualify(&t))
        // System catalogs: schema-qualified or unqualified (`pg_type` lookups of custom enum OIDs by diesel).
        .filter(|t| {
            !t.starts_with("pg_catalog.")
                && !t.starts_with("information_schema.")
                && !t.starts_with("public.pg_")
        })
        .filter(|t| !exempt_tables().contains(t))
        .collect();
    if tenant_tables.is_empty() {
        return None;
    }
    let joins = join_columns(&parsed);
    let filters: Vec<&str> = parsed
        .filter_columns
        .iter()
        .map(|(_, c)| c.as_str())
        .chain(joins.iter().map(String::as_str))
        .collect();
    if filters.contains(&"tenant_id") {
        return None;
    }
    let all_children_keyed = tenant_tables.iter().all(|t| {
        let key = TENANT_KEYED_TABLES
            .iter()
            .find(|(table, _)| table == t)
            .map(|(_, k)| k.to_string())
            .or_else(|| parent_keys().get(t).cloned());
        key.is_some_and(|key| filters.contains(&key.as_str()))
    });
    if all_children_keyed {
        return None;
    }
    Some(format!(
        "no tenant_id predicate on {}",
        tenant_tables.join(", ")
    ))
}

/// All statements of `stmts` that lack a tenant predicate, with the reason.
///
/// Statements of a system transaction (`TenantTx::run_system`: from its `SET LOCAL ROLE` to the end of the
/// transaction) are cross-tenant by design and exempt, like statements carrying [`SYSTEM_MARKER`].
pub fn statements_missing_tenant_predicate(stmts: &[String]) -> Vec<(String, String)> {
    let mut in_system = false;
    let mut out = Vec::new();
    for s in stmts {
        if s == TX_END {
            in_system = false;
            continue;
        }
        if s.trim_start().starts_with("SET LOCAL ROLE ") {
            in_system = true;
            continue;
        }
        if in_system {
            continue;
        }
        if let Some(why) = missing_tenant_predicate(s) {
            out.push((why, s.clone()));
        }
    }
    out
}

/// Runs `body` with every statement on the single connection of `pool` captured, then panics listing each
/// statement that lacks a tenant predicate (see [`missing_tenant_predicate`]).
///
/// The pool must have `max_size == 1`, so the repository under test uses the captured connection.
#[macro_export]
macro_rules! assert_tenant_predicate {
    ($pool:expr, $body:expr) => {{
        let pool = &$pool;
        assert_eq!(
            pool.max_size(),
            1,
            "assert_tenant_predicate! needs a pool with max_size 1"
        );
        let capture = {
            let mut conn = pool.get().expect("checkout for capture");
            $crate::repository::diesel_impl::sql_audit::SqlCapture::install(&mut conn)
        };
        let out = $body;
        let statements = {
            let mut conn = pool.get().expect("checkout after body");
            capture.finish(&mut conn)
        };
        let missing =
            $crate::repository::diesel_impl::sql_audit::statements_missing_tenant_predicate(
                &statements,
            );
        if !missing.is_empty() {
            let lines: Vec<String> = missing
                .iter()
                .map(|(why, sql)| format!("  - {why}\n    {sql}"))
                .collect();
            panic!(
                "statements without a tenant predicate:\n{}",
                lines.join("\n")
            );
        }
        out
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dml_targets_cover_diesel_and_raw_sql() {
        assert_eq!(
            dml_targets(r#"INSERT INTO "mp_audit"."approval" ("id") VALUES ($1) -- binds: [1]"#)
                .unwrap(),
            vec!["mp_audit.approval"]
        );
        assert_eq!(
            dml_targets("UPDATE tenants SET state = 'active' WHERE id = $1").unwrap(),
            vec!["public.tenants"]
        );
        assert_eq!(
            dml_targets(
                "WITH d AS (DELETE FROM mp_platform.async_job RETURNING 1) SELECT count(*) FROM d"
            )
            .unwrap(),
            vec!["mp_platform.async_job"]
        );
        assert!(dml_targets("SELECT * FROM mp_saas.tenant_plan FOR UPDATE")
            .unwrap()
            .is_empty());
        assert!(dml_targets("SELECT set_config($1, $2, true) AS value")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn tenant_predicate_rules() {
        assert!(missing_tenant_predicate("SELECT * FROM mp_platform.async_job").is_some());
        assert!(missing_tenant_predicate(
            "SELECT * FROM mp_platform.async_job WHERE tenant_id = $1"
        )
        .is_none());
        assert!(missing_tenant_predicate(
            "SELECT j.* FROM mp_platform.async_job j JOIN public.tenants t ON t.id = j.tenant_id WHERE t.state = $1"
        )
        .is_none());
        assert!(
            missing_tenant_predicate("/* system */ SELECT * FROM mp_platform.async_job").is_none()
        );
        assert!(
            missing_tenant_predicate("SELECT * FROM mp_platform.platform_settings").is_none(),
            "exempt"
        );
        assert!(
            missing_tenant_predicate("SELECT * FROM routers WHERE id = 1").is_none(),
            "exempt unqualified"
        );
        assert!(
            missing_tenant_predicate("DELETE FROM mp_platform.async_job WHERE id = $1").is_some()
        );
        assert!(missing_tenant_predicate(
            "INSERT INTO mp_platform.async_job (tenant_id) VALUES ($1)"
        )
        .is_none());
        assert!(missing_tenant_predicate("SELECT set_config($1, $2, true)").is_none());
        assert!(missing_tenant_predicate(
            r#"SELECT "pg_type"."oid" FROM "pg_type" WHERE ("pg_type"."oid" = quote_ident($1)::regtype::oid)"#
        )
        .is_none(), "catalog lookups");
        assert!(
            missing_tenant_predicate("SELECT state FROM public.tenants WHERE id = $1").is_none()
        );
        assert!(missing_tenant_predicate("SELECT * FROM public.tenants").is_some());
        assert!(
            missing_tenant_predicate(
                "SELECT * FROM mp_identity.host_app_admin WHERE host_app_id = $1"
            )
            .is_none(),
            "parent_policy child keyed by its parent"
        );
    }

    #[test]
    fn system_transaction_statements_are_exempt_until_its_end() {
        let stmts: Vec<String> = [
            "SELECT set_config($1, $2, true) AS value",
            "SET LOCAL ROLE mp_ops_readonly",
            "SELECT * FROM mp_platform.async_job",
            TX_END,
            "SELECT * FROM mp_platform.async_job",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let missing = statements_missing_tenant_predicate(&stmts);
        assert_eq!(
            missing.len(),
            1,
            "only the statement after the system transaction"
        );
    }

    #[test]
    fn first_write_outside_whitelist() {
        let stmts = vec![
            "SET LOCAL ROLE mp_audit_worker".to_string(),
            "INSERT INTO mp_audit.audit_log (tenant_id) VALUES ($1)".to_string(),
            "INSERT INTO mp_platform.async_job (tenant_id) VALUES ($1)".to_string(),
        ];
        let (target, _) = first_write_outside(&stmts, &["mp_audit.audit_log"]).unwrap();
        assert_eq!(target, "mp_platform.async_job");
        assert!(first_write_outside(&stmts[..2], &["mp_audit.audit_log"]).is_none());
    }
}
