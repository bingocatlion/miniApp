//! UniFFI application media facade.

use std::sync::Arc;

use mp_sdk_core::app_session::{AppVideoTask as CoreVideoTask, MediaClient as CoreMediaClient};

use crate::{
    error::FfiResult,
    file::{
        media_status_from_core, PlatformMediaCompositionProcessor,
        PlatformMediaCompositionProcessorAdapter, PlatformMediaProcessor,
        PlatformMediaProcessorAdapter,
    },
    MediaTaskStatus, SdkError,
};

use super::{AppSession, HostFoundation, MpSdkBuilder};

pub use mp_sdk_core::app_session::{
    CompressImageOptions, CompressVideoOptions, CompressedImage, MediaImageFormat,
    TranscodeVideoOptions, VideoAudioCodec, VideoCodec, VideoContainer, VideoQuality,
};

/// Native status snapshot. The output is a virtual path under the current application's sandbox.
#[derive(Debug)]
pub struct AppVideoTask {
    pub task_id: String,
    pub status: MediaTaskStatus,
    pub progress: u32,
    pub output_path: Option<String>,
    pub error_code: Option<i32>,
}

impl From<CoreVideoTask> for AppVideoTask {
    /// Moves the public task fields into UniFFI's types without including local paths.
    fn from(task: CoreVideoTask) -> Self {
        Self {
            task_id: task.task_id,
            status: media_status_from_core(task.status),
            progress: task.progress,
            output_path: task.output_path,
            error_code: task.error_code,
        }
    }
}

impl MpSdkBuilder {
    /// Installs the trusted native composition processor before initialization.
    pub fn set_media_composition_processor(
        &self,
        processor: Arc<dyn PlatformMediaCompositionProcessor>,
    ) -> FfiResult<()> {
        let mut foundation = self
            .foundation
            .try_lock()
            .map_err(|_| SdkError::already_exists())?;
        let HostFoundation::Configured {
            composition_processor,
            ..
        } = &mut *foundation
        else {
            return Err(SdkError::already_exists());
        };
        *composition_processor = Some(Arc::new(PlatformMediaCompositionProcessorAdapter {
            processor,
        }));
        Ok(())
    }

    /// Registers the native video processor before the SDK is initialized.
    pub fn set_media_processor(&self, processor: Arc<dyn PlatformMediaProcessor>) -> FfiResult<()> {
        let mut foundation = self
            .foundation
            .try_lock()
            .map_err(|_| SdkError::already_exists())?;
        let HostFoundation::Configured {
            media_processor, ..
        } = &mut *foundation
        else {
            return Err(SdkError::already_exists());
        };
        *media_processor = Some(Arc::new(PlatformMediaProcessorAdapter { processor }));
        Ok(())
    }
}

/// Media operations authorized by the current application launch.
pub struct MediaClient(CoreMediaClient);

impl AppSession {
    /// Opens the typed media client after verifying this launch's media grant.
    pub fn media(&self) -> FfiResult<Arc<MediaClient>> {
        Ok(Arc::new(MediaClient(self.core.media()?)))
    }
}

impl MediaClient {
    /// Opens an animation manager tied to this launch's media and animation grants.
    #[cfg(feature = "animation")]
    pub fn animation(&self) -> FfiResult<Arc<crate::AnimationManager>> {
        Ok(Arc::new(crate::AnimationManager::for_app_media(
            self.0.clone(),
        )?))
    }

    /// Queues a composition from the application timeline protocol serialized as JSON.
    pub async fn compose_video_json(&self, composition_json: String) -> FfiResult<AppVideoTask> {
        let options = serde_json::from_str(&composition_json)
            .map_err(|_| mp_sdk_core::SdkError::invalid_input("invalid application composition"))?;
        Ok(self.0.compose_video(options).await?.into())
    }

    /// Encodes an existing application image and reports its new virtual path and dimensions.
    pub async fn compress_image(
        &self,
        options: CompressImageOptions,
    ) -> FfiResult<CompressedImage> {
        Ok(self.0.compress_image(options).await?)
    }

    /// Queues a new MP4 encode and returns a task ID and pending status.
    pub async fn compress_video(&self, options: CompressVideoOptions) -> FfiResult<AppVideoTask> {
        Ok(self.0.compress_video(options).await?.into())
    }

    /// Queues a transcode for the requested MP4 video and audio formats.
    pub async fn transcode_video(&self, options: TranscodeVideoOptions) -> FfiResult<AppVideoTask> {
        Ok(self.0.transcode_video(options).await?.into())
    }

    /// Queries the video job created by this launch.
    pub fn video_task(&self, task_id: String) -> FfiResult<AppVideoTask> {
        Ok(self.0.video_task(&task_id)?.into())
    }

    /// Requests cancellation and returns the current terminal snapshot.
    pub fn cancel_video_task(&self, task_id: String) -> FfiResult<AppVideoTask> {
        Ok(self.0.cancel_video_task(&task_id)?.into())
    }
}
