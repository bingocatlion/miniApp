//! WASM Progress Callback Unit Tests
//!
//! Tests the progress callback mechanism in isolation without requiring
//! the full SDK or backend server.
//!
//! Run with: `wasm-pack test --headless --chrome`

#![cfg(target_arch = "wasm32")]

use js_sys::Function;
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

/// Test that WasmProgressCallback can be created and called
#[wasm_bindgen_test]
fn test_wasm_progress_callback_creation() {
    use mp_sdk_core::ProgressCallback;
    use mp_sdk_wasm::WasmProgressCallback;

    // Create a shared state to track progress updates
    let progress_updates = Rc::new(RefCell::new(Vec::new()));
    let progress_updates_clone = progress_updates.clone();

    // Create a JavaScript callback function
    let callback = Closure::wrap(Box::new(move |current: f64, total: f64| {
        progress_updates_clone
            .borrow_mut()
            .push((current as u64, total as u64));
        web_sys::console::log_2(
            &JsValue::from_str(&format!("Progress: {}/{}", current, total)),
            &JsValue::from_str(&format!(
                "{}%",
                if total > 0.0 {
                    current / total * 100.0
                } else {
                    0.0
                }
            )),
        );
    }) as Box<dyn FnMut(f64, f64)>);

    let js_function = callback.as_ref().unchecked_ref::<Function>().clone();

    // Create WasmProgressCallback
    let wasm_callback = WasmProgressCallback::new(js_function);

    // Simulate progress updates
    wasm_callback.on_progress(0, 100);
    wasm_callback.on_progress(25, 100);
    wasm_callback.on_progress(50, 100);
    wasm_callback.on_progress(75, 100);
    wasm_callback.on_progress(100, 100);

    // Keep the closure alive
    callback.forget();

    // Verify progress updates were received
    let updates = progress_updates.borrow();
    assert_eq!(updates.len(), 5, "Should receive 5 progress updates");
    assert_eq!(updates[0], (0, 100), "First update should be 0/100");
    assert_eq!(updates[4], (100, 100), "Last update should be 100/100");

    web_sys::console::log_1(&JsValue::from_str(
        "✓ WasmProgressCallback creation and invocation works",
    ));
}

/// Test that progress values are monotonically increasing
#[wasm_bindgen_test]
fn test_progress_monotonic_increase() {
    use mp_sdk_core::ProgressCallback;
    use mp_sdk_wasm::WasmProgressCallback;

    let progress_updates = Rc::new(RefCell::new(Vec::new()));
    let progress_updates_clone = progress_updates.clone();

    let callback = Closure::wrap(Box::new(move |current: f64, total: f64| {
        progress_updates_clone
            .borrow_mut()
            .push((current as u64, total as u64));
    }) as Box<dyn FnMut(f64, f64)>);

    let js_function = callback.as_ref().unchecked_ref::<Function>().clone();
    let wasm_callback = WasmProgressCallback::new(js_function);

    // Simulate progress updates
    wasm_callback.on_progress(0, 1000);
    wasm_callback.on_progress(100, 1000);
    wasm_callback.on_progress(250, 1000);
    wasm_callback.on_progress(500, 1000);
    wasm_callback.on_progress(750, 1000);
    wasm_callback.on_progress(1000, 1000);

    callback.forget();

    // Verify monotonicity
    let updates = progress_updates.borrow();
    for window in updates.windows(2) {
        let (curr1, total1) = window[0];
        let (curr2, total2) = window[1];

        assert!(
            curr2 >= curr1,
            "Progress should be monotonically increasing"
        );
        assert_eq!(total1, total2, "Total should remain constant");
        assert!(
            curr1 <= total1 && curr2 <= total2,
            "Current should never exceed total"
        );
    }

    web_sys::console::log_1(&JsValue::from_str(
        "✓ Progress values are monotonically increasing",
    ));
}

/// Test multiple independent callbacks
#[wasm_bindgen_test]
fn test_multiple_callbacks() {
    use mp_sdk_core::ProgressCallback;
    use mp_sdk_wasm::WasmProgressCallback;

    let updates1 = Rc::new(RefCell::new(Vec::new()));
    let updates1_clone = updates1.clone();
    let callback1 = Closure::wrap(Box::new(move |current: f64, total: f64| {
        updates1_clone
            .borrow_mut()
            .push((current as u64, total as u64));
    }) as Box<dyn FnMut(f64, f64)>);

    let updates2 = Rc::new(RefCell::new(Vec::new()));
    let updates2_clone = updates2.clone();
    let callback2 = Closure::wrap(Box::new(move |current: f64, total: f64| {
        updates2_clone
            .borrow_mut()
            .push((current as u64, total as u64));
    }) as Box<dyn FnMut(f64, f64)>);

    let js_func1 = callback1.as_ref().unchecked_ref::<Function>().clone();
    let js_func2 = callback2.as_ref().unchecked_ref::<Function>().clone();

    let wasm_callback1 = WasmProgressCallback::new(js_func1);
    let wasm_callback2 = WasmProgressCallback::new(js_func2);

    // Use callbacks independently
    wasm_callback1.on_progress(0, 100);
    wasm_callback1.on_progress(50, 100);
    wasm_callback1.on_progress(100, 100);

    wasm_callback2.on_progress(0, 200);
    wasm_callback2.on_progress(100, 200);
    wasm_callback2.on_progress(200, 200);

    callback1.forget();
    callback2.forget();

    let updates1_vec = updates1.borrow();
    let updates2_vec = updates2.borrow();

    assert_eq!(updates1_vec.len(), 3);
    assert_eq!(updates2_vec.len(), 3);
    assert_eq!(updates1_vec[2], (100, 100));
    assert_eq!(updates2_vec[2], (200, 200));

    web_sys::console::log_1(&JsValue::from_str("✓ Multiple independent callbacks work"));
}

