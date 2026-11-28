#![cfg(not(target_arch = "wasm32"))]

//! 断点续传下载集成测试
//!
//! 测试 ResumableDownloader 的功能，包括加密文件的断点续传下载

use mp_sdk_core::file_client::{FileClient, ResumableDownloader};
use mp_sdk_core::file_models::EncryptType;

const BASE_URL: &str = "http://127.0.0.1:8080";
const TEST_BUCKET: &str = "public";

/// 登录获取 token
async fn login() -> Result<String, Box<dyn std::error::Error>> {
    let client = mp_sdk_core::api_client::SimpleHttpClient::new();
    let resp = client
        .post_json(
            &format!("{BASE_URL}/api/v1/auth/login"),
            &serde_json::json!({"username": "testuser2", "password": "test123"}),
        )
        .await?;
    if !resp.is_success() {
        return Err(format!("登录失败: HTTP {}", resp.status).into());
    }
    let body: serde_json::Value = serde_json::from_slice(&resp.body)?;
    if body["code"].as_i64() == Some(0) {
        if let Some(token) = body["data"]["accessToken"].as_str() {
            return Ok(token.to_string());
        }
    }
    Err("登录失败".into())
}

/// 生成测试数据
fn generate_test_data(size: usize) -> Vec<u8> {
    (0..size).map(|i| (i % 256) as u8).collect()
}

#[test]
fn test_suite_info() {
    println!("\n========================================");
    println!("SDK 断点续传下载集成测试套件");
    println!("========================================");
    println!("测试范围：");
    println!("  ✓ T5-1: 非加密文件断点续传下载");
    println!("  ✓ T5-2: AES-GCM 加密文件断点续传下载");
    println!("  ✓ T5-3: ChaCha20 加密文件断点续传下载");
    println!("  ✓ T5-4: 下载进度跟踪");
    println!("  ✓ T5-5: 分片大小自定义");
    println!("  ✓ T5-6: 重置下载进度");
    println!("========================================\n");
}

mod resumable_download_tests {
    use super::*;

    /// T5-1: 非加密文件断点续传下载
    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t5_1_resumable_download_no_encryption() {
        println!("T5-1: 非加密文件断点续传下载");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        // 上传测试文件 (2MB)
        let original_data = generate_test_data(2 * 1024 * 1024);
        let client = FileClient::with_auth(BASE_URL.to_string(), token.clone());

        let upload_result = client
            .upload(
                &original_data,
                "resumable_test_no_enc.bin",
                TEST_BUCKET,
                EncryptType::None,
                None,
            )
            .await
            .expect("上传失败");

        println!("  ✓ 上传成功, 文件ID: {}", upload_result.file_id);

        // 使用断点续传下载器
        let mut downloader = ResumableDownloader::new(
            BASE_URL,
            &upload_result.file_id,
            TEST_BUCKET,
            original_data.len() as i64,
            Some(token),
        );

        // 下载第一个分片
        let chunk1 = downloader
            .download_next_chunk()
            .await
            .expect("下载分片1失败");
        assert!(chunk1.is_some(), "应该有第一个分片");
        println!(
            "  ✓ 下载分片1: {} bytes, 进度: {:.1}%",
            chunk1.unwrap(),
            downloader.progress() * 100.0
        );

        // 下载剩余分片
        downloader.download_all().await.expect("下载剩余分片失败");
        assert!(downloader.is_complete(), "下载应该完成");
        println!(
            "  ✓ 下载完成, 总计: {} bytes",
            downloader.downloaded_bytes()
        );

        // 获取数据并验证
        let downloaded_data = downloader.get_decrypted_data(None).expect("获取数据失败");
        assert_eq!(downloaded_data.len(), original_data.len());
        assert_eq!(downloaded_data, original_data);
        println!("  ✓ 数据完整性验证通过");
    }

