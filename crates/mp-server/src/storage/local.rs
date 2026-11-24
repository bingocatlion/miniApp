#![allow(dead_code)]

//! 本地文件存储后端实现

use async_trait::async_trait;
use moka::sync::Cache;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::fs::{self, File};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader};
use uuid::Uuid;

use super::error::StorageError;
use super::signing::TransferSigner;
use super::traits::StorageBackend;
use super::types::*;
use super::utils::{calculate_md5, generate_hash_path};
use crate::config::LocalStorageConfig;

/// 本地存储后端
pub struct LocalStorageBackend {
    transfer_signer: Option<Arc<TransferSigner>>,
    /// 存储基础路径
    base_path: PathBuf,
    /// 配置
    config: LocalStorageConfig,
    /// 分片上传状态缓存 (30分钟TTL, 最大1万条目)
    multipart_uploads: Arc<Cache<String, MultipartUploadState>>,
}

/// 分片上传状态
#[derive(Debug, Clone)]
struct MultipartUploadState {
    bucket: String,
    file_id: String,
    content_type: Option<String>,
    parts: Vec<PartInfo>,
    created_at: chrono::DateTime<chrono::Utc>,
}

impl LocalStorageBackend {
    /// 创建新的本地存储后端
    pub fn new(config: LocalStorageConfig) -> Self {
        // 创建缓存: 30分钟TTL, 最大1万条目
        let cache: Cache<String, MultipartUploadState> = Cache::builder()
            .time_to_live(Duration::from_secs(30 * 60))
            .max_capacity(10_000)
            .build();

        Self {
            transfer_signer: None,
            base_path: PathBuf::from(&config.base_path),
            config,
            multipart_uploads: Arc::new(cache),
        }
    }

    /// Attaches the signer for HTTP transfers handled by mp-server.
    pub(super) fn with_transfer_signer(mut self, signer: Option<Arc<TransferSigner>>) -> Self {
        self.transfer_signer = signer;
        self
    }

    /// 获取桶的路径
    fn bucket_path(&self, bucket: &str) -> PathBuf {
        self.base_path.join(bucket)
    }

    /// 获取文件的完整路径
    fn file_path(&self, bucket: &str, file_id: &str) -> PathBuf {
        self.bucket_path(bucket).join(generate_hash_path(file_id))
    }

    /// 获取分片临时目录
    fn parts_dir(&self, bucket: &str, upload_id: &str) -> PathBuf {
        self.bucket_path(bucket).join(".parts").join(upload_id)
    }

    /// 获取分片文件路径
    fn part_path(&self, bucket: &str, upload_id: &str, part_number: i32) -> PathBuf {
        self.parts_dir(bucket, upload_id)
            .join(format!("part_{:05}", part_number))
    }

    /// 确保目录存在
    async fn ensure_dir(&self, path: &Path) -> Result<(), StorageError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).await?;
        }
        Ok(())
    }

    /// 验证桶是否存在
    fn validate_bucket(&self, bucket: &str) -> Result<(), StorageError> {
        if !self.config.buckets.iter().any(|b| b.name == bucket) {
            return Err(StorageError::BucketNotFound(bucket.to_string()));
        }
        Ok(())
    }
}

#[async_trait]
impl StorageBackend for LocalStorageBackend {
    /// Returns the signer configured for this file backend.
    fn transfer_signer(&self) -> Option<&TransferSigner> {
        self.transfer_signer.as_deref()
    }

    async fn init(&self) -> Result<(), StorageError> {
        // 创建基础目录
        fs::create_dir_all(&self.base_path).await?;

        // 创建所有配置的桶目录
        for bucket in &self.config.buckets {
            let bucket_path = self.bucket_path(&bucket.name);
            fs::create_dir_all(&bucket_path).await?;

            // 创建分片临时目录
            fs::create_dir_all(bucket_path.join(".parts")).await?;
        }

        log::info!("Local storage initialized at: {:?}", self.base_path);
        Ok(())
    }

