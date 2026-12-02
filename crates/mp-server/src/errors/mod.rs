#![allow(dead_code)]

//! 统一错误处理模块
//!
//! 提供国际化的错误响应

use actix_web::{http::StatusCode, HttpResponse, ResponseError};
use serde::Serialize;
use std::fmt;

/// Error codes from `docs/detailed-design/_conventions/error-codes.md`.
///
/// Hand-written for `match`; `tests/error_code_dictionary_contract_test.rs` compares every variant
/// with `docs/contracts/error-codes.json` (code, HTTP status, i18n key, retryable).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    General = 1000,
    InvalidParams = 1001,
    ResourceNotFound = 1002,
    ServiceUnavailable = 1003,
    CursorExpired = 1004,
    RateLimited = 1005,
    SdkTooOld = 1006,
    AuthFailed = 1100,
    TokenExpired = 1101,
    TokenInvalid = 1102,
    PermissionDenied = 1103,
    MfaRequired = 1104,
    CsrfInvalid = 1105,
    UserDisabled = 1200,
    UserExists = 1201,
    PasswordMismatch = 1202,
    PasswordWrong = 1203,
    DeviceLimitExceeded = 1206,
    TenantNotFound = 1300,
    TenantSuspended = 1301,
    TenantAccessDenied = 1302,
    TenantInactive = 1303,
    TenantQuotaExceeded = 1304,
    MenuNotFound = 1400,
    FileNotFound = 1600,
    FileTooLarge = 1601,
    FileTypeNotAllowed = 1602,
    FileUploadIncomplete = 1603,
    MiniAppNotFound = 3000,
    MiniAppSuspended = 3001,
    MiniAppNameTaken = 3002,
    MiniAppHostNotBound = 3003,
    CapabilityNotDeclared = 3004,
    PackageInvalid = 3100,
    PackageTooLarge = 3101,
    PackageAppIdMismatch = 3102,
    VersionStateInvalid = 3103,
    VersionNotFound = 3104,
    PackageScanFailed = 3105,
    ReviewRequired = 3200,
    ReviewAlreadyDecided = 3201,
    ReviewerConflict = 3202,
    PlatformReviewPending = 3203,
    ReviewNotClaimed = 3204,
    ReleaseGateFailed = 3300,
    MiniAppDelisted = 3301,
    NotInRollout = 3302,
    RolloutRatioInvalid = 3303,
    HostKeyInvalid = 3400,
    SignatureInvalid = 3401,
    CodeExpired = 3402,
    HostAppSuspended = 3403,
    ManifestTokenInvalid = 3404,
    OAuthInvalidClient = 3410,
    OAuthInvalidGrant = 3411,
    OAuthInvalidScope = 3412,
    OAuthConsentRequired = 3413,
    OAuthTokenRevoked = 3414,
    OAuthRefreshReuse = 3415,
    OAuthDomainNotAllowed = 3416,
    OAuthRedirectMismatch = 3417,
    OAuthClientAuthRequired = 3418,
    OAuthInsufficientScope = 3419,
    SearchDisabled = 3500,
    SearchUnavailable = 3501,
    AnalyticsDisabled = 3600,
    AnalyticsUnavailable = 3601,
    FileQuotaExceeded = 3700,
    FileTooLargeForPlan = 3701,
    ImDisabled = 3800,
    ImSessionNotAllowed = 3801,
    ImQuotaExceeded = 3802,
    RequestConflict = 3900,
    RevisionConflict = 3901,
    SecondApprovalRequired = 3902,
    // Validation range 2000–2006 (`validation.*`), kept from upstream.
    UsernameRequired = 2000,
    UsernameTooShort = 2001,
    UsernameTooLong = 2002,
    PasswordRequired = 2003,
    PasswordTooShort = 2004,
    EmailRequired = 2005,
    EmailInvalid = 2006,
}

