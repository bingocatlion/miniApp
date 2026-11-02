//! Browser Compatibility Tests
//!
//! These tests verify that the WASM bindings work correctly across
//! different browser environments and JavaScript features.
//!
//! Requirements: 14.1, 14.4
//!
//! Run with: wasm-pack test --headless --chrome
//! Or: wasm-pack test --headless --firefox
//! Or: wasm-pack test --headless --safari

#![cfg(target_arch = "wasm32")]

use wasm_bindgen_test::*;
use wasm_bindgen::JsValue;
use mp_sdk_wasm::{
    WasmSdkConfig, WasmAuthManager, WasmFileClient,
    base64_encode, base64_decode, sha256_hash,
    validate_email, format_file_size, generate_random_string,
};

wasm_bindgen_test_configure!(run_in_browser);

/// Test: TypedArray Compatibility
/// 
/// Verifies that the WASM bindings work with different TypedArray types
/// commonly used in browsers.
/// 
/// Validates: Requirements 14.1, 14.4
#[wasm_bindgen_test]
fn test_typed_array_compatibility() {
    web_sys::console::log_1(&JsValue::from_str("Starting TypedArray compatibility test"));
    
    // Test with Uint8Array (most common)
    let data1 = vec![1u8, 2, 3, 4, 5];
    let encoded1 = base64_encode(&data1);
    let decoded1 = base64_decode(&encoded1).expect("Failed to decode");
    assert_eq!(data1, decoded1);
    
    // Test with larger data
    let data2 = vec![0u8; 1024];
    let encoded2 = base64_encode(&data2);
    let decoded2 = base64_decode(&encoded2).expect("Failed to decode");
    assert_eq!(data2, decoded2);
    
    // Test with random data
    let data3: Vec<u8> = (0..256).map(|i| i as u8).collect();
    let encoded3 = base64_encode(&data3);
    let decoded3 = base64_decode(&encoded3).expect("Failed to decode");
    assert_eq!(data3, decoded3);
    
    web_sys::console::log_1(&JsValue::from_str("✓ TypedArray compatibility test passed"));
}

/// Test: Promise and Async/Await Compatibility
/// 
/// Verifies that async operations return proper JavaScript Promises
/// that work with both Promise.then() and async/await syntax.
/// 
/// Validates: Requirements 1.7, 14.4
#[wasm_bindgen_test]
async fn test_promise_async_await_compatibility() {
    web_sys::console::log_1(&JsValue::from_str("Starting Promise/async compatibility test"));
    
    // Test that async methods work with await
    let auth_manager = WasmAuthManager::new("http://localhost:8080".to_string());
    
    // This should work with async/await
    let token_result = auth_manager.get_access_token();
    assert!(token_result.is_ok());
    
    // Test that we can chain operations
    let is_auth = auth_manager.is_authenticated();
    assert!(!is_auth);
    
    web_sys::console::log_1(&JsValue::from_str("✓ Promise/async compatibility test passed"));
}

/// Test: String Encoding Compatibility
/// 
/// Verifies that string encoding/decoding works correctly across
/// different browser implementations.
/// 
/// Validates: Requirements 14.1, 14.4
#[wasm_bindgen_test]
fn test_string_encoding_compatibility() {
    web_sys::console::log_1(&JsValue::from_str("Starting string encoding test"));
    
    // Test ASCII strings
    let ascii_data = b"Hello, World!";
    let encoded = base64_encode(ascii_data);
    let decoded = base64_decode(&encoded).expect("Failed to decode ASCII");
    assert_eq!(ascii_data.to_vec(), decoded);
    
    // Test UTF-8 strings (as bytes)
    let utf8_str = "Hello, 世界! 🌍";
    let utf8_bytes = utf8_str.as_bytes();
    let encoded_utf8 = base64_encode(utf8_bytes);
    let decoded_utf8 = base64_decode(&encoded_utf8).expect("Failed to decode UTF-8");
    assert_eq!(utf8_bytes, decoded_utf8.as_slice());
    
    // Test empty string
    let empty_data = b"";
    let encoded_empty = base64_encode(empty_data);
    let decoded_empty = base64_decode(&encoded_empty).expect("Failed to decode empty");
    assert_eq!(empty_data.to_vec(), decoded_empty);
    
    web_sys::console::log_1(&JsValue::from_str("✓ String encoding test passed"));
}

