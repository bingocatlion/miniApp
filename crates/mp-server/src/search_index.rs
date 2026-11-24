//! Tenant-scoped index identities shared by outbox writes and search adapters.

use uuid::Uuid;

/// Logical index family used by a search projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum IndexKind {
    MiniApps,
    Versions,
    Orgs,
}

impl IndexKind {
    /// Resolves only supported search projection families.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "miniapps" => Some(Self::MiniApps),
            "versions" => Some(Self::Versions),
            "orgs" => Some(Self::Orgs),
            _ => None,
        }
    }

    /// Returns the logical family stored in a search outbox row.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MiniApps => "miniapps",
            Self::Versions => "versions",
            Self::Orgs => "orgs",
        }
    }

    /// Returns the stable read and write alias for one tenant and index family.
    pub fn alias(self, prefix: &str, tenant_id: Uuid) -> String {
        format!("{prefix}{}_{}", self.as_str(), tenant_id.simple())
    }

    /// Returns the physical name for a generation of the tenant's index.
    pub fn physical_name(self, prefix: &str, tenant_id: Uuid, generation: u64) -> String {
        format!("{}_g{generation}", self.alias(prefix, tenant_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Aliases stay stable across rebuilds and separate both tenant and environment.
    #[test]
    fn should_scope_search_names_to_tenant_kind_and_generation() {
        let tenant = Uuid::from_u128(1);
        for (kind, name) in [
            (IndexKind::MiniApps, "miniapps"),
            (IndexKind::Versions, "versions"),
            (IndexKind::Orgs, "orgs"),
        ] {
            let alias = format!("mp_dev_{name}_00000000000000000000000000000001");
            assert_eq!(kind.alias("mp_dev_", tenant), alias);
            assert_eq!(
                kind.physical_name("mp_dev_", tenant, 0),
                format!("{alias}_g0")
            );
            assert_eq!(
                kind.physical_name("mp_dev_", tenant, 42),
                format!("{alias}_g42")
            );
            assert_ne!(kind.alias("mp_dev_", Uuid::from_u128(2)), alias);
            assert_ne!(kind.alias("mp_test_", tenant), alias);
        }
    }
}
