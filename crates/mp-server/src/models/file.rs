#![allow(dead_code)]

//! 文件模型
//!
//! 文件ID格式: 时间戳_用户哈希_附件类型_文件类型_uuid

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[cfg(feature = "diesel-backend")]
use diesel::deserialize::{self, FromSql};
#[cfg(feature = "diesel-backend")]
use diesel::pg::{Pg, PgValue};
#[cfg(feature = "diesel-backend")]
use diesel::prelude::*;
#[cfg(feature = "diesel-backend")]
use diesel::serialize::{self, Output, ToSql};
#[cfg(feature = "diesel-backend")]
use diesel::sql_types::VarChar;
#[cfg(feature = "diesel-backend")]
use diesel::{AsExpression, FromSqlRow};

#[cfg(feature = "diesel-backend")]
use crate::schema::files;

// ============================================================================
// 附件加密类型枚举
// ============================================================================

/// 附件加密类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
#[cfg_attr(feature = "diesel-backend", derive(AsExpression, FromSqlRow))]
#[cfg_attr(feature = "diesel-backend", diesel(sql_type = crate::schema::sql_types::AttachmentEncryptType))]
#[derive(Default)]
pub enum AttachmentEncryptType {
    /// 不加密
    #[default]
    None = 0,
    /// AES-CBC 加密
    AesCbc = 1,
    /// AES-GCM 加密
    AesGcm = 2,
    /// ChaCha20 加密
    ChaCha20 = 3,
}

impl AttachmentEncryptType {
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

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::AesCbc => "aes_cbc",
            Self::AesGcm => "aes_gcm",
            Self::ChaCha20 => "chacha20",
        }
    }
}

#[cfg(feature = "diesel-backend")]
impl ToSql<crate::schema::sql_types::AttachmentEncryptType, Pg> for AttachmentEncryptType {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Pg>) -> serialize::Result {
        <str as ToSql<VarChar, Pg>>::to_sql(self.as_str(), out)
    }
}

#[cfg(feature = "diesel-backend")]
impl FromSql<crate::schema::sql_types::AttachmentEncryptType, Pg> for AttachmentEncryptType {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        let s = <String as FromSql<VarChar, Pg>>::from_sql(bytes)?;
        match s.as_str() {
            "none" => Ok(Self::None),
            "aes_cbc" => Ok(Self::AesCbc),
            "aes_gcm" => Ok(Self::AesGcm),
            "chacha20" => Ok(Self::ChaCha20),
            _ => Ok(Self::None),
        }
    }
}

// ============================================================================
// 文件内容类型枚举
// ============================================================================

/// 文件内容类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
#[cfg_attr(feature = "diesel-backend", derive(AsExpression, FromSqlRow))]
#[cfg_attr(feature = "diesel-backend", diesel(sql_type = crate::schema::sql_types::FileContentType))]
#[derive(Default)]
pub enum FileContentType {
    /// 未知类型
    #[default]
    Unknown = 0,
    /// 图片
    Image = 1,
    /// 视频
    Video = 2,
    /// 音频
    Audio = 3,
    /// 文档
    Document = 4,
    /// 压缩包
    Archive = 5,
    /// 文本
    Text = 6,
    /// GIF动图
    Gif = 7,
    /// 其他
    Other = 8,
}

/// 文件 ID 格式版本。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileIdFormat {
    LegacyV1Underscore,
    SdkV3Base64Url40bAppId,
    SdkV4Base64Url48bAppIdBucket,
    SdkV5Media,
}

/// 文件媒体角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum FileMediaRole {
    Unspecified = 0,
    Original = 1,
    Cover = 2,
    Thumbnail = 3,
    Preview = 4,
}

impl FileMediaRole {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Original,
            2 => Self::Cover,
            3 => Self::Thumbnail,
            4 => Self::Preview,
            _ => Self::Unspecified,
        }
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unspecified => "unspecified",
            Self::Original => "original",
            Self::Cover => "cover",
            Self::Thumbnail => "thumbnail",
            Self::Preview => "preview",
        }
    }
}

/// 文件变体类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum FileVariantType {
    Unspecified = 0,
    Original = 1,
    VideoCover = 10,
    ImageCrop = 20,
    ImageCompress = 21,
    WebmFirstFramePng = 30,
    WebmFrameSequence = 31,
}

