#![cfg(not(target_arch = "wasm32"))]

//! FileManager Integration Tests
//!
//! Tests the high-level FileManager API against a running backend.
//!
//! Prerequisites:
//! 1. Backend running at http://127.0.0.1:8080
//! 2. Test user exists (testuser2 / test123)

use mp_sdk_core::file_manager::{FileManager, FileManagerConfig, FileStatus};
use mp_sdk_core::file_models::EncryptType;
use mp_sdk_core::{Result, SdkError};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const BASE_URL: &str = "http://127.0.0.1:8080";
const TEST_BUCKET: &str = "public";
const TEST_USERNAME: &str = "testuser2";
const TEST_PASSWORD: &str = "test123456"; // Must be >= 6 chars

/// Register helper
async fn register() -> Result<()> {
    use mp_sdk_core::api_client::SimpleHttpClient;
    use serde::{Deserialize, Serialize};

    #[derive(Serialize)]
    struct RegisterRequest {
        username: String,
        email: String,
        password: String,
        password_confirm: String,
    }

    let client = SimpleHttpClient::new();
    let url = format!("{}/api/v1/auth/register", BASE_URL);
    let request = RegisterRequest {
        username: TEST_USERNAME.to_string(),
        email: format!("{}@example.com", TEST_USERNAME),
        password: TEST_PASSWORD.to_string(),
        password_confirm: TEST_PASSWORD.to_string(),
    };

    let response = client.post_json(&url, &request).await?;
    // We don't care about the response body unless it's a network error which post_json handles?
    // Actually post_json returns Response struct.
    // If status is 201 Created -> OK.
    // If status is 400 (Already exists) -> OK.
    println!("Register response status: {}", response.status);
    Ok(())
}

/// Login helper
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
        .map_err(|e| SdkError::Parse(format!("Response Encoding Error: {}", e)))?;
    println!("DEBUG Login Response Body: {}", body);

    let result: ApiResponse<LoginResponse> = serde_json::from_str(&body)
        .map_err(|e| SdkError::Parse(format!("Parse Response Failed: {}", e)))?;

    result
        .data
        .map(|d| d.access_token)
        .ok_or_else(|| SdkError::Api {
            code: -1,
            message: "Empty Login Response".to_string(),
        })
}