    async fn upload(
        &self,
        bucket: &str,
        file_id: &str,
        data: Vec<u8>,
        _content_type: Option<&str>,
    ) -> Result<StorageResult, StorageError> {
        self.validate_bucket(bucket)?;

        let file_path = self.file_path(bucket, file_id);
        self.ensure_dir(&file_path).await?;

        // 计算 MD5
        let md5 = calculate_md5(&data);
        let size = data.len() as u64;

        // 写入文件
        fs::write(&file_path, &data).await?;

        log::debug!(
            "Uploaded file to {:?}, size: {}, md5: {}",
            file_path,
            size,
            md5
        );

        Ok(StorageResult {
            path: file_path.to_string_lossy().to_string(),
            size,
            md5: md5.clone(),
            etag: Some(md5),
        })
    }

    async fn upload_stream(
        &self,
        bucket: &str,
        file_id: &str,
        mut reader: Box<dyn AsyncRead + Send + Unpin>,
        _size: u64,
        _content_type: Option<&str>,
    ) -> Result<StorageResult, StorageError> {
        self.validate_bucket(bucket)?;

        let file_path = self.file_path(bucket, file_id);
        self.ensure_dir(&file_path).await?;

        // 创建输出文件
        let mut file = File::create(&file_path).await?;

        // 流式写入并计算 MD5
        let mut context = md5::Context::new();
        let mut total_size = 0u64;
        let mut buffer = vec![0u8; 8192];

        loop {
            let n = reader.read(&mut buffer).await?;
            if n == 0 {
                break;
            }
            context.consume(&buffer[..n]);
            file.write_all(&buffer[..n]).await?;
            total_size += n as u64;
        }

        file.flush().await?;

        let md5 = format!("{:x}", context.finalize());

        log::debug!(
            "Stream uploaded file to {:?}, size: {}, md5: {}",
            file_path,
            total_size,
            md5
        );

        Ok(StorageResult {
            path: file_path.to_string_lossy().to_string(),
            size: total_size,
            md5: md5.clone(),
            etag: Some(md5),
        })
    }

    async fn download(&self, bucket: &str, file_id: &str) -> Result<Vec<u8>, StorageError> {
        self.validate_bucket(bucket)?;

        let file_path = self.file_path(bucket, file_id);

        if !file_path.exists() {
            return Err(StorageError::NotFound(file_id.to_string()));
        }

        let data = fs::read(&file_path).await?;
        Ok(data)
    }

    async fn download_stream(
        &self,
        bucket: &str,
        file_id: &str,
    ) -> Result<Box<dyn AsyncRead + Send + Unpin>, StorageError> {
        self.validate_bucket(bucket)?;

        let file_path = self.file_path(bucket, file_id);

        if !file_path.exists() {
            return Err(StorageError::NotFound(file_id.to_string()));
        }

        let file = File::open(&file_path).await?;
        Ok(Box::new(BufReader::new(file)))
    }

    async fn download_range(
        &self,
        bucket: &str,
        file_id: &str,
        start: u64,
        end: Option<u64>,
    ) -> Result<RangeDownloadResult, StorageError> {
        self.validate_bucket(bucket)?;

        let file_path = self.file_path(bucket, file_id);

        if !file_path.exists() {
            return Err(StorageError::NotFound(file_id.to_string()));
        }

        let mut file = File::open(&file_path).await?;
        let metadata = file.metadata().await?;
        let total_size = metadata.len();

        let end = super::utils::inclusive_range_end(total_size, start, end)?;
        let content_length = end - start + 1;

        // Seek 到起始位置
        file.seek(std::io::SeekFrom::Start(start)).await?;

        // 创建一个限制读取长度的包装器
        let limited_reader = file.take(content_length);

        Ok(RangeDownloadResult {
            stream: Box::new(limited_reader),
            content_length,
            start,
            end,
            total_size,
        })
    }

    async fn delete(&self, bucket: &str, file_id: &str) -> Result<(), StorageError> {
        self.validate_bucket(bucket)?;

        let file_path = self.file_path(bucket, file_id);

        if file_path.exists() {
            fs::remove_file(&file_path).await?;
            log::debug!("Deleted file: {:?}", file_path);
        }

        Ok(())
    }

