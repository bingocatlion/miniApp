//! 文件上传下载 API
//!
//! 提供文件上传、下载、秒传检查和分片上传功能

use actix_multipart::Multipart;
use actix_web::{delete, get, post, web, HttpRequest, HttpResponse};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::audit::{AuditAction, AuditLog, AuditLogManager};
use crate::config::AppConfig;
use crate::errors::{ErrorCode, ErrorResponse, PagedResponse, SuccessResponse};
use crate::i18n::I18n;
use crate::middleware::i18n::get_locale;
use crate::middleware::{AuthenticatedUser, Permission};
use crate::models::file::{
    AbortMultipartRequest, AttachmentEncryptType, CheckMd5Request, CheckMd5Response,
    CompleteMultipartRequest, ConfirmMultipartRequest, ConfirmUploadRequest, FileContentType,
    FileMediaMetadataDto, FileMediaRelationDto, InitMultipartRequest, PresignedDownloadRequest,
    PresignedMultipartInitRequest, PresignedMultipartRefreshRequest, PresignedUploadRequest,
    UploadPartRequest, UploadPartResponse, UploadRequest,
};
use crate::monitoring::SystemMetrics;
use crate::services::FileService;
use std::time::Instant;

#[derive(Debug, Clone, Copy)]
struct FileTraceSpec {
    span_name: &'static str,
    operation: &'static str,
    route: &'static str,
    multipart: bool,
    presigned: bool,
}

const FILE_UPLOAD_TRACE: FileTraceSpec = FileTraceSpec {
    span_name: "file.upload",
    operation: "upload",
    route: "/api/v1/files/upload",
    multipart: false,
    presigned: false,
};
const FILE_DOWNLOAD_TRACE: FileTraceSpec = FileTraceSpec {
    span_name: "file.download",
    operation: "download",
    route: "/api/v1/file-download/{file_id}",
    multipart: false,
    presigned: false,
};
const FILE_MULTIPART_INIT_TRACE: FileTraceSpec = FileTraceSpec {
    span_name: "file.multipartInit",
    operation: "multipart_init",
    route: "/api/v1/files/multipart/init",
    multipart: true,
    presigned: false,
};
const FILE_MULTIPART_UPLOAD_PART_TRACE: FileTraceSpec = FileTraceSpec {
    span_name: "file.multipartUploadPart",
    operation: "multipart_upload",
    route: "/api/v1/files/multipart/upload",
    multipart: true,
    presigned: false,
};
const FILE_MULTIPART_COMPLETE_TRACE: FileTraceSpec = FileTraceSpec {
    span_name: "file.multipartComplete",
    operation: "multipart_complete",
    route: "/api/v1/files/multipart/complete",
    multipart: true,
    presigned: false,
};
const FILE_MULTIPART_ABORT_TRACE: FileTraceSpec = FileTraceSpec {
    span_name: "file.multipartAbort",
    operation: "multipart_abort",
    route: "/api/v1/files/multipart/abort",
    multipart: true,
    presigned: false,
};
const FILE_PRESIGNED_UPLOAD_TRACE: FileTraceSpec = FileTraceSpec {
    span_name: "file.presignedUpload",
    operation: "presigned_upload",
    route: "/api/v1/files/presigned/upload",
    multipart: false,
    presigned: true,
};
const FILE_PRESIGNED_DOWNLOAD_TRACE: FileTraceSpec = FileTraceSpec {
    span_name: "file.presignedDownload",
    operation: "presigned_download",
    route: "/api/v1/files/presigned/download",
    multipart: false,
    presigned: true,
};
const FILE_CONFIRM_UPLOAD_TRACE: FileTraceSpec = FileTraceSpec {
    span_name: "file.confirmUpload",
    operation: "confirm_upload",
    route: "/api/v1/files/presigned/confirm",
    multipart: false,
    presigned: true,
};
const FILE_CONFIRM_MULTIPART_TRACE: FileTraceSpec = FileTraceSpec {
    span_name: "file.confirmMultipart",
    operation: "confirm_multipart",
    route: "/api/v1/files/presigned/multipart/complete",
    multipart: true,
    presigned: true,
};

#[cfg(test)]
const FILE_TRACE_SPECS: &[FileTraceSpec] = &[
    FILE_UPLOAD_TRACE,
    FILE_DOWNLOAD_TRACE,
    FILE_MULTIPART_INIT_TRACE,
    FILE_MULTIPART_UPLOAD_PART_TRACE,
    FILE_MULTIPART_COMPLETE_TRACE,
    FILE_MULTIPART_ABORT_TRACE,
    FILE_PRESIGNED_UPLOAD_TRACE,
    FILE_PRESIGNED_DOWNLOAD_TRACE,
    FILE_CONFIRM_UPLOAD_TRACE,
    FILE_CONFIRM_MULTIPART_TRACE,
];

struct FileOperationMetricGuard<'a> {
    metrics: Option<web::Data<SystemMetrics>>,
    spec: &'a FileTraceSpec,
    started_at: Instant,
    status: &'static str,
}

impl<'a> FileOperationMetricGuard<'a> {
    fn new(metrics: Option<web::Data<SystemMetrics>>, spec: &'a FileTraceSpec) -> Self {
        Self {
            metrics,
            spec,
            started_at: Instant::now(),
            status: "error",
        }
    }

    fn mark_ok(&mut self) {
        self.status = "ok";
    }
}

impl Drop for FileOperationMetricGuard<'_> {
    fn drop(&mut self) {
        record_file_metric(
            self.metrics.as_ref(),
            self.spec,
            self.status,
            self.started_at,
        );
    }
}

fn file_operation_span(spec: &FileTraceSpec) -> tracing::Span {
    match spec.span_name {
        "file.upload" => tracing::info_span!(
            "file.upload",
            otel.name = spec.span_name,
            file.operation = spec.operation,
            http.route = spec.route,
            file.multipart = spec.multipart,
            file.presigned = spec.presigned
        ),
        "file.download" => tracing::info_span!(
            "file.download",
            otel.name = spec.span_name,
            file.operation = spec.operation,
            http.route = spec.route,
            file.multipart = spec.multipart,
            file.presigned = spec.presigned
        ),
        "file.multipartInit" => tracing::info_span!(
            "file.multipartInit",
            otel.name = spec.span_name,
            file.operation = spec.operation,
            http.route = spec.route,
            file.multipart = spec.multipart,
            file.presigned = spec.presigned
        ),
        "file.multipartUploadPart" => tracing::info_span!(
            "file.multipartUploadPart",
            otel.name = spec.span_name,
            file.operation = spec.operation,
            http.route = spec.route,
            file.multipart = spec.multipart,
            file.presigned = spec.presigned
        ),
        "file.multipartComplete" => tracing::info_span!(
            "file.multipartComplete",
            otel.name = spec.span_name,
            file.operation = spec.operation,
            http.route = spec.route,
            file.multipart = spec.multipart,
            file.presigned = spec.presigned
        ),
        "file.multipartAbort" => tracing::info_span!(
            "file.multipartAbort",
            otel.name = spec.span_name,
            file.operation = spec.operation,
            http.route = spec.route,
            file.multipart = spec.multipart,
            file.presigned = spec.presigned
        ),
        "file.presignedUpload" => tracing::info_span!(
            "file.presignedUpload",
            otel.name = spec.span_name,
            file.operation = spec.operation,
            http.route = spec.route,
            file.multipart = spec.multipart,
            file.presigned = spec.presigned
        ),
        "file.presignedDownload" => tracing::info_span!(
            "file.presignedDownload",
            otel.name = spec.span_name,
            file.operation = spec.operation,
            http.route = spec.route,
            file.multipart = spec.multipart,
            file.presigned = spec.presigned
        ),
        "file.confirmUpload" => tracing::info_span!(
            "file.confirmUpload",
            otel.name = spec.span_name,
            file.operation = spec.operation,
            http.route = spec.route,
            file.multipart = spec.multipart,
            file.presigned = spec.presigned
        ),
        "file.confirmMultipart" => tracing::info_span!(
            "file.confirmMultipart",
            otel.name = spec.span_name,
            file.operation = spec.operation,
            http.route = spec.route,
            file.multipart = spec.multipart,
            file.presigned = spec.presigned
        ),
        _ => tracing::info_span!(
            "file.operation",
            otel.name = spec.span_name,
            file.operation = spec.operation,
            http.route = spec.route,
            file.multipart = spec.multipart,
            file.presigned = spec.presigned
        ),
    }
}

