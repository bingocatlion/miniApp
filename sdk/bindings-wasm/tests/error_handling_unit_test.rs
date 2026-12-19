//! Unit tests for WASM error handling
//!
//! Tests verify that error conversion from SdkError to JsValue:
//! - Preserves error messages (Requirement 6.3)
//! - Sets correct error type properties (Requirement 6.1)
//! - Maps all error variants correctly

use js_sys;
use mp_sdk_core::errors::SdkError;
use mp_sdk_wasm::sdk_error_to_js_value;
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

/// Helper function to extract error properties from JsValue
fn get_error_property(error: &JsValue, property: &str) -> Option<String> {
    let obj = js_sys::Object::from(error.clone());
    js_sys::Reflect::get(&obj, &JsValue::from_str(property))
        .ok()
        .and_then(|v| v.as_string())
}

/// Helper function to extract numeric error property
fn get_error_code(error: &JsValue, property: &str) -> Option<i32> {
    let obj = js_sys::Object::from(error.clone());
    js_sys::Reflect::get(&obj, &JsValue::from_str(property))
        .ok()
        .and_then(|v| v.as_f64())
        .map(|f| f as i32)
}

/// The legacy JS Error wrapper carries the canonical record for a real platform rejection.
#[wasm_bindgen_test]
fn test_platform_rejection_keeps_details_on_a_js_error() {
    use wasm_bindgen::JsCast;

    let error = SdkError::from(Box::new(mp_sdk_core::PlatformError {
        code: 3902,
        error_key: "fixture.approval_pending".into(),
        message: "Approval has been submitted".into(),
        request_id: Some("fixture-legacy-js-request".into()),
        details: Some(serde_json::json!({"approval_id":"fixture-approval"})),
        retryable: false,
        retry_class: mp_sdk_core::RetryClass::R4,
    }));
    let value = sdk_error_to_js_value(error);
    assert!(value.is_instance_of::<js_sys::Error>());
    assert_eq!(get_error_code(&value, "code"), Some(3902));
    assert_eq!(get_error_code(&value, "apiCode"), Some(3902));
    assert_eq!(
        get_error_property(&value, "error_key").as_deref(),
        Some("fixture.approval_pending")
    );
    assert_eq!(
        get_error_property(&value, "request_id").as_deref(),
        Some("fixture-legacy-js-request")
    );
    assert_eq!(
        get_error_property(&value, "retry_class").as_deref(),
        Some("R4")
    );
    assert_eq!(
        get_error_property(&value, "message").as_deref(),
        Some("Approval has been submitted")
    );
    let details = js_sys::Reflect::get(&value, &"details".into()).unwrap();
    assert_eq!(
        get_error_property(&details, "approval_id").as_deref(),
        Some("fixture-approval")
    );
}

#[wasm_bindgen_test]
fn test_network_error_conversion() {
    // Test that Network errors are correctly converted
    let sdk_error = SdkError::network("Connection timeout");
    let js_error = sdk_error_to_js_value(sdk_error);

    // Verify error type is set correctly
    let error_type = get_error_property(&js_error, "type");
    assert_eq!(error_type, Some("NetworkError".to_string()));

    // Verify error name is set
    let error_name = get_error_property(&js_error, "name");
    assert_eq!(error_name, Some("NetworkError".to_string()));

    // Verify message is preserved
    let message = get_error_property(&js_error, "message");
    assert!(message.is_some());
    assert!(message.unwrap().contains("Connection timeout"));

    // Verify error code is set
    let code = get_error_code(&js_error, "code");
    assert_eq!(code, Some(1000));
}

#[wasm_bindgen_test]
fn test_authentication_error_conversion() {
    // Test that Auth errors are correctly converted
    let sdk_error = SdkError::auth("Invalid token");
    let js_error = sdk_error_to_js_value(sdk_error);

    // Verify error type
    let error_type = get_error_property(&js_error, "type");
    assert_eq!(error_type, Some("AuthenticationError".to_string()));

    // Verify message is preserved
    let message = get_error_property(&js_error, "message");
    assert!(message.is_some());
    assert!(message.unwrap().contains("Invalid token"));

    // Verify error code
    let code = get_error_code(&js_error, "code");
    assert_eq!(code, Some(2000));
}

#[wasm_bindgen_test]
fn test_file_operation_error_conversion() {
    // Test that FileOperationError is correctly converted
    let sdk_error = SdkError::file_operation("File not found");
    let js_error = sdk_error_to_js_value(sdk_error);

    // Verify error type
    let error_type = get_error_property(&js_error, "type");
    assert_eq!(error_type, Some("FileOperationError".to_string()));

    // Verify message is preserved
    let message = get_error_property(&js_error, "message");
    assert!(message.is_some());
    assert!(message.unwrap().contains("File not found"));

    // Verify error code
    let code = get_error_code(&js_error, "code");
    assert_eq!(code, Some(3000));
}

#[wasm_bindgen_test]
fn test_invalid_input_error_conversion() {
    // Test that InvalidInput errors are correctly converted
    let sdk_error = SdkError::invalid_input("Invalid parameter format");
    let js_error = sdk_error_to_js_value(sdk_error);

    // Verify error type
    let error_type = get_error_property(&js_error, "type");
    assert_eq!(error_type, Some("InvalidInput".to_string()));

    // Verify message is preserved
    let message = get_error_property(&js_error, "message");
    assert!(message.is_some());
    assert!(message.unwrap().contains("Invalid parameter format"));

    // Verify error code
    let code = get_error_code(&js_error, "code");
    assert_eq!(code, Some(4000));
}

