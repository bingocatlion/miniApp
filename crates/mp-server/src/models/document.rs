#![allow(dead_code)]

//! 文档元数据模型
//!
//! 文档与文件是 N:1 的关系，每个文档都是对文件的引用
//! 文档ID格式: 文档uuid_用户哈希_创建时间戳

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
use crate::schema::documents;

// ============================================================================
// 文档类型枚举
// ============================================================================

/// 文档类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "diesel-backend", derive(AsExpression, FromSqlRow))]
#[cfg_attr(feature = "diesel-backend", diesel(sql_type = crate::schema::sql_types::DocumentType))]
pub enum DocumentType {
    /// 图片
    Image,
    /// 视频
    Video,
    /// 音频
    Audio,
    /// GIF动图
    Gif,
    /// PDF文档
    Pdf,
    /// Word文档
    Word,
    /// Excel表格
    Excel,
    /// PPT演示
    Powerpoint,
    /// 文本文件
    Text,
    /// 压缩包
    Archive,
    /// 其他
    Other,
}

impl Default for DocumentType {
    fn default() -> Self {
        Self::Other
    }
}

impl DocumentType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Gif => "gif",
            Self::Pdf => "pdf",
            Self::Word => "word",
            Self::Excel => "excel",
            Self::Powerpoint => "powerpoint",
            Self::Text => "text",
            Self::Archive => "archive",
            Self::Other => "other",
        }
    }

    /// 从文件扩展名推断文档类型
    pub fn from_extension(ext: &str) -> Self {
        match ext.to_lowercase().as_str() {
            // 图片
            "jpg" | "jpeg" | "png" | "webp" | "bmp" | "svg" | "ico" => Self::Image,
            "gif" => Self::Gif,

            // 视频
            "mp4" | "webm" | "avi" | "mov" | "mkv" | "flv" | "wmv" => Self::Video,

            // 音频
            "mp3" | "wav" | "ogg" | "flac" | "aac" | "wma" | "m4a" => Self::Audio,

            // 文档
            "pdf" => Self::Pdf,
            "doc" | "docx" | "odt" | "rtf" => Self::Word,
            "xls" | "xlsx" | "ods" | "csv" => Self::Excel,
            "ppt" | "pptx" | "odp" => Self::Powerpoint,
            "txt" | "md" | "json" | "xml" | "html" | "css" | "js" => Self::Text,

            // 压缩包
            "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" => Self::Archive,

            _ => Self::Other,
        }
    }

    /// 从 MIME 类型推断文档类型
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
        } else if lower == "application/pdf" {
            Self::Pdf
        } else if lower.contains("word") || lower.contains("document") {
            Self::Word
        } else if lower.contains("excel") || lower.contains("spreadsheet") {
            Self::Excel
        } else if lower.contains("powerpoint") || lower.contains("presentation") {
            Self::Powerpoint
        } else if lower.starts_with("text/") {
            Self::Text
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
impl ToSql<crate::schema::sql_types::DocumentType, Pg> for DocumentType {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Pg>) -> serialize::Result {
        <str as ToSql<VarChar, Pg>>::to_sql(self.as_str(), out)
    }
}

#[cfg(feature = "diesel-backend")]
impl FromSql<crate::schema::sql_types::DocumentType, Pg> for DocumentType {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        let s = <String as FromSql<VarChar, Pg>>::from_sql(bytes)?;
        match s.as_str() {
            "image" => Ok(Self::Image),
            "video" => Ok(Self::Video),
            "audio" => Ok(Self::Audio),
            "gif" => Ok(Self::Gif),
            "pdf" => Ok(Self::Pdf),
            "word" => Ok(Self::Word),
            "excel" => Ok(Self::Excel),
            "powerpoint" => Ok(Self::Powerpoint),
            "text" => Ok(Self::Text),
            "archive" => Ok(Self::Archive),
            "other" => Ok(Self::Other),
            _ => Ok(Self::Other),
        }
    }
}

// ============================================================================
// 文档实体
// ============================================================================

/// 文档元数据实体
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "diesel-backend", derive(Queryable, Selectable))]
#[cfg_attr(feature = "diesel-backend", diesel(table_name = documents))]
pub struct DocumentEntity {
    pub id: Uuid,
    pub document_id: String,
    pub file_id: Uuid,
    pub decrypt_key: Option<String>,
    pub doc_type: DocumentType,
    pub creator_id: i64,
    pub metadata: Option<serde_json::Value>,
    pub description: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub app_id: i64,
}

/// 新建文档
#[derive(Debug, Clone)]
#[cfg_attr(feature = "diesel-backend", derive(Insertable))]
#[cfg_attr(feature = "diesel-backend", diesel(table_name = documents))]
pub struct NewDocumentEntity {
    pub id: Uuid,
    pub app_id: i64,
    pub document_id: String,
    pub file_id: Uuid,
    pub decrypt_key: Option<String>,
    pub doc_type: DocumentType,
    pub creator_id: i64,
    pub metadata: Option<serde_json::Value>,
    pub description: Option<String>,
}

