//! Decodes bounded APNG sequences to full RGBA canvases with their source timings.

use std::io::Cursor;

use image::{imageops, RgbaImage};
use png::{BlendOp, DisposeOp, FrameControl, OutputInfo, Transformations};

use crate::{SdkError, SdkResult};

use super::types::{
    AnimationFormat, AnimationMetadata, AnimationPixelFormat, AnimationRenderFrame,
};

pub(super) const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
pub(super) const MAX_APNG_BYTES: usize = 32 * 1024 * 1024;
const MAX_ENCODED_BYTES: usize = 8 * 1024 * 1024;
const MAX_DIMENSION: u32 = 2048;
const MAX_FRAMES: usize = 1024;
const MICROS_PER_MILLI: u64 = 1000;

/// Composited frames and their cumulative end times in microseconds.
pub(super) struct ApngAnimation {
    frames: Vec<RgbaImage>,
    pub(super) frame_ends_us: Vec<u64>,
    pub(super) decoded_bytes: usize,
}

impl ApngAnimation {
    /// Streams the PNG subframes, verifying the source and limiting retained decoded pixels.
    pub(super) fn decode(bytes: &[u8]) -> SdkResult<Self> {
        if bytes.len() > MAX_ENCODED_BYTES {
            return Err(apng_limit());
        }
        let mut decoder = png::Decoder::new_with_limits(
            Cursor::new(bytes),
            png::Limits {
                bytes: MAX_APNG_BYTES,
            },
        );
        decoder.set_transformations(Transformations::ALPHA | Transformations::STRIP_16);
        decoder.set_ignore_text_chunk(true);
        let header = decoder.read_header_info().map_err(decode_error)?;
        let (width, height) = header.size();
        Self::check_size(width, height)?;
        let interlaced = header.interlaced;
        let canvas_bytes = width as usize * height as usize * 4;
        let mut reader = decoder.read_info().map_err(decode_error)?;
        let count = reader
            .info()
            .animation_control()
            .ok_or_else(|| SdkError::invalid_input("PNG does not contain an APNG animation"))?
            .num_frames as usize;
        if count == 0 || count > MAX_FRAMES || count > MAX_APNG_BYTES / canvas_bytes {
            return Err(apng_limit());
        }

        let mut buffer = vec![0; reader.output_buffer_size().ok_or_else(apng_limit)?];
        if reader.info().frame_control().is_none() {
            // An IDAT poster with no frame control is separate from the animation.
            reader.next_frame(&mut buffer).map_err(decode_error)?;
        }
        let mut canvas = RgbaImage::new(width, height);
        let mut frames = Vec::with_capacity(count);
        let mut frame_ends_us = Vec::with_capacity(count);
        let mut duration_us = 0;
        for _ in 0..count {
            let output = reader.next_frame(&mut buffer).map_err(decode_error)?;
            let control = reader
                .info()
                .frame_control()
                .ok_or_else(|| SdkError::invalid_input("APNG frame control missing"))?;
            let stride = if interlaced {
                width as usize * output.color_type.samples()
            } else {
                output.line_size
            };
            frames.push(compose_frame(
                &mut canvas,
                &buffer,
                stride,
                &output,
                control,
            )?);
            duration_us += frame_delay_us(control);
            frame_ends_us.push(duration_us);
        }
        reader.finish().map_err(decode_error)?;

        Ok(Self {
            frames,
            frame_ends_us,
            decoded_bytes: count * canvas_bytes,
        })
    }

    /// Reports the source dimensions, duration and average frame rate.
    pub(super) fn metadata(&self, asset_id: String, source_size_bytes: u64) -> AnimationMetadata {
        let duration_us = self.frame_ends_us[self.frame_ends_us.len() - 1];
        let (width, height) = self.frames[0].dimensions();
        let frame_count = self.frames.len() as u32;
        AnimationMetadata {
            asset_id,
            format: AnimationFormat::Apng,
            width,
            height,
            frame_count,
            frame_rate: frame_count as f32 * 1_000_000.0 / duration_us as f32,
            duration_ms: duration_us.div_ceil(MICROS_PER_MILLI),
            source_size_bytes,
        }
    }

    /// Checks caller-requested output dimensions before allocating an RGBA frame.
    pub(super) fn check_size(width: u32, height: u32) -> SdkResult<()> {
        if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(apng_limit());
        }
        Ok(())
    }

    /// Copies the source canvas or resizes its straight RGBA pixels without mixing channels.
    pub(super) fn render(
        &self,
        asset_id: String,
        frame_index: u32,
        width: u32,
        height: u32,
    ) -> SdkResult<AnimationRenderFrame> {
        let source = self.frames.get(frame_index as usize).ok_or_else(|| {
            SdkError::invalid_input("APNG frame index outside the source animation")
        })?;
        let bytes = if source.dimensions() == (width, height) {
            source.as_raw().clone()
        } else {
            imageops::resize(source, width, height, imageops::FilterType::Nearest).into_raw()
        };
        Ok(AnimationRenderFrame {
            asset_id,
            frame_index,
            width,
            height,
            pixel_format: AnimationPixelFormat::Rgba8,
            bytes,
        })
    }
}