impl ErrorCode {
    /// Every variant, in code order.
    pub const ALL: &[ErrorCode] = &[
        ErrorCode::General,
        ErrorCode::InvalidParams,
        ErrorCode::ResourceNotFound,
        ErrorCode::ServiceUnavailable,
        ErrorCode::CursorExpired,
        ErrorCode::RateLimited,
        ErrorCode::SdkTooOld,
        ErrorCode::AuthFailed,
        ErrorCode::TokenExpired,
        ErrorCode::TokenInvalid,
        ErrorCode::PermissionDenied,
        ErrorCode::MfaRequired,
        ErrorCode::CsrfInvalid,
        ErrorCode::UserDisabled,
        ErrorCode::UserExists,
        ErrorCode::PasswordMismatch,
        ErrorCode::PasswordWrong,
        ErrorCode::DeviceLimitExceeded,
        ErrorCode::TenantNotFound,
        ErrorCode::TenantSuspended,
        ErrorCode::TenantAccessDenied,
        ErrorCode::TenantInactive,
        ErrorCode::TenantQuotaExceeded,
        ErrorCode::MenuNotFound,
        ErrorCode::FileNotFound,
        ErrorCode::FileTooLarge,
        ErrorCode::FileTypeNotAllowed,
        ErrorCode::FileUploadIncomplete,
        ErrorCode::UsernameRequired,
        ErrorCode::UsernameTooShort,
        ErrorCode::UsernameTooLong,
        ErrorCode::PasswordRequired,
        ErrorCode::PasswordTooShort,
        ErrorCode::EmailRequired,
        ErrorCode::EmailInvalid,
        ErrorCode::MiniAppNotFound,
        ErrorCode::MiniAppSuspended,
        ErrorCode::MiniAppNameTaken,
        ErrorCode::MiniAppHostNotBound,
        ErrorCode::CapabilityNotDeclared,
        ErrorCode::PackageInvalid,
        ErrorCode::PackageTooLarge,
        ErrorCode::PackageAppIdMismatch,
        ErrorCode::VersionStateInvalid,
        ErrorCode::VersionNotFound,
        ErrorCode::PackageScanFailed,
        ErrorCode::ReviewRequired,
        ErrorCode::ReviewAlreadyDecided,
        ErrorCode::ReviewerConflict,
        ErrorCode::PlatformReviewPending,
        ErrorCode::ReviewNotClaimed,
        ErrorCode::ReleaseGateFailed,
        ErrorCode::MiniAppDelisted,
        ErrorCode::NotInRollout,
        ErrorCode::RolloutRatioInvalid,
        ErrorCode::HostKeyInvalid,
        ErrorCode::SignatureInvalid,
        ErrorCode::CodeExpired,
        ErrorCode::HostAppSuspended,
        ErrorCode::ManifestTokenInvalid,
        ErrorCode::OAuthInvalidClient,
        ErrorCode::OAuthInvalidGrant,
        ErrorCode::OAuthInvalidScope,
        ErrorCode::OAuthConsentRequired,
        ErrorCode::OAuthTokenRevoked,
        ErrorCode::OAuthRefreshReuse,
        ErrorCode::OAuthDomainNotAllowed,
        ErrorCode::OAuthRedirectMismatch,
        ErrorCode::OAuthClientAuthRequired,
        ErrorCode::OAuthInsufficientScope,
        ErrorCode::SearchDisabled,
        ErrorCode::SearchUnavailable,
        ErrorCode::AnalyticsDisabled,
        ErrorCode::AnalyticsUnavailable,
        ErrorCode::FileQuotaExceeded,
        ErrorCode::FileTooLargeForPlan,
        ErrorCode::ImDisabled,
        ErrorCode::ImSessionNotAllowed,
        ErrorCode::ImQuotaExceeded,
        ErrorCode::RequestConflict,
        ErrorCode::RevisionConflict,
        ErrorCode::SecondApprovalRequired,
    ];

    /// Numeric code carried in the envelope `code` field.
    pub const fn code(self) -> i32 {
        self as i32
    }