/// 更新文档
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "diesel-backend", derive(AsChangeset))]
#[cfg_attr(feature = "diesel-backend", diesel(table_name = documents))]
pub struct UpdateDocumentEntity {
    pub metadata: Option<serde_json::Value>,
    pub description: Option<String>,
    pub deleted_at: Option<DateTime<Utc>>,
}

// ============================================================================
// 文档ID生成
// ============================================================================

/// 生成文档ID
///
/// 格式: 文档uuid_用户哈希_创建时间戳
pub fn generate_document_id(user_id: i64) -> String {
    let doc_uuid = Uuid::new_v4().to_string().replace("-", "");
    let user_hash = &format!("{:x}", md5::compute(user_id.to_be_bytes()))[..12];
    let timestamp = Utc::now().timestamp();

    format!("{}_{}_{}", doc_uuid, user_hash, timestamp)
}

/// 解析文档ID
///
/// 返回 (文档UUID, 用户哈希, 时间戳)
pub fn parse_document_id(document_id: &str) -> Option<(String, String, i64)> {
    let parts: Vec<&str> = document_id.split('_').collect();

    if parts.len() != 3 {
        return None;
    }

    let doc_uuid = parts[0].to_string();
    let user_hash = parts[1].to_string();
    let timestamp = parts[2].parse::<i64>().ok()?;

    Some((doc_uuid, user_hash, timestamp))
}

// ============================================================================
// API 请求/响应模型
// ============================================================================

/// 文档信息响应
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocumentInfo {
    pub document_id: String,
    pub file_id: String,
    pub doc_type: DocumentType,
    pub description: Option<String>,
    pub metadata: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
}

impl From<DocumentEntity> for DocumentInfo {
    fn from(entity: DocumentEntity) -> Self {
        Self {
            document_id: entity.document_id,
            file_id: entity.file_id.to_string(),
            doc_type: entity.doc_type,
            description: entity.description,
            metadata: entity.metadata,
            created_at: entity.created_at,
        }
    }
}

/// 创建文档请求
#[derive(Debug, Clone, Deserialize)]
pub struct CreateDocumentRequest {
    /// 关联的文件ID (文件的 file_id 字段)
    pub file_id: String,
    /// 文件解密密钥 (如果文件是加密的)
    pub decrypt_key: Option<String>,
    /// 文档类型 (可选，默认从文件推断)
    pub doc_type: Option<DocumentType>,
    /// 描述
    pub description: Option<String>,
    /// 额外元数据
    pub metadata: Option<serde_json::Value>,
}

/// 创建文档响应
#[derive(Debug, Clone, Serialize)]
pub struct CreateDocumentResponse {
    pub document_id: String,
    pub file_id: String,
    pub doc_type: DocumentType,
    pub created_at: DateTime<Utc>,
}

/// 文档元数据
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DocumentMetadata {
    /// 缩略图URL
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,

    /// 图片/视频宽度
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<i32>,

    /// 图片/视频高度
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<i32>,

    /// 视频/音频时长 (秒)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,

    /// 文档页数
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_count: Option<i32>,

    /// 音频采样率
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<i32>,

    /// 比特率
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<i32>,

    /// 自定义标签
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_document_id() {
        let user_id = 42_i64;
        let doc_id = generate_document_id(user_id);

        let parts: Vec<&str> = doc_id.split('_').collect();
        assert_eq!(parts.len(), 3);
    }

    #[test]
    fn test_parse_document_id() {
        let doc_id = "abcdef1234567890abcdef1234567890_abc123def456_1704067200";
        let parsed = parse_document_id(doc_id).unwrap();

        assert_eq!(parsed.0, "abcdef1234567890abcdef1234567890");
        assert_eq!(parsed.1, "abc123def456");
        assert_eq!(parsed.2, 1704067200);
    }

    #[test]
    fn test_document_type_from_extension() {
        assert_eq!(DocumentType::from_extension("jpg"), DocumentType::Image);
        assert_eq!(DocumentType::from_extension("gif"), DocumentType::Gif);
        assert_eq!(DocumentType::from_extension("mp4"), DocumentType::Video);
        assert_eq!(DocumentType::from_extension("pdf"), DocumentType::Pdf);
        assert_eq!(DocumentType::from_extension("zip"), DocumentType::Archive);
    }

    #[test]
    fn test_document_type_from_mime() {
        assert_eq!(DocumentType::from_mime("image/jpeg"), DocumentType::Image);
        assert_eq!(DocumentType::from_mime("image/gif"), DocumentType::Gif);
        assert_eq!(DocumentType::from_mime("video/mp4"), DocumentType::Video);
        assert_eq!(
            DocumentType::from_mime("application/pdf"),
            DocumentType::Pdf
        );
    }
}