/// Blends one subframe into the canvas and applies disposal after taking the displayed snapshot.
fn compose_frame(
    canvas: &mut RgbaImage,
    buffer: &[u8],
    stride: usize,
    output: &OutputInfo,
    control: &FrameControl,
) -> SdkResult<RgbaImage> {
    let x = control.x_offset;
    let y = control.y_offset;
    if output.width != control.width
        || output.height != control.height
        || x > canvas.width().saturating_sub(output.width)
        || y > canvas.height().saturating_sub(output.height)
        || output.width > canvas.width()
        || output.height > canvas.height()
    {
        return Err(SdkError::invalid_input("APNG subframe outside canvas"));
    }
    let samples = match output.color_type {
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgba => 4,
        _ => return Err(SdkError::invalid_input("unsupported APNG pixel format")),
    };
    let previous = (control.dispose_op == DisposeOp::Previous).then(|| canvas.clone());
    for row in 0..output.height {
        let start = row as usize * stride;
        let end = start + output.width as usize * samples;
        let pixels = buffer
            .get(start..end)
            .ok_or_else(|| SdkError::invalid_input("APNG subframe pixels are incomplete"))?;
        for (column, pixel) in pixels.chunks_exact(samples).enumerate() {
            let source = if samples == 2 {
                [pixel[0], pixel[0], pixel[0], pixel[1]]
            } else {
                [pixel[0], pixel[1], pixel[2], pixel[3]]
            };
            let destination = &mut canvas.get_pixel_mut(x + column as u32, y + row).0;
            *destination = match control.blend_op {
                BlendOp::Source => source,
                BlendOp::Over => alpha_over(source, *destination),
            };
        }
    }
    let displayed = canvas.clone();
    if let Some(previous) = previous {
        *canvas = previous;
    } else if control.dispose_op == DisposeOp::Background {
        for row in y..y + output.height {
            for column in x..x + output.width {
                canvas.get_pixel_mut(column, row).0 = [0; 4];
            }
        }
    }
    Ok(displayed)
}

/// Blends straight RGBA bytes with integer coverage so opaque pixels stay opaque.
fn alpha_over(src: [u8; 4], dst: [u8; 4]) -> [u8; 4] {
    let source = u32::from(src[3]) * 255;
    let destination = u32::from(dst[3]) * (255 - u32::from(src[3]));
    let alpha = source + destination;
    if alpha == 0 {
        return [0; 4];
    }
    let channel = |index: usize| {
        ((u32::from(src[index]) * source + u32::from(dst[index]) * destination + alpha / 2) / alpha)
            as u8
    };
    [
        channel(0),
        channel(1),
        channel(2),
        ((alpha + 127) / 255) as u8,
    ]
}

/// Converts rational seconds to microseconds, using the APNG default for a zero denominator.
fn frame_delay_us(control: &FrameControl) -> u64 {
    if control.delay_num == 0 {
        // The playback API accepts millisecond ticks. Keep zero-delay frames within that clock.
        return MICROS_PER_MILLI;
    }
    let denominator = if control.delay_den == 0 {
        100
    } else {
        u64::from(control.delay_den)
    };
    (u64::from(control.delay_num) * 1_000_000).div_ceil(denominator)
}

/// Maps malformed APNG input to the existing animation validation error.
fn decode_error(err: png::DecodingError) -> SdkError {
    tracing::debug!(error = %err, "APNG decoder rejected an animation");
    SdkError::invalid_input("invalid APNG animation")
}

/// Reports that the encoded or decoded sequence exceeds the supported bounds.
fn apng_limit() -> SdkError {
    SdkError::invalid_input("APNG animation exceeds size limits")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A distinct default image is skipped, and 16-bit rows produce straight RGBA8.
    #[test]
    fn decodes_a_16bit_apng_with_a_separate_default_image() {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
        encoder.set_color(png::ColorType::GrayscaleAlpha);
        encoder.set_depth(png::BitDepth::Sixteen);
        encoder.set_animated(1, 0).unwrap();
        encoder.set_sep_def_img(true).unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[255, 255, 255, 255]).unwrap();
        writer.set_frame_delay(5, 0).unwrap();
        writer.write_image_data(&[40, 100, 120, 200]).unwrap();
        writer.finish().unwrap();

        let decoded = ApngAnimation::decode(&bytes).unwrap();
        assert_eq!(decoded.frames.len(), 1);
        assert_eq!(decoded.frames[0].as_raw(), &[40, 40, 40, 120]);
        assert_eq!(decoded.frame_ends_us, [50_000]);
    }

    /// Adam7 subframes are deinterlaced with canvas stride before being drawn at their offsets.
    #[test]
    fn composites_an_interlaced_partial_frame() {
        let bytes = include_bytes!("../../tests/fixtures/media/apng-interlaced-subframe.png");
        let decoded = ApngAnimation::decode(bytes).unwrap();
        assert_eq!(
            decoded.frames[1].as_raw(),
            &[255, 0, 0, 255, 255, 255, 0, 255, 0, 255, 0, 255, 0, 255, 255, 128]
        );
    }

    /// Decoded size is checked before allocating a potentially oversized canvas.
    #[test]
    fn rejects_an_apng_with_a_canvas_beyond_the_decode_limit() {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, MAX_DIMENSION + 1, 1);
        encoder.set_animated(1, 0).unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer
            .write_image_data(&vec![0; MAX_DIMENSION as usize + 1])
            .unwrap();
        writer.finish().unwrap();
        assert!(matches!(ApngAnimation::decode(&bytes), Err(err) if err.record().code == 1001));
    }

    /// A truncated APNG returns an error rather than publishing a partial animation.
    #[test]
    fn rejects_an_apng_with_an_incomplete_end_chunk() {
        let bytes = include_bytes!("../../tests/fixtures/media/apng-variable-delay.png");
        assert!(ApngAnimation::decode(&bytes[..bytes.len() - 4]).is_err());
    }
}
