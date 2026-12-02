//! Bridge access to the ticket-scoped distribution telemetry queue.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::{AuthorizedBridgeCall, BridgeError, Rejection};
use crate::{
    mini_updates::events::{DistEvent, EventFlush},
    MpSdk,
};

const MAX_BRIDGE_EVENTS: usize = 50;

#[derive(Deserialize)]
struct UpdateEvent {
    #[serde(rename = "type")]
    kind: String,
    scene: Option<u32>,
    ts: i64,
    props: Option<EventProperties>,
}

#[derive(Deserialize)]
struct EventProperties {
    reason: Option<String>,
}

impl UpdateEvent {
    /// Takes the application and release from the ticket and admits only platform telemetry.
    fn into_event(self, app_id: &str, version: i64, scene: u32) -> Option<DistEvent> {
        let reason = match self.kind.as_str() {
            "launch" | "update_check" | "update_downloaded" | "update_applied" => None,
            "update_failed" => {
                let reason = self.props.and_then(|props| props.reason);
                Some(match reason.as_deref() {
                    Some(value @ ("network" | "sha_mismatch" | "unzip" | "disk")) => {
                        value.to_owned()
                    }
                    _ => "other".into(),
                })
            }
            _ => return None,
        };
        Some(DistEvent {
            app_id: app_id.to_owned(),
            event_id: Some(Uuid::new_v4().to_string()),
            locale: "und".into(),
            reason,
            scene: self.scene.unwrap_or(scene).to_string(),
            ts: DateTime::<Utc>::from_timestamp_millis(self.ts)?.to_rfc3339(),
            r#type: self.kind,
            version_code: version,
        })
    }
}

/// Records one bounded bridge request in the durable application queue.
pub(super) async fn track(
    sdk: &MpSdk,
    mut call: AuthorizedBridgeCall,
) -> Result<Value, BridgeError> {
    let request_id = Some(call.request_id);
    let invalid = || BridgeError::new(Rejection::InvalidField("events"), request_id);
    let app_id = call.policy.namespace.app_id();
    let events: Vec<UpdateEvent> =
        serde_json::from_value(call.parameters.remove("events").ok_or_else(invalid)?)
            .map_err(|_| invalid())?;
    if events.len() > MAX_BRIDGE_EVENTS {
        return Err(invalid());
    }
    let release = sdk
        .tickets
        .launch_info(&call.ticket, app_id)
        .map_err(|cause| BridgeError::from_sdk(cause, request_id))?
        .ok_or_else(|| {
            BridgeError::new(
                Rejection::SurfaceDisabled("launch_info_unavailable"),
                request_id,
            )
        })?;
    let events = events
        .into_iter()
        .map(|event| {
            event
                .into_event(app_id, release.version_code, release.scene)
                .ok_or_else(invalid)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let queue = sdk
        .event_queue(app_id)
        .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
    let queued = queue
        .enqueue(events)
        .await
        .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
    tracing::debug!(queued, "queued bridge telemetry");
    Ok(json!({"queued": queued}))
}

/// Sends one existing signed batch and reports only events accepted by distribution.
pub(super) async fn flush(sdk: &MpSdk, call: AuthorizedBridgeCall) -> Result<Value, BridgeError> {
    let request_id = Some(call.request_id);
    let device = sdk
        .device_sessions()
        .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
    let result = sdk
        .flush_events(
            call.policy.namespace.app_id(),
            "unknown",
            &device.metadata().platform,
        )
        .await
        .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
    let sent = match result {
        EventFlush::Delivered { accepted, .. } => accepted,
        EventFlush::Empty | EventFlush::Deferred { .. } => 0,
    };
    tracing::debug!(sent, "flushed bridge telemetry");
    Ok(json!({"sent": sent}))
}