    async fn exists(&self, bucket: &str, file_id: &str) -> Result<bool, StorageError> {
        self.validate_bucket(bucket)?;

        let file_path = self.file_path(bucket, file_id);
        Ok(file_path.exists())
    }

    async fn get_size(&self, bucket: &str, file_id: &str) -> Result<u64, StorageError> {
        self.validate_bucket(bucket)?;

        let file_path = self.file_path(bucket, file_id);

        if !file_path.exists() {
            return Err(StorageError::NotFound(file_id.to_string()));
        }

        let metadata = fs::metadata(&file_path).await?;
        Ok(metadata.len())
    }

    async fn get_metadata(
        &self,
        bucket: &str,
        file_id: &str,
    ) -> Result<FileMetadata, StorageError> {
        self.validate_bucket(bucket)?;

        let file_path = self.file_path(bucket, file_id);

        if !file_path.exists() {
            return Err(StorageError::NotFound(file_id.to_string()));
        }

        let metadata = fs::metadata(&file_path).await?;
        let modified = metadata
            .modified()
            .ok()
            .map(chrono::DateTime::<chrono::Utc>::from);

        Ok(FileMetadata {
            size: metadata.len(),
            content_type: None, // 本地存储不保存 content_type
            last_modified: modified,
            etag: None,
            custom: std::collections::HashMap::new(),
        })
    }

    // ========================================================================
    // 分片上传实现
    // ========================================================================

    async fn init_multipart(
        &self,
        bucket: &str,
        file_id: &str,
        content_type: Option<&str>,
    ) -> Result<String, StorageError> {
        self.validate_bucket(bucket)?;

        let upload_id = Uuid::new_v4().to_string().replace("-", "");

        // 创建分片目录
        let parts_dir = self.parts_dir(bucket, &upload_id);
        fs::create_dir_all(&parts_dir).await?;

        // 保存状态
        let state = MultipartUploadState {
            bucket: bucket.to_string(),
            file_id: file_id.to_string(),
            content_type: content_type.map(|s| s.to_string()),
            parts: Vec::new(),
            created_at: chrono::Utc::now(),
        };

        self.multipart_uploads.insert(upload_id.clone(), state);

        log::debug!("Initialized multipart upload: {}", upload_id);
        Ok(upload_id)
    }

    async fn upload_part(
        &self,
        bucket: &str,
        _file_id: &str,
        upload_id: &str,
        part_number: i32,
        data: Vec<u8>,
    ) -> Result<PartInfo, StorageError> {
        self.validate_bucket(bucket)?;

        // 验证上传存在
        if self.multipart_uploads.get(upload_id).is_none() {
            return Err(StorageError::MultipartError(format!(
                "Upload {} not found",
                upload_id
            )));
        }

        let part_path = self.part_path(bucket, upload_id, part_number);
        self.ensure_dir(&part_path).await?;

        // 计算 MD5
        let md5 = calculate_md5(&data);
        let size = data.len() as u64;

        // 写入分片
        fs::write(&part_path, &data).await?;

        let part_info = PartInfo {
            part_number,
            etag: md5,
            size,
        };

        // 更新状态
        if let Some(mut state) = self.multipart_uploads.get(upload_id) {
            // 移除旧的同一分片（如果存在）
            state.parts.retain(|p| p.part_number != part_number);
            state.parts.push(part_info.clone());
            state.parts.sort_by_key(|p| p.part_number);
            self.multipart_uploads.insert(upload_id.to_string(), state);
        }

        log::debug!("Uploaded part {} for upload {}", part_number, upload_id);
        Ok(part_info)
    }

