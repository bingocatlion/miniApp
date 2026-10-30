//! 存储后端集成测试
//!
//! 测试本地存储和 S3 (MinIO) 存储后端

#[cfg(test)]
#[allow(unused_imports)]
mod tests {
    use super::*;

    /// 本地存储后端测试
    mod local_storage {
        use mp_server::config::LocalStorageConfig;
        use mp_server::storage::local::LocalStorageBackend;
        use mp_server::storage::traits::StorageBackend;
        use tempfile::TempDir;

        fn create_test_backend() -> (LocalStorageBackend, TempDir) {
            let temp_dir = TempDir::new().unwrap();
            let config = LocalStorageConfig {
                base_path: temp_dir.path().to_string_lossy().to_string(),
                buckets: vec![mp_server::config::BucketConfig {
                    name: "test-bucket".to_string(),
                    policy: mp_server::config::BucketPolicy::Private,
                }],
            };
            (LocalStorageBackend::new(config), temp_dir)
        }

        #[tokio::test]
        async fn test_init() {
            let (backend, _temp) = create_test_backend();
            let result = backend.init().await;
            assert!(result.is_ok(), "Init should succeed: {:?}", result.err());
        }

        #[tokio::test]
        async fn test_upload_and_download() {
            let (backend, _temp) = create_test_backend();
            backend.init().await.unwrap();

            let bucket = "test-bucket";
            let file_id = "test-file-001.txt";
            let data = b"Hello, World! This is a test file.".to_vec();

            // 上传
            let upload_result = backend
                .upload(bucket, file_id, data.clone(), Some("text/plain"))
                .await;
            assert!(
                upload_result.is_ok(),
                "Upload should succeed: {:?}",
                upload_result.err()
            );

            let storage_result = upload_result.unwrap();
            assert_eq!(storage_result.size, data.len() as u64);
            assert!(!storage_result.md5.is_empty());

            // 下载
            let download_result = backend.download(bucket, file_id).await;
            assert!(
                download_result.is_ok(),
                "Download should succeed: {:?}",
                download_result.err()
            );

            let downloaded_data = download_result.unwrap();
            assert_eq!(downloaded_data, data);
        }

        #[tokio::test]
        async fn test_exists() {
            let (backend, _temp) = create_test_backend();
            backend.init().await.unwrap();

            let bucket = "test-bucket";
            let file_id = "test-file-exists.txt";
            let data = b"Test data".to_vec();

            // 文件不存在
            let exists = backend.exists(bucket, file_id).await.unwrap();
            assert!(!exists);

            // 上传后存在
            backend.upload(bucket, file_id, data, None).await.unwrap();
            let exists = backend.exists(bucket, file_id).await.unwrap();
            assert!(exists);
        }

        #[tokio::test]
        async fn test_delete() {
            let (backend, _temp) = create_test_backend();
            backend.init().await.unwrap();

            let bucket = "test-bucket";
            let file_id = "test-file-delete.txt";
            let data = b"Test data to delete".to_vec();

            // 上传
            backend.upload(bucket, file_id, data, None).await.unwrap();
            assert!(backend.exists(bucket, file_id).await.unwrap());

            // 删除
            let delete_result = backend.delete(bucket, file_id).await;
            assert!(delete_result.is_ok());

            // 验证已删除
            assert!(!backend.exists(bucket, file_id).await.unwrap());
        }

        #[tokio::test]
        async fn test_multipart_upload() {
            let (backend, _temp) = create_test_backend();
            backend.init().await.unwrap();

            let bucket = "test-bucket";
            let file_id = "test-multipart.bin";

            // 初始化分片上传
            let upload_id = backend
                .init_multipart(bucket, file_id, Some("application/octet-stream"))
                .await;
            assert!(
                upload_id.is_ok(),
                "Init multipart should succeed: {:?}",
                upload_id.err()
            );
            let upload_id = upload_id.unwrap();

            // 上传分片
            let part1_data = vec![1u8; 1024];
            let part2_data = vec![2u8; 1024];

            let part1 = backend
                .upload_part(bucket, file_id, &upload_id, 1, part1_data.clone())
                .await;
            assert!(
                part1.is_ok(),
                "Part 1 upload should succeed: {:?}",
                part1.err()
            );

            let part2 = backend
                .upload_part(bucket, file_id, &upload_id, 2, part2_data.clone())
                .await;
            assert!(
                part2.is_ok(),
                "Part 2 upload should succeed: {:?}",
                part2.err()
            );

            // 完成分片上传
            let parts = vec![part1.unwrap(), part2.unwrap()];
            let complete_result = backend
                .complete_multipart(bucket, file_id, &upload_id, parts)
                .await;
            assert!(
                complete_result.is_ok(),
                "Complete multipart should succeed: {:?}",
                complete_result.err()
            );

            // 验证文件
            let downloaded = backend.download(bucket, file_id).await.unwrap();
            assert_eq!(downloaded.len(), 2048);
            assert_eq!(&downloaded[..1024], &part1_data[..]);
            assert_eq!(&downloaded[1024..], &part2_data[..]);
        }

