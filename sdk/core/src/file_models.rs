//! 文件相关数据模型
//!
//! 包含文件上传下载、加密解密相关的类型定义

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// ============================================================================
// 加密类型
// ============================================================================

/// 附件加密类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum EncryptType {
    /// 不加密
    None = 0,
    /// AES-CBC 加密
    AesCbc = 1,
    /// AES-GCM 加密
    AesGcm = 2,
    /// ChaCha20 加密
    ChaCha20 = 3,
}

impl Default for EncryptType {
    fn default() -> Self {
        Self::None
    }
}

impl EncryptType {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::None,
            1 => Self::AesCbc,
            2 => Self::AesGcm,
            3 => Self::ChaCha20,
            _ => Self::None,
        }
    }

    pub fn as_u8(&self) -> u8 {
        *self as u8
    }

    /// 返回字符串格式（用于后端API）
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::AesCbc => "aes_cbc",
            Self::AesGcm => "aes_gcm",
            Self::ChaCha20 => "cha_cha20",
        }
    }

    /// 是否需要加密
    pub fn requires_encryption(&self) -> bool {
        !matches!(self, Self::None)
    }
}

// ============================================================================
// 文件内容类型
// ============================================================================

/// 文件内容类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum ContentType {
    Unknown = 0,
    Image = 1,
    Video = 2,
    Audio = 3,
    Document = 4,
    Archive = 5,
    Text = 6,
    Gif = 7,
    Other = 8,
}

impl Default for ContentType {
    fn default() -> Self {
        Self::Unknown
    }
}

impl ContentType {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Unknown,
            1 => Self::Image,
            2 => Self::Video,
            3 => Self::Audio,
            4 => Self::Document,
            5 => Self::Archive,
            6 => Self::Text,
            7 => Self::Gif,
            8 => Self::Other,
            _ => Self::Unknown,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Image => "image",
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Document => "document",
            Self::Archive => "archive",
            Self::Text => "text",
            Self::Gif => "gif",
            Self::Other => "other",
        }
    }

    pub fn as_u8(&self) -> u8 {
        *self as u8
    }

    /// 从文件扩展名推断内容类型
    pub fn from_extension(ext: &str) -> Self {
        match ext.to_lowercase().as_str() {
            "jpg" | "jpeg" | "png" | "webp" | "bmp" | "svg" | "ico" => Self::Image,
            "gif" => Self::Gif,
            "mp4" | "webm" | "avi" | "mov" | "mkv" | "flv" | "wmv" => Self::Video,
            "mp3" | "wav" | "ogg" | "flac" | "aac" | "wma" | "m4a" => Self::Audio,
            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp" => {
                Self::Document
            }
            "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" => Self::Archive,
            "txt" | "md" | "json" | "xml" | "html" | "css" | "js" | "ts" | "rs" => Self::Text,
            _ => Self::Other,
        }
    }

    /// 从MIME类型推断内容类型
    pub fn from_mime(mime: &str) -> Self {
        let lower = mime.to_lowercase();
        if lower == "image/gif" {
            Self::Gif
        } else if lower.starts_with("image/") {
            Self::Image
        } else if lower.starts_with("video/") {
            Self::Video
        } else if lower.starts_with("audio/") {
            Self::Audio
        } else if lower.starts_with("text/") {
            Self::Text
        } else if lower.contains("pdf")
            || lower.contains("document")
            || lower.contains("spreadsheet")
            || lower.contains("presentation")
        {
            Self::Document
        } else if lower.contains("zip")
            || lower.contains("rar")
            || lower.contains("tar")
            || lower.contains("gzip")
        {
            Self::Archive
        } else {
            Self::Other
        }
    }
}

// ============================================================================
// 文件ID解析结构
// ============================================================================

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};

/// 解析后的文件ID
#[derive(Debug, Clone)]
pub struct ParsedFileId {
    /// 时间戳
    pub timestamp: i64,
    /// 应用ID
    pub app_id: i64,
    /// 用户哈希 (12字符)
    pub user_hash: String,
    /// 加密类型
    pub encrypt_type: EncryptType,
    /// 内容类型
    pub content_type: ContentType,
    /// 桶指纹（V4，仅Base64格式可用）
    pub bucket_fingerprint: u64,
    /// 文件UUID (32字符)
    pub file_uuid: String,
}

/// V5 文件 ID 的媒体扩展字段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedFileIdV5Media {
    pub media_role: u8,
    pub relation_flags: u32,
    pub variant_type: u8,
    pub variant_param_hash: u64,
    pub source_uuid: String,
}

/// Length of a V5 file id: 78 bytes encoded as unpadded base64url.
const V5_FILE_ID_BASE64_LEN: usize = 104;