    async fn complete_multipart(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
        parts: Vec<PartInfo>,
    ) -> Result<StorageResult, StorageError> {
        self.validate_bucket(bucket)?;

        // 获取上传状态。只有最终文件原子提交成功后才移除状态，避免失败完成请求
        // 留下不可继续取消或重试的半完成分片上传。
        let _state = self.multipart_uploads.get(upload_id).ok_or_else(|| {
            StorageError::MultipartError(format!("Upload {} not found", upload_id))
        })?;

        // 验证分片完整性
        let mut sorted_parts = parts;
        sorted_parts.sort_by_key(|p| p.part_number);

        // 目标文件路径
        let file_path = self.file_path(bucket, file_id);
        self.ensure_dir(&file_path).await?;

        // 先验证所有分片存在，再写临时文件，最后 rename 到目标路径。
        // 这样缺分片、读写异常或请求取消时不会暴露半成品文件。
        for part in &sorted_parts {
            let part_path = self.part_path(bucket, upload_id, part.part_number);

            if !part_path.exists() {
                return Err(StorageError::PartNotFound {
                    upload_id: upload_id.to_string(),
                    part_number: part.part_number,
                });
            }
        }

        let final_name = file_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("file");
        let tmp_path = file_path.with_file_name(format!(".{}.{}.tmp", final_name, upload_id));
        if tmp_path.exists() {
            fs::remove_file(&tmp_path).await?;
        }

        let merge_result: Result<(u64, String), StorageError> = async {
            let mut output = File::create(&tmp_path).await?;
            let mut context = md5::Context::new();
            let mut total_size = 0u64;

            for part in &sorted_parts {
                let part_path = self.part_path(bucket, upload_id, part.part_number);
                let data = fs::read(&part_path).await?;
                context.consume(&data);
                output.write_all(&data).await?;
                total_size += data.len() as u64;
            }

            output.flush().await?;
            Ok((total_size, format!("{:x}", context.finalize())))
        }
        .await;

        let (total_size, md5) = match merge_result {
            Ok(result) => result,
            Err(err) => {
                let _ = fs::remove_file(&tmp_path).await;
                return Err(err);
            }
        };

        if let Err(err) = fs::rename(&tmp_path, &file_path).await {
            let _ = fs::remove_file(&tmp_path).await;
            return Err(err.into());
        }

        // 最终文件提交成功后再移除上传状态。
        self.multipart_uploads.remove(upload_id);

        // 清理分片目录
        let parts_dir = self.parts_dir(bucket, upload_id);
        if parts_dir.exists() {
            fs::remove_dir_all(&parts_dir).await?;
        }

        log::info!(
            "Completed multipart upload {}, file: {}, size: {}, parts: {}",
            upload_id,
            file_id,
            total_size,
            sorted_parts.len()
        );

        Ok(StorageResult {
            path: file_path.to_string_lossy().to_string(),
            size: total_size,
            md5: md5.clone(),
            etag: Some(md5),
        })
    }

    async fn abort_multipart(
        &self,
        bucket: &str,
        _file_id: &str,
        upload_id: &str,
    ) -> Result<(), StorageError> {
        self.validate_bucket(bucket)?;

        // 移除状态
        self.multipart_uploads.remove(upload_id);

        // 清理分片目录
        let parts_dir = self.parts_dir(bucket, upload_id);
        if parts_dir.exists() {
            fs::remove_dir_all(&parts_dir).await?;
        }

        log::debug!("Aborted multipart upload: {}", upload_id);
        Ok(())
    }

