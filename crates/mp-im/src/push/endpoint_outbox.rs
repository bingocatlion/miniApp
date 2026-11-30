//! Durable endpoint reconciliation, invalidation delivery and lease settlement.

use super::endpoint_contract::{
    DeviceTokenEndpointKey, DeviceTokenEndpointOutboxEntity, DeviceTokenEndpointOutboxKind,
    EndpointStoreError,
};
use super::token_registration::{DeviceTokenLogoutAuthority, DeviceTokenMutations};
use crate::PeriodicTask;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use mp_kernel::im_push::DevicePushTokenScope;
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};
use tokio::sync::broadcast;
use tracing::{debug, warn};
use uuid::Uuid;

/// Reads the polling cadence used by both gateway entry points.
pub fn configured_poll_interval() -> Duration {
    std::env::var("DEVICE_TOKEN_ENDPOINT_OUTBOX_POLL_INTERVAL_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .map(Duration::from_millis)
        .unwrap_or_else(|| Duration::from_secs(1))
}

#[cfg(feature = "postgres")]
#[async_trait]
impl DeviceTokenLogoutAuthority<EndpointStoreError>
    for crate::protocol::platform_auth::PlatformSessionAuthenticator
{
    /// Checks whether platform authority still recognizes the exact endpoint owner.
    async fn has_active_device_owner(
        &self,
        scope: &DevicePushTokenScope,
    ) -> Result<bool, EndpointStoreError> {
        scope.validate().map_err(EndpointStoreError::Validation)?;
        self.has_active_push_owner(
            scope.tenant_id,
            scope.app_id,
            scope.user_id,
            scope.device_id,
        )
        .await
        .map_err(|status| EndpointStoreError::Connection(status.safe_message))
    }
}

/// Opaque cluster invalidation payload emitted after an endpoint mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceTokenEndpointInvalidation {
    pub event_id: Uuid,
    pub key: DeviceTokenEndpointKey,
    pub version: u64,
    pub kind: DeviceTokenEndpointOutboxKind,
}

/// Versioned wire envelope for the internal endpoint invalidation topic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceTokenEndpointInvalidationEnvelope {
    pub event_id: Uuid,
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub token_type: i32,
    pub app_sandbox: bool,
    pub token_hash: String,
    pub version: u64,
    pub kind: String,
}

impl DeviceTokenEndpointInvalidationEnvelope {
    /// Build an opaque envelope without including raw token material.
    pub fn from_invalidation(event: &DeviceTokenEndpointInvalidation) -> Self {
        Self {
            event_id: event.event_id,
            tenant_id: event.key.tenant_id,
            app_id: event.key.app_id,
            token_type: event.key.token_type,
            app_sandbox: event.key.app_sandbox,
            token_hash: event.key.token_hash.clone(),
            version: event.version,
            kind: match event.kind {
                DeviceTokenEndpointOutboxKind::Registered => "registered",
                DeviceTokenEndpointOutboxKind::OwnerSetReplaced => "owner_set_replaced",
                DeviceTokenEndpointOutboxKind::OwnerRemoved => "owner_removed",
                DeviceTokenEndpointOutboxKind::EndpointRemoved => "endpoint_removed",
                DeviceTokenEndpointOutboxKind::Reencrypted => "reencrypted",
            }
            .to_string(),
        }
    }

    /// Encode the internal envelope for the broker payload.
    pub fn encode(event: &DeviceTokenEndpointInvalidation) -> Result<Vec<u8>, String> {
        let envelope = Self::from_invalidation(event);
        rmp_serde::to_vec_named(&envelope).map_err(|error| error.to_string())
    }
}

/// Transport boundary for endpoint invalidation fan-out.
#[async_trait]
pub trait DeviceTokenEndpointInvalidationPublisher: Send + Sync {
    /// Publishes one opaque invalidation and waits for acknowledgement.
    async fn publish(&self, event: DeviceTokenEndpointInvalidation) -> Result<(), String>;
}

/// Native leases and owner mutations used by the endpoint dispatcher.
#[async_trait]
pub trait DeviceTokenOutboxStore: DeviceTokenMutations {
    /// Claims a bounded batch of due work for this node.
    async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, Self::Error>;

    /// Reschedules a failed event while this node holds its lease.
    async fn mark_delivery_failed(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
        error: &str,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), Self::Error>;

    /// Acknowledges an event while this node holds its lease.
    async fn mark_delivered(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
    ) -> Result<(), Self::Error>;
}

/// Claims, publishes, and acknowledges endpoint invalidation intents.
pub struct DeviceTokenEndpointOutboxDispatcher<E = EndpointStoreError> {
    repository: Arc<dyn DeviceTokenOutboxStore<Error = E>>,
    publisher: Result<Option<Arc<dyn DeviceTokenEndpointInvalidationPublisher>>, String>,
    active_owners: Option<Arc<dyn DeviceTokenLogoutAuthority<E>>>,
    lease_owner: String,
    lease_duration: Duration,
    retry_delay: Duration,
}