/// Test callback with zero total
#[wasm_bindgen_test]
fn test_callback_zero_total() {
    use mp_sdk_core::ProgressCallback;
    use mp_sdk_wasm::WasmProgressCallback;

    let progress_updates = Rc::new(RefCell::new(Vec::new()));
    let progress_updates_clone = progress_updates.clone();

    let callback = Closure::wrap(Box::new(move |current: f64, total: f64| {
        progress_updates_clone
            .borrow_mut()
            .push((current as u64, total as u64));
    }) as Box<dyn FnMut(f64, f64)>);

    let js_function = callback.as_ref().unchecked_ref::<Function>().clone();
    let wasm_callback = WasmProgressCallback::new(js_function);

    wasm_callback.on_progress(0, 0);

    callback.forget();

    let updates = progress_updates.borrow();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0], (0, 0));

    web_sys::console::log_1(&JsValue::from_str("✓ Callback handles zero total"));
}

/// Test callback with large file sizes
#[wasm_bindgen_test]
fn test_callback_large_sizes() {
    use mp_sdk_core::ProgressCallback;
    use mp_sdk_wasm::WasmProgressCallback;

    let progress_updates = Rc::new(RefCell::new(Vec::new()));
    let progress_updates_clone = progress_updates.clone();

    let callback = Closure::wrap(Box::new(move |current: f64, total: f64| {
        progress_updates_clone
            .borrow_mut()
            .push((current as u64, total as u64));
    }) as Box<dyn FnMut(f64, f64)>);

    let js_function = callback.as_ref().unchecked_ref::<Function>().clone();
    let wasm_callback = WasmProgressCallback::new(js_function);

    let total_size = 1024u64 * 1024 * 1024; // 1GB
    wasm_callback.on_progress(0, total_size);
    wasm_callback.on_progress(total_size / 4, total_size);
    wasm_callback.on_progress(total_size / 2, total_size);
    wasm_callback.on_progress(total_size * 3 / 4, total_size);
    wasm_callback.on_progress(total_size, total_size);

    callback.forget();

    let updates = progress_updates.borrow();
    assert_eq!(updates.len(), 5);
    assert_eq!(updates[4].0, total_size);
    assert_eq!(updates[4].1, total_size);

    web_sys::console::log_1(&JsValue::from_str("✓ Callback handles large file sizes"));
}

/// Test ProgressHandlerAdapter
#[wasm_bindgen_test]
fn test_progress_handler_adapter() {
    use mp_sdk_core::{ProgressCallback, ProgressHandler};
    use mp_sdk_wasm::{ProgressHandlerAdapter, WasmProgressCallback};
    use std::sync::Arc;

    let progress_updates = Rc::new(RefCell::new(Vec::new()));
    let progress_updates_clone = progress_updates.clone();

    let callback = Closure::wrap(Box::new(move |current: f64, total: f64| {
        progress_updates_clone
            .borrow_mut()
            .push((current as u64, total as u64));
    }) as Box<dyn FnMut(f64, f64)>);

    let js_function = callback.as_ref().unchecked_ref::<Function>().clone();
    let wasm_callback =
        Arc::new(WasmProgressCallback::new(js_function)) as Arc<dyn ProgressCallback>;

    let adapter = ProgressHandlerAdapter::new(wasm_callback);

    adapter.on_progress(0, 100);
    adapter.on_progress(50, 100);
    adapter.on_progress(100, 100);

    callback.forget();

    let updates = progress_updates.borrow();
    assert_eq!(updates.len(), 3);
    assert_eq!(updates[2], (100, 100));

    web_sys::console::log_1(&JsValue::from_str("✓ ProgressHandlerAdapter works"));
}

/// Cancel operation contract.
///
/// Behavior change (SDK-FIX 2): cancel is now supported in WASM. A well-formed
/// id is accepted and a blank id is rejected; see the integration test.
#[cfg(feature = "legacy-client")]
#[wasm_bindgen_test]
fn test_cancel_operation_interface() {
    use mp_sdk_wasm::WasmFileClient;

    let client = WasmFileClient::new("http://localhost:8080".to_string());
    let result = client.cancel_operation("download:test-operation-id".to_string());
    assert!(
        result.is_ok(),
        "Cancel should be supported in WASM: {:?}",
        result.err()
    );

    let error_msg = client
        .cancel_operation(String::new())
        .expect_err("Blank operation id must be rejected")
        .as_string()
        .expect("error is a string");
    assert!(
        error_msg.contains("operation_id cannot be empty"),
        "Error should explain the blank id: {}",
        error_msg
    );

    web_sys::console::log_1(&JsValue::from_str("✓ Cancel operation interface exists"));
}
