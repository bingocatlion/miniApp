//! Video jobs owned by a native application's exact launch ticket.

use std::{
    collections::HashMap,
    fs::File,
    future::Future,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard,
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tempfile::TempDir;
use tokio::sync::{watch, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::{
    file::{
        PlatformMediaProcessor, PlatformVideoUploadProcessRequest, VideoTranscodeOptions,
        VideoTranscodePolicy,
    },
    media::{unsupported_error, MediaTaskStatus},
    MpSdk, SdkError, SdkResult,
};

use super::{AppLifetime, AppSession, MediaClient};

const MAX_TASKS_PER_LAUNCH: usize = 128;
const CANCEL_RETRY: Duration = Duration::from_millis(100);
static VIDEO_WORKERS: Semaphore = Semaphore::const_new(2);

/// The native encoder's quality preset.
#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoQuality {
    Low,
    #[default]
    Medium,
    High,
}

/// Options for the native video compressor. Input and output are application virtual paths.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompressVideoOptions {
    pub path: String,
    pub quality: Option<VideoQuality>,
    pub bitrate_kbps: Option<u32>,
    pub max_resolution: Option<u32>,
}

impl CompressVideoOptions {
    /// Converts mini-program quality and bitrate units to the existing native processor request.
    fn native_options(&self) -> SdkResult<VideoTranscodeOptions> {
        if self
            .bitrate_kbps
            .is_some_and(|value| !(1..=200_000).contains(&value))
            || self
                .max_resolution
                .is_some_and(|value| !matches!(value, 240 | 360 | 480 | 720 | 1080))
        {
            return Err(SdkError::invalid_input(
                "unsupported video compression options",
            ));
        }
        let quality = match self.quality.unwrap_or_default() {
            VideoQuality::Low => "low",
            VideoQuality::Medium => "medium",
            VideoQuality::High => "high",
        };
        Ok(VideoTranscodeOptions {
            policy: VideoTranscodePolicy::ForcePlatformNative,
            resolution_preset: self.max_resolution.map(|height| format!("{height}p")),
            quality: Some(quality.into()),
            target_bitrate: self.bitrate_kbps.map(|kbps| u64::from(kbps) * 1000),
            audio_codec: "aac".into(),
            keep_original_when_smaller: false,
            ..Default::default()
        })
    }
}

/// The container of an application video transcode.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoContainer {
    Mp4,
}

/// Output video stream codec chosen at submission.
#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    #[default]
    H264,
    Hevc,
}

impl VideoCodec {
    /// Writes the name already used by the native media processor contract.
    fn as_str(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
        }
    }
}

/// Output audio stream codec for an input that contains audio.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoAudioCodec {
    Aac,
}

/// Requested MP4 format for a local application file. Omitted codecs mean H.264 and AAC.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscodeVideoOptions {
    pub path: String,
    pub container: VideoContainer,
    pub video_codec: Option<VideoCodec>,
    pub audio_codec: Option<VideoAudioCodec>,
}

impl TranscodeVideoOptions {
    /// Maps the supported wire codecs to the platform request without allowing passthrough.
    fn native_options(&self) -> VideoTranscodeOptions {
        let container = match self.container {
            VideoContainer::Mp4 => "mp4",
        };
        let audio_codec = match self.audio_codec.unwrap_or(VideoAudioCodec::Aac) {
            VideoAudioCodec::Aac => "aac",
        };
        VideoTranscodeOptions {
            policy: VideoTranscodePolicy::ForcePlatformNative,
            video_codec: self.video_codec.unwrap_or_default().as_str().into(),
            audio_codec: audio_codec.into(),
            container: container.into(),
            keep_original_when_smaller: false,
            ..Default::default()
        }
    }
}

/// One video job's public snapshot. Local filenames and encoder diagnostics stay with the host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AppVideoTask {
    pub task_id: String,
    pub status: MediaTaskStatus,
    pub progress: u32,
    pub output_path: Option<String>,
    pub error_code: Option<i32>,
}

