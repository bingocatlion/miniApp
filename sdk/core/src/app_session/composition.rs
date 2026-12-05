//! Application composition with signed sources and SDK-owned scratch files.

use std::{
    collections::{hash_map::Entry, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
};

use mp_kernel::ids::PublicIdKind;
use serde::Deserialize;
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::{
    file::{PlatformMediaCompositionProcessor, PlatformMediaCompositionRequest},
    media::{composition::validate_request, unsupported_error, webm, MediaTaskRequest},
    SdkError, SdkResult,
};

static WEBM_WORKERS: Semaphore = Semaphore::const_new(2);

use super::{
    video::{path_string, verify_mp4, video_io, VideoTask},
    AppLifetime, AppSession, AppVideoTask, MediaClient,
};

/// A local export over the existing timeline format and application-owned platform file IDs.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComposeVideoOptions {
    pub timeline: Value,
    pub output: Value,
}

impl ComposeVideoOptions {
    /// Reuses the platform timeline validator and reserves path fields for the native boundary.
    fn into_request(self) -> SdkResult<MediaTaskRequest> {
        if contains_location(&self.timeline) || contains_location(&self.output) {
            return Err(SdkError::api_failure(
                1103,
                "composition accepts file references only".into(),
            ));
        }
        let mut request = MediaTaskRequest {
            op: "compose".into(),
            input: None,
            engine_policy: Some("ForcePlatformNative".into()),
            output: self.output,
            timeline: self.timeline,
            options: json!({"app_session":true}),
        };
        if let Some(tracks) = request
            .timeline
            .get_mut("tracks")
            .and_then(Value::as_array_mut)
        {
            for track in tracks {
                if track["kind"].as_str() == Some("video") && track.get("transform").is_none() {
                    track["transform"] = json!({});
                }
            }
        }
        let summary = validate_request(&request)?;
        for source in summary.source_file_ids {
            PublicIdKind::File.decode(&source).ok_or_else(|| {
                SdkError::invalid_input("invalid composition source file reference")
            })?;
        }
        let resolution = request
            .output
            .get("resolution")
            .unwrap_or(&request.timeline["canvas"]);
        let dimension = |name| {
            resolution
                .get(name)
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .filter(|value| *value > 0)
                .ok_or_else(|| SdkError::invalid_input("invalid composition output resolution"))
        };
        request.output["resolution"] =
            json!({"width":dimension("width")?, "height":dimension("height")?});
        Ok(request)
    }
}

/// Blocks caller-supplied filesystem locations before expanding any authorized references.
fn contains_location(value: &Value) -> bool {
    match value {
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            matches!(
                key.as_str(),
                "path" | "local_path" | "output_local_path" | "url" | "uri"
            ) || contains_location(value)
        }),
        Value::Array(values) => values.iter().any(contains_location),
        _ => false,
    }
}

impl MediaClient {
    /// Queues a composition using this launch's file.read grant and native renderer.
    pub async fn compose_video(&self, options: ComposeVideoOptions) -> SdkResult<AppVideoTask> {
        let (sdk, lifetime, tasks) = self.video_context()?;
        self.app.require_capability("file")?;
        let processor = sdk
            .media_composition_processor
            .clone()
            .ok_or_else(|| unsupported_error("native composition processor unavailable"))?;
        let request = options.into_request()?;
        let folder = self
            .app
            .with_sandbox(|sandbox| {
                tempfile::Builder::new()
                    .prefix("mp-compose-")
                    .tempdir_in(sandbox.temporary_directory()?)
                    .map_err(|_| video_io())
            })
            .await?;
        let app = self.app.clone();
        let id = uuid::Uuid::new_v4().to_string();
        tasks.submit(
            &sdk,
            lifetime,
            id.clone(),
            move |lifetime, task| async move {
                compose(app, processor, id, request, folder, lifetime, task).await
            },
        )
    }
}

/// Downloads under the ticket, then holds the drafts until the platform callback has stopped.
async fn compose(
    app: AppSession,
    processor: Arc<dyn PlatformMediaCompositionProcessor>,
    id: String,
    mut request: MediaTaskRequest,
    folder: TempDir,
    lifetime: AppLifetime,
    task: Arc<VideoTask>,
) -> SdkResult<(TempDir, String)> {
    let inputs = tempfile::Builder::new()
        .prefix("inputs-")
        .tempdir_in(folder.path())
        .map_err(|_| video_io())?;
    let sources = tokio::select! {
        biased;
        ended = task.ended(&lifetime) => { ended?; return Err(SdkError::operation_cancelled()); }
        result = stage_sources(&app, &mut request.timeline, inputs.path()) => result?,
    };
    if request.timeline["tracks"]
        .as_array()
        .is_some_and(|tracks| tracks.iter().any(|track| track["kind"] == "webm"))
    {
        let stop = CancellationToken::new();
        task.wait_for_encoder(
            &lifetime,
            async {
                if processor.uses_sdk_webm_frames().await {
                    prepare_webm_tracks(&mut request.timeline, inputs.path(), &stop).await?;
                }
                Ok(())
            },
            || async {
                stop.cancel();
                Ok(())
            },
        )
        .await?;
    }
    let output = folder.path().join("composition.mp4");
    let request_json = serde_json::to_string(&request)
        .map_err(|_| SdkError::serialization("invalid native composition request"))?;
    let result = task
        .wait_for_encoder(
            &lifetime,
            processor.compose_media(PlatformMediaCompositionRequest {
                task_id: id.clone(),
                request_json,
                output_local_path: path_string(output.clone())?,
            }),
            || async { processor.cancel_composition_task(&id).await.map(|_| ()) },
        )
        .await?;
    if Path::new(&result.output_local_path) != output {
        return Err(SdkError::permission_denied(
            "composition processor changed its output destination",
        ));
    }
    app.with_sandbox(move |sandbox| {
        if output
            .symlink_metadata()
            .map_err(|_| video_io())?
            .file_type()
            .is_symlink()
        {
            return Err(SdkError::permission_denied(
                "composition processor redirected its output",
            ));
        }
        let virtual_path = sandbox.to_virtual(&output)?;
        for source in sources.values() {
            verify_mp4(source, &output)?;
        }
        inputs.close().map_err(|_| video_io())?;
        Ok((folder, virtual_path))
    })
    .await
}

