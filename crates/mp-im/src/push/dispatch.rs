//! Offline provider dispatch for compatibility IM events.

use std::sync::Arc;

use async_trait::async_trait;
use futures_util::{stream, StreamExt};
use mp_kernel::im_push::{DevicePushProvider, DevicePushTokenScope};
use tracing::Instrument;
use uuid::Uuid;

use super::external_push_failure_store::{
    ExternalPushEndpointIdentity, ExternalPushFailureRecord, ExternalPushFailureStore,
};
use super::provider::{ExternalPushProvider, PushPayload, PushResult};
use super::retry_config::ExternalPushRetryWorkerConfig;
use crate::updates::event_bus::dead_letter_store::now_unix_ts;
use crate::updates::traits::push_delivery::PushDeliveryBridge;
use crate::updates::types::{PushNotification, PushType};

const MAX_CONCURRENT_TARGETS: usize = 16;
const PUSH_ENQUEUE_SPAN: &str = "push.enqueue";
const PUSH_TERMINAL_FAILURE_SPAN: &str = "push.terminal_failure";

/// A resolved legacy token or encrypted endpoint supplied by the host.
#[async_trait]
pub trait DispatchTarget: Send + Sync {
    /// Returns the verified owner of this address.
    fn scope(&self) -> DevicePushTokenScope;

    /// Selects the vendor without opening the endpoint ciphertext.
    fn provider(&self) -> DevicePushProvider;

    /// Identifies the stored address version when the token uses endpoint storage.
    fn endpoint_identity(&self) -> Option<ExternalPushEndpointIdentity>;

    /// Sends using the resolved address through the selected vendor.
    async fn send(&self, provider: &dyn ExternalPushProvider, payload: &PushPayload) -> PushResult;
}

/// Resolves current addresses and removes only the address version rejected by a vendor.
#[async_trait]
pub trait DispatchTargets: Send + Sync {
    type Target: DispatchTarget;

    /// Returns the current addresses known to the host for this delivery scope.
    async fn resolve(
        &self,
        tenant: Option<Uuid>,
        app_id: i64,
        user_id: i64,
        device_ids: &[i64],
    ) -> Result<Vec<Self::Target>, String>;

    /// Removes or deactivates the rejected address if it is still current.
    async fn remove_invalid(&self, target: &Self::Target) -> Result<bool, String>;
}

/// Prepared vendor work with the durable event ID and the resolved notification scope.
pub struct DispatchRequest<'a> {
    pub notification: &'a PushNotification,
    pub payload: &'a PushPayload,
    pub event_id: &'a str,
    pub tenant: Option<Uuid>,
    /// Device addresses allowed by the caller, including any canonical route restriction.
    pub device_ids: &'a [i64],
    pub websocket_delivered: bool,
}

/// Sends first attempts for an IM event. The caller supplies platform persistence and metrics.
pub struct ExternalPushDispatch<'a, R: ?Sized> {
    pub targets: &'a R,
    pub providers: &'a [Arc<dyn ExternalPushProvider>],
    pub bridge: Option<&'a dyn PushDeliveryBridge>,
    pub failures: Option<&'a dyn ExternalPushFailureStore>,
}