#[derive(Default)]
pub(crate) struct VideoTasks {
    tasks: Mutex<HashMap<String, Arc<VideoTask>>>,
    changed: watch::Sender<()>,
}

impl VideoTasks {
    /// Schedules a single ticket-owned media job on the common encoder concurrency limit.
    pub(super) fn submit<F>(
        &self,
        sdk: &MpSdk,
        lifetime: AppLifetime,
        id: String,
        operation: impl FnOnce(AppLifetime, Arc<VideoTask>) -> F + Send + 'static,
    ) -> SdkResult<AppVideoTask>
    where
        F: Future<Output = SdkResult<(TempDir, String)>> + Send + 'static,
    {
        lifetime.check()?;
        let (task, initial) = self.insert(id)?;
        sdk.runtime().spawn(async move {
            if let Err(error) = task.run(lifetime, operation).await {
                tracing::debug!(code = error.record().code, "video task worker unavailable");
            }
        });
        Ok(initial)
    }

    /// Reserves a task without evicting completed results that the launch may still query.
    fn insert(&self, task_id: String) -> SdkResult<(Arc<VideoTask>, AppVideoTask)> {
        let mut tasks = self.tasks.lock().map_err(|_| task_store_error())?;
        if tasks.len() >= MAX_TASKS_PER_LAUNCH {
            return Err(SdkError::api_failure(
                1304,
                "video task limit reached".into(),
            ));
        }
        let initial = AppVideoTask {
            task_id: task_id.clone(),
            status: MediaTaskStatus::Pending,
            progress: 0,
            output_path: None,
            error_code: None,
        };
        let task = Arc::new(VideoTask {
            snapshot: Mutex::new(initial.clone()),
            cancelled: CancellationToken::new(),
            changed: self.changed.clone(),
        });
        tasks.insert(task_id, task.clone());
        Ok((task, initial))
    }

    /// Looks up only IDs belonging to this launch.
    fn get(&self, task_id: &str) -> SdkResult<Arc<VideoTask>> {
        self.find(task_id)?
            .ok_or_else(|| SdkError::not_found("video task not found for this launch"))
    }

    /// Resolves the task for a logical watch without changing legacy lifetime-only watches.
    pub(crate) fn find(&self, task_id: &str) -> SdkResult<Option<Arc<VideoTask>>> {
        let tasks = self.tasks.lock().map_err(|_| task_store_error())?;
        Ok(tasks.get(task_id).cloned())
    }

    /// Wakes the physical bridge stream when any task on this ticket changes.
    pub(crate) fn subscribe(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }
}

pub(crate) struct VideoTask {
    snapshot: Mutex<AppVideoTask>,
    cancelled: CancellationToken,
    changed: watch::Sender<()>,
}

impl VideoTask {
    /// Waits for an encoder slot before starting work for the active launch.
    async fn run<F>(
        self: Arc<Self>,
        lifetime: AppLifetime,
        operation: impl FnOnce(AppLifetime, Arc<Self>) -> F,
    ) -> SdkResult<()>
    where
        F: Future<Output = SdkResult<(TempDir, String)>>,
    {
        let _worker = tokio::select! {
            biased;
            () = lifetime.ended() => { self.cancel()?; return Ok(()); }
            () = self.cancelled.cancelled() => return Ok(()),
            worker = VIDEO_WORKERS.acquire() => worker.map_err(|_| task_store_error())?,
        };
        if !self.start()? {
            return Ok(());
        }
        let result = operation(lifetime.clone(), self.clone()).await;
        self.finish(&lifetime, result)
    }

    /// Cancels work when the logical task or the launch lifetime ends.
    pub(super) async fn ended(&self, lifetime: &AppLifetime) -> SdkResult<()> {
        tokio::select! {
            biased;
            () = lifetime.ended() => { self.cancel()?; }
            () = self.cancelled.cancelled() => {},
        }
        Ok(())
    }

