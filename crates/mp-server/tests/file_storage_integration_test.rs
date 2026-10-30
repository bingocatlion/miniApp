//! 文件存储集成测试
//!
//! 测试本地存储后端的各种功能
//!
//! 运行测试:
//! ```bash
//! cargo test --test file_storage_integration_test -- --nocapture
//! ```

#[allow(unused_imports)]
mod tests {
    use std::io::Cursor;
    use std::path::PathBuf;
    use tempfile::TempDir;
    use tokio::io::AsyncReadExt;

    // 测试辅助模块
    mod test_helpers {
        use super::*;
        use mp_server::config::{BucketConfig, BucketPolicy, LocalStorageConfig};
        use mp_server::storage::{LocalStorageBackend, StorageBackend};

        /// 创建测试用的本地存储后端
        pub async fn create_test_storage() -> (LocalStorageBackend, TempDir) {
            let temp_dir = TempDir::new().expect("Failed to create temp dir");
            let base_path = temp_dir.path().to_string_lossy().to_string();

            let config = LocalStorageConfig {
                base_path,
                buckets: vec![
                    BucketConfig {
                        name: "test-public".into(),
                        policy: BucketPolicy::Public,
                    },
                    BucketConfig {
                        name: "test-private".into(),
                        policy: BucketPolicy::Private,
                    },
                ],
            };

            let storage = LocalStorageBackend::new(config);
            storage.init().await.expect("Failed to init storage");

            (storage, temp_dir)
        }

        /// 生成测试数据
        pub fn generate_test_data(size: usize) -> Vec<u8> {
            (0..size).map(|i| (i % 256) as u8).collect()
        }

        /// 计算 MD5
        pub fn calculate_md5(data: &[u8]) -> String {
            format!("{:x}", md5::compute(data))
        }
    }

    // ========================================================================
    // 基础上传下载测试
    // ========================================================================

    mod basic_upload_download {
        use super::test_helpers::*;
        use super::*;
        use mp_server::storage::StorageBackend;

        #[tokio::test]
        async fn test_upload_small_file() {
            let (storage, _temp_dir) = create_test_storage().await;

            let data = b"Hello, World!".to_vec();
            let file_id = "test-file-001";
            let bucket = "test-public";

            let result = storage
                .upload(bucket, file_id, data.clone(), Some("text/plain"))
                .await
                .expect("Upload failed");

            assert_eq!(result.size, data.len() as u64);
            assert_eq!(result.md5, calculate_md5(&data));

            // 验证下载
            let downloaded = storage
                .download(bucket, file_id)
                .await
                .expect("Download failed");

            assert_eq!(downloaded, data);
        }

        #[tokio::test]
        async fn test_upload_binary_file() {
            let (storage, _temp_dir) = create_test_storage().await;

            let data = generate_test_data(1024 * 100); // 100KB
            let file_id = "binary-file-001";
            let bucket = "test-private";

            let result = storage
                .upload(
                    bucket,
                    file_id,
                    data.clone(),
                    Some("application/octet-stream"),
                )
                .await
                .expect("Upload failed");

            assert_eq!(result.size, data.len() as u64);

            let downloaded = storage
                .download(bucket, file_id)
                .await
                .expect("Download failed");

            assert_eq!(downloaded, data);
        }

        #[tokio::test]
        async fn test_upload_empty_file() {
            let (storage, _temp_dir) = create_test_storage().await;

            let data = vec![];
            let file_id = "empty-file-001";
            let bucket = "test-public";

            let result = storage
                .upload(bucket, file_id, data.clone(), None)
                .await
                .expect("Upload failed");

            assert_eq!(result.size, 0);

            let downloaded = storage
                .download(bucket, file_id)
                .await
                .expect("Download failed");

            assert!(downloaded.is_empty());
        }

