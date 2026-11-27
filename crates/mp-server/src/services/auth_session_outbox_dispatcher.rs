//! Delivery worker for durable authorization-session side effects.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use tokio::sync::broadcast;
use tracing::warn;

use crate::monitoring::SystemMetrics;
use crate::repository::{
    AuthRefreshSessionRepository, AuthSessionOutboxEntity, AuthSessionOutboxEventKind,
    AuthSessionOutboxRepository, DevicePushTokenScope, DeviceTokenEndpointRepository,
    RepositoryError,
};
use crate::services::device_token_registration::DeviceTokenRegistrationService;
use crate::updates::manager::UpdatesManager;
use crate::updates::types::UpdatesEvent;

/// Claims, publishes, and acknowledges authorization-session outbox intents.
pub struct AuthSessionOutboxDispatcher {
    repository: Arc<dyn AuthSessionOutboxRepository>,
    updates_manager: Arc<UpdatesManager>,
    lease_owner: String,
    lease_duration: Duration,
    retry_delay: Duration,
    device_token_cleanup: Option<DeviceTokenLogoutCleanup>,
    system_metrics: parking_lot::RwLock<Option<Arc<SystemMetrics>>>,
}

struct DeviceTokenLogoutCleanup {
    endpoints: Arc<dyn DeviceTokenEndpointRepository>,
    sessions: Arc<dyn AuthRefreshSessionRepository>,
}