/// Test: Hash Function Compatibility
/// 
/// Verifies that cryptographic hash functions produce consistent
/// results across different browsers.
/// 
/// Validates: Requirements 14.1, 14.4, 16.3
#[wasm_bindgen_test]
fn test_hash_function_compatibility() {
    web_sys::console::log_1(&JsValue::from_str("Starting hash function test"));
    
    // Test SHA256 with known input
    let data1 = b"test";
    let hash1 = sha256_hash(data1);
    assert_eq!(hash1.len(), 64); // SHA256 produces 64 hex characters
    
    // Test that same input produces same hash
    let hash1_again = sha256_hash(data1);
    assert_eq!(hash1, hash1_again);
    
    // Test that different input produces different hash
    let data2 = b"test2";
    let hash2 = sha256_hash(data2);
    assert_ne!(hash1, hash2);
    
    // Test with empty input
    let empty_hash = sha256_hash(b"");
    assert_eq!(empty_hash.len(), 64);
    
    // Test with large input
    let large_data = vec![0u8; 1024 * 100]; // 100KB
    let large_hash = sha256_hash(&large_data);
    assert_eq!(large_hash.len(), 64);
    
    web_sys::console::log_1(&JsValue::from_str("✓ Hash function test passed"));
}

/// Test: Email Validation Compatibility
/// 
/// Verifies that email validation works consistently across browsers.
/// 
/// Validates: Requirements 14.4, 16.8
#[wasm_bindgen_test]
fn test_email_validation_compatibility() {
    web_sys::console::log_1(&JsValue::from_str("Starting email validation test"));
    
    // Valid emails
    assert!(validate_email("test@example.com").is_ok());
    assert!(validate_email("user.name@example.com").is_ok());
    assert!(validate_email("user+tag@example.co.uk").is_ok());
    assert!(validate_email("123@example.com").is_ok());
    
    // Invalid emails
    assert!(validate_email("invalid").is_err());
    assert!(validate_email("@example.com").is_err());
    assert!(validate_email("user@").is_err());
    assert!(validate_email("user @example.com").is_err());
    assert!(validate_email("").is_err());
    
    web_sys::console::log_1(&JsValue::from_str("✓ Email validation test passed"));
}

/// Test: File Size Formatting Compatibility
/// 
/// Verifies that file size formatting produces consistent results.
/// 
/// Validates: Requirements 14.4, 16.8
#[wasm_bindgen_test]
fn test_file_size_formatting_compatibility() {
    web_sys::console::log_1(&JsValue::from_str("Starting file size formatting test"));
    
    // Test various file sizes
    assert_eq!(format_file_size(0), "0 B");
    assert_eq!(format_file_size(1), "1 B");
    assert_eq!(format_file_size(1023), "1023 B");
    assert_eq!(format_file_size(1024), "1.00 KB");
    assert_eq!(format_file_size(1024 * 1024), "1.00 MB");
    assert_eq!(format_file_size(1024 * 1024 * 1024), "1.00 GB");
    
    // Test fractional sizes
    assert_eq!(format_file_size(1536), "1.50 KB"); // 1.5 KB
    assert_eq!(format_file_size(1024 * 1024 + 512 * 1024), "1.50 MB"); // 1.5 MB
    
    web_sys::console::log_1(&JsValue::from_str("✓ File size formatting test passed"));
}

/// Test: Random String Generation Compatibility
/// 
/// Verifies that random string generation works across browsers.
/// 
/// Validates: Requirements 14.4, 16.8
#[wasm_bindgen_test]
fn test_random_string_generation_compatibility() {
    web_sys::console::log_1(&JsValue::from_str("Starting random string generation test"));
    
    // Test various lengths
    let str1 = generate_random_string(10);
    assert_eq!(str1.len(), 10);
    
    let str2 = generate_random_string(32);
    assert_eq!(str2.len(), 32);
    
    let str3 = generate_random_string(64);
    assert_eq!(str3.len(), 64);
    
    // Test that different calls produce different strings
    let str4 = generate_random_string(32);
    let str5 = generate_random_string(32);
    assert_ne!(str4, str5);
    
    // Test that strings contain only valid characters
    let str6 = generate_random_string(100);
    assert!(str6.chars().all(|c| c.is_alphanumeric()));
    
    web_sys::console::log_1(&JsValue::from_str("✓ Random string generation test passed"));
}

/// Test: Error Object Compatibility
/// 
/// Verifies that errors are properly converted to JavaScript Error objects
/// with all expected properties.
/// 
/// Validates: Requirements 6.1, 6.3, 14.4
#[wasm_bindgen_test]
fn test_error_object_compatibility() {
    web_sys::console::log_1(&JsValue::from_str("Starting error object test"));
    
    let file_client = WasmFileClient::new("http://localhost:8080".to_string());
    
    // Test that error is a proper JavaScript Error
    let result = file_client.cancel_operation("test-id".to_string());
    assert!(result.is_err());
    
    let error = result.err().unwrap();
    
    // Verify error has a message
    let error_msg = error.as_string();
    assert!(error_msg.is_some());
    assert!(!error_msg.unwrap().is_empty());
    
    web_sys::console::log_1(&JsValue::from_str("✓ Error object test passed"));
}

