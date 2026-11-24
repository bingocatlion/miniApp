//! Direct S3 存储后端实现
//!
//! 直连模式：客户端直接上传到 S3，通过预签名 URL

use async_trait::async_trait;
use aws_sdk_s3::{
    config::{BehaviorVersion, Builder, Credentials, Region},
    presigning::PresigningConfig,
    primitives::ByteStream,
    types::{CompletedMultipartUpload, CompletedPart},
    Client,
};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};

use super::error::StorageError;
use super::traits::StorageBackend;
use super::types::*;
use crate::config::S3StorageConfig;

/// Direct S3 存储后端
///
/// 直连模式：客户端 -> S3 (通过预签名 URL)
pub struct DirectS3StorageBackend {
    client: Client,
    config: S3StorageConfig,
}

impl DirectS3StorageBackend {
    /// 创建新的 Direct S3 存储后端
    pub fn new(config: S3StorageConfig) -> Self {
        let credentials = Credentials::new(
            config.access_key.expose(),
            config.secret_key.expose(),
            None,
            None,
            "static",
        );

        let s3_config = Builder::new()
            .behavior_version(BehaviorVersion::latest())
            .endpoint_url(&config.endpoint)
            .region(Region::new(config.region.clone()))
            .credentials_provider(credentials)
            .force_path_style(config.path_style)
            .build();

        let client = Client::from_conf(s3_config);

        Self { client, config }
    }

    /// 验证桶是否存在
    fn validate_bucket(&self, bucket: &str) -> Result<(), StorageError> {
        if !self.config.buckets.iter().any(|b| b.name == bucket) {
            return Err(StorageError::BucketNotFound(bucket.to_string()));
        }
        Ok(())
    }

    /// 计算 MD5
    fn calculate_md5(data: &[u8]) -> String {
        format!("{:x}", md5::compute(data))
    }
}

#[async_trait]
impl StorageBackend for DirectS3StorageBackend {
    async fn init(&self) -> Result<(), StorageError> {
        // 确保所有配置的桶存在
        for bucket_config in &self.config.buckets {
            let bucket_name = &bucket_config.name;
            let head_result = self.client.head_bucket().bucket(bucket_name).send().await;

            if let Err(head_err) = head_result {
                log::warn!(
                    "head_bucket failed for {} in init, trying create_bucket: {:?}",
                    bucket_name,
                    head_err
                );

                let create_result = self.client.create_bucket().bucket(bucket_name).send().await;
                if let Err(create_err) = create_result {
                    // MinIO/S3 兼容场景下 create_bucket 可能返回已存在或区域差异类错误，
                    // 这里进行二次探测，若桶可访问则认为初始化成功。
                    let recheck = self.client.head_bucket().bucket(bucket_name).send().await;
                    if let Err(recheck_err) = recheck {
                        return Err(StorageError::S3Error(format!(
                            "failed to ensure bucket '{}' exists: head_err={:?}, create_err={:?}, recheck_err={:?}",
                            bucket_name, head_err, create_err, recheck_err
                        )));
                    }

                    log::info!(
                        "create_bucket returned error but bucket is accessible after recheck: {}",
                        bucket_name
                    );
                } else {
                    log::info!("Created S3 bucket: {}", bucket_name);
                }
            }
        }
        Ok(())
    }

    async fn upload(
        &self,
        bucket: &str,
        file_id: &str,
        data: Vec<u8>,
        content_type: Option<&str>,
    ) -> Result<StorageResult, StorageError> {
        self.validate_bucket(bucket)?;

        let md5 = Self::calculate_md5(&data);
        let size = data.len() as u64;

        let mut put_object = self
            .client
            .put_object()
            .bucket(bucket)
            .key(file_id)
            .body(ByteStream::from(data));

        if let Some(ct) = content_type {
            put_object = put_object.content_type(ct);
        }

        let result = put_object
            .send()
            .await
            .map_err(|e| StorageError::S3Error(e.to_string()))?;

        Ok(StorageResult {
            path: format!("{}/{}", bucket, file_id),
            size,
            md5,
            etag: result.e_tag().map(|s| s.trim_matches('"').to_string()),
        })
    }

    async fn upload_stream(
        &self,
        bucket: &str,
        file_id: &str,
        mut reader: Box<dyn AsyncRead + Send + Unpin>,
        size: u64,
        content_type: Option<&str>,
    ) -> Result<StorageResult, StorageError> {
        self.validate_bucket(bucket)?;

        let mut data = Vec::with_capacity(size as usize);
        reader
            .read_to_end(&mut data)
            .await
            .map_err(StorageError::Io)?;

        self.upload(bucket, file_id, data, content_type).await
    }

    async fn download(&self, bucket: &str, file_id: &str) -> Result<Vec<u8>, StorageError> {
        self.validate_bucket(bucket)?;

        let result = self
            .client
            .get_object()
            .bucket(bucket)
            .key(file_id)
            .send()
            .await
            .map_err(|e| {
                if e.to_string().contains("NoSuchKey") {
                    StorageError::NotFound(format!("{}/{}", bucket, file_id))
                } else {
                    StorageError::S3Error(e.to_string())
                }
            })?;

        let data = result
            .body
            .collect()
            .await
            .map_err(|e| StorageError::S3Error(e.to_string()))?;

        Ok(data.into_bytes().to_vec())
    }