    /// Keeps scratch files alive until a native worker completes or acknowledges cancellation.
    pub(super) async fn wait_for_encoder<T, C>(
        &self,
        lifetime: &AppLifetime,
        operation: impl Future<Output = SdkResult<T>>,
        mut cancel: impl FnMut() -> C,
    ) -> SdkResult<T>
    where
        C: Future<Output = SdkResult<()>>,
    {
        let started = AtomicBool::new(false);
        let operation = async {
            started.store(true, Ordering::Relaxed);
            operation.await
        };
        tokio::pin!(operation);
        tokio::select! {
            biased;
            ended = self.ended(lifetime) => ended?,
            result = &mut operation => return result,
        }
        if !started.load(Ordering::Relaxed) {
            return Err(SdkError::operation_cancelled());
        }
        loop {
            if cancel().await.is_err() {
                tracing::debug!("native video cancellation callback failed");
            }
            if tokio::time::timeout(CANCEL_RETRY, &mut operation)
                .await
                .is_ok()
            {
                return Err(SdkError::operation_cancelled());
            }
        }
    }

    /// Reads the task under the same lock used to settle completion and cancellation.
    fn snapshot(&self) -> SdkResult<MutexGuard<'_, AppVideoTask>> {
        self.snapshot.lock().map_err(|_| task_store_error())
    }

    /// Copies the public state without holding a lock during bridge delivery.
    pub(crate) fn current(&self) -> SdkResult<AppVideoTask> {
        Ok(self.snapshot()?.clone())
    }

    /// Moves an admitted task to running unless it was cancelled in the queue.
    fn start(&self) -> SdkResult<bool> {
        let mut state = self.snapshot()?;
        if state.status != MediaTaskStatus::Pending {
            return Ok(false);
        }
        state.status = MediaTaskStatus::Running;
        self.changed.send_replace(());
        Ok(true)
    }

    /// Cancels a pending or running task and returns its terminal snapshot.
    fn cancel(&self) -> SdkResult<AppVideoTask> {
        let mut state = self.snapshot()?;
        if matches!(
            state.status,
            MediaTaskStatus::Pending | MediaTaskStatus::Running
        ) {
            state.status = MediaTaskStatus::Cancelled;
            state.progress = 100;
            state.error_code = Some(9003);
            self.cancelled.cancel();
            self.changed.send_replace(());
        }
        Ok(state.clone())
    }

    /// Publishes the verified output only while this launch still owns the running task.
    fn finish(
        &self,
        lifetime: &AppLifetime,
        result: SdkResult<(TempDir, String)>,
    ) -> SdkResult<()> {
        let mut state = self.snapshot()?;
        if state.status != MediaTaskStatus::Running {
            return Ok(());
        }
        state.progress = 100;
        if lifetime.check().is_err() {
            state.status = MediaTaskStatus::Cancelled;
            state.error_code = Some(9003);
            self.changed.send_replace(());
            return Ok(());
        }
        match result {
            Ok((folder, path)) => {
                let _ = folder.keep();
                state.status = MediaTaskStatus::Completed;
                state.output_path = Some(path);
            }
            Err(error) => {
                state.status = MediaTaskStatus::Failed;
                state.error_code = Some(error.record().code);
            }
        }
        self.changed.send_replace(());
        Ok(())
    }
}

impl MediaClient {
    /// Queues a native MP4 encode and returns the task's pending snapshot.
    pub async fn compress_video(&self, options: CompressVideoOptions) -> SdkResult<AppVideoTask> {
        let native = options.native_options();
        self.queue_video(options.path, native, None).await
    }

    /// Queues a verified H.264 or HEVC transcode, with AAC when the input has audio.
    pub async fn transcode_video(&self, options: TranscodeVideoOptions) -> SdkResult<AppVideoTask> {
        let native = options.native_options();
        let codec = Some(options.video_codec.unwrap_or_default());
        self.queue_video(options.path, Ok(native), codec).await
    }

