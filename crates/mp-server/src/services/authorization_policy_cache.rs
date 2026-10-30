//! Node-local authorization-policy cache with version-aware invalidation.

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::RwLock;

use crate::repository::{AuthorizationPolicyEntity, AuthorizationPolicyScope};
use crate::updates::event_bus::consumer::AuthorizationPolicyCacheInvalidator;

/// A scope-isolated cache for the latest authorization policy read by a node.
#[derive(Clone, Default)]
pub struct AuthorizationPolicyCache {
    entries: Arc<RwLock<HashMap<AuthorizationPolicyScope, AuthorizationPolicyEntity>>>,
}

impl AuthorizationPolicyCache {
    /// Store a policy only when it is not older than the cached version.
    pub fn put(&self, policy: AuthorizationPolicyEntity) {
        let mut entries = self.entries.write();
        let should_replace = entries
            .get(&policy.scope)
            .map(|current| policy.version >= current.version)
            .unwrap_or(true);
        if should_replace {
            entries.insert(policy.scope.clone(), policy);
        }
    }

    /// Read one policy by its complete tenant/app/user scope.
    pub fn get(&self, scope: &AuthorizationPolicyScope) -> Option<AuthorizationPolicyEntity> {
        self.entries.read().get(scope).cloned()
    }

    /// Evict only when the event version reaches the cached version.
    pub fn invalidate_if_version_at_most(
        &self,
        scope: &AuthorizationPolicyScope,
        policy_version: i64,
    ) {
        let mut entries = self.entries.write();
        let should_remove = entries
            .get(scope)
            .map(|current| current.version <= policy_version)
            .unwrap_or(false);
        if should_remove {
            entries.remove(scope);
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
