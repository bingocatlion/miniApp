//! Durable transactional outbox for authorization-session side effects.
//!
//! The outbox stores delivery intent after a server-verified authorization
//! session is revoked. `ApiMethodId` is intentionally absent: it is a fixed
//! wire routing discriminator and must never become persisted auth state.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use uuid::Uuid;

use super::RepositoryError;

/// A side effect that must be published after authorization-session revocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AuthSessionOutboxEventKind {
    DeviceLogout,
    AuthorizationSessionRevoked,
}

impl AuthSessionOutboxEventKind {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::DeviceLogout => "device_logout",
            Self::AuthorizationSessionRevoked => "authorization_session_revoked",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, RepositoryError> {
        match value {
            "device_logout" => Ok(Self::DeviceLogout),
            "authorization_session_revoked" => Ok(Self::AuthorizationSessionRevoked),
            _ => Err(RepositoryError::Serialization(format!(
                "unknown auth-session outbox event kind: {value}"
            ))),
        }
    }
}

/// Delivery state for an authorization-session outbox row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthSessionOutboxStatus {
    Pending,
    Leased,
    Delivered,
}

impl AuthSessionOutboxStatus {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Leased => "leased",
            Self::Delivered => "delivered",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, RepositoryError> {
        match value {
            "pending" => Ok(Self::Pending),
            "leased" => Ok(Self::Leased),
            "delivered" => Ok(Self::Delivered),
            _ => Err(RepositoryError::Serialization(format!(
                "unknown auth-session outbox status: {value}"
            ))),
        }
    }
}

/// Server-controlled payload for an authorization-session side effect.
///
/// This deliberately is not a free-form map or `serde_json::Value`: callers
/// cannot inject wire routing fields such as `ApiMethodId` into persisted data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthSessionOutboxPayload {
    DeviceLogout { reason: String },
    AuthorizationSessionRevoked { reason: String },
}

impl AuthSessionOutboxPayload {
    pub(crate) fn for_event(event_kind: AuthSessionOutboxEventKind, reason: &str) -> Self {
        match event_kind {
            AuthSessionOutboxEventKind::DeviceLogout => Self::DeviceLogout {
                reason: reason.to_owned(),
            },
            AuthSessionOutboxEventKind::AuthorizationSessionRevoked => {
                Self::AuthorizationSessionRevoked {
                    reason: reason.to_owned(),
                }
            }
        }
    }

    pub(crate) fn reason(&self) -> &str {
        match self {
            Self::DeviceLogout { reason } | Self::AuthorizationSessionRevoked { reason } => reason,
        }
    }

    pub(crate) const fn event_kind(&self) -> AuthSessionOutboxEventKind {
        match self {
            Self::DeviceLogout { .. } => AuthSessionOutboxEventKind::DeviceLogout,
            Self::AuthorizationSessionRevoked { .. } => {
                AuthSessionOutboxEventKind::AuthorizationSessionRevoked
            }
        }
    }
}

/// Persisted event intent and dispatcher lease state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuthSessionOutboxEntity {
    pub event_id: Uuid,
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
    pub protocol_session_id: i64,
    pub auth_session_id: Uuid,
    pub event_kind: AuthSessionOutboxEventKind,
    /// A strongly typed, server-generated event payload.
    pub payload: AuthSessionOutboxPayload,
    pub status: AuthSessionOutboxStatus,
    pub retry_count: u32,
    pub next_attempt_at: DateTime<Utc>,
    pub lease_owner: Option<String>,
    /// Per-claim opaque capability required for delivery completion/failure CAS.
    pub lease_token: Option<Uuid>,
    pub lease_expires_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub delivered_at: Option<DateTime<Utc>>,
}

/// Persistence contract for durable authorization-session event delivery.
///
/// Implementations must scope every lookup and mutation by `app_id`. This
/// phase is only implemented by the SQLite SQL repository.
#[async_trait]
pub trait AuthSessionOutboxRepository: Send + Sync {
    /// Revoke one exact authorization session and insert both event intents in
    /// one storage transaction. A repeated revoke returns false and emits none.
    async fn revoke_current_session_with_outbox(
        &self,
        scope: &super::AuthSessionScope,
        reason: &str,
    ) -> Result<bool, RepositoryError>;

    /// Read all intents for a single authorization session within one app.
    async fn list_by_authorization_session(
        &self,
        app_id: i64,
        auth_session_id: Uuid,
    ) -> Result<Vec<AuthSessionOutboxEntity>, RepositoryError>;

    /// Atomically acquire pending, retryable, or expired-lease intents.
    ///
    /// This is intentionally global for a trusted dispatcher. It is the sole
    /// controlled exception to app-scoped caller APIs; returned rows still
    /// carry `app_id` and every completion/failure mutation requires it.
    async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<AuthSessionOutboxEntity>, RepositoryError>;

    /// Release a lease after a failed delivery and schedule its next attempt.
    async fn mark_delivery_failed(
        &self,
        app_id: i64,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
        error: &str,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError>;

    /// Complete a leased intent after its event bus publish succeeds.
    ///
    /// The lease owner and token form a capability pair, preventing a stale
    /// dispatcher from acknowledging a newer lease.
    async fn mark_delivered(
        &self,
        app_id: i64,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
    ) -> Result<(), RepositoryError>;
}

/// Fail-closed repository used until a database backend implements the
/// transactional authorization-session outbox natively.
#[derive(Debug, Default)]
pub struct UnavailableAuthSessionOutboxRepository;

#[async_trait]
impl AuthSessionOutboxRepository for UnavailableAuthSessionOutboxRepository {
    async fn revoke_current_session_with_outbox(
        &self,
        _scope: &super::AuthSessionScope,
        _reason: &str,
    ) -> Result<bool, RepositoryError> {
        Err(RepositoryError::Configuration(
            "auth-session transactional outbox is unavailable for this database backend"
                .to_string(),
        ))
    }

    async fn list_by_authorization_session(
        &self,
        _app_id: i64,
        _auth_session_id: Uuid,
    ) -> Result<Vec<AuthSessionOutboxEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "auth-session transactional outbox is unavailable for this database backend"
                .to_string(),
        ))
    }

    async fn claim_due(
        &self,
        _lease_owner: &str,
        _now: DateTime<Utc>,
        _lease_duration: Duration,
        _limit: usize,
    ) -> Result<Vec<AuthSessionOutboxEntity>, RepositoryError> {
        Err(RepositoryError::Configuration(
            "auth-session transactional outbox is unavailable for this database backend"
                .to_string(),
        ))
    }

    async fn mark_delivery_failed(
        &self,
        _app_id: i64,
        _event_id: Uuid,
        _lease_owner: &str,
        _lease_token: &str,
        _error: &str,
        _next_attempt_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        Err(RepositoryError::Configuration(
            "auth-session transactional outbox is unavailable for this database backend"
                .to_string(),
        ))
    }

    async fn mark_delivered(
        &self,
        _app_id: i64,
        _event_id: Uuid,
        _lease_owner: &str,
        _lease_token: &str,
    ) -> Result<(), RepositoryError> {
        Err(RepositoryError::Configuration(
            "auth-session transactional outbox is unavailable for this database backend"
                .to_string(),
        ))
    }
}
