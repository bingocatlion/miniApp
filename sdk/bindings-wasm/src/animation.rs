//! WASM animation manager bindings.
//!
//! Lottie can use a JavaScript adapter. The SDK decodes APNG to RGBA directly.

use js_sys::{Function, Promise, Uint8Array};
use std::cell::RefCell;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

use crate::error::SdkError;
use mp_sdk_core::{AnimationFormat, AnimationManager, AnimationPlayerOptions, AnimationSource};

thread_local! {
    static WEB_ANIMATION_ADAPTER: RefCell<Option<Function>> = const { RefCell::new(None) };
}

fn js_error(kind: &str, message: impl Into<String>) -> JsValue {
    serde_wasm_bindgen::to_value(&SdkError::new(kind.to_string(), message.into()))
        .unwrap_or(JsValue::NULL)
}

fn js_core_error(err: mp_sdk_core::SdkError) -> JsValue {
    let kind = match &err {
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::NetworkError(_),
            ..
        } => "NetworkError",
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::AuthenticationError(_),
            ..
        } => "AuthenticationError",
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::FileOperationError(_),
            ..
        } => "FileOperationError",
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(_),
            ..
        } => "InvalidInput",
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::OperationCancelled,
            ..
        } => "OperationCancelled",
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::StorageError(_),
            ..
        } => "StorageError",
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::NotInitialized,
            ..
        } => "NotInitialized",
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::ConfigurationError(_),
            ..
        } => "ConfigurationError",
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::SerializationError(_),
            ..
        } => "SerializationError",
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::Timeout,
            ..
        } => "Timeout",
        _ => "Unknown",
    };
    js_error(kind, err.to_string())
}

fn to_js<T: serde::Serialize>(value: &T) -> Result<JsValue, JsValue> {
    serde_wasm_bindgen::to_value(value).map_err(|err| {
        js_error(
            "SerializationError",
            format!("failed to serialize animation value: {err}"),
        )
    })
}

fn call_adapter(command: &str, payload: JsValue) -> Promise {
    WEB_ANIMATION_ADAPTER.with(|adapter| {
        let Some(adapter) = adapter.borrow().clone() else {
            return wasm_bindgen_futures::future_to_promise(async move {
                Err(js_error(
                    "FeatureNotSupported",
                    "web animation rendering requires registerAnimationRendererAdapter",
                ))
            });
        };
        let command_value = JsValue::from_str(command);
        match adapter.call2(&JsValue::NULL, &command_value, &payload) {
            Ok(value) => Promise::resolve(&value),
            Err(err) => wasm_bindgen_futures::future_to_promise(async move { Err(err) }),
        }
    })
}

#[wasm_bindgen]
pub struct WasmAnimationManager {
    inner: RefCell<AnimationManager>,
}