    /// Shares launch admission, sandbox allocation and cancellation across native video jobs.
    async fn queue_video(
        &self,
        path: String,
        native: SdkResult<VideoTranscodeOptions>,
        transcode_codec: Option<VideoCodec>,
    ) -> SdkResult<AppVideoTask> {
        let (sdk, lifetime, tasks) = self.video_context()?;
        let processor = sdk
            .media_processor
            .clone()
            .ok_or_else(|| unsupported_error("native video processor unavailable"))?;
        let id = uuid::Uuid::new_v4().to_string();
        let job = VideoJob::prepare(&self.app, id.clone(), path, native?, transcode_codec).await?;
        let app = self.app.clone();
        tasks.submit(&sdk, lifetime, id, move |lifetime, task| async move {
            job.encode(app, processor, &lifetime, &task).await
        })
    }

    /// Reads the status and approved output path for a task from this launch.
    pub fn video_task(&self, task_id: &str) -> SdkResult<AppVideoTask> {
        let (_, lifetime, tasks) = self.video_context()?;
        let task = tasks.get(task_id)?;
        let snapshot = task.current()?;
        lifetime.check()?;
        Ok(snapshot)
    }

    /// Cancels this launch's task. A completed or failed snapshot stays terminal.
    pub fn cancel_video_task(&self, task_id: &str) -> SdkResult<AppVideoTask> {
        let (_, lifetime, tasks) = self.video_context()?;
        let task = tasks.get(task_id)?;
        lifetime.check()?;
        task.cancel()
    }

    /// Resolves the enabled media capability and the table for the exact active ticket.
    pub(super) fn video_context(&self) -> SdkResult<(Arc<MpSdk>, AppLifetime, Arc<VideoTasks>)> {
        let sdk = self.app.require_capability("media")?;
        let lifetime = self.app.lifetime(&sdk)?;
        let tasks = sdk.video_tasks(&self.app)?;
        Ok((sdk, lifetime, tasks))
    }
}

struct VideoJob {
    folder: TempDir,
    request: PlatformVideoUploadProcessRequest,
    transcode_codec: Option<VideoCodec>,
}

impl VideoJob {
    /// Resolves the input and allocates private encoder destinations through the host sandbox.
    async fn prepare(
        app: &AppSession,
        id: String,
        path: String,
        options: VideoTranscodeOptions,
        transcode_codec: Option<VideoCodec>,
    ) -> SdkResult<Self> {
        app.with_sandbox(move |sandbox| {
            let input = sandbox.resolve(&path)?;
            let folder = tempfile::Builder::new()
                .prefix("mp-video-")
                .tempdir_in(sandbox.temporary_directory()?)
                .map_err(|_| video_io())?;
            let request = PlatformVideoUploadProcessRequest {
                task_id: id.clone(),
                input_file_id: id,
                input_local_path: path_string(input)?,
                output_video_path: path_string(folder.path().join("video.mp4"))?,
                output_cover_path: path_string(folder.path().join("cover.jpg"))?,
                transcode_options: options,
                cover_options: Default::default(),
            };
            Ok(Self {
                folder,
                request,
                transcode_codec,
            })
        })
        .await
    }

    /// Calls the processor, propagates cancellation, and verifies a fresh MP4 under the sandbox.
    async fn encode(
        self,
        app: AppSession,
        processor: Arc<dyn PlatformMediaProcessor>,
        lifetime: &AppLifetime,
        task: &VideoTask,
    ) -> SdkResult<(TempDir, String)> {
        lifetime.check()?;
        if task.cancelled.is_cancelled() {
            return Err(SdkError::operation_cancelled());
        }
        let Self {
            folder,
            request,
            transcode_codec,
        } = self;
        let input = PathBuf::from(&request.input_local_path);
        let output = PathBuf::from(&request.output_video_path);
        let task_id = request.task_id.clone();
        let encode = async {
            if transcode_codec.is_some() {
                processor.transcode_video(request).await
            } else {
                processor.process_video_upload(request).await
            }
        };
        let result = task
            .wait_for_encoder(lifetime, encode, || processor.cancel_media_task(&task_id))
            .await?;
        if let Some(codec) = transcode_codec {
            verify_codec(codec, result.video_result_json.as_deref())?;
        }
        if Path::new(&result.output_video_path) != output {
            return Err(SdkError::permission_denied(
                "video processor changed its output destination",
            ));
        }
        lifetime.check()?;
        app.with_sandbox(move |sandbox| {
            let virtual_output = sandbox.to_virtual(&output)?;
            if std::fs::symlink_metadata(&output)
                .map_err(|_| video_io())?
                .is_symlink()
            {
                return Err(SdkError::permission_denied(
                    "video processor redirected its output",
                ));
            }
            verify_mp4(&input, &output)?;
            if let Err(error) = std::fs::remove_file(folder.path().join("cover.jpg")) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    return Err(video_io());
                }
            }
            Ok((folder, virtual_output))
        })
        .await
    }
}

