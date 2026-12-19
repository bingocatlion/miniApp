//! Verifies the APNG animation binding in a real WASM runtime.

#![cfg(all(feature = "animation", target_arch = "wasm32"))]

use std::{cell::Cell, rc::Rc};

use js_sys::{Function, Uint8Array};
use mp_sdk_core::{
    AnimationFormat, AnimationMetadata, AnimationPlayerOptions, AnimationPlayerSnapshot,
    AnimationRenderFrame,
};
use mp_sdk_wasm::WasmAnimationManager;
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use wasm_bindgen_test::wasm_bindgen_test;

/// Presents and advances PNG frames independently of a registered Lottie adapter.
#[wasm_bindgen_test]
async fn renders_apng_without_using_lottie_adapter() {
    let calls = Rc::new(Cell::new(0));
    let observed = Rc::clone(&calls);
    let adapter = Closure::<dyn FnMut(JsValue, JsValue) -> JsValue>::new(move |_, _| {
        observed.set(observed.get() + 1);
        JsValue::UNDEFINED
    });
    WasmAnimationManager::register_animation_renderer_adapter(
        adapter.as_ref().unchecked_ref::<Function>().clone(),
    );

    let manager = WasmAnimationManager::new();
    let bytes = include_bytes!("../../core/tests/fixtures/media/apng-variable-delay.png");
    let metadata: AnimationMetadata = serde_wasm_bindgen::from_value(
        JsFuture::from(manager.load_animation(&Uint8Array::from(bytes.as_slice()), None))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(metadata.format, AnimationFormat::Apng);
    let options = AnimationPlayerOptions {
        autoplay: true,
        initially_visible: true,
        ..Default::default()
    };
    let player: AnimationPlayerSnapshot = serde_wasm_bindgen::from_value(
        JsFuture::from(manager.create_player(
            metadata.asset_id,
            serde_wasm_bindgen::to_value(&options).unwrap(),
        ))
        .await
        .unwrap(),
    )
    .unwrap();
    let frame: AnimationRenderFrame =
        serde_wasm_bindgen::from_value(manager.render_current_frame(player.player_id).unwrap())
            .unwrap();
    assert_eq!(frame.bytes, [255, 0, 0, 255, 0, 255, 0, 64]);
    let advanced: Vec<AnimationRenderFrame> = serde_wasm_bindgen::from_value(
        JsFuture::from(manager.tick_visible_players(200))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(advanced[0].frame_index, 2);
    assert_eq!(advanced[0].bytes, [127, 0, 128, 255, 0, 0, 0, 0]);
    assert_eq!(calls.get(), 0);
}