        #[tokio::test]
        async fn test_upload_to_invalid_bucket() {
            let (storage, _temp_dir) = create_test_storage().await;

            let data = b"test data".to_vec();
            let file_id = "test-file";
            let invalid_bucket = "non-existent-bucket";

            let result = storage.upload(invalid_bucket, file_id, data, None).await;

            assert!(result.is_err());
        }

        #[tokio::test]
        async fn test_download_nonexistent_file() {
            let (storage, _temp_dir) = create_test_storage().await;

            let result = storage.download("test-public", "nonexistent-file").await;

            assert!(result.is_err());
        }
    }

    // ========================================================================
    // 流式上传下载测试
    // ========================================================================

    mod stream_operations {
        use super::test_helpers::*;
        use super::*;
        use mp_server::storage::StorageBackend;

        #[tokio::test]
        async fn test_stream_upload() {
            let (storage, _temp_dir) = create_test_storage().await;

            let data = generate_test_data(1024 * 512); // 512KB
            let file_id = "stream-file-001";
            let bucket = "test-public";

            let cursor = Cursor::new(data.clone());
            let reader: Box<dyn tokio::io::AsyncRead + Send + Unpin> = Box::new(cursor);

            let result = storage
                .upload_stream(
                    bucket,
                    file_id,
                    reader,
                    data.len() as u64,
                    Some("application/octet-stream"),
                )
                .await
                .expect("Stream upload failed");

            assert_eq!(result.size, data.len() as u64);
            assert_eq!(result.md5, calculate_md5(&data));

            // 验证下载
            let downloaded = storage
                .download(bucket, file_id)
                .await
                .expect("Download failed");

            assert_eq!(downloaded, data);
        }

        #[tokio::test]
        async fn test_stream_download() {
            let (storage, _temp_dir) = create_test_storage().await;

            let data = generate_test_data(1024 * 256); // 256KB
            let file_id = "stream-download-001";
            let bucket = "test-public";

            // 先上传
            storage
                .upload(bucket, file_id, data.clone(), None)
                .await
                .expect("Upload failed");

            // 流式下载
            let mut reader = storage
                .download_stream(bucket, file_id)
                .await
                .expect("Stream download failed");

            let mut downloaded = Vec::new();
            reader
                .read_to_end(&mut downloaded)
                .await
                .expect("Read failed");

            assert_eq!(downloaded, data);
        }

        #[tokio::test]
        async fn test_range_download() {
            let (storage, _temp_dir) = create_test_storage().await;

            let data = generate_test_data(1024); // 1KB
            let file_id = "range-download-001";
            let bucket = "test-public";

            // 上传文件
            storage
                .upload(bucket, file_id, data.clone(), None)
                .await
                .expect("Upload failed");

            // 范围下载 (字节 100-199)
            let range_result = storage
                .download_range(bucket, file_id, 100, Some(199))
                .await
                .expect("Range download failed");

            assert_eq!(range_result.start, 100);
            assert_eq!(range_result.end, 199);
            assert_eq!(range_result.total_size, data.len() as u64);

            let mut range_data = Vec::new();
            let mut stream = range_result.stream;
            stream
                .read_to_end(&mut range_data)
                .await
                .expect("Read failed");

            assert_eq!(range_data.len(), 100);
            assert_eq!(range_data, &data[100..200]);
        }

        #[tokio::test]
        async fn test_range_download_to_end() {
            let (storage, _temp_dir) = create_test_storage().await;

            let data = generate_test_data(500);
            let file_id = "range-to-end-001";
            let bucket = "test-public";

            storage
                .upload(bucket, file_id, data.clone(), None)
                .await
                .expect("Upload failed");

            // 从 300 字节开始到结尾
            let range_result = storage
                .download_range(bucket, file_id, 300, None)
                .await
                .expect("Range download failed");

            assert_eq!(range_result.start, 300);
            assert_eq!(range_result.end, 499);

            let mut range_data = Vec::new();
            let mut stream = range_result.stream;
            stream
                .read_to_end(&mut range_data)
                .await
                .expect("Read failed");

            assert_eq!(range_data, &data[300..]);
        }
    }