fn record_file_metric(
    metrics: Option<&web::Data<SystemMetrics>>,
    spec: &FileTraceSpec,
    status: &str,
    started_at: Instant,
) {
    if let Some(metrics) = metrics {
        metrics.record_file_operation(
            spec.operation,
            status,
            started_at.elapsed().as_micros().min(u128::from(u64::MAX)) as u64,
        );
    }
}

fn record_file_bytes(metrics: Option<&web::Data<SystemMetrics>>, direction: &str, bytes: u64) {
    if let Some(metrics) = metrics {
        metrics.record_file_bytes(direction, bytes);
    }
}

fn record_file_part(metrics: Option<&web::Data<SystemMetrics>>, status: &str) {
    if let Some(metrics) = metrics {
        metrics.record_file_multipart_part(FILE_MULTIPART_UPLOAD_PART_TRACE.operation, status);
    }
}

fn normalized_app_id(app_id: Option<i64>) -> i64 {
    app_id
        .filter(|value| *value > 0)
        .unwrap_or_else(crate::config::get_default_app_id)
}

/// 从请求头中提取 app_id (X-App-Id)
fn extract_app_id(req: &HttpRequest) -> i64 {
    normalized_app_id(
        req.headers()
            .get("X-App-Id")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<i64>().ok()),
    )
}

fn app_error_response(err: crate::errors::AppError, i18n: &I18n, locale: &str) -> HttpResponse {
    let msg = err
        .message
        .clone()
        .unwrap_or_else(|| i18n.error(locale, err.code.i18n_key()));
    ErrorResponse::new(err.code, msg).to_response(err.code.http_status())
}

async fn read_text_field(mut field: actix_multipart::Field) -> Result<String, HttpResponse> {
    let mut data = Vec::new();
    while let Some(chunk) = field.next().await {
        match chunk {
            Ok(bytes) => data.extend_from_slice(&bytes),
            Err(e) => {
                tracing::error!("读取 multipart 文本字段失败: {}", e);
                return Err(ErrorResponse::new(
                    ErrorCode::InvalidParams,
                    "invalid multipart field".to_string(),
                )
                .to_response(ErrorCode::InvalidParams.http_status()));
            }
        }
    }
    String::from_utf8(data).map_err(|e| {
        ErrorResponse::new(
            ErrorCode::InvalidParams,
            format!("multipart field is not utf8: {}", e),
        )
        .to_response(ErrorCode::InvalidParams.http_status())
    })
}

