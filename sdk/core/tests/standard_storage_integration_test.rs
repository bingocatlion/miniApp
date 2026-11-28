#![cfg(not(target_arch = "wasm32"))]

//! SDK 标准存储模式集成测试 (Proxy S3 & Local)
//!
//! 测试 SDK 在标准模式（数据经过后端）下的上传下载功能
//! 适用于 storage_mode = "local" 和 "proxy_s3"
//!
//! 运行测试前需要启动对应配置的 backend 服务。

use mp_sdk_core::file_client::{FileClient, MultipartUploader};
use mp_sdk_core::file_models::*;
use mp_sdk_core::*;
use std::time::{SystemTime, UNIX_EPOCH};

// ============================================================================
// 测试配置与辅助函数
// ============================================================================

const BASE_URL: &str = "http://127.0.0.1:8080";
const PUBLIC_BUCKET: &str = "public";
const PRIVATE_BUCKET: &str = "private";
const TEST_USERNAME: &str = "testuser2";
const TEST_PASSWORD: &str = "test123";

/// 登录获取 token
async fn login() -> Result<String> {
    use mp_sdk_core::api_client::SimpleHttpClient;
    use serde::{Deserialize, Serialize};

    #[derive(Serialize)]
    struct LoginRequest {
        username: String,
        password: String,
    }

    #[derive(Deserialize)]
    struct ApiResponse<T> {
        #[allow(dead_code)]
        code: i32,
        #[allow(dead_code)]
        message: String,
        data: Option<T>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct LoginResponse {
        access_token: String,
    }

    let client = SimpleHttpClient::new();
    let url = format!("{}/api/v1/auth/login", BASE_URL);
    let request = LoginRequest {
        username: TEST_USERNAME.to_string(),
        password: TEST_PASSWORD.to_string(),
    };

    let response = client.post_json(&url, &request).await?;
    let body = String::from_utf8(response.body)
        .map_err(|e| SdkError::Parse(format!("响应编码错误: {}", e)))?;

    let result: ApiResponse<LoginResponse> =
        serde_json::from_str(&body).map_err(|e| SdkError::Parse(format!("解析响应失败: {}", e)))?;

    result
        .data
        .map(|d| d.access_token)
        .ok_or_else(|| SdkError::Api {
            code: -1,
            message: "登录响应数据为空".to_string(),
        })
}

/// 生成测试数据
fn generate_test_data(size: usize) -> Vec<u8> {
    (0..size).map(|i| (i % 256) as u8).collect()
}

/// 生成随机文件名
fn generate_filename(prefix: &str) -> String {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis();
    format!("{}_{}.bin", prefix, timestamp)
}

// ============================================================================
// 单文件上传测试
// ============================================================================

#[cfg(test)]
mod standard_single_upload {
    use super::*;

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t1_single_upload_encrypted() {
        let token = login().await.expect("Login failed");
        let client = FileClient::with_auth(BASE_URL.to_string(), token);

        let data = generate_test_data(1024 * 100); // 100KB
        let filename = generate_filename("single_enc");
        let key = generate_test_data(32); // 32 bytes key

        println!("T1: Single File Encrypted Upload");
        println!("  Filename: {}", filename);

        // 1. Upload
        let upload_res = client
            .upload(
                &data,
                &filename,
                PRIVATE_BUCKET,
                EncryptType::AesGcm,
                Some(&key),
            )
            .await
            .expect("Upload failed");

        println!("  ✓ Upload success");
        println!("    File ID: {}", upload_res.file_id);

        // 2. Download
        let download_res = client
            .download_from_bucket(&upload_res.file_id, PRIVATE_BUCKET, Some(&key))
            .await
            .expect("Download failed");

        println!("  ✓ Download success");
        assert_eq!(download_res.data.len(), data.len());
        assert_eq!(download_res.data, data);
        println!("  ✓ Data verification passed");
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t2_single_upload_unencrypted() {
        let token = login().await.expect("Login failed");
        let client = FileClient::with_auth(BASE_URL.to_string(), token);

        let mut data = generate_test_data(1024 * 100); // 100KB
                                                       // Ensure unique data to avoid instant upload (deduplication)
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let bytes = timestamp.to_le_bytes();
        for (i, b) in bytes.iter().enumerate() {
            if i < data.len() {
                data[i] = *b;
            }
        }

        let filename = generate_filename("single_plain");

        println!("T2: Single File Unencrypted Upload");
        println!("  Filename: {}", filename);

        // 1. Upload
        let upload_res = client
            .upload(&data, &filename, PUBLIC_BUCKET, EncryptType::None, None)
            .await
            .expect("Upload failed");

        println!("  ✓ Upload success");
        println!("    File ID: {}", upload_res.file_id);

        // 2. Download
        let download_res = client
            .download_from_bucket(&upload_res.file_id, PUBLIC_BUCKET, None)
            .await
            .expect("Download failed");

        println!("  ✓ Download success");
        assert_eq!(download_res.data.len(), data.len());
        assert_eq!(download_res.data, data);
        println!("  ✓ Data verification passed");
    }
}

// ============================================================================
// 分片上传测试
// ============================================================================

#[cfg(test)]
mod standard_multipart_upload {
    use super::*;

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t3_multipart_upload_encrypted() {
        let token = login().await.expect("Login failed");
        let client = FileClient::with_auth(BASE_URL.to_string(), token.clone());

        // 11MB data
        let total_size = 11 * 1024 * 1024;
        let data = generate_test_data(total_size);
        let filename = generate_filename("multipart_enc");
        let key = generate_test_data(32);
        let key_str = base64::encode(&key);

        println!("T3: Multipart Encrypted Upload");
        println!("  Filename: {}", filename);

        // 1. Initialize
        let mut uploader = MultipartUploader::init_with_auth(
            BASE_URL,
            PRIVATE_BUCKET,
            &filename,
            total_size,
            EncryptType::AesGcm,
            Some(token),
        )
        .await
        .expect("Init failed")
        .with_encryption_key(&key_str);

        // 2. Upload parts
        let chunk_size = uploader.chunk_size();
        let chunks: Vec<_> = data.chunks(chunk_size).collect();

        for (i, chunk) in chunks.iter().enumerate() {
            uploader
                .upload_part((i + 1) as i32, chunk)
                .await
                .expect("Upload part failed");
        }

        // 3. Complete
        let complete_res = uploader.complete().await.expect("Complete failed");
        println!("  ✓ Upload completed");

        // 4. Download
        let download_res = client
            .download_from_bucket(&complete_res.file_id, PRIVATE_BUCKET, Some(&key))
            .await
            .expect("Download failed");

        assert_eq!(download_res.data.len(), total_size);
        assert_eq!(download_res.data, data);
        println!("  ✓ Data verification passed");
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t4_multipart_upload_unencrypted() {
        let token = login().await.expect("Login failed");
        let client = FileClient::with_auth(BASE_URL.to_string(), token.clone());

        let total_size = 6 * 1024 * 1024;
        let data = generate_test_data(total_size);
        let filename = generate_filename("multipart_plain");

        println!("T4: Multipart Unencrypted Upload");
        println!("  Filename: {}", filename);

        // 1. Initialize
        let mut uploader = MultipartUploader::init_with_auth(
            BASE_URL,
            PUBLIC_BUCKET,
            &filename,
            total_size,
            EncryptType::None,
            Some(token),
        )
        .await
        .expect("Init failed");

        // 2. Upload parts
        let chunk_size = uploader.chunk_size();
        let chunks: Vec<_> = data.chunks(chunk_size).collect();

        for (i, chunk) in chunks.iter().enumerate() {
            uploader
                .upload_part((i + 1) as i32, chunk)
                .await
                .expect("Upload part failed");
        }

        // 3. Complete
        let complete_res = uploader.complete().await.expect("Complete failed");
        println!("  ✓ Upload completed");

        // 4. Download
        let download_res = client
            .download(&complete_res.file_id, None)
            .await
            .expect("Download failed");

        assert_eq!(download_res.data.len(), total_size);
        assert_eq!(download_res.data, data);
        println!("  ✓ Data verification passed");
    }
}
