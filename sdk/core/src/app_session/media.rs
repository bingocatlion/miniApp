//! Application-scoped native image processing.

use std::io::{Cursor, Read};

use image::{
    imageops::FilterType, DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits,
};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
use tokio::sync::Semaphore;

use super::{inactive_session, virtual_files::Sandbox, AppSession};
use crate::{media::image_processing, SdkError, SdkResult};

const MAX_INPUT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_DIMENSION: u32 = 8192;
const MAX_PIXELS: u64 = 24_000_000;
static IMAGE_WORKERS: Semaphore = Semaphore::const_new(2);

/// Supported output format of an application image.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaImageFormat {
    Jpeg,
    Png,
    Webp,
}

impl MediaImageFormat {
    /// Maps the public format to the encoder and matching temporary filename suffix.
    fn output(self) -> (ImageFormat, &'static str) {
        match self {
            Self::Jpeg => (ImageFormat::Jpeg, ".jpg"),
            Self::Png => (ImageFormat::Png, ".png"),
            Self::Webp => (ImageFormat::WebP, ".webp"),
        }
    }
}

/// Input options for resizing and encoding an existing Dimina image.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompressImageOptions {
    pub path: String,
    pub quality: f64,
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
    pub format: Option<MediaImageFormat>,
}

impl CompressImageOptions {
    /// Rejects invalid limits and normalizes the JPEG quality to the codec's scale.
    fn jpeg_quality(&self) -> SdkResult<u8> {
        if !(0.0..=1.0).contains(&self.quality)
            || self.max_width == Some(0)
            || self.max_height == Some(0)
        {
            return Err(SdkError::invalid_input("invalid image compression options"));
        }
        Ok((self.quality * 100.0).round().max(1.0) as u8)
    }
}

/// Metadata for a newly encoded file inside the current application's temporary directory.
#[derive(Debug, Serialize)]
pub struct CompressedImage {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub size: u64,
}

/// Media operations authorized by the current application launch.
#[derive(Clone)]
pub struct MediaClient {
    pub(super) app: AppSession,
}

impl AppSession {
    /// Opens the media client only when the launch and host enable media.
    pub fn media(&self) -> SdkResult<MediaClient> {
        let sdk = self.require_capability("media")?;
        self.lifetime(&sdk)?;
        Ok(MediaClient { app: self.clone() })
    }
}

impl MediaClient {
    /// Verifies that the current media launch still grants animation access.
    #[cfg(feature = "animation")]
    pub fn check_animation_access(&self) -> SdkResult<()> {
        let sdk = self.app.require_capability("media")?;
        self.app.require_capability("animation")?;
        self.app.lifetime(&sdk)?.check()
    }

    /// Encodes a bounded image on the SDK worker and exposes only its virtual output path.
    pub async fn compress_image(
        &self,
        options: CompressImageOptions,
    ) -> SdkResult<CompressedImage> {
        let sdk = self.app.require_capability("media")?;
        let lifetime = self.app.lifetime(&sdk)?;
        let quality = options.jpeg_quality()?;
        let app = self.app.clone();
        let waiting = lifetime.clone();
        let operation = sdk.runtime().spawn(async move {
            let worker = tokio::select! {
                biased;
                () = waiting.ended() => return waiting.check().and(Err(inactive_session())),
                worker = IMAGE_WORKERS.acquire() => worker.map_err(|_| image_worker_unavailable())?,
            };
            app.with_sandbox(move |sandbox| {
                let _worker = worker;
                compress(&sandbox, options, quality)
            })
            .await
        });
        let (mut output, result) = tokio_util::task::AbortOnDropHandle::new(operation)
            .await
            .map_err(|_| image_worker_unavailable())??;
        lifetime.check()?;
        output.disable_cleanup(true);
        Ok(result)
    }
}

/// Reads, transforms and publishes a file only after its virtual mapping round-trips.
fn compress(
    sandbox: &Sandbox<'_>,
    options: CompressImageOptions,
    quality: u8,
) -> SdkResult<(NamedTempFile, CompressedImage)> {
    tracing::debug!(
        max_width = options.max_width,
        max_height = options.max_height,
        "encoding application image"
    );
    let source = sandbox.open_source(&options.path)?;
    let size = source
        .metadata()
        .map_err(|_| SdkError::file_operation("cannot inspect application image"))?
        .len();
    if size > MAX_INPUT_BYTES {
        return Err(image_limits());
    }
    let mut encoded_source = Vec::new();
    source
        .take(MAX_INPUT_BYTES + 1)
        .read_to_end(&mut encoded_source)
        .map_err(|_| SdkError::file_operation("cannot read application image"))?;
    if encoded_source.len() as u64 > MAX_INPUT_BYTES {
        return Err(image_limits());
    }
    let (image, source_format) = decode(&encoded_source)?;
    let max_width = options
        .max_width
        .unwrap_or(image.width())
        .min(image.width());
    let max_height = options
        .max_height
        .unwrap_or(image.height())
        .min(image.height());
    let image = if max_width < image.width() || max_height < image.height() {
        image.resize(max_width, max_height, FilterType::Triangle)
    } else {
        image
    };
    let (format, suffix) = options.format.unwrap_or(source_format).output();
    let mut output = tempfile::Builder::new()
        .prefix("mp-image-")
        .suffix(suffix)
        .tempfile_in(sandbox.temporary_directory()?)
        .map_err(|_| SdkError::file_operation("cannot create application image output"))?;
    image_processing::encode(&image, format, quality, output.as_file_mut())?;
    let size = output
        .as_file()
        .metadata()
        .map_err(|_| SdkError::file_operation("cannot inspect application image output"))?
        .len();
    let path = sandbox.to_virtual(output.path())?;
    Ok((
        output,
        CompressedImage {
            path,
            width: image.width(),
            height: image.height(),
            size,
        },
    ))
}

/// Sniffs the source format, bounds allocations and applies EXIF orientation before resizing.
fn decode(bytes: &[u8]) -> SdkResult<(DynamicImage, MediaImageFormat)> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| SdkError::invalid_input("invalid image source"))?;
    let format = match reader.format() {
        Some(ImageFormat::Jpeg) => MediaImageFormat::Jpeg,
        Some(ImageFormat::Png) => MediaImageFormat::Png,
        Some(ImageFormat::WebP) => MediaImageFormat::Webp,
        _ => {
            return Err(crate::media::unsupported_error(
                "image source format unsupported",
            ))
        }
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_PIXELS * 8);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(decode_error)?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(image_limits());
    }
    limits
        .reserve(decoder.total_bytes())
        .map_err(decode_error)?;
    decoder.set_limits(limits).map_err(decode_error)?;
    let orientation = decoder.orientation().map_err(decode_error)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    image.apply_orientation(orientation);
    Ok((image, format))
}

/// Reports a source beyond the image size or decoder memory budget.
fn image_limits() -> SdkError {
    SdkError::api_failure(1304, "application image exceeds processing limits".into())
}

/// Reports failure to schedule an image operation on the native SDK runtime.
fn image_worker_unavailable() -> SdkError {
    crate::media::unsupported_error("image worker unavailable")
}

/// Classifies a bad compressed source without disclosing its path.
fn decode_error(error: ImageError) -> SdkError {
    match error {
        ImageError::Limits(_) => image_limits(),
        _ => SdkError::invalid_input("cannot decode application image"),
    }
}