/// 查询参数
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
pub struct FileQuery {
    /// 存储桶
    pub bucket: Option<String>,
    /// 页码
    pub page: Option<usize>,
    /// 每页数量
    pub page_size: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct AdminFileListQuery {
    pub app_id: Option<i64>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub q: Option<String>,
    pub status: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct AdminFileListItem {
    pub app_id: i64,
    pub bucket: String,
    pub content_type: String,
    pub created_at: String,
    pub encrypted: bool,
    pub encrypt_type: String,
    pub file_id: String,
    pub filename: String,
    pub md5_hash: String,
    pub mime_type: Option<String>,
    pub owner_id: i64,
    pub size: i64,
    pub status: String,
    pub storage_mode: String,
    pub updated_at: String,
}

#[derive(Debug, Deserialize)]
pub struct AdminFileUploadListQuery {
    pub app_id: Option<i64>,
    pub file_id: Option<String>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub status: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct AdminFileUploadTaskItem {
    pub app_id: i64,
    pub bucket: String,
    pub completed_at: Option<String>,
    pub created_at: String,
    pub file_id: String,
    pub filename: String,
    pub is_multipart: bool,
    pub owner_id: i64,
    pub progress_percent: f64,
    pub size: i64,
    pub status: String,
    pub task_id: String,
    pub total_parts: Option<i32>,
    pub updated_at: String,
    pub upload_id: Option<String>,
    pub uploaded_bytes: i64,
    pub uploaded_parts: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct AdminFileSecurityListQuery {
    pub app_id: Option<i64>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub risk: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct AdminFileSecurityItem {
    pub app_id: i64,
    pub bucket: String,
    pub created_at: String,
    pub encrypted: bool,
    pub encrypt_type: String,
    pub file_id: String,
    pub filename: String,
    pub owner_id: i64,
    pub risk_level: String,
    pub risk_reasons: Vec<String>,
    pub size: i64,
    pub status: String,
    pub updated_at: String,
}

#[derive(Debug, Deserialize)]
pub struct AdminFileSecurityResolveBody {
    pub action: String,
    pub reason: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct AdminFileSecurityResolveResult {
    pub action: String,
    pub file_id: String,
    pub resolved: bool,
}

/// 下载查询参数
#[derive(Debug, Deserialize)]
pub struct DownloadQuery {
    /// 存储桶（默认 public）
    pub bucket: Option<String>,
    /// Range 请求起始字节
    pub start: Option<i64>,
    /// Range 请求结束字节
    pub end: Option<i64>,
}

// ============================================================================
// 文件上传 API
// ============================================================================

/// POST /api/v1/files/upload - 单文件上传
#[post("/api/v1/files/upload")]
pub async fn upload_file(
    req: HttpRequest,
    _config: web::Data<AppConfig>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    system_metrics: Option<web::Data<SystemMetrics>>,
    user: AuthenticatedUser,
    mut payload: Multipart,
) -> HttpResponse {
    let _span_guard = file_operation_span(&FILE_UPLOAD_TRACE).entered();
    let mut metric_guard =
        FileOperationMetricGuard::new(system_metrics.clone(), &FILE_UPLOAD_TRACE);
    let locale = get_locale(&req);
    let service = file_service.read().await;

    // 解析multipart表单
    let mut file_data: Option<Vec<u8>> = None;
    let mut original_name: Option<String> = None;
    let mut bucket: Option<String> = None;
    let mut md5: Option<String> = None;
    let mut encrypt_type: AttachmentEncryptType = AttachmentEncryptType::None;
    let mut encryption_key: Option<String> = None;
    let mut client_file_id: Option<String> = None;
    let mut content_type: Option<FileContentType> = None;
    let mut media_metadata: Option<FileMediaMetadataDto> = None;
    let mut media_relation: Option<FileMediaRelationDto> = None;

    while let Some(item) = payload.next().await {
        match item {
            Ok(mut field) => {
                let name = field.name().map(|s| s.to_string()).unwrap_or_default();
                match name.as_str() {
                    "file" => {
                        // 获取文件名
                        if let Some(cd) = field.content_disposition() {
                            original_name = cd.get_filename().map(|s| s.to_string());
                        }
                        // 读取文件内容
                        let mut data = Vec::new();
                        while let Some(chunk) = field.next().await {
                            match chunk {
                                Ok(bytes) => data.extend_from_slice(&bytes),
                                Err(e) => {
                                    tracing::error!("读取文件分块失败: {}", e);
                                    let msg =
                                        i18n.error(&locale, ErrorCode::FileUploadFailed.i18n_key());
                                    return ErrorResponse::new(ErrorCode::FileUploadFailed, msg)
                                        .to_response(ErrorCode::FileUploadFailed.http_status());
                                }
                            }
                        }
                        file_data = Some(data);
                    }
                    "bucket" => {
                        bucket = match read_text_field(field).await {
                            Ok(value) => Some(value),
                            Err(resp) => return resp,
                        };
                    }
                    "md5" => {
                        md5 = match read_text_field(field).await {
                            Ok(value) => Some(value),
                            Err(resp) => return resp,
                        };
                    }
                    "encrypt_type" => {
                        let s = match read_text_field(field).await {
                            Ok(value) => value,
                            Err(resp) => return resp,
                        };
                        let v: u8 = s.parse().unwrap_or(0);
                        encrypt_type = AttachmentEncryptType::from_u8(v);
                    }
                    "encryption_key" => {
                        encryption_key = match read_text_field(field).await {
                            Ok(value) => Some(value),
                            Err(resp) => return resp,
                        };
                    }
                    "client_file_id" => {
                        client_file_id = match read_text_field(field).await {
                            Ok(value) => Some(value),
                            Err(resp) => return resp,
                        };
                    }
                    "content_type" => {
                        let s = match read_text_field(field).await {
                            Ok(value) => value,
                            Err(resp) => return resp,
                        };
                        content_type = s
                            .parse::<u8>()
                            .ok()
                            .map(FileContentType::from_u8)
                            .or_else(|| Some(FileContentType::from_mime(&s)));
                    }
                    "media_metadata" => {
                        let s = match read_text_field(field).await {
                            Ok(value) => value,
                            Err(resp) => return resp,
                        };
                        match serde_json::from_str::<FileMediaMetadataDto>(&s) {
                            Ok(value) => media_metadata = Some(value),
                            Err(e) => {
                                return ErrorResponse::new(
                                    ErrorCode::InvalidParams,
                                    format!("invalid media_metadata json: {}", e),
                                )
                                .to_response(ErrorCode::InvalidParams.http_status());
                            }
                        }
                    }
                    "media_relation" => {
                        let s = match read_text_field(field).await {
                            Ok(value) => value,
                            Err(resp) => return resp,
                        };
                        match serde_json::from_str::<FileMediaRelationDto>(&s) {
                            Ok(value) => media_relation = Some(value),
                            Err(e) => {
                                return ErrorResponse::new(
                                    ErrorCode::InvalidParams,
                                    format!("invalid media_relation json: {}", e),
                                )
                                .to_response(ErrorCode::InvalidParams.http_status());
                            }
                        }
                    }
                    _ => {}
                }
            }
            Err(e) => {
                tracing::error!("解析multipart失败: {}", e);
                let msg = i18n.error(&locale, ErrorCode::FileUploadFailed.i18n_key());
                return ErrorResponse::new(ErrorCode::FileUploadFailed, msg)
                    .to_response(ErrorCode::FileUploadFailed.http_status());
            }
        }
    }

    // 验证必须字段
    let file_data = match file_data {
        Some(data) => data,
        None => {
            let msg = i18n.error(&locale, ErrorCode::InvalidParams.i18n_key());
            return ErrorResponse::new(ErrorCode::InvalidParams, msg)
                .to_response(ErrorCode::InvalidParams.http_status());
        }
    };
    let original_name = original_name.unwrap_or_else(|| "unnamed".to_string());
    let bucket = bucket.unwrap_or_else(|| "default".to_string());
    let client_file_id = client_file_id.unwrap_or_default();

    // 构建上传请求
    let upload_req = UploadRequest {
        bucket,
        filename: original_name,
        client_file_id,
        encrypt_type,
        content_type,
        md5,
        encryption_key,
        media_metadata,
        media_relation,
    };

    // 调用 Service 上传文件
    let app_id = extract_app_id(&req);
    let upload_size = file_data.len() as u64;
    match service
        .upload_file(user.user_id, app_id, upload_req, file_data)
        .await
    {
        Ok(response) => {
            metric_guard.mark_ok();
            record_file_bytes(system_metrics.as_ref(), "upload", upload_size);
            HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), response))
        }
        Err(e) => {
            tracing::error!("文件上传失败: {:?}", e);
            app_error_response(e, &i18n, &locale)
        }
    }
}

// ============================================================================
// 文件系统配置 API
// ============================================================================

/// GET /api/v1/files/fs-config - 获取文件系统配置
///
/// 返回服务器支持的存储模式、桶信息、上传限制等配置
#[get("/api/v1/files/fs-config")]
pub async fn get_fs_config(
    file_service: web::Data<Arc<RwLock<FileService>>>,
    _user: AuthenticatedUser,
) -> HttpResponse {
    let service = file_service.read().await;
    let config = service.get_fs_config();
    HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), config))
}

// ============================================================================
// 文件下载 API
// ============================================================================

