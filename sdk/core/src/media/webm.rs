//! Prepared WebM frames for the native application compositor.

use std::{
    fs::File,
    io::BufWriter,
    path::{Path, PathBuf},
};

use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use oxideav_core::{
    CodecParameters, CodecRegistry, ColorRange, ColorSignal, Decoder, Demuxer, Error, Frame,
    Packet, PixelFormat, TimeBase, VideoFrame,
};
use oxideav_mkv::demux::{open_typed, AlphaMode};
use oxideav_pixfmt::{convert_with, ConvertContext, ConvertOptions, FrameInfo};
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use crate::{media::unsupported_error, SdkError, SdkResult};

const MICROSECONDS: TimeBase = TimeBase::new(1, 1_000_000);
const MAX_DIMENSION: u32 = 8_192;
const MAX_PIXELS: u64 = 24_000_000;

/// A native compositor's process-local description of SDK-owned WebM frames.
#[derive(Debug, Serialize)]
pub(crate) struct PreparedWebm {
    pub duration_us: i64,
    pub frames: Vec<PreparedFrame>,
}

/// One non-premultiplied PNG frame and its presentation time from the clip's start.
#[derive(Debug, Serialize)]
pub(crate) struct PreparedFrame {
    pub at_us: i64,
    pub local_path: PathBuf,
}

/// Prepares a VP8 or VP9 clip with its original presentation clock.
pub(crate) fn prepare(
    input: &Path,
    directory: &Path,
    cancel: &CancellationToken,
) -> SdkResult<PreparedWebm> {
    check_cancelled(cancel)?;
    let file = File::open(input).map_err(preparation_io)?;
    let mut demux = open_typed(Box::new(file), &CodecRegistry::new()).map_err(decode_error)?;
    let stream = demux
        .streams()
        .iter()
        .find(|stream| matches!(stream.params.codec_id.0.as_str(), "vp8" | "vp9"))
        .cloned()
        .ok_or_else(|| unsupported_error("WebM needs a VP8 or VP9 video track"))?;
    dimensions(&stream.params)?;
    let mut color = decoder(&stream.params)?;
    let mut alpha = match demux.video_alpha_mode(stream.index) {
        Some(AlphaMode::Present) => Some(decoder(&stream.params)?),
        _ => None,
    };
    let default_duration_us = demux
        .track_timing(stream.index)
        .and_then(|timing| timing.default_duration())
        .and_then(|ns| i64::try_from(ns / 1_000).ok());
    let declared_duration_us = stream
        .duration
        .and_then(|duration| stream.time_base.rescale_checked(duration, MICROSECONDS));
    let staging = tempfile::Builder::new()
        .prefix("webm-frames-")
        .tempdir_in(directory)
        .map_err(preparation_io)?;
    let mut first_pts = None;
    let mut frames: Vec<PreparedFrame> = Vec::new();
    let mut last_duration_us = None;
    let mut previous_alpha = None;
    loop {
        check_cancelled(cancel)?;
        let mut packet = match demux.next_packet() {
            Ok(packet) => packet,
            Err(Error::Eof) => break,
            Err(error) => return Err(decode_error(error)),
        };
        if packet.stream_index != stream.index {
            continue;
        }
        let shown = decode_packet(color.as_mut(), &packet)?;
        let mut masks = match (
            alpha.as_mut(),
            demux
                .block_additions()
                .iter()
                .find(|data| data.block_add_id() == 1),
        ) {
            (Some(decoder), Some(side_data)) => {
                packet.data = side_data.data().to_vec();
                let masks = decode_packet(decoder.as_mut(), &packet)?;
                if masks.len() != shown.len() {
                    return Err(unsupported_error(
                        "WebM color and alpha frames do not align",
                    ));
                }
                masks.into_iter()
            }
            _ => Vec::new().into_iter(),
        };

        for decoded in shown {
            check_cancelled(cancel)?;
            if let Some(mask) = masks.next() {
                previous_alpha = Some(mask);
            }
            let pts = decoded
                .image
                .pts
                .and_then(|pts| packet.time_base.rescale_checked(pts, MICROSECONDS))
                .ok_or_else(|| unsupported_error("WebM frame has no presentation timestamp"))?;
            let at_us = pts
                .checked_sub(*first_pts.get_or_insert(pts))
                .filter(|&at| at >= frames.last().map_or(0, |frame| frame.at_us))
                .ok_or_else(|| {
                    unsupported_error("WebM presentation timestamps are out of order")
                })?;
            let overwrite = frames.last().is_some_and(|frame| frame.at_us == at_us);
            let index = frames.len() - usize::from(overwrite);
            let local_path = staging.path().join(format!("{index}.png"));
            write_frame(
                &local_path,
                decoded,
                previous_alpha.as_ref(),
                stream.params.color_signal,
            )?;
            if !overwrite {
                frames.push(PreparedFrame { at_us, local_path });
            }
            last_duration_us = packet
                .duration
                .and_then(|duration| packet.time_base.rescale_checked(duration, MICROSECONDS));
        }
    }

    check_cancelled(cancel)?;
    let duration_us = clip_duration(
        &frames,
        last_duration_us,
        default_duration_us,
        declared_duration_us,
    )?;
    tracing::debug!(
        frames = frames.len(),
        duration_us,
        "Prepared native WebM frames"
    );
    // The enclosing application task now owns cleanup of this directory.
    let _staged_directory = staging.keep();
    Ok(PreparedWebm {
        duration_us,
        frames,
    })
}