impl FileVariantType {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Original,
            10 => Self::VideoCover,
            20 => Self::ImageCrop,
            21 => Self::ImageCompress,
            30 => Self::WebmFirstFramePng,
            31 => Self::WebmFrameSequence,
            _ => Self::Unspecified,
        }
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unspecified => "unspecified",
            Self::Original => "original",
            Self::VideoCover => "video_cover",
            Self::ImageCrop => "image_crop",
            Self::ImageCompress => "image_compress",
            Self::WebmFirstFramePng => "webm_first_frame_png",
            Self::WebmFrameSequence => "webm_frame_sequence",
        }
    }
}

/// 结构化文件 ID 元信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedFileIdMeta {
    pub file_id: String,
    pub format: FileIdFormat,
    pub timestamp: i64,
    pub app_id: i64,
    pub user_hash_hex: String,
    pub encrypt_type: AttachmentEncryptType,
    pub content_type: FileContentType,
    pub bucket_fingerprint: u64,
    pub file_uuid_hex: String,
    pub media_role: Option<FileMediaRole>,
    pub relation_flags: Option<u32>,
    pub variant_type: Option<FileVariantType>,
    pub variant_param_hash: Option<u64>,
    pub source_uuid: Option<String>,
}

impl FileContentType {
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

    pub fn as_u8(&self) -> u8 {
        *self as u8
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

    /// 从 MIME 类型推断文件内容类型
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
            || lower.contains("word")
            || lower.contains("excel")
            || lower.contains("powerpoint")
            || lower.contains("document")
        {
            Self::Document
        } else if lower.contains("zip")
            || lower.contains("rar")
            || lower.contains("tar")
            || lower.contains("gzip")
            || lower.contains("7z")
        {
            Self::Archive
        } else {
            Self::Other
        }
    }
}

#[cfg(feature = "diesel-backend")]
impl ToSql<crate::schema::sql_types::FileContentType, Pg> for FileContentType {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Pg>) -> serialize::Result {
        <str as ToSql<VarChar, Pg>>::to_sql(self.as_str(), out)
    }
}

#[cfg(feature = "diesel-backend")]
impl FromSql<crate::schema::sql_types::FileContentType, Pg> for FileContentType {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        let s = <String as FromSql<VarChar, Pg>>::from_sql(bytes)?;
        match s.as_str() {
            "unknown" => Ok(Self::Unknown),
            "image" => Ok(Self::Image),
            "video" => Ok(Self::Video),
            "audio" => Ok(Self::Audio),
            "document" => Ok(Self::Document),
            "archive" => Ok(Self::Archive),
            "text" => Ok(Self::Text),
            "gif" => Ok(Self::Gif),
            "other" => Ok(Self::Other),
            _ => Ok(Self::Unknown),
        }
    }
}

// ============================================================================
// 上传状态枚举
// ============================================================================

/// 上传状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "diesel-backend", derive(AsExpression, FromSqlRow))]
#[cfg_attr(feature = "diesel-backend", diesel(sql_type = crate::schema::sql_types::UploadStatus))]
#[derive(Default)]
pub enum UploadStatus {
    /// 待上传
    #[default]
    Pending,
    /// 上传中
    Uploading,
    /// 已完成
    Completed,
    /// 上传失败
    Failed,
}

impl UploadStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Uploading => "uploading",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }

    // Inherent parser kept for existing callers; a FromStr impl would change its signature/import requirements.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        match s {
            "pending" => Self::Pending,
            "uploading" => Self::Uploading,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            _ => Self::Pending,
        }
    }
}

#[cfg(feature = "diesel-backend")]
impl ToSql<crate::schema::sql_types::UploadStatus, Pg> for UploadStatus {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Pg>) -> serialize::Result {
        <str as ToSql<VarChar, Pg>>::to_sql(self.as_str(), out)
    }
}

#[cfg(feature = "diesel-backend")]
impl FromSql<crate::schema::sql_types::UploadStatus, Pg> for UploadStatus {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        let s = <String as FromSql<VarChar, Pg>>::from_sql(bytes)?;
        match s.as_str() {
            "pending" => Ok(Self::Pending),
            "uploading" => Ok(Self::Uploading),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            _ => Ok(Self::Pending),
        }
    }
}

// ============================================================================
// 存储模式枚举
// ============================================================================

/// 存储模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "diesel-backend", derive(AsExpression, FromSqlRow))]
#[cfg_attr(feature = "diesel-backend", diesel(sql_type = crate::schema::sql_types::StorageMode))]
#[derive(Default)]
pub enum StorageMode {
    /// 本地存储
    #[default]
    Local,
    /// 代理S3
    ProxyS3,
    /// 直接S3
    DirectS3,
}

