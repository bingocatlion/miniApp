//! RLS coverage rules of `mp-migrate check` (db/schema.md §12, f2 design Decision 3): every table in the checked
//! schemas is class A (`tenant_id uuid NOT NULL`, own policy), class B (parent EXISTS / shared rows, listed in
//! `rls-exempt.json` `parent_policy` or schema.md §12) or class C (`rls-exempt.json` `exempt`). A and B tables must have
//! RLS enabled and the policies `p_tenant_isolation`, `p_worker_all` and `p_ops_read`.

use std::collections::BTreeSet;

use serde::Deserialize;

/// Policies every non-exempt table carries (rls.sql).
pub const REQUIRED_POLICIES: [&str; 3] = ["p_tenant_isolation", "p_worker_all", "p_ops_read"];

/// The child tables of schema.md §12 that use a parent EXISTS policy but are not listed in rls-exempt.json.
pub const SCHEMA_PARENT_TABLES: [&str; 5] = [
    "mp_developer.developer_member",
    "mp_miniapp.miniapp_i18n",
    "mp_auth.openid_mapping",
    "mp_auth.refresh_token",
    "mp_miniapp.scan_report",
];

/// `docs/detailed-design/db/rls-exempt.json`.
#[derive(Debug, Clone, Deserialize)]
pub struct Exemptions {
    pub exempt: Vec<String>,
    pub parent_policy: std::collections::BTreeMap<String, String>,
}

impl Exemptions {
    /// Parses the contract file.
    pub fn parse(json: &str) -> Result<Self, String> {
        serde_json::from_str(json).map_err(|e| format!("rls-exempt.json: {e}"))
    }

    /// The embedded contract file.
    pub fn embedded() -> Result<Self, String> {
        Self::parse(crate::embedded::RLS_EXEMPT_JSON)
    }

    /// Qualified names of the exempt (class C) tables.
    pub fn exempt_tables(&self) -> BTreeSet<String> {
        self.exempt.iter().map(|t| qualify(t)).collect()
    }

    /// Qualified names of the class B tables (`parent_policy` plus schema.md §12).
    pub fn parent_tables(&self) -> BTreeSet<String> {
        self.parent_policy
            .keys()
            .map(|t| qualify(t))
            .chain(SCHEMA_PARENT_TABLES.iter().map(|t| (*t).to_string()))
            .collect()
    }
}

/// `tenants` → `public.tenants`; qualified names unchanged.
pub fn qualify(name: &str) -> String {
    if name.contains('.') {
        name.to_string()
    } else {
        format!("public.{name}")
    }
}

/// One table as observed in the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableInfo {
    /// `schema.table`.
    pub name: String,
    pub rls_enabled: bool,
    pub policies: Vec<String>,
}

/// Returns one failure line per table that is in none of the classes, plus registered tables that do not exist in
/// a checked schema (`present_schemas`).
pub fn coverage(
    tables: &[TableInfo],
    ex: &Exemptions,
    present_schemas: &BTreeSet<String>,
) -> Vec<String> {
    let exempt = ex.exempt_tables();
    let mut out = Vec::new();
    for t in tables {
        if exempt.contains(&t.name) {
            continue;
        }
        let missing: Vec<&str> = REQUIRED_POLICIES
            .iter()
            .copied()
            .filter(|p| !t.policies.iter().any(|q| q == p))
            .collect();
        if !t.rls_enabled || missing.len() == REQUIRED_POLICIES.len() {
            out.push(format!(
                "{}: not isolated (RLS {}, no tenant policy) and not registered in rls-exempt.json",
                t.name,
                if t.rls_enabled { "enabled" } else { "disabled" }
            ));
        } else if !missing.is_empty() {
            out.push(format!(
                "{}: missing RLS policies {}",
                t.name,
                missing.join(",")
            ));
        }
    }
    let names: BTreeSet<&str> = tables.iter().map(|t| t.name.as_str()).collect();
    for registered in exempt.iter().chain(ex.parent_tables().iter()) {
        let schema = registered.split('.').next().unwrap_or_default();
        if present_schemas.contains(schema) && !names.contains(registered.as_str()) {
            out.push(format!(
                "{registered}: registered in rls-exempt.json / schema.md §12 but the table does not exist"
            ));
        }
    }
    out
}

/// The class B tables written out in `rls.sql` (rows `('<schema>', '<table>',` of its VALUES list).
pub fn rls_sql_class_b(rls_sql: &str) -> BTreeSet<String> {
    rls_sql
        .lines()
        .filter_map(|l| {
            let l = l.trim_start();
            let rest = l.strip_prefix("('")?;
            let (schema, rest) = rest.split_once("', '")?;
            let (table, _) = rest.split_once("',")?;
            Some(format!("{schema}.{table}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ex() -> Exemptions {
        Exemptions::parse(r#"{"exempt":["casbin_rule","mp_platform.platform_settings"],"parent_policy":{"tenants":"self"}}"#)
            .expect("json")
    }

    fn table(name: &str, rls: bool, policies: &[&str]) -> TableInfo {
        TableInfo {
            name: name.into(),
            rls_enabled: rls,
            policies: policies.iter().map(|p| (*p).to_string()).collect(),
        }
    }

    fn schemas(s: &[&str]) -> BTreeSet<String> {
        s.iter().map(|x| (*x).to_string()).collect()
    }

    #[test]
    fn should_pass_isolated_and_exempt_tables() {
        let t = [
            table("mp_saas.tenant_domain", true, &REQUIRED_POLICIES),
            table("mp_platform.platform_settings", false, &[]),
            table("public.casbin_rule", false, &[]),
            table("public.tenants", true, &REQUIRED_POLICIES),
        ];
        assert!(coverage(&t, &ex(), &schemas(&["public", "mp_saas", "mp_platform"])).is_empty());
    }

    #[test]
    fn should_name_an_unisolated_unregistered_table() {
        let t = [table("mp_saas.foo", false, &[])];
        let f = coverage(&t, &ex(), &schemas(&["mp_saas"]));
        assert_eq!(f.len(), 1);
        assert!(f[0].starts_with("mp_saas.foo: not isolated"), "{f:?}");
    }

    #[test]
    fn should_report_missing_worker_and_ops_policies_and_absent_registered_tables() {
        let t = [table("mp_saas.bar", true, &["p_tenant_isolation"])];
        let f = coverage(&t, &ex(), &schemas(&["mp_saas", "public"]));
        assert!(
            f.contains(&"mp_saas.bar: missing RLS policies p_worker_all,p_ops_read".to_string()),
            "{f:?}"
        );
        assert!(
            f.iter()
                .any(|l| l.starts_with("public.casbin_rule: registered")),
            "{f:?}"
        );
        assert!(
            f.iter()
                .any(|l| l.starts_with("public.tenants: registered")),
            "{f:?}"
        );
    }

    #[test]
    fn rls_sql_class_b_matches_rls_exempt_json() {
        let ex = Exemptions::embedded().expect("embedded rls-exempt.json");
        assert_eq!(
            rls_sql_class_b(crate::embedded::RLS_SQL),
            ex.parent_tables(),
            "db/rls.sql class B list = rls-exempt.json parent_policy + schema.md §12 child tables"
        );
        assert!(ex.exempt_tables().is_disjoint(&ex.parent_tables()));
    }
}