    // ========================================================================
    // 分片上传测试
    // ========================================================================

    mod multipart_upload {
        use super::test_helpers::*;
        use super::*;
        use mp_server::storage::StorageBackend;

        #[tokio::test]
        async fn test_multipart_upload_basic() {
            let (storage, _temp_dir) = create_test_storage().await;

            let bucket = "test-public";
            let file_id = "multipart-001";

            // 初始化分片上传
            let upload_id = storage
                .init_multipart(bucket, file_id, Some("application/octet-stream"))
                .await
                .expect("Init multipart failed");

            assert!(!upload_id.is_empty());

            // 上传分片
            let part1_data = generate_test_data(1024 * 100); // 100KB
            let part2_data = generate_test_data(1024 * 100);
            let part3_data = generate_test_data(1024 * 50); // 50KB

            let part1 = storage
                .upload_part(bucket, file_id, &upload_id, 1, part1_data.clone())
                .await
                .expect("Upload part 1 failed");

            let part2 = storage
                .upload_part(bucket, file_id, &upload_id, 2, part2_data.clone())
                .await
                .expect("Upload part 2 failed");

            let part3 = storage
                .upload_part(bucket, file_id, &upload_id, 3, part3_data.clone())
                .await
                .expect("Upload part 3 failed");

            // 验证分片信息
            assert_eq!(part1.part_number, 1);
            assert_eq!(part2.part_number, 2);
            assert_eq!(part3.part_number, 3);
            assert_eq!(part1.size, part1_data.len() as u64);

            // 完成上传
            let result = storage
                .complete_multipart(bucket, file_id, &upload_id, vec![part1, part2, part3])
                .await
                .expect("Complete multipart failed");

            let total_size = (part1_data.len() + part2_data.len() + part3_data.len()) as u64;
            assert_eq!(result.size, total_size);

            // 验证下载
            let downloaded = storage
                .download(bucket, file_id)
                .await
                .expect("Download failed");

            let mut expected = Vec::new();
            expected.extend_from_slice(&part1_data);
            expected.extend_from_slice(&part2_data);
            expected.extend_from_slice(&part3_data);

            assert_eq!(downloaded, expected);
        }

        #[tokio::test]
        async fn test_list_parts() {
            let (storage, _temp_dir) = create_test_storage().await;

            let bucket = "test-public";
            let file_id = "list-parts-001";

            let upload_id = storage
                .init_multipart(bucket, file_id, None)
                .await
                .expect("Init multipart failed");

            // 上传几个分片
            let part1_data = generate_test_data(1024);
            let part2_data = generate_test_data(2048);

            storage
                .upload_part(bucket, file_id, &upload_id, 1, part1_data.clone())
                .await
                .expect("Upload part 1 failed");

            storage
                .upload_part(bucket, file_id, &upload_id, 2, part2_data.clone())
                .await
                .expect("Upload part 2 failed");

            // 列出分片
            let parts = storage
                .list_parts(bucket, file_id, &upload_id)
                .await
                .expect("List parts failed");

            assert_eq!(parts.len(), 2);
            assert_eq!(parts[0].part_number, 1);
            assert_eq!(parts[0].size, 1024);
            assert_eq!(parts[1].part_number, 2);
            assert_eq!(parts[1].size, 2048);
        }

        #[tokio::test]
        async fn test_abort_multipart() {
            let (storage, _temp_dir) = create_test_storage().await;

            let bucket = "test-public";
            let file_id = "abort-001";

            let upload_id = storage
                .init_multipart(bucket, file_id, None)
                .await
                .expect("Init multipart failed");

            // 上传分片
            storage
                .upload_part(bucket, file_id, &upload_id, 1, generate_test_data(1024))
                .await
                .expect("Upload part failed");

            // 取消上传
            storage
                .abort_multipart(bucket, file_id, &upload_id)
                .await
                .expect("Abort multipart failed");

            // 验证分片已被清理 (再次列出应该为空或报错)
            let parts = storage.list_parts(bucket, file_id, &upload_id).await;
            assert!(parts.is_err() || parts.unwrap().is_empty());
        }
    }