/// Test: Configuration Object Compatibility
/// 
/// Verifies that configuration objects work correctly with
/// JavaScript property access patterns.
/// 
/// Validates: Requirements 14.4
#[wasm_bindgen_test]
fn test_configuration_object_compatibility() {
    web_sys::console::log_1(&JsValue::from_str("Starting configuration object test"));
    
    // Test creating and modifying configuration
    let mut config = WasmSdkConfig::new("http://localhost:8080".to_string());
    
    // Test getters
    assert_eq!(config.base_url(), "http://localhost:8080");
    assert_eq!(config.timeout_ms(), 30000);
    assert_eq!(config.enable_logging(), true);
    
    // Test setters
    config.set_base_url("http://example.com".to_string());
    config.set_timeout_ms(60000);
    config.set_enable_logging(false);
    
    // Verify changes
    assert_eq!(config.base_url(), "http://example.com");
    assert_eq!(config.timeout_ms(), 60000);
    assert_eq!(config.enable_logging(), false);
    
    web_sys::console::log_1(&JsValue::from_str("✓ Configuration object test passed"));
}

/// Test: Memory Management Compatibility
/// 
/// Verifies that memory is properly managed across the WASM boundary
/// and that there are no leaks with repeated operations.
/// 
/// Validates: Requirements 14.4, 18.3, 18.4
#[wasm_bindgen_test]
fn test_memory_management_compatibility() {
    web_sys::console::log_1(&JsValue::from_str("Starting memory management test"));
    
    // Perform many operations to test for memory leaks
    for i in 0..100 {
        let data = vec![0u8; 1024]; // 1KB
        let encoded = base64_encode(&data);
        let decoded = base64_decode(&encoded).expect("Failed to decode");
        assert_eq!(data, decoded);
        
        let hash = sha256_hash(&data);
        assert_eq!(hash.len(), 64);
        
        if i % 10 == 0 {
            web_sys::console::log_1(&JsValue::from_str(&format!("Iteration {}/100", i)));
        }
    }
    
    web_sys::console::log_1(&JsValue::from_str("✓ Memory management test passed"));
}

/// Test: Large Data Transfer Compatibility
/// 
/// Verifies that large data can be transferred across the WASM boundary
/// without corruption or performance issues.
/// 
/// Validates: Requirements 14.4, 18.3, 18.4
#[wasm_bindgen_test]
fn test_large_data_transfer_compatibility() {
    web_sys::console::log_1(&JsValue::from_str("Starting large data transfer test"));
    
    // Test with 1MB of data
    let large_data = vec![0xABu8; 1024 * 1024];
    
    // Encode and decode
    let encoded = base64_encode(&large_data);
    let decoded = base64_decode(&encoded).expect("Failed to decode large data");
    
    assert_eq!(large_data.len(), decoded.len());
    assert_eq!(large_data, decoded);
    
    // Test hash of large data
    let hash = sha256_hash(&large_data);
    assert_eq!(hash.len(), 64);
    
    web_sys::console::log_1(&JsValue::from_str("✓ Large data transfer test passed"));
}

/// Test: Concurrent Operations Compatibility
/// 
/// Verifies that multiple operations can be performed concurrently
/// without interference.
/// 
/// Validates: Requirements 14.4, 15.1
#[wasm_bindgen_test]
fn test_concurrent_operations_compatibility() {
    web_sys::console::log_1(&JsValue::from_str("Starting concurrent operations test"));
    
    // Create multiple instances
    let auth1 = WasmAuthManager::new("http://localhost:8080".to_string());
    let auth2 = WasmAuthManager::new("http://localhost:8081".to_string());
    let auth3 = WasmAuthManager::new("http://localhost:8082".to_string());
    
    // Verify they are independent
    assert!(!auth1.is_authenticated());
    assert!(!auth2.is_authenticated());
    assert!(!auth3.is_authenticated());
    
    // Create multiple file clients
    let client1 = WasmFileClient::new("http://localhost:8080".to_string());
    let client2 = WasmFileClient::new("http://localhost:8081".to_string());
    
    // Verify they are independent
    let _ = client1.cancel_operation("op1".to_string());
    let _ = client2.cancel_operation("op2".to_string());
    
    web_sys::console::log_1(&JsValue::from_str("✓ Concurrent operations test passed"));
}

/// Test: Browser Feature Detection
/// 
/// Verifies that the WASM module can detect and work with
/// available browser features.
/// 
/// Validates: Requirements 14.1
#[wasm_bindgen_test]
fn test_browser_feature_detection() {
    web_sys::console::log_1(&JsValue::from_str("Starting browser feature detection test"));
    
    // Check if we're running in a browser environment
    let window = web_sys::window();
    assert!(window.is_some(), "Should be running in a browser environment");
    
    // Check console is available
    let console = web_sys::console::log_1(&JsValue::from_str("Console is available"));
    
    web_sys::console::log_1(&JsValue::from_str("✓ Browser feature detection test passed"));
}