        #[tokio::test]
        async fn test_range_download() {
            let (backend, _temp) = create_test_backend();
            backend.init().await.unwrap();

            let bucket = "test-bucket";
            let file_id = "test-range.txt";
            let data = b"0123456789".to_vec();

            backend
                .upload(bucket, file_id, data, Some("text/plain"))
                .await
                .unwrap();

            // 范围下载
            let range_result = backend.download_range(bucket, file_id, 2, Some(5)).await;
            assert!(
                range_result.is_ok(),
                "Range download should succeed: {:?}",
                range_result.err()
            );

            let mut result = range_result.unwrap();
            let mut buffer = Vec::new();
            use tokio::io::AsyncReadExt;
            result.stream.read_to_end(&mut buffer).await.unwrap();

            assert_eq!(&buffer, b"2345");
        }
    }

    /// S3 (MinIO) 存储后端测试
    #[cfg(feature = "s3-storage")]
    mod s3_storage {
        use mp_server::config::{BucketConfig, BucketPolicy, S3StorageConfig};
        use mp_server::storage::proxy_s3::ProxyS3StorageBackend;
        use mp_server::storage::traits::StorageBackend;

        fn create_test_backend() -> ProxyS3StorageBackend {
            let config = S3StorageConfig {
                endpoint: std::env::var("S3_ENDPOINT")
                    .unwrap_or_else(|_| "http://localhost:9100".into()),
                region: "us-east-1".to_string(),
                access_key: std::env::var("S3_ACCESS_KEY").unwrap_or_else(|_| "minioadmin".into()),
                secret_key: std::env::var("S3_SECRET_KEY")
                    .unwrap_or_else(|_| "minioadmin123".into()),
                buckets: vec![BucketConfig {
                    name: "test-bucket".to_string(),
                    policy: BucketPolicy::Private,
                }],
                path_style: true,
            };
            ProxyS3StorageBackend::new(config)
        }

        #[tokio::test]
        #[ignore = "Requires MinIO running"]
        async fn test_s3_init() {
            let backend = create_test_backend();
            let result = backend.init().await;
            assert!(result.is_ok(), "S3 init should succeed: {:?}", result.err());
        }

        #[tokio::test]
        #[ignore = "Requires MinIO running"]
        async fn test_s3_upload_and_download() {
            let backend = create_test_backend();
            backend.init().await.expect("Failed to init S3");

            let bucket = "test-bucket";
            let file_id = format!("test-file-{}.txt", chrono::Utc::now().timestamp());
            let data = b"Hello from S3 test!".to_vec();

            // 上传
            let upload_result = backend
                .upload(bucket, &file_id, data.clone(), Some("text/plain"))
                .await;
            assert!(
                upload_result.is_ok(),
                "S3 upload should succeed: {:?}",
                upload_result.err()
            );

            // 下载
            let download_result = backend.download(bucket, &file_id).await;
            assert!(
                download_result.is_ok(),
                "S3 download should succeed: {:?}",
                download_result.err()
            );

            let downloaded = download_result.unwrap();
            assert_eq!(downloaded, data);

            // 注意: 不再清理文件，保留用于验证
            // let _ = backend.delete(bucket, &file_id).await;
            println!("✅ 上传的文件保留在 MinIO 中: {}/{}", bucket, file_id);
        }

        /// 上传持久化文件（不删除），用于验证 MinIO 存储
        #[tokio::test]
        #[ignore = "Requires MinIO running"]
        async fn test_s3_upload_persistent_file() {
            let backend = create_test_backend();
            backend.init().await.expect("Failed to init S3");

            let bucket = "test-bucket";

            // 上传多个测试文件
            let files = vec![
                (
                    "documents/readme.txt",
                    b"This is a readme file for testing.".to_vec(),
                    "text/plain",
                ),
                (
                    "images/logo.png",
                    vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A],
                    "image/png",
                ),
                (
                    "data/config.json",
                    b"{\"name\": \"test\", \"version\": \"1.0\"}".to_vec(),
                    "application/json",
                ),
            ];