/// GET /api/v1/file-download/{file_id} - 下载文件
#[get("/api/v1/file-download/{file_id}")]
pub async fn download_file(
    req: HttpRequest,
    path: web::Path<String>,
    query: web::Query<DownloadQuery>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    system_metrics: Option<web::Data<SystemMetrics>>,
    user: AuthenticatedUser,
) -> HttpResponse {
    let _span_guard = file_operation_span(&FILE_DOWNLOAD_TRACE).entered();
    let mut metric_guard =
        FileOperationMetricGuard::new(system_metrics.clone(), &FILE_DOWNLOAD_TRACE);
    let locale = get_locale(&req);
    let file_id = path.into_inner();
    let service = file_service.read().await;

    // 获取 bucket，默认使用 public
    let bucket = query.bucket.as_deref().unwrap_or("public");

    // 检查是否为 Range 请求
    if let (Some(start), Some(end)) = (query.start, query.end) {
        match service
            .download_file_range(user.user_id, &file_id, bucket, start, end)
            .await
        {
            Ok(result) => {
                // 读取流内容
                use tokio::io::AsyncReadExt;
                let mut data = Vec::new();
                let mut stream = result.stream;
                if let Err(e) = stream.read_to_end(&mut data).await {
                    tracing::error!("读取范围数据失败: {:?}", e);
                    let msg = i18n.error(&locale, ErrorCode::StorageError.i18n_key());
                    return ErrorResponse::new(ErrorCode::StorageError, msg)
                        .to_response(ErrorCode::StorageError.http_status());
                }

                metric_guard.mark_ok();
                record_file_bytes(system_metrics.as_ref(), "download", data.len() as u64);
                HttpResponse::PartialContent()
                    .insert_header(("Content-Type", "application/octet-stream"))
                    .insert_header((
                        "Content-Range",
                        format!(
                            "bytes {}-{}/{}",
                            result.start, result.end, result.total_size
                        ),
                    ))
                    .insert_header(("Accept-Ranges", "bytes"))
                    .body(data)
            }
            Err(e) => {
                tracing::error!("Range 下载失败: {:?}", e);
                let msg = i18n.error(&locale, ErrorCode::FileNotFound.i18n_key());
                ErrorResponse::new(ErrorCode::FileNotFound, msg)
                    .to_response(ErrorCode::FileNotFound.http_status())
            }
        }
    } else {
        // 普通下载
        match service.download_file(user.user_id, &file_id, bucket).await {
            Ok(data) => {
                metric_guard.mark_ok();
                record_file_bytes(system_metrics.as_ref(), "download", data.len() as u64);
                HttpResponse::Ok()
                    .insert_header(("Content-Type", "application/octet-stream"))
                    .body(data)
            }
            Err(e) => {
                tracing::error!("文件下载失败: {:?}", e);
                let msg = i18n.error(&locale, ErrorCode::FileNotFound.i18n_key());
                ErrorResponse::new(ErrorCode::FileNotFound, msg)
                    .to_response(ErrorCode::FileNotFound.http_status())
            }
        }
    }
}

// ============================================================================
// MD5 秒传检查 API
// ============================================================================

/// POST /api/v1/files/check-md5 - MD5 秒传检查
#[post("/api/v1/files/check-md5")]
pub async fn check_md5(
    req: HttpRequest,
    body: web::Json<CheckMd5Request>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    _user: AuthenticatedUser,
) -> HttpResponse {
    let locale = get_locale(&req);
    let service = file_service.read().await;

    let app_id = extract_app_id(&req);
    match service.check_by_md5(app_id, &body.bucket, &body.md5).await {
        Ok(Some((file_id, encryption_key))) => HttpResponse::Ok().json(SuccessResponse::with_data(
            "success".to_string(),
            CheckMd5Response {
                exists: true,
                file_id: Some(file_id),
                encryption_key,
            },
        )),
        Ok(None) => HttpResponse::Ok().json(SuccessResponse::with_data(
            "success".to_string(),
            CheckMd5Response {
                exists: false,
                file_id: None,
                encryption_key: None,
            },
        )),
        Err(e) => {
            tracing::error!("MD5 检查失败: {:?}", e);
            let msg = i18n.error(&locale, ErrorCode::StorageError.i18n_key());
            ErrorResponse::new(ErrorCode::StorageError, msg)
                .to_response(ErrorCode::StorageError.http_status())
        }
    }
}

// ============================================================================
// 分片上传 API
// ============================================================================

/// POST /api/v1/files/multipart/init - 初始化分片上传
#[post("/api/v1/files/multipart/init")]
pub async fn init_multipart(
    req: HttpRequest,
    body: web::Json<InitMultipartRequest>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    system_metrics: Option<web::Data<SystemMetrics>>,
    user: AuthenticatedUser,
) -> HttpResponse {
    let _span_guard = file_operation_span(&FILE_MULTIPART_INIT_TRACE).entered();
    let mut metric_guard =
        FileOperationMetricGuard::new(system_metrics, &FILE_MULTIPART_INIT_TRACE);
    let locale = get_locale(&req);
    let service = file_service.read().await;

    let app_id = extract_app_id(&req);
    match service
        .init_multipart(user.user_id, app_id, body.into_inner())
        .await
    {
        Ok(response) => {
            metric_guard.mark_ok();
            HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), response))
        }
        Err(e) => {
            tracing::error!("初始化分片上传失败: {:?}", e);
            app_error_response(e, &i18n, &locale)
        }
    }
}

