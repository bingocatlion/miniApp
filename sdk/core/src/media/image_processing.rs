//! Native image encoders shared by application and cached-file media processing.

use std::io::Write;

use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageFormat};

use crate::{SdkError, SdkResult};

/// Encodes pixels in the requested format. Quality controls only JPEG's lossy quantization.
pub(crate) fn encode(
    image: &DynamicImage,
    format: ImageFormat,
    quality: u8,
    writer: impl Write,
) -> SdkResult<()> {
    let width = image.width();
    let height = image.height();
    let encoded =
        match format {
            ImageFormat::Jpeg => image::codecs::jpeg::JpegEncoder::new_with_quality(
                writer, quality,
            )
            .encode(&image.to_rgb8(), width, height, ExtendedColorType::Rgb8),
            ImageFormat::Png => image::codecs::png::PngEncoder::new(writer).write_image(
                &image.to_rgba8(),
                width,
                height,
                ExtendedColorType::Rgba8,
            ),
            #[cfg(feature = "media")]
            ImageFormat::WebP => image::codecs::webp::WebPEncoder::new_lossless(writer)
                .write_image(&image.to_rgba8(), width, height, ExtendedColorType::Rgba8),
            _ => return Err(super::unsupported_error("image output format unavailable")),
        };
    encoded.map_err(|_| SdkError::file_operation("failed to encode image"))
}
