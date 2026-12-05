//! Native media handlers for the mini-program bridge.

use std::sync::Arc;

use serde::Serialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::{AuthorizedBridgeCall, BridgeError, Rejection};
use crate::{
    app_session::{
        AppVideoTask, ComposeVideoOptions, CompressImageOptions, CompressVideoOptions,
        TranscodeVideoOptions,
    },
    media::MediaTaskStatus,
    MpSdk, SdkError,
};

/// Encodes a local application image through the same facade as a trusted native host.
pub(super) async fn compress_image(
    sdk: &Arc<MpSdk>,
    call: AuthorizedBridgeCall,
) -> Result<Value, BridgeError> {
    let id = Some(call.request_id);
    let session = sdk
        .bound_bridge_session(&call.policy.namespace, call.ticket)
        .map_err(|error| BridgeError::from_sdk(error, id))?;
    let options: CompressImageOptions = serde_json::from_value(Value::Object(call.parameters))
        .map_err(|_| BridgeError::new(Rejection::InvalidField("options"), id))?;
    let media = session
        .media()
        .map_err(|error| media_failure(error.record().code, id))?;
    let encoded = media
        .compress_image(options)
        .await
        .map_err(|error| media_failure(error.record().code, id))?;
    serde_json::to_value(encoded).map_err(|_| BridgeError::new(Rejection::Unavailable, id))
}

/// Queues video encoding through the same authorized facade as a trusted native host.
pub(super) async fn submit_video(
    sdk: &Arc<MpSdk>,
    call: AuthorizedBridgeCall,
    event: &str,
) -> Result<Value, BridgeError> {
    let id = Some(call.request_id);
    let session = sdk
        .bound_bridge_session(&call.policy.namespace, call.ticket)
        .map_err(|error| BridgeError::from_sdk(error, id))?;
    let invalid_options = |_| BridgeError::new(Rejection::InvalidField("options"), id);
    let arguments = Value::Object(call.parameters);
    let failure = |error: SdkError| video_failure(error.record().code, id);
    let media = session.media().map_err(failure)?;
    let task = match event {
        "MPMedia.transcode" => {
            let options: TranscodeVideoOptions =
                serde_json::from_value(arguments).map_err(invalid_options)?;
            media.transcode_video(options).await
        }
        "MPMedia.compose" => {
            let options: ComposeVideoOptions =
                serde_json::from_value(arguments).map_err(invalid_options)?;
            media.compose_video(options).await
        }
        _ => {
            let options: CompressVideoOptions =
                serde_json::from_value(arguments).map_err(invalid_options)?;
            media.compress_video(options).await
        }
    }
    .map_err(failure)?;
    Ok(json!({"task_id": task.task_id}))
}

/// Reads or cancels the video task owned by the exact authorized launch.
pub(super) fn video_task(
    sdk: &Arc<MpSdk>,
    call: AuthorizedBridgeCall,
    cancel: bool,
) -> Result<Value, BridgeError> {
    let id = Some(call.request_id);
    let session = sdk
        .bound_bridge_session(&call.policy.namespace, call.ticket)
        .map_err(|error| BridgeError::from_sdk(error, id))?;
    let task_id = task_id(&call.parameters)
        .ok_or_else(|| BridgeError::new(Rejection::InvalidField("task_id"), id))?;
    let failure = |error: SdkError| video_failure(error.record().code, id);
    let media = session.media().map_err(failure)?;
    let task = if cancel {
        media.cancel_video_task(task_id)
    } else {
        media.video_task(task_id)
    }
    .map_err(failure)?;
    serde_json::to_value(MediaTaskView::new(task))
        .map_err(|_| BridgeError::new(Rejection::Unavailable, id))
}

/// Extracts the opaque, non-empty task identifier used by command and watch calls.
pub(super) fn task_id(parameters: &Map<String, Value>) -> Option<&str> {
    parameters
        .get("task_id")
        .and_then(Value::as_str)
        .filter(|task_id| !task_id.trim().is_empty())
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct MediaTaskView {
    task_id: String,
    status: &'static str,
    progress: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Value>,
}

impl MediaTaskView {
    /// Shares the stable wire state and redacted failures between reads and pushes.
    fn new(task: AppVideoTask) -> Self {
        let status = match task.status {
            MediaTaskStatus::Pending => "queued",
            status => status.as_str(),
        };
        let error = (task.status == MediaTaskStatus::Failed).then(|| {
            video_failure(task.error_code.unwrap_or(1000), None).to_failure_body("MPMedia.getTask")
        });
        Self {
            task_id: task.task_id,
            status,
            progress: task.progress,
            output_path: task.output_path,
            error_code: task.error_code,
            error,
        }
    }
}

/// Video-task payload delivered to one logical bridge watch.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct MediaTaskEvent {
    kind: &'static str,
    #[serde(flatten)]
    task: MediaTaskView,
}

impl MediaTaskEvent {
    /// Creates the task payload shared by this module's physical listener.
    pub(super) fn new(task: AppVideoTask) -> Self {
        Self {
            kind: "task",
            task: MediaTaskView::new(task),
        }
    }
}

/// Keeps task-specific rejections distinct from errors of an input file or image.
fn video_failure(code: i32, id: Option<Uuid>) -> BridgeError {
    match code {
        1002 => BridgeError::new(Rejection::MediaTaskNotFound, id),
        1304 => BridgeError::new(Rejection::VideoTaskLimitExceeded, id),
        code => media_failure(code, id),
    }
}

/// Maps media errors to fixed bridge diagnostics without exposing the source or local filesystem.
fn media_failure(code: i32, id: Option<Uuid>) -> BridgeError {
    let rejection = match code {
        1001 => Rejection::InvalidField("options"),
        1103 => Rejection::InvalidVirtualPath,
        1304 => Rejection::MediaLimitExceeded,
        1600 => Rejection::FileNotFound,
        3004 => Rejection::CapabilityNotDeclared("media"),
        9012 => Rejection::SurfaceDisabled("path_resolver_unavailable"),
        9016 => Rejection::MediaUnsupported,
        code => return BridgeError::from_sdk_code(code, id),
    };
    BridgeError::new(rejection, id)
}