    async fn list_parts(
        &self,
        bucket: &str,
        _file_id: &str,
        upload_id: &str,
    ) -> Result<Vec<PartInfo>, StorageError> {
        self.validate_bucket(bucket)?;

        if let Some(state) = self.multipart_uploads.get(upload_id) {
            Ok(state.parts.clone())
        } else {
            Err(StorageError::MultipartError(format!(
                "Upload {} not found",
                upload_id
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn create_test_config(base_path: &str) -> LocalStorageConfig {
        LocalStorageConfig {
            base_path: base_path.to_string(),
            buckets: vec![crate::config::BucketConfig {
                name: "test".to_string(),
                policy: crate::config::BucketPolicy::Private,
            }],
        }
    }

    #[tokio::test]
    async fn test_upload_and_download() {
        let temp_dir = TempDir::new().unwrap();
        let config = create_test_config(temp_dir.path().to_str().unwrap());
        let storage = LocalStorageBackend::new(config);

        storage.init().await.unwrap();

        let data = b"Hello, World!".to_vec();
        let result = storage
            .upload("test", "test-file", data.clone(), None)
            .await
            .unwrap();

        assert_eq!(result.size, 13);

        let downloaded = storage.download("test", "test-file").await.unwrap();
        assert_eq!(downloaded, data);
    }

    #[tokio::test]
    async fn test_exists() {
        let temp_dir = TempDir::new().unwrap();
        let config = create_test_config(temp_dir.path().to_str().unwrap());
        let storage = LocalStorageBackend::new(config);

        storage.init().await.unwrap();

        assert!(!storage.exists("test", "nonexistent").await.unwrap());

        storage
            .upload("test", "exists-test", vec![1, 2, 3], None)
            .await
            .unwrap();
        assert!(storage.exists("test", "exists-test").await.unwrap());
    }

    #[tokio::test]
    async fn test_delete() {
        let temp_dir = TempDir::new().unwrap();
        let config = create_test_config(temp_dir.path().to_str().unwrap());
        let storage = LocalStorageBackend::new(config);

        storage.init().await.unwrap();

        storage
            .upload("test", "delete-test", vec![1, 2, 3], None)
            .await
            .unwrap();
        assert!(storage.exists("test", "delete-test").await.unwrap());

        storage.delete("test", "delete-test").await.unwrap();
        assert!(!storage.exists("test", "delete-test").await.unwrap());
    }

    #[tokio::test]
    async fn test_multipart_upload() {
        let temp_dir = TempDir::new().unwrap();
        let config = create_test_config(temp_dir.path().to_str().unwrap());
        let storage = LocalStorageBackend::new(config);

        storage.init().await.unwrap();

        // 初始化分片上传
        let upload_id = storage
            .init_multipart("test", "multipart-test", None)
            .await
            .unwrap();

        // 上传分片
        let part1 = storage
            .upload_part("test", "multipart-test", &upload_id, 1, vec![1, 2, 3])
            .await
            .unwrap();
        let part2 = storage
            .upload_part("test", "multipart-test", &upload_id, 2, vec![4, 5, 6])
            .await
            .unwrap();

        // 完成上传
        let result = storage
            .complete_multipart("test", "multipart-test", &upload_id, vec![part1, part2])
            .await
            .unwrap();

        assert_eq!(result.size, 6);

        // 验证文件内容
        let downloaded = storage.download("test", "multipart-test").await.unwrap();
        assert_eq!(downloaded, vec![1, 2, 3, 4, 5, 6]);
    }

    #[tokio::test]
    async fn test_complete_multipart_missing_part_keeps_upload_abortable_without_final_file() {
        let temp_dir = TempDir::new().unwrap();
        let config = create_test_config(temp_dir.path().to_str().unwrap());
        let storage = LocalStorageBackend::new(config);

        storage.init().await.unwrap();

        let upload_id = storage
            .init_multipart("test", "multipart-missing-part", None)
            .await
            .unwrap();

        let part1 = storage
            .upload_part(
                "test",
                "multipart-missing-part",
                &upload_id,
                1,
                vec![1, 2, 3],
            )
            .await
            .unwrap();

        let missing_part = PartInfo {
            part_number: 2,
            etag: "missing".to_string(),
            size: 3,
        };

        let result = storage
            .complete_multipart(
                "test",
                "multipart-missing-part",
                &upload_id,
                vec![part1, missing_part],
            )
            .await;

        assert!(result.is_err());
        assert!(!storage
            .exists("test", "multipart-missing-part")
            .await
            .unwrap());

        let parts = storage
            .list_parts("test", "multipart-missing-part", &upload_id)
            .await
            .unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].part_number, 1);

        storage
            .abort_multipart("test", "multipart-missing-part", &upload_id)
            .await
            .unwrap();

        assert!(storage
            .list_parts("test", "multipart-missing-part", &upload_id)
            .await
            .is_err());
    }
}
