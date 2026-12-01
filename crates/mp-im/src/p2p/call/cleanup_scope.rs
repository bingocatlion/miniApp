//! Application selection for P2P call-state expiry workers.

use std::future::Future;

use super::{dedupe_nonzero_app_ids, env_csv, P2pCallCleanupWorkerConfig};

/// Explicit worker and inferred tenant scopes supplied by the deployment.
pub struct P2pCallCleanupScopes {
    explicit_app_ids: Vec<i64>,
    configured_tenant_app_ids: Vec<i64>,
}

/// Why the deployment did not start an app-scoped cleanup worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum P2pCallCleanupInactive {
    Disabled,
    ExplicitAppsRequired,
    NoAllowedApps,
}

impl P2pCallCleanupScopes {
    /// Accepts explicit app IDs and the configured legacy tenant app IDs.
    pub fn new(explicit_app_ids: Vec<i64>, configured_tenant_app_ids: Vec<i64>) -> Self {
        Self {
            explicit_app_ids: dedupe_nonzero_app_ids(explicit_app_ids),
            configured_tenant_app_ids: dedupe_nonzero_app_ids(
                configured_tenant_app_ids.into_iter().filter(|app| *app < 0),
            ),
        }
    }

    /// Reads the shared explicit scope and the legacy negative tenant scope.
    pub fn from_env() -> Self {
        let tenant_apps = env_csv("P2P_CALL_CLEANUP_TENANT_APP_IDS")
            .unwrap_or_default()
            .into_iter()
            .filter_map(|value| value.parse().ok())
            .collect();
        Self::new(
            P2pCallCleanupWorkerConfig::explicit_app_ids_from_env(),
            tenant_apps,
        )
    }

    /// Selects the configured scopes before applying the host's cleanup boundary.
    pub fn select(
        &self,
        defaults: impl FnOnce() -> Vec<i64>,
        mut allowed: impl FnMut(&i64) -> bool,
    ) -> Vec<i64> {
        let mut app_ids = if self.explicit_app_ids.is_empty() {
            dedupe_nonzero_app_ids(defaults())
        } else {
            self.explicit_app_ids.clone()
        };
        app_ids.retain(&mut allowed);
        app_ids
    }

    /// Uses the positive local app and negative tenant mappings as the legacy fallback.
    pub fn legacy(&self, local_app_id: i64, tenant_apps: impl FnOnce() -> Vec<i64>) -> Vec<i64> {
        self.select(
            || self.legacy_defaults(local_app_id, tenant_apps()),
            |_| true,
        )
    }

    /// Re-resolves tenant mappings for a running worker unless an explicit list is set.
    pub async fn legacy_async<F: Future<Output = Vec<i64>>>(
        &self,
        local_app_id: i64,
        tenant_apps: impl FnOnce() -> F,
    ) -> Vec<i64> {
        if !self.explicit_app_ids.is_empty() {
            return self.explicit_app_ids.clone();
        }
        self.legacy_defaults(local_app_id, tenant_apps().await)
    }

    /// Builds the startup config only for an enabled worker with an authorized app scope.
    pub fn active_from_env(
        &self,
        defaults: impl FnOnce() -> Vec<i64>,
        allowed: impl FnMut(&i64) -> bool,
    ) -> Result<P2pCallCleanupWorkerConfig, P2pCallCleanupInactive> {
        if !P2pCallCleanupWorkerConfig::enabled_from_env() {
            return Err(P2pCallCleanupInactive::Disabled);
        }
        if P2pCallCleanupWorkerConfig::requires_explicit_app_ids_from_env()
            && self.explicit_app_ids.is_empty()
        {
            return Err(P2pCallCleanupInactive::ExplicitAppsRequired);
        }
        let app_ids = self.select(defaults, allowed);
        if app_ids.is_empty() {
            return Err(P2pCallCleanupInactive::NoAllowedApps);
        }
        Ok(P2pCallCleanupWorkerConfig {
            app_ids,
            retention_ms: P2pCallCleanupWorkerConfig::retention_from_env(),
        })
    }

    /// Combines deployment and repository tenant lists in first-seen order.
    fn legacy_defaults(&self, local_app_id: i64, tenant_apps: Vec<i64>) -> Vec<i64> {
        dedupe_nonzero_app_ids(
            self.configured_tenant_app_ids
                .iter()
                .copied()
                .chain(tenant_apps.into_iter().filter(|app| *app < 0))
                .chain((local_app_id > 0).then_some(local_app_id)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Configured scopes outside the standalone host allowlist cannot widen cleanup.
    #[test]
    fn should_intersect_explicit_cleanup_scope_with_the_gateway_allowlist() {
        // given
        let scopes = P2pCallCleanupScopes::new(vec![0, 9, -12, 9, 11], vec![-11]);

        // when
        let selected = scopes.select(
            || panic!("explicit scope bypasses inference"),
            |app| [9, 42].contains(app),
        );

        // then
        assert_eq!(selected, vec![9]);
    }

    /// An explicit list with no eligible apps does not silently use the host defaults.
    #[test]
    fn should_not_infer_scope_when_all_explicit_apps_are_outside_the_allowlist() {
        // given
        let scopes = P2pCallCleanupScopes::new(vec![11], Vec::new());

        // when
        let selected = scopes.select(
            || panic!("explicit scope bypasses inference"),
            |app| *app == 9,
        );

        // then
        assert!(selected.is_empty());
    }

    /// Dynamic tenant scope contributes only negative mappings and preserves first-seen order.
    #[tokio::test]
    async fn should_merge_negative_tenant_mappings_when_resolving_legacy_cleanup() {
        // given
        let scopes = P2pCallCleanupScopes::new(Vec::new(), vec![-2, 0, 42]);

        // when
        let selected = scopes
            .legacy_async(9, || async { vec![-4, 11, -2, -3] })
            .await;

        // then
        assert_eq!(selected, vec![-2, -4, -3, 9]);
    }
}
