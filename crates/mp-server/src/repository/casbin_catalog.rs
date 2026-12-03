//! Catalog rules shared by PostgreSQL tenant creation and policy initialization.

#[path = "casbin_catalog_generated.rs"]
mod generated;

use super::CasbinRule;

/// Generates method-level permissions and role inheritance for one domain.
pub fn rules(domain: &str) -> Vec<CasbinRule> {
    let (policies, inheritance) = if domain == "*" {
        (
            generated::PLATFORM_POLICIES,
            generated::PLATFORM_INHERITANCE,
        )
    } else {
        (generated::TENANT_POLICIES, generated::TENANT_INHERITANCE)
    };
    let policies = policies
        .iter()
        .map(|(role, method)| CasbinRule::new_policy(role, domain, method, "call"));
    let inheritance = inheritance
        .iter()
        .map(|(child, parent)| CasbinRule::new_role_assignment(child, parent, domain));
    policies.chain(inheritance).collect()
}

/// Formats an account subject for the chosen policy store.
pub fn account_subject(user_id: i64, uuid_domains: bool) -> String {
    if uuid_domains {
        format!("u:{user_id}")
    } else {
        user_id.to_string()
    }
}
