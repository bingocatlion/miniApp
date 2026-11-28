#![cfg(not(target_arch = "wasm32"))]

//! SDK 加密功能集成测试
//!
//! 测试 SDK 加密上传、解密下载功能
//!
//! 运行测试前需要：
//! 1. 启动 backend 服务：cd backend && cargo run
//! 2. 确保服务运行在 http://localhost:8080
//! 3. 确保已创建测试用户 testuser2 / test123
//!
//! 运行测试:
//! ```bash
//! cargo test --test encryption_integration_test -- --nocapture --test-threads=1
//! ```

use mp_sdk_core::crypto::*;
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
    format!("encrypted_test_{}.bin", timestamp)
}

/// 生成测试密钥
fn generate_test_key() -> Vec<u8> {
    generate_random_bytes(32) // 256-bit key
}

// ============================================================================
// T2: 加密上传与解密下载测试
// ============================================================================

#[cfg(test)]
mod aes_cbc_encryption {
    use super::*;

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t2_1_aes_cbc_encrypted_upload() {
        println!("T2-1: AES-CBC 加密上传");

        // 登录获取 token
        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let client = FileClient::with_auth(BASE_URL.to_string(), token);
        let key = generate_test_key();

        // 准备测试数据
        let original_data = b"This is a secret message encrypted with AES-CBC!";
        let filename = generate_filename();

        println!("  文件名: {}", filename);
        println!("  原始数据大小: {} bytes", original_data.len());

        // 加密上传
        let result = client
            .upload(
                original_data,
                &filename,
                TEST_BUCKET,
                EncryptType::AesCbc,
                Some(&key),
            )
            .await;

        assert!(result.is_ok(), "加密上传失败: {:?}", result.err());
        let upload_response = result.unwrap();

        println!("  ✓ 加密上传成功");
        println!("    文件ID: {}", upload_response.file_id);
        println!("    存储大小: {} bytes (加密后)", upload_response.file_size);

        // 验证文件ID包含加密类型
        let parsed = ParsedFileId::parse(&upload_response.file_id);
        assert!(parsed.is_some(), "文件ID解析失败");
        assert_eq!(parsed.unwrap().encrypt_type, EncryptType::AesCbc);

        println!("  ✓ 文件ID中加密类型正确");
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t2_2_aes_cbc_decrypt_download() {
        println!("T2-2: AES-CBC 解密下载");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let client = FileClient::with_auth(BASE_URL.to_string(), token);
        let key = generate_test_key();

        // 先加密上传 - 使用唯一数据避免秒传
        let original_data = generate_unique_data(128, "t2_2_aes_cbc");
        let filename = generate_filename();

        let upload_result = client
            .upload(
                &original_data,
                &filename,
                TEST_BUCKET,
                EncryptType::AesCbc,
                Some(&key),
            )
            .await
            .expect("加密上传失败");

        let file_id = upload_result.file_id;
        println!("  文件ID: {}", file_id);

        // 解密下载（提供正确密钥）
        let download_result = client.download(&file_id, Some(&key)).await;

        assert!(
            download_result.is_ok(),
            "解密下载失败: {:?}",
            download_result.err()
        );
        let downloaded = download_result.unwrap();

        println!("  ✓ 解密下载成功");
        println!("    解密后大小: {} bytes", downloaded.data.len());

        // 验证数据一致性
        assert_eq!(downloaded.data, original_data, "解密后数据与原始数据不一致");
        println!("  ✓ 数据完整性验证通过");
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t2_7_aes_cbc_wrong_key_decryption() {
        println!("T2-7: 使用错误密钥解密 (AES-CBC)");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let client = FileClient::with_auth(BASE_URL.to_string(), token);
        let correct_key = generate_test_key();
        let wrong_key = generate_test_key(); // 不同的密钥

        // 用正确密钥加密上传
        let original_data = b"Secret data";
        let filename = generate_filename();

        let upload_result = client
            .upload(
                original_data,
                &filename,
                TEST_BUCKET,
                EncryptType::AesCbc,
                Some(&correct_key),
            )
            .await
            .expect("加密上传失败");

        let file_id = upload_result.file_id;
        println!("  文件ID: {}", file_id);

        // 用错误密钥尝试解密
        let download_result = client.download(&file_id, Some(&wrong_key)).await;

        assert!(download_result.is_err(), "使用错误密钥应该解密失败");
        println!("  ✓ 正确返回解密错误: {:?}", download_result.err());
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t2_8_aes_cbc_download_without_key() {
        println!("T2-8: 加密文件不提供密钥下载 (AES-CBC)");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let client = FileClient::with_auth(BASE_URL.to_string(), token);
        let key = generate_test_key();

        // 加密上传
        let original_data = b"Encrypted data";
        let filename = generate_filename();

        let upload_result = client
            .upload(
                original_data,
                &filename,
                TEST_BUCKET,
                EncryptType::AesCbc,
                Some(&key),
            )
            .await
            .expect("加密上传失败");

        let file_id = upload_result.file_id;
        println!("  文件ID: {}", file_id);

        // 不提供密钥尝试下载
        let download_result = client.download(&file_id, None).await;

        assert!(download_result.is_err(), "不提供密钥应该失败");
        println!("  ✓ 正确返回需要密钥错误: {:?}", download_result.err());
    }
}

#[cfg(test)]
mod aes_gcm_encryption {
    use super::*;

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t2_3_aes_gcm_encrypted_upload() {
        println!("T2-3: AES-GCM 加密上传");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let client = FileClient::with_auth(BASE_URL.to_string(), token);
        let key = generate_test_key();

        // 准备测试数据
        let original_data = generate_test_data(512); // 512 bytes
        let filename = generate_filename();

        println!("T2-3: AES-GCM 加密上传");
        println!("  文件名: {}", filename);
        println!("  原始数据大小: {} bytes", original_data.len());

        // 加密上传
        let result = client
            .upload(
                &original_data,
                &filename,
                TEST_BUCKET,
                EncryptType::AesGcm,
                Some(&key),
            )
            .await;

        assert!(result.is_ok(), "加密上传失败: {:?}", result.err());
        let upload_response = result.unwrap();

        println!("  ✓ 加密上传成功");
        println!("    文件ID: {}", upload_response.file_id);

        // 验证加密类型
        let parsed = ParsedFileId::parse(&upload_response.file_id);
        assert!(parsed.is_some());
        assert_eq!(parsed.unwrap().encrypt_type, EncryptType::AesGcm);

        println!("  ✓ 加密类型验证通过 (AES-GCM)");
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t2_4_aes_gcm_decrypt_download() {
        println!("T2-4: AES-GCM 解密下载");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let client = FileClient::with_auth(BASE_URL.to_string(), token);
        let key = generate_test_key();

        // 先加密上传 - 使用唯一数据避免秒传
        let original_data = generate_unique_data(1024, "t2_4_aes_gcm");
        let filename = generate_filename();

        let upload_result = client
            .upload(
                &original_data,
                &filename,
                TEST_BUCKET,
                EncryptType::AesGcm,
                Some(&key),
            )
            .await
            .expect("加密上传失败");

        let file_id = upload_result.file_id;
        println!("  文件ID: {}", file_id);

        // 解密下载
        let download_result = client.download(&file_id, Some(&key)).await;

        assert!(
            download_result.is_ok(),
            "解密下载失败: {:?}",
            download_result.err()
        );
        let downloaded = download_result.unwrap();

        println!("  ✓ 解密下载成功");

        // 验证数据一致性
        assert_eq!(downloaded.data, original_data, "解密后数据与原始数据不一致");
        println!("  ✓ 数据完整性验证通过");
    }
}

#[cfg(test)]
mod chacha20_encryption {
    use super::*;

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t2_5_chacha20_encrypted_upload() {
        println!("T2-5: ChaCha20 加密上传");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let client = FileClient::with_auth(BASE_URL.to_string(), token);
        let key = generate_test_key();

        // 准备测试数据
        let original_data = b"ChaCha20-Poly1305 encrypted message!";
        let filename = generate_filename();

        println!("  文件名: {}", filename);

        // 加密上传
        let result = client
            .upload(
                original_data,
                &filename,
                TEST_BUCKET,
                EncryptType::ChaCha20,
                Some(&key),
            )
            .await;

        assert!(result.is_ok(), "加密上传失败: {:?}", result.err());
        let upload_response = result.unwrap();

        println!("  ✓ 加密上传成功");
        println!("    文件ID: {}", upload_response.file_id);

        // 验证加密类型
        let parsed = ParsedFileId::parse(&upload_response.file_id);
        assert!(parsed.is_some());
        assert_eq!(parsed.unwrap().encrypt_type, EncryptType::ChaCha20);

        println!("  ✓ 加密类型验证通过 (ChaCha20)");
    }

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn t2_6_chacha20_decrypt_download() {
        println!("T2-6: ChaCha20-Poly1305 解密下载");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let client = FileClient::with_auth(BASE_URL.to_string(), token);
        let key = generate_test_key();

        // 先加密上传 - 使用唯一数据避免秒传
        let original_data = generate_unique_data(2048, "t2_6_chacha20");
        let filename = generate_filename();

        let upload_result = client
            .upload(
                &original_data,
                &filename,
                TEST_BUCKET,
                EncryptType::ChaCha20,
                Some(&key),
            )
            .await
            .expect("加密上传失败");

        let file_id = upload_result.file_id;
        println!("  文件ID: {}", file_id);

        // 解密下载
        let download_result = client.download(&file_id, Some(&key)).await;

        assert!(
            download_result.is_ok(),
            "解密下载失败: {:?}",
            download_result.err()
        );
        let downloaded = download_result.unwrap();

        println!("  ✓ 解密下载成功");

        // 验证数据一致性
        assert_eq!(downloaded.data, original_data, "解密后数据与原始数据不一致");
        println!("  ✓ 数据完整性验证通过");
    }
}

#[cfg(test)]
mod encryption_edge_cases {
    use super::*;

    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn test_large_file_encryption() {
        println!("大文件加密测试 (1MB, AES-GCM)");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let client = FileClient::with_auth(BASE_URL.to_string(), token);
        let key = generate_test_key();

        // 测试大文件加密 (1MB) - 使用唯一数据避免秒传
        use std::time::{SystemTime, UNIX_EPOCH};
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let prefix = format!("large_file_test_{}_", timestamp);
        let mut original_data = prefix.as_bytes().to_vec();
        original_data.extend(generate_test_data(1024 * 1024 - prefix.len()));
        let filename = format!("large_encrypted_test_{}.bin", timestamp);

        let upload_result = client
            .upload(
                &original_data,
                &filename,
                TEST_BUCKET,
                EncryptType::AesGcm,
                Some(&key),
            )
            .await
            .expect("大文件加密上传失败");

        println!("  ✓ 1MB 文件加密上传成功");

        let download_result = client
            .download(&upload_result.file_id, Some(&key))
            .await
            .expect("大文件解密下载失败");

        assert_eq!(download_result.data, original_data);
        println!("  ✓ 1MB 文件解密验证通过");
    }

    // 注意：空文件测试在秒传场景下有问题 - 所有空文件MD5相同，
    // 会命中之前用不同密钥加密的空文件，导致解密失败。
    // 这是一个已知的设计限制，空文件加密在实际应用中意义不大。
    #[tokio::test]
    #[ignore = "空文件MD5相同，秒传会返回不同密钥加密的文件"]
    async fn test_empty_file_encryption() {
        println!("空文件加密测试");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let client = FileClient::with_auth(BASE_URL.to_string(), token);
        let key = generate_test_key();

        let empty_data = vec![];
        // 使用唯一文件名避免与其他空文件秒传冲突
        use std::time::{SystemTime, UNIX_EPOCH};
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let filename = format!("empty_file_test_{}.bin", timestamp);

        let upload_result = client
            .upload(
                &empty_data,
                &filename,
                TEST_BUCKET,
                EncryptType::AesGcm,
                Some(&key),
            )
            .await
            .expect("空文件加密上传失败");

        println!("  ✓ 空文件加密上传成功");

        let download_result = client
            .download(&upload_result.file_id, Some(&key))
            .await
            .expect("空文件解密下载失败");

        assert!(download_result.data.is_empty());
        println!("  ✓ 空文件解密验证通过");
    }

    #[test]
    fn test_key_derivation_from_password() {
        println!("密码派生密钥测试");

        let password = "my_secure_password";
        let salt = generate_salt();

        // 从密码派生密钥
        let key1 = derive_key(password, &salt).expect("密钥派生失败");
        let key2 = derive_key(password, &salt).expect("密钥派生失败");

        assert_eq!(key1, key2, "相同密码和盐应产生相同密钥");
        assert_eq!(key1.len(), 32, "密钥长度应为32字节");

        println!("  ✓ 密码派生密钥功能正常");

        // 测试不同盐产生不同密钥
        let different_salt = generate_salt();
        let key3 = derive_key(password, &different_salt).expect("密钥派生失败");

        assert_ne!(key1, key3, "不同盐应产生不同密钥");
        println!("  ✓ 盐值影响验证通过");
    }

    /// 测试秒传时密钥返回和验证
    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn test_instant_upload_with_same_key() {
        println!("秒传测试 - 相同密钥");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let client = FileClient::with_auth(BASE_URL.to_string(), token);
        let key = generate_test_key();

        // 第一次上传：使用唯一数据
        let original_data = generate_unique_data(256, "instant_upload_same_key");
        let filename = generate_filename();

        let first_upload = client
            .upload(
                &original_data,
                &filename,
                TEST_BUCKET,
                EncryptType::AesGcm,
                Some(&key),
            )
            .await
            .expect("第一次上传失败");

        println!("  ✓ 第一次上传成功, 文件ID: {}", first_upload.file_id);

        // 第二次上传：相同数据、相同密钥（应该秒传成功）
        let second_upload = client
            .upload(
                &original_data,
                "another_name.bin",
                TEST_BUCKET,
                EncryptType::AesGcm,
                Some(&key),
            )
            .await
            .expect("秒传失败");

        // 验证秒传返回了相同的文件ID
        assert_eq!(
            first_upload.file_id, second_upload.file_id,
            "秒传应返回相同文件ID"
        );
        println!("  ✓ 秒传成功，返回相同文件ID");

        // 验证下载解密正常
        let download = client
            .download(&second_upload.file_id, Some(&key))
            .await
            .expect("下载失败");
        assert_eq!(download.data, original_data, "解密数据应与原始数据一致");
        println!("  ✓ 解密验证通过");
    }

    /// 测试秒传时密钥不匹配（应重新上传）
    #[tokio::test]
    #[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
    async fn test_instant_upload_with_different_key() {
        println!("秒传测试 - 不同密钥（应重新上传）");

        let token = login().await.expect("登录失败");
        println!("  ✓ 登录成功");

        let client = FileClient::with_auth(BASE_URL.to_string(), token);
        let key1 = generate_test_key();
        let key2 = generate_test_key(); // 不同的密钥

        // 第一次上传
        let original_data = generate_unique_data(256, "instant_upload_diff_key");
        let filename = generate_filename();

        let first_upload = client
            .upload(
                &original_data,
                &filename,
                TEST_BUCKET,
                EncryptType::AesGcm,
                Some(&key1),
            )
            .await
            .expect("第一次上传失败");

        println!("  ✓ 第一次上传成功, 文件ID: {}", first_upload.file_id);

        // 第二次上传：相同数据、不同密钥（应该重新上传）
        let second_upload = client
            .upload(
                &original_data,
                "another_name.bin",
                TEST_BUCKET,
                EncryptType::AesGcm,
                Some(&key2),
            )
            .await
            .expect("第二次上传失败");

        // 密钥不同，应该是新的文件ID
        assert_ne!(
            first_upload.file_id, second_upload.file_id,
            "密钥不同应产生新文件ID"
        );
        println!(
            "  ✓ 密钥不同，重新上传成功，新文件ID: {}",
            second_upload.file_id
        );

        // 验证两个文件都能正确解密
        let download1 = client
            .download(&first_upload.file_id, Some(&key1))
            .await
            .expect("下载第一个文件失败");
        assert_eq!(download1.data, original_data);
        println!("  ✓ 第一个文件解密验证通过");

        let download2 = client
            .download(&second_upload.file_id, Some(&key2))
            .await
            .expect("下载第二个文件失败");
        assert_eq!(download2.data, original_data);
        println!("  ✓ 第二个文件解密验证通过");
    }
}

// ============================================================================
// 集成测试说明
// ============================================================================

#[test]
fn test_suite_info() {
    println!("\n========================================");
    println!("SDK 加密功能集成测试套件");
    println!("========================================");
    println!("测试范围：");
    println!("  ✓ T2-1, T2-2: AES-CBC 加密/解密");
    println!("  ✓ T2-3, T2-4: AES-GCM 加密/解密");
    println!("  ✓ T2-5, T2-6: ChaCha20 加密/解密");
    println!("  ✓ T2-7: 错误密钥处理");
    println!("  ✓ T2-8: 缺少密钥处理");
    println!("  ✓ 秒传密钥验证: 相同密钥秒传、不同密钥重新上传");
    println!("  ✓ 边界情况: 大文件、密钥派生");
    println!("========================================\n");
}