    /// Full i18n key (`error.*` or `validation.*`), also returned as the envelope `error_key`.
    pub const fn i18n_key(&self) -> &'static str {
        match self {
            ErrorCode::General => "error.general",
            ErrorCode::InvalidParams => "error.params.invalid",
            ErrorCode::ResourceNotFound => "error.resource.not_found",
            ErrorCode::ServiceUnavailable => "error.service.unavailable",
            ErrorCode::CursorExpired => "error.cursor.expired",
            ErrorCode::RateLimited => "error.rate_limited",
            ErrorCode::SdkTooOld => "error.sdk.too_old",
            ErrorCode::AuthFailed => "error.auth.failed",
            ErrorCode::TokenExpired => "error.auth.token_expired",
            ErrorCode::TokenInvalid => "error.auth.token_invalid",
            ErrorCode::PermissionDenied => "error.permission.denied",
            ErrorCode::MfaRequired => "error.auth.mfa_required",
            ErrorCode::CsrfInvalid => "error.auth.csrf",
            ErrorCode::UserDisabled => "error.user.disabled",
            ErrorCode::UserExists => "error.user.exists",
            ErrorCode::PasswordMismatch => "error.password.mismatch",
            ErrorCode::PasswordWrong => "error.password.wrong",
            ErrorCode::DeviceLimitExceeded => "error.user.device_limit",
            ErrorCode::TenantNotFound => "error.tenant.not_found",
            ErrorCode::TenantSuspended => "error.tenant.suspended",
            ErrorCode::TenantAccessDenied => "error.tenant.access_denied",
            ErrorCode::TenantInactive => "error.tenant.inactive",
            ErrorCode::TenantQuotaExceeded => "error.tenant.quota_exceeded",
            ErrorCode::MenuNotFound => "error.menu.not_found",
            ErrorCode::FileNotFound => "error.file.not_found",
            ErrorCode::FileTooLarge => "error.file.too_large",
            ErrorCode::FileTypeNotAllowed => "error.file.type",
            ErrorCode::FileUploadIncomplete => "error.file.incomplete",
            ErrorCode::MiniAppNotFound => "error.miniapp.not_found",
            ErrorCode::MiniAppSuspended => "error.miniapp.suspended",
            ErrorCode::MiniAppNameTaken => "error.miniapp.name_taken",
            ErrorCode::MiniAppHostNotBound => "error.miniapp.host_not_bound",
            ErrorCode::CapabilityNotDeclared => "error.miniapp.capability",
            ErrorCode::PackageInvalid => "error.package.invalid",
            ErrorCode::PackageTooLarge => "error.package.too_large",
            ErrorCode::PackageAppIdMismatch => "error.package.appid_mismatch",
            ErrorCode::VersionStateInvalid => "error.version.state",
            ErrorCode::VersionNotFound => "error.version.not_found",
            ErrorCode::PackageScanFailed => "error.package.scan_failed",
            ErrorCode::ReviewRequired => "error.review.required",
            ErrorCode::ReviewAlreadyDecided => "error.review.decided",
            ErrorCode::ReviewerConflict => "error.review.reviewer_conflict",
            ErrorCode::PlatformReviewPending => "error.review.platform_pending",
            ErrorCode::ReviewNotClaimed => "error.review.not_claimed",
            ErrorCode::ReleaseGateFailed => "error.release.gate",
            ErrorCode::MiniAppDelisted => "error.release.delisted",
            ErrorCode::NotInRollout => "error.release.not_in_rollout",
            ErrorCode::RolloutRatioInvalid => "error.release.ratio",
            ErrorCode::HostKeyInvalid => "error.host.key_invalid",
            ErrorCode::SignatureInvalid => "error.host.signature",
            ErrorCode::CodeExpired => "error.host.code_expired",
            ErrorCode::HostAppSuspended => "error.host.suspended",
            ErrorCode::ManifestTokenInvalid => "error.host.manifest_token",
            ErrorCode::OAuthInvalidClient => "error.oauth.invalid_client",
            ErrorCode::OAuthInvalidGrant => "error.oauth.invalid_grant",
            ErrorCode::OAuthInvalidScope => "error.oauth.invalid_scope",
            ErrorCode::OAuthConsentRequired => "error.oauth.consent_required",
            ErrorCode::OAuthTokenRevoked => "error.oauth.revoked",
            ErrorCode::OAuthRefreshReuse => "error.oauth.refresh_reuse",
            ErrorCode::OAuthDomainNotAllowed => "error.oauth.domain",
            ErrorCode::OAuthRedirectMismatch => "error.oauth.redirect",
            ErrorCode::OAuthClientAuthRequired => "error.oauth.client_auth",
            ErrorCode::OAuthInsufficientScope => "error.oauth.insufficient_scope",
            ErrorCode::SearchDisabled => "error.search.disabled",
            ErrorCode::SearchUnavailable => "error.search.unavailable",
            ErrorCode::AnalyticsDisabled => "error.analytics.disabled",
            ErrorCode::AnalyticsUnavailable => "error.analytics.unavailable",
            ErrorCode::FileQuotaExceeded => "error.file.quota",
            ErrorCode::FileTooLargeForPlan => "error.file.plan_size",
            ErrorCode::ImDisabled => "error.im.disabled",
            ErrorCode::ImSessionNotAllowed => "error.im.session",
            ErrorCode::ImQuotaExceeded => "error.im.quota",
            ErrorCode::RequestConflict => "error.request.conflict",
            ErrorCode::RevisionConflict => "error.request.revision",
            ErrorCode::SecondApprovalRequired => "error.request.second_approval",
            ErrorCode::UsernameRequired => "validation.username.required",
            ErrorCode::UsernameTooShort => "validation.username.too_short",
            ErrorCode::UsernameTooLong => "validation.username.too_long",
            ErrorCode::PasswordRequired => "validation.password.required",
            ErrorCode::PasswordTooShort => "validation.password.too_short",
            ErrorCode::EmailRequired => "validation.email.required",
            ErrorCode::EmailInvalid => "validation.email.invalid",
        }
    }

    /// HTTP status the code maps to.
    pub fn http_status(&self) -> StatusCode {
        match self {
            ErrorCode::SecondApprovalRequired => StatusCode::ACCEPTED,
            ErrorCode::InvalidParams
            | ErrorCode::CursorExpired
            | ErrorCode::PasswordMismatch
            | ErrorCode::PasswordWrong
            | ErrorCode::PackageInvalid
            | ErrorCode::PackageAppIdMismatch
            | ErrorCode::PackageScanFailed
            | ErrorCode::RolloutRatioInvalid
            | ErrorCode::CodeExpired
            | ErrorCode::OAuthInvalidGrant
            | ErrorCode::OAuthInvalidScope
            | ErrorCode::OAuthRedirectMismatch => StatusCode::BAD_REQUEST,
            ErrorCode::AuthFailed
            | ErrorCode::TokenExpired
            | ErrorCode::TokenInvalid
            | ErrorCode::MfaRequired
            | ErrorCode::HostKeyInvalid
            | ErrorCode::SignatureInvalid
            | ErrorCode::ManifestTokenInvalid
            | ErrorCode::OAuthInvalidClient
            | ErrorCode::OAuthTokenRevoked
            | ErrorCode::OAuthRefreshReuse
            | ErrorCode::OAuthClientAuthRequired => StatusCode::UNAUTHORIZED,
            ErrorCode::PermissionDenied
            | ErrorCode::CsrfInvalid
            | ErrorCode::UserDisabled
            | ErrorCode::DeviceLimitExceeded
            | ErrorCode::TenantSuspended
            | ErrorCode::TenantAccessDenied
            | ErrorCode::TenantInactive
            | ErrorCode::TenantQuotaExceeded
            | ErrorCode::MiniAppSuspended
            | ErrorCode::CapabilityNotDeclared
            | ErrorCode::ReviewerConflict
            | ErrorCode::HostAppSuspended
            | ErrorCode::OAuthConsentRequired
            | ErrorCode::OAuthDomainNotAllowed
            | ErrorCode::OAuthInsufficientScope
            | ErrorCode::FileQuotaExceeded
            | ErrorCode::ImSessionNotAllowed
            | ErrorCode::ImQuotaExceeded => StatusCode::FORBIDDEN,
            ErrorCode::ResourceNotFound
            | ErrorCode::TenantNotFound
            | ErrorCode::MenuNotFound
            | ErrorCode::FileNotFound
            | ErrorCode::MiniAppNotFound
            | ErrorCode::VersionNotFound
            | ErrorCode::MiniAppDelisted
            | ErrorCode::NotInRollout
            | ErrorCode::SearchDisabled
            | ErrorCode::AnalyticsDisabled
            | ErrorCode::ImDisabled => StatusCode::NOT_FOUND,
            ErrorCode::UserExists
            | ErrorCode::FileUploadIncomplete
            | ErrorCode::MiniAppNameTaken
            | ErrorCode::MiniAppHostNotBound
            | ErrorCode::VersionStateInvalid
            | ErrorCode::ReviewRequired
            | ErrorCode::ReviewAlreadyDecided
            | ErrorCode::PlatformReviewPending
            | ErrorCode::ReviewNotClaimed
            | ErrorCode::ReleaseGateFailed
            | ErrorCode::RequestConflict
            | ErrorCode::RevisionConflict => StatusCode::CONFLICT,
            ErrorCode::FileTooLarge
            | ErrorCode::PackageTooLarge
            | ErrorCode::FileTooLargeForPlan => StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::FileTypeNotAllowed => StatusCode::UNSUPPORTED_MEDIA_TYPE,
            ErrorCode::SdkTooOld => StatusCode::UPGRADE_REQUIRED,
            ErrorCode::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            ErrorCode::General => StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::ServiceUnavailable
            | ErrorCode::SearchUnavailable
            | ErrorCode::AnalyticsUnavailable => StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::UsernameRequired
            | ErrorCode::UsernameTooShort
            | ErrorCode::UsernameTooLong
            | ErrorCode::PasswordRequired
            | ErrorCode::PasswordTooShort
            | ErrorCode::EmailRequired
            | ErrorCode::EmailInvalid => StatusCode::BAD_REQUEST,
        }
    }

    /// Whether a client may retry with backoff (retry class R2 in the dictionary).
    pub const fn retryable(&self) -> bool {
        matches!(
            self,
            ErrorCode::ServiceUnavailable
                | ErrorCode::RateLimited
                | ErrorCode::SearchUnavailable
                | ErrorCode::AnalyticsUnavailable
        )
    }

    /// Message table of the key: `validation` for 2000–2006, otherwise `error`.
    pub fn category(&self) -> &'static str {
        if (2000..3000).contains(&self.code()) {
            "validation"
        } else {
            "error"
        }
    }
}