impl StorageMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::ProxyS3 => "proxy_s3",
            Self::DirectS3 => "direct_s3",
        }
    }
}

#[cfg(feature = "diesel-backend")]
impl ToSql<crate::schema::sql_types::StorageMode, Pg> for StorageMode {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Pg>) -> serialize::Result {
        <str as ToSql<VarChar, Pg>>::to_sql(self.as_str(), out)
    }
}

#[cfg(feature = "diesel-backend")]
impl FromSql<crate::schema::sql_types::StorageMode, Pg> for StorageMode {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        let s = <String as FromSql<VarChar, Pg>>::from_sql(bytes)?;
        match s.as_str() {
            "local" => Ok(Self::Local),
            "proxy_s3" => Ok(Self::ProxyS3),
            "direct_s3" => Ok(Self::DirectS3),
            _ => Ok(Self::Local),
        }
    }
}

// ============================================================================
// 文件实体
// ============================================================================

/// 文件实体
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "diesel-backend", derive(Queryable, Selectable))]
#[cfg_attr(feature = "diesel-backend", diesel(table_name = files))]
pub struct FileEntity {
    pub id: Uuid,
    pub uploader_id: i64,
    pub file_id: String,
    pub original_name: String,
    pub file_size: i64,
    pub md5_hash: String,
    pub mime_type: Option<String>,
    pub encrypt_type: AttachmentEncryptType,
    pub content_type: FileContentType,
    pub storage_mode: StorageMode,
    pub bucket: String,
    pub storage_path: String,
    pub is_multipart: Option<bool>,
    pub multipart_upload_id: Option<String>,
    pub total_parts: Option<i32>,
    pub uploaded_parts: Option<i32>,
    pub upload_status: UploadStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub encryption_key: Option<String>,
    /// 文件所属租户（隔离键，`files.tenant_id`，schema.md §1）。
    pub tenant_id: Uuid,
    /// 小程序 ID（`scope=package|miniapp_user` 时有值）。
    pub app_id: Option<Uuid>,
    /// 终端用户（`mp_auth.mp_user`）ID，`scope=miniapp_user` 时有值。
    pub owner_user_id: Option<Uuid>,
    /// `platform | package | miniapp_user | sticker | export`。
    pub scope: String,
    pub media_role: Option<String>,
    pub relation_flags: Option<i32>,
    pub variant_type: Option<String>,
    pub variant_param_hash: Option<i64>,
    pub source_uuid: Option<String>,
    pub source_file_id: Option<String>,
    pub cover_file_id: Option<String>,
    pub cover_params_json: Option<String>,
    pub media_metadata_json: Option<String>,
    pub processing_status: Option<String>,
    pub processing_error_json: Option<String>,
}

/// 新建文件
#[derive(Debug, Clone)]
#[cfg_attr(feature = "diesel-backend", derive(Insertable))]
#[cfg_attr(feature = "diesel-backend", diesel(table_name = files))]
pub struct NewFileEntity {
    pub id: Uuid,
    /// 文件所属租户（隔离键）。
    pub tenant_id: Uuid,
    pub uploader_id: i64,
    pub file_id: String,
    pub original_name: String,
    pub file_size: i64,
    pub md5_hash: String,
    pub mime_type: Option<String>,
    pub encrypt_type: AttachmentEncryptType,
    pub content_type: FileContentType,
    pub storage_mode: StorageMode,
    pub bucket: String,
    pub storage_path: String,
    pub is_multipart: Option<bool>,
    pub multipart_upload_id: Option<String>,
    pub total_parts: Option<i32>,
    pub uploaded_parts: Option<i32>,
    pub upload_status: UploadStatus,
    pub encryption_key: Option<String>,
    pub media_role: Option<String>,
    pub relation_flags: Option<i32>,
    pub variant_type: Option<String>,
    pub variant_param_hash: Option<i64>,
    pub source_uuid: Option<String>,
    pub source_file_id: Option<String>,
    pub cover_file_id: Option<String>,
    pub cover_params_json: Option<String>,
    pub media_metadata_json: Option<String>,
    pub processing_status: Option<String>,
    pub processing_error_json: Option<String>,
}

