//! Delivery worker for durable moderation-report observability events.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use tokio::sync::broadcast;
use tracing::warn;

use crate::repository::{
    ModerationReportOutboxEntity, ModerationReportOutboxEventKind,
    ModerationReportOutboxRepository, RepositoryError,
};
use crate::updates::manager::UpdatesManager;
use crate::updates::types::UpdatesEvent;

/// Claims, publishes, and acknowledges moderation-report outbox intents.
pub struct ModerationReportOutboxDispatcher {
    repository: Arc<dyn ModerationReportOutboxRepository>,
    updates_manager: Arc<UpdatesManager>,
    lease_owner: String,
    lease_duration: Duration,
    retry_delay: Duration,
}

impl ModerationReportOutboxDispatcher {
    /// Construct a dispatcher with a node-scoped stable lease owner.
    pub fn new(
        repository: Arc<dyn ModerationReportOutboxRepository>,
        updates_manager: Arc<UpdatesManager>,
    ) -> Self {
        let lease_owner = std::env::var("UPDATES_CLUSTER_NODE_ID")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("moderation-report-outbox:{}", std::process::id()));
        Self {
            repository,
            updates_manager,
            lease_owner,
            lease_duration: Duration::from_secs(30),
            retry_delay: Duration::from_secs(5),
        }
    }

    /// Publish one bounded due batch. Publish failures are persisted for retry.
    pub async fn dispatch_due(
        &self,
        now: DateTime<Utc>,
        limit: usize,
    ) -> Result<usize, RepositoryError> {
        let events = self
            .repository
            .claim_due(&self.lease_owner, now, self.lease_duration, limit)
            .await?;
        let mut delivered = 0;
        for event in events {
            if self.deliver_one(event, now).await? {
                delivered += 1;
            }
        }
        Ok(delivered)
    }

    /// Run until the owning ProtocolServer broadcasts shutdown.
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
                        warn!(error = %error, "moderation-report outbox dispatcher tick failed");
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
        event: ModerationReportOutboxEntity,
        now: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        let lease_token = event.lease_token.ok_or_else(|| {
            RepositoryError::Internal(
                "claimed moderation-report outbox event has no lease token".to_string(),
            )
        })?;
        let updates_event = match event.event_kind {
            ModerationReportOutboxEventKind::ReportCreated => {
                UpdatesEvent::ModerationReportCreated {
                    tenant_id: event.tenant_id.to_string(),
                    app_id: event.app_id,
                    report_id: event.report_id,
                    target_type: event.payload.target_type.clone(),
                    target_id: event.payload.target_id.clone(),
                    report_status: event.payload.report_status.clone(),
                    event_id: event.event_id.to_string(),
                }
            }
        };

        match self
            .updates_manager
            .publish_moderation_report_outbox_event(updates_event)
            .await
        {
            Ok(()) => {
                self.repository
                    .mark_delivered(
                        event.app_id,
                        event.event_id,
                        &self.lease_owner,
                        &lease_token.to_string(),
                    )
                    .await?;
                Ok(true)
            }
            Err(error) => {
                self.repository
                    .mark_delivery_failed(
                        event.app_id,
                        event.event_id,
                        &self.lease_owner,
                        &lease_token.to_string(),
                        &error.to_string(),
                        now + chrono::Duration::from_std(self.retry_delay).unwrap_or_default(),
                    )
                    .await?;
                Ok(false)
            }
        }
    }
}