/// 加载语言文件，并要求三种语言都含全部错误码的 `error_key`；缺 key 时返回错误，调用方应终止启动。
pub fn load_i18n(locales_dir: &str) -> Result<crate::i18n::I18n, crate::i18n::I18nError> {
    let keys: Vec<&str> = ErrorCode::ALL.iter().map(|c| c.i18n_key()).collect();
    crate::i18n::I18n::with_required_keys(locales_dir, &keys)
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
    /// 信封 `details`（如 `fields[]`、`current_revision`）。
    pub details: Option<serde_json::Value>,
}

impl JsonApiError {
    /// 用错误码在当前请求语言下的本地化文案创建错误。
    pub fn new(code: ErrorCode) -> Self {
        Self {
            code,
            message: localized_message(code),
            details: None,
        }
    }

    /// 参数校验失败（1001），`details.fields[]` 逐项列出字段与原因。
    pub fn invalid_fields(fields: &[(&str, &str)]) -> Self {
        let fields: Vec<serde_json::Value> = fields
            .iter()
            .map(|(field, reason)| serde_json::json!({"field": field, "reason": reason}))
            .collect();
        Self::new(ErrorCode::InvalidParams).with_details(serde_json::json!({ "fields": fields }))
    }

    /// 附加信封 `details`。
    pub fn with_details(mut self, details: serde_json::Value) -> Self {
        self.details = Some(details);
        self
    }

