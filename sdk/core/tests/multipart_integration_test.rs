#![cfg(not(target_arch = "wasm32"))]

//! SDK 分片上传集成测试
//!
//! 测试 SDK 分片上传功能与 Backend 的集成
//!
//! 运行测试前需要：
//! 1. 启动 backend 服务：cd backend && cargo run
//! 2. 确保服务运行在 http://localhost:8080
//! 3. 确保已创建测试用户 testuser2 / test123
//!
//! 运行测试:
//! ```bash
//! cargo test --test multipart_integration_test -- --nocapture --test-threads=1
//! ```

use mp_sdk_core::crypto::*;
use mp_sdk_core::file_client::{FileClient, MultipartUploader, DEFAULT_CHUNK_SIZE};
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
        code: i32,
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

    if result.code == 0 {
        result
            .data
            .map(|d| d.access_token)
            .ok_or_else(|| SdkError::Api {
                code: -1,
                message: "登录响应数据为空".to_string(),
            })
    } else {
        Err(SdkError::Api {
            code: result.code,
            message: result.message,
        })
    }
}

/// 生成测试数据
fn generate_test_data(size: usize) -> Vec<u8> {
    (0..size).map(|i| (i % 256) as u8).collect()
}

/// 生成随机文件名
fn generate_filename() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis();
    format!("multipart_test_{}.bin", timestamp)
}

/// 生成测试密钥
#[allow(dead_code)]
fn generate_test_key() -> Vec<u8> {
    generate_random_bytes(32)
}

// ============================================================================
// T3: 分片上传下载测试 (不加密)
// ============================================================================