impl ParsedFileId {
    /// 从文件ID字符串解析
    ///
    /// Disambiguation (BugFix-20261028-sdk-file-task-store-isolation, follow-up 1): `_` belongs
    /// to the base64url alphabet, so a binary id may split into five `_` parts. Order:
    /// 1. a 104-char string that decodes to the 78-byte V5 layout is V5 (legacy ids are never
    ///    that long and base64url-clean);
    /// 2. a legacy `ts_hash_enc_content_uuid` id, accepted only when ts / enc / content are
    ///    numeric (otherwise it is not legacy and falls through instead of returning `None`);
    /// 3. the remaining base64url layouts (V4 48 bytes, V3 40 bytes).
    pub fn parse(file_id: &str) -> Option<Self> {
        if file_id.len() == V5_FILE_ID_BASE64_LEN {
            if let Some(parsed) = Self::parse_binary(file_id) {
                return Some(parsed);
            }
        }
        if let Some(parsed) = Self::parse_legacy(file_id) {
            return Some(parsed);
        }
        let parsed = Self::parse_binary(file_id);
        if parsed.is_none() {
            tracing::debug!(len = file_id.len(), "ParsedFileId::parse rejected file id");
        }
        parsed
    }

    /// Parses a legacy `ts_hash_enc_content_uuid` id; `None` unless it has exactly five parts
    /// and numeric timestamp / encrypt / content fields.
    fn parse_legacy(file_id: &str) -> Option<Self> {
        let parts: Vec<&str> = file_id.split('_').collect();
        if parts.len() != 5 {
            return None;
        }
        let timestamp = parts[0].parse().ok()?;
        let encrypt_type = EncryptType::from_u8(parts[2].parse().ok()?);
        let content_type = ContentType::from_u8(parts[3].parse().ok()?);
        Some(Self {
            timestamp,
            app_id: 0,
            user_hash: parts[1].to_string(),
            encrypt_type,
            content_type,
            bucket_fingerprint: 0,
            file_uuid: parts[4].to_string(),
        })
    }

    /// Parses a base64url binary id (V5 78 bytes, V4 48 bytes, V3 40 bytes).
    fn parse_binary(file_id: &str) -> Option<Self> {
        if let Ok(bytes) = URL_SAFE_NO_PAD.decode(file_id) {
            if bytes.len() == 48 {
                // Timestamp (8 bytes BE)
                if let Ok(ts_bytes) = bytes[0..8].try_into() {
                    let timestamp = i64::from_be_bytes(ts_bytes);
                    let app_id_bytes: [u8; 8] = bytes[8..16].try_into().ok()?;
                    let app_id = i64::from_be_bytes(app_id_bytes);

                    // User Hash (6 bytes -> hex)
                    let user_hash = hex::encode(&bytes[16..22]);

                    // Encrypt Type
                    let encrypt_type = EncryptType::from_u8(bytes[22]);

                    // Content Type
                    let content_type = ContentType::from_u8(bytes[23]);

                    // Bucket fingerprint
                    let bucket_fp_bytes: [u8; 8] = bytes[24..32].try_into().ok()?;
                    let bucket_fingerprint = u64::from_be_bytes(bucket_fp_bytes);

                    // File UUID (16 bytes -> hex)
                    let file_uuid = hex::encode(&bytes[32..48]);

                    return Some(Self {
                        timestamp,
                        app_id,
                        user_hash,
                        encrypt_type,
                        content_type,
                        bucket_fingerprint,
                        file_uuid,
                    });
                }
            } else if bytes.len() == 78 {
                let timestamp = i64::from_be_bytes(bytes[0..8].try_into().ok()?);
                let app_id = i64::from_be_bytes(bytes[8..16].try_into().ok()?);
                let user_hash = hex::encode(&bytes[16..22]);
                let encrypt_type = EncryptType::from_u8(bytes[22]);
                let content_type = ContentType::from_u8(bytes[23]);
                let bucket_fingerprint = u64::from_be_bytes(bytes[24..32].try_into().ok()?);
                let file_uuid = hex::encode(&bytes[32..48]);
                return Some(Self {
                    timestamp,
                    app_id,
                    user_hash,
                    encrypt_type,
                    content_type,
                    bucket_fingerprint,
                    file_uuid,
                });
            } else if bytes.len() == 40 {
                // V3: Timestamp(8)+AppId(8)+UserHash(6)+Encrypt(1)+Content(1)+Uuid(16)
                if let Ok(ts_bytes) = bytes[0..8].try_into() {
                    let timestamp = i64::from_be_bytes(ts_bytes);
                    let app_id_bytes: [u8; 8] = bytes[8..16].try_into().ok()?;
                    let app_id = i64::from_be_bytes(app_id_bytes);

                    let user_hash = hex::encode(&bytes[16..22]);
                    let encrypt_type = EncryptType::from_u8(bytes[22]);
                    let content_type = ContentType::from_u8(bytes[23]);
                    let file_uuid = hex::encode(&bytes[24..40]);

                    return Some(Self {
                        timestamp,
                        app_id,
                        user_hash,
                        encrypt_type,
                        content_type,
                        bucket_fingerprint: 0,
                        file_uuid,
                    });
                }
            }
        }

        None
    }

