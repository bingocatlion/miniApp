#![cfg(not(target_arch = "wasm32"))]

//! SDK 文件系统集成测试
//!
//! 测试 SDK 与 Backend 文件上传下载功能的集成
//!
//! 运行测试前需要：
//! 1. 启动 backend 服务：cd backend && cargo run
//! 2. 确保服务运行在 http://127.0.0.1:8080
//! 3. 确保已创建测试用户 testuser2 / test123
//!
//! 运行测试:
//! ```bash
//! cargo test --test file_integration_test -- --nocapture --test-threads=1
//! ```

use mp_sdk_core::file_client::FileClient;
use mp_sdk_core::file_models::*;
use mp_sdk_core::*;

// ============================================================================
// 测试配置与辅助函数
// ============================================================================

const BASE_URL: &str = "http://127.0.0.1:8080";
const TEST_BUCKET: &str = "public";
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

/// 生成唯一测试数据 - 避免秒传
fn generate_unique_data(size: usize, prefix: &str) -> Vec<u8> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let header = format!("{}_{}_", prefix, timestamp);
    let header_bytes = header.as_bytes();

    if size <= header_bytes.len() {
        header_bytes[..size].to_vec()
    } else {
        let mut data = header_bytes.to_vec();
        data.extend((data.len()..size).map(|i| (i % 256) as u8));
        data
    }
}

/// 生成随机文件名
fn generate_filename() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis();
    format!("test_file_{}.bin", timestamp)
}

// ============================================================================
// T1: 基础上传下载测试 (不加密)
// ============================================================================

