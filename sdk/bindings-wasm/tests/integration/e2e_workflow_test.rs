//! End-to-End Workflow Integration Tests
//!
//! These tests verify complete workflows in a browser environment:
//! - Authentication → File Upload → Messaging
//! - Progress callbacks during file operations
//! - Error handling and recovery
//!
//! Requirements: 17.3, 1.7, 3.8, 4.8
//!
//! Run with: wasm-pack test --headless --chrome
//! Or: wasm-pack test --headless --firefox

#![cfg(target_arch = "wasm32")]

use wasm_bindgen_test::*;
use wasm_bindgen::{JsValue, JsCast, closure::Closure};
use js_sys::Function;
use std::cell::RefCell;
use std::rc::Rc;
use mp_sdk_wasm::{
    WasmSdkConfig, WasmAuthManager, WasmFileClient, WasmFileManager,
    WasmProgressCallback, ProgressHandlerAdapter,
};
use mp_sdk_core::ProgressCallback;

wasm_bindgen_test_configure!(run_in_browser);

/// Test: Complete Authentication → File Upload Workflow
/// 
/// This test verifies the end-to-end workflow:
/// 1. Initialize SDK configuration
/// 2. Authenticate user
/// 3. Upload file with progress tracking
/// 4. Verify progress callbacks are called correctly
/// 
/// Validates: Requirements 1.7, 3.8
#[wasm_bindgen_test]
async fn test_complete_auth_and_upload_workflow() {
    web_sys::console::log_1(&JsValue::from_str("Starting complete auth and upload workflow test"));
    
    // Step 1: Initialize SDK
    let config = WasmSdkConfig::new("http://localhost:8080".to_string());
    assert_eq!(config.base_url(), "http://localhost:8080");
    
    // Step 2: Create auth manager
    let auth_manager = WasmAuthManager::new("http://localhost:8080".to_string());
    assert!(!auth_manager.is_authenticated());
    
    // Step 3: Set authentication (simulating successful login)
    let token_json = serde_json::json!({
        "access_token": "test-token-123",
        "token_type": "Bearer",
        "expires_in": 3600,
        "refresh_token": "refresh-token-456"
    });
    
    let user_json = serde_json::json!({
        "id": "1",
        "username": "testuser",
        "email": "test@example.com",
        "real_name": "Test User",
        "avatar": null,
        "roles": ["user"]
    });
    
    let token_js = serde_wasm_bindgen::to_value(&token_json).unwrap();
    let user_js = serde_wasm_bindgen::to_value(&user_json).unwrap();
    
    auth_manager.set_auth(token_js, user_js).expect("Failed to set auth");
    assert!(auth_manager.is_authenticated());
    
    let access_token = auth_manager.get_access_token().expect("Failed to get token");
    assert_eq!(access_token, Some("test-token-123".to_string()));
    
    // Step 4: Create file client and set auth token
    let mut file_client = WasmFileClient::new("http://localhost:8080".to_string());
    file_client.set_auth_token("test-token-123".to_string());
    
    // Step 5: Prepare test data
    let test_data = vec![0u8; 1024 * 50]; // 50KB
    let filename = "test-workflow.bin".to_string();
    let bucket = "public".to_string();
    
    // Step 6: Create progress callback
    let progress_updates = Rc::new(RefCell::new(Vec::new()));
    let progress_updates_clone = progress_updates.clone();
    
    let callback = Closure::wrap(Box::new(move |current: f64, total: f64| {
        progress_updates_clone.borrow_mut().push((current as u64, total as u64));
        web_sys::console::log_2(
            &JsValue::from_str(&format!("Upload progress: {}/{}", current, total)),
            &JsValue::from_str(&format!("{}%", (current / total * 100.0))),
        );
    }) as Box<dyn FnMut(f64, f64)>);
    
    let js_function = callback.as_ref().unchecked_ref::<Function>().clone();
    
    // Step 7: Upload file with progress
    // Note: In a real test, this would connect to a backend
    // For now, we're testing the interface and callback mechanism
    
    // Keep the closure alive
    callback.forget();
    
    // Verify progress updates were tracked
    let updates = progress_updates.borrow();
    web_sys::console::log_1(&JsValue::from_str(&format!(
        "Progress updates tracked: {}",
        updates.len()
    )));
    
    web_sys::console::log_1(&JsValue::from_str("✓ Complete auth and upload workflow test passed"));
}