    /// 生成文件ID字符串 (New Format Preference)
    pub fn to_file_id(&self) -> String {
        let mut bytes = Vec::with_capacity(48);

        // Timestamp
        bytes.extend_from_slice(&self.timestamp.to_be_bytes());
        // App ID
        bytes.extend_from_slice(&self.app_id.to_be_bytes());

        // User Hash
        if let Ok(h) = hex::decode(&self.user_hash) {
            bytes.extend_from_slice(&h[..std::cmp::min(h.len(), 6)]);
        } else {
            // Error case, fallback to old
            return self.old_fmt();
        }

        // Encrypt Type
        bytes.push(self.encrypt_type.as_u8());

        // Content Type
        bytes.push(self.content_type.as_u8());

        // Bucket fingerprint
        bytes.extend_from_slice(&self.bucket_fingerprint.to_be_bytes());

        // UUID
        if let Ok(u) = hex::decode(&self.file_uuid) {
            bytes.extend_from_slice(&u[..std::cmp::min(u.len(), 16)]);
        } else {
            return self.old_fmt();
        }

        if bytes.len() == 48 {
            URL_SAFE_NO_PAD.encode(bytes)
        } else {
            self.old_fmt()
        }
    }

    /// 生成 V5 文件 ID：V4 基础字段 + 媒体角色、关系 flags、变体类型、参数 hash 和 source UUID。
    pub fn to_v5_file_id(
        &self,
        media_role: u8,
        relation_flags: u32,
        variant_type: u8,
        variant_param_hash: u64,
        source_uuid: &str,
    ) -> String {
        let mut bytes = Vec::with_capacity(78);
        bytes.extend_from_slice(&self.timestamp.to_be_bytes());
        bytes.extend_from_slice(&self.app_id.to_be_bytes());
        if let Ok(h) = hex::decode(&self.user_hash) {
            if h.len() < 6 {
                return self.to_file_id();
            }
            bytes.extend_from_slice(&h[..6]);
        } else {
            return self.to_file_id();
        }
        bytes.push(self.encrypt_type.as_u8());
        bytes.push(self.content_type.as_u8());
        bytes.extend_from_slice(&self.bucket_fingerprint.to_be_bytes());
        if let Ok(u) = hex::decode(&self.file_uuid) {
            if u.len() < 16 {
                return self.to_file_id();
            }
            bytes.extend_from_slice(&u[..16]);
        } else {
            return self.to_file_id();
        }
        bytes.push(media_role);
        bytes.extend_from_slice(&relation_flags.to_be_bytes());
        bytes.push(variant_type);
        bytes.extend_from_slice(&variant_param_hash.to_be_bytes());
        if let Ok(source) = hex::decode(source_uuid) {
            if source.len() < 16 {
                return self.to_file_id();
            }
            bytes.extend_from_slice(&source[..16]);
        } else {
            return self.to_file_id();
        }

        if bytes.len() == 78 {
            URL_SAFE_NO_PAD.encode(bytes)
        } else {
            self.to_file_id()
        }
    }

    /// 解析 V5 媒体扩展字段；非 V5 文件 ID 返回 None。
    pub fn parse_v5_media(file_id: &str) -> Option<ParsedFileIdV5Media> {
        let bytes = URL_SAFE_NO_PAD.decode(file_id).ok()?;
        if bytes.len() != 78 {
            return None;
        }
        Some(ParsedFileIdV5Media {
            media_role: bytes[48],
            relation_flags: u32::from_be_bytes(bytes[49..53].try_into().ok()?),
            variant_type: bytes[53],
            variant_param_hash: u64::from_be_bytes(bytes[54..62].try_into().ok()?),
            source_uuid: hex::encode(&bytes[62..78]),
        })
    }

    pub fn old_fmt(&self) -> String {
        format!(
            "{}_{}_{}_{}_{}",
            self.timestamp,
            self.user_hash,
            self.encrypt_type.as_u8(),
            self.content_type.as_u8(),
            self.file_uuid
        )
    }
}