    /// 创建未授权错误
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::AuthFailed,
            message: message.into(),
            details: None,
        }
    }

    /// 创建 Token 无效错误
    pub fn token_invalid(message: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::TokenInvalid,
            message: message.into(),
            details: None,
        }
    }

    /// Build the manifest credential error with its contract reason.
    pub fn manifest_token_invalid(reason: &'static str) -> Self {
        Self::new(ErrorCode::ManifestTokenInvalid)
            .with_details(serde_json::json!({"reason": reason}))
    }

    /// 创建权限拒绝错误
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::PermissionDenied,
            message: message.into(),
            details: None,
        }
    }

    /// 创建租户无效错误
    pub fn tenant_error(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: None,
        }
    }

    /// Create an unavailable dependency error without exposing backend details.
    pub fn service_unavailable(message: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::ServiceUnavailable,
            message: message.into(),
            details: None,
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
        let mut body = ErrorResponse::new(self.code, self.message.clone());
        body.details = self.details.clone();
        let mut response = body.to_response(self.status_code());
        if self.code == ErrorCode::RateLimited {
            use actix_web::http::header::{HeaderValue, RETRY_AFTER};
            if let Some(seconds) = self
                .details
                .as_ref()
                .and_then(|details| details.get("retry_after"))
                .and_then(serde_json::Value::as_u64)
                .filter(|seconds| *seconds > 0)
            {
                response
                    .headers_mut()
                    .insert(RETRY_AFTER, HeaderValue::from(seconds));
            }
        }
        response
    }
}