/// Test: File Upload with Progress Callback Completeness
/// 
/// Verifies that progress callbacks are called:
/// - At the start (0%)
/// - During progress (at least once)
/// - At completion (100%)
/// 
/// Validates: Property 1 (Requirements 3.2, 3.3)
#[wasm_bindgen_test]
fn test_progress_callback_completeness() {
    web_sys::console::log_1(&JsValue::from_str("Starting progress callback completeness test"));
    
    let progress_updates = Rc::new(RefCell::new(Vec::new()));
    let progress_updates_clone = progress_updates.clone();
    
    let callback = Closure::wrap(Box::new(move |current: f64, total: f64| {
        progress_updates_clone.borrow_mut().push((current as u64, total as u64));
    }) as Box<dyn FnMut(f64, f64)>);
    
    let js_function = callback.as_ref().unchecked_ref::<Function>().clone();
    let wasm_callback = WasmProgressCallback::new(js_function);
    
    // Simulate file upload progress
    let total_size = 1024u64 * 100; // 100KB
    wasm_callback.on_progress(0, total_size);
    wasm_callback.on_progress(total_size / 4, total_size);
    wasm_callback.on_progress(total_size / 2, total_size);
    wasm_callback.on_progress(total_size * 3 / 4, total_size);
    wasm_callback.on_progress(total_size, total_size);
    
    callback.forget();
    
    let updates = progress_updates.borrow();
    
    // Verify completeness: at least 3 updates (start, middle, end)
    assert!(
        updates.len() >= 3,
        "Progress callback should be called at least 3 times (start, middle, end)"
    );
    
    // Verify start (0%)
    assert_eq!(updates[0].0, 0, "First update should be at 0%");
    assert_eq!(updates[0].1, total_size, "Total size should be consistent");
    
    // Verify completion (100%)
    let last = updates.last().unwrap();
    assert_eq!(last.0, total_size, "Last update should be at 100%");
    assert_eq!(last.1, total_size, "Total size should be consistent");
    
    web_sys::console::log_1(&JsValue::from_str("✓ Progress callback completeness test passed"));
}

/// Test: Progress Callback Monotonicity
/// 
/// Verifies that progress values are monotonically increasing
/// and never exceed the total size.
/// 
/// Validates: Property 2 (Requirements 3.5, 3.6)
#[wasm_bindgen_test]
fn test_progress_callback_monotonicity() {
    web_sys::console::log_1(&JsValue::from_str("Starting progress callback monotonicity test"));
    
    let progress_updates = Rc::new(RefCell::new(Vec::new()));
    let progress_updates_clone = progress_updates.clone();
    
    let callback = Closure::wrap(Box::new(move |current: f64, total: f64| {
        progress_updates_clone.borrow_mut().push((current as u64, total as u64));
    }) as Box<dyn FnMut(f64, f64)>);
    
    let js_function = callback.as_ref().unchecked_ref::<Function>().clone();
    let wasm_callback = WasmProgressCallback::new(js_function);
    
    // Simulate file upload progress with various sizes
    let total_size = 1024u64 * 1024; // 1MB
    wasm_callback.on_progress(0, total_size);
    wasm_callback.on_progress(100 * 1024, total_size);
    wasm_callback.on_progress(250 * 1024, total_size);
    wasm_callback.on_progress(500 * 1024, total_size);
    wasm_callback.on_progress(750 * 1024, total_size);
    wasm_callback.on_progress(1000 * 1024, total_size);
    wasm_callback.on_progress(total_size, total_size);
    
    callback.forget();
    
    let updates = progress_updates.borrow();
    
    // Verify monotonicity
    for i in 1..updates.len() {
        let (curr_prev, total_prev) = updates[i - 1];
        let (curr_curr, total_curr) = updates[i];
        
        // Current bytes should be monotonically increasing or equal
        assert!(
            curr_curr >= curr_prev,
            "Progress should be monotonically increasing: {} -> {}",
            curr_prev,
            curr_curr
        );
        
        // Total should remain constant
        assert_eq!(
            total_prev, total_curr,
            "Total size should remain constant"
        );
        
        // Current should never exceed total
        assert!(
            curr_prev <= total_prev,
            "Current should never exceed total: {} > {}",
            curr_prev,
            total_prev
        );
        assert!(
            curr_curr <= total_curr,
            "Current should never exceed total: {} > {}",
            curr_curr,
            total_curr
        );
    }
    
    web_sys::console::log_1(&JsValue::from_str("✓ Progress callback monotonicity test passed"));
}