/// POST /api/v1/files/multipart/upload - 上传分片
#[post("/api/v1/files/multipart/upload")]
pub async fn upload_part(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    system_metrics: Option<web::Data<SystemMetrics>>,
    _user: AuthenticatedUser,
    mut payload: Multipart,
) -> HttpResponse {
    let _span_guard = file_operation_span(&FILE_MULTIPART_UPLOAD_PART_TRACE).entered();
    let mut metric_guard =
        FileOperationMetricGuard::new(system_metrics.clone(), &FILE_MULTIPART_UPLOAD_PART_TRACE);
    let locale = get_locale(&req);
    let service = file_service.read().await;

    // 解析multipart表单
    let mut file_id: Option<String> = None;
    let mut upload_id: Option<String> = None;
    let mut part_number: Option<i32> = None;
    let mut part_data: Option<Vec<u8>> = None;

    while let Some(item) = payload.next().await {
        match item {
            Ok(mut field) => {
                let name = field.name().map(|s| s.to_string()).unwrap_or_default();
                match name.as_str() {
                    "file" | "data" => {
                        let mut data = Vec::new();
                        while let Some(chunk) = field.next().await {
                            match chunk {
                                Ok(bytes) => data.extend_from_slice(&bytes),
                                Err(e) => {
                                    tracing::error!("读取分片数据失败: {}", e);
                                    let msg = i18n.error(
                                        &locale,
                                        ErrorCode::MultipartUploadFailed.i18n_key(),
                                    );
                                    return ErrorResponse::new(
                                        ErrorCode::MultipartUploadFailed,
                                        msg,
                                    )
                                    .to_response(ErrorCode::MultipartUploadFailed.http_status());
                                }
                            }
                        }
                        part_data = Some(data);
                    }
                    "file_id" => {
                        let mut data = Vec::new();
                        while let Some(chunk) = field.next().await {
                            match chunk {
                                Ok(bytes) => data.extend_from_slice(&bytes),
                                Err(e) => {
                                    tracing::error!("读取分片 file_id 失败: {}", e);
                                    let msg = i18n.error(
                                        &locale,
                                        ErrorCode::MultipartUploadFailed.i18n_key(),
                                    );
                                    return ErrorResponse::new(
                                        ErrorCode::MultipartUploadFailed,
                                        msg,
                                    )
                                    .to_response(ErrorCode::MultipartUploadFailed.http_status());
                                }
                            }
                        }
                        file_id = String::from_utf8(data).ok();
                    }
                    "upload_id" => {
                        let mut data = Vec::new();
                        while let Some(chunk) = field.next().await {
                            match chunk {
                                Ok(bytes) => data.extend_from_slice(&bytes),
                                Err(e) => {
                                    tracing::error!("读取分片 upload_id 失败: {}", e);
                                    let msg = i18n.error(
                                        &locale,
                                        ErrorCode::MultipartUploadFailed.i18n_key(),
                                    );
                                    return ErrorResponse::new(
                                        ErrorCode::MultipartUploadFailed,
                                        msg,
                                    )
                                    .to_response(ErrorCode::MultipartUploadFailed.http_status());
                                }
                            }
                        }
                        upload_id = String::from_utf8(data).ok();
                    }
                    "part_number" => {
                        let mut data = Vec::new();
                        while let Some(chunk) = field.next().await {
                            match chunk {
                                Ok(bytes) => data.extend_from_slice(&bytes),
                                Err(e) => {
                                    tracing::error!("读取分片 part_number 失败: {}", e);
                                    let msg = i18n.error(
                                        &locale,
                                        ErrorCode::MultipartUploadFailed.i18n_key(),
                                    );
                                    return ErrorResponse::new(
                                        ErrorCode::MultipartUploadFailed,
                                        msg,
                                    )
                                    .to_response(ErrorCode::MultipartUploadFailed.http_status());
                                }
                            }
                        }
                        if let Ok(s) = String::from_utf8(data) {
                            part_number = s.parse().ok();
                        }
                    }
                    _ => {}
                }
            }
            Err(e) => {
                tracing::error!("解析multipart失败: {}", e);
                let msg = i18n.error(&locale, ErrorCode::MultipartUploadFailed.i18n_key());
                return ErrorResponse::new(ErrorCode::MultipartUploadFailed, msg)
                    .to_response(ErrorCode::MultipartUploadFailed.http_status());
            }
        }
    }

    // 验证必须字段
    let (file_id, upload_id, part_number, part_data) =
        match (file_id, upload_id, part_number, part_data) {
            (Some(fid), Some(uid), Some(pn), Some(pd)) => (fid, uid, pn, pd),
            _ => {
                let msg = i18n.error(&locale, ErrorCode::InvalidParams.i18n_key());
                return ErrorResponse::new(ErrorCode::InvalidParams, msg)
                    .to_response(ErrorCode::InvalidParams.http_status());
            }
        };

    // 构建上传分片请求
    let upload_req = UploadPartRequest {
        file_id,
        upload_id,
        part_number,
    };

    let part_size = part_data.len() as u64;
    match service.upload_part(upload_req, part_data).await {
        Ok(part_info) => {
            metric_guard.mark_ok();
            record_file_bytes(system_metrics.as_ref(), "upload", part_size);
            record_file_part(system_metrics.as_ref(), "ok");
            HttpResponse::Ok().json(SuccessResponse::with_data(
                "success".to_string(),
                UploadPartResponse {
                    part_number: part_info.part_number,
                    etag: part_info.etag,
                },
            ))
        }
        Err(e) => {
            record_file_part(system_metrics.as_ref(), "error");
            tracing::error!("分片上传失败: {:?}", e);
            let msg = i18n.error(&locale, ErrorCode::MultipartUploadFailed.i18n_key());
            ErrorResponse::new(ErrorCode::MultipartUploadFailed, msg)
                .to_response(ErrorCode::MultipartUploadFailed.http_status())
        }
    }
}

/// POST /api/v1/files/multipart/complete - 完成分片上传
#[post("/api/v1/files/multipart/complete")]
pub async fn complete_multipart(
    req: HttpRequest,
    body: web::Json<CompleteMultipartRequest>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    system_metrics: Option<web::Data<SystemMetrics>>,
    _user: AuthenticatedUser,
) -> HttpResponse {
    let _span_guard = file_operation_span(&FILE_MULTIPART_COMPLETE_TRACE).entered();
    let mut metric_guard =
        FileOperationMetricGuard::new(system_metrics, &FILE_MULTIPART_COMPLETE_TRACE);
    let locale = get_locale(&req);
    let service = file_service.read().await;

    match service.complete_multipart(body.into_inner()).await {
        Ok(response) => {
            metric_guard.mark_ok();
            HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), response))
        }
        Err(e) => {
            tracing::error!("完成分片上传失败: {:?}", e);
            let msg = i18n.error(&locale, ErrorCode::MultipartCompleteFailed.i18n_key());
            ErrorResponse::new(ErrorCode::MultipartCompleteFailed, msg)
                .to_response(ErrorCode::MultipartCompleteFailed.http_status())
        }
    }
}

/// POST /api/v1/files/multipart/abort - 取消分片上传
#[post("/api/v1/files/multipart/abort")]
pub async fn abort_multipart(
    req: HttpRequest,
    body: web::Json<AbortMultipartRequest>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    system_metrics: Option<web::Data<SystemMetrics>>,
    _user: AuthenticatedUser,
) -> HttpResponse {
    let _span_guard = file_operation_span(&FILE_MULTIPART_ABORT_TRACE).entered();
    let mut metric_guard =
        FileOperationMetricGuard::new(system_metrics, &FILE_MULTIPART_ABORT_TRACE);
    let locale = get_locale(&req);
    let service = file_service.read().await;

    match service
        .abort_multipart(&body.file_id, &body.upload_id)
        .await
    {
        Ok(()) => {
            metric_guard.mark_ok();
            HttpResponse::Ok().json(SuccessResponse::<()>::ok("success".to_string()))
        }
        Err(e) => {
            tracing::error!("取消分片上传失败: {:?}", e);
            let msg = i18n.error(&locale, ErrorCode::StorageError.i18n_key());
            ErrorResponse::new(ErrorCode::StorageError, msg)
                .to_response(ErrorCode::StorageError.http_status())
        }
    }
}

// ============================================================================
// Direct S3 预签名 URL API
// ============================================================================

/// POST /api/v1/files/presigned/upload - 获取上传预签名 URL (direct_s3 模式)
///
/// 用于客户端直接上传到 S3，服务端生成预签名 URL 和文件 ID
#[post("/api/v1/files/presigned/upload")]
pub async fn get_presigned_upload_url(
    req: HttpRequest,
    body: web::Json<PresignedUploadRequest>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    system_metrics: Option<web::Data<SystemMetrics>>,
    user: AuthenticatedUser,
) -> HttpResponse {
    let _span_guard = file_operation_span(&FILE_PRESIGNED_UPLOAD_TRACE).entered();
    let mut metric_guard =
        FileOperationMetricGuard::new(system_metrics, &FILE_PRESIGNED_UPLOAD_TRACE);
    let locale = get_locale(&req);
    let service = file_service.read().await;

    let app_id = extract_app_id(&req);
    match service
        .get_presigned_upload_url(user.user_id, app_id, body.into_inner())
        .await
    {
        Ok(response) => {
            metric_guard.mark_ok();
            HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), response))
        }
        Err(e) => {
            tracing::error!("获取上传预签名 URL 失败: {:?}", e);
            app_error_response(e, &i18n, &locale)
        }
    }
}