impl AuthSessionOutboxDispatcher {
    /// Create a dispatcher with a stable node-scoped lease owner.
    pub fn new(
        repository: Arc<dyn AuthSessionOutboxRepository>,
        updates_manager: Arc<UpdatesManager>,
    ) -> Self {
        let lease_owner = std::env::var("UPDATES_CLUSTER_NODE_ID")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("auth-session-outbox:{}", std::process::id()));
        Self {
            repository,
            updates_manager,
            lease_owner,
            lease_duration: Duration::from_secs(30),
            retry_delay: Duration::from_secs(5),
            device_token_cleanup: None,
            system_metrics: parking_lot::RwLock::new(None),
        }
    }

    /// Recovers the current device's push relations as part of durable self-logout delivery.
    pub fn with_device_token_logout_cleanup(
        mut self,
        endpoints: Arc<dyn DeviceTokenEndpointRepository>,
        sessions: Arc<dyn AuthRefreshSessionRepository>,
    ) -> Self {
        self.device_token_cleanup = Some(DeviceTokenLogoutCleanup {
            endpoints,
            sessions,
        });
        self
    }

    /// Attach process-wide low-cardinality metrics after runtime composition.
    pub fn set_system_metrics(&self, system_metrics: Arc<SystemMetrics>) {
        *self.system_metrics.write() = Some(system_metrics);
    }

    /// Deliver a bounded batch. Publish failures are persisted as pending
    /// retries; only repository failures are returned to the caller.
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
                    metrics.record_auth_session_outbox_dispatch(0);
                    metrics.record_auth_session_outbox_failure();
                }
                return Err(error);
            }
        };
        if let Some(metrics) = self.system_metrics.read().as_ref() {
            metrics.record_auth_session_outbox_dispatch(events.len());
        }
        let mut delivered = 0;
        for event in events {
            if self.deliver_one(event, now).await? {
                delivered += 1;
            }
        }
        Ok(delivered)
    }

    /// Recover durable intents until the owning protocol server shuts down.
    ///
    /// A repository failure must not kill the worker: the next tick retries
    /// claiming the durable rows. Event publish failures are already persisted
    /// by `dispatch_due` through `mark_delivery_failed`.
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
                        warn!(error = %error, "authorization-session outbox dispatcher tick failed");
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
        event: AuthSessionOutboxEntity,
        now: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        let lease_token = event.lease_token.ok_or_else(|| {
            RepositoryError::Internal(
                "claimed authorization-session outbox event has no lease token".to_string(),
            )
        })?;
        let updates_event = match event.event_kind {
            AuthSessionOutboxEventKind::DeviceLogout => UpdatesEvent::DeviceLogout {
                app_id: event.app_id,
                user_id: event.user_id,
                device_id: event.device_id,
            },
            AuthSessionOutboxEventKind::AuthorizationSessionRevoked => {
                UpdatesEvent::AuthorizationSessionRevoked {
                    app_id: event.app_id,
                    user_id: event.user_id,
                    auth_session_id: event.auth_session_id.to_string(),
                    request_id: format!("auth-session-outbox:{}", event.event_id),
                    origin_node_id: std::env::var("UPDATES_CLUSTER_NODE_ID")
                        .ok()
                        .filter(|value| !value.trim().is_empty()),
                }
            }
        };

        match self.deliver_event(&event, updates_event).await {
            Ok(()) => {
                self.repository
                    .mark_delivered(
                        event.app_id,
                        event.event_id,
                        &self.lease_owner,
                        &lease_token.to_string(),
                    )
                    .await?;
                if let Some(metrics) = self.system_metrics.read().as_ref() {
                    metrics
                        .record_auth_session_outbox_delivery(Utc::now().timestamp().max(0) as u64);
                }
                Ok(true)
            }
            Err(error) => {
                self.repository
                    .mark_delivery_failed(
                        event.app_id,
                        event.event_id,
                        &self.lease_owner,
                        &lease_token.to_string(),
                        &error,
                        now + chrono::Duration::from_std(self.retry_delay).unwrap_or_default(),
                    )
                    .await?;
                if let Some(metrics) = self.system_metrics.read().as_ref() {
                    metrics.record_auth_session_outbox_failure();
                }
                Ok(false)
            }
        }
    }

    /// Acknowledges self-logout only once deferred cleanup and event publication both succeed.
    async fn deliver_event(
        &self,
        event: &AuthSessionOutboxEntity,
        updates_event: UpdatesEvent,
    ) -> Result<(), String> {
        if event.event_kind == AuthSessionOutboxEventKind::DeviceLogout
            && event.payload.reason() == "self_logout"
        {
            if let Some(cleanup) = self.device_token_cleanup.as_ref() {
                let removed = DeviceTokenRegistrationService::new()
                    .recover_device_logout(
                        cleanup.endpoints.as_ref(),
                        cleanup.sessions.as_ref(),
                        DevicePushTokenScope {
                            tenant_id: event.tenant_id,
                            app_id: event.app_id,
                            user_id: event.user_id,
                            device_id: event.device_id,
                        },
                    )
                    .await
                    .map_err(|error| error.to_string())?;
                tracing::debug!(
                    app_id = event.app_id,
                    removed,
                    "device-token logout recovery completed"
                );
            }
        }
        self.updates_manager
            .publish_auth_session_outbox_event(updates_event)
            .await
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;
    use tokio::sync::broadcast;
    use uuid::Uuid;

    use super::*;
    use crate::messaging::update_state::UpdateStateManager;
    use crate::repository::{AuthSessionScope, UnavailableAuthSessionOutboxRepository};
    use crate::updates::config::UpdatesConfig;

    struct CountingOutbox {
        claims: AtomicUsize,
    }

    #[async_trait]
    impl AuthSessionOutboxRepository for CountingOutbox {
        async fn revoke_current_session_with_outbox(
            &self,
            _scope: &AuthSessionScope,
            _reason: &str,
        ) -> Result<bool, RepositoryError> {
            Ok(false)
        }

        async fn list_by_authorization_session(
            &self,
            _app_id: i64,
            _auth_session_id: Uuid,
        ) -> Result<Vec<AuthSessionOutboxEntity>, RepositoryError> {
            Ok(Vec::new())
        }

        async fn claim_due(
            &self,
            _lease_owner: &str,
            _now: DateTime<Utc>,
            _lease_duration: Duration,
            _limit: usize,
        ) -> Result<Vec<AuthSessionOutboxEntity>, RepositoryError> {
            self.claims.fetch_add(1, Ordering::SeqCst);
            Ok(Vec::new())
        }

        async fn mark_delivery_failed(
            &self,
            _app_id: i64,
            _event_id: Uuid,
            _lease_owner: &str,
            _lease_token: &str,
            _error: &str,
            _next_attempt_at: DateTime<Utc>,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }

        async fn mark_delivered(
            &self,
            _app_id: i64,
            _event_id: Uuid,
            _lease_owner: &str,
            _lease_token: &str,
        ) -> Result<(), RepositoryError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn retry_worker_polls_until_protocol_shutdown() {
        let repository = Arc::new(CountingOutbox {
            claims: AtomicUsize::new(0),
        });
        let updates_manager = Arc::new(UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
        ));
        let dispatcher = Arc::new(AuthSessionOutboxDispatcher::new(
            Arc::clone(&repository) as Arc<dyn AuthSessionOutboxRepository>,
            updates_manager,
        ));
        let (shutdown_tx, shutdown_rx) = broadcast::channel(1);
        let worker = tokio::spawn({
            let dispatcher = Arc::clone(&dispatcher);
            async move {
                dispatcher
                    .run_until_shutdown(shutdown_rx, Duration::from_millis(1), 8)
                    .await;
            }
        });

        tokio::time::timeout(Duration::from_secs(1), async {
            while repository.claims.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("retry worker must poll the durable outbox");

        shutdown_tx.send(()).expect("send shutdown");
        tokio::time::timeout(Duration::from_secs(1), worker)
            .await
            .expect("retry worker must stop on protocol shutdown")
            .expect("retry worker task must not panic");
    }

    #[tokio::test]
    async fn dispatch_due_exports_failure_metrics_when_claiming_due_events_fails() {
        let updates_manager = Arc::new(UpdatesManager::with_config(
            Arc::new(UpdateStateManager::new()),
            UpdatesConfig::default(),
        ));
        let dispatcher = AuthSessionOutboxDispatcher::new(
            Arc::new(UnavailableAuthSessionOutboxRepository),
            updates_manager,
        );
        let metrics = Arc::new(SystemMetrics::default());
        dispatcher.set_system_metrics(Arc::clone(&metrics));

        let result = dispatcher.dispatch_due(Utc::now(), 8).await;

        assert!(matches!(result, Err(RepositoryError::Configuration(_))));
        let response = metrics.metrics_endpoint().await;
        let body = actix_web::body::to_bytes(response.into_body())
            .await
            .expect("metrics response body must be readable");
        let text = std::str::from_utf8(&body).expect("metrics response must be UTF-8");
        assert!(text.contains("auth_session_outbox_dispatch_runs_total 1"));
        assert!(text.contains("auth_session_outbox_claimed_total 0"));
        assert!(text.contains("auth_session_outbox_failures_total 1"));
    }
}
