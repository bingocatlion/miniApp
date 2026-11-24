#![allow(dead_code)]

//! 存储工具函数

use std::path::{Path, PathBuf};
use tokio::io::AsyncReadExt;

/// Looks up S3 object metadata with a distinct missing-object outcome.
#[cfg(feature = "s3-storage")]
pub(super) async fn s3_head_object(
    client: &aws_sdk_s3::Client,
    bucket: &str,
    file_id: &str,
) -> Result<aws_sdk_s3::operation::head_object::HeadObjectOutput, super::StorageError> {
    client
        .head_object()
        .bucket(bucket)
        .key(file_id)
        .send()
        .await
        .map_err(|error| {
            if error
                .as_service_error()
                .is_some_and(|error| error.is_not_found())
            {
                super::StorageError::NotFound(format!("{bucket}/{file_id}"))
            } else {
                super::StorageError::S3Error(error.to_string())
            }
        })
}

/// Opens a full or ranged S3 read and maps modeled missing-key errors.
#[cfg(feature = "s3-storage")]
pub(super) async fn s3_get_object(
    client: &aws_sdk_s3::Client,
    bucket: &str,
    file_id: &str,
    range: Option<String>,
) -> Result<aws_sdk_s3::operation::get_object::GetObjectOutput, super::StorageError> {
    client
        .get_object()
        .bucket(bucket)
        .key(file_id)
        .set_range(range)
        .send()
        .await
        .map_err(|error| {
            if error
                .as_service_error()
                .is_some_and(|error| error.is_no_such_key())
            {
                super::StorageError::NotFound(format!("{bucket}/{file_id}"))
            } else {
                super::StorageError::S3Error(error.to_string())
            }
        })
}

/// Tests object existence while preserving authorization and transport failures.
#[cfg(feature = "s3-storage")]
pub(super) async fn s3_object_exists(
    client: &aws_sdk_s3::Client,
    bucket: &str,
    file_id: &str,
) -> Result<bool, super::StorageError> {
    match s3_head_object(client, bucket, file_id).await {
        Ok(_) => Ok(true),
        Err(super::StorageError::NotFound(_)) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Maps a retired S3 upload to the same error returned by local multipart operations.
#[cfg(feature = "s3-storage")]
pub(super) fn s3_multipart_error(
    error: aws_sdk_s3::error::SdkError<impl aws_sdk_s3::error::ProvideErrorMetadata>,
    upload_id: &str,
) -> super::StorageError {
    use aws_sdk_s3::error::ProvideErrorMetadata;
    match error
        .as_service_error()
        .and_then(ProvideErrorMetadata::code)
    {
        Some("NoSuchUpload") => {
            super::StorageError::MultipartError(format!("Upload {upload_id} not found"))
        }
        Some("InvalidPart" | "InvalidPartOrder" | "EntityTooSmall") => {
            super::StorageError::PartReceiptMismatch
        }
        _ => super::StorageError::S3Error(error.to_string()),
    }
}

/// Reads all native S3 part pages and preserves upload-missing and service errors.
#[cfg(feature = "s3-storage")]
pub(super) async fn s3_list_parts(
    client: &aws_sdk_s3::Client,
    bucket: &str,
    file_id: &str,
    upload_id: &str,
) -> Result<Vec<super::PartInfo>, super::StorageError> {
    let mut pages = client
        .list_parts()
        .bucket(bucket)
        .key(file_id)
        .upload_id(upload_id)
        .into_paginator()
        .send();
    let mut parts = Vec::new();
    let mut truncated = false;
    while let Some(result) = pages.next().await {
        let page = result.map_err(|error| s3_multipart_error(error, upload_id))?;
        truncated = page.is_truncated().unwrap_or(false);
        parts.extend(page.parts().iter().map(|part| {
            super::PartInfo {
                part_number: part.part_number().unwrap_or(0),
                etag: part
                    .e_tag()
                    .unwrap_or_default()
                    .trim_matches('"')
                    .to_owned(),
                size: part.size().unwrap_or(0) as u64,
            }
        }));
    }
    if truncated {
        return Err(super::StorageError::S3Error(
            "multipart listing ended before the final page".into(),
        ));
    }
    Ok(parts)
}

/// Resolves a requested end into the last byte returned by a satisfiable range.
pub(super) fn inclusive_range_end(
    total_size: u64,
    start: u64,
    end: Option<u64>,
) -> Result<u64, super::StorageError> {
    let last_byte = total_size.saturating_sub(1);
    let end = end.unwrap_or(last_byte).min(last_byte);
    if start >= total_size || start > end {
        return Err(super::StorageError::ValidationError(
            "requested byte range cannot be read from the object".into(),
        ));
    }
    Ok(end)
}

/// 计算数据的 MD5 哈希值
pub fn calculate_md5(data: &[u8]) -> String {
    let digest = md5::compute(data);
    format!("{:x}", digest)
}

/// 从异步读取器计算 MD5
pub async fn calculate_md5_from_reader<R>(mut reader: R) -> std::io::Result<String>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut context = md5::Context::new();
    let mut buffer = vec![0u8; 8192];

    loop {
        let n = reader.read(&mut buffer).await?;
        if n == 0 {
            break;
        }
        context.consume(&buffer[..n]);
    }

    let digest = context.finalize();
    Ok(format!("{:x}", digest))
}

/// 生成散列存储路径
///
/// 根据文件ID的前几个字符创建子目录，避免单目录文件过多
/// 例如: "abc123" -> "ab/c1/abc123"
pub fn generate_hash_path(file_id: &str) -> PathBuf {
    let id = file_id.replace('-', "");
    let part1 = &id[..2.min(id.len())];
    let part2 = &id[2.min(id.len())..4.min(id.len())];

    PathBuf::from(part1).join(part2).join(file_id)
}

/// 验证桶名称是否有效
pub fn validate_bucket_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 63 {
        return false;
    }

    // 只允许小写字母、数字和连字符
    name.chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

/// 验证文件ID格式
/// 格式: 时间戳_用户哈希_附件类型_文件类型_uuid
pub fn validate_file_id(file_id: &str) -> bool {
    let parts: Vec<&str> = file_id.split('_').collect();

    if parts.len() != 5 {
        return false;
    }

    // 验证时间戳 (数字)
    if !parts[0].chars().all(|c| c.is_ascii_digit()) {
        return false;
    }

    // 验证用户哈希 (16进制)
    if !parts[1].chars().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }

    // 验证附件类型 (0-255)
    if parts[2].parse::<u8>().is_err() {
        return false;
    }

    // 验证文件类型 (0-255)
    if parts[3].parse::<u8>().is_err() {
        return false;
    }

    // 验证 UUID (简单检查长度)
    parts[4].len() == 32 && parts[4].chars().all(|c| c.is_ascii_hexdigit())
}

