#![allow(dead_code)]

//! 本地文件存储后端实现

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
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
}

impl LocalStorageBackend {
    /// 创建新的本地存储后端
    pub fn new(config: LocalStorageConfig) -> Self {
        Self {
            transfer_signer: None,
            base_path: PathBuf::from(&config.base_path),
            config,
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
    fn part_path(directory: &Path, part_number: i32) -> PathBuf {
        directory.join(format!("part_{part_number:05}"))
    }

    /// Binds an upload to its object key through a filesystem-safe directory name.
    fn scoped_parts_dir(upload_dir: &Path, file_id: &str) -> PathBuf {
        upload_dir.join(hex::encode(Sha256::digest(file_id.as_bytes())))
    }

    /// Finds a persisted multipart directory scoped to the requested bucket and object.
    async fn find_parts_dir(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
    ) -> Result<Option<PathBuf>, StorageError> {
        self.validate_bucket(bucket)?;
        if upload_id.len() != 32 || !upload_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Ok(None);
        }
        let directory = Self::scoped_parts_dir(&self.parts_dir(bucket, upload_id), file_id);
        match fs::symlink_metadata(&directory).await {
            Ok(metadata) => Ok(metadata.is_dir().then_some(directory)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Looks up an existing multipart directory for an upload or read operation.
    async fn require_parts_dir(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
    ) -> Result<PathBuf, StorageError> {
        self.find_parts_dir(bucket, file_id, upload_id)
            .await?
            .ok_or_else(|| StorageError::MultipartError("upload not found".into()))
    }

    /// Removes multipart files once, including when another request already removed them.
    async fn remove_parts_dir(directory: &Path) -> Result<(), StorageError> {
        match fs::remove_dir_all(directory).await {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => Ok(result?),
        }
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
        _content_type: Option<&str>,
    ) -> Result<String, StorageError> {
        self.validate_bucket(bucket)?;

        let upload_id = Uuid::new_v4().simple().to_string();

        fs::create_dir_all(self.bucket_path(bucket).join(".parts")).await?;
        let parts_dir = self.parts_dir(bucket, &upload_id);
        fs::create_dir(&parts_dir).await?;
        if let Err(error) = fs::create_dir(Self::scoped_parts_dir(&parts_dir, file_id)).await {
            if Self::remove_parts_dir(&parts_dir).await.is_err() {
                tracing::warn!("failed to remove an uninitialized multipart directory");
            }
            return Err(error.into());
        }
        tracing::debug!("initialized local multipart upload");
        Ok(upload_id)
    }

    async fn upload_part(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
        part_number: i32,
        data: Vec<u8>,
    ) -> Result<PartInfo, StorageError> {
        if !(1..=MAX_MULTIPART_PARTS).contains(&part_number) {
            return Err(StorageError::ValidationError("invalid part number".into()));
        }
        let directory = self.require_parts_dir(bucket, file_id, upload_id).await?;
        let path = Self::part_path(&directory, part_number);
        let pending = directory.join(format!(".part-{}.tmp", Uuid::new_v4().simple()));
        let write_result = async {
            fs::write(&pending, &data).await?;
            fs::rename(&pending, path).await
        }
        .await;
        if let Err(error) = write_result {
            if let Err(cleanup) = fs::remove_file(&pending).await {
                if cleanup.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!("failed to remove an unpublished local upload part");
                }
            }
            return Err(error.into());
        }
        let size = data.len() as u64;
        tracing::debug!(part_number, size, "uploaded local multipart part");
        Ok(PartInfo {
            part_number,
            etag: calculate_md5(&data),
            size,
        })
    }

    async fn complete_multipart(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
        parts: Vec<PartInfo>,
    ) -> Result<StorageResult, StorageError> {
        let parts_dir = self.require_parts_dir(bucket, file_id, upload_id).await?;

        // 验证分片完整性
        let mut sorted_parts = parts;
        sorted_parts.sort_by_key(|p| p.part_number);

        // 目标文件路径
        let file_path = self.file_path(bucket, file_id);
        self.ensure_dir(&file_path).await?;

        // 先验证所有分片存在，再写临时文件，最后 rename 到目标路径。
        // 这样缺分片、读写异常或请求取消时不会暴露半成品文件。
        for part in &sorted_parts {
            let part_path = Self::part_path(&parts_dir, part.part_number);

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
                let part_path = Self::part_path(&parts_dir, part.part_number);
                let data = fs::read(&part_path).await?;
                if (part.size != 0 && part.size != data.len() as u64)
                    || (!part.etag.is_empty()
                        && part.etag.trim_matches('"') != calculate_md5(&data))
                {
                    return Err(StorageError::PartReceiptMismatch);
                }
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

        // 最终文件提交成功后再清理分片目录与会话标记。
        Self::remove_parts_dir(&self.parts_dir(bucket, upload_id)).await?;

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
        file_id: &str,
        upload_id: &str,
    ) -> Result<(), StorageError> {
        if self
            .find_parts_dir(bucket, file_id, upload_id)
            .await?
            .is_some()
        {
            Self::remove_parts_dir(&self.parts_dir(bucket, upload_id)).await?;
        }
        tracing::debug!("aborted local multipart upload");
        Ok(())
    }

    async fn list_parts(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
    ) -> Result<Vec<PartInfo>, StorageError> {
        let directory = self.require_parts_dir(bucket, file_id, upload_id).await?;
        let mut entries = fs::read_dir(directory).await?;
        let mut parts = Vec::new();
        let mut buffer = vec![0; 8192];
        while let Some(entry) = entries.next_entry().await? {
            let name = entry.file_name();
            let number = name
                .to_str()
                .and_then(|name| name.strip_prefix("part_"))
                .filter(|part| part.len() == 5)
                .and_then(|part| part.parse::<i32>().ok())
                .filter(|part| (1..=MAX_MULTIPART_PARTS).contains(part));
            let Some(part_number) = number else {
                continue;
            };
            let mut file = File::open(entry.path()).await?;
            let mut hash = md5::Context::new();
            let mut size = 0;
            loop {
                let n = file.read(&mut buffer).await?;
                if n == 0 {
                    break;
                }
                hash.consume(&buffer[..n]);
                size += n as u64;
            }
            parts.push(PartInfo {
                part_number,
                etag: format!("{:x}", hash.finalize()),
                size,
            });
        }
        parts.sort_unstable_by_key(|part| part.part_number);
        Ok(parts)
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

    /// Changing an uploaded part invalidates an earlier completion receipt.
    #[tokio::test]
    async fn should_reject_a_local_part_replaced_after_its_receipt_was_read() {
        // given
        let scratch = TempDir::new().unwrap();
        let storage =
            LocalStorageBackend::new(create_test_config(scratch.path().to_str().unwrap()));
        let upload = storage
            .init_multipart("test", "part.dat", None)
            .await
            .unwrap();
        let first = storage
            .upload_part("test", "part.dat", &upload, 1, b"old".to_vec())
            .await
            .unwrap();
        let current = storage
            .upload_part("test", "part.dat", &upload, 1, b"new".to_vec())
            .await
            .unwrap();

        // when
        let result = storage
            .complete_multipart("test", "part.dat", &upload, vec![first])
            .await;

        // then
        assert!(
            result.is_err(),
            "replaced part must invalidate the previous receipt"
        );
        assert!(!storage.exists("test", "part.dat").await.unwrap());
        let listed = storage
            .list_parts("test", "part.dat", &upload)
            .await
            .unwrap();
        assert_eq!(listed[0].etag, current.etag);
    }

    /// The second backend instance can continue and complete the same multipart upload.
    #[tokio::test]
    async fn should_resume_a_multipart_upload_after_reopening_local_storage() {
        // given
        let scratch = TempDir::new().unwrap();
        let config = create_test_config(scratch.path().to_str().unwrap());
        let original = LocalStorageBackend::new(config.clone());
        let upload = original
            .init_multipart("test", "file.dat", None)
            .await
            .unwrap();
        let second = original
            .upload_part("test", "file.dat", &upload, 2, b"tail".to_vec())
            .await
            .unwrap();
        drop(original);
        let reopened = LocalStorageBackend::new(config);

        // when
        let restored = reopened
            .list_parts("test", "file.dat", &upload)
            .await
            .unwrap();

        // then
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].part_number, 2);
        assert_eq!(restored[0].etag, second.etag);
        assert_eq!(restored[0].size, second.size);
        reopened
            .upload_part("test", "file.dat", &upload, 1, b"head".to_vec())
            .await
            .unwrap();
        let parts = reopened
            .list_parts("test", "file.dat", &upload)
            .await
            .unwrap();
        reopened
            .complete_multipart("test", "file.dat", &upload, parts)
            .await
            .unwrap();
        assert_eq!(
            reopened.download("test", "file.dat").await.unwrap(),
            b"headtail"
        );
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