/// POST /api/v1/files/presigned/download - 获取下载预签名 URL (direct_s3 模式)
///
/// 对于 private 桶返回预签名 URL，对于 public 桶返回直接访问 URL
#[post("/api/v1/files/presigned/download")]
pub async fn get_presigned_download_url(
    req: HttpRequest,
    body: web::Json<PresignedDownloadRequest>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    system_metrics: Option<web::Data<SystemMetrics>>,
    _user: AuthenticatedUser,
) -> HttpResponse {
    let _span_guard = file_operation_span(&FILE_PRESIGNED_DOWNLOAD_TRACE).entered();
    let mut metric_guard =
        FileOperationMetricGuard::new(system_metrics, &FILE_PRESIGNED_DOWNLOAD_TRACE);
    let locale = get_locale(&req);
    let service = file_service.read().await;

    match service.get_presigned_download_url(body.into_inner()).await {
        Ok(response) => {
            metric_guard.mark_ok();
            HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), response))
        }
        Err(e) => {
            tracing::error!("获取下载预签名 URL 失败: {:?}", e);
            let msg = i18n.error(&locale, ErrorCode::StorageError.i18n_key());
            ErrorResponse::new(ErrorCode::StorageError, msg)
                .to_response(ErrorCode::StorageError.http_status())
        }
    }
}

/// POST /api/v1/files/presigned/multipart/init - 初始化分片上传并获取所有分片预签名 URL
///
/// 返回 upload_id 和所有分片的预签名上传 URL
#[post("/api/v1/files/presigned/multipart/init")]
pub async fn init_presigned_multipart(
    req: HttpRequest,
    body: web::Json<PresignedMultipartInitRequest>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    user: AuthenticatedUser,
) -> HttpResponse {
    let locale = get_locale(&req);
    let service = file_service.read().await;

    let app_id = extract_app_id(&req);
    match service
        .init_presigned_multipart(user.user_id, app_id, body.into_inner())
        .await
    {
        Ok(response) => {
            HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), response))
        }
        Err(e) => {
            tracing::error!("初始化分片上传预签名 URL 失败: {:?}", e);
            app_error_response(e, &i18n, &locale)
        }
    }
}

/// POST /api/v1/files/presigned/multipart/refresh - 重新签发分片上传预签名 URL
///
/// 用于恢复已有 direct_s3 multipart upload，避免重新初始化 upload_id。
#[post("/api/v1/files/presigned/multipart/refresh")]
pub async fn refresh_presigned_multipart(
    req: HttpRequest,
    body: web::Json<PresignedMultipartRefreshRequest>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    _user: AuthenticatedUser,
) -> HttpResponse {
    let locale = get_locale(&req);
    let service = file_service.read().await;

    match service
        .refresh_presigned_multipart_urls(body.into_inner())
        .await
    {
        Ok(response) => {
            HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), response))
        }
        Err(e) => {
            tracing::error!("刷新分片预签名 URL 失败: {:?}", e);
            let msg = i18n.error(&locale, ErrorCode::StorageError.i18n_key());
            ErrorResponse::new(ErrorCode::StorageError, msg)
                .to_response(ErrorCode::StorageError.http_status())
        }
    }
}

/// POST /api/v1/files/presigned/confirm - 确认单文件上传完成
///
/// 客户端直接上传到 S3 后，调用此接口确认上传完成
#[post("/api/v1/files/presigned/confirm")]
pub async fn confirm_upload(
    req: HttpRequest,
    body: web::Json<ConfirmUploadRequest>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    system_metrics: Option<web::Data<SystemMetrics>>,
    _user: AuthenticatedUser,
) -> HttpResponse {
    let _span_guard = file_operation_span(&FILE_CONFIRM_UPLOAD_TRACE).entered();
    let mut metric_guard =
        FileOperationMetricGuard::new(system_metrics, &FILE_CONFIRM_UPLOAD_TRACE);
    let locale = get_locale(&req);
    let service = file_service.read().await;

    match service.confirm_upload(body.into_inner()).await {
        Ok(response) => {
            metric_guard.mark_ok();
            HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), response))
        }
        Err(e) => {
            tracing::error!("确认上传失败: {:?}", e);
            let msg = i18n.error(&locale, ErrorCode::StorageError.i18n_key());
            ErrorResponse::new(ErrorCode::StorageError, msg)
                .to_response(ErrorCode::StorageError.http_status())
        }
    }
}

/// POST /api/v1/files/presigned/multipart/complete - 确认分片上传完成
///
/// 客户端直接上传所有分片到 S3 后，调用此接口完成分片上传
#[post("/api/v1/files/presigned/multipart/complete")]
pub async fn confirm_multipart(
    req: HttpRequest,
    body: web::Json<ConfirmMultipartRequest>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    system_metrics: Option<web::Data<SystemMetrics>>,
    _user: AuthenticatedUser,
) -> HttpResponse {
    let _span_guard = file_operation_span(&FILE_CONFIRM_MULTIPART_TRACE).entered();
    let mut metric_guard =
        FileOperationMetricGuard::new(system_metrics, &FILE_CONFIRM_MULTIPART_TRACE);
    let locale = get_locale(&req);
    let service = file_service.read().await;

    match service.confirm_multipart(body.into_inner()).await {
        Ok(response) => {
            metric_guard.mark_ok();
            HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), response))
        }
        Err(e) => {
            tracing::error!("确认分片上传失败: {:?}", e);
            let msg = i18n.error(&locale, ErrorCode::MultipartCompleteFailed.i18n_key());
            ErrorResponse::new(ErrorCode::MultipartCompleteFailed, msg)
                .to_response(ErrorCode::MultipartCompleteFailed.http_status())
        }
    }
}

// ============================================================================
// 文件管理 API
// ============================================================================

/// GET /api/v1/files/{file_id}/info - 获取文件信息
#[get("/api/v1/files/{file_id}/info")]
pub async fn get_file_info(
    req: HttpRequest,
    path: web::Path<String>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    _user: AuthenticatedUser,
) -> HttpResponse {
    let locale = get_locale(&req);
    let file_id = path.into_inner();
    let service = file_service.read().await;

    match service.get_file_info(&file_id).await {
        Ok(info) => {
            HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), info))
        }
        Err(e) => {
            tracing::error!("获取文件信息失败: {:?}", e);
            let msg = i18n.error(&locale, ErrorCode::FileNotFound.i18n_key());
            ErrorResponse::new(ErrorCode::FileNotFound, msg)
                .to_response(ErrorCode::FileNotFound.http_status())
        }
    }
}

