//! Lifecycle worker for Scylla authorization-policy repair queue recovery.

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use tokio::sync::broadcast;
use tracing::warn;

use crate::monitoring::SystemMetrics;
use crate::repository::scylla_impl::ScyllaAuthorizationPolicyRepository;

/// Drains durable Scylla policy-repair hints after a process interruption.
pub struct ScyllaAuthorizationPolicyRepairDispatcher {
    repository: Arc<ScyllaAuthorizationPolicyRepository>,
    system_metrics: Arc<parking_lot::RwLock<Option<Arc<SystemMetrics>>>>,
    lease_owner: String,
    lease_duration: Duration,
}

fn repair_lease_owner_from_env(value: Option<&str>, process_id: u32) -> String {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("authorization-policy-repair:{process_id}"))
}

fn repair_lease_duration_from_env(value: Option<&str>) -> Duration {
    value
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .map(Duration::from_secs)
        .unwrap_or_else(|| Duration::from_secs(30))
}

impl ScyllaAuthorizationPolicyRepairDispatcher {
    pub fn new(repository: Arc<ScyllaAuthorizationPolicyRepository>) -> Self {
        Self {
            repository,
            system_metrics: Arc::new(parking_lot::RwLock::new(None)),
            lease_owner: repair_lease_owner_from_env(
                im_protocol::server::configured_cluster_node_label().as_deref(),
                std::process::id(),
            ),
            lease_duration: repair_lease_duration_from_env(
                std::env::var("SCYLLA_AUTHORIZATION_POLICY_REPAIR_LEASE_SECONDS")
                    .ok()
                    .as_deref(),
            ),
        }
    }

    /// Injects process-wide metrics after runtime composition is complete.
    pub fn set_system_metrics(&self, system_metrics: Arc<SystemMetrics>) {
        *self.system_metrics.write() = Some(system_metrics);
    }

    /// Repair a bounded queue slice. Errors deliberately leave the policy
    /// pending, so authorization reads continue to fail closed until retry.
    pub async fn dispatch_due(
        &self,
        limit: usize,
    ) -> Result<usize, crate::repository::RepositoryError> {
        let result = self
            .repository
            .repair_due_policies_owned(&self.lease_owner, Utc::now(), self.lease_duration, limit)
            .await;
        if let Some(metrics) = self.system_metrics.read().clone() {
            match result {
                Ok(repaired) => metrics.record_authorization_policy_repair_success(
                    repaired,
                    Utc::now().timestamp().max(0) as u64,
                ),
                Err(_) => metrics.record_authorization_policy_repair_failure(),
            }
        }
        result
    }

    /// Retry durable repair work until the owning protocol server shuts down.
    pub async fn run_until_shutdown(
        &self,
        mut shutdown_rx: broadcast::Receiver<()>,
        poll_interval: Duration,
        batch_limit: usize,
    ) {
        let mut interval = tokio::time::interval(poll_interval.max(Duration::from_millis(1)));
        loop {
            tokio::select! {
                _ = interval.tick() => {
                    if let Err(error) = self.dispatch_due(batch_limit.max(1)).await {
                        warn!(error = %error, "Scylla authorization-policy repair tick failed");
                    }
                }
                shutdown = shutdown_rx.recv() => match shutdown {
                    Ok(()) | Err(broadcast::error::RecvError::Closed) => break,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{repair_lease_duration_from_env, repair_lease_owner_from_env};

    #[test]
    fn should_use_explicit_cluster_node_when_lease_owner_is_configured() {
        assert_eq!(
            repair_lease_owner_from_env(Some(" node-two "), 7),
            "node-two"
        );
    }

    #[test]
    fn should_fallback_to_process_scoped_owner_when_lease_owner_is_blank() {
        assert_eq!(
            repair_lease_owner_from_env(Some("  "), 7),
            "authorization-policy-repair:7"
        );
        assert_eq!(
            repair_lease_owner_from_env(None, 7),
            "authorization-policy-repair:7"
        );
    }

    #[test]
    fn should_accept_positive_lease_seconds_and_reject_invalid_values() {
        assert_eq!(
            repair_lease_duration_from_env(Some("45")),
            Duration::from_secs(45)
        );
        for value in [None, Some("0"), Some("-1"), Some("invalid")] {
            assert_eq!(
                repair_lease_duration_from_env(value),
                Duration::from_secs(30)
            );
        }
    }
}