#[cfg(test)]
mod basic_upload_download {
    use super::*;

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t1_1_upload_small_file_no_encryption() {
        let client = create_authed_client().await;

        // 准备测试数据
        let data = b"Hello, World! This is a small test file.";
        let filename = generate_filename();

        println!("T1-1: 上传小文件 (无加密)");
        println!("  文件名: {}", filename);
        println!("  数据大小: {} bytes", data.len());

        // 上传文件（不加密）
        let result = client
            .upload(data, &filename, TEST_BUCKET, EncryptType::None, None)
            .await;

        assert!(result.is_ok(), "上传失败: {:?}", result.err());
        let upload_response = result.unwrap();

        println!("  ✓ 上传成功");
        println!("    文件ID: {}", upload_response.file_id);
        println!("    MD5: {}", upload_response.md5);

        // 验证返回值
        assert!(!upload_response.file_id.is_empty());
        assert_eq!(upload_response.file_size, data.len() as i64);
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t1_2_download_uploaded_file() {
        let client = create_authed_client().await;

        // 先上传文件
        let original_data = b"Test data for download verification";
        let filename = generate_filename();

        println!("T1-2: 下载已上传文件");

        let upload_result = client
            .upload(
                original_data,
                &filename,
                TEST_BUCKET,
                EncryptType::None,
                None,
            )
            .await
            .expect("上传失败");

        let file_id = upload_result.file_id;
        println!("  文件ID: {}", file_id);

        // 下载文件（无需解密密钥）
        let download_result = client.download(&file_id, None).await;

        assert!(
            download_result.is_ok(),
            "下载失败: {:?}",
            download_result.err()
        );
        let downloaded = download_result.unwrap();

        println!("  ✓ 下载成功");
        println!("    下载大小: {} bytes", downloaded.data.len());

        // 验证数据一致性
        assert_eq!(downloaded.data, original_data, "下载数据与原始数据不一致");
        println!("  ✓ 数据完整性验证通过");
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t1_3_upload_medium_file() {
        let client = create_authed_client().await;

        // 生成 100KB 测试数据
        let data = generate_test_data(100 * 1024);
        let filename = generate_filename();

        println!("T1-3: 上传中等文件 (100KB)");
        println!("  文件名: {}", filename);

        let result = client
            .upload(&data, &filename, TEST_BUCKET, EncryptType::None, None)
            .await;

        assert!(result.is_ok(), "上传失败: {:?}", result.err());
        let upload_response = result.unwrap();

        println!("  ✓ 上传成功");
        println!("    文件ID: {}", upload_response.file_id);
        println!("    文件大小: {} bytes", upload_response.file_size);
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t1_4_verify_md5_consistency() {
        let client = create_authed_client().await;

        // 生成测试数据
        let data = generate_test_data(50 * 1024); // 50KB
        let filename = generate_filename();

        // 计算本地 MD5
        use mp_sdk_core::crypto::calculate_md5;
        let local_md5 = calculate_md5(&data);

        println!("T1-4: 验证 MD5 一致性");
        println!("  本地 MD5: {}", local_md5);

        // 上传文件
        let upload_result = client
            .upload(&data, &filename, TEST_BUCKET, EncryptType::None, None)
            .await
            .expect("上传失败");

        println!("  服务端 MD5: {}", upload_result.md5);

        // 验证 MD5 一致
        assert_eq!(upload_result.md5, local_md5, "MD5 不一致");
        println!("  ✓ MD5 验证通过");

        // 下载并再次验证
        let download_result = client
            .download(&upload_result.file_id, None)
            .await
            .expect("下载失败");

        let downloaded_md5 = calculate_md5(&download_result.data);
        assert_eq!(downloaded_md5, local_md5, "下载数据 MD5 不一致");
        println!("  ✓ 下载数据 MD5 验证通过");
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t1_5_test_md5_quick_upload() {
        let client = create_authed_client().await;

        // 准备相同内容的数据
        let data = b"Same content for quick upload test";
        let filename1 = generate_filename();
        let filename2 = format!("{}_copy", filename1);

        use mp_sdk_core::crypto::calculate_md5;
        let md5 = calculate_md5(data);

        println!("T1-5: 测试 MD5 秒传功能");
        println!("  MD5: {}", md5);

        // 第一次上传
        let result1 = client
            .upload(data, &filename1, TEST_BUCKET, EncryptType::None, None)
            .await
            .expect("第一次上传失败");

        println!("  ✓ 第一次上传完成");
        println!("    文件ID: {}", result1.file_id);

        // 检查 MD5 是否已存在
        let check_result = client.check_md5(TEST_BUCKET, &md5).await;
        assert!(check_result.is_ok(), "MD5 检查失败");

        let check_response = check_result.unwrap();
        assert!(check_response.exists, "MD5 应该存在");
        assert_eq!(check_response.file_id, Some(result1.file_id.clone()));

        println!("  ✓ MD5 秒传检查通过");

        // 第二次上传相同内容（应该秒传）
        let result2 = client
            .upload(data, &filename2, TEST_BUCKET, EncryptType::None, None)
            .await
            .expect("第二次上传失败");

        println!("  ✓ 秒传功能正常");
        println!("    文件ID: {}", result2.file_id);
    }
}

// ============================================================================
// T6: 错误处理测试
// ============================================================================

#[cfg(test)]
mod error_handling {
    use super::*;

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t6_2_download_nonexistent_file() {
        let client = create_authed_client().await;

        println!("T6-2: 下载不存在的文件");

        let fake_file_id = "9999999999_nonexistent_0_0_00000000000000000000000000000000";
        let result = client.download(fake_file_id, None).await;

        assert!(result.is_err(), "下载不存在的文件应该失败");
        println!("  ✓ 正确返回错误: {:?}", result.err());
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t6_1_upload_to_invalid_bucket() {
        let client = create_authed_client().await;

        println!("T6-1: 上传到不存在的存储桶");

        let data = b"test data";
        let result = client
            .upload(
                data,
                "test.txt",
                "nonexistent-bucket",
                EncryptType::None,
                None,
            )
            .await;

        // 注意：根据后端实现，可能返回错误或使用 default bucket
        println!("  结果: {:?}", result);
    }
}

// ============================================================================
// T5: Range 下载测试
// ============================================================================

#[cfg(test)]
mod range_download {
    use super::*;

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t5_1_range_download_first_100_bytes() {
        let client = create_authed_client().await;

        // 上传测试文件（使用唯一数据避免秒传）
        let data = generate_unique_data(1024, "range_t5_1"); // 1KB
        let filename = generate_filename();

        println!("T5-1: Range 下载前 100 字节");

        let upload_result = client
            .upload(&data, &filename, TEST_BUCKET, EncryptType::None, None)
            .await
            .expect("上传失败");

        let file_id = upload_result.file_id;
        println!("  文件ID: {}", file_id);

        // Range 下载 0-99
        let range_result = client.download_range(&file_id, 0, 99).await;

        assert!(
            range_result.is_ok(),
            "Range 下载失败: {:?}",
            range_result.err()
        );
        let downloaded = range_result.unwrap();

        println!("  ✓ Range 下载成功");
        println!("    下载大小: {} bytes", downloaded.data.len());

        // 验证数据
        assert_eq!(downloaded.data.len(), 100, "应该下载 100 字节");
        assert_eq!(downloaded.data, &data[0..100], "Range 数据不匹配");
        println!("  ✓ Range 数据验证通过");
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t5_2_range_download_middle_segment() {
        let client = create_authed_client().await;

        // 上传测试文件（使用唯一数据避免秒传）
        let data = generate_unique_data(2048, "range_t5_2"); // 2KB
        let filename = generate_filename();

        println!("T5-2: Range 下载中间段 (1000-1999)");

        let upload_result = client
            .upload(&data, &filename, TEST_BUCKET, EncryptType::None, None)
            .await
            .expect("上传失败");

        let file_id = upload_result.file_id;

        // Range 下载 1000-1999
        let range_result = client.download_range(&file_id, 1000, 1999).await;

        assert!(
            range_result.is_ok(),
            "Range 下载失败: {:?}",
            range_result.err()
        );
        let downloaded = range_result.unwrap();

        println!("  ✓ Range 下载成功");
        println!("    下载大小: {} bytes", downloaded.data.len());

        // 验证数据
        assert_eq!(downloaded.data.len(), 1000, "应该下载 1000 字节");
        assert_eq!(downloaded.data, &data[1000..2000], "Range 数据不匹配");
        println!("  ✓ Range 数据验证通过");
    }
}

// ============================================================================
// 集成测试说明
// ============================================================================

#[test]
fn test_suite_info() {
    println!("\n========================================");
    println!("SDK 文件系统集成测试套件");
    println!("========================================");
    println!("测试范围：");
    println!("  ✓ T1: 基础上传下载 (不加密)");
    println!("  ✓ T5: Range 下载");
    println!("  ✓ T6: 错误处理");
    println!("\n后续测试请运行：");
    println!("  - encryption_integration_test.rs (加密测试)");
    println!("  - multipart_integration_test.rs (分片上传测试)");
    println!("========================================\n");
}