/// GET /api/v1/admin/files - 后台文件资产列表
#[get("/api/v1/admin/files")]
pub async fn list_admin_files(
    req: HttpRequest,
    query: web::Query<AdminFileListQuery>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    let locale = get_locale(&req);
    let page = query.page.unwrap_or(1).max(1);
    let page_size = query.page_size.unwrap_or(20).clamp(1, 200);
    let service = file_service.read().await;

    match service
        .list_admin_files(
            query.app_id,
            query.q.as_deref(),
            query.status.as_deref(),
            page,
            page_size,
        )
        .await
    {
        Ok(result) => HttpResponse::Ok().json(PagedResponse::new(
            "success".to_string(),
            result
                .items
                .into_iter()
                .map(|file| AdminFileListItem {
                    app_id: file.app_id,
                    bucket: file.bucket,
                    content_type: format!("{:?}", file.content_type).to_lowercase(),
                    created_at: file.created_at.to_rfc3339(),
                    encrypted: file.encrypt_type.as_u8() != 0,
                    encrypt_type: format!("{:?}", file.encrypt_type).to_lowercase(),
                    file_id: file.file_id,
                    filename: file.original_name,
                    md5_hash: file.md5_hash,
                    mime_type: file.mime_type,
                    owner_id: file.uploader_id,
                    size: file.file_size,
                    status: file.upload_status.as_str().to_string(),
                    storage_mode: format!("{:?}", file.storage_mode).to_lowercase(),
                    updated_at: file.updated_at.to_rfc3339(),
                })
                .collect::<Vec<_>>(),
            result.page as i32,
            result.page_size as i32,
            result.total,
        )),
        Err(error) => {
            tracing::error!("后台文件列表查询失败: {:?}", error);
            let msg = i18n.error(&locale, ErrorCode::General.i18n_key());
            ErrorResponse::new(ErrorCode::General, msg)
                .with_details(serde_json::json!({ "detail": error.to_string() }))
                .to_response(ErrorCode::General.http_status())
        }
    }
}

/// GET /api/v1/admin/files/uploads - 后台上传任务列表
#[get("/api/v1/admin/files/uploads")]
pub async fn list_admin_file_uploads(
    req: HttpRequest,
    query: web::Query<AdminFileUploadListQuery>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    let locale = get_locale(&req);
    let page = query.page.unwrap_or(1).max(1);
    let page_size = query.page_size.unwrap_or(20).clamp(1, 200);
    let service = file_service.read().await;

    match service
        .list_admin_file_uploads(
            query.app_id,
            query.file_id.as_deref(),
            query.status.as_deref(),
            page,
            page_size,
        )
        .await
    {
        Ok(result) => HttpResponse::Ok().json(PagedResponse::new(
            "success".to_string(),
            result
                .items
                .into_iter()
                .map(|file| {
                    let total_parts = file.total_parts.filter(|value| *value > 0);
                    let uploaded_parts = file.uploaded_parts.unwrap_or(0).max(0);
                    let progress_percent = if file.upload_status.as_str() == "completed" {
                        100.0
                    } else if let Some(total) = total_parts {
                        ((uploaded_parts as f64 / total as f64) * 100.0).clamp(0.0, 99.9)
                    } else {
                        0.0
                    };
                    let uploaded_bytes = if progress_percent >= 100.0 {
                        file.file_size
                    } else if let Some(total) = total_parts {
                        ((file.file_size as f64) * (uploaded_parts as f64 / total as f64)) as i64
                    } else {
                        0
                    };

                    AdminFileUploadTaskItem {
                        app_id: file.app_id,
                        bucket: file.bucket,
                        completed_at: file.completed_at.map(|value| value.to_rfc3339()),
                        created_at: file.created_at.to_rfc3339(),
                        file_id: file.file_id.clone(),
                        filename: file.original_name,
                        is_multipart: file.is_multipart.unwrap_or(false),
                        owner_id: file.uploader_id,
                        progress_percent,
                        size: file.file_size,
                        status: file.upload_status.as_str().to_string(),
                        task_id: file
                            .multipart_upload_id
                            .clone()
                            .unwrap_or_else(|| file.file_id.clone()),
                        total_parts,
                        updated_at: file.updated_at.to_rfc3339(),
                        upload_id: file.multipart_upload_id,
                        uploaded_bytes,
                        uploaded_parts: file.uploaded_parts,
                    }
                })
                .collect::<Vec<_>>(),
            result.page as i32,
            result.page_size as i32,
            result.total,
        )),
        Err(error) => {
            tracing::error!("后台上传任务列表查询失败: {:?}", error);
            let msg = i18n.error(&locale, ErrorCode::General.i18n_key());
            ErrorResponse::new(ErrorCode::General, msg)
                .with_details(serde_json::json!({ "detail": error.to_string() }))
                .to_response(ErrorCode::General.http_status())
        }
    }
}

/// GET /api/v1/admin/files/security - 后台文件安全风险列表
#[get("/api/v1/admin/files/security")]
pub async fn list_admin_file_security(
    req: HttpRequest,
    query: web::Query<AdminFileSecurityListQuery>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    let locale = get_locale(&req);
    let page = query.page.unwrap_or(1).max(1);
    let page_size = query.page_size.unwrap_or(20).clamp(1, 200);
    let service = file_service.read().await;

    match service
        .list_admin_file_security(query.app_id, query.risk.as_deref(), page, page_size)
        .await
    {
        Ok(result) => HttpResponse::Ok().json(PagedResponse::new(
            "success".to_string(),
            result
                .items
                .into_iter()
                .map(|file| {
                    let mut reasons = Vec::new();
                    if file.encrypt_type.as_u8() != 0 {
                        reasons.push("encrypted_file".to_string());
                    }
                    if file.upload_status.as_str() == "failed" {
                        reasons.push("failed_upload".to_string());
                    }
                    if file.upload_status.as_str() != "completed" {
                        reasons.push("unfinished_upload".to_string());
                    }
                    if file.is_multipart.unwrap_or(false)
                        && file.upload_status.as_str() != "completed"
                    {
                        reasons.push("open_multipart".to_string());
                    }
                    let risk_level = if reasons.iter().any(|value| value == "failed_upload") {
                        "high"
                    } else if reasons.iter().any(|value| value == "open_multipart") {
                        "medium"
                    } else {
                        "low"
                    };

                    AdminFileSecurityItem {
                        app_id: file.app_id,
                        bucket: file.bucket,
                        created_at: file.created_at.to_rfc3339(),
                        encrypted: file.encrypt_type.as_u8() != 0,
                        encrypt_type: format!("{:?}", file.encrypt_type).to_lowercase(),
                        file_id: file.file_id,
                        filename: file.original_name,
                        owner_id: file.uploader_id,
                        risk_level: risk_level.to_string(),
                        risk_reasons: reasons,
                        size: file.file_size,
                        status: file.upload_status.as_str().to_string(),
                        updated_at: file.updated_at.to_rfc3339(),
                    }
                })
                .collect::<Vec<_>>(),
            result.page as i32,
            result.page_size as i32,
            result.total,
        )),
        Err(error) => {
            tracing::error!("后台文件安全风险列表查询失败: {:?}", error);
            let msg = i18n.error(&locale, ErrorCode::General.i18n_key());
            ErrorResponse::new(ErrorCode::General, msg)
                .with_details(serde_json::json!({ "detail": error.to_string() }))
                .to_response(ErrorCode::General.http_status())
        }
    }
}