/// 更新文件
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "diesel-backend", derive(AsChangeset))]
#[cfg_attr(feature = "diesel-backend", diesel(table_name = files))]
pub struct UpdateFileEntity {
    pub storage_path: Option<String>,
    pub uploaded_parts: Option<i32>,
    pub upload_status: Option<UploadStatus>,
    pub completed_at: Option<DateTime<Utc>>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub media_role: Option<String>,
    pub relation_flags: Option<i32>,
    pub variant_type: Option<String>,
    pub variant_param_hash: Option<i64>,
    pub source_uuid: Option<String>,
    pub source_file_id: Option<String>,
    pub cover_file_id: Option<String>,
    pub cover_params_json: Option<String>,
    pub media_metadata_json: Option<String>,
    pub processing_status: Option<String>,
    pub processing_error_json: Option<String>,
}

// ============================================================================
// 文件ID生成
// ============================================================================

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};

fn normalized_bucket(bucket: &str) -> String {
    let trimmed = bucket.trim();
    if trimmed.is_empty() {
        "default".to_string()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

pub fn bucket_fingerprint(bucket: &str) -> u64 {
    let normalized = normalized_bucket(bucket);
    let digest = md5::compute(normalized.as_bytes());
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[0..8]);
    u64::from_be_bytes(bytes)
}

/// 生成文件ID
///
/// 格式: Base64UrlSafe(
///   Timestamp(8) + AppId(8) + UserHash(6) + EncryptType(1) + ContentType(1) +
///   BucketFingerprint(8) + FileUuid(16)
/// )
/// 总共 48 字节 -> Base64 后约 64 字符
pub fn generate_file_id(
    app_id: i64,
    user_id: i64,
    encrypt_type: AttachmentEncryptType,
    content_type: FileContentType,
    bucket: &str,
) -> String {
    let mut bytes = Vec::with_capacity(48);

    // 1. Timestamp (8 bytes, Big Endian)
    let timestamp = Utc::now().timestamp();
    bytes.extend_from_slice(&timestamp.to_be_bytes());

    // 2. App ID (8 bytes, Big Endian)
    bytes.extend_from_slice(&app_id.to_be_bytes());

    // 3. User Hash (6 bytes)
    let hash_digest = md5::compute(user_id.to_be_bytes());
    bytes.extend_from_slice(&hash_digest[..6]);

    // 4. Encrypt Type (1 byte)
    bytes.push(encrypt_type.as_u8());

    // 5. Content Type (1 byte)
    bytes.push(content_type.as_u8());

    // 6. Bucket Fingerprint (8 bytes)
    bytes.extend_from_slice(&bucket_fingerprint(bucket).to_be_bytes());

    // 7. File UUID (16 bytes)
    let file_uuid = Uuid::new_v4();
    bytes.extend_from_slice(file_uuid.as_bytes());

    URL_SAFE_NO_PAD.encode(bytes)
}

/// 生成 V5 媒体文件 ID。
///
/// 格式: Base64UrlSafe(
///   V4 48 bytes + MediaRole(1) + RelationFlags(4) + VariantType(1) +
///   VariantParamHash(8) + SourceUuid(16)
/// )
/// 总共 78 字节。前 48 字节保持与 V4 一致，便于服务端复用 app_id、bucket 和内容校验。
// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
pub fn generate_file_id_v5(
    app_id: i64,
    user_id: i64,
    encrypt_type: AttachmentEncryptType,
    content_type: FileContentType,
    bucket: &str,
    media_role: FileMediaRole,
    relation_flags: u32,
    variant_type: FileVariantType,
    variant_param_hash: u64,
    source_uuid: Uuid,
) -> String {
    let mut bytes = Vec::with_capacity(78);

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
    bytes.push(media_role.as_u8());
    bytes.extend_from_slice(&relation_flags.to_be_bytes());
    bytes.push(variant_type.as_u8());
    bytes.extend_from_slice(&variant_param_hash.to_be_bytes());
    bytes.extend_from_slice(source_uuid.as_bytes());

    URL_SAFE_NO_PAD.encode(bytes)
}

fn parse_legacy_file_id_meta(file_id: &str, parts: &[&str]) -> Option<ParsedFileIdMeta> {
    let timestamp = parts[0].parse::<i64>().ok()?;
    let user_hash_hex = parts[1].to_string();
    let encrypt_type = AttachmentEncryptType::from_u8(parts[2].parse::<u8>().ok()?);
    let content_type = FileContentType::from_u8(parts[3].parse::<u8>().ok()?);
    let file_uuid_hex = parts[4].to_string();
    Some(ParsedFileIdMeta {
        file_id: file_id.to_string(),
        format: FileIdFormat::LegacyV1Underscore,
        timestamp,
        app_id: 0,
        user_hash_hex,
        encrypt_type,
        content_type,
        bucket_fingerprint: 0,
        file_uuid_hex,
        media_role: None,
        relation_flags: None,
        variant_type: None,
        variant_param_hash: None,
        source_uuid: None,
    })
}

fn parse_base64_file_id_meta(file_id: &str, bytes: &[u8]) -> Option<ParsedFileIdMeta> {
    if bytes.len() != 40 && bytes.len() != 48 && bytes.len() != 78 {
        return None;
    }

    let timestamp = i64::from_be_bytes(bytes[0..8].try_into().ok()?);
    let app_id = i64::from_be_bytes(bytes[8..16].try_into().ok()?);
    let user_hash_hex = hex::encode(&bytes[16..22]);
    let encrypt_type = AttachmentEncryptType::from_u8(bytes[22]);
    let content_type = FileContentType::from_u8(bytes[23]);
    let (bucket_fingerprint_value, uuid_start, format) = match bytes.len() {
        40 => (0, 24, FileIdFormat::SdkV3Base64Url40bAppId),
        48 => {
            let bucket_fp = u64::from_be_bytes(bytes[24..32].try_into().ok()?);
            (bucket_fp, 32, FileIdFormat::SdkV4Base64Url48bAppIdBucket)
        }
        78 => {
            let bucket_fp = u64::from_be_bytes(bytes[24..32].try_into().ok()?);
            (bucket_fp, 32, FileIdFormat::SdkV5Media)
        }
        _ => unreachable!(),
    };
    let file_uuid_hex = hex::encode(&bytes[uuid_start..uuid_start + 16]);

    let (media_role, relation_flags, variant_type, variant_param_hash, source_uuid) =
        if bytes.len() == 78 {
            let media_role = FileMediaRole::from_u8(bytes[48]);
            let relation_flags = u32::from_be_bytes(bytes[49..53].try_into().ok()?);
            let variant_type = FileVariantType::from_u8(bytes[53]);
            let variant_param_hash = u64::from_be_bytes(bytes[54..62].try_into().ok()?);
            let source_uuid = Uuid::from_slice(&bytes[62..78]).ok()?.to_string();
            (
                Some(media_role),
                Some(relation_flags),
                Some(variant_type),
                Some(variant_param_hash),
                Some(source_uuid),
            )
        } else {
            (None, None, None, None, None)
        };

    Some(ParsedFileIdMeta {
        file_id: file_id.to_string(),
        format,
        timestamp,
        app_id,
        user_hash_hex,
        encrypt_type,
        content_type,
        bucket_fingerprint: bucket_fingerprint_value,
        file_uuid_hex,
        media_role,
        relation_flags,
        variant_type,
        variant_param_hash,
        source_uuid,
    })
}

/// 解析文件 ID，返回结构化元信息。
pub fn parse_file_id_meta(file_id: &str) -> Option<ParsedFileIdMeta> {
    let parts: Vec<&str> = file_id.split('_').collect();
    if parts.len() == 5 {
        if let Some(meta) = parse_legacy_file_id_meta(file_id, &parts) {
            return Some(meta);
        }
    }

    if let Ok(bytes) = URL_SAFE_NO_PAD.decode(file_id) {
        if let Some(meta) = parse_base64_file_id_meta(file_id, &bytes) {
            return Some(meta);
        }
    }

    None
}

/// 解析文件ID
///
/// 返回 (时间戳, app_id, 用户哈希, 加密类型, 文件类型, bucket_fingerprint, UUID)
pub fn parse_file_id(
    file_id: &str,
) -> Option<(
    i64,
    i64,
    String,
    AttachmentEncryptType,
    FileContentType,
    u64,
    String,
)> {
    let meta = parse_file_id_meta(file_id)?;
    Some((
        meta.timestamp,
        meta.app_id,
        meta.user_hash_hex,
        meta.encrypt_type,
        meta.content_type,
        meta.bucket_fingerprint,
        meta.file_uuid_hex,
    ))
}

// ============================================================================
// API 请求/响应模型
// ============================================================================

/// 文件信息响应
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileInfo {
    pub file_id: String,
    pub original_name: String,
    pub file_size: i64,
    pub md5_hash: String,
    pub mime_type: Option<String>,
    pub encrypt_type: AttachmentEncryptType,
    pub content_type: FileContentType,
    pub upload_status: UploadStatus,
    pub download_url: Option<String>,
    pub created_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_metadata: Option<FileMediaMetadataDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_relation: Option<FileMediaRelationDto>,
}

/// 文件媒体元数据，服务层使用 JSON 持久化。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct FileMediaMetadataDto {
    pub duration_ms: Option<i64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bitrate: Option<u64>,
    pub frame_rate: Option<f32>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub container: Option<String>,
    pub rotation_degrees: Option<i32>,
}

