#![cfg(not(target_arch = "wasm32"))]

//! SDK DirectS3 模式集成测试
//!
//! 测试 SDK 在 DirectS3 模式下的上传下载功能
//!
//! 运行测试前需要：
//! 1. 启动 backend 服务 (DirectS3 模式)：
//!    cp backend/config/direct_s3.toml backend/config/local.toml
//!    cd backend && cargo run
//! 2. 确保 MinIO 服务运行并初始化：
//!    ./backend/scripts/init-minio.sh
//! 3. 确保已创建测试用户 testuser2 / test123
//!
//! 运行测试:
//! ```bash
//! cargo test --test direct_s3_integration_test -- --nocapture --test-threads=1
//! ```

use mp_sdk_core::crypto::calculate_md5;
use mp_sdk_core::file_client::{DirectS3MultipartUploader, FileClient};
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

/// 创建已登录的 FileClient
async fn create_authed_client() -> FileClient {
    let mut client = FileClient::new(BASE_URL.to_string());
    let token = login().await.expect("登录失败");
    client.set_auth_token(token);
    client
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
// DirectS3 基础测试
// ============================================================================

#[cfg(test)]
mod direct_s3_basic {
    use super::*;

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t1_upload_download_public() {
        let client = create_authed_client().await;
        let data = generate_test_data(1024 * 10); // 10KB
        let filename = generate_filename("public_test");
        let md5 = calculate_md5(&data);

        println!("T1: Public Bucket Direct Upload/Download");
        println!("  Filename: {}", filename);

        // 1. Direct Upload
        let upload_res = client
            .upload_direct(
                &data,
                &filename,
                PUBLIC_BUCKET,
                &md5,
                EncryptType::None,
                None,
            )
            .await
            .expect("Direct upload failed");

        println!("  ✓ Upload success");
        println!("    File ID: {}", upload_res.file_id);

        // 2. Direct Download
        let download_res = client
            .download_direct(&upload_res.file_id, PUBLIC_BUCKET, None)
            .await
            .expect("Direct download failed");

        println!("  ✓ Download success");
        assert_eq!(download_res.data.len(), data.len());
        assert_eq!(download_res.data, data);
        println!("  ✓ Data verification passed");
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t2_upload_download_private() {
        let client = create_authed_client().await;
        let data = generate_test_data(1024 * 10); // 10KB
        let filename = generate_filename("private_test");
        let md5 = calculate_md5(&data);

        println!("T2: Private Bucket Direct Upload/Download");
        println!("  Filename: {}", filename);

        // 1. Direct Upload
        let upload_res = client
            .upload_direct(
                &data,
                &filename,
                PRIVATE_BUCKET,
                &md5,
                EncryptType::None,
                None,
            )
            .await
            .expect("Direct upload failed");

        println!("  ✓ Upload success");
        println!("    File ID: {}", upload_res.file_id);

        // 2. Direct Download
        let download_res = client
            .download_direct(&upload_res.file_id, PRIVATE_BUCKET, None)
            .await
            .expect("Direct download failed");

        println!("  ✓ Download success");
        assert_eq!(download_res.data.len(), data.len());
        assert_eq!(download_res.data, data);
        println!("  ✓ Data verification passed");
    }
}

// ============================================================================
// DirectS3 分片上传测试
// ============================================================================

#[cfg(test)]
mod direct_s3_multipart {
    use super::*;

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t3_multipart_upload_public() {
        let token = login().await.expect("Login failed");
        let client = FileClient::with_auth(BASE_URL.to_string(), token.clone());

        // 6MB data (min part size is usually 5MB for S3, but MinIO might be flexible, let's use 6MB to be safe and split into 2 parts if possible, or just test the flow)
        // Actually, standard S3 requires 5MB minimum for parts except the last one.
        // Let's generate 11MB data -> 3 parts: 5MB, 5MB, 1MB
        let total_size = 11 * 1024 * 1024;
        let data = generate_test_data(total_size);
        let filename = generate_filename("multipart_public");

        println!("T3: Public Bucket Multipart Upload");
        println!("  Filename: {}", filename);
        println!("  Size: {} bytes", total_size);

        // 1. Initialize
        let mut uploader = DirectS3MultipartUploader::init(
            BASE_URL,
            PUBLIC_BUCKET,
            &filename,
            total_size,
            EncryptType::None,
            Some(token),
        )
        .await
        .expect("Failed to create multipart uploader");

        println!("  ✓ Uploader initialized");
        println!("    Upload ID: {}", uploader.upload_id());

        // 2. Upload parts
        // Part 1: 5MB
        let part1_size = 5 * 1024 * 1024;
        uploader
            .upload_part(1, &data[0..part1_size])
            .await
            .expect("Failed to upload part 1");
        println!("  ✓ Part 1 uploaded");

        // Part 2: 5MB
        let part2_size = 5 * 1024 * 1024;
        uploader
            .upload_part(2, &data[part1_size..part1_size + part2_size])
            .await
            .expect("Failed to upload part 2");
        println!("  ✓ Part 2 uploaded");

        // Part 3: 1MB (Remaining)
        uploader
            .upload_part(3, &data[part1_size + part2_size..])
            .await
            .expect("Failed to upload part 3");
        println!("  ✓ Part 3 uploaded");

        // 3. Complete
        let complete_res = uploader
            .complete()
            .await
            .expect("Failed to complete multipart upload");

        println!("  ✓ Upload completed");
        println!("    File ID: {}", complete_res.file_id);

        // 4. Verify download
        let download_res = client
            .download_direct(&complete_res.file_id, PUBLIC_BUCKET, None)
            .await
            .expect("Download failed");

        assert_eq!(download_res.data.len(), total_size);
        // Checking full data might be slow, check MD5 or first/last bytes
        assert_eq!(&download_res.data[0..100], &data[0..100]);
        assert_eq!(
            &download_res.data[total_size - 100..],
            &data[total_size - 100..]
        );
        println!("  ✓ Data verification passed");
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t4_multipart_upload_encrypted() {
        let token = login().await.expect("Login failed");
        let client = FileClient::with_auth(BASE_URL.to_string(), token.clone());

        // 11MB data
        let total_size = 11 * 1024 * 1024;
        let data = generate_test_data(total_size);
        let filename = generate_filename("multipart_encrypted");

        // Generate a random key (32 bytes for AES-256)
        let key = generate_test_data(32);
        let key_base64 = base64::encode(&key);

        println!("T4: Private Bucket Multipart Encrypted Upload");
        println!("  Filename: {}", filename);
        println!("  Size: {} bytes", total_size);

        // 1. Initialize with Encryption
        let mut uploader = DirectS3MultipartUploader::init_with_options(
            BASE_URL,
            PRIVATE_BUCKET,
            &filename,
            total_size,
            EncryptType::AesGcm,
            None,
            Some(key_base64.clone()),
            Some(token),
        )
        .await
        .expect("Failed to create multipart uploader");

        println!("  ✓ Uploader initialized");

        // 2. Upload parts
        let part1_size = 5 * 1024 * 1024;
        uploader
            .upload_part(1, &data[0..part1_size])
            .await
            .expect("Failed to upload part 1");
        println!("  ✓ Part 1 uploaded");

        let part2_size = 5 * 1024 * 1024;
        uploader
            .upload_part(2, &data[part1_size..part1_size + part2_size])
            .await
            .expect("Failed to upload part 2");
        println!("  ✓ Part 2 uploaded");

        uploader
            .upload_part(3, &data[part1_size + part2_size..])
            .await
            .expect("Failed to upload part 3");
        println!("  ✓ Part 3 uploaded");

        // 3. Complete
        let complete_res = uploader
            .complete()
            .await
            .expect("Failed to complete multipart upload");

        println!("  ✓ Upload completed");
        println!("    File ID: {}", complete_res.file_id);

        // 4. Verify download (Decryption happens automatically in SDK)
        let download_res = client
            .download_direct(&complete_res.file_id, PRIVATE_BUCKET, Some(&key))
            .await
            .expect("Download failed");

        assert_eq!(download_res.data.len(), total_size);
        assert_eq!(&download_res.data[0..100], &data[0..100]);
        assert_eq!(
            &download_res.data[total_size - 100..],
            &data[total_size - 100..]
        );
        println!("  ✓ Data verification passed");
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t5_multipart_upload_unencrypted_private() {
        let token = login().await.expect("Login failed");
        let client = FileClient::with_auth(BASE_URL.to_string(), token.clone());

        let total_size = 6 * 1024 * 1024; // 6MB
        let data = generate_test_data(total_size);
        let filename = generate_filename("multipart_private_plain");

        println!("T5: Private Bucket Multipart Unencrypted Upload");
        println!("  Filename: {}", filename);

        // 1. Initialize
        let mut uploader = DirectS3MultipartUploader::init(
            BASE_URL,
            PRIVATE_BUCKET,
            &filename,
            total_size,
            EncryptType::None,
            Some(token),
        )
        .await
        .expect("Failed to create multipart uploader");

        // 2. Upload parts
        let part1_size = 5 * 1024 * 1024;
        uploader
            .upload_part(1, &data[0..part1_size])
            .await
            .expect("Part 1 failed");
        uploader
            .upload_part(2, &data[part1_size..])
            .await
            .expect("Part 2 failed");

        // 3. Complete
        let complete_res = uploader.complete().await.expect("Complete failed");

        // 4. Download
        let download_res = client
            .download_direct(&complete_res.file_id, PRIVATE_BUCKET, None)
            .await
            .expect("Download failed");

        assert_eq!(download_res.data.len(), total_size);
        assert_eq!(download_res.data, data);
        println!("  ✓ Data verification passed");
    }
}