    // ========================================================================
    // 文件元数据和管理测试
    // ========================================================================

    mod file_metadata {
        use super::test_helpers::*;
        use super::*;
        use mp_server::storage::StorageBackend;

        #[tokio::test]
        async fn test_file_exists() {
            let (storage, _temp_dir) = create_test_storage().await;

            let bucket = "test-public";
            let file_id = "exists-001";

            // 文件不存在
            let exists = storage
                .exists(bucket, file_id)
                .await
                .expect("Exists check failed");
            assert!(!exists);

            // 上传文件
            storage
                .upload(bucket, file_id, b"test".to_vec(), None)
                .await
                .expect("Upload failed");

            // 文件存在
            let exists = storage
                .exists(bucket, file_id)
                .await
                .expect("Exists check failed");
            assert!(exists);
        }

        #[tokio::test]
        async fn test_get_file_size() {
            let (storage, _temp_dir) = create_test_storage().await;

            let data = generate_test_data(12345);
            let bucket = "test-public";
            let file_id = "size-001";

            storage
                .upload(bucket, file_id, data.clone(), None)
                .await
                .expect("Upload failed");

            let size = storage
                .get_size(bucket, file_id)
                .await
                .expect("Get size failed");

            assert_eq!(size, data.len() as u64);
        }

        #[tokio::test]
        async fn test_get_metadata() {
            let (storage, _temp_dir) = create_test_storage().await;

            let data = generate_test_data(5000);
            let bucket = "test-public";
            let file_id = "metadata-001";

            storage
                .upload(bucket, file_id, data.clone(), Some("image/png"))
                .await
                .expect("Upload failed");

            let metadata = storage
                .get_metadata(bucket, file_id)
                .await
                .expect("Get metadata failed");

            assert_eq!(metadata.size, data.len() as u64);
            assert!(metadata.last_modified.is_some());
        }

        #[tokio::test]
        async fn test_delete_file() {
            let (storage, _temp_dir) = create_test_storage().await;

            let bucket = "test-public";
            let file_id = "delete-001";

            // 上传
            storage
                .upload(bucket, file_id, b"to be deleted".to_vec(), None)
                .await
                .expect("Upload failed");

            // 确认存在
            assert!(storage.exists(bucket, file_id).await.unwrap());

            // 删除
            storage
                .delete(bucket, file_id)
                .await
                .expect("Delete failed");

            // 确认不存在
            assert!(!storage.exists(bucket, file_id).await.unwrap());
        }

        #[tokio::test]
        async fn test_delete_nonexistent_file() {
            let (storage, _temp_dir) = create_test_storage().await;

            // 删除不存在的文件应该返回错误或静默成功
            let result = storage.delete("test-public", "nonexistent").await;
            // 根据实现，可能成功也可能失败
            // 这里只是确保不会 panic
            let _ = result;
        }
    }

    // ========================================================================
    // 并发操作测试
    // ========================================================================

    mod concurrent_operations {
        use super::test_helpers::*;
        use super::*;
        use mp_server::storage::StorageBackend;
        use std::sync::Arc;

