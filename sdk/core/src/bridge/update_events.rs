//! Bridge access to the ticket-scoped distribution telemetry queue.

use serde::Deserialize;
use serde_json::{json, Value};

use super::{AuthorizedBridgeCall, BridgeError, Rejection};
use crate::{
    mini_updates::events::{EventFlush, LaunchTrackEvent, LaunchTrackEventKind, TRACK_BATCH_MAX},
    MpSdk,
};

#[derive(Deserialize)]
struct UpdateEvent {
    #[serde(rename = "type")]
    kind: LaunchTrackEventKind,
    scene: Option<u32>,
    ts: i64,
    props: Option<EventProperties>,
}

#[derive(Deserialize)]
struct EventProperties {
    reason: Option<String>,
}

impl From<UpdateEvent> for LaunchTrackEvent {
    /// Translates the existing bridge envelope into the shared telemetry input.
    fn from(event: UpdateEvent) -> Self {
        Self {
            kind: event.kind,
            timestamp_ms: event.ts,
            scene: event.scene,
            reason: event.props.and_then(|props| props.reason),
        }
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
    if events.len() > TRACK_BATCH_MAX {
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
            LaunchTrackEvent::from(event)
                .into_event(app_id, &release)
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
