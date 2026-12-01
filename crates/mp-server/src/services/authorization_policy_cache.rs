//! Node-local authorization-policy cache with version-aware invalidation.

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::RwLock;

use crate::repository::{AuthorizationPolicyEntity, AuthorizationPolicyScope};
use crate::updates::event_bus::consumer::AuthorizationPolicyCacheInvalidator;

/// A scope-isolated cache for the latest authorization policy read by a node.
#[derive(Clone, Default)]
pub struct AuthorizationPolicyCache {
    entries: Arc<RwLock<HashMap<AuthorizationPolicyScope, PolicyCacheEntry>>>,
}

enum PolicyCacheEntry {
    Present(AuthorizationPolicyEntity),
    Invalidated(i64),
}

impl PolicyCacheEntry {
    /// Returns the newest version this cache has seen for the scope.
    fn version(&self) -> i64 {
        match self {
            Self::Present(policy) => policy.version,
            Self::Invalidated(version) => *version,
        }
    }
}

impl AuthorizationPolicyCache {
    /// Stores a policy at or above the latest observed version for its scope.
    pub fn put(&self, policy: AuthorizationPolicyEntity) {
        let mut entries = self.entries.write();
        let should_replace = entries
            .get(&policy.scope)
            .is_none_or(|current| policy.version >= current.version());
        if should_replace {
            entries.insert(policy.scope.clone(), PolicyCacheEntry::Present(policy));
        }
    }

    /// Read one policy by its complete tenant/app/user scope.
    pub fn get(&self, scope: &AuthorizationPolicyScope) -> Option<AuthorizationPolicyEntity> {
        match self.entries.read().get(scope) {
            Some(PolicyCacheEntry::Present(policy)) => Some(policy.clone()),
            _ => None,
        }
    }

    /// Records the invalidated version even when the scope has no cached policy.
    pub fn invalidate_if_version_at_most(
        &self,
        scope: &AuthorizationPolicyScope,
        policy_version: i64,
    ) {
        let mut entries = self.entries.write();
        let should_invalidate = entries
            .get(scope)
            .is_none_or(|current| current.version() <= policy_version);
        if should_invalidate {
            entries.insert(scope.clone(), PolicyCacheEntry::Invalidated(policy_version));
        }
    }
}

impl AuthorizationPolicyCacheInvalidator for AuthorizationPolicyCache {
    fn invalidate_authorization_policy(
        &self,
        tenant_id: &str,
        app_id: i64,
        user_id: i64,
        policy_version: i64,
    ) {
        let Ok(tenant_id) = tenant_id.parse() else {
            return;
        };
        self.invalidate_if_version_at_most(
            &AuthorizationPolicyScope {
                tenant_id,
                app_id,
                user_id,
            },
            policy_version,
        );
    }
}