    /// T5-2: AES-GCM 加密文件断点续传下载
    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t5_2_resumable_download_aes_gcm() {
        println!("T5-2: AES-GCM 加密文件断点续传下载");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        // 加密密钥
        let key = [0x42u8; 32];

        // 使用唯一数据避免秒传
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let original_data: Vec<u8> = format!("unique_data_t5_2_aes_gcm_{}", timestamp)
            .bytes()
            .cycle()
            .take(3 * 1024 * 1024)
            .collect();

        let client = FileClient::with_auth(BASE_URL.to_string(), token.clone());

        let upload_result = client
            .upload(
                &original_data,
                &format!("resumable_test_aes_gcm_{}.bin", timestamp),
                TEST_BUCKET,
                EncryptType::AesGcm,
                Some(&key),
            )
            .await
            .expect("加密上传失败");

        println!(
            "  ✓ AES-GCM 加密上传成功, 文件ID: {}",
            upload_result.file_id
        );
        println!("    存储文件大小: {} bytes", upload_result.file_size);

        // 使用上传响应中的实际文件大小
        let mut downloader = ResumableDownloader::new(
            BASE_URL,
            &upload_result.file_id,
            TEST_BUCKET,
            upload_result.file_size,
            Some(token),
        )
        .with_chunk_size(1024 * 1024); // 1MB 分片

        // 分片下载
        let mut chunk_count = 0;
        while let Some(size) = downloader
            .download_next_chunk()
            .await
            .expect("下载分片失败")
        {
            chunk_count += 1;
            println!(
                "    分片 {}: {} bytes, 进度: {:.1}%",
                chunk_count,
                size,
                downloader.progress() * 100.0
            );
        }

        println!("  ✓ 下载完成, 共 {} 个分片", chunk_count);

        // 解密并验证
        let decrypted_data = downloader.get_decrypted_data(Some(&key)).expect("解密失败");
        assert_eq!(decrypted_data.len(), original_data.len());
        assert_eq!(decrypted_data, original_data);
        println!("  ✓ AES-GCM 解密验证通过");
    }

    /// T5-3: ChaCha20 加密文件断点续传下载
    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t5_3_resumable_download_chacha20() {
        println!("T5-3: ChaCha20 加密文件断点续传下载");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let key = [0x55u8; 32];

        // 使用唯一数据避免秒传
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let original_data: Vec<u8> = format!("unique_data_t5_3_chacha20_{}", timestamp)
            .bytes()
            .cycle()
            .take(2560 * 1024)
            .collect();

        let client = FileClient::with_auth(BASE_URL.to_string(), token.clone());

        let upload_result = client
            .upload(
                &original_data,
                &format!("resumable_test_chacha20_{}.bin", timestamp),
                TEST_BUCKET,
                EncryptType::ChaCha20,
                Some(&key),
            )
            .await
            .expect("加密上传失败");

        println!(
            "  ✓ ChaCha20 加密上传成功, 文件ID: {}",
            upload_result.file_id
        );
        println!("    存储文件大小: {} bytes", upload_result.file_size);

        let mut downloader = ResumableDownloader::new(
            BASE_URL,
            &upload_result.file_id,
            TEST_BUCKET,
            upload_result.file_size,
            Some(token),
        );

        // 一次性下载所有分片
        downloader.download_all().await.expect("下载失败");

        // 解密验证
        let decrypted_data = downloader.get_decrypted_data(Some(&key)).expect("解密失败");
        assert_eq!(decrypted_data, original_data);
        println!("  ✓ ChaCha20 解密验证通过");
    }