/// Business code attached to a rendered error response for access telemetry.
#[derive(Clone, Copy)]
pub(crate) struct ResponseCode(pub i32);

/// API 错误响应（`api-conventions.md` §2）
///
/// `{"code","error_key","message","details"?,"request_id"}`。`request_id` 取当前请求上下文
/// （`RequestId` 中间件写入），与响应头 `X-Request-Id` 相同。`code=1000` 时传入的消息被视为
/// 内部原因，只写日志，响应体换成本地化的通用消息。
#[derive(Debug, Serialize)]
pub struct ErrorResponse {
    pub code: i32,
    pub error_key: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
    pub request_id: String,
}

/// `code=1000` 响应体使用的通用消息（无本地化上下文时）。
pub const GENERAL_ERROR_MESSAGE: &str = "Internal server error";

/// `error.general` 在当前请求语言下的文案；没有登记 I18n 时用 [`GENERAL_ERROR_MESSAGE`]。
fn general_message() -> String {
    match crate::i18n::global() {
        Some(_) => localized_message(ErrorCode::General),
        None => GENERAL_ERROR_MESSAGE.to_string(),
    }
}

/// 错误码在当前请求语言下的文案；没有登记 I18n 时退回 `error_key`。
pub fn localized_message(code: ErrorCode) -> String {
    match crate::i18n::global() {
        Some(i18n) => i18n.error(&crate::request_context::current_locale(), code.i18n_key()),
        None => code.i18n_key().to_string(),
    }
}

impl ErrorResponse {
    /// 创建错误响应；`code=1000` 时 `message` 只进日志。
    pub fn new(code: ErrorCode, message: String) -> Self {
        let request_id = crate::request_context::request_id_or_new();
        let message = if code == ErrorCode::General {
            tracing::error!(
                code = code.code(),
                request_id = %request_id,
                internal_reason = %message,
                "internal error"
            );
            general_message()
        } else {
            message
        };
        Self {
            code: code.code(),
            error_key: code.i18n_key().to_string(),
            message,
            details: None,
            request_id,
        }
    }

    /// 添加详情
    pub fn with_details(mut self, details: serde_json::Value) -> Self {
        self.details = Some(details);
        self
    }

    /// 转换为 HTTP 响应
    pub fn to_response(&self, status: StatusCode) -> HttpResponse {
        let mut response = HttpResponse::build(status).json(self);
        response.extensions_mut().insert(ResponseCode(self.code));
        response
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
    /// `total` 为估算值（超过 10 万条，`api-conventions.md` §3）；为 false 时不输出。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub estimated: bool,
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
                estimated: false,
            },
        }
    }

    /// 标记 `total` 为估算值。
    pub fn estimated(mut self) -> Self {
        self.pagination.estimated = true;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_error_code_i18n_key() {
        assert_eq!(ErrorCode::AuthFailed.i18n_key(), "error.auth.failed");
        assert_eq!(ErrorCode::UserDisabled.i18n_key(), "error.user.disabled");
        assert_eq!(
            ErrorCode::UsernameRequired.i18n_key(),
            "validation.username.required"
        );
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
        assert_eq!(
            ErrorCode::SdkTooOld.http_status(),
            StatusCode::UPGRADE_REQUIRED
        );
        assert_eq!(
            ErrorCode::SecondApprovalRequired.http_status(),
            StatusCode::ACCEPTED
        );
    }

    #[test]
    fn retryable_matches_dictionary_r2_class() {
        let retryable: Vec<i32> = ErrorCode::ALL
            .iter()
            .filter(|c| c.retryable())
            .map(|c| c.code())
            .collect();
        assert_eq!(retryable, vec![1003, 1005, 3501, 3601]);
    }

    #[test]
    fn all_lists_each_variant_once_in_code_order() {
        let codes: Vec<i32> = ErrorCode::ALL.iter().map(|c| c.code()).collect();
        let mut sorted = codes.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(codes, sorted);
    }
}