    async fn download_stream(
        &self,
        bucket: &str,
        file_id: &str,
    ) -> Result<Box<dyn AsyncRead + Send + Unpin>, StorageError> {
        self.validate_bucket(bucket)?;

        let result = self
            .client
            .get_object()
            .bucket(bucket)
            .key(file_id)
            .send()
            .await
            .map_err(|e| {
                if e.to_string().contains("NoSuchKey") {
                    StorageError::NotFound(format!("{}/{}", bucket, file_id))
                } else {
                    StorageError::S3Error(e.to_string())
                }
            })?;

        Ok(Box::new(result.body.into_async_read()))
    }

    async fn download_range(
        &self,
        bucket: &str,
        file_id: &str,
        start: u64,
        end: Option<u64>,
    ) -> Result<RangeDownloadResult, StorageError> {
        self.validate_bucket(bucket)?;

        let head = self
            .client
            .head_object()
            .bucket(bucket)
            .key(file_id)
            .send()
            .await
            .map_err(|e| StorageError::S3Error(e.to_string()))?;

        let total_size = head.content_length().unwrap_or(0) as u64;
        let end = end.unwrap_or(total_size.saturating_sub(1));

        let range = format!("bytes={}-{}", start, end);

        let result = self
            .client
            .get_object()
            .bucket(bucket)
            .key(file_id)
            .range(&range)
            .send()
            .await
            .map_err(|e| StorageError::S3Error(e.to_string()))?;

        let content_length = result.content_length().unwrap_or(0) as u64;

        Ok(RangeDownloadResult {
            stream: Box::new(result.body.into_async_read()),
            content_length,
            start,
            end,
            total_size,
        })
    }

    async fn delete(&self, bucket: &str, file_id: &str) -> Result<(), StorageError> {
        self.validate_bucket(bucket)?;

        self.client
            .delete_object()
            .bucket(bucket)
            .key(file_id)
            .send()
            .await
            .map_err(|e| StorageError::S3Error(e.to_string()))?;

        Ok(())
    }

    async fn exists(&self, bucket: &str, file_id: &str) -> Result<bool, StorageError> {
        self.validate_bucket(bucket)?;

        let result = self
            .client
            .head_object()
            .bucket(bucket)
            .key(file_id)
            .send()
            .await;

        Ok(result.is_ok())
    }

    async fn get_size(&self, bucket: &str, file_id: &str) -> Result<u64, StorageError> {
        self.validate_bucket(bucket)?;

        let result = self
            .client
            .head_object()
            .bucket(bucket)
            .key(file_id)
            .send()
            .await
            .map_err(|e| StorageError::S3Error(e.to_string()))?;

        Ok(result.content_length().unwrap_or(0) as u64)
    }

    async fn get_metadata(
        &self,
        bucket: &str,
        file_id: &str,
    ) -> Result<FileMetadata, StorageError> {
        self.validate_bucket(bucket)?;

        let result = self
            .client
            .head_object()
            .bucket(bucket)
            .key(file_id)
            .send()
            .await
            .map_err(|e| StorageError::S3Error(e.to_string()))?;

        Ok(FileMetadata {
            size: result.content_length().unwrap_or(0) as u64,
            content_type: result.content_type().map(|s| s.to_string()),
            etag: result.e_tag().map(|s| s.trim_matches('"').to_string()),
            last_modified: result
                .last_modified()
                .map(|dt| chrono::DateTime::from_timestamp(dt.secs(), 0).unwrap_or_default()),
            custom: std::collections::HashMap::new(),
        })
    }

    // ========================================================================
    // 分片上传相关方法
    // ========================================================================

    async fn init_multipart(
        &self,
        bucket: &str,
        file_id: &str,
        content_type: Option<&str>,
    ) -> Result<String, StorageError> {
        self.validate_bucket(bucket)?;

        let mut request = self
            .client
            .create_multipart_upload()
            .bucket(bucket)
            .key(file_id);

        if let Some(ct) = content_type {
            request = request.content_type(ct);
        }

        let result = request
            .send()
            .await
            .map_err(|e| StorageError::S3Error(e.to_string()))?;

        result
            .upload_id()
            .map(|s| s.to_string())
            .ok_or_else(|| StorageError::S3Error("No upload ID returned".into()))
    }