    /// T5-4: 下载进度跟踪
    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t5_4_download_progress_tracking() {
        println!("T5-4: 下载进度跟踪");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        // 上传 10MB 文件
        let original_data = generate_test_data(10 * 1024 * 1024);
        let client = FileClient::with_auth(BASE_URL.to_string(), token.clone());

        let upload_result = client
            .upload(
                &original_data,
                "resumable_progress_test.bin",
                TEST_BUCKET,
                EncryptType::None,
                None,
            )
            .await
            .expect("上传失败");

        println!("  ✓ 上传成功, 文件大小: 10MB");

        let mut downloader = ResumableDownloader::new(
            BASE_URL,
            &upload_result.file_id,
            TEST_BUCKET,
            original_data.len() as i64,
            Some(token),
        )
        .with_chunk_size(2 * 1024 * 1024); // 2MB 分片

        let mut progress_values = Vec::new();

        while downloader
            .download_next_chunk()
            .await
            .expect("下载失败")
            .is_some()
        {
            let progress = downloader.progress();
            progress_values.push(progress);
            println!(
                "    进度: {:.1}%, 已下载: {} bytes",
                progress * 100.0,
                downloader.downloaded_bytes()
            );
        }

        // 验证进度递增
        for i in 1..progress_values.len() {
            assert!(progress_values[i] > progress_values[i - 1], "进度应该递增");
        }

        assert!(downloader.is_complete());
        assert_eq!(downloader.progress(), 1.0);
        println!("  ✓ 进度跟踪验证通过");
    }

    /// T5-5: 重置下载进度
    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t5_5_reset_download_progress() {
        println!("T5-5: 重置下载进度");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        // 使用唯一数据避免秒传
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let original_data: Vec<u8> = format!("unique_data_t5_5_{}", timestamp)
            .bytes()
            .cycle()
            .take(3 * 1024 * 1024)
            .collect();

        let client = FileClient::with_auth(BASE_URL.to_string(), token.clone());

        let upload_result = client
            .upload(
                &original_data,
                &format!("resumable_reset_test_{}.bin", timestamp),
                TEST_BUCKET,
                EncryptType::None,
                None,
            )
            .await
            .expect("上传失败");

        println!("  文件ID: {}", upload_result.file_id);

        let mut downloader = ResumableDownloader::new(
            BASE_URL,
            &upload_result.file_id,
            TEST_BUCKET,
            original_data.len() as i64,
            Some(token),
        )
        .with_chunk_size(1024 * 1024);

        // 下载一个分片
        downloader.download_next_chunk().await.expect("下载失败");
        let progress_before_reset = downloader.progress();
        println!(
            "  ✓ 下载第一个分片, 进度: {:.1}%",
            progress_before_reset * 100.0
        );

        // 重置
        downloader.reset();
        assert_eq!(downloader.progress(), 0.0);
        assert_eq!(downloader.downloaded_bytes(), 0);
        assert!(!downloader.is_complete());
        println!("  ✓ 重置成功, 进度: 0%");

        // 重新下载
        downloader.download_all().await.expect("重新下载失败");
        assert!(downloader.is_complete());

        let data = downloader.get_decrypted_data(None).expect("获取数据失败");
        assert_eq!(data, original_data);
        println!("  ✓ 重新下载验证通过");
    }

    /// T5-6: 加密文件错误密钥测试
    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t5_6_resumable_download_wrong_key() {
        println!("T5-6: 加密文件错误密钥测试");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let correct_key = [0x42u8; 32];
        let wrong_key = [0x99u8; 32];

        let original_data = generate_test_data(1024 * 1024);
        let client = FileClient::with_auth(BASE_URL.to_string(), token.clone());

        let upload_result = client
            .upload(
                &original_data,
                "resumable_wrong_key_test.bin",
                TEST_BUCKET,
                EncryptType::AesGcm,
                Some(&correct_key),
            )
            .await
            .expect("上传失败");

        println!("  ✓ 加密上传成功");
        println!("    存储文件大小: {} bytes", upload_result.file_size);

        let mut downloader = ResumableDownloader::new(
            BASE_URL,
            &upload_result.file_id,
            TEST_BUCKET,
            upload_result.file_size,
            Some(token),
        );

        downloader.download_all().await.expect("下载失败");

        // 使用错误密钥解密应该失败
        let result = downloader.get_decrypted_data(Some(&wrong_key));
        assert!(result.is_err(), "错误密钥应该解密失败");
        println!("  ✓ 错误密钥正确返回解密错误: {:?}", result.err());
    }
}
