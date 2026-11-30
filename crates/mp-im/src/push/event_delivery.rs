//! Prepares compatible Updates events for the shared offline provider dispatcher.

use super::dispatch::{DispatchRequest, DispatchTargets, ExternalPushDispatch};
use super::external_push_policy::{evaluate_external_push, ExternalPushDecision};
#[cfg(feature = "postgres")]
use super::plain_dm;
use super::provider::PushPayload;
#[cfg(feature = "postgres")]
use crate::envelope::rpc::PgPool;
use crate::updates::types::PushNotification;
use mp_kernel::im_push::DevicePushProvider;

/// Work admitted by the offline notification policy.
pub struct ExternalPushWork {
    notification: PushNotification,
    kind: DeliveryKind,
}

enum DeliveryKind {
    Legacy {
        payload: PushPayload,
        event_id: String,
    },
    PlainDm(i64),
}

impl ExternalPushWork {
    /// Filters unsupported or silent notifications and prepares the legacy retry identity.
    pub fn for_notification(notification: &PushNotification) -> Option<Self> {
        let kind = match evaluate_external_push(notification) {
            ExternalPushDecision::AllowVisibleMessage(summary) => {
                let update = notification.update_message.as_ref();
                let event_id = update
                    .and_then(|update| update.event_id.clone())
                    .unwrap_or_else(|| {
                        let pts = update.map_or(0, |message| message.pts);
                        format!("message:{}:pts:{pts}", summary.message_id)
                    });
                DeliveryKind::Legacy {
                    payload: PushPayload::from_visible_message_summary(notification, &summary),
                    event_id,
                }
            }
            ExternalPushDecision::AllowPlainDm(pts) => DeliveryKind::PlainDm(pts),
            ExternalPushDecision::Skip(_) => return None,
        };
        Some(Self {
            notification: notification.clone(),
            kind,
        })
    }

    /// Rechecks canonical routing before submitting the first offline attempt.
    pub async fn deliver<R: DispatchTargets + ?Sized>(
        self,
        dispatcher: ExternalPushDispatch<'_, R>,
        websocket_delivered: bool,
        #[cfg(feature = "postgres")] plain_dm_pool: Option<PgPool>,
        credential_rejected: impl Fn(DevicePushProvider) + Sync,
    ) {
        let notification = &self.notification;
        let (payload, event_id, tenant, device_ids) = match self.kind {
            DeliveryKind::Legacy { payload, event_id } => {
                (payload, event_id, None, notification.device_ids.clone())
            }
            #[cfg(feature = "postgres")]
            DeliveryKind::PlainDm(pts) => {
                let Some(pool) = plain_dm_pool else {
                    tracing::debug!(pts, "canonical IM push route requires PostgreSQL");
                    return;
                };
                let route = match plain_dm::read_route(
                    pool,
                    notification.app_id,
                    notification.user_id,
                    pts,
                )
                .await
                {
                    Ok(Some(route)) => route,
                    Ok(None) => return,
                    Err(_) => {
                        tracing::warn!(
                            app_id = notification.app_id,
                            pts,
                            "could not read IM push route"
                        );
                        return;
                    }
                };
                let requested = &notification.device_ids;
                let devices = if requested.is_empty() || requested.iter().any(|id| *id <= 0) {
                    route.device_ids
                } else {
                    requested.clone()
                };
                if devices.is_empty() {
                    return;
                }
                (
                    route.payload,
                    plain_dm::retry_event_id(pts),
                    Some(route.tenant_id),
                    devices,
                )
            }
            #[cfg(not(feature = "postgres"))]
            DeliveryKind::PlainDm(pts) => {
                tracing::debug!(pts, "canonical IM push route requires PostgreSQL");
                return;
            }
        };
        dispatcher
            .deliver(
                DispatchRequest {
                    notification,
                    payload: &payload,
                    event_id: &event_id,
                    tenant,
                    device_ids: &device_ids,
                    websocket_delivered,
                },
                credential_rejected,
            )
            .await;
    }
}