    async fn upload_part(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
        part_number: i32,
        data: Vec<u8>,
    ) -> Result<PartInfo, StorageError> {
        self.validate_bucket(bucket)?;

        let size = data.len() as u64;

        let result = self
            .client
            .upload_part()
            .bucket(bucket)
            .key(file_id)
            .upload_id(upload_id)
            .part_number(part_number)
            .body(ByteStream::from(data))
            .send()
            .await
            .map_err(|e| StorageError::S3Error(e.to_string()))?;

        Ok(PartInfo {
            part_number,
            etag: result
                .e_tag()
                .map(|s| s.trim_matches('"').to_string())
                .unwrap_or_default(),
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
        self.validate_bucket(bucket)?;

        let completed_parts: Vec<CompletedPart> = parts
            .iter()
            .map(|p| {
                CompletedPart::builder()
                    .part_number(p.part_number)
                    .e_tag(&p.etag)
                    .build()
            })
            .collect();

        let completed_upload = CompletedMultipartUpload::builder()
            .set_parts(Some(completed_parts))
            .build();

        let result = self
            .client
            .complete_multipart_upload()
            .bucket(bucket)
            .key(file_id)
            .upload_id(upload_id)
            .multipart_upload(completed_upload)
            .send()
            .await
            .map_err(|e| StorageError::S3Error(e.to_string()))?;

        let total_size: u64 = parts.iter().map(|p| p.size).sum();

        Ok(StorageResult {
            path: format!("{}/{}", bucket, file_id),
            size: total_size,
            md5: String::new(),
            etag: result.e_tag().map(|s| s.trim_matches('"').to_string()),
        })
    }

    async fn abort_multipart(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
    ) -> Result<(), StorageError> {
        self.validate_bucket(bucket)?;

        self.client
            .abort_multipart_upload()
            .bucket(bucket)
            .key(file_id)
            .upload_id(upload_id)
            .send()
            .await
            .map_err(|e| StorageError::S3Error(e.to_string()))?;

        Ok(())
    }

    async fn list_parts(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
    ) -> Result<Vec<PartInfo>, StorageError> {
        self.validate_bucket(bucket)?;

        let result = self
            .client
            .list_parts()
            .bucket(bucket)
            .key(file_id)
            .upload_id(upload_id)
            .send()
            .await
            .map_err(|e| StorageError::S3Error(e.to_string()))?;

        let parts = result
            .parts()
            .iter()
            .map(|p| PartInfo {
                part_number: p.part_number().unwrap_or(0),
                etag: p
                    .e_tag()
                    .map(|s| s.trim_matches('"').to_string())
                    .unwrap_or_default(),
                size: p.size().unwrap_or(0) as u64,
            })
            .collect();

        Ok(parts)
    }

    // ========================================================================
    // 预签名 URL 方法 (DirectS3 模式的核心功能)
    // ========================================================================

    async fn generate_presigned_upload_url(
        &self,
        bucket: &str,
        file_id: &str,
        expires_in: u64,
    ) -> Result<PresignedUrl, StorageError> {
        self.validate_bucket(bucket)?;

        let presigning_config = PresigningConfig::builder()
            .expires_in(Duration::from_secs(expires_in))
            .build()
            .map_err(|e| StorageError::PresignedUrlError(e.to_string()))?;

        let presigned_request = self
            .client
            .put_object()
            .bucket(bucket)
            .key(file_id)
            .presigned(presigning_config)
            .await
            .map_err(|e| StorageError::PresignedUrlError(e.to_string()))?;

        Ok(PresignedUrl {
            url: presigned_request.uri().to_string(),
            expires_at: (chrono::Utc::now() + chrono::Duration::seconds(expires_in as i64))
                .timestamp(),
            method: "PUT".to_string(),
        })
    }

    async fn generate_presigned_download_url(
        &self,
        bucket: &str,
        file_id: &str,
        expires_in: u64,
    ) -> Result<PresignedUrl, StorageError> {
        self.validate_bucket(bucket)?;

        let presigning_config = PresigningConfig::builder()
            .expires_in(Duration::from_secs(expires_in))
            .build()
            .map_err(|e| StorageError::PresignedUrlError(e.to_string()))?;

        let presigned_request = self
            .client
            .get_object()
            .bucket(bucket)
            .key(file_id)
            .presigned(presigning_config)
            .await
            .map_err(|e| StorageError::PresignedUrlError(e.to_string()))?;

        Ok(PresignedUrl {
            url: presigned_request.uri().to_string(),
            expires_at: (chrono::Utc::now() + chrono::Duration::seconds(expires_in as i64))
                .timestamp(),
            method: "GET".to_string(),
        })
    }

    async fn generate_presigned_part_url(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
        part_number: i32,
        expires_in: u64,
    ) -> Result<PresignedUrl, StorageError> {
        self.validate_bucket(bucket)?;

        let presigning_config = PresigningConfig::builder()
            .expires_in(Duration::from_secs(expires_in))
            .build()
            .map_err(|e| StorageError::PresignedUrlError(e.to_string()))?;

        let presigned_request = self
            .client
            .upload_part()
            .bucket(bucket)
            .key(file_id)
            .upload_id(upload_id)
            .part_number(part_number)
            .presigned(presigning_config)
            .await
            .map_err(|e| StorageError::PresignedUrlError(e.to_string()))?;

        Ok(PresignedUrl {
            url: presigned_request.uri().to_string(),
            expires_at: (chrono::Utc::now() + chrono::Duration::seconds(expires_in as i64))
                .timestamp(),
            method: "PUT".to_string(),
        })
    }
}