/// Generate unique test data
fn generate_unique_data(size: usize, prefix: &str) -> Vec<u8> {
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

/// Random Key Generation
fn generate_key() -> String {
    let key = mp_sdk_core::utils::generate_random_string(32);
    mp_sdk_core::utils::base64_encode(key.as_bytes())
}

#[tokio::test]
#[ignore = "TODO(S3, recorded): live integration test - needs a running backend at 127.0.0.1:8080 (Mp run-real-backend-tests.sh, plus MinIO for S3 cases); wire to crates/backend serve via scripts/migrate/test-env.sh"]
async fn test_file_manager_full_lifecycle() -> Result<()> {
    // 1. Setup FileManager
    // Register test user
    let _ = register().await; // Ignore errors (e.g. user already exists)

    // Attempt login, but if it fails (e.g. backend down), we might want to skip or fail loudly.
    // For integration tests, we usually fail loudly.
    let token = match login().await {
        Ok(t) => t,
        Err(e) => {
            eprintln!(
                "WARNING: Login failed: {}. Is backend running at {}?",
                e, BASE_URL
            );
            // If we can't login, we can't test. Panic.
            panic!("Backend not available or auth failed");
        }
    };

    // Use a unique temp dir
    let unique_id = uuid::Uuid::new_v4().to_string();
    let cache_dir = std::env::temp_dir().join(format!("mp_test_{}", unique_id));
    if cache_dir.exists() {
        std::fs::remove_dir_all(&cache_dir).unwrap();
    }
    std::fs::create_dir_all(&cache_dir).unwrap();
    let db_path = cache_dir.join("test.db");

    let config = FileManagerConfig {
        cache_dir: cache_dir.clone(),
        db_path: db_path.clone(),
        max_concurrent_uploads: 2,
        max_concurrent_downloads: 2,
    };

    let manager = FileManager::new(config, BASE_URL.to_string(), Some(token.clone()));
    manager.init().await?;

    println!("FileManager initialized at {:?}", cache_dir);

    // Check FS Config
    manager.refresh_fs_config().await?;
    if let Some(cfg) = manager.get_fs_config_snapshot().await {
        println!("Active Storage Backend: {:?}", cfg.storage_mode);
        // We can't easily assert specific type as it depends on backend config 'RUN_MODE' or 'storage.type'
        // But we log it for verification.
    } else {
        println!("Warning: No FS Config retrieved");
    }

    // ====================================================================================
    // 2. Scenario A: Small File (Direct Upload), Encrypted (AesGcm), Upload -> Check -> Download
    // ====================================================================================
    println!("--- Scenario A: Small Encrypted File ---");
    let size_a = 1 * 1024 * 1024; // 1MB
    let data_a = generate_unique_data(size_a, "small_enc");
    let filename_a = "small_enc.bin".to_string();
    let key_a = Some(generate_key());

    println!("Uploading small encrypted file...");
    let fid_a = manager
        .upload_file(
            data_a.clone(),
            filename_a.clone(),
            TEST_BUCKET.to_string(),
            EncryptType::AesGcm,
            key_a.clone(),
            None,
        )
        .await?;
    println!("Upload A success: {}", fid_a);

    // Verify metadata in store
    let meta_a = manager
        .get_metadata(&fid_a)
        .await?
        .expect("Metadata not found");
    assert_eq!(meta_a.status, FileStatus::Completed);
    assert!(matches!(meta_a.encrypt_type, EncryptType::AesGcm));
    assert!(meta_a.encryption_key.is_some());

    // Verify local cache exists (should be encrypted logic in store? logic says: upload stores raw data first, then upload?)
    // Actually upload_file implementation in core stores the *original data* in cache_dir/local_id initially?
    // Let's check `upload_file`:
    // 1. Writes `data` to `cache_dir/local_id`.
    // 2. Uploads.
    // 3. Renames `cache_dir/local_id` to `cache_dir/server_file_id`.
    // So `cache_dir/server_file_id` should exist and contain `data_a`.
    let cache_path_a = cache_dir.join(&fid_a);
    // Wait, the cache might store the *encrypted* data if we encrypted before upload?
    // FileManager implementation:
    // `upload_small_file`: encrypts in memory/stream, uploads.
    // Does it write to cache?
    // If strict consistency is kept, `download_file` definitely writes to cache.
    // Let's assume after upload, the cache might NOT be automatically populated with the *plaintext* unless we specifically sought to.
    // But `upload_file` signature takes `data: Vec<u8>`.

    // Let's clean cache to force download to be sure of the download path logic.
    manager.clean_cache_by_ids(&[fid_a.clone()]).await?;
    assert!(!cache_path_a.exists(), "Cache file should be deleted");

    // Download
    println!("Downloading small encrypted file...");
    let downloaded_a = manager
        .download_file(fid_a.clone(), key_a.clone(), None)
        .await?;
    assert_eq!(downloaded_a.len(), size_a);
    assert_eq!(
        downloaded_a, data_a,
        "Downloaded content must match original"
    );
    println!("Download A success");

    // ====================================================================================
    // 3. Scenario B: Small File, Unencrypted, Upload -> Check -> Download
    // ====================================================================================
    println!("--- Scenario B: Small Unencrypted File ---");
    let size_b = 500 * 1024; // 500KB
    let data_b = generate_unique_data(size_b, "small_plain");
    let filename_b = "small_plain.txt".to_string();

    println!("Uploading small plain file...");
    let fid_b = manager
        .upload_file(
            data_b.clone(),
            filename_b.clone(),
            TEST_BUCKET.to_string(),
            EncryptType::None,
            None,
            None,
        )
        .await?;
    println!("Upload B success: {}", fid_b);

    // Clean cache
    manager.clean_cache_by_ids(&[fid_b.clone()]).await?;

    // Download
    println!("Downloading small plain file...");
    let downloaded_b = manager.download_file(fid_b.clone(), None, None).await?;
    assert_eq!(downloaded_b, data_b);
    println!("Download B success");

    // ====================================================================================
    // 4. Scenario C: Large File (Multipart), Encrypted, Upload -> Download
    // ====================================================================================
    println!("--- Scenario C: Large Encrypted File (Multipart) ---");
    // Threshold is likely 5MB. Use 7MB.
    let size_c = 7 * 1024 * 1024;
    let data_c = generate_unique_data(size_c, "large_enc");
    let filename_c = "large_enc.bin".to_string();
    let key_c = Some(generate_key()); // Reuse key or new

    println!("Uploading large encrypted file...");
    let fid_c = manager
        .upload_file(
            data_c.clone(),
            filename_c.clone(),
            TEST_BUCKET.to_string(),
            EncryptType::AesCbc, // Try CBC
            key_c.clone(),
            None,
        )
        .await?;
    println!("Upload C success: {}", fid_c);

    // Verify multipart was used? Metadata should have total_parts > 1 if threshold logic works.
    let meta_c = manager.get_metadata(&fid_c).await?.unwrap();
    if let Some(parts) = meta_c.total_parts {
        if parts > 1 {
            println!("Confirmed multipart upload used: {} parts", parts);
        } else {
            println!("Warning: Multipart might not have been triggered if threshold > 7MB");
        }
    }

    // Clean cache
    manager.clean_cache_by_ids(&[fid_c.clone()]).await?;

    // Download (Resumable implicitly used by download_file for large files / range requests)
    println!("Downloading large encrypted file...");
    let downloaded_c = manager
        .download_file(fid_c.clone(), key_c.clone(), None)
        .await?;
    assert_eq!(downloaded_c.len(), size_c);
    if downloaded_c != data_c {
        // Debugging info
        println!(
            "Mismatch! First 10 bytes: {:?} vs {:?}",
            &downloaded_c[0..10],
            &data_c[0..10]
        );
        panic!("Large file content mismatch");
    }
    assert_eq!(downloaded_c, data_c);
    println!("Download C success");

    // ====================================================================================
    // 5. Scenario D: Large File, Unencrypted, Upload -> Download
    // ====================================================================================
    println!("--- Scenario D: Large Unencrypted File ---");
    let size_d = 6 * 1024 * 1024; // 6MB
    let data_d = generate_unique_data(size_d, "large_plain");
    let filename_d = "large_plain.bin".to_string();

    println!("Uploading large plain file...");
    let fid_d = manager
        .upload_file(
            data_d.clone(),
            filename_d.clone(),
            TEST_BUCKET.to_string(),
            EncryptType::None,
            None,
            None,
        )
        .await?;
    println!("Upload D success: {}", fid_d);

    manager.clean_cache_by_ids(&[fid_d.clone()]).await?;

    let downloaded_d = manager.download_file(fid_d.clone(), None, None).await?;
    assert_eq!(downloaded_d, data_d);
    println!("Download D success");

    // ====================================================================================
    // 5.1 Scenario D2: ChaCha20 + Multipart
    // ====================================================================================
    println!("--- Scenario D2: Large ChaCha20 File (Multipart) ---");
    let size_d2 = 7 * 1024 * 1024;
    let data_d2 = generate_unique_data(size_d2, "large_chacha");
    let filename_d2 = "large_chacha.bin".to_string();
    let key_d2 = Some(generate_key());

    println!("Uploading large ChaCha20 file...");
    let fid_d2 = manager
        .upload_file(
            data_d2.clone(),
            filename_d2.clone(),
            TEST_BUCKET.to_string(),
            EncryptType::ChaCha20,
            key_d2.clone(),
            None,
        )
        .await?;

    manager.clean_cache_by_ids(&[fid_d2.clone()]).await?;

    let downloaded_d2 = manager
        .download_file(fid_d2.clone(), key_d2.clone(), None)
        .await?;
    assert_eq!(downloaded_d2.len(), size_d2);
    if downloaded_d2 != data_d2 {
        panic!("ChaCha20 Content Mismatch");
    }
    println!("Download D2 (ChaCha20) success");

    // ====================================================================================
    // 6. Test Stats and Cache Cleaning
    // ====================================================================================
    println!("--- Scenario E: Stats and Cache Cleaning ---");

    // We strictly downloaded C and D recently (and A, B earlier but maybe cleaned? No, A and B were cleaned manually)
    // C and D should be in cache now because download_file caches result.
    // Check stats
    let stats = manager.get_stats().await?;
    println!("Stats: {:?}", stats);
    assert!(stats.total_files >= 2);
    assert!(stats.total_size >= (size_c + size_d) as i64);

    // Test cleaning by max_age (simulate short age) or just clean all
    // Let's Clean everything
    manager.clean_cache(Some(-1), None).await?; // negative age to clear all? Or just use tiny max_size

    // Or verify manual cleaning works
    let stats_after = manager.clean_cache(None, Some(0)).await?; // Clean to 0 bytes
    println!("Cleaned {} items", stats_after);

    // Verify physical files gone
    assert!(!cache_dir.join(fid_c).exists());
    assert!(!cache_dir.join(fid_d).exists());

    // Cleanup
    std::fs::remove_dir_all(&cache_dir).unwrap();
    println!("Test Finished Successfully");

    Ok(())
}