/// Couples output planes with the decoder-reported layout of a single frame.
struct DecodedFrame {
    image: VideoFrame,
    info: FrameInfo,
}

/// Creates an independent color or alpha decoder with the native image pixel bound.
fn decoder(params: &CodecParameters) -> SdkResult<Box<dyn Decoder>> {
    match params.codec_id.0.as_str() {
        "vp8" => {
            let mut limits = params.limits;
            limits.max_pixels_per_frame = MAX_PIXELS;
            Ok(Box::new(oxideav_vp8::Vp8Decoder::with_limits(
                params.codec_id.clone(),
                limits,
            )))
        }
        "vp9" => oxideav_vp9::make_decoder(params).map_err(decode_error),
        _ => Err(unsupported_error("unsupported WebM video codec")),
    }
}

/// Decodes every visible picture in the packet, including VP9 superframes.
fn decode_packet(decoder: &mut dyn Decoder, packet: &Packet) -> SdkResult<Vec<DecodedFrame>> {
    decoder.send_packet(packet).map_err(decode_error)?;
    let mut frames = Vec::new();
    loop {
        match decoder.receive_frame() {
            Ok(Frame::Video(image)) => {
                let params = decoder
                    .output_params()
                    .ok_or_else(|| unsupported_error("WebM decoder omitted the frame layout"))?;
                let (width, height) = dimensions(&params)?;
                let format = params
                    .pixel_format
                    .ok_or_else(|| unsupported_error("WebM frame format is unknown"))?;
                frames.push(DecodedFrame {
                    image,
                    info: FrameInfo::new(format, width, height),
                });
            }
            Ok(_) => (),
            Err(Error::NeedMore | Error::Eof) => return Ok(frames),
            Err(error) => return Err(decode_error(error)),
        }
    }
}

/// Bounds the native image allocation using decoder or container geometry.
fn dimensions(params: &CodecParameters) -> SdkResult<(u32, u32)> {
    match (params.width, params.height) {
        (Some(width), Some(height))
            if (1..=MAX_DIMENSION).contains(&width)
                && (1..=MAX_DIMENSION).contains(&height)
                && u64::from(width) * u64::from(height) <= MAX_PIXELS =>
        {
            Ok((width, height))
        }
        _ => Err(unsupported_error("WebM frame dimensions are unsupported")),
    }
}

/// Writes straight RGBA pixels, treating the separate VPx luma plane as full-range alpha.
fn write_frame(
    path: &Path,
    color: DecodedFrame,
    alpha: Option<&DecodedFrame>,
    signal: ColorSignal,
) -> SdkResult<()> {
    let (width, height) = (color.info.width, color.info.height);
    let options = ConvertOptions::default();
    let mut context = ConvertContext::default();
    context.signal = signal;
    let mut converted = convert_with(
        &color.image,
        color.info,
        PixelFormat::Rgba,
        &options,
        &context,
    )
    .map_err(decode_error)?;
    let plane = &mut converted.planes[0];
    if let Some(alpha) = alpha {
        if alpha.info.width != width || alpha.info.height != height {
            return Err(unsupported_error(
                "WebM alpha dimensions do not match the color frame",
            ));
        }
        let mask = convert_with(
            &alpha.image,
            alpha.info,
            PixelFormat::Gray8,
            &options,
            &ConvertContext::default().with_range(ColorRange::Full),
        )
        .map_err(decode_error)?;
        let mask = &mask.planes[0];
        for (rgba, row) in plane
            .data
            .chunks_exact_mut(plane.stride)
            .zip(mask.data.chunks_exact(mask.stride))
        {
            for (pixel, &opacity) in rgba.chunks_exact_mut(4).zip(row).take(width as usize) {
                pixel[3] = opacity;
            }
        }
    }
    let file = File::create(path).map_err(preparation_io)?;
    let mut buffer = BufWriter::new(file);
    PngEncoder::new(&mut buffer)
        .write_image(&plane.data, width, height, ExtendedColorType::Rgba8)
        .map_err(|_| SdkError::file_operation("failed to encode a WebM overlay frame"))?;
    std::io::Write::flush(&mut buffer).map_err(preparation_io)
}

