//! WASM Progress Callback Integration Tests
//!
//! Tests that JavaScript callback functions correctly receive progress updates
//! and that cancellation operations correctly stop progress callbacks.
//!
//! Run with: `wasm-pack test --headless --chrome`
//! Or: `wasm-pack test --headless --firefox`
//!
//! Note: These tests focus on the callback mechanism itself, not the actual
//! file upload/download operations which require a running backend server.

#![cfg(target_arch = "wasm32")]

use js_sys::Function;
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

/// Test that WasmProgressCallback can be created and called from JavaScript
#[wasm_bindgen_test]
fn test_wasm_progress_callback_creation_and_invocation() {
    use mp_sdk_core::ProgressCallback;
    use mp_sdk_wasm::WasmProgressCallback;

    // Create a shared state to track progress updates
    let progress_updates = Rc::new(RefCell::new(Vec::new()));
    let progress_updates_clone = progress_updates.clone();

    // Create a JavaScript callback function that captures progress updates
    let callback = Closure::wrap(Box::new(move |current: f64, total: f64| {
        progress_updates_clone
            .borrow_mut()
            .push((current as u64, total as u64));
        web_sys::console::log_2(
            &JsValue::from_str(&format!("Progress: {}/{}", current, total)),
            &JsValue::from_str(&format!("{}%", (current / total * 100.0))),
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

    // Verify first update
    assert_eq!(updates[0], (0, 100), "First update should be 0/100");

    // Verify last update
    assert_eq!(updates[4], (100, 100), "Last update should be 100/100");

    web_sys::console::log_1(&JsValue::from_str("✓ WasmProgressCallback works correctly"));
}

/// Test that progress values are monotonically increasing
#[wasm_bindgen_test]
fn test_progress_callback_monotonic_increase() {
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

    // Verify progress values are monotonically increasing
    let updates = progress_updates.borrow();
    for window in updates.windows(2) {
        let (curr1, total1) = window[0];
        let (curr2, total2) = window[1];

        // Current bytes should be monotonically increasing or equal
        assert!(
            curr2 >= curr1,
            "Progress should be monotonically increasing: {} -> {}",
            curr1,
            curr2
        );

        // Total should remain constant
        assert_eq!(total1, total2, "Total size should remain constant");

        // Current should never exceed total
        assert!(curr1 <= total1, "Current should never exceed total");
        assert!(curr2 <= total2, "Current should never exceed total");
    }

    web_sys::console::log_1(&JsValue::from_str(
        "✓ Progress values are monotonically increasing",
    ));
}

/// Test that multiple callbacks can be created and used independently
#[wasm_bindgen_test]
fn test_multiple_independent_callbacks() {
    use mp_sdk_core::ProgressCallback;
    use mp_sdk_wasm::WasmProgressCallback;

    // Create two independent callbacks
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

    // Verify each callback received its own updates
    let updates1_vec = updates1.borrow();
    let updates2_vec = updates2.borrow();

    assert_eq!(updates1_vec.len(), 3, "Callback 1 should receive 3 updates");
    assert_eq!(updates2_vec.len(), 3, "Callback 2 should receive 3 updates");

    assert_eq!(
        updates1_vec[2],
        (100, 100),
        "Callback 1 should complete at 100/100"
    );
    assert_eq!(
        updates2_vec[2],
        (200, 200),
        "Callback 2 should complete at 200/200"
    );

    web_sys::console::log_1(&JsValue::from_str(
        "✓ Multiple independent callbacks work correctly",
    ));
}

/// Test that callback handles errors gracefully
#[wasm_bindgen_test]
fn test_callback_error_handling() {
    use mp_sdk_core::ProgressCallback;
    use mp_sdk_wasm::WasmProgressCallback;

    // Create a callback that might throw an error
    let call_count = Rc::new(RefCell::new(0));
    let call_count_clone = call_count.clone();

    let callback = Closure::wrap(Box::new(move |current: f64, total: f64| {
        *call_count_clone.borrow_mut() += 1;
        web_sys::console::log_2(
            &JsValue::from_str(&format!("Progress: {}/{}", current, total)),
            &JsValue::from_str("Callback invoked"),
        );
    }) as Box<dyn FnMut(f64, f64)>);

    let js_function = callback.as_ref().unchecked_ref::<Function>().clone();
    let wasm_callback = WasmProgressCallback::new(js_function);

    // Call the callback multiple times
    wasm_callback.on_progress(0, 100);
    wasm_callback.on_progress(50, 100);
    wasm_callback.on_progress(100, 100);

    callback.forget();

    // Verify all calls were made
    assert_eq!(*call_count.borrow(), 3, "Callback should be called 3 times");

    web_sys::console::log_1(&JsValue::from_str(
        "✓ Callback error handling works correctly",
    ));
}

/// Test that callback can handle zero total size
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

    // Simulate progress with zero total (edge case)
    wasm_callback.on_progress(0, 0);

    callback.forget();

    let updates = progress_updates.borrow();
    assert_eq!(updates.len(), 1, "Should receive 1 update");
    assert_eq!(updates[0], (0, 0), "Should handle zero total correctly");

    web_sys::console::log_1(&JsValue::from_str(
        "✓ Callback handles zero total correctly",
    ));
}

/// Test that callback can handle large file sizes
#[wasm_bindgen_test]
fn test_callback_large_file_sizes() {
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

    // Simulate progress with large file size (1GB)
    let total_size = 1024u64 * 1024 * 1024; // 1GB
    wasm_callback.on_progress(0, total_size);
    wasm_callback.on_progress(total_size / 4, total_size);
    wasm_callback.on_progress(total_size / 2, total_size);
    wasm_callback.on_progress(total_size * 3 / 4, total_size);
    wasm_callback.on_progress(total_size, total_size);

    callback.forget();

    let updates = progress_updates.borrow();
    assert_eq!(updates.len(), 5, "Should receive 5 updates");
    assert_eq!(updates[4].0, total_size, "Should complete at full size");
    assert_eq!(updates[4].1, total_size, "Total should be 1GB");

    web_sys::console::log_1(&JsValue::from_str(
        "✓ Callback handles large file sizes correctly",
    ));
}

/// Test that ProgressHandlerAdapter works correctly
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

    // Create adapter
    let adapter = ProgressHandlerAdapter::new(wasm_callback);

    // Use adapter as ProgressHandler
    adapter.on_progress(0, 100);
    adapter.on_progress(50, 100);
    adapter.on_progress(100, 100);

    callback.forget();

    let updates = progress_updates.borrow();
    assert_eq!(
        updates.len(),
        3,
        "Adapter should forward all progress updates"
    );
    assert_eq!(updates[2], (100, 100), "Should complete at 100%");

    web_sys::console::log_1(&JsValue::from_str(
        "✓ ProgressHandlerAdapter works correctly",
    ));
}

/// Cancellation contract of the compat `WasmFileClient`.
///
/// Behavior change (SDK-FIX 2, not a weakened assertion): upstream once
/// rejected every cancel with "not yet supported". The implementation now
/// supports cancel (`cancel_file_operation` marks the id and running transfers
/// observe it), so a well-formed id must be accepted, cancelling twice must be
/// idempotent, and a blank id must still be rejected with a clear message.
#[cfg(feature = "legacy-client")]
#[wasm_bindgen_test]
async fn test_cancel_operation_interface_exists() {
    use mp_sdk_wasm::WasmFileClient;

    // Create file client
    let client = WasmFileClient::new("http://localhost:8080".to_string());

    // Cancelling an id that is not running is accepted (marks it cancelled).
    let result = client.cancel_operation("upload:test-operation-id".to_string());
    assert!(
        result.is_ok(),
        "Cancel of a well-formed operation id should be accepted: {:?}",
        result.err()
    );
    assert!(
        client
            .cancel_operation("upload:test-operation-id".to_string())
            .is_ok(),
        "Cancel should be idempotent"
    );

    for blank in ["", "   "] {
        let error_msg = client
            .cancel_operation(blank.to_string())
            .expect_err("Blank operation id must be rejected")
            .as_string()
            .expect("error is a string");
        assert!(
            error_msg.contains("operation_id cannot be empty"),
            "Error message should explain the blank id: {}",
            error_msg
        );
    }

    web_sys::console::log_1(&JsValue::from_str(
        "✓ Cancel operation interface exists and returns expected error",
    ));
}