impl<R: DispatchTargets + ?Sized> ExternalPushDispatch<'_, R> {
    /// Resolves targets, checks presence and runs independent provider attempts.
    pub async fn deliver(
        &self,
        request: DispatchRequest<'_>,
        credential_rejected: impl Fn(DevicePushProvider) + Sync,
    ) {
        let PushNotification {
            app_id, user_id, ..
        } = *request.notification;
        let targets = match self
            .targets
            .resolve(request.tenant, app_id, user_id, request.device_ids)
            .await
        {
            Ok(targets) => targets,
            Err(error) => {
                tracing::warn!(app_id, user_id, %error, "External push resolution failed");
                return;
            }
        };
        let mut targets = targets
            .into_iter()
            .filter_map(|target| {
                let scope = target.scope();
                matches_scope(&scope, request.tenant, app_id, user_id, request.device_ids)
                    .then_some((target, scope))
            })
            .collect::<Vec<_>>();
        if targets.is_empty() {
            tracing::debug!(app_id, user_id, "No matching IM push targets");
            return;
        }

        let presence = match self.bridge {
            Some(bridge) => bridge.online_update_devices(app_id, user_id).await,
            None => Ok(None),
        };
        match presence {
            Ok(None) if request.websocket_delivered => return,
            Ok(None) => {}
            Ok(Some(online)) => targets.retain(|(_, scope)| !online.contains(&scope.device_id)),
            Err(stage) => {
                tracing::debug!(app_id, stage, "IM device presence unavailable");
                return;
            }
        }

        stream::iter(targets)
            .for_each_concurrent(MAX_CONCURRENT_TARGETS, |(target, scope)| {
                let request = &request;
                let rejected = &credential_rejected;
                async move {
                    self.deliver_target(request, target, scope, rejected).await;
                }
            })
            .await;
    }

    /// Claims the first attempt, sends it and records its outcome against the exact endpoint.
    async fn deliver_target(
        &self,
        request: &DispatchRequest<'_>,
        target: R::Target,
        scope: DevicePushTokenScope,
        credential_rejected: &(impl Fn(DevicePushProvider) + Sync),
    ) {
        let DevicePushTokenScope {
            tenant_id,
            app_id,
            user_id,
            device_id,
        } = scope;
        let PushNotification {
            push_type,
            ref device_ids,
            ..
        } = *request.notification;
        let platform_name = target.provider().as_str();
        let endpoint_identity = target.endpoint_identity();
        let Some(provider) = self
            .providers
            .iter()
            .find(|provider| provider.name() == platform_name && provider.is_available())
        else {
            let reason = "no_available_provider";
            let error = format!("no provider for platform={platform_name}");
            let observed_at = now_unix_ts();
            let context = format_external_push_failure_context(
                app_id,
                user_id,
                device_ids,
                push_type,
                "none",
                &error,
                observed_at,
                "terminal:no_available_provider",
            );
            tracing::debug!(device_id, %context, "No available external push provider");
            let mut failure = ExternalPushFailureRecord::terminal(
                app_id,
                user_id,
                device_ids.clone(),
                Some(device_id),
                push_type,
                "none",
                error,
                observed_at,
                reason,
            );
            failure.endpoint_identity = endpoint_identity;
            record_push_terminal_failure_span(push_type, "none", reason);
            self.record_failure(failure);
            return;
        };
        if let Some(bridge) = self.bridge {
            let mut delivery_key = format!(
                "{app_id}:{user_id}:{device_id}:{push_type:?}:{tenant_id}:{}:{}",
                provider.name(),
                request.event_id,
            );
            if let Some(endpoint) = &endpoint_identity {
                endpoint.scope_event_id(&mut delivery_key);
            }
            match bridge.claim_external_push(&delivery_key).await {
                Ok(true) => {}
                Ok(false) => return,
                Err(stage) => {
                    tracing::debug!(app_id, stage, "IM vendor push claim unavailable");
                    return;
                }
            }
        }

        let span = tracing::info_span!(
            PUSH_ENQUEUE_SPAN,
            delivery.stage = "push_enqueue",
            push.type = push_type_name(push_type),
            push.channel = %provider.name(),
            status = tracing::field::Empty,
            error.type = tracing::field::Empty
        );
        let (reason, error) = match target
            .send(provider.as_ref(), request.payload)
            .instrument(span.clone())
            .await
        {
            PushResult::Sent => {
                span.record("status", "delivered");
                span.record("error.type", "none");
                return;
            }
            PushResult::InvalidToken => {
                span.record("status", "error");
                span.record("error.type", "invalid_token");
                if let Err(error) = self
                    .targets
                    .remove_invalid(&target)
                    .instrument(span.clone())
                    .await
                {
                    tracing::warn!(app_id, %error, "External push invalid-token cleanup failed");
                }
                return;
            }
            PushResult::Transient(error) => ("transient", error),
            PushResult::Unavailable(error) => ("provider_unavailable", error),
            PushResult::CredentialRejected => (
                "credential_rejected",
                "upstream credentials rejected".into(),
            ),
        };
        let observed_at = now_unix_ts();
        let mut failure = ExternalPushFailureRecord::terminal(
            app_id,
            user_id,
            device_ids.clone(),
            Some(device_id),
            push_type,
            provider.name(),
            error,
            observed_at,
            reason,
        );
        failure.endpoint_identity = endpoint_identity;
        if reason == "transient" {
            let config = ExternalPushRetryWorkerConfig::from_env();
            let due = observed_at.saturating_add(config.base_backoff_seconds.max(1));
            let outcome = self.failures.map(|store| {
                store.enqueue_retry(failure.schedule_retry(request.event_id.to_owned(), due))
            });
            if matches!(outcome, Some(Ok(()))) {
                tracing::debug!(
                    app_id,
                    provider = provider.name(),
                    "External push retry queued"
                );
                span.record("status", "pending");
                span.record("error.type", reason);
            } else {
                tracing::warn!(
                    app_id,
                    provider = provider.name(),
                    "External push retry queue unavailable"
                );
                span.record("status", "error");
                span.record("error.type", "retry_queue_unavailable");
            }
            return;
        }

        self.record_failure(failure);
        if reason == "credential_rejected" {
            credential_rejected(target.provider());
        }
        record_push_terminal_failure_span(push_type, provider.name(), reason);
    }

    /// Saves a terminal failure using the host's persistence adapter.
    fn record_failure(&self, record: ExternalPushFailureRecord) {
        if let Some(store) = self.failures {
            if let Err(error) = store.save_failure(record) {
                tracing::warn!(%error, "External push failure record save failed");
            }
        }
    }
}