fn normalized_bucket(bucket: &str) -> String {
    let trimmed = bucket.trim();
    if trimmed.is_empty() {
        "default".to_string()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

/// 计算桶名指纹（稳定 64-bit，基于 MD5 前 8 字节）
pub fn bucket_fingerprint(bucket: &str) -> u64 {
    let normalized = normalized_bucket(bucket);
    let digest = md5::compute(normalized.as_bytes());
    let mut buf = [0u8; 8];
    buf.copy_from_slice(&digest[0..8]);
    u64::from_be_bytes(buf)
}

/// 生成48字节Base64URL文件ID（含app_id + bucket_fingerprint）
pub fn generate_file_id(
    app_id: i64,
    user_id: i64,
    encrypt_type: EncryptType,
    content_type: ContentType,
    bucket: &str,
) -> String {
    let mut bytes = Vec::with_capacity(48);
    let timestamp = Utc::now().timestamp();
    bytes.extend_from_slice(&timestamp.to_be_bytes());
    bytes.extend_from_slice(&app_id.to_be_bytes());
    let hash_digest = md5::compute(user_id.to_be_bytes());
    bytes.extend_from_slice(&hash_digest[..6]);
    bytes.push(encrypt_type.as_u8());
    bytes.push(content_type.as_u8());
    bytes.extend_from_slice(&bucket_fingerprint(bucket).to_be_bytes());
    let file_uuid = Uuid::new_v4();
    bytes.extend_from_slice(file_uuid.as_bytes());
    URL_SAFE_NO_PAD.encode(bytes)
}

/// 生成 V5 Base64URL 文件 ID（含媒体字段）。
pub fn generate_file_id_v5(
    app_id: i64,
    user_id: i64,
    encrypt_type: EncryptType,
    content_type: ContentType,
    bucket: &str,
    media_role: u8,
    relation_flags: u32,
    variant_type: u8,
    variant_param_hash: u64,
    source_uuid: Option<[u8; 16]>,
) -> String {
    let timestamp = Utc::now().timestamp();
    let hash_digest = md5::compute(user_id.to_be_bytes());
    let file_uuid = Uuid::new_v4();
    let source_uuid = source_uuid.unwrap_or_else(|| *file_uuid.as_bytes());
    let parsed = ParsedFileId {
        timestamp,
        app_id,
        user_hash: hex::encode(&hash_digest[..6]),
        encrypt_type,
        content_type,
        bucket_fingerprint: bucket_fingerprint(bucket),
        file_uuid: hex::encode(file_uuid.as_bytes()),
    };
    parsed.to_v5_file_id(
        media_role,
        relation_flags,
        variant_type,
        variant_param_hash,
        &hex::encode(source_uuid),
    )
}

// ============================================================================
// 文件信息
// ============================================================================

/// 文件信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileInfo {
    /// 文件ID
    pub file_id: String,
    /// 原始文件名
    pub original_name: String,
    /// 文件大小（字节）
    pub file_size: i64,
    /// MD5哈希
    pub md5_hash: String,
    /// MIME类型
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// 加密类型
    pub encrypt_type: EncryptType,
    /// 内容类型
    pub content_type: ContentType,
    /// 创建时间
    pub created_at: DateTime<Utc>,
}

// ============================================================================
// 上传相关
// ============================================================================

/// 上传请求参数
#[derive(Debug, Clone, Serialize)]
pub struct UploadRequest {
    /// 存储桶
    pub bucket: String,
    /// 原始文件名
    pub filename: String,
    /// 加密类型
    pub encrypt_type: EncryptType,
    /// 客户端计算的MD5
    #[serde(skip_serializing_if = "Option::is_none")]
    pub md5: Option<String>,
}

/// 上传响应
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadResponse {
    /// 文件ID
    pub file_id: String,
    /// 存储路径
    pub storage_path: String,
    /// 文件大小
    pub file_size: i64,
    /// 服务端计算的MD5
    pub md5: String,
}

/// MD5检查请求
#[derive(Debug, Clone, Serialize)]
pub struct CheckMd5Request {
    /// 存储桶
    pub bucket: String,
    /// MD5哈希
    pub md5: String,
}

/// MD5检查响应
#[derive(Debug, Clone, Deserialize)]
pub struct CheckMd5Response {
    /// 文件是否存在
    pub exists: bool,
    /// 已存在的文件ID
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_id: Option<String>,
    /// 加密密钥 (Base64编码)。如果文件存在且有加密，返回密钥用于秒传
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encryption_key: Option<String>,
}

// ============================================================================
// 分片上传相关
// ============================================================================

/// 初始化分片上传请求
#[derive(Debug, Clone, Serialize)]
pub struct InitMultipartRequest {
    /// 存储桶
    pub bucket: String,
    /// 文件名
    pub filename: String,
    /// 文件总大小
    pub size: i64,
    /// 加密类型 (字符串格式: "none", "aes_cbc", "aes_gcm", "chacha20")
    pub encrypt_type: String,
    /// MD5 校验值（可选）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub md5: Option<String>,
}

/// 初始化分片上传响应
#[derive(Debug, Clone, Deserialize)]
pub struct InitMultipartResponse {
    /// 文件ID
    pub file_id: String,
    /// 上传ID
    pub upload_id: String,
    /// 总分片数
    pub total_parts: i32,
}

/// 分片信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartInfo {
    /// 分片编号 (从1开始)
    pub part_number: i32,
    /// ETag
    pub etag: String,
    /// 分片大小
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<i64>,
}