/// 文件媒体关系 DTO，避免 FileService 直接依赖 protobuf 类型。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct FileMediaRelationDto {
    pub media_role: Option<FileMediaRole>,
    pub relation_flags: Option<u32>,
    pub variant_type: Option<FileVariantType>,
    pub variant_param_hash: Option<u64>,
    pub source_uuid: Option<String>,
    pub source_file_id: Option<String>,
    pub cover_file_id: Option<String>,
    pub cover_params_json: Option<String>,
}

/// 文件媒体信息读取结果。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct FileMediaInfo {
    pub media_metadata: Option<FileMediaMetadataDto>,
    pub media_relation: Option<FileMediaRelationDto>,
}

impl From<FileEntity> for FileInfo {
    fn from(entity: FileEntity) -> Self {
        Self {
            file_id: entity.file_id,
            original_name: entity.original_name,
            file_size: entity.file_size,
            md5_hash: entity.md5_hash,
            mime_type: entity.mime_type,
            encrypt_type: entity.encrypt_type,
            content_type: entity.content_type,
            upload_status: entity.upload_status,
            download_url: None,
            created_at: entity.created_at,
            media_metadata: None,
            media_relation: None,
        }
    }
}

/// 上传请求
#[derive(Debug, Clone, Deserialize)]
pub struct UploadRequest {
    pub bucket: String,
    pub filename: String,
    /// SDK 生成的文件ID（48B Base64URL，含bucket指纹）
    pub client_file_id: String,
    #[serde(default)]
    pub encrypt_type: AttachmentEncryptType,
    pub content_type: Option<FileContentType>,
    pub md5: Option<String>,
    /// 加密密钥 (Base64编码)
    pub encryption_key: Option<String>,
    pub media_metadata: Option<FileMediaMetadataDto>,
    pub media_relation: Option<FileMediaRelationDto>,
}