/// Preserves the tracing labels used by existing IM dashboards.
fn push_type_name(push_type: PushType) -> &'static str {
    match push_type {
        PushType::Realtime | PushType::RealtimeAccount { .. } => "realtime",
        PushType::PtsUpdate => "pts_update",
        PushType::QtsUpdate => "qts_update",
        PushType::ChannelUpdate => "channel_update",
        PushType::DeviceSeqUpdate => "device_seq_update",
        PushType::SupergroupUpdate => "other",
    }
}

/// Emits the terminal provider failure event with the existing span attributes.
fn record_push_terminal_failure_span(push_type: PushType, push_channel: &str, reason: &str) {
    let span = tracing::info_span!(
        PUSH_TERMINAL_FAILURE_SPAN,
        delivery.stage = "push_terminal_failure",
        push.type = push_type_name(push_type),
        push.channel = %push_channel,
        status = "error",
        error.type = %reason,
    );
    let _guard = span.enter();
    tracing::info!("external push terminal failure observed");
}

/// Formats the fields used to diagnose a missing configured provider.
#[allow(clippy::too_many_arguments)]
fn format_external_push_failure_context(
    app_id: i64,
    user_id: i64,
    device_ids: &[i64],
    push_type: PushType,
    provider: &str,
    provider_error: &str,
    first_failed_at: i64,
    next_retry_at_or_status: &str,
) -> String {
    format!(
        "app_id={app_id}, user_id={user_id}, device_ids={device_ids:?}, push_type={push_type:?}, provider={provider}, provider_error={provider_error}, first_failed_at={first_failed_at}, next_retry_at_or_status={next_retry_at_or_status}"
    )
}

/// Verifies that the resolved endpoint is in the requested delivery scope.
pub(super) fn matches_scope(
    scope: &DevicePushTokenScope,
    tenant: Option<Uuid>,
    app_id: i64,
    user_id: i64,
    device_ids: &[i64],
) -> bool {
    tenant.is_none_or(|tenant| scope.tenant_id == tenant)
        && scope.app_id == app_id
        && scope.user_id == user_id
        && scope.device_id > 0
        && (device_ids.is_empty()
            || device_ids.iter().any(|id| *id <= 0)
            || device_ids.contains(&scope.device_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_push_failure_context_contains_required_fields() {
        let context = format_external_push_failure_context(
            9,
            42,
            &[1, 2],
            PushType::PtsUpdate,
            "fcm",
            "FCM_DOWN",
            1_700_000_000,
            "terminal:provider_unavailable",
        );

        assert!(context.contains("app_id=9"));
        assert!(context.contains("user_id=42"));
        assert!(context.contains("device_ids=[1, 2]"));
        assert!(context.contains("push_type=PtsUpdate"));
        assert!(context.contains("provider=fcm"));
        assert!(context.contains("provider_error=FCM_DOWN"));
        assert!(context.contains("first_failed_at=1700000000"));
        assert!(context.contains("next_retry_at_or_status=terminal:provider_unavailable"));
    }

    /// A correct tenant alone does not authorize an endpoint for an explicit delivery.
    #[test]
    fn rejects_resolved_targets_outside_the_requested_scope() {
        let tenant = Uuid::from_u128(1);
        let scope = DevicePushTokenScope {
            tenant_id: tenant,
            app_id: 9,
            user_id: 42,
            device_id: 7,
        };
        assert!(matches_scope(&scope, Some(tenant), 9, 42, &[7]));
        assert!(!matches_scope(&scope, Some(tenant), 9, 42, &[8]));
        assert!(!matches_scope(&scope, Some(tenant), 10, 42, &[7]));
        assert!(!matches_scope(&scope, Some(tenant), 9, 43, &[7]));
        assert!(!matches_scope(
            &scope,
            Some(Uuid::from_u128(2)),
            9,
            42,
            &[7]
        ));
        assert!(matches_scope(&scope, None, 9, 42, &[]));
    }
}
