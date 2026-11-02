#![cfg(not(target_arch = "wasm32"))]

//! 核心库集成测试（兼容当前 SDK API）

use mp_sdk_core::{utils, SdkConfig, SdkError};

#[test]
fn test_sdk_config_validation() {
    let config = SdkConfig::new("http://localhost:8080").with_app_id(1001);
    assert_eq!(config.app_id, 1001);
    assert!(config.validate().is_ok());
}

#[test]
fn test_utility_functions() {
    // Base64
    let data = b"Hello, SDK!";
    let encoded = utils::base64_encode(data);
    let decoded = utils::base64_decode(&encoded).unwrap();
    assert_eq!(data.to_vec(), decoded);

    // SHA256
    let hash = utils::sha256_hash_hex(b"test");
    assert_eq!(hash.len(), 64);

    // 文件大小格式化
    assert_eq!(utils::format_file_size(1024), "1.00 KB");
    assert_eq!(utils::format_file_size(1048576), "1.00 MB");
}

#[test]
fn test_error_handling() {
    let err = SdkError::network("Connection refused");
    assert_eq!(err.error_code(), 1000);

    let err = SdkError::auth("Invalid token");
    assert_eq!(err.error_code(), 2000);

    let err = SdkError::api(403, "Forbidden".to_string());
    assert_eq!(err.error_code(), 403);
}
