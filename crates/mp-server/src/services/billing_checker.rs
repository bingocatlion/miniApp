//! App-scoped billing/quota checker contract shared by messaging, file and channel handlers.
//!
//! Moved out of the removed UakWeb cross-server module (user decision 2026-10-27, see
//! docs/agent-base/verification/migration/fed-notes.md); behavior is unchanged.

use async_trait::async_trait;
use im_protocol::error::ProtocolError;
use serde::{Deserialize, Serialize};

/// Quota and billing error code family used by app-scoped quota checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuotaErrorCode {
    /// Feature is disabled for the current tenant or app scope.
    FeatureNotAvailable,
    /// Generic quota exhausted error.
    QuotaExceeded,
    /// Internal billing subsystem error.
    Internal,
}

/// Structured quota error payload with optional context for diagnostics and UI surfaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaError {
    /// Stable error code.
    pub code: QuotaErrorCode,
    /// Human-readable error message.
    pub message: String,
    /// Optional tenant or app scope identifier (string form for transport flexibility).
    pub scope: Option<String>,
    /// Optional resource kind such as "message", "file_upload", "supergroup".
    pub resource: Option<String>,
    /// Optional retry-after hint in seconds.
    pub retry_after_seconds: Option<u64>,
}

impl QuotaError {
    /// Creates a new quota error payload.
    pub fn new(code: QuotaErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            scope: None,
            resource: None,
            retry_after_seconds: None,
        }
    }

    /// Attaches a scope marker to the error payload.
    pub fn with_scope(mut self, scope: impl Into<String>) -> Self {
        self.scope = Some(scope.into());
        self
    }

    /// Attaches a resource marker to the error payload.
    pub fn with_resource(mut self, resource: impl Into<String>) -> Self {
        self.resource = Some(resource.into());
        self
    }

    /// Attaches a retry-after hint to the error payload.
    pub fn with_retry_after(mut self, seconds: u64) -> Self {
        self.retry_after_seconds = Some(seconds);
        self
    }
}

/// Billing checker result type alias.
pub type BillingResult<T> = Result<T, QuotaError>;

/// Maps billing/quota errors to protocol RPC error codes.
pub fn quota_error_to_protocol_error(error: QuotaError) -> ProtocolError {
    let (code, default_message) = match error.code {
        QuotaErrorCode::FeatureNotAvailable => (403, "feature not available"),
        QuotaErrorCode::QuotaExceeded => (429, "quota exceeded"),
        QuotaErrorCode::Internal => (500, "billing internal error"),
    };

    let mut message = if error.message.trim().is_empty() {
        default_message.to_string()
    } else {
        error.message
    };
    if let Some(resource) = error.resource {
        message.push_str(&format!(" resource={resource}"));
    }
    if let Some(scope) = error.scope {
        message.push_str(&format!(" scope={scope}"));
    }
    if let Some(retry_after) = error.retry_after_seconds {
        message.push_str(&format!(" retry_after={retry_after}s"));
    }

    ProtocolError::RpcError { code, message }
}

/// Unified billing/quota checker contract for message, media and supergroup operations.
#[async_trait]
pub trait BillingChecker: Send + Sync {
    /// Validates outbound message quota for the provided app scope.
    async fn check_message_quota(&self, app_id: i64) -> BillingResult<()>;

    /// Validates upload quota for the provided app scope and file size.
    async fn check_upload_quota(&self, app_id: i64, file_size: u64) -> BillingResult<()>;

    /// Validates supergroup/channel creation quota for the provided app scope.
    async fn check_supergroup_quota(&self, app_id: i64) -> BillingResult<()>;

    /// Validates feature entitlement for the provided app scope.
    async fn check_feature(&self, app_id: i64, feature: &str) -> BillingResult<()>;
}

/// No-op checker used when billing enforcement is disabled by configuration.
#[derive(Debug, Default)]
pub struct NoOpBillingChecker;

#[async_trait]
impl BillingChecker for NoOpBillingChecker {
    async fn check_message_quota(&self, _app_id: i64) -> BillingResult<()> {
        Ok(())
    }

    async fn check_upload_quota(&self, _app_id: i64, _file_size: u64) -> BillingResult<()> {
        Ok(())
    }

    async fn check_supergroup_quota(&self, _app_id: i64) -> BillingResult<()> {
        Ok(())
    }

    async fn check_feature(&self, _app_id: i64, _feature: &str) -> BillingResult<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{BillingChecker, NoOpBillingChecker};

    #[tokio::test]
    async fn noop_checker_allows_all_operations() {
        let checker = NoOpBillingChecker;
        checker.check_message_quota(1).await.expect("message quota");
        checker
            .check_upload_quota(1, 1024)
            .await
            .expect("upload quota");
        checker
            .check_supergroup_quota(1)
            .await
            .expect("supergroup quota");
        checker
            .check_feature(1, "e2ee")
            .await
            .expect("feature quota");
    }
}