/// 上传分片响应
#[derive(Debug, Clone, Deserialize)]
pub struct UploadPartResponse {
    /// 分片编号
    pub part_number: i32,
    /// ETag
    pub etag: String,
}

/// 完成分片上传请求
#[derive(Debug, Clone, Serialize)]
pub struct CompleteMultipartRequest {
    /// 文件ID
    pub file_id: String,
    /// 上传ID
    pub upload_id: String,
    /// 存储桶
    pub bucket: String,
    /// 分片列表
    pub parts: Vec<PartInfo>,
}

/// 完成分片上传响应
#[derive(Debug, Clone, Deserialize)]
pub struct CompleteMultipartResponse {
    /// 文件ID
    pub file_id: String,
    /// 最终存储路径
    pub storage_path: String,
}

/// 取消分片上传请求
#[derive(Debug, Clone, Serialize)]
pub struct AbortMultipartRequest {
    /// 文件ID
    pub file_id: String,
    /// 上传ID
    pub upload_id: String,
    /// 存储桶
    pub bucket: String,
}

// ============================================================================
// DirectS3 模式预签名 URL 相关
// ============================================================================

/// 获取预签名上传 URL 请求
#[derive(Debug, Clone, Serialize)]
pub struct PresignedUploadRequest {
    /// 存储桶名称
    pub bucket: String,
    /// 文件名
    pub filename: String,
    /// 文件大小（字节）
    pub size: i64,
    /// 文件MD5（原始数据的MD5，用于秒传检测）
    pub md5: String,
    /// 加密类型
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encrypt_type: Option<String>,
    /// 加密密钥（Base64编码，如果需要服务器保存）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encryption_key: Option<String>,
    /// URL 过期时间（秒），默认 3600
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<i64>,
}

/// 预签名上传 URL 响应
#[derive(Debug, Clone, Deserialize)]
pub struct PresignedUploadResponse {
    /// 服务器分配的文件ID
    pub file_id: String,
    /// 预签名上传 URL
    pub upload_url: String,
    /// URL 过期时间（时间戳）
    pub expires_at: i64,
    /// HTTP 方法（通常是 PUT）
    pub method: String,
}

/// 获取预签名下载 URL 请求
#[derive(Debug, Clone, Serialize)]
pub struct PresignedDownloadRequest {
    /// 存储桶名称
    pub bucket: String,
    /// 文件ID
    pub file_id: String,
    /// URL 过期时间（秒），默认 3600
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<i64>,
}

/// 预签名下载 URL 响应
#[derive(Debug, Clone, Deserialize)]
pub struct PresignedDownloadResponse {
    /// 文件ID
    pub file_id: String,
    /// 下载 URL（预签名或直接链接）
    pub download_url: String,
    /// URL 过期时间（时间戳，如果是公开桶可能为0）
    #[serde(default)]
    pub expires_at: i64,
    /// HTTP 方法
    pub method: String,
    /// 是否为直接 URL（公开桶返回 URL）
    #[serde(default)]
    pub direct_url: Option<String>,
}

/// 预签名分片上传初始化请求
#[derive(Debug, Clone, Serialize)]
pub struct PresignedMultipartInitRequest {
    /// 存储桶名称
    pub bucket: String,
    /// 文件名
    pub filename: String,
    /// 文件总大小（字节）
    pub size: i64,
    /// 文件MD5（原始数据的MD5）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub md5: Option<String>,
    /// 加密类型
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encrypt_type: Option<String>,
    /// 加密密钥（Base64编码）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encryption_key: Option<String>,
    /// URL 过期时间（秒）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<i64>,
}

/// 分片预签名 URL 信息
#[derive(Debug, Clone, Deserialize)]
pub struct PresignedPartUrl {
    /// 分片编号（从1开始）
    pub part_number: i32,
    /// 预签名上传 URL
    pub upload_url: String,
    /// URL 过期时间（时间戳）
    pub expires_at: i64,
}