#[cfg(test)]
mod basic_multipart_upload {
    use super::*;

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t3_1_init_multipart_upload() {
        println!("T3-1: 初始化分片上传 (15MB 文件)");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let filename = generate_filename();
        let total_size = 15 * 1024 * 1024; // 15MB

        println!("  文件名: {}", filename);
        println!("  总大小: {} bytes", total_size);
        println!("  分片大小: {} bytes (5MB)", DEFAULT_CHUNK_SIZE);

        // 初始化分片上传（带认证）
        let uploader = MultipartUploader::init_with_auth(
            BASE_URL,
            TEST_BUCKET,
            &filename,
            total_size,
            EncryptType::None,
            Some(token),
        )
        .await;

        assert!(uploader.is_ok(), "初始化分片上传失败: {:?}", uploader.err());
        let uploader = uploader.unwrap();

        println!("  ✓ 初始化成功");
        println!("    文件ID: {}", uploader.file_id());
        println!("    上传ID: {}", uploader.upload_id());
        println!("    总分片数: {}", uploader.total_parts());

        // 验证分片数量计算
        assert_eq!(uploader.total_parts(), 3, "15MB 应该分成 3 个分片");
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t3_2_to_t3_5_upload_parts_and_complete() {
        println!("T3-2 ~ T3-5: 分片上传流程");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let filename = generate_filename();

        // 生成测试数据 (12MB = 3 个分片)
        let total_size = 12 * 1024 * 1024;
        let data = generate_test_data(total_size);

        println!("  文件名: {}", filename);
        println!("  总大小: {} bytes (12MB)", total_size);

        // 初始化分片上传（带认证）
        let mut uploader = MultipartUploader::init_with_auth(
            BASE_URL,
            TEST_BUCKET,
            &filename,
            total_size,
            EncryptType::None,
            Some(token),
        )
        .await
        .expect("初始化分片上传失败");

        let file_id = uploader.file_id().to_string();
        println!("  文件ID: {}", file_id);
        println!("  总分片数: {}", uploader.total_parts());

        // 分片上传
        let chunk_size = DEFAULT_CHUNK_SIZE;
        let chunks: Vec<&[u8]> = data.chunks(chunk_size).collect();

        for (i, chunk) in chunks.iter().enumerate() {
            let part_number = (i + 1) as i32;

            println!(
                "  上传分片 {}/{} ({} bytes)",
                part_number,
                uploader.total_parts(),
                chunk.len()
            );

            let part_result = uploader.upload_part(part_number, chunk).await;
            assert!(
                part_result.is_ok(),
                "上传分片 {} 失败: {:?}",
                part_number,
                part_result.err()
            );

            let part_info = part_result.unwrap();
            println!(
                "    ✓ 分片 {} 上传成功, ETag: {}",
                part_info.part_number, part_info.etag
            );
        }

        println!("  已上传分片数: {}", uploader.uploaded_count());
        assert_eq!(uploader.uploaded_count(), 3);

        // 完成分片上传
        println!("  完成分片上传...");
        let complete_result = uploader.complete().await;

        assert!(
            complete_result.is_ok(),
            "完成分片上传失败: {:?}",
            complete_result.err()
        );
        let complete_response = complete_result.unwrap();

        println!("  ✓ 分片上传完成");
        println!("    文件ID: {}", complete_response.file_id);
        println!("    存储路径: {}", complete_response.storage_path);
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t3_6_download_multipart_uploaded_file() {
        println!("T3-6: 下载分片上传的文件");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let client = FileClient::with_auth(BASE_URL.to_string(), token.clone());
        let filename = generate_filename();

        // 生成测试数据 (10MB)
        let total_size = 10 * 1024 * 1024;
        let original_data = generate_test_data(total_size);

        println!("  总大小: {} bytes (10MB)", total_size);

        // 分片上传
        let mut uploader = MultipartUploader::init_with_auth(
            BASE_URL,
            TEST_BUCKET,
            &filename,
            total_size,
            EncryptType::None,
            Some(token),
        )
        .await
        .expect("初始化失败");

        let file_id = uploader.file_id().to_string();

        // 使用 upload_all 上传所有分片
        uploader
            .upload_all(&original_data)
            .await
            .expect("上传所有分片失败");
        let complete_response = uploader.complete().await.expect("完成上传失败");

        println!("  ✓ 分片上传完成");
        println!("    文件ID: {}", complete_response.file_id);

        // 下载并验证
        let download_result = client.download(&file_id, None).await;
        assert!(
            download_result.is_ok(),
            "下载失败: {:?}",
            download_result.err()
        );

        let downloaded = download_result.unwrap();
        println!("  ✓ 下载成功");
        println!("    下载大小: {} bytes", downloaded.data.len());

        // 验证数据完整性
        assert_eq!(downloaded.data.len(), original_data.len(), "下载大小不匹配");
        assert_eq!(downloaded.data, original_data, "下载数据与原始数据不一致");

        // 验证 MD5
        let original_md5 = calculate_md5(&original_data);
        let downloaded_md5 = calculate_md5(&downloaded.data);
        assert_eq!(original_md5, downloaded_md5, "MD5 不匹配");

        println!("  ✓ 数据完整性验证通过");
        println!("    MD5: {}", original_md5);
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t3_7_upload_all_convenience_method() {
        println!("T3-7: upload_all 一键分片上传");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let filename = generate_filename();

        // 生成测试数据 (8MB)
        let total_size = 8 * 1024 * 1024;
        let data = generate_test_data(total_size);

        println!("  总大小: {} bytes (8MB)", total_size);

        // 初始化
        let mut uploader = MultipartUploader::init_with_auth(
            BASE_URL,
            TEST_BUCKET,
            &filename,
            total_size,
            EncryptType::None,
            Some(token),
        )
        .await
        .expect("初始化失败");

        println!("  文件ID: {}", uploader.file_id());
        println!("  预计分片数: {}", uploader.total_parts());

        // 一键上传所有分片
        let upload_result = uploader.upload_all(&data).await;
        assert!(
            upload_result.is_ok(),
            "upload_all 失败: {:?}",
            upload_result.err()
        );

        println!("  ✓ 所有分片上传完成");
        println!("    已上传分片数: {}", uploader.uploaded_count());

        // 完成上传
        let complete_result = uploader.complete().await;
        assert!(
            complete_result.is_ok(),
            "完成上传失败: {:?}",
            complete_result.err()
        );

        println!("  ✓ 分片上传完成");
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t3_8_abort_multipart_upload() {
        println!("T3-8: 取消分片上传");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let filename = generate_filename();
        let total_size = 10 * 1024 * 1024;

        // 初始化分片上传
        let mut uploader = MultipartUploader::init_with_auth(
            BASE_URL,
            TEST_BUCKET,
            &filename,
            total_size,
            EncryptType::None,
            Some(token),
        )
        .await
        .expect("初始化失败");

        let file_id = uploader.file_id().to_string();
        let upload_id = uploader.upload_id().to_string();

        println!("  文件ID: {}", file_id);
        println!("  上传ID: {}", upload_id);

        // 上传一个分片
        let part_data = generate_test_data(DEFAULT_CHUNK_SIZE);
        uploader
            .upload_part(1, &part_data)
            .await
            .expect("上传分片失败");

        println!("  ✓ 上传了 1 个分片");

        // 取消上传
        let abort_result = uploader.abort().await;
        assert!(
            abort_result.is_ok(),
            "取消上传失败: {:?}",
            abort_result.err()
        );

        println!("  ✓ 分片上传已取消");
    }
}

// ============================================================================
// T4: 分片上传 + 加密测试
// ============================================================================

#[cfg(test)]
mod encrypted_multipart_upload {
    use super::*;

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t4_1_to_t4_3_aes_gcm_encrypted_multipart() {
        println!("T4-1 ~ T4-3: 分片加密上传 (AES-GCM)");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let client = FileClient::with_auth(BASE_URL.to_string(), token.clone());
        let key = generate_test_key();
        let filename = generate_filename();

        // 生成测试数据 (6MB)
        let total_size = 6 * 1024 * 1024;
        let original_data = generate_test_data(total_size);

        println!("  总大小: {} bytes (6MB)", total_size);

        // 客户端加密整个数据
        let encryptor = FileEncryptor::new(EncryptType::AesGcm, &key).expect("创建加密器失败");
        let encrypted = encryptor.encrypt(&original_data).expect("加密失败");
        let encrypted_data = serialize_encrypted(&encrypted);

        println!("  ✓ 数据加密完成");
        println!("    加密后大小: {} bytes", encrypted_data.len());

        // 分片上传加密后的数据
        let mut uploader = MultipartUploader::init_with_auth(
            BASE_URL,
            TEST_BUCKET,
            &filename,
            encrypted_data.len(),
            EncryptType::AesGcm,
            Some(token),
        )
        .await
        .expect("初始化失败");

        let file_id = uploader.file_id().to_string();
        println!("  文件ID: {}", file_id);

        // 上传所有分片
        uploader
            .upload_all(&encrypted_data)
            .await
            .expect("上传分片失败");
        let complete_response = uploader.complete().await.expect("完成上传失败");

        println!("  ✓ 加密分片上传完成");
        println!("    最终文件ID: {}", complete_response.file_id);

        // 下载并解密
        let download_result = client.download(&file_id, Some(&key)).await;
        assert!(
            download_result.is_ok(),
            "下载解密失败: {:?}",
            download_result.err()
        );

        let downloaded = download_result.unwrap();

        println!("  ✓ 下载解密成功");
        println!("    解密后大小: {} bytes", downloaded.data.len());

        // 验证数据完整性
        assert_eq!(downloaded.data, original_data, "解密数据与原始数据不一致");
        println!("  ✓ 数据完整性验证通过");
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t4_4_chacha20_encrypted_multipart() {
        println!("T4-4: 分片加密上传 (ChaCha20)");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let client = FileClient::with_auth(BASE_URL.to_string(), token.clone());
        let key = generate_test_key();
        let filename = generate_filename();

        // 生成测试数据 (7MB)
        let total_size = 7 * 1024 * 1024;
        let original_data = generate_test_data(total_size);

        println!("  总大小: {} bytes (7MB)", total_size);

        // 客户端加密
        let encryptor = FileEncryptor::new(EncryptType::ChaCha20, &key).expect("创建加密器失败");
        let encrypted = encryptor.encrypt(&original_data).expect("加密失败");
        let encrypted_data = serialize_encrypted(&encrypted);

        println!("  ✓ ChaCha20 加密完成");

        // 分片上传
        let mut uploader = MultipartUploader::init_with_auth(
            BASE_URL,
            TEST_BUCKET,
            &filename,
            encrypted_data.len(),
            EncryptType::ChaCha20,
            Some(token),
        )
        .await
        .expect("初始化失败");

        let file_id = uploader.file_id().to_string();

        uploader
            .upload_all(&encrypted_data)
            .await
            .expect("上传失败");
        uploader.complete().await.expect("完成失败");

        println!("  ✓ 分片上传完成");

        // 下载解密
        let downloaded = client
            .download(&file_id, Some(&key))
            .await
            .expect("下载失败");

        assert_eq!(downloaded.data, original_data);
        println!("  ✓ ChaCha20 解密验证通过");
    }
}

// ============================================================================
// T7: 并发与性能测试
// ============================================================================

#[cfg(test)]
mod concurrent_multipart {
    use super::*;
    use std::sync::Arc;
    use std::thread;

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t7_3_large_file_multipart_performance() {
        println!("T7-3: 大文件分片上传性能测试 (50MB)");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let filename = generate_filename();

        // 生成大文件 (50MB)
        let total_size = 50 * 1024 * 1024;
        let data = generate_test_data(total_size);

        let start = std::time::Instant::now();

        // 分片上传
        let mut uploader = MultipartUploader::init_with_auth(
            BASE_URL,
            TEST_BUCKET,
            &filename,
            total_size,
            EncryptType::None,
            Some(token),
        )
        .await
        .expect("初始化失败");

        println!("  预计分片数: {}", uploader.total_parts());

        uploader.upload_all(&data).await.expect("上传失败");
        uploader.complete().await.expect("完成失败");

        let elapsed = start.elapsed();
        let speed = (total_size as f64) / elapsed.as_secs_f64() / 1024.0 / 1024.0;

        println!("  ✓ 50MB 上传完成");
        println!("    耗时: {:.2}s", elapsed.as_secs_f64());
        println!("    速度: {:.2} MB/s", speed);
    }
}

// ============================================================================
// 边界情况测试
// ============================================================================

#[cfg(test)]
mod edge_cases {
    use super::*;

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn test_small_file_single_part() {
        println!("边界测试: 小文件分片上传 (1MB < 分片大小)");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let filename = generate_filename();

        // 小文件 (1MB < 5MB 分片大小)
        let total_size = 1 * 1024 * 1024;
        let data = generate_test_data(total_size);

        let mut uploader = MultipartUploader::init_with_auth(
            BASE_URL,
            TEST_BUCKET,
            &filename,
            total_size,
            EncryptType::None,
            Some(token),
        )
        .await
        .expect("初始化失败");

        assert_eq!(uploader.total_parts(), 1, "1MB 文件应该只有 1 个分片");

        uploader.upload_all(&data).await.expect("上传失败");
        uploader.complete().await.expect("完成失败");

        println!("  ✓ 小文件单分片上传成功");
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn test_exact_chunk_size_file() {
        println!("边界测试: 刚好一个分片大小 (5MB)");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let filename = generate_filename();

        // 刚好等于一个分片大小 (5MB)
        let total_size = DEFAULT_CHUNK_SIZE;
        let data = generate_test_data(total_size);

        let mut uploader = MultipartUploader::init_with_auth(
            BASE_URL,
            TEST_BUCKET,
            &filename,
            total_size,
            EncryptType::None,
            Some(token),
        )
        .await
        .expect("初始化失败");

        assert_eq!(uploader.total_parts(), 1);

        uploader.upload_all(&data).await.expect("上传失败");
        uploader.complete().await.expect("完成失败");

        println!("  ✓ 边界大小文件上传成功");
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn test_chunk_size_plus_one() {
        println!("边界测试: 分片大小 + 1 字节");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let filename = generate_filename();

        // 分片大小 + 1 字节 (5MB + 1)
        let total_size = DEFAULT_CHUNK_SIZE + 1;
        let data = generate_test_data(total_size);

        let mut uploader = MultipartUploader::init_with_auth(
            BASE_URL,
            TEST_BUCKET,
            &filename,
            total_size,
            EncryptType::None,
            Some(token),
        )
        .await
        .expect("初始化失败");

        assert_eq!(uploader.total_parts(), 2, "5MB+1 应该分成 2 个分片");

        uploader.upload_all(&data).await.expect("上传失败");
        uploader.complete().await.expect("完成失败");

        println!("  ✓ 边界大小 + 1 文件上传成功");
    }
}

// ============================================================================
// 集成测试说明
// ============================================================================

#[test]
fn test_suite_info() {
    println!("\n========================================");
    println!("SDK 分片上传集成测试套件");
    println!("========================================");
    println!("测试范围：");
    println!("  ✓ T3-1: 初始化分片上传");
    println!("  ✓ T3-2 ~ T3-5: 上传分片并完成");
    println!("  ✓ T3-6: 下载分片上传的文件");
    println!("  ✓ T3-7: upload_all 便捷方法");
    println!("  ✓ T3-8: 取消分片上传");
    println!("  ✓ T4-1 ~ T4-3: AES-GCM 加密分片");
    println!("  ✓ T4-4: ChaCha20 加密分片");
    println!("  ✓ T7-3: 大文件性能测试");
    println!("  ✓ 边界情况测试");
    println!("========================================\n");
}
