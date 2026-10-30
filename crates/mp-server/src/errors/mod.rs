#![allow(dead_code)]

//! 统一错误处理模块
//!
//! 提供国际化的错误响应

use actix_web::{http::StatusCode, HttpResponse, ResponseError};
use serde::Serialize;
use std::fmt;

/// 错误码枚举
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    // 通用错误 (1000-1099)
    General = 1000,
    InvalidParams = 1001,
    ResourceNotFound = 1002,
    ServiceUnavailable = 1003,

    // 认证错误 (1100-1199)
    AuthFailed = 1100,
    TokenExpired = 1101,
    TokenInvalid = 1102,
    PermissionDenied = 1103,

    // 用户错误 (1200-1299)
    UserDisabled = 1200,
    UserExists = 1201,
    PasswordMismatch = 1202,
    PasswordWrong = 1203,

    // 租户错误 (1300-1399)
    TenantNotFound = 1300,
    TenantSuspended = 1301,
    TenantAccessDenied = 1302,
    TenantInactive = 1303,

    // 菜单错误 (1400-1499)
    MenuNotFound = 1400,

    // 消息错误 (1500-1599)
    MessageSendFailed = 1500,
    WebSocketConnectFailed = 1501,

    // 文件错误 (1600-1699)
    FileNotFound = 1600,
    FileUploadFailed = 1601,
    FileTooLarge = 1602,
    FileTypeNotAllowed = 1603,
    FileMd5Mismatch = 1604,
    MultipartInitFailed = 1605,
    MultipartUploadFailed = 1606,
    MultipartCompleteFailed = 1607,
    BucketNotFound = 1608,
    StorageError = 1609,

    // 验证错误 (2000-2099)
    UsernameRequired = 2000,
    UsernameTooShort = 2001,
    UsernameTooLong = 2002,
    PasswordRequired = 2003,
    PasswordTooShort = 2004,
    EmailRequired = 2005,
    EmailInvalid = 2006,
}

impl ErrorCode {
    /// 获取错误码的 i18n 键名
    pub fn i18n_key(&self) -> &'static str {
        match self {
            ErrorCode::General => "general",
            ErrorCode::InvalidParams => "params.invalid",
            ErrorCode::ResourceNotFound => "resource.not_found",
            ErrorCode::ServiceUnavailable => "service.unavailable",
            ErrorCode::AuthFailed => "auth.failed",
            ErrorCode::TokenExpired => "auth.token_expired",
            ErrorCode::TokenInvalid => "auth.token_invalid",
            ErrorCode::PermissionDenied => "permission.denied",
            ErrorCode::UserDisabled => "user.disabled",
            ErrorCode::UserExists => "user.exists",
            ErrorCode::PasswordMismatch => "password.mismatch",
            ErrorCode::PasswordWrong => "password.wrong",
            ErrorCode::TenantNotFound => "tenant.not_found",
            ErrorCode::TenantSuspended => "tenant.suspended",
            ErrorCode::TenantAccessDenied => "tenant.access_denied",
            ErrorCode::TenantInactive => "tenant.inactive",
            ErrorCode::MenuNotFound => "menu.not_found",
            ErrorCode::MessageSendFailed => "message.send_failed",
            ErrorCode::WebSocketConnectFailed => "websocket.connect_failed",
            ErrorCode::FileNotFound => "file.not_found",
            ErrorCode::FileUploadFailed => "file.upload_failed",
            ErrorCode::FileTooLarge => "file.too_large",
            ErrorCode::FileTypeNotAllowed => "file.type_not_allowed",
            ErrorCode::FileMd5Mismatch => "file.md5_mismatch",
            ErrorCode::MultipartInitFailed => "file.multipart_init_failed",
            ErrorCode::MultipartUploadFailed => "file.multipart_upload_failed",
            ErrorCode::MultipartCompleteFailed => "file.multipart_complete_failed",
            ErrorCode::BucketNotFound => "file.bucket_not_found",
            ErrorCode::StorageError => "file.storage_error",
            ErrorCode::UsernameRequired => "username.required",
            ErrorCode::UsernameTooShort => "username.too_short",
            ErrorCode::UsernameTooLong => "username.too_long",
            ErrorCode::PasswordRequired => "password.required",
            ErrorCode::PasswordTooShort => "password.too_short",
            ErrorCode::EmailRequired => "email.required",
            ErrorCode::EmailInvalid => "email.invalid",
        }
    }

    /// 获取错误码的 HTTP 状态码
    pub fn http_status(&self) -> StatusCode {
        match self {
            ErrorCode::General => StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::InvalidParams => StatusCode::BAD_REQUEST,
            ErrorCode::ResourceNotFound => StatusCode::NOT_FOUND,
            ErrorCode::ServiceUnavailable => StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::AuthFailed => StatusCode::UNAUTHORIZED,
            ErrorCode::TokenExpired => StatusCode::UNAUTHORIZED,
            ErrorCode::TokenInvalid => StatusCode::UNAUTHORIZED,
            ErrorCode::PermissionDenied => StatusCode::FORBIDDEN,
            ErrorCode::UserDisabled => StatusCode::FORBIDDEN,
            ErrorCode::UserExists => StatusCode::CONFLICT,
            ErrorCode::PasswordMismatch => StatusCode::BAD_REQUEST,
            ErrorCode::PasswordWrong => StatusCode::UNAUTHORIZED,
            ErrorCode::TenantNotFound => StatusCode::NOT_FOUND,
            ErrorCode::TenantSuspended => StatusCode::FORBIDDEN,
            ErrorCode::TenantAccessDenied => StatusCode::FORBIDDEN,
            ErrorCode::TenantInactive => StatusCode::FORBIDDEN,
            ErrorCode::MenuNotFound => StatusCode::NOT_FOUND,
            ErrorCode::MessageSendFailed => StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::WebSocketConnectFailed => StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::FileNotFound => StatusCode::NOT_FOUND,
            ErrorCode::FileUploadFailed => StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::FileTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::FileTypeNotAllowed => StatusCode::UNSUPPORTED_MEDIA_TYPE,
            ErrorCode::FileMd5Mismatch => StatusCode::BAD_REQUEST,
            ErrorCode::MultipartInitFailed => StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::MultipartUploadFailed => StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::MultipartCompleteFailed => StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::BucketNotFound => StatusCode::NOT_FOUND,
            ErrorCode::StorageError => StatusCode::INTERNAL_SERVER_ERROR,
            _ => StatusCode::BAD_REQUEST, // 验证错误
        }
    }

    /// 获取错误码的类别
    pub fn category(&self) -> &'static str {
        let code = *self as i32;
        if code >= 2000 {
            "validation"
        } else {
            "error"
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", *self as i32)
    }
}