/// Uses the last block's duration, declared clip length, or inferred terminal interval.
fn clip_duration(
    frames: &[PreparedFrame],
    last_block_us: Option<i64>,
    default_frame_us: Option<i64>,
    declared_us: Option<i64>,
) -> SdkResult<i64> {
    let last = frames
        .last()
        .ok_or_else(|| unsupported_error("WebM has no visible frames"))?
        .at_us;
    let recent_interval = frames
        .iter()
        .rev()
        .nth(1)
        .map(|previous| last - previous.at_us);
    let tail = [
        last_block_us,
        default_frame_us,
        declared_us.and_then(|duration| duration.checked_sub(last)),
        recent_interval,
    ]
    .into_iter()
    .flatten()
    .find(|&duration| duration > 0)
    .unwrap_or(33_333);
    last.checked_add(tail)
        .ok_or_else(|| unsupported_error("WebM duration overflows"))
}

/// Checks for task cancellation between packets and output frames.
fn check_cancelled(cancel: &CancellationToken) -> SdkResult<()> {
    if cancel.is_cancelled() {
        return Err(SdkError::operation_cancelled());
    }
    Ok(())
}

/// Maps a decoding failure without exposing the original media or local paths.
fn decode_error(error: Error) -> SdkError {
    tracing::debug!(kind = ?std::mem::discriminant(&error), "WebM decoder rejected a frame");
    unsupported_error("WebM decoding failed")
}

/// Maps local IO errors into the SDK file error contract.
fn preparation_io(error: std::io::Error) -> SdkError {
    tracing::debug!(kind = ?error.kind(), "WebM preparation IO failed");
    SdkError::file_operation("could not stage a WebM overlay frame")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_prepare_webm_frames_with_original_alpha_and_presentation_times() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/media");
        for fixture in ["alpha-vp8.webm", "alpha-vp9.webm"] {
            let output = tempfile::tempdir().unwrap();
            let prepared = prepare(
                &fixtures.join(fixture),
                output.path(),
                &CancellationToken::new(),
            )
            .expect("prepare WebM");

            assert_eq!(prepared.duration_us, 200_000, "{fixture}");
            assert_eq!(prepared.frames.len(), 2, "{fixture}");
            for (frame, (at_us, expected)) in prepared
                .frames
                .iter()
                .zip([(0, [88, 36, 156, 128]), (100_000, [38, 142, 78, 128])])
            {
                assert_eq!(frame.at_us, at_us, "{fixture}");
                assert!(frame.local_path.starts_with(output.path()), "{fixture}");
                let rgba = image::open(&frame.local_path).unwrap().to_rgba8();
                assert_eq!(rgba.dimensions(), (16, 16), "{fixture}");
                assert!(rgba.get_pixel(2, 8).0[3] <= 4, "{fixture}");
                let actual = rgba.get_pixel(12, 8).0;
                assert!(
                    actual
                        .iter()
                        .zip(expected)
                        .all(|(&value, want)| value.abs_diff(want) <= 10),
                    "{fixture} expected {expected:?}, got {actual:?}",
                );
            }
        }
    }

    #[test]
    fn should_leave_no_staged_frames_when_the_webm_is_cancelled() {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/media/alpha-vp9.webm");
        let output = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();

        let error = prepare(&fixture, output.path(), &cancel).unwrap_err();

        assert_eq!(error.record().code, 9003);
        assert_eq!(std::fs::read_dir(output.path()).unwrap().count(), 0);
    }
}