/// 上传响应
#[derive(Debug, Clone, Serialize)]
pub struct UploadResponse {
    pub file_id: String,
    pub storage_path: String,
    pub file_size: i64,
    pub md5: String,
    pub download_url: String,
}

/// 准备上传请求 (DirectS3 模式)
#[derive(Debug, Clone, Deserialize)]
pub struct PrepareUploadRequest {
    pub bucket: String,
    pub filename: String,
    pub content_type: Option<String>,
    pub size: i64,
    #[serde(default)]
    pub encrypt_type: AttachmentEncryptType,
}

/// 准备上传响应
#[derive(Debug, Clone, Serialize)]
pub struct PrepareUploadResponse {
    pub file_id: String,
    pub presigned_url: String,
    pub expires_at: DateTime<Utc>,
}

/// MD5检查请求
#[derive(Debug, Clone, Deserialize)]
pub struct CheckMd5Request {
    pub bucket: String,
    pub md5: String,
}

/// MD5检查响应
#[derive(Debug, Clone, Serialize)]
pub struct CheckMd5Response {
    pub exists: bool,
    pub file_id: Option<String>,
    /// 加密密钥 (Base64编码)。如果文件存在且有加密，返回密钥用于秒传
    pub encryption_key: Option<String>,
}

/// 初始化分片上传请求
#[derive(Debug, Clone, Deserialize)]
pub struct InitMultipartRequest {
    pub bucket: String,
    pub filename: String,
    /// SDK 生成的文件ID（48B Base64URL，含bucket指纹）
    pub client_file_id: String,
    pub size: i64,
    #[serde(default)]
    pub encrypt_type: AttachmentEncryptType,
    pub md5: Option<String>,
    /// 加密密钥 (Base64编码)
    pub encryption_key: Option<String>,
    pub media_metadata: Option<FileMediaMetadataDto>,
    pub media_relation: Option<FileMediaRelationDto>,
}

/// 初始化分片上传响应
#[derive(Debug, Clone, Serialize)]
pub struct InitMultipartResponse {
    pub file_id: String,
    pub upload_id: String,
    pub part_size: u64,
    pub total_parts: i32,
}

/// 上传分片请求
#[derive(Debug, Clone, Deserialize)]
pub struct UploadPartRequest {
    pub file_id: String,
    pub upload_id: String,
    pub part_number: i32,
}

/// 分片信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartInfoDto {
    pub part_number: i32,
    pub etag: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<i64>,
}

