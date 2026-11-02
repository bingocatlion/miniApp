use serde_json::Value;

use crate::{SdkError, SdkResult};

use super::types::{
    AnimationFormat, AnimationMetadata, AnimationPixelFormat, AnimationRenderFrame,
};

/// Renderer backend implemented by native rlottie, Web adapters, or tests.
pub trait AnimationRendererBackend: Send + Sync {
    fn load(
        &self,
        asset_id: &str,
        format: AnimationFormat,
        json: &[u8],
        source_size_bytes: u64,
    ) -> SdkResult<AnimationMetadata>;

    fn render_frame(
        &self,
        asset_id: &str,
        frame_index: u32,
        width: u32,
        height: u32,
        pixel_format: AnimationPixelFormat,
    ) -> SdkResult<AnimationRenderFrame>;

    fn release_asset(&self, _asset_id: &str) -> SdkResult<()> {
        Ok(())
    }
}

/// Deterministic fallback backend used for non-rendering tests and API wiring.
pub struct MockAnimationRendererBackend;

impl AnimationRendererBackend for MockAnimationRendererBackend {
    fn load(
        &self,
        asset_id: &str,
        format: AnimationFormat,
        json: &[u8],
        source_size_bytes: u64,
    ) -> SdkResult<AnimationMetadata> {
        let value: Value = serde_json::from_slice(json)
            .map_err(|err| SdkError::invalid_input(format!("invalid lottie json: {err}")))?;
        let width = value.get("w").and_then(Value::as_u64).unwrap_or(64) as u32;
        let height = value.get("h").and_then(Value::as_u64).unwrap_or(64) as u32;
        let frame_rate = value.get("fr").and_then(Value::as_f64).unwrap_or(30.0) as f32;
        let in_point = value.get("ip").and_then(Value::as_f64).unwrap_or(0.0);
        let out_point = value.get("op").and_then(Value::as_f64).unwrap_or(1.0);
        let frame_count = (out_point - in_point).max(1.0).ceil() as u32;
        let duration_ms = ((frame_count as f32 / frame_rate.max(1.0)) * 1000.0).round() as u64;

        Ok(AnimationMetadata {
            asset_id: asset_id.to_string(),
            format,
            width: width.max(1),
            height: height.max(1),
            frame_count: frame_count.max(1),
            frame_rate: frame_rate.max(1.0),
            duration_ms,
            source_size_bytes,
        })
    }

    fn render_frame(
        &self,
        asset_id: &str,
        frame_index: u32,
        width: u32,
        height: u32,
        pixel_format: AnimationPixelFormat,
    ) -> SdkResult<AnimationRenderFrame> {
        let width = width.max(1);
        let height = height.max(1);
        let mut bytes = vec![0; width as usize * height as usize * 4];
        let seed = frame_index.wrapping_add(1) as u8;
        for px in bytes.chunks_exact_mut(4) {
            match pixel_format {
                AnimationPixelFormat::Rgba8 => {
                    px[0] = 64u8.saturating_add(seed.wrapping_mul(7) % 160);
                    px[1] = 96u8.saturating_add(seed.wrapping_mul(11) % 128);
                    px[2] = 128u8.saturating_add(seed.wrapping_mul(13) % 96);
                    px[3] = 255;
                }
                AnimationPixelFormat::Bgra8 => {
                    px[0] = 128u8.saturating_add(seed.wrapping_mul(13) % 96);
                    px[1] = 96u8.saturating_add(seed.wrapping_mul(11) % 128);
                    px[2] = 64u8.saturating_add(seed.wrapping_mul(7) % 160);
                    px[3] = 255;
                }
            }
        }
        Ok(AnimationRenderFrame {
            asset_id: asset_id.to_string(),
            frame_index,
            width,
            height,
            pixel_format,
            bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_renderer_first_frame_is_visible() {
        let backend = MockAnimationRendererBackend;
        let frame = backend
            .render_frame("asset", 0, 4, 4, AnimationPixelFormat::Rgba8)
            .expect("mock renderer should render");

        assert!(frame
            .bytes
            .chunks_exact(4)
            .any(|px| px[3] > 0 && (px[0] > 8 || px[1] > 8 || px[2] > 8)));
    }
}

/// Web runtime marker backend.
///
/// The real renderer is registered in the WASM binding layer so browser apps can
/// use lottie-web or dotLottie without pulling native rlottie into the SDK core.
pub struct WebAnimationRendererBackend;

impl AnimationRendererBackend for WebAnimationRendererBackend {
    fn load(
        &self,
        _asset_id: &str,
        _format: AnimationFormat,
        _json: &[u8],
        _source_size_bytes: u64,
    ) -> SdkResult<AnimationMetadata> {
        Err(SdkError::invalid_input(
            "web animation rendering requires a registered JS adapter".to_string(),
        ))
    }

    fn render_frame(
        &self,
        _asset_id: &str,
        _frame_index: u32,
        _width: u32,
        _height: u32,
        _pixel_format: AnimationPixelFormat,
    ) -> SdkResult<AnimationRenderFrame> {
        Err(SdkError::invalid_input(
            "web animation rendering requires a registered JS adapter".to_string(),
        ))
    }
}