/// POST /api/v1/admin/files/security/{file_id}/resolve - 后台文件风险处置
#[post("/api/v1/admin/files/security/{file_id}/resolve")]
// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
pub async fn resolve_admin_file_security(
    req: HttpRequest,
    path: web::Path<String>,
    body: web::Json<AdminFileSecurityResolveBody>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    user: AuthenticatedUser,
    _permission: Permission,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let file_id = path.into_inner();
    let payload = body.into_inner();
    let action = payload.action.trim().to_ascii_lowercase();
    if action != "delete" {
        let msg = i18n.error(&locale, ErrorCode::InvalidParams.i18n_key());
        return ErrorResponse::new(ErrorCode::InvalidParams, msg)
            .with_details(serde_json::json!({ "detail": "only delete action is supported" }))
            .to_response(ErrorCode::InvalidParams.http_status());
    }
    let reason = payload.reason.unwrap_or_default().trim().to_string();
    if reason.is_empty() {
        let msg = i18n.error(&locale, ErrorCode::InvalidParams.i18n_key());
        return ErrorResponse::new(ErrorCode::InvalidParams, msg)
            .with_details(serde_json::json!({ "detail": "reason is required" }))
            .to_response(ErrorCode::InvalidParams.http_status());
    }

    let service = file_service.read().await;
    let result = service.delete_file(user.user_id, &file_id).await;

    if let Some(audit) = audit_manager {
        let mut log = AuditLog::new(
            user.tenant_id,
            user.user_id,
            AuditAction::Delete,
            "file_security".to_string(),
            Some(file_id.clone()),
        )
        .with_details(serde_json::json!({
            "action": action,
            "reason": reason,
            "path": req.path(),
        }));
        if let Err(error) = result.as_ref() {
            log = log.with_error(error.to_string());
        }
        audit.log(log).await;
    }

    match result {
        Ok(()) => HttpResponse::Ok().json(SuccessResponse::with_data(
            "success".to_string(),
            AdminFileSecurityResolveResult {
                action,
                file_id,
                resolved: true,
            },
        )),
        Err(error) => {
            tracing::error!("后台文件风险处置失败: {:?}", error);
            let msg = i18n.error(&locale, ErrorCode::StorageError.i18n_key());
            ErrorResponse::new(ErrorCode::StorageError, msg)
                .with_details(serde_json::json!({ "detail": error.to_string() }))
                .to_response(ErrorCode::StorageError.http_status())
        }
    }
}

/// DELETE /api/v1/files/{file_id} - 删除文件
#[delete("/api/v1/files/{file_id}")]
pub async fn delete_file(
    req: HttpRequest,
    path: web::Path<String>,
    i18n: web::Data<I18n>,
    file_service: web::Data<Arc<RwLock<FileService>>>,
    user: AuthenticatedUser,
) -> HttpResponse {
    let locale = get_locale(&req);
    let file_id = path.into_inner();
    let service = file_service.read().await;

    match service.delete_file(user.user_id, &file_id).await {
        Ok(()) => HttpResponse::Ok().json(SuccessResponse::<()>::ok("success".to_string())),
        Err(e) => {
            tracing::error!("删除文件失败: {:?}", e);
            let msg = i18n.error(&locale, ErrorCode::StorageError.i18n_key());
            ErrorResponse::new(ErrorCode::StorageError, msg)
                .to_response(ErrorCode::StorageError.http_status())
        }
    }
}

/// 配置文件路由
pub fn configure(cfg: &mut web::ServiceConfig) {
    log::info!("Configuring file API routes");

    cfg.service(upload_file)
        .service(get_fs_config)
        .service(download_file)
        .service(check_md5)
        .service(init_multipart)
        .service(upload_part)
        .service(complete_multipart)
        .service(abort_multipart)
        // Direct S3 预签名 URL API
        .service(get_presigned_upload_url)
        .service(get_presigned_download_url)
        .service(init_presigned_multipart)
        .service(refresh_presigned_multipart)
        .service(confirm_upload)
        .service(confirm_multipart)
        // 文件管理
        .service(list_admin_files)
        .service(list_admin_file_uploads)
        .service(list_admin_file_security)
        .service(resolve_admin_file_security)
        .service(get_file_info)
        .service(delete_file);
    log::info!("File API routes configured");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id};
    use tracing::Subscriber;
    use tracing_subscriber::layer::{Context as LayerContext, SubscriberExt};
    use tracing_subscriber::Layer;

    #[derive(Debug, Clone, Default)]
    struct CapturedSpan {
        name: String,
        fields: HashMap<String, String>,
    }

    #[derive(Clone, Default)]
    struct CaptureLayer {
        spans: Arc<Mutex<Vec<CapturedSpan>>>,
    }

    impl<S> Layer<S> for CaptureLayer
    where
        S: Subscriber,
    {
        fn on_new_span(&self, attrs: &Attributes<'_>, _id: &Id, _ctx: LayerContext<'_, S>) {
            let mut visitor = FieldCaptureVisitor::default();
            attrs.record(&mut visitor);
            self.spans.lock().unwrap().push(CapturedSpan {
                name: attrs.metadata().name().to_string(),
                fields: visitor.fields,
            });
        }
    }

    #[derive(Default)]
    struct FieldCaptureVisitor {
        fields: HashMap<String, String>,
    }

    impl Visit for FieldCaptureVisitor {
        fn record_str(&mut self, field: &Field, value: &str) {
            self.fields
                .insert(field.name().to_string(), value.to_string());
        }

        fn record_bool(&mut self, field: &Field, value: bool) {
            self.fields
                .insert(field.name().to_string(), value.to_string());
        }

        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            self.fields
                .insert(field.name().to_string(), format!("{value:?}"));
        }
    }

    #[test]
    fn normalized_app_id_uses_default_scope_for_missing_zero_and_negative_values() {
        assert_eq!(normalized_app_id(None), crate::config::get_default_app_id());
        assert_eq!(
            normalized_app_id(Some(0)),
            crate::config::get_default_app_id()
        );
        assert_eq!(
            normalized_app_id(Some(-9)),
            crate::config::get_default_app_id()
        );
        assert_eq!(normalized_app_id(Some(77)), 77);
    }

    #[test]
    fn file_http_trace_specs_create_required_low_cardinality_spans() {
        let capture = CaptureLayer::default();
        let subscriber = tracing_subscriber::registry().with(capture.clone());
        tracing::subscriber::with_default(subscriber, || {
            for spec in FILE_TRACE_SPECS {
                let _span = file_operation_span(spec);
            }
        });

        let spans = capture.spans.lock().unwrap().clone();
        let names = spans
            .iter()
            .map(|span| span.name.as_str())
            .collect::<Vec<_>>();
        let expected_names = FILE_TRACE_SPECS
            .iter()
            .map(|spec| spec.span_name)
            .collect::<Vec<_>>();
        assert_eq!(names, expected_names);

        let forbidden_keys = [
            "user_id",
            "file_id",
            "filename",
            "storage_path",
            "bucket",
            "app_id",
        ];
        for span in spans {
            for key in forbidden_keys {
                assert!(
                    !span.fields.contains_key(key),
                    "{key} must not be recorded on {}",
                    span.name
                );
            }
            assert!(span.fields.contains_key("file.operation"));
            assert!(span.fields.contains_key("http.route"));
            assert!(span.fields.contains_key("file.multipart"));
            assert!(span.fields.contains_key("file.presigned"));
        }
    }
}
