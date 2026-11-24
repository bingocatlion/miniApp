#![allow(dead_code)]

//! 存储错误定义

use std::fmt;
use std::io;

/// 存储错误类型
#[derive(Debug)]
pub enum StorageError {
    /// IO 错误
    Io(io::Error),
    /// 文件未找到
    NotFound(String),
    /// 桶未找到
    BucketNotFound(String),
    /// 文件已存在
    AlreadyExists(String),
    /// 权限拒绝
    PermissionDenied(String),
    /// 分片上传错误
    MultipartError(String),
    /// 分片未找到
    PartNotFound { upload_id: String, part_number: i32 },
    /// 分片数据不完整
    IncompleteParts { expected: i32, actual: i32 },
    /// The supplied multipart receipts no longer identify the current parts.
    PartReceiptMismatch,
    /// 预签名URL错误
    PresignedUrlError(String),
    /// S3 错误
    #[cfg(feature = "s3-storage")]
    S3Error(String),
    /// 配置错误
    ConfigError(String),
    /// 校验错误 (如 MD5 不匹配)
    ValidationError(String),
    /// 其他错误
    Other(String),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StorageError::Io(e) => write!(f, "IO error: {}", e),
            StorageError::NotFound(path) => write!(f, "File not found: {}", path),
            StorageError::BucketNotFound(name) => write!(f, "Bucket not found: {}", name),
            StorageError::AlreadyExists(path) => write!(f, "File already exists: {}", path),
            StorageError::PermissionDenied(msg) => write!(f, "Permission denied: {}", msg),
            StorageError::MultipartError(msg) => write!(f, "Multipart upload error: {}", msg),
            StorageError::PartNotFound {
                upload_id,
                part_number,
            } => {
                write!(f, "Part {} not found for upload {}", part_number, upload_id)
            }
            StorageError::IncompleteParts { expected, actual } => {
                write!(f, "Incomplete parts: expected {}, got {}", expected, actual)
            }
            StorageError::PartReceiptMismatch => write!(f, "multipart part receipt mismatch"),
            StorageError::PresignedUrlError(msg) => write!(f, "Presigned URL error: {}", msg),
            #[cfg(feature = "s3-storage")]
            StorageError::S3Error(msg) => write!(f, "S3 error: {}", msg),
            StorageError::ConfigError(msg) => write!(f, "Configuration error: {}", msg),
            StorageError::ValidationError(msg) => write!(f, "Validation error: {}", msg),
            StorageError::Other(msg) => write!(f, "Storage error: {}", msg),
        }
    }
}

impl std::error::Error for StorageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StorageError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for StorageError {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::NotFound => StorageError::NotFound(e.to_string()),
            io::ErrorKind::PermissionDenied => StorageError::PermissionDenied(e.to_string()),
            io::ErrorKind::AlreadyExists => StorageError::AlreadyExists(e.to_string()),
            _ => StorageError::Io(e),
        }
    }
}
