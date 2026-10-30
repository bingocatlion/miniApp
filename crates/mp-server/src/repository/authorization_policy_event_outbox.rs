//! Durable delivery intents for authorization policy version changes.

use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{AuthorizationPolicyScope, RepositoryError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthorizationPolicyEventOutboxStatus {
    Pending,
    Leased,
    Delivered,
}

impl AuthorizationPolicyEventOutboxStatus {
    pub(crate) fn as_str(self) -> &'static str {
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
                "unknown authorization policy event outbox status: {value}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorizationPolicyEventOutboxEntity {
    pub event_id: Uuid,
    pub scope: AuthorizationPolicyScope,
    pub policy_version: i64,
    pub status: AuthorizationPolicyEventOutboxStatus,
    pub retry_count: u32,
    pub next_attempt_at: DateTime<Utc>,
    pub lease_owner: Option<String>,
    pub lease_token: Option<Uuid>,
    pub lease_expires_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub delivered_at: Option<DateTime<Utc>>,
}

#[async_trait]
pub trait AuthorizationPolicyEventOutboxRepository: Send + Sync {
    async fn list_by_policy(
        &self,
        scope: &AuthorizationPolicyScope,
        policy_version: i64,
    ) -> Result<Vec<AuthorizationPolicyEventOutboxEntity>, RepositoryError>;

    async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<AuthorizationPolicyEventOutboxEntity>, RepositoryError>;

    async fn mark_delivery_failed(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
        error: &str,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError>;

    async fn mark_delivered(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
    ) -> Result<(), RepositoryError>;
}