            for (file_id, data, content_type) in files {
                let result = backend
                    .upload(bucket, file_id, data.clone(), Some(content_type))
                    .await;
                assert!(
                    result.is_ok(),
                    "Upload {} should succeed: {:?}",
                    file_id,
                    result.err()
                );

                // 验证可以下载
                let downloaded = backend.download(bucket, file_id).await.unwrap();
                assert_eq!(downloaded, data);

                println!("✅ 持久化文件: {}/{}", bucket, file_id);
            }
        }

        #[tokio::test]
        #[ignore = "Requires MinIO running"]
        async fn test_s3_multipart_upload() {
            let backend = create_test_backend();
            backend.init().await.expect("Failed to init S3");

            let bucket = "test-bucket";
            let file_id = format!("test-multipart-{}.bin", chrono::Utc::now().timestamp());

            // 初始化分片上传
            let upload_id = backend
                .init_multipart(bucket, &file_id, Some("application/octet-stream"))
                .await;
            assert!(
                upload_id.is_ok(),
                "S3 init multipart should succeed: {:?}",
                upload_id.err()
            );
            let upload_id = upload_id.unwrap();

            // 上传分片 (S3 最小分片大小是 5MB，测试时用小文件)
            let part1_data = vec![0xABu8; 5 * 1024 * 1024]; // 5MB
            let part1 = backend
                .upload_part(bucket, &file_id, &upload_id, 1, part1_data)
                .await;
            assert!(
                part1.is_ok(),
                "S3 part upload should succeed: {:?}",
                part1.err()
            );

            // 完成分片上传
            let parts = vec![part1.unwrap()];
            let complete_result = backend
                .complete_multipart(bucket, &file_id, &upload_id, parts)
                .await;
            assert!(
                complete_result.is_ok(),
                "S3 complete multipart should succeed: {:?}",
                complete_result.err()
            );

            // 清理
            let _ = backend.delete(bucket, &file_id).await;
        }

