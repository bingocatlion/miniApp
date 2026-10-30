//! Durable moderation report outbox.
//!
//! This is intentionally separate from authorization-session revocation. It
//! carries only safe moderation metadata and never persists wire method IDs or
//! raw report evidence.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use uuid::Uuid;

use super::{NewReportEntity, ReportEntity, RepositoryError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModerationReportOutboxEventKind {
    ReportCreated,
}

impl ModerationReportOutboxEventKind {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::ReportCreated => "report_created",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, RepositoryError> {
        match value {
            "report_created" => Ok(Self::ReportCreated),
            _ => Err(RepositoryError::Serialization(format!(
                "unknown moderation report outbox event kind: {value}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModerationReportOutboxStatus {
    Pending,
    Leased,
    Delivered,
}

impl ModerationReportOutboxStatus {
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
                "unknown moderation report outbox status: {value}"
            ))),
        }
    }
}

/// Whitelisted metadata for a moderation notification. Raw report details,
/// credential material and protocol routing identifiers are deliberately absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModerationReportOutboxPayload {
    pub target_type: String,
    pub target_id: Option<String>,
    pub report_status: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModerationReportOutboxEntity {
    pub event_id: Uuid,
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub report_id: i64,
    pub event_kind: ModerationReportOutboxEventKind,
    pub payload: ModerationReportOutboxPayload,
    pub status: ModerationReportOutboxStatus,
    pub retry_count: u32,
    pub next_attempt_at: DateTime<Utc>,
    pub lease_owner: Option<String>,
    pub lease_token: Option<Uuid>,
    pub lease_expires_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub delivered_at: Option<DateTime<Utc>>,
}

#[async_trait]
pub trait ModerationReportOutboxRepository: Send + Sync {
    /// Atomically creates a report and its single `report_created` intent.
    /// Replays return the existing report with `created=false` and no new intent.
    async fn create_report_with_outbox(
        &self,
        report: NewReportEntity,
    ) -> Result<(ReportEntity, bool), RepositoryError>;

    async fn list_by_report(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        report_id: i64,
    ) -> Result<Vec<ModerationReportOutboxEntity>, RepositoryError>;

    async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<ModerationReportOutboxEntity>, RepositoryError>;

    async fn mark_delivery_failed(
        &self,
        app_id: i64,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
        error: &str,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError>;

    async fn mark_delivered(
        &self,
        app_id: i64,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
    ) -> Result<(), RepositoryError>;
}