/// 获取文件扩展名
pub fn get_extension(filename: &str) -> Option<&str> {
    Path::new(filename).extension().and_then(|ext| ext.to_str())
}

/// 根据扩展名推断 MIME 类型
pub fn guess_mime_type(filename: &str) -> Option<String> {
    let ext = get_extension(filename)?.to_lowercase();

    let mime = match ext.as_str() {
        // 图片
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",

        // 视频
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",

        // 音频
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "aac" => "audio/aac",

        // 文档
        "pdf" => "application/pdf",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",

        // 压缩包
        "zip" => "application/zip",
        "rar" => "application/x-rar-compressed",
        "7z" => "application/x-7z-compressed",
        "tar" => "application/x-tar",
        "gz" => "application/gzip",

        // 文本
        "txt" => "text/plain",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" => "application/javascript",
        "json" => "application/json",
        "xml" => "application/xml",
        "md" => "text/markdown",

        _ => return None,
    };

    Some(mime.to_string())
}

/// 安全化文件名，移除不安全字符
pub fn sanitize_filename(filename: &str) -> String {
    filename
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_calculate_md5() {
        let data = b"hello world";
        let hash = calculate_md5(data);
        assert_eq!(hash, "5eb63bbbe01eeed093cb22bb8f5acdc3");
    }

    #[test]
    fn test_generate_hash_path() {
        let path = generate_hash_path("abc123def456");
        assert_eq!(path, PathBuf::from("ab/c1/abc123def456"));
    }

    #[test]
    fn test_validate_bucket_name() {
        assert!(validate_bucket_name("public"));
        assert!(validate_bucket_name("my-bucket"));
        assert!(!validate_bucket_name(""));
        assert!(!validate_bucket_name("-bucket"));
        assert!(!validate_bucket_name("bucket-"));
        assert!(!validate_bucket_name("BUCKET"));
    }

    #[test]
    fn test_validate_file_id() {
        // 有效格式: 时间戳_用户哈希_附件类型_文件类型_uuid
        assert!(validate_file_id(
            "1704067200_abc123def456_1_2_abcdef1234567890abcdef1234567890"
        ));
        assert!(!validate_file_id("invalid"));
        assert!(!validate_file_id("1234_hash_type")); // 缺少部分
    }

    #[test]
    fn test_guess_mime_type() {
        assert_eq!(guess_mime_type("image.jpg"), Some("image/jpeg".to_string()));
        assert_eq!(guess_mime_type("video.mp4"), Some("video/mp4".to_string()));
        assert_eq!(guess_mime_type("file.unknown"), None);
    }

    #[test]
    fn test_sanitize_filename() {
        assert_eq!(sanitize_filename("hello world.txt"), "hello_world.txt");
        assert_eq!(sanitize_filename("file@#$.pdf"), "file___.pdf");
    }
}