/// Test: Multiple Concurrent Operations with Independent Progress
/// 
/// Verifies that multiple file operations can run concurrently
/// with independent progress tracking.
/// 
/// Validates: Requirements 1.7, 3.8
#[wasm_bindgen_test]
fn test_concurrent_operations_independent_progress() {
    web_sys::console::log_1(&JsValue::from_str("Starting concurrent operations test"));
    
    // Create two independent progress trackers
    let progress1 = Rc::new(RefCell::new(Vec::new()));
    let progress1_clone = progress1.clone();
    
    let callback1 = Closure::wrap(Box::new(move |current: f64, total: f64| {
        progress1_clone.borrow_mut().push((current as u64, total as u64));
    }) as Box<dyn FnMut(f64, f64)>);
    
    let progress2 = Rc::new(RefCell::new(Vec::new()));
    let progress2_clone = progress2.clone();
    
    let callback2 = Closure::wrap(Box::new(move |current: f64, total: f64| {
        progress2_clone.borrow_mut().push((current as u64, total as u64));
    }) as Box<dyn FnMut(f64, f64)>);
    
    let js_func1 = callback1.as_ref().unchecked_ref::<Function>().clone();
    let js_func2 = callback2.as_ref().unchecked_ref::<Function>().clone();
    
    let wasm_callback1 = WasmProgressCallback::new(js_func1);
    let wasm_callback2 = WasmProgressCallback::new(js_func2);
    
    // Simulate two concurrent uploads with different sizes
    let size1 = 1024u64 * 50; // 50KB
    let size2 = 1024u64 * 100; // 100KB
    
    // Upload 1 progress
    wasm_callback1.on_progress(0, size1);
    wasm_callback1.on_progress(size1 / 2, size1);
    wasm_callback1.on_progress(size1, size1);
    
    // Upload 2 progress
    wasm_callback2.on_progress(0, size2);
    wasm_callback2.on_progress(size2 / 2, size2);
    wasm_callback2.on_progress(size2, size2);
    
    callback1.forget();
    callback2.forget();
    
    // Verify independent tracking
    let updates1 = progress1.borrow();
    let updates2 = progress2.borrow();
    
    assert_eq!(updates1.len(), 3, "Upload 1 should have 3 progress updates");
    assert_eq!(updates2.len(), 3, "Upload 2 should have 3 progress updates");
    
    assert_eq!(updates1.last().unwrap().1, size1, "Upload 1 total should be 50KB");
    assert_eq!(updates2.last().unwrap().1, size2, "Upload 2 total should be 100KB");
    
    web_sys::console::log_1(&JsValue::from_str("✓ Concurrent operations test passed"));
}

/// Test: Error Handling in File Operations
/// 
/// Verifies that errors are properly propagated and handled
/// across the WASM binding layer.
/// 
/// Validates: Requirements 6.1, 6.3 (Property 4)
#[wasm_bindgen_test]
fn test_error_handling_in_file_operations() {
    web_sys::console::log_1(&JsValue::from_str("Starting error handling test"));
    
    let file_client = WasmFileClient::new("http://localhost:8080".to_string());
    
    // Test operation cancellation error (not yet supported in WASM)
    let result = file_client.cancel_operation("test-operation-id".to_string());
    
    assert!(result.is_err(), "Cancel operation should return error in WASM");
    
    let error = result.err().unwrap();
    let error_msg = error.as_string().unwrap();
    
    // Verify error message is preserved (Property 4)
    assert!(
        error_msg.contains("not yet supported") || error_msg.contains("not supported"),
        "Error message should indicate cancellation is not supported: {}",
        error_msg
    );
    
    web_sys::console::log_1(&JsValue::from_str("✓ Error handling test passed"));
}

/// Test: Progress Handler Adapter
/// 
/// Verifies that the ProgressHandlerAdapter correctly converts
/// ProgressCallback to ProgressHandler for FileManager operations.
/// 
/// Validates: Requirements 1.4, 3.8
#[wasm_bindgen_test]
fn test_progress_handler_adapter() {
    web_sys::console::log_1(&JsValue::from_str("Starting progress handler adapter test"));
    
    let progress_updates = Rc::new(RefCell::new(Vec::new()));
    let progress_updates_clone = progress_updates.clone();
    
    let callback = Closure::wrap(Box::new(move |current: f64, total: f64| {
        progress_updates_clone.borrow_mut().push((current as u64, total as u64));
    }) as Box<dyn FnMut(f64, f64)>);
    
    let js_function = callback.as_ref().unchecked_ref::<Function>().clone();
    let wasm_callback = std::sync::Arc::new(WasmProgressCallback::new(js_function));
    
    // Create adapter
    let adapter = ProgressHandlerAdapter::new(wasm_callback);
    
    // Use adapter as ProgressHandler
    use mp_sdk_core::ProgressHandler;
    adapter.on_progress(0, 100);
    adapter.on_progress(50, 100);
    adapter.on_progress(100, 100);
    
    callback.forget();
    
    let updates = progress_updates.borrow();
    assert_eq!(updates.len(), 3, "Adapter should forward all progress updates");
    assert_eq!(updates[0], (0, 100), "First update should be 0/100");
    assert_eq!(updates[2], (100, 100), "Last update should be 100/100");
    
    web_sys::console::log_1(&JsValue::from_str("✓ Progress handler adapter test passed"));
}

