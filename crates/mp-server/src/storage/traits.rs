#![allow(dead_code)]

//! 存储后端 Trait 定义

use async_trait::async_trait;
use tokio::io::AsyncRead;

use super::error::StorageError;
use super::signing::{required_signer, TransferOperation, TransferSigner};
use super::types::*;

/// 存储后端特征
///
/// 所有存储实现（本地、S3代理、S3直连）都需要实现此 trait
#[async_trait]
pub trait StorageBackend: Send + Sync {
    /// 初始化存储后端
    ///
    /// 创建必要的目录、检查权限等
    async fn init(&self) -> Result<(), StorageError>;

    /// 上传文件
    ///
    /// # Arguments
    /// * `bucket` - 存储桶名称
    /// * `file_id` - 文件ID
    /// * `data` - 文件数据
    /// * `content_type` - MIME 类型
    async fn upload(
        &self,
        bucket: &str,
        file_id: &str,
        data: Vec<u8>,
        content_type: Option<&str>,
    ) -> Result<StorageResult, StorageError>;

    /// 流式上传文件
    ///
    /// 用于大文件上传，避免将整个文件加载到内存
    async fn upload_stream(
        &self,
        bucket: &str,
        file_id: &str,
        reader: Box<dyn AsyncRead + Send + Unpin>,
        size: u64,
        content_type: Option<&str>,
    ) -> Result<StorageResult, StorageError>;

    /// 下载文件
    async fn download(&self, bucket: &str, file_id: &str) -> Result<Vec<u8>, StorageError>;

    /// 流式下载文件
    async fn download_stream(
        &self,
        bucket: &str,
        file_id: &str,
    ) -> Result<Box<dyn AsyncRead + Send + Unpin>, StorageError>;

    /// 下载字节范围，起止位置均包含。
    ///
    /// 结束位置超过文件长度时截至最后一个字节。空文件及不可满足的范围返回校验错误。
    async fn download_range(
        &self,
        bucket: &str,
        file_id: &str,
        start: u64,
        end: Option<u64>,
    ) -> Result<RangeDownloadResult, StorageError>;

    /// 删除文件
    async fn delete(&self, bucket: &str, file_id: &str) -> Result<(), StorageError>;

    /// 检查文件是否存在
    async fn exists(&self, bucket: &str, file_id: &str) -> Result<bool, StorageError>;

    /// 获取文件大小
    async fn get_size(&self, bucket: &str, file_id: &str) -> Result<u64, StorageError>;

    /// 获取文件元数据
    async fn get_metadata(&self, bucket: &str, file_id: &str)
        -> Result<FileMetadata, StorageError>;

    // ========================================================================
    // 分片上传相关方法
    // ========================================================================

    /// 初始化分片上传
    ///
    /// 返回上传ID
    async fn init_multipart(
        &self,
        bucket: &str,
        file_id: &str,
        content_type: Option<&str>,
    ) -> Result<String, StorageError>;

    /// 上传分片
    async fn upload_part(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
        part_number: i32,
        data: Vec<u8>,
    ) -> Result<PartInfo, StorageError>;

    /// 完成分片上传
    async fn complete_multipart(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
        parts: Vec<PartInfo>,
    ) -> Result<StorageResult, StorageError>;

    /// 取消分片上传。已经不存在的上传可重复取消。
    async fn abort_multipart(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
    ) -> Result<(), StorageError>;

    /// 列出已上传的分片
    async fn list_parts(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
    ) -> Result<Vec<PartInfo>, StorageError>;

    /// Application signer used by local and proxy backends when configured.
    #[doc(hidden)]
    fn transfer_signer(&self) -> Option<&TransferSigner> {
        None
    }

    /// Generates a PUT URL for one object.
    async fn generate_presigned_upload_url(
        &self,
        bucket: &str,
        file_id: &str,
        expires_in: u64,
    ) -> Result<PresignedUrl, StorageError> {
        required_signer(self.transfer_signer())?.sign(
            bucket,
            file_id,
            TransferOperation::Upload,
            expires_in,
        )
    }

    /// Generates a GET URL for one object.
    async fn generate_presigned_download_url(
        &self,
        bucket: &str,
        file_id: &str,
        expires_in: u64,
    ) -> Result<PresignedUrl, StorageError> {
        required_signer(self.transfer_signer())?.sign(
            bucket,
            file_id,
            TransferOperation::Download,
            expires_in,
        )
    }

    /// Generates a PUT URL for one part of a specific multipart upload.
    async fn generate_presigned_part_url(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
        part_number: i32,
        expires_in: u64,
    ) -> Result<PresignedUrl, StorageError> {
        required_signer(self.transfer_signer())?.sign(
            bucket,
            file_id,
            TransferOperation::Part {
                upload_id: upload_id.into(),
                number: part_number,
            },
            expires_in,
        )
    }
}