#[wasm_bindgen]
impl WasmAnimationManager {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            inner: RefCell::new(AnimationManager::default()),
        }
    }

    /// Register a Web renderer adapter.
    ///
    /// The adapter receives `(command, payload)` and may return a value or a
    /// Promise. Expected commands are `load`, `render_frame`, and `release_asset`.
    #[wasm_bindgen(js_name = registerAnimationRendererAdapter)]
    pub fn register_animation_renderer_adapter(adapter: Function) {
        WEB_ANIMATION_ADAPTER.with(|slot| {
            *slot.borrow_mut() = Some(adapter);
        });
    }

    #[wasm_bindgen(js_name = loadAnimation)]
    pub fn load_animation(&self, bytes: &Uint8Array, cache_key_hint: Option<String>) -> Promise {
        let mut source_bytes = vec![0; bytes.length() as usize];
        bytes.copy_to(&mut source_bytes);
        let source = match cache_key_hint {
            Some(hint) => AnimationSource::from_bytes(source_bytes).with_cache_key_hint(hint),
            None => AnimationSource::from_bytes(source_bytes),
        };
        let result = self.inner.borrow_mut().load_animation_with_source(source);
        wasm_bindgen_futures::future_to_promise(async move {
            let (metadata, prepared) = result.map_err(js_core_error)?;
            let payload = to_js(&metadata)?;
            let format = match metadata.format {
                AnimationFormat::Apng => return Ok(payload),
                AnimationFormat::LottieJson => "lottie_json",
                AnimationFormat::Tgs => "tgs",
            };
            let json_bytes = Uint8Array::from(prepared.json.as_slice());
            let adapter_payload = serde_wasm_bindgen::to_value(&serde_json::json!({
                "asset_id": metadata.asset_id,
                "format": format,
                "metadata": metadata,
                "source_size_bytes": prepared.source_size_bytes,
            }))
            .map_err(|err| js_error("SerializationError", err.to_string()))?;
            js_sys::Reflect::set(
                &adapter_payload,
                &JsValue::from_str("lottie_json_bytes"),
                json_bytes.as_ref(),
            )
            .map_err(|err| js_error("SerializationError", format!("{err:?}")))?;
            let _ = JsFuture::from(call_adapter("load", adapter_payload)).await;
            Ok(payload)
        })
    }

    #[wasm_bindgen(js_name = createPlayer)]
    pub fn create_player(&self, asset_id: String, options: JsValue) -> Promise {
        let options = if options.is_null() || options.is_undefined() {
            Ok(AnimationPlayerOptions::default())
        } else {
            serde_wasm_bindgen::from_value(options)
        };
        let result = options
            .map_err(|err| js_error("InvalidInput", err.to_string()))
            .and_then(|options| {
                self.inner
                    .borrow_mut()
                    .create_player(&asset_id, options)
                    .map_err(js_core_error)
            });
        wasm_bindgen_futures::future_to_promise(async move { to_js(&result?) })
    }

    #[wasm_bindgen(js_name = getPlayer)]
    pub fn get_player(&self, player_id: String) -> Result<JsValue, JsValue> {
        let snapshot = self
            .inner
            .borrow()
            .get_player(&player_id)
            .map_err(js_core_error)?;
        to_js(&snapshot)
    }

    #[wasm_bindgen(js_name = play)]
    pub fn play(&self, player_id: String) -> Result<JsValue, JsValue> {
        let snapshot = self
            .inner
            .borrow_mut()
            .play(&player_id)
            .map_err(js_core_error)?;
        to_js(&snapshot)
    }

    #[wasm_bindgen(js_name = pause)]
    pub fn pause(&self, player_id: String) -> Result<JsValue, JsValue> {
        let snapshot = self
            .inner
            .borrow_mut()
            .pause(&player_id)
            .map_err(js_core_error)?;
        to_js(&snapshot)
    }

    #[wasm_bindgen(js_name = stop)]
    pub fn stop(&self, player_id: String) -> Result<JsValue, JsValue> {
        let snapshot = self
            .inner
            .borrow_mut()
            .stop(&player_id)
            .map_err(js_core_error)?;
        to_js(&snapshot)
    }

    #[wasm_bindgen(js_name = seek)]
    pub fn seek(&self, player_id: String, frame_index: u32) -> Result<JsValue, JsValue> {
        let snapshot = self
            .inner
            .borrow_mut()
            .seek(&player_id, frame_index)
            .map_err(js_core_error)?;
        to_js(&snapshot)
    }

    #[wasm_bindgen(js_name = setVisible)]
    pub fn set_visible(&self, player_id: String, visible: bool) -> Result<JsValue, JsValue> {
        let snapshot = self
            .inner
            .borrow_mut()
            .set_visible(&player_id, visible)
            .map_err(js_core_error)?;
        to_js(&snapshot)
    }

    #[wasm_bindgen(js_name = setSpeed)]
    pub fn set_speed(&self, player_id: String, speed: f32) -> Result<JsValue, JsValue> {
        let snapshot = self
            .inner
            .borrow_mut()
            .set_speed(&player_id, speed)
            .map_err(js_core_error)?;
        to_js(&snapshot)
    }

    #[wasm_bindgen(js_name = setLoop)]
    pub fn set_loop(&self, player_id: String, loop_enabled: bool) -> Result<JsValue, JsValue> {
        let snapshot = self
            .inner
            .borrow_mut()
            .set_loop_enabled(&player_id, loop_enabled)
            .map_err(js_core_error)?;
        to_js(&snapshot)
    }

    #[wasm_bindgen(js_name = releasePlayer)]
    pub fn release_player(&self, player_id: String) -> Result<(), JsValue> {
        self.inner
            .borrow_mut()
            .release_player(&player_id)
            .map_err(js_core_error)
    }

    #[wasm_bindgen(js_name = tickVisiblePlayers)]
    pub fn tick_visible_players(&self, delta_ms: u64) -> Promise {
        let result = (|| {
            let mut manager = self.inner.borrow_mut();
            let frames = manager
                .tick_visible_players(delta_ms)
                .map_err(js_core_error)?;
            let adapter_frames: Vec<_> = frames
                .iter()
                .filter(|frame| {
                    manager.asset_format(&frame.asset_id) != Some(AnimationFormat::Apng)
                })
                .collect();
            let adapter_payload = if adapter_frames.is_empty() {
                None
            } else {
                Some(to_js(&adapter_frames)?)
            };
            Ok::<_, JsValue>((to_js(&frames)?, adapter_payload))
        })();
        wasm_bindgen_futures::future_to_promise(async move {
            let (value, adapter_payload) = result?;
            if let Some(payload) = adapter_payload {
                let _ = JsFuture::from(call_adapter("render_frame", payload)).await;
            }
            Ok(value)
        })
    }

    /// Reads the current pixel canvas before the first tick or after seeking.
    #[wasm_bindgen(js_name = renderCurrentFrame)]
    pub fn render_current_frame(&self, player_id: String) -> Result<JsValue, JsValue> {
        let frame = self
            .inner
            .borrow_mut()
            .render_current_frame(&player_id)
            .map_err(js_core_error)?;
        to_js(&frame)
    }

    #[wasm_bindgen(js_name = cacheStats)]
    pub fn cache_stats(&self) -> Result<JsValue, JsValue> {
        to_js(&self.inner.borrow().cache_stats())
    }

    #[wasm_bindgen(js_name = clearFrameCache)]
    pub fn clear_frame_cache(&self) {
        self.inner.borrow_mut().clear_frame_cache();
    }
}
