//! SQL audit of tenant transactions (feature `tenant-audit`, f2 tasks 7.3 / 7.4, design §4).
//!
//! A diesel `Instrumentation` captures every statement a connection runs inside a [`super::tenant_tx::TenantTx`]
//! transaction; `pg_query` parses them so callers can assert on write targets (system transactions may only write
//! the whitelist) and on tenant predicates. Enabled in this crate's tests (self dev-dependency) and optionally in
//! staging; production builds do not carry the parser.

use diesel::connection::{Connection, Instrumentation, InstrumentationEvent};
use diesel::pg::PgConnection;
use std::sync::{Arc, Mutex};

/// Statements captured on one connection between [`SqlCapture::install`] and [`SqlCapture::finish`].
pub struct SqlCapture {
    statements: Arc<Mutex<Vec<String>>>,
}

impl SqlCapture {
    /// Installs the capturing instrumentation on `conn` (replacing none: pooled connections carry no other one).
    pub fn install(conn: &mut PgConnection) -> Self {
        let statements: Arc<Mutex<Vec<String>>> = Arc::default();
        let sink = statements.clone();
        conn.set_instrumentation(move |event: InstrumentationEvent<'_>| {
            if let InstrumentationEvent::StartQuery { query, .. } = event {
                if let Ok(mut v) = sink.lock() {
                    v.push(query.to_string());
                }
            }
        });
        Self { statements }
    }

    /// Removes the instrumentation and returns the captured statements in execution order.
    pub fn finish(self, conn: &mut PgConnection) -> Vec<String> {
        conn.set_instrumentation(None::<Box<dyn Instrumentation>>);
        std::mem::take(&mut *self.statements.lock().unwrap_or_else(|p| p.into_inner()))
    }
}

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
    statements.iter().find_map(|stmt| {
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