impl<E> DeviceTokenEndpointOutboxDispatcher<E>
where
    E: From<EndpointStoreError> + std::error::Error + Send + Sync + 'static,
{
    /// Configures persistence and optional publication under a stable node lease identity.
    pub fn new(
        repository: Arc<dyn DeviceTokenOutboxStore<Error = E>>,
        publisher: Result<Option<Arc<dyn DeviceTokenEndpointInvalidationPublisher>>, String>,
        lease_owner: String,
    ) -> Self {
        Self {
            repository,
            publisher,
            active_owners: None,
            lease_owner,
            lease_duration: Duration::from_secs(30),
            retry_delay: Duration::from_secs(5),
        }
    }

    /// Checks registration owners against the configured authority before acknowledging them.
    pub fn with_owner_activity(
        mut self,
        authority: Arc<dyn DeviceTokenLogoutAuthority<E>>,
    ) -> Self {
        self.active_owners = Some(authority);
        self
    }

    /// Override the retry delay for runtime tuning and deterministic tests.
    pub fn with_retry_delay(mut self, retry_delay: Duration) -> Self {
        if !retry_delay.is_zero() {
            self.retry_delay = retry_delay;
        }
        self
    }

    /// Deliver one bounded due batch; publish failures remain retryable.
    pub async fn dispatch_due(&self, now: DateTime<Utc>, limit: usize) -> Result<usize, E> {
        let started_at = std::time::Instant::now();
        debug!(
            lease_owner = %self.lease_owner,
            limit,
            "device-token endpoint outbox dispatch started"
        );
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
        debug!(
            delivered,
            cost_time_ms = started_at.elapsed().as_millis(),
            "device-token endpoint outbox dispatch completed"
        );
        Ok(delivered)
    }

    /// Owns polling for a gateway that drains its current batch before shutting down.
    pub fn spawn_managed(
        self: Arc<Self>,
        poll_interval: Duration,
        batch_limit: usize,
    ) -> PeriodicTask {
        PeriodicTask::spawn(
            "device-token endpoint outbox",
            poll_interval.max(Duration::from_millis(1)),
            move || {
                let dispatcher = self.clone();
                async move { dispatcher.dispatch_tick(batch_limit).await }
            },
        )
    }

    /// Recover durable intents until the owning protocol server shuts down.
    pub async fn run_until_shutdown(
        &self,
        mut shutdown_rx: broadcast::Receiver<()>,
        poll_interval: Duration,
        batch_limit: usize,
    ) {
        let mut interval = tokio::time::interval(poll_interval.max(Duration::from_millis(1)));
        loop {
            tokio::select! {
                _ = interval.tick() => self.dispatch_tick(batch_limit).await,
                shutdown = shutdown_rx.recv() => match shutdown {
                    Ok(()) | Err(broadcast::error::RecvError::Closed) => break,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                },
            }
        }
    }

    /// Dispatches a scheduled batch and reports failures before the next tick.
    async fn dispatch_tick(&self, batch_limit: usize) {
        if let Err(error) = self.dispatch_due(Utc::now(), batch_limit.max(1)).await {
            warn!(error = %error, "device-token endpoint outbox dispatcher tick failed");
        }
    }

    async fn deliver_one(
        &self,
        event: DeviceTokenEndpointOutboxEntity,
        now: DateTime<Utc>,
    ) -> Result<bool, E> {
        let started_at = std::time::Instant::now();
        let lease_token = event.lease_token.ok_or_else(|| {
            E::from(EndpointStoreError::Internal(
                "claimed device-token endpoint outbox event has no lease token".into(),
            ))
        })?;
        match self.reconcile_and_publish(&event).await {
            Ok(()) => {
                self.repository
                    .mark_delivered(event.event_id, &self.lease_owner, &lease_token.to_string())
                    .await?;
                debug!(
                    event_id = %event.event_id,
                    version = event.version,
                    kind = ?event.kind,
                    cost_time_ms = started_at.elapsed().as_millis(),
                    "device-token endpoint invalidation delivered"
                );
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
                debug!(
                    event_id = %event.event_id,
                    version = event.version,
                    kind = ?event.kind,
                    cost_time_ms = started_at.elapsed().as_millis(),
                    "device-token endpoint invalidation queued for retry"
                );
                Ok(false)
            }
        }
    }

    /// Rechecks the live endpoint before acknowledging a registration event, even if fan-out is unavailable.
    async fn reconcile_and_publish(
        &self,
        event: &DeviceTokenEndpointOutboxEntity,
    ) -> Result<(), String> {
        if let Some(owners) = &self.active_owners {
            if matches!(
                event.kind,
                DeviceTokenEndpointOutboxKind::Registered
                    | DeviceTokenEndpointOutboxKind::OwnerSetReplaced
            ) {
                self.reconcile_registration(event, owners.as_ref())
                    .await
                    .map_err(|error| error.to_string())?;
            }
        }
        if let Some(publisher) = self.publisher.as_ref().map_err(Clone::clone)? {
            publisher
                .publish(DeviceTokenEndpointInvalidation {
                    event_id: event.event_id,
                    key: event.key.clone(),
                    version: event.version,
                    kind: event.kind,
                })
                .await?;
        }
        Ok(())
    }

    /// Removes only inactive owner relations using the version read before the authorization lookup.
    async fn reconcile_registration(
        &self,
        event: &DeviceTokenEndpointOutboxEntity,
        owners: &dyn DeviceTokenLogoutAuthority<E>,
    ) -> Result<(), E> {
        let Some(mut endpoint) = self.repository.find(&event.key).await? else {
            return Ok(());
        };
        if endpoint.version < event.version {
            return Err(EndpointStoreError::Validation(
                "committed device-token registration version is not visible".into(),
            )
            .into());
        }
        for owner in endpoint.owner_snapshot.clone() {
            if !endpoint.owner_snapshot.contains(&owner)
                || owners
                    .has_active_device_owner(&DevicePushTokenScope {
                        tenant_id: event.key.tenant_id,
                        app_id: event.key.app_id,
                        user_id: owner.user_id,
                        device_id: owner.device_id,
                    })
                    .await?
            {
                continue;
            }
            self.repository
                .unregister(
                    &event.key,
                    owner,
                    endpoint.owner_snapshot,
                    Some(endpoint.version),
                )
                .await?;
            let Some(current) = self.repository.find(&event.key).await? else {
                break;
            };
            endpoint = current;
        }
        Ok(())
    }
}
