//! UniFFI application media facade.

use std::sync::Arc;

use mp_sdk_core::app_session::MediaClient as CoreMediaClient;

use crate::error::FfiResult;

use super::AppSession;

pub use mp_sdk_core::app_session::{CompressImageOptions, CompressedImage, MediaImageFormat};

/// Media operations authorized by the current application launch.
pub struct MediaClient(CoreMediaClient);

impl AppSession {
    /// Opens the typed media client after verifying this launch's media grant.
    pub fn media(&self) -> FfiResult<Arc<MediaClient>> {
        Ok(Arc::new(MediaClient(self.core.media()?)))
    }
}

impl MediaClient {
    /// Encodes an existing application image and reports its new virtual path and dimensions.
    pub async fn compress_image(
        &self,
        options: CompressImageOptions,
    ) -> FfiResult<CompressedImage> {
        Ok(self.0.compress_image(options).await?)
    }
}