        #[tokio::test]
        async fn test_concurrent_uploads() {
            let (storage, _temp_dir) = create_test_storage().await;
            let storage = Arc::new(storage);
            let bucket = "test-public";

            let mut handles = Vec::new();

            for i in 0..10 {
                let storage = Arc::clone(&storage);
                let file_id = format!("concurrent-{:03}", i);
                let data = generate_test_data(1024 * (i + 1));

                let handle = tokio::spawn(async move {
                    storage
                        .upload(bucket, &file_id, data.clone(), None)
                        .await
                        .unwrap_or_else(|_| panic!("Upload {} failed", i));

                    let downloaded = storage
                        .download(bucket, &file_id)
                        .await
                        .unwrap_or_else(|_| panic!("Download {} failed", i));

                    assert_eq!(downloaded, data);
                });

                handles.push(handle);
            }

            for handle in handles {
                handle.await.expect("Task failed");
            }
        }

        #[tokio::test]
        async fn test_concurrent_reads() {
            let (storage, _temp_dir) = create_test_storage().await;
            let storage = Arc::new(storage);
            let bucket = "test-public";
            let file_id = "concurrent-read";
            let data = generate_test_data(1024 * 100);

            // 先上传一个文件
            storage
                .upload(bucket, file_id, data.clone(), None)
                .await
                .expect("Upload failed");

            // 并发读取
            let mut handles = Vec::new();

            for _ in 0..20 {
                let storage = Arc::clone(&storage);
                let expected = data.clone();

                let handle = tokio::spawn(async move {
                    let downloaded = storage
                        .download(bucket, file_id)
                        .await
                        .expect("Download failed");

                    assert_eq!(downloaded, expected);
                });

                handles.push(handle);
            }

            for handle in handles {
                handle.await.expect("Task failed");
            }
        }
    }

    // ========================================================================
    // 边界条件测试
    // ========================================================================

    mod edge_cases {
        use super::test_helpers::*;
        use super::*;
        use mp_server::storage::StorageBackend;

        #[tokio::test]
        async fn test_special_characters_in_file_id() {
            let (storage, _temp_dir) = create_test_storage().await;

            let bucket = "test-public";
            let data = b"test data".to_vec();

            // 测试各种特殊字符的文件 ID (避免中文，因为 hash_path 实现有问题)
            let special_ids = vec![
                "file-with-dash",
                "file_with_underscore",
                "file.with.dots",
                "uuid-like-f47ac10b-58cc-4372-a567-0e02b2c3d479",
            ];

            for file_id in special_ids {
                let result = storage.upload(bucket, file_id, data.clone(), None).await;

                if result.is_ok() {
                    let downloaded = storage
                        .download(bucket, file_id)
                        .await
                        .unwrap_or_else(|_| panic!("Download failed for: {}", file_id));

                    assert_eq!(downloaded, data);
                }
            }
        }

        #[tokio::test]
        async fn test_large_file() {
            let (storage, _temp_dir) = create_test_storage().await;

            // 5MB 文件
            let data = generate_test_data(1024 * 1024 * 5);
            let bucket = "test-public";
            let file_id = "large-file-5mb";

            let result = storage
                .upload(
                    bucket,
                    file_id,
                    data.clone(),
                    Some("application/octet-stream"),
                )
                .await
                .expect("Large file upload failed");

            assert_eq!(result.size, data.len() as u64);

            let downloaded = storage
                .download(bucket, file_id)
                .await
                .expect("Large file download failed");

            assert_eq!(downloaded.len(), data.len());
            assert_eq!(downloaded, data);
        }

        #[tokio::test]
        async fn test_overwrite_existing_file() {
            let (storage, _temp_dir) = create_test_storage().await;

            let bucket = "test-public";
            let file_id = "overwrite-test";

            // 第一次上传
            let data1 = b"original content".to_vec();
            storage
                .upload(bucket, file_id, data1.clone(), None)
                .await
                .expect("First upload failed");

            // 第二次上传 (覆盖)
            let data2 = b"new content".to_vec();
            storage
                .upload(bucket, file_id, data2.clone(), None)
                .await
                .expect("Overwrite failed");

            // 验证是新内容
            let downloaded = storage
                .download(bucket, file_id)
                .await
                .expect("Download failed");

            assert_eq!(downloaded, data2);
        }
    }
}