/// Checks the inspected tracks reported by the trusted platform encoder before publication.
fn verify_codec(expected: VideoCodec, receipt: Option<&str>) -> SdkResult<()> {
    #[derive(Deserialize)]
    struct TrackReceipt {
        video_codec: VideoCodec,
        audio_codec: serde_json::Value,
    }

    let matches = receipt
        .and_then(|json| serde_json::from_str::<TrackReceipt>(json).ok())
        .is_some_and(|tracks| {
            tracks.video_codec == expected
                && (tracks.audio_codec.is_null() || tracks.audio_codec.as_str() == Some("aac"))
        });
    if !matches {
        return Err(unsupported_error(
            "video processor produced unexpected codecs",
        ));
    }
    Ok(())
}

/// Verifies container bytes and rejects a processor that simply copies source data.
pub(super) fn verify_mp4(input: &Path, output: &Path) -> SdkResult<()> {
    let mut destination = File::open(output).map_err(|_| video_io())?;
    let mut header = [0; 12];
    destination
        .read_exact(&mut header)
        .map_err(|_| video_io())?;
    if &header[4..8] != b"ftyp" {
        return Err(unsupported_error("video processor did not produce MP4"));
    }
    let source = File::open(input).map_err(|_| video_io())?;
    if identical_bytes(source, destination)? {
        return Err(unsupported_error(
            "video processor returned the original bytes",
        ));
    }
    Ok(())
}

/// Compares equal-sized files in bounded chunks without allocating the entire video.
fn identical_bytes(mut source: File, mut destination: File) -> SdkResult<bool> {
    use std::io::{Seek, SeekFrom};
    let size = source.metadata().map_err(|_| video_io())?.len();
    if size != destination.metadata().map_err(|_| video_io())?.len() {
        return Ok(false);
    }
    destination
        .seek(SeekFrom::Start(0))
        .map_err(|_| video_io())?;
    let mut source_buffer = [0u8; 32 * 1024];
    let mut output_buffer = [0u8; 32 * 1024];
    let mut remaining = size;
    while remaining > 0 {
        let count = remaining.min(source_buffer.len() as u64) as usize;
        source
            .read_exact(&mut source_buffer[..count])
            .map_err(|_| video_io())?;
        destination
            .read_exact(&mut output_buffer[..count])
            .map_err(|_| video_io())?;
        if source_buffer[..count] != output_buffer[..count] {
            return Ok(false);
        }
        remaining -= count as u64;
    }
    Ok(true)
}

/// Converts a validated native path for the existing platform codec callback.
pub(super) fn path_string(path: PathBuf) -> SdkResult<String> {
    path.into_os_string()
        .into_string()
        .map_err(|_| SdkError::invalid_input("unsupported native filename encoding"))
}

/// Reports an internal task registry failure without exposing the implementation.
fn task_store_error() -> SdkError {
    SdkError::Internal("video tasks unavailable".into())
}

/// Reports a sandbox I/O failure without disclosing local filenames.
pub(super) fn video_io() -> SdkError {
    SdkError::file_operation("application video files unavailable")
}