/// Resolves each distinct published source via app-scoped Open API access and sets trusted paths.
async fn stage_sources(
    app: &AppSession,
    timeline: &mut Value,
    directory: &Path,
) -> SdkResult<HashMap<String, PathBuf>> {
    let tracks = timeline["tracks"]
        .as_array_mut()
        .ok_or_else(|| SdkError::invalid_input("invalid composition tracks"))?;
    let mut staged = HashMap::<String, PathBuf>::new();
    for track in tracks {
        let reference = track["source"]["file_id"]
            .as_str()
            .map(str::trim)
            .ok_or_else(|| SdkError::invalid_input("missing composition source"))?
            .to_owned();
        let path = if let Some(previous) = staged.get(&reference) {
            previous.clone()
        } else {
            let mut destination = directory.join(staged.len().to_string());
            let metadata = app.download_file_to_path(&reference, &destination).await?;
            if let Some(suffix) = Path::new(&metadata.filename)
                .extension()
                .and_then(|suffix| suffix.to_str())
                .filter(|suffix| {
                    suffix.len() <= 10 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
                })
            {
                let named = destination.with_extension(suffix);
                tokio::fs::rename(&destination, &named)
                    .await
                    .map_err(|_| video_io())?;
                destination = named;
            }
            staged.insert(reference.clone(), destination.clone());
            destination
        };
        track["source"] =
            json!({"kind":"cached_file", "file_id":reference, "local_path":path_string(path)?});
    }
    Ok(staged)
}

/// Adds prepared frame data to the tracks that consume the same staged WebM source.
async fn prepare_webm_tracks(
    timeline: &mut Value,
    directory: &Path,
    cancel: &CancellationToken,
) -> SdkResult<()> {
    let _worker = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(SdkError::operation_cancelled()),
        permit = WEBM_WORKERS.acquire() => permit.map_err(|_| video_io())?,
    };
    let tracks = timeline["tracks"]
        .as_array_mut()
        .ok_or_else(|| SdkError::invalid_input("invalid composition tracks"))?;
    let mut prepared = HashMap::<PathBuf, Value>::new();
    for track in tracks.iter_mut().filter(|track| track["kind"] == "webm") {
        let source = &mut track["source"];
        let path = source["local_path"]
            .as_str()
            .map(PathBuf::from)
            .ok_or_else(video_io)?;
        let manifest = match prepared.entry(path.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let stop = cancel.clone();
                let directory = directory.to_owned();
                let decoded =
                    tokio::task::spawn_blocking(move || webm::prepare(&path, &directory, &stop))
                        .await
                        .map_err(|_| video_io())??;
                entry.insert(serde_json::to_value(decoded).map_err(|_| video_io())?)
            }
        };
        source["webm_frames"] = manifest.clone();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn should_share_prepared_frames_when_two_tracks_reference_the_same_webm() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("overlay.webm");
        std::fs::write(
            &source,
            include_bytes!("../../tests/fixtures/media/alpha-vp9.webm"),
        )
        .unwrap();
        let track = json!({"kind":"webm","source":{"file_id":"asset","local_path":source}});
        let mut timeline = json!({"tracks":[track.clone(),track,{"kind":"video","source":{"local_path":"base.mp4"}}]});

        prepare_webm_tracks(&mut timeline, folder.path(), &CancellationToken::new())
            .await
            .unwrap();

        let first = &timeline["tracks"][0]["source"]["webm_frames"];
        assert_eq!(first, &timeline["tracks"][1]["source"]["webm_frames"]);
        assert_eq!(first["duration_us"], 200_000);
        assert_eq!(first["frames"][1]["at_us"], 100_000);
        assert!(Path::new(first["frames"][1]["local_path"].as_str().unwrap()).is_file());
        assert_eq!(timeline["tracks"][0]["source"]["local_path"], json!(source));
        assert!(timeline["tracks"][2]["source"].get("webm_frames").is_none());
    }
}
