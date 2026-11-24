#![allow(dead_code)]

//! 存储类型定义

use serde::{Deserialize, Serialize};

/// Maximum part number shared by the native and application-signed multipart APIs.
pub const MAX_MULTIPART_PARTS: i32 = 10_000;

/// 存储结果
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageResult {
    /// 存储路径
    pub path: String,
    /// 文件大小
    pub size: u64,
    /// MD5 哈希
    pub md5: String,
    /// ETag (通常与 MD5 相同)
    pub etag: Option<String>,
}

/// 范围下载结果
pub struct RangeDownloadResult {
    /// 数据流
    pub stream: Box<dyn tokio::io::AsyncRead + Send + Unpin>,
    /// 内容长度
    pub content_length: u64,
    /// 起始位置
    pub start: u64,
    /// 结束位置 (包含)
    pub end: u64,
    /// 总大小
    pub total_size: u64,
}

/// 分片信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartInfo {
    /// 分片编号 (从1开始)
    pub part_number: i32,
    /// ETag
    pub etag: String,
    /// 分片大小
    pub size: u64,
}

/// 分片上传状态
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MultipartUploadInfo {
    /// 上传ID
    pub upload_id: String,
    /// 桶名称
    pub bucket: String,
    /// 文件ID
    pub file_id: String,
    /// 已上传的分片
    pub parts: Vec<PartInfo>,
    /// 总分片数
    pub total_parts: i32,
}

/// 下载选项
#[derive(Debug, Clone, Default)]
pub struct DownloadOptions {
    /// 范围起始
    pub range_start: Option<u64>,
    /// 范围结束
    pub range_end: Option<u64>,
}

impl DownloadOptions {
    /// 创建范围下载选项
    pub fn range(start: u64, end: Option<u64>) -> Self {
        Self {
            range_start: Some(start),
            range_end: end,
        }
    }

    /// 是否有范围请求
    pub fn has_range(&self) -> bool {
        self.range_start.is_some()
    }
}

/// 预签名URL信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PresignedUrl {
    /// URL
    pub url: String,
    /// 过期时间戳 (Unix)
    pub expires_at: i64,
    /// HTTP 方法 (GET, PUT)
    pub method: String,
}

/// 文件元数据
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileMetadata {
    /// 文件大小
    pub size: u64,
    /// MIME 类型
    pub content_type: Option<String>,
    /// 最后修改时间
    pub last_modified: Option<chrono::DateTime<chrono::Utc>>,
    /// ETag
    pub etag: Option<String>,
    /// 自定义元数据
    pub custom: std::collections::HashMap<String, String>,
}