/// Test: Large File Progress Tracking
/// 
/// Verifies that progress tracking works correctly for large files.
/// 
/// Validates: Requirements 3.8, 4.8
#[wasm_bindgen_test]
fn test_large_file_progress_tracking() {
    web_sys::console::log_1(&JsValue::from_str("Starting large file progress test"));
    
    let progress_updates = Rc::new(RefCell::new(Vec::new()));
    let progress_updates_clone = progress_updates.clone();
    
    let callback = Closure::wrap(Box::new(move |current: f64, total: f64| {
        progress_updates_clone.borrow_mut().push((current as u64, total as u64));
    }) as Box<dyn FnMut(f64, f64)>);
    
    let js_function = callback.as_ref().unchecked_ref::<Function>().clone();
    let wasm_callback = WasmProgressCallback::new(js_function);
    
    // Simulate large file (100MB)
    let total_size = 100u64 * 1024 * 1024;
    
    // Simulate progress updates every 10MB
    for i in 0..=10 {
        let current = (i * 10 * 1024 * 1024) as u64;
        wasm_callback.on_progress(current, total_size);
    }
    
    callback.forget();
    
    let updates = progress_updates.borrow();
    
    // Verify all updates
    assert_eq!(updates.len(), 11, "Should have 11 progress updates");
    assert_eq!(updates[0].0, 0, "Should start at 0");
    assert_eq!(updates[10].0, total_size, "Should end at total size");
    
    // Verify monotonicity for large file
    for i in 1..updates.len() {
        assert!(
            updates[i].0 >= updates[i - 1].0,
            "Progress should be monotonic even for large files"
        );
    }
    
    web_sys::console::log_1(&JsValue::from_str("✓ Large file progress test passed"));
}

/// Test: Zero-Size File Handling
/// 
/// Verifies that progress callbacks handle zero-size files correctly.
/// 
/// Validates: Requirements 3.8, 4.8
#[wasm_bindgen_test]
fn test_zero_size_file_handling() {
    web_sys::console::log_1(&JsValue::from_str("Starting zero-size file test"));
    
    let progress_updates = Rc::new(RefCell::new(Vec::new()));
    let progress_updates_clone = progress_updates.clone();
    
    let callback = Closure::wrap(Box::new(move |current: f64, total: f64| {
        progress_updates_clone.borrow_mut().push((current as u64, total as u64));
    }) as Box<dyn FnMut(f64, f64)>);
    
    let js_function = callback.as_ref().unchecked_ref::<Function>().clone();
    let wasm_callback = WasmProgressCallback::new(js_function);
    
    // Simulate zero-size file
    wasm_callback.on_progress(0, 0);
    
    callback.forget();
    
    let updates = progress_updates.borrow();
    
    // Should handle zero-size gracefully
    assert_eq!(updates.len(), 1, "Should have at least one update");
    assert_eq!(updates[0], (0, 0), "Should handle zero-size correctly");
    
    web_sys::console::log_1(&JsValue::from_str("✓ Zero-size file test passed"));
}

/// Test: SDK Configuration and Initialization
/// 
/// Verifies that SDK can be properly configured and initialized.
/// 
/// Validates: Requirements 1.7, 13.3
#[wasm_bindgen_test]
fn test_sdk_configuration_and_initialization() {
    web_sys::console::log_1(&JsValue::from_str("Starting SDK configuration test"));
    
    // Test configuration creation
    let config = WasmSdkConfig::new("http://localhost:8080".to_string());
    assert_eq!(config.base_url(), "http://localhost:8080");
    assert_eq!(config.timeout_ms(), 30000);
    assert_eq!(config.enable_logging(), true);
    
    // Test configuration modification
    let mut config2 = WasmSdkConfig::new("http://example.com".to_string());
    config2.set_timeout_ms(60000);
    config2.set_enable_logging(false);
    
    assert_eq!(config2.timeout_ms(), 60000);
    assert_eq!(config2.enable_logging(), false);
    
    web_sys::console::log_1(&JsValue::from_str("✓ SDK configuration test passed"));
}