/// 预签名分片上传初始化响应
#[derive(Debug, Clone, Deserialize)]
pub struct PresignedMultipartInitResponse {
    /// 服务器分配的文件ID
    pub file_id: String,
    /// 上传ID（S3 的 upload_id）
    pub upload_id: String,
    /// 所有分片的预签名 URL
    pub part_urls: Vec<PresignedPartUrl>,
    /// 分片大小（字节）
    #[serde(rename = "part_size")]
    pub chunk_size: i64,
    /// 总分片数
    pub total_parts: i32,
}

/// 确认单文件上传完成请求
#[derive(Debug, Clone, Serialize)]
pub struct ConfirmUploadRequest {
    /// 存储桶名称
    pub bucket: String,
    /// 文件ID
    pub file_id: String,
    /// 实际上传的文件大小（可选，用于验证）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<i64>,
}

/// 确认上传响应
#[derive(Debug, Clone, Deserialize)]
pub struct ConfirmUploadResponse {
    /// 文件ID
    pub file_id: String,
    /// 状态
    pub status: String,
    /// 消息
    #[serde(default)]
    pub message: Option<String>,
}

/// 确认分片上传完成请求
#[derive(Debug, Clone, Serialize)]
pub struct ConfirmMultipartRequest {
    /// 存储桶名称
    pub bucket: String,
    /// 文件ID
    pub file_id: String,
    /// 上传ID
    pub upload_id: String,
    /// 已上传的分片信息（part_number 和 etag）
    pub parts: Vec<ConfirmPartInfo>,
}

/// 确认分片信息
#[derive(Debug, Clone, Serialize)]
pub struct ConfirmPartInfo {
    /// 分片编号
    pub part_number: i32,
    /// ETag（S3 返回的）
    pub etag: String,
}

// ============================================================================
// 下载相关
// ============================================================================

/// 下载选项
#[derive(Debug, Clone, Default)]
pub struct DownloadOptions {
    /// Range请求起始位置
    pub range_start: Option<i64>,
    /// Range请求结束位置
    pub range_end: Option<i64>,
}

/// 下载结果
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadResult {
    /// 文件数据
    pub data: Vec<u8>,
    /// 内容类型
    pub content_type: Option<String>,
    /// 是否为部分内容
    pub is_partial: bool,
    /// Range信息（用于部分下载）
    pub range: Option<(i64, i64, i64)>, // (start, end, total)
}

// ============================================================================
// 本地缓存相关
// ============================================================================

/// 缓存文件元数据
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedFileInfo {
    /// 文件ID
    pub file_id: String,
    /// 本地缓存路径
    pub local_path: String,
    /// 是否已解密
    pub is_decrypted: bool,
    /// 缓存时间
    pub cached_at: DateTime<Utc>,
    /// 最后访问时间
    pub last_accessed_at: DateTime<Utc>,
    /// 文件大小
    pub file_size: i64,
}

// ============================================================================
// 文件系统配置
// ============================================================================

/// 存储模式
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageMode {
    /// 本地存储
    Local,
    /// 代理S3（通过后端代理访问S3）
    ProxyS3,
    /// 直连S3（客户端直接访问S3）
    DirectS3,
}

impl Default for StorageMode {
    fn default() -> Self {
        Self::Local
    }
}

impl StorageMode {
    pub fn from_str(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "local" => Self::Local,
            "proxy_s3" => Self::ProxyS3,
            "direct_s3" => Self::DirectS3,
            _ => Self::Local,
        }
    }
}

/// 桶信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BucketInfo {
    /// 桶名称
    pub name: String,
    /// 访问策略（public/private）
    pub policy: String,
}

/// 文件系统配置响应
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsConfigResponse {
    /// 存储模式
    pub storage_mode: String,
    /// 最大文件大小（字节）
    pub max_file_size: u64,
    /// 允许的MIME类型列表
    pub allowed_mime_types: Vec<String>,
    /// 分片上传阈值（超过此大小使用分片上传）
    pub multipart_threshold: u64,
    /// 可用的桶列表
    pub buckets: Vec<BucketInfo>,
}

impl FsConfigResponse {
    /// 获取存储模式枚举
    pub fn get_storage_mode(&self) -> StorageMode {
        StorageMode::from_str(&self.storage_mode)
    }

    /// 检查文件大小是否允许
    pub fn is_file_size_allowed(&self, size: u64) -> bool {
        size <= self.max_file_size
    }