/// 应用错误结构
#[derive(Debug, Clone)]
pub struct AppError {
    pub code: ErrorCode,
    pub message: Option<String>, // 可选的自定义消息
}

impl AppError {
    pub fn new(code: ErrorCode) -> Self {
        Self {
            code,
            message: None,
        }
    }

    pub fn with_message(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: Some(message.into()),
        }
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(ref msg) = self.message {
            write!(f, "[{}] {}", self.code, msg)
        } else {
            write!(f, "[{}]", self.code)
        }
    }
}

impl std::error::Error for AppError {}

/// JSON 格式的 API 错误，实现 ResponseError 用于中间件
#[derive(Debug)]
pub struct JsonApiError {
    pub code: ErrorCode,
    pub message: String,
}

impl JsonApiError {
    /// 创建未授权错误
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::AuthFailed,
            message: message.into(),
        }
    }

    /// 创建 Token 无效错误
    pub fn token_invalid(message: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::TokenInvalid,
            message: message.into(),
        }
    }

    /// 创建权限拒绝错误
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::PermissionDenied,
            message: message.into(),
        }
    }

    /// 创建租户无效错误
    pub fn tenant_error(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Create an unavailable dependency error without exposing backend details.
    pub fn service_unavailable(message: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::ServiceUnavailable,
            message: message.into(),
        }
    }
}

impl fmt::Display for JsonApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for JsonApiError {}

impl ResponseError for JsonApiError {
    fn status_code(&self) -> StatusCode {
        self.code.http_status()
    }

    fn error_response(&self) -> HttpResponse {
        HttpResponse::build(self.status_code()).json(ErrorResponse {
            code: self.code as i32,
            error_key: self.code.i18n_key().to_string(),
            message: self.message.clone(),
            details: None,
        })
    }
}

/// API 错误响应
#[derive(Debug, Serialize)]
pub struct ErrorResponse {
    pub code: i32,
    pub error_key: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

impl ErrorResponse {
    /// 创建错误响应
    pub fn new(code: ErrorCode, message: String) -> Self {
        Self {
            code: code as i32,
            error_key: code.i18n_key().to_string(),
            message,
            details: None,
        }
    }

    /// 添加详情
    pub fn with_details(mut self, details: serde_json::Value) -> Self {
        self.details = Some(details);
        self
    }

    /// 转换为 HTTP 响应
    pub fn to_response(&self, status: StatusCode) -> HttpResponse {
        HttpResponse::build(status).json(self)
    }
}

/// API 成功响应
#[derive(Debug, Serialize)]
pub struct SuccessResponse<T: Serialize> {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<T>,
}

impl<T: Serialize> SuccessResponse<T> {
    pub fn new(message: String, data: Option<T>) -> Self {
        Self {
            code: 0,
            message,
            data,
        }
    }

    pub fn ok(message: String) -> SuccessResponse<()> {
        SuccessResponse {
            code: 0,
            message,
            data: None,
        }
    }

    pub fn with_data(message: String, data: T) -> Self {
        Self {
            code: 0,
            message,
            data: Some(data),
        }
    }
}

/// 分页响应
#[derive(Debug, Serialize)]
pub struct PagedResponse<T: Serialize> {
    pub code: i32,
    pub message: String,
    pub data: Vec<T>,
    pub pagination: Pagination,
}

#[derive(Debug, Serialize)]
pub struct Pagination {
    pub page: i32,
    pub page_size: i32,
    pub total: i64,
    pub total_pages: i32,
}

impl<T: Serialize> PagedResponse<T> {
    pub fn new(message: String, data: Vec<T>, page: i32, page_size: i32, total: i64) -> Self {
        let total_pages = ((total as f64) / (page_size as f64)).ceil() as i32;
        Self {
            code: 0,
            message,
            data,
            pagination: Pagination {
                page,
                page_size,
                total,
                total_pages,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_error_code_i18n_key() {
        assert_eq!(ErrorCode::AuthFailed.i18n_key(), "auth.failed");
        assert_eq!(ErrorCode::UserDisabled.i18n_key(), "user.disabled");
        assert_eq!(ErrorCode::UsernameRequired.i18n_key(), "username.required");
    }

    #[test]
    fn test_error_code_category() {
        assert_eq!(ErrorCode::AuthFailed.category(), "error");
        assert_eq!(ErrorCode::General.category(), "error");
        assert_eq!(ErrorCode::UsernameRequired.category(), "validation");
        assert_eq!(ErrorCode::EmailInvalid.category(), "validation");
    }

    #[test]
    fn test_error_code_http_status() {
        assert_eq!(
            ErrorCode::AuthFailed.http_status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            ErrorCode::PermissionDenied.http_status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            ErrorCode::ResourceNotFound.http_status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            ErrorCode::ServiceUnavailable.http_status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
}
