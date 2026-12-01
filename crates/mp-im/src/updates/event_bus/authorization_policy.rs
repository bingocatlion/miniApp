//! Versioned authorization-policy invalidation for Updates consumers.

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::RwLock;
use uuid::Uuid;

use crate::updates::types::{validated_policy_change, UpdatesEvent, ValidatedPolicyChange};

/// Invalidates a node-local policy cache for the given tenant, application and user version.
pub trait AuthorizationPolicyCacheInvalidator: Send + Sync {
    /// Applies an accepted version to the matching scope.
    fn invalidate_authorization_policy(
        &self,
        tenant_id: &str,
        app_id: i64,
        user_id: i64,
        policy_version: i64,
    );
}

/// Tracks the highest accepted policy version for each verified scope.
#[derive(Clone, Default)]
pub struct AuthorizationPolicyVersions {
    versions: Arc<RwLock<HashMap<(Uuid, i64, i64), i64>>>,
}

impl AuthorizationPolicyVersions {
    /// Reads a scope's current version, accepting any valid spelling of its UUID.
    pub fn latest(&self, tenant_id: &str, app_id: i64, user_id: i64) -> Option<i64> {
        let tenant_id = Uuid::parse_str(tenant_id).ok()?;
        self.versions
            .read()
            .get(&(tenant_id, app_id, user_id))
            .copied()
    }

    /// Applies one validated event and orders the cache invalidation with the version update.
    pub fn apply(
        &self,
        event: &UpdatesEvent,
        invalidator: Option<&dyn AuthorizationPolicyCacheInvalidator>,
    ) -> Result<(), String> {
        let ValidatedPolicyChange {
            tenant_id,
            app_id,
            user_id,
            policy_version,
            request_id,
            origin_node_id,
        } = validated_policy_change(event)?;
        let mut versions = self.versions.write();
        let current = versions.entry((tenant_id, app_id, user_id)).or_default();
        if policy_version <= *current {
            log::debug!(
                "authorization_policy_changed ignored stale version: tenant_id={tenant_id}, app_id={app_id}, user_id={user_id}, policy_version={policy_version}, previous_version={current}, request_id={request_id}, origin_node_id={origin_node_id:?}"
            );
            return Ok(());
        }

        *current = policy_version;
        if let Some(invalidator) = invalidator {
            invalidator.invalidate_authorization_policy(
                &tenant_id.to_string(),
                app_id,
                user_id,
                policy_version,
            );
        }
        log::info!(
            "authorization_policy_changed accepted: tenant_id={tenant_id}, app_id={app_id}, user_id={user_id}, policy_version={policy_version}, request_id={request_id}, origin_node_id={origin_node_id:?}"
        );
        Ok(())
    }
}