    /// 检查MIME类型是否允许
    pub fn is_mime_type_allowed(&self, mime: &str) -> bool {
        if self.allowed_mime_types.is_empty() {
            return true;
        }
        // 支持通配符匹配，如 "image/*"
        for allowed in &self.allowed_mime_types {
            if allowed == "*" || allowed == "*/*" {
                return true;
            }
            if allowed.ends_with("/*") {
                let prefix = &allowed[..allowed.len() - 1];
                if mime.starts_with(prefix) {
                    return true;
                }
            }
            if allowed == mime {
                return true;
            }
        }
        false
    }

    /// 是否应该使用分片上传
    pub fn should_use_multipart(&self, size: u64) -> bool {
        size > self.multipart_threshold
    }

    /// 获取默认桶
    pub fn default_bucket(&self) -> Option<&str> {
        self.buckets.first().map(|b| b.name.as_str())
    }

    /// 查找桶
    pub fn find_bucket(&self, name: &str) -> Option<&BucketInfo> {
        self.buckets.iter().find(|b| b.name == name)
    }

    /// 检查是否为公共桶
    pub fn is_public_bucket(&self, name: &str) -> bool {
        self.find_bucket(name)
            .map(|b| b.policy == "public")
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encrypt_type() {
        assert_eq!(EncryptType::None.as_u8(), 0);
        assert_eq!(EncryptType::AesCbc.as_u8(), 1);
        assert_eq!(EncryptType::AesGcm.as_u8(), 2);
        assert_eq!(EncryptType::ChaCha20.as_u8(), 3);

        assert_eq!(EncryptType::from_u8(0), EncryptType::None);
        assert_eq!(EncryptType::from_u8(1), EncryptType::AesCbc);
        assert_eq!(EncryptType::from_u8(2), EncryptType::AesGcm);
        assert_eq!(EncryptType::from_u8(3), EncryptType::ChaCha20);
        assert_eq!(EncryptType::from_u8(99), EncryptType::None);
    }

    #[test]
    fn test_content_type_from_extension() {
        assert_eq!(ContentType::from_extension("jpg"), ContentType::Image);
        assert_eq!(ContentType::from_extension("gif"), ContentType::Gif);
        assert_eq!(ContentType::from_extension("mp4"), ContentType::Video);
        assert_eq!(ContentType::from_extension("mp3"), ContentType::Audio);
        assert_eq!(ContentType::from_extension("pdf"), ContentType::Document);
        assert_eq!(ContentType::from_extension("zip"), ContentType::Archive);
        assert_eq!(ContentType::from_extension("txt"), ContentType::Text);
        assert_eq!(ContentType::from_extension("xyz"), ContentType::Other);
    }

    #[test]
    fn test_parsed_file_id() {
        let file_id = "1703721600000_abc123def456_2_1_550e8400e29b41d4a716446655440000";
        let parsed = ParsedFileId::parse(file_id).unwrap();

        assert_eq!(parsed.timestamp, 1703721600000);
        assert_eq!(parsed.app_id, 0);
        assert_eq!(parsed.user_hash, "abc123def456");
        assert_eq!(parsed.encrypt_type, EncryptType::AesGcm);
        assert_eq!(parsed.content_type, ContentType::Image);
        assert_eq!(parsed.file_uuid, "550e8400e29b41d4a716446655440000");

        // Test old format round-trip
        assert_eq!(parsed.old_fmt(), file_id);

        // Test new format can be parsed back
        let new_format_id = parsed.to_file_id();
        let reparsed = ParsedFileId::parse(&new_format_id).unwrap();
        assert_eq!(reparsed.timestamp, parsed.timestamp);
        assert_eq!(reparsed.app_id, parsed.app_id);
        assert_eq!(reparsed.user_hash, parsed.user_hash);
        assert_eq!(reparsed.encrypt_type, parsed.encrypt_type);
        assert_eq!(reparsed.content_type, parsed.content_type);
        assert_eq!(reparsed.bucket_fingerprint, parsed.bucket_fingerprint);
        assert_eq!(reparsed.file_uuid, parsed.file_uuid);
    }

    #[test]
    fn test_invalid_file_id() {
        assert!(ParsedFileId::parse("invalid").is_none());
        assert!(ParsedFileId::parse("1_2_3_4").is_none());
        assert!(ParsedFileId::parse("a_b_c_d_e").is_none());
    }

    #[test]
    fn test_generate_file_id_v4_roundtrip() {
        let file_id = generate_file_id(
            1001,
            2002,
            EncryptType::AesGcm,
            ContentType::Document,
            "default",
        );
        let parsed = ParsedFileId::parse(&file_id).expect("parse generated file id");
        assert_eq!(parsed.app_id, 1001);
        assert_eq!(parsed.encrypt_type, EncryptType::AesGcm);
        assert_eq!(parsed.content_type, ContentType::Document);
        assert_eq!(parsed.bucket_fingerprint, bucket_fingerprint("default"));
    }

    #[test]
    fn test_generate_file_id_v5_roundtrip() {
        let file_id = generate_file_id_v5(
            1001,
            2002,
            EncryptType::None,
            ContentType::Video,
            "default",
            1,
            1,
            1,
            42,
            None,
        );
        let decoded = URL_SAFE_NO_PAD.decode(&file_id).expect("base64url v5");
        assert_eq!(decoded.len(), 78);
        let parsed = ParsedFileId::parse(&file_id).expect("parse generated v5 file id");
        assert_eq!(parsed.app_id, 1001);
        assert_eq!(parsed.content_type, ContentType::Video);
        assert_eq!(parsed.bucket_fingerprint, bucket_fingerprint("default"));
        let media = ParsedFileId::parse_v5_media(&file_id).expect("parse v5 media fields");
        assert_eq!(media.media_role, 1);
        assert_eq!(media.relation_flags, 1);
        assert_eq!(media.variant_type, 1);
        assert_eq!(media.variant_param_hash, 42);
        assert_eq!(media.source_uuid.len(), 32);
    }

    /// Regression (BugFix-20261028-sdk-file-task-store-isolation, follow-up 1): `_` is part of
    /// the base64url alphabet, so a V5 id can contain exactly four underscores. It must still
    /// parse as V5, not be taken for a legacy `ts_hash_enc_content_uuid` id and rejected. Fixed
    /// 78-byte layout (no randomness): ts=1703721600, app=1001, hash=0123456789ab, enc=0,
    /// content=2 (Video), bucket=0x1122334455667788, uuid=0000037f87ffcad900000000000005a9,
    /// role=1, flags=1, variant=1, param_hash=42, source=00112233445566778899aabbccddeeff.
    #[test]
    fn test_parse_v5_file_id_with_exactly_four_underscores() {
        let file_id = "AAAAAGWMuoAAAAAAAAAD6QEjRWeJqwACESIzRFVmd4gAAAN_h__K2QAAAAAAAAWpAQAAAAEBAAAAAAAAACoAESIzRFVmd4iZqrvM3e7_";
        assert_eq!(file_id.matches('_').count(), 4);
        assert_eq!(file_id.split('_').count(), 5);

        let parsed = ParsedFileId::parse(file_id).expect("parse fixed v5 id with four underscores");
        assert_eq!(parsed.timestamp, 1703721600);
        assert_eq!(parsed.app_id, 1001);
        assert_eq!(parsed.user_hash, "0123456789ab");
        assert_eq!(parsed.encrypt_type, EncryptType::None);
        assert_eq!(parsed.content_type, ContentType::Video);
        assert_eq!(parsed.bucket_fingerprint, 0x1122334455667788);
        assert_eq!(parsed.file_uuid, "0000037f87ffcad900000000000005a9");

        let media = ParsedFileId::parse_v5_media(file_id).expect("parse v5 media fields");
        assert_eq!(media.media_role, 1);
        assert_eq!(media.relation_flags, 1);
        assert_eq!(media.variant_type, 1);
        assert_eq!(media.variant_param_hash, 42);
        assert_eq!(media.source_uuid, "00112233445566778899aabbccddeeff");
    }

    /// Legacy `ts_hash_enc_content_uuid` ids keep parsing through the legacy branch, including
    /// non-hex hash/uuid parts, and a malformed legacy id is still rejected.
    #[test]
    fn test_parse_legacy_file_ids_still_supported_after_v5_disambiguation() {
        let legacy = ParsedFileId::parse("1704067200_legacyhash_0_4_LegacyUuid")
            .expect("parse legacy id with non-hex parts");
        assert_eq!(legacy.timestamp, 1704067200);
        assert_eq!(legacy.app_id, 0);
        assert_eq!(legacy.user_hash, "legacyhash");
        assert_eq!(legacy.encrypt_type, EncryptType::None);
        assert_eq!(legacy.content_type, ContentType::Document);
        assert_eq!(legacy.file_uuid, "LegacyUuid");

        let hex_legacy =
            ParsedFileId::parse("1703721600000_abc123def456_2_1_550e8400e29b41d4a716446655440000")
                .expect("parse hex legacy id");
        assert_eq!(hex_legacy.timestamp, 1703721600000);
        assert_eq!(hex_legacy.content_type, ContentType::Image);

        assert!(ParsedFileId::parse("notanumber_hash_0_1_uuid").is_none());
        assert!(ParsedFileId::parse("").is_none());
    }
}