        /// 使用真实 PPT 文件测试分片上传
        /// 文件: /Users/tianlan/Downloads/pk2crtvwv3wudbl.pptx (22MB)
        #[tokio::test]
        #[ignore = "Requires MinIO running and real file"]
        async fn test_s3_multipart_upload_real_pptx() {
            use tokio::io::AsyncReadExt;

            let backend = create_test_backend();
            backend.init().await.expect("Failed to init S3");

            let bucket = "test-bucket";
            let source_path = "/Users/tianlan/Downloads/pk2crtvwv3wudbl.pptx";
            let file_id = "presentations/pk2crtvwv3wudbl.pptx";

            // 读取文件
            let file_data = tokio::fs::read(source_path)
                .await
                .expect("Failed to read source file");
            let total_size = file_data.len();
            println!(
                "📁 文件大小: {} bytes ({:.2} MB)",
                total_size,
                total_size as f64 / 1024.0 / 1024.0
            );

            // 分片大小: 5MB (S3 最小分片大小)
            let chunk_size = 5 * 1024 * 1024;
            let num_parts = (total_size + chunk_size - 1) / chunk_size;
            println!(
                "📦 分片数量: {} (每片 {}MB)",
                num_parts,
                chunk_size / 1024 / 1024
            );

            // 初始化分片上传
            let upload_id = backend
                .init_multipart(
                    bucket,
                    file_id,
                    Some(
                        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
                    ),
                )
                .await
                .expect("Failed to init multipart upload");
            println!("🚀 分片上传已初始化, upload_id: {}", upload_id);

            // 上传各个分片
            let mut parts = Vec::new();
            for part_num in 1..=num_parts {
                let start = (part_num - 1) * chunk_size;
                let end = std::cmp::min(start + chunk_size, total_size);
                let chunk = file_data[start..end].to_vec();

                println!(
                    "⬆️  上传分片 {}/{}: {} bytes",
                    part_num,
                    num_parts,
                    chunk.len()
                );

                let part = backend
                    .upload_part(bucket, file_id, &upload_id, part_num as i32, chunk)
                    .await
                    .expect(&format!("Failed to upload part {}", part_num));

                println!("✅ 分片 {} 完成, ETag: {}", part_num, part.etag);
                parts.push(part);
            }

            // 完成分片上传
            println!("🔄 完成分片上传...");
            let complete_result = backend
                .complete_multipart(bucket, file_id, &upload_id, parts)
                .await;
            assert!(
                complete_result.is_ok(),
                "Complete multipart should succeed: {:?}",
                complete_result.err()
            );

            let storage_result = complete_result.unwrap();
            println!("✅ 分片上传完成!");
            println!("   - 路径: {}", storage_result.path);
            println!("   - 大小: {} bytes", storage_result.size);
            println!("   - MD5: {}", storage_result.md5);

            // 验证文件大小
            assert_eq!(
                storage_result.size, total_size as u64,
                "Uploaded size should match"
            );

            // 下载并验证内容
            println!("⬇️  下载验证...");
            let downloaded = backend
                .download(bucket, file_id)
                .await
                .expect("Failed to download file");

            assert_eq!(downloaded.len(), total_size, "Downloaded size should match");
            assert_eq!(
                downloaded, file_data,
                "Downloaded content should match original"
            );

            println!("✅ 文件验证成功! 文件保留在 MinIO: {}/{}", bucket, file_id);
        }
    }

    /// Direct S3 (MinIO) 存储后端测试
    #[cfg(feature = "s3-storage")]
    mod direct_s3_storage {
        use mp_server::config::{BucketConfig, BucketPolicy, S3StorageConfig};
        use mp_server::storage::direct_s3::DirectS3StorageBackend;
        use mp_server::storage::traits::StorageBackend;

        fn create_test_backend() -> DirectS3StorageBackend {
            let config = S3StorageConfig {
                endpoint: std::env::var("S3_ENDPOINT")
                    .unwrap_or_else(|_| "http://localhost:9100".into()),
                region: "us-east-1".to_string(),
                access_key: std::env::var("S3_ACCESS_KEY").unwrap_or_else(|_| "minioadmin".into()),
                secret_key: std::env::var("S3_SECRET_KEY")
                    .unwrap_or_else(|_| "minioadmin123".into()),
                buckets: vec![BucketConfig {
                    name: "test-bucket".to_string(),
                    policy: BucketPolicy::Private,
                }],
                path_style: true,
            };
            DirectS3StorageBackend::new(config)
        }

        #[tokio::test]
        #[ignore = "Requires MinIO running"]
        async fn test_direct_s3_init() {
            let backend = create_test_backend();
            let result = backend.init().await;
            assert!(
                result.is_ok(),
                "DirectS3 init should succeed: {:?}",
                result.err()
            );
        }

        #[tokio::test]
        #[ignore = "Requires MinIO running"]
        async fn test_direct_s3_upload_and_download() {
            let backend = create_test_backend();
            backend.init().await.expect("Failed to init DirectS3");

            let bucket = "test-bucket";
            let file_id = format!("direct-test-file-{}.txt", chrono::Utc::now().timestamp());
            let data = b"Hello from DirectS3 test!".to_vec();

            let upload_result = backend
                .upload(bucket, &file_id, data.clone(), Some("text/plain"))
                .await;
            assert!(
                upload_result.is_ok(),
                "DirectS3 upload should succeed: {:?}",
                upload_result.err()
            );

            let download_result = backend.download(bucket, &file_id).await;
            assert!(
                download_result.is_ok(),
                "DirectS3 download should succeed: {:?}",
                download_result.err()
            );
            assert_eq!(download_result.unwrap(), data);
        }

        #[tokio::test]
        #[ignore = "Requires MinIO running"]
        async fn test_direct_s3_generate_presigned_urls() {
            let backend = create_test_backend();
            backend.init().await.expect("Failed to init DirectS3");

            let bucket = "test-bucket";
            let file_id = format!("direct-presigned-{}.bin", chrono::Utc::now().timestamp());

            let upload_url = backend
                .generate_presigned_upload_url(bucket, &file_id, 300)
                .await;
            assert!(
                upload_url.is_ok(),
                "DirectS3 presigned upload URL should succeed: {:?}",
                upload_url.err()
            );
            let upload_url = upload_url.unwrap();
            assert_eq!(upload_url.method, "PUT");
            assert!(!upload_url.url.is_empty());

            let download_url = backend
                .generate_presigned_download_url(bucket, &file_id, 300)
                .await;
            assert!(
                download_url.is_ok(),
                "DirectS3 presigned download URL should succeed: {:?}",
                download_url.err()
            );
            let download_url = download_url.unwrap();
            assert_eq!(download_url.method, "GET");
            assert!(!download_url.url.is_empty());
        }
    }
}