/// 完成分片上传请求
#[derive(Debug, Clone, Deserialize)]
pub struct CompleteMultipartRequest {
    pub file_id: String,
    pub upload_id: String,
    pub bucket: String,
    pub parts: Vec<PartInfoDto>,
}

/// 分片上传响应
#[derive(Debug, Clone, Serialize)]
pub struct UploadPartResponse {
    pub part_number: i32,
    pub etag: String,
}

/// 完成分片上传响应
#[derive(Debug, Clone, Serialize)]
pub struct CompleteMultipartResponse {
    pub file_id: String,
    pub storage_path: String,
}

/// 取消分片上传请求
#[derive(Debug, Clone, Deserialize)]
pub struct AbortMultipartRequest {
    pub file_id: String,
    pub upload_id: String,
    pub bucket: String,
}

// ============================================================================
// Direct S3 预签名 URL 相关类型
// ============================================================================

/// 请求上传预签名 URL (用于 direct_s3 模式)
#[derive(Debug, Clone, Deserialize)]
pub struct PresignedUploadRequest {
    /// 存储桶
    pub bucket: String,
    /// 文件名
    pub filename: String,
    /// SDK 生成的文件ID（48B Base64URL，含bucket指纹）
    pub client_file_id: String,
    /// 文件大小
    pub size: i64,
    /// 文件 MD5 (可选，用于秒传)
    pub md5: Option<String>,
    /// 加密类型
    #[serde(default)]
    pub encrypt_type: AttachmentEncryptType,
    /// 加密密钥 (Base64编码)
    pub encryption_key: Option<String>,
    /// URL 有效期 (秒，默认3600)
    pub expires_in: Option<u64>,
    pub media_metadata: Option<FileMediaMetadataDto>,
    pub media_relation: Option<FileMediaRelationDto>,
}

/// 上传预签名 URL 响应
#[derive(Debug, Clone, Serialize)]
pub struct PresignedUploadResponse {
    /// 生成的文件ID
    pub file_id: String,
    /// 预签名上传 URL
    pub upload_url: String,
    /// URL 过期时间戳
    pub expires_at: i64,
    /// HTTP 方法 (PUT)
    pub method: String,
}

/// 请求下载预签名 URL (用于 direct_s3 模式的 private 桶)
#[derive(Debug, Clone, Deserialize)]
pub struct PresignedDownloadRequest {
    /// 存储桶
    pub bucket: String,
    /// 文件ID
    pub file_id: String,
    /// URL 有效期 (秒，默认3600)
    pub expires_in: Option<u64>,
}

/// 下载预签名 URL 响应
#[derive(Debug, Clone, Serialize)]
pub struct PresignedDownloadResponse {
    /// 文件ID
    pub file_id: String,
    /// 预签名下载 URL
    pub download_url: String,
    /// URL 过期时间戳
    pub expires_at: i64,
    /// HTTP 方法 (GET)
    pub method: String,
    /// 如果桶是 public 的，返回直接访问 URL
    pub direct_url: Option<String>,
}

/// 初始化分片上传预签名请求 (用于 direct_s3 模式)
#[derive(Debug, Clone, Deserialize)]
pub struct PresignedMultipartInitRequest {
    /// 存储桶
    pub bucket: String,
    /// 文件名
    pub filename: String,
    /// SDK 生成的文件ID（48B Base64URL，含bucket指纹）
    pub client_file_id: String,
    /// 文件总大小
    pub size: i64,
    /// 文件 MD5 (可选，用于秒传)
    pub md5: Option<String>,
    /// 加密类型
    #[serde(default)]
    pub encrypt_type: AttachmentEncryptType,
    /// 加密密钥 (Base64编码)
    pub encryption_key: Option<String>,
    /// URL 有效期 (秒，默认3600)
    pub expires_in: Option<u64>,
    pub media_metadata: Option<FileMediaMetadataDto>,
    pub media_relation: Option<FileMediaRelationDto>,
}

/// 分片上传预签名响应
#[derive(Debug, Clone, Serialize)]
pub struct PresignedMultipartInitResponse {
    /// 文件ID
    pub file_id: String,
    /// 上传ID
    pub upload_id: String,
    /// 分片大小
    pub part_size: u64,
    /// 总分片数
    pub total_parts: i32,
    /// 所有分片的预签名上传 URL
    pub part_urls: Vec<PresignedPartUrl>,
}

