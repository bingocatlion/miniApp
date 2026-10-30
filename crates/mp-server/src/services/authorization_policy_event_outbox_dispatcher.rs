//! Delivery worker for durable authorization-policy change events.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use parking_lot::RwLock;
use tokio::sync::broadcast;
use tracing::warn;

use crate::monitoring::SystemMetrics;
use crate::repository::{
    AuthorizationPolicyEventOutboxEntity, AuthorizationPolicyEventOutboxRepository, RepositoryError,
};
use crate::updates::manager::UpdatesManager;
use crate::updates::types::{validate_policy_changed_event, UpdatesEvent};

/// Transport boundary used by the durable policy-event dispatcher.
#[async_trait]
pub trait AuthorizationPolicyEventPublisher: Send + Sync {
    async fn publish(&self, event: UpdatesEvent) -> Result<(), String>;
}

#[async_trait]
impl AuthorizationPolicyEventPublisher for UpdatesManager {
    async fn publish(&self, event: UpdatesEvent) -> Result<(), String> {
        self.publish_authorization_policy_outbox_event(event)
            .await
            .map_err(|error| error.to_string())
    }
}

/// Claims, publishes, and acknowledges policy-change outbox intents.
pub struct AuthorizationPolicyEventOutboxDispatcher {
    repository: Arc<dyn AuthorizationPolicyEventOutboxRepository>,
    publisher: Arc<dyn AuthorizationPolicyEventPublisher>,
    lease_owner: String,
    lease_duration: Duration,
    retry_delay: Duration,
    system_metrics: Arc<RwLock<Option<Arc<SystemMetrics>>>>,
}

impl AuthorizationPolicyEventOutboxDispatcher {
    /// Construct a dispatcher with a stable node-scoped lease owner.
    pub fn new(
        repository: Arc<dyn AuthorizationPolicyEventOutboxRepository>,
        publisher: Arc<dyn AuthorizationPolicyEventPublisher>,
    ) -> Self {
        let lease_owner = std::env::var("UPDATES_CLUSTER_NODE_ID")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("authorization-policy-outbox:{}", std::process::id()));
        Self::with_lease_owner(repository, publisher, lease_owner)
    }

    /// Construct a dispatcher with an explicit node owner for cluster wiring
    /// and deterministic lease-ownership tests.
    pub fn new_with_lease_owner(
        repository: Arc<dyn AuthorizationPolicyEventOutboxRepository>,
        publisher: Arc<dyn AuthorizationPolicyEventPublisher>,
        lease_owner: impl Into<String>,
    ) -> Self {
        Self::with_lease_owner(repository, publisher, lease_owner.into())
    }

    /// Override retry delay for runtime tuning and bounded recovery tests.
    pub fn with_retry_delay(mut self, retry_delay: Duration) -> Self {
        if !retry_delay.is_zero() {
            self.retry_delay = retry_delay;
        }
        self
    }

    /// Attach process-wide low-cardinality metrics without making them required
    /// for alternate repository or test compositions.
    pub fn with_system_metrics(self, system_metrics: Arc<SystemMetrics>) -> Self {
        *self.system_metrics.write() = Some(system_metrics);
        self
    }

    /// Attach process-wide metrics after the dispatcher has been shared with
    /// the server lifecycle.
    pub fn set_system_metrics(&self, system_metrics: Arc<SystemMetrics>) {
        *self.system_metrics.write() = Some(system_metrics);
    }

    #[cfg(test)]
    pub(crate) fn has_system_metrics(&self) -> bool {
        self.system_metrics.read().is_some()
    }

    fn with_lease_owner(
        repository: Arc<dyn AuthorizationPolicyEventOutboxRepository>,
        publisher: Arc<dyn AuthorizationPolicyEventPublisher>,
        lease_owner: String,
    ) -> Self {
        Self {
            repository,
            publisher,
            lease_owner,
            lease_duration: Duration::from_secs(30),
            retry_delay: Duration::from_secs(5),
            system_metrics: Arc::new(RwLock::new(None)),
        }
    }

    /// Deliver one bounded due batch; broker failures remain retryable.
    pub async fn dispatch_due(
        &self,
        now: DateTime<Utc>,
        limit: usize,
    ) -> Result<usize, RepositoryError> {
        let events = match self
            .repository
            .claim_due(&self.lease_owner, now, self.lease_duration, limit)
            .await
        {
            Ok(events) => events,
            Err(error) => {
                if let Some(metrics) = self.system_metrics.read().as_ref() {
                    metrics.record_authorization_policy_event_outbox_dispatch(0);
                    metrics.record_authorization_policy_event_outbox_failure();
                }
                return Err(error);
            }
        };
        if let Some(metrics) = self.system_metrics.read().as_ref() {
            metrics.record_authorization_policy_event_outbox_dispatch(events.len());
        }
        let mut delivered = 0;
        for event in events {
            if self.deliver_one(event, now).await? {
                delivered += 1;
            }
        }
        Ok(delivered)
    }

    /// Recover durable intents until the owning server broadcasts shutdown.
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
                    if let Err(error) = self.dispatch_due(Utc::now(), batch_limit.max(1)).await {
                        warn!(error = %error, "authorization-policy outbox dispatcher tick failed");
                    }
                }
                shutdown = shutdown_rx.recv() => match shutdown {
                    Ok(()) | Err(broadcast::error::RecvError::Closed) => break,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                },
            }
        }
    }

    async fn deliver_one(
        &self,
        event: AuthorizationPolicyEventOutboxEntity,
        now: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        let lease_token = event.lease_token.ok_or_else(|| {
            RepositoryError::Internal(
                "claimed authorization-policy outbox event has no lease token".to_string(),
            )
        })?;
        let updates_event = UpdatesEvent::AuthorizationPolicyChanged {
            tenant_id: event.scope.tenant_id.to_string(),
            app_id: event.scope.app_id,
            user_id: event.scope.user_id,
            policy_version: event.policy_version,
            request_id: format!("authorization-policy-outbox:{}", event.event_id),
            origin_node_id: std::env::var("UPDATES_CLUSTER_NODE_ID")
                .ok()
                .filter(|value| !value.trim().is_empty()),
        };
        validate_policy_changed_event(&updates_event)
            .map_err(|error| RepositoryError::Serialization(error.to_string()))?;

        match self.publisher.publish(updates_event).await {
            Ok(()) => {
                self.repository
                    .mark_delivered(event.event_id, &self.lease_owner, &lease_token.to_string())
                    .await?;
                if let Some(metrics) = self.system_metrics.read().as_ref() {
                    metrics.record_authorization_policy_event_outbox_delivery(
                        Utc::now().timestamp().max(0) as u64,
                    );
                }
                Ok(true)
            }
            Err(error) => {
                self.repository
                    .mark_delivery_failed(
                        event.event_id,
                        &self.lease_owner,
                        &lease_token.to_string(),
                        &error,
                        now + chrono::Duration::from_std(self.retry_delay).unwrap_or_default(),
                    )
                    .await?;
                if let Some(metrics) = self.system_metrics.read().as_ref() {
                    metrics.record_authorization_policy_event_outbox_failure();
                }
                Ok(false)
            }
        }
    }
}