#[wasm_bindgen_test]
fn test_operation_cancelled_error_conversion() {
    // Test that OperationCancelled errors are correctly converted
    let sdk_error = SdkError::operation_cancelled();
    let js_error = sdk_error_to_js_value(sdk_error);

    // Verify error type
    let error_type = get_error_property(&js_error, "type");
    assert_eq!(error_type, Some("OperationCancelled".to_string()));

    // Verify message is preserved
    let message = get_error_property(&js_error, "message");
    assert!(message.is_some());
    assert!(message.unwrap().contains("Operation cancelled"));

    // Verify error code
    let code = get_error_code(&js_error, "code");
    assert_eq!(code, Some(5000));
}

#[wasm_bindgen_test]
fn test_api_error_conversion() {
    // Test that API errors preserve both general and API-specific codes
    let sdk_error = SdkError::api(404, "Resource not found".to_string());
    let js_error = sdk_error_to_js_value(sdk_error);

    // Verify error type
    let error_type = get_error_property(&js_error, "type");
    assert_eq!(error_type, Some("Unknown".to_string()));

    // Verify message is preserved
    let message = get_error_property(&js_error, "message");
    assert!(message.is_some());
    assert!(message.unwrap().contains("Resource not found"));

    // Verify general error code matches API code
    let code = get_error_code(&js_error, "code");
    assert_eq!(code, Some(404));

    // Verify API-specific code is also set
    let api_code = get_error_code(&js_error, "apiCode");
    assert_eq!(api_code, Some(404));
}

#[wasm_bindgen_test]
fn test_unknown_error_conversion() {
    // Test that Unknown errors are correctly converted
    let sdk_error = SdkError::unknown("Unexpected error occurred");
    let js_error = sdk_error_to_js_value(sdk_error);

    // Verify error type
    let error_type = get_error_property(&js_error, "type");
    assert_eq!(error_type, Some("Unknown".to_string()));

    // Verify message is preserved
    let message = get_error_property(&js_error, "message");
    assert!(message.is_some());
    assert!(message.unwrap().contains("Unexpected error occurred"));

    // Verify error code
    let code = get_error_code(&js_error, "code");
    assert_eq!(code, Some(9999));
}

#[wasm_bindgen_test]
fn test_connection_error_maps_to_network() {
    // Test that ConnectionError maps to NetworkError type
    let sdk_error = SdkError::ConnectionError("Connection refused".to_string());
    let js_error = sdk_error_to_js_value(sdk_error);

    // Should map to NetworkError type
    let error_type = get_error_property(&js_error, "type");
    assert_eq!(error_type, Some("NetworkError".to_string()));

    // Message should be preserved
    let message = get_error_property(&js_error, "message");
    assert!(message.is_some());
    assert!(message.unwrap().contains("Connection refused"));
}

#[wasm_bindgen_test]
fn test_io_error_maps_to_file_operation() {
    // Test that IO errors map to FileOperationError type
    let sdk_error = SdkError::Io("Permission denied".to_string());
    let js_error = sdk_error_to_js_value(sdk_error);

    // Should map to FileOperationError type
    let error_type = get_error_property(&js_error, "type");
    assert_eq!(error_type, Some("FileOperationError".to_string()));

    // Message should be preserved
    let message = get_error_property(&js_error, "message");
    assert!(message.is_some());
    assert!(message.unwrap().contains("Permission denied"));
}

#[wasm_bindgen_test]
fn test_validation_error_maps_to_invalid_input() {
    // Test that Validation errors map to InvalidInput type
    let sdk_error = SdkError::Validation("Email format invalid".to_string());
    let js_error = sdk_error_to_js_value(sdk_error);

    // Should map to InvalidInput type
    let error_type = get_error_property(&js_error, "type");
    assert_eq!(error_type, Some("InvalidInput".to_string()));

    // Message should be preserved
    let message = get_error_property(&js_error, "message");
    assert!(message.is_some());
    assert!(message.unwrap().contains("Email format invalid"));
}

#[wasm_bindgen_test]
fn test_error_message_preservation() {
    // Test that complex error messages are fully preserved
    let complex_message = "Network error: Failed to connect to server at https://api.example.com:8080 - Connection timeout after 30 seconds";
    let sdk_error = SdkError::network(complex_message);
    let js_error = sdk_error_to_js_value(sdk_error);

    // Full message should be preserved
    let message = get_error_property(&js_error, "message");
    assert!(message.is_some());
    let msg = message.unwrap();
    assert!(msg.contains("Network error"));
    assert!(msg.contains("https://api.example.com:8080"));
    assert!(msg.contains("Connection timeout"));
    assert!(msg.contains("30 seconds"));
}

#[wasm_bindgen_test]
fn test_error_is_instanceof_error() {
    // Test that converted errors are instances of JavaScript Error
    let sdk_error = SdkError::network("Test error");
    let js_error = sdk_error_to_js_value(sdk_error);

    // Should be an instance of Error
    assert!(js_error.is_object());

    // Should have Error prototype
    let is_error = js_sys::Reflect::has(
        &js_sys::Object::from(js_error.clone()),
        &JsValue::from_str("message"),
    )
    .unwrap();
    assert!(is_error);
}