/// 刷新分片上传预签名 URL 请求 (用于 direct_s3 模式)
#[derive(Debug, Clone, Deserialize)]
pub struct PresignedMultipartRefreshRequest {
    /// 存储桶
    pub bucket: String,
    /// 文件ID
    pub file_id: String,
    /// 上传ID
    pub upload_id: String,
    /// 需要重新签发 URL 的分片编号，空数组表示全部分片
    #[serde(default)]
    pub part_numbers: Vec<i32>,
    /// URL 有效期 (秒，默认3600)
    pub expires_in: Option<u64>,
}

/// 刷新分片上传预签名 URL 响应
#[derive(Debug, Clone, Serialize)]
pub struct PresignedMultipartRefreshResponse {
    /// 文件ID
    pub file_id: String,
    /// 上传ID
    pub upload_id: String,
    /// 重新签发的分片预签名上传 URL
    pub part_urls: Vec<PresignedPartUrl>,
}

/// 单个分片的预签名 URL
#[derive(Debug, Clone, Serialize)]
pub struct PresignedPartUrl {
    /// 分片编号
    pub part_number: i32,
    /// 预签名上传 URL
    pub upload_url: String,
    /// URL 过期时间戳
    pub expires_at: i64,
}

/// 确认上传完成请求 (direct_s3 模式下客户端上传完成后调用)
#[derive(Debug, Clone, Deserialize)]
pub struct ConfirmUploadRequest {
    /// 存储桶
    pub bucket: String,
    /// 文件ID
    pub file_id: String,
    /// 上传后的 ETag (S3返回)
    pub etag: Option<String>,
    pub media_metadata: Option<FileMediaMetadataDto>,
    pub media_relation: Option<FileMediaRelationDto>,
}

/// 确认分片上传完成请求 (direct_s3 模式下客户端上传完成后调用)
#[derive(Debug, Clone, Deserialize)]
pub struct ConfirmMultipartRequest {
    /// 存储桶
    pub bucket: String,
    /// 文件ID
    pub file_id: String,
    /// 上传ID
    pub upload_id: String,
    /// 各分片信息 (包含 ETag)
    pub parts: Vec<PartInfoDto>,
    pub media_metadata: Option<FileMediaMetadataDto>,
    pub media_relation: Option<FileMediaRelationDto>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_file_id() {
        let user_id = 42_i64;
        let file_id = generate_file_id(
            1,
            user_id,
            AttachmentEncryptType::AesCbc,
            FileContentType::Image,
            "default",
        );

        // New format is Base64 URL-safe encoded 32-byte payload; parse and verify fields
        let parsed = parse_file_id(&file_id).expect("Should parse generated file_id");
        assert_eq!(parsed.1, 1);
        assert_eq!(parsed.3, AttachmentEncryptType::AesCbc);
        assert_eq!(parsed.4, FileContentType::Image);
        assert_eq!(parsed.5, bucket_fingerprint("default"));
    }

    #[test]
    fn test_parse_file_id() {
        let file_id = "1704067200_abc123def456_1_2_abcdef1234567890abcdef1234567890";
        let parsed = parse_file_id(file_id).unwrap();

        assert_eq!(parsed.0, 1704067200);
        assert_eq!(parsed.1, 0);
        assert_eq!(parsed.2, "abc123def456");
        assert_eq!(parsed.3, AttachmentEncryptType::AesCbc);
        assert_eq!(parsed.4, FileContentType::Video);
    }

    #[test]
    fn test_parse_base64_file_id_with_underscore_segments() {
        let file_id = (0..256)
            .map(|_| {
                generate_file_id(
                    1,
                    42,
                    AttachmentEncryptType::None,
                    FileContentType::Image,
                    "public",
                )
            })
            .find(|file_id| file_id.contains('_'))
            .expect("generated base64url fixture should contain underscore");
        let parsed = parse_file_id(&file_id).expect("base64url file id should parse");

        assert_eq!(parsed.1, 1);
        assert_eq!(parsed.3, AttachmentEncryptType::None);
        assert_eq!(parsed.4, FileContentType::Image);
        assert_eq!(parsed.5, bucket_fingerprint("public"));
    }

    #[test]
    fn test_file_content_type_from_mime() {
        assert_eq!(
            FileContentType::from_mime("image/jpeg"),
            FileContentType::Image
        );
        assert_eq!(
            FileContentType::from_mime("image/gif"),
            FileContentType::Gif
        );
        assert_eq!(
            FileContentType::from_mime("video/mp4"),
            FileContentType::Video
        );
        assert_eq!(
            FileContentType::from_mime("application/pdf"),
            FileContentType::Document
        );
        assert_eq!(
            FileContentType::from_mime("application/zip"),
            FileContentType::Archive
        );
    }
}
