//! Native ScyllaDB transactional outbox for moderation report creation.
//!
//! A report row and its `report_created` intent live in one idempotency-scope
//! partition. Materialized views are bounded locators only; every lease and
//! settlement transition is a conditional update of that authority row.

use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use scylla::value::{CqlValue, Row};
use scylla::{DeserializeRow, SerializeRow};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;

use crate::repository::{
    validate_new_report, ModerationReportOutboxEntity, ModerationReportOutboxEventKind,
    ModerationReportOutboxPayload, ModerationReportOutboxRepository, ModerationReportOutboxStatus,
    NewReportEntity, ReportEntity, ReportStatus, RepositoryError,
};

const REPORT_ROW_KIND: &str = "report";
const EVENT_ROW_KIND: &str = "report_created";
const DUE_SHARD_COUNT: i8 = 16;
const MAX_ERROR_LENGTH: usize = 1_024;

#[derive(DeserializeRow)]
#[scylla(crate = scylla)]
struct AggregateRow {
    tenant_id: Uuid,
    app_id: i64,
    reporter_user_id: i64,
    idempotency_key: String,
    row_kind: String,
    due_shard: i8,
    report_id: Option<i64>,
    target_type: Option<String>,
    target_id: Option<String>,
    reason: Option<String>,
    details: Option<String>,
    report_status: Option<String>,
    report_created_at: Option<DateTime<Utc>>,
    report_updated_at: Option<DateTime<Utc>>,
    event_id: Option<Uuid>,
    event_kind: Option<String>,
    payload_target_type: Option<String>,
    payload_target_id: Option<String>,
    payload_report_status: Option<String>,
    status: Option<String>,
    retry_count: Option<i32>,
    next_attempt_at: Option<DateTime<Utc>>,
    lease_owner: Option<String>,
    lease_token: Option<Uuid>,
    lease_expires_at: Option<DateTime<Utc>>,
    last_error: Option<String>,
    event_created_at: Option<DateTime<Utc>>,
    delivered_at: Option<DateTime<Utc>>,
    due_at: Option<DateTime<Utc>>,
}

/// A conditional batch has more fields than Scylla's tuple serializer supports.
#[derive(SerializeRow)]
#[scylla(crate = scylla, flavor = "enforce_order", skip_name_checks)]
struct CreateWithOutboxValues<'a> {
    report_tenant_id: Uuid,
    report_app_id: i64,
    report_reporter_user_id: i64,
    report_idempotency_key: &'a str,
    report_row_kind: &'a str,
    report_due_shard: i8,
    report_id: i64,
    report_target_type: &'a str,
    report_target_id: Option<&'a str>,
    report_reason: Option<&'a str>,
    report_details: Option<&'a str>,
    report_status: &'a str,
    report_created_at: DateTime<Utc>,
    report_updated_at: DateTime<Utc>,
    event_tenant_id: Uuid,
    event_app_id: i64,
    event_reporter_user_id: i64,
    event_idempotency_key: &'a str,
    event_row_kind: &'a str,
    event_due_shard: i8,
    event_report_id: i64,
    event_id: Uuid,
    event_kind: &'a str,
    payload_target_type: &'a str,
    payload_target_id: Option<&'a str>,
    payload_report_status: &'a str,
    event_status: &'a str,
    event_retry_count: i32,
    event_next_attempt_at: DateTime<Utc>,
    event_created_at: DateTime<Utc>,
    event_due_at: DateTime<Utc>,
}

/// Scylla-backed report creation and durable moderation event delivery.
pub struct ScyllaModerationReportOutboxRepository {
    session: Arc<Session>,
}

impl ScyllaModerationReportOutboxRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS moderation_report_outbox_aggregate (\
                    tenant_id uuid,\
                    app_id bigint,\
                    reporter_user_id bigint,\
                    idempotency_key text,\
                    row_kind text,\
                    due_shard tinyint,\
                    report_id bigint,\
                    target_type text,\
                    target_id text,\
                    reason text,\
                    details text,\
                    report_status text,\
                    report_created_at timestamp,\
                    report_updated_at timestamp,\
                    event_id uuid,\
                    event_kind text,\
                    payload_target_type text,\
                    payload_target_id text,\
                    payload_report_status text,\
                    status text,\
                    retry_count int,\
                    next_attempt_at timestamp,\
                    lease_owner text,\
                    lease_token uuid,\
                    lease_expires_at timestamp,\
                    last_error text,\
                    event_created_at timestamp,\
                    delivered_at timestamp,\
                    due_at timestamp,\
                    PRIMARY KEY ((tenant_id, app_id, reporter_user_id, idempotency_key), row_kind, due_shard)\
                )",
                &[],
            )
            .await?;
        self.session
            .query_unpaged(
                "CREATE MATERIALIZED VIEW IF NOT EXISTS moderation_report_outbox_by_event AS \
                 SELECT * FROM moderation_report_outbox_aggregate \
                 WHERE event_id IS NOT NULL AND tenant_id IS NOT NULL AND app_id IS NOT NULL \
                 AND reporter_user_id IS NOT NULL AND idempotency_key IS NOT NULL \
                 AND row_kind IS NOT NULL AND due_shard IS NOT NULL \
                 PRIMARY KEY ((app_id, event_id), tenant_id, reporter_user_id, idempotency_key, row_kind, due_shard)",
                &[],
            )
            .await?;
        self.session
            .query_unpaged(
                "CREATE MATERIALIZED VIEW IF NOT EXISTS moderation_report_outbox_due AS \
                 SELECT * FROM moderation_report_outbox_aggregate \
                 WHERE due_at IS NOT NULL AND tenant_id IS NOT NULL AND app_id IS NOT NULL \
                 AND reporter_user_id IS NOT NULL AND idempotency_key IS NOT NULL \
                 AND row_kind IS NOT NULL AND due_shard IS NOT NULL \
                 PRIMARY KEY ((due_shard), due_at, tenant_id, app_id, reporter_user_id, idempotency_key, row_kind)",
                &[],
            )
            .await?;
        self.session
            .query_unpaged(
                "CREATE MATERIALIZED VIEW IF NOT EXISTS moderation_report_outbox_by_report AS \
                 SELECT * FROM moderation_report_outbox_aggregate \
                 WHERE report_id IS NOT NULL AND tenant_id IS NOT NULL AND app_id IS NOT NULL \
                 AND reporter_user_id IS NOT NULL AND idempotency_key IS NOT NULL \
                 AND row_kind IS NOT NULL AND due_shard IS NOT NULL \
                 PRIMARY KEY ((tenant_id, app_id, report_id), row_kind, due_shard, reporter_user_id, idempotency_key)",
                &[],
            )
            .await?;
        Ok(())
    }

    fn due_shard(event_id: Uuid) -> i8 {
        (event_id.as_bytes()[0] & (DUE_SHARD_COUNT as u8 - 1)) as i8
    }

    fn report_id(report: &NewReportEntity, reporter_user_id: i64) -> i64 {
        let mut hash = Sha256::new();
        hash.update(b"uak.moderation.report.id.v1");
        hash.update(report.tenant_id.as_bytes());
        hash.update(report.app_id.to_be_bytes());
        hash.update(reporter_user_id.to_be_bytes());
        hash.update(report.idempotency_key.as_bytes());
        let digest = hash.finalize();
        let mut bytes = [0_u8; 8];
        bytes.copy_from_slice(&digest[..8]);
        (i64::from_be_bytes(bytes) & i64::MAX).max(1)
    }

    fn bounded(value: &str, max: usize) -> String {
        value.chars().take(max).collect()
    }

    async fn apply_lwt(
        &self,
        query: &str,
        values: impl scylla::serialize::row::SerializeRow,
    ) -> Result<bool, RepositoryError> {
        let rows = self
            .session
            .query_unpaged(query, values)
            .await?
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?;
        let row = rows
            .maybe_first_row::<Row>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .ok_or_else(|| RepositoryError::Query("Scylla LWT returned no row".to_string()))?;
        match row.columns.first() {
            Some(Some(CqlValue::Boolean(applied))) => Ok(*applied),
            _ => Err(RepositoryError::Query(
                "Scylla LWT result did not contain [applied]".to_string(),
            )),
        }
    }

    async fn rows(
        &self,
        result: scylla::response::query_result::QueryResult,
    ) -> Result<Vec<AggregateRow>, RepositoryError> {
        result
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .rows::<AggregateRow>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| RepositoryError::Query(error.to_string()))
    }

    async fn report_row(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        reporter_user_id: i64,
        idempotency_key: &str,
    ) -> Result<Option<AggregateRow>, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT tenant_id, app_id, reporter_user_id, idempotency_key, row_kind, due_shard, report_id, target_type, target_id, reason, details, report_status, report_created_at, report_updated_at, event_id, event_kind, payload_target_type, payload_target_id, payload_report_status, status, retry_count, next_attempt_at, lease_owner, lease_token, lease_expires_at, last_error, event_created_at, delivered_at, due_at \
                 FROM moderation_report_outbox_aggregate \
                 WHERE tenant_id = ? AND app_id = ? AND reporter_user_id = ? AND idempotency_key = ? AND row_kind = ? AND due_shard = ?",
                (tenant_id, app_id, reporter_user_id, idempotency_key, REPORT_ROW_KIND, 0_i8),
            )
            .await?;
        Ok(self.rows(result).await?.into_iter().next())
    }

    async fn lookup_event(
        &self,
        app_id: i64,
        event_id: Uuid,
    ) -> Result<Option<ModerationReportOutboxEntity>, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT tenant_id, app_id, reporter_user_id, idempotency_key, row_kind, due_shard, report_id, target_type, target_id, reason, details, report_status, report_created_at, report_updated_at, event_id, event_kind, payload_target_type, payload_target_id, payload_report_status, status, retry_count, next_attempt_at, lease_owner, lease_token, lease_expires_at, last_error, event_created_at, delivered_at, due_at \
                 FROM moderation_report_outbox_by_event WHERE app_id = ? AND event_id = ?",
                (app_id, event_id),
            )
            .await?;
        self.rows(result)
            .await?
            .into_iter()
            .next()
            .map(Self::event_from_row)
            .transpose()
    }

    fn report_from_row(row: AggregateRow) -> Result<ReportEntity, RepositoryError> {
        let details = row
            .details
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|error| RepositoryError::Serialization(error.to_string()))?;
        Ok(ReportEntity {
            id: required(row.report_id, "report_id")?,
            tenant_id: row.tenant_id,
            app_id: row.app_id,
            reporter_user_id: Some(row.reporter_user_id),
            idempotency_key: row.idempotency_key,
            target_type: required(row.target_type, "target_type")?,
            target_id: row.target_id,
            reason: row.reason,
            details,
            status: parse_report_status(&required(row.report_status, "report_status")?)?,
            reviewed_by: None,
            review_reason: None,
            reviewed_at: None,
            created_at: required(row.report_created_at, "report_created_at")?,
            updated_at: required(row.report_updated_at, "report_updated_at")?,
        })
    }

    fn event_from_row(row: AggregateRow) -> Result<ModerationReportOutboxEntity, RepositoryError> {
        Ok(ModerationReportOutboxEntity {
            event_id: required(row.event_id, "event_id")?,
            tenant_id: row.tenant_id,
            app_id: row.app_id,
            report_id: required(row.report_id, "report_id")?,
            event_kind: ModerationReportOutboxEventKind::parse(&required(
                row.event_kind,
                "event_kind",
            )?)?,
            payload: ModerationReportOutboxPayload {
                target_type: required(row.payload_target_type, "payload_target_type")?,
                target_id: row.payload_target_id,
                report_status: required(row.payload_report_status, "payload_report_status")?,
            },
            status: ModerationReportOutboxStatus::parse(&required(row.status, "status")?)?,
            retry_count: u32::try_from(required(row.retry_count, "retry_count")?)
                .map_err(|_| RepositoryError::Serialization("negative retry_count".to_string()))?,
            next_attempt_at: required(row.next_attempt_at, "next_attempt_at")?,
            lease_owner: row.lease_owner,
            lease_token: row.lease_token,
            lease_expires_at: row.lease_expires_at,
            last_error: row.last_error,
            created_at: required(row.event_created_at, "event_created_at")?,
            delivered_at: row.delivered_at,
        })
    }
}

#[async_trait]
impl ModerationReportOutboxRepository for ScyllaModerationReportOutboxRepository {
    async fn create_report_with_outbox(
        &self,
        report: NewReportEntity,
    ) -> Result<(ReportEntity, bool), RepositoryError> {
        validate_new_report(&report)?;
        self.init_schema().await?;
        let reporter_user_id = report.reporter_user_id.expect("validated reporter id");
        let report_id = Self::report_id(&report, reporter_user_id);
        let details = report.details.as_ref().map(ToString::to_string);
        let now = Utc::now();
        let event_id = Uuid::new_v4();
        let event_shard = Self::due_shard(event_id);
        let created = self
            .apply_lwt(
                "BEGIN UNLOGGED BATCH \
                 INSERT INTO moderation_report_outbox_aggregate (tenant_id, app_id, reporter_user_id, idempotency_key, row_kind, due_shard, report_id, target_type, target_id, reason, details, report_status, report_created_at, report_updated_at) \
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS; \
                 INSERT INTO moderation_report_outbox_aggregate (tenant_id, app_id, reporter_user_id, idempotency_key, row_kind, due_shard, report_id, event_id, event_kind, payload_target_type, payload_target_id, payload_report_status, status, retry_count, next_attempt_at, event_created_at, due_at) \
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS; \
                 APPLY BATCH",
                CreateWithOutboxValues {
                    report_tenant_id: report.tenant_id,
                    report_app_id: report.app_id,
                    report_reporter_user_id: reporter_user_id,
                    report_idempotency_key: &report.idempotency_key,
                    report_row_kind: REPORT_ROW_KIND,
                    report_due_shard: 0,
                    report_id,
                    report_target_type: &report.target_type,
                    report_target_id: report.target_id.as_deref(),
                    report_reason: report.reason.as_deref(),
                    report_details: details.as_deref(),
                    report_status: "open",
                    report_created_at: now,
                    report_updated_at: now,
                    event_tenant_id: report.tenant_id,
                    event_app_id: report.app_id,
                    event_reporter_user_id: reporter_user_id,
                    event_idempotency_key: &report.idempotency_key,
                    event_row_kind: EVENT_ROW_KIND,
                    event_due_shard: event_shard,
                    event_report_id: report_id,
                    event_id,
                    event_kind: ModerationReportOutboxEventKind::ReportCreated.as_str(),
                    payload_target_type: &report.target_type,
                    payload_target_id: report.target_id.as_deref(),
                    payload_report_status: "open",
                    event_status: ModerationReportOutboxStatus::Pending.as_str(),
                    event_retry_count: 0,
                    event_next_attempt_at: now,
                    event_created_at: now,
                    event_due_at: now,
                },
            )
            .await?;
        let existing = self
            .report_row(
                report.tenant_id,
                report.app_id,
                reporter_user_id,
                &report.idempotency_key,
            )
            .await?
            .ok_or_else(|| {
                RepositoryError::Internal("report missing after conditional batch".to_string())
            })?;
        let entity = Self::report_from_row(existing)?;
        if entity.id != report_id {
            return Err(RepositoryError::AlreadyExists(
                "report idempotency digest collided with an unrelated report".to_string(),
            ));
        }
        Ok((entity, created))
    }

    async fn list_by_report(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        report_id: i64,
    ) -> Result<Vec<ModerationReportOutboxEntity>, RepositoryError> {
        self.init_schema().await?;
        let result = self.session.query_unpaged(
            "SELECT tenant_id, app_id, reporter_user_id, idempotency_key, row_kind, due_shard, report_id, target_type, target_id, reason, details, report_status, report_created_at, report_updated_at, event_id, event_kind, payload_target_type, payload_target_id, payload_report_status, status, retry_count, next_attempt_at, lease_owner, lease_token, lease_expires_at, last_error, event_created_at, delivered_at, due_at \
             FROM moderation_report_outbox_by_report WHERE tenant_id = ? AND app_id = ? AND report_id = ?",
            (tenant_id, app_id, report_id),
        ).await?;
        let mut events = self
            .rows(result)
            .await?
            .into_iter()
            .filter(|row| row.event_id.is_some())
            .map(Self::event_from_row)
            .collect::<Result<Vec<_>, _>>()?;
        events.sort_by_key(|event| event.event_kind.as_str());
        Ok(events)
    }

    async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<ModerationReportOutboxEntity>, RepositoryError> {
        if lease_owner.trim().is_empty() || limit == 0 {
            return Err(RepositoryError::Validation(
                "lease owner and limit are required".to_string(),
            ));
        }
        self.init_schema().await?;
        let lease_expires_at = now
            + chrono::Duration::from_std(lease_duration)
                .map_err(|error| RepositoryError::Validation(error.to_string()))?;
        let mut candidates = Vec::new();
        for shard in 0..DUE_SHARD_COUNT {
            let result = self.session.query_unpaged(
                "SELECT tenant_id, app_id, reporter_user_id, idempotency_key, row_kind, due_shard, report_id, target_type, target_id, reason, details, report_status, report_created_at, report_updated_at, event_id, event_kind, payload_target_type, payload_target_id, payload_report_status, status, retry_count, next_attempt_at, lease_owner, lease_token, lease_expires_at, last_error, event_created_at, delivered_at, due_at \
                 FROM moderation_report_outbox_due WHERE due_shard = ? AND due_at <= ? LIMIT ?",
                (shard, now, limit as i32),
            ).await?;
            candidates.extend(self.rows(result).await?);
            if candidates.len() >= limit {
                break;
            }
        }
        let mut claimed = Vec::new();
        for row in candidates {
            if claimed.len() >= limit {
                break;
            }
            let source = EventSource {
                tenant_id: row.tenant_id,
                app_id: row.app_id,
                reporter_user_id: row.reporter_user_id,
                idempotency_key: row.idempotency_key.clone(),
                due_shard: row.due_shard,
            };
            let event = Self::event_from_row(row)?;
            let due_at = match event.status {
                ModerationReportOutboxStatus::Pending => event.next_attempt_at,
                ModerationReportOutboxStatus::Leased => {
                    event.lease_expires_at.unwrap_or(event.next_attempt_at)
                }
                ModerationReportOutboxStatus::Delivered => continue,
            };
            if due_at > now {
                continue;
            }
            let token = Uuid::new_v4();
            let applied = self.apply_lwt(
                "UPDATE moderation_report_outbox_aggregate SET status = ?, lease_owner = ?, lease_token = ?, lease_expires_at = ?, last_error = null, due_at = ? \
                 WHERE tenant_id = ? AND app_id = ? AND reporter_user_id = ? AND idempotency_key = ? AND row_kind = ? AND due_shard = ? \
                 IF status = ? AND due_at = ?",
                (ModerationReportOutboxStatus::Leased.as_str(), lease_owner, token, lease_expires_at, lease_expires_at,
                 source.tenant_id, source.app_id, source.reporter_user_id, source.idempotency_key, EVENT_ROW_KIND, source.due_shard, event.status.as_str(), due_at),
            ).await?;
            if applied {
                let mut event = event;
                event.status = ModerationReportOutboxStatus::Leased;
                event.lease_owner = Some(lease_owner.to_string());
                event.lease_token = Some(token);
                event.lease_expires_at = Some(lease_expires_at);
                event.last_error = None;
                claimed.push(event);
            }
        }
        Ok(claimed)
    }

    async fn mark_delivery_failed(
        &self,
        app_id: i64,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
        error: &str,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        self.init_schema().await?;
        let event = self.lookup_event(app_id, event_id).await?.ok_or_else(|| {
            RepositoryError::NotFound(format!("outbox event {event_id} not found"))
        })?;
        let token = lease_token
            .parse::<Uuid>()
            .map_err(|error| RepositoryError::Validation(error.to_string()))?;
        let source = self.event_source(app_id, event_id).await?;
        let applied = self.apply_lwt(
            "UPDATE moderation_report_outbox_aggregate SET status = ?, retry_count = ?, next_attempt_at = ?, lease_owner = null, lease_token = null, lease_expires_at = null, last_error = ?, due_at = ? \
             WHERE tenant_id = ? AND app_id = ? AND reporter_user_id = ? AND idempotency_key = ? AND row_kind = ? AND due_shard = ? \
             IF status = ? AND lease_owner = ? AND lease_token = ?",
            (ModerationReportOutboxStatus::Pending.as_str(), event.retry_count.saturating_add(1) as i32, next_attempt_at, Self::bounded(error, MAX_ERROR_LENGTH), next_attempt_at,
             source.tenant_id, source.app_id, source.reporter_user_id, source.idempotency_key, EVENT_ROW_KIND, source.due_shard,
             ModerationReportOutboxStatus::Leased.as_str(), lease_owner, token),
        ).await?;
        if applied {
            Ok(())
        } else {
            Err(RepositoryError::NotFound(
                "leased moderation-report outbox event was not found".to_string(),
            ))
        }
    }

    async fn mark_delivered(
        &self,
        app_id: i64,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
    ) -> Result<(), RepositoryError> {
        self.init_schema().await?;
        let token = lease_token
            .parse::<Uuid>()
            .map_err(|error| RepositoryError::Validation(error.to_string()))?;
        let source = self.event_source(app_id, event_id).await?;
        let applied = self.apply_lwt(
            "UPDATE moderation_report_outbox_aggregate SET status = ?, lease_owner = null, lease_token = null, lease_expires_at = null, delivered_at = ?, due_at = null \
             WHERE tenant_id = ? AND app_id = ? AND reporter_user_id = ? AND idempotency_key = ? AND row_kind = ? AND due_shard = ? \
             IF status = ? AND lease_owner = ? AND lease_token = ?",
            (ModerationReportOutboxStatus::Delivered.as_str(), Utc::now(), source.tenant_id, source.app_id, source.reporter_user_id, source.idempotency_key, EVENT_ROW_KIND, source.due_shard,
             ModerationReportOutboxStatus::Leased.as_str(), lease_owner, token),
        ).await?;
        if applied {
            Ok(())
        } else {
            Err(RepositoryError::NotFound(
                "leased moderation-report outbox event was not found".to_string(),
            ))
        }
    }
}

#[derive(DeserializeRow)]
#[scylla(crate = scylla)]
struct EventSource {
    tenant_id: Uuid,
    app_id: i64,
    reporter_user_id: i64,
    idempotency_key: String,
    due_shard: i8,
}

impl ScyllaModerationReportOutboxRepository {
    async fn event_source(
        &self,
        app_id: i64,
        event_id: Uuid,
    ) -> Result<EventSource, RepositoryError> {
        let rows = self.session.query_unpaged(
            "SELECT tenant_id, app_id, reporter_user_id, idempotency_key, due_shard FROM moderation_report_outbox_by_event WHERE app_id = ? AND event_id = ?",
            (app_id, event_id),
        ).await?.into_rows_result().map_err(|error| RepositoryError::Query(error.to_string()))?
            .rows::<EventSource>().map_err(|error| RepositoryError::Query(error.to_string()))?
            .collect::<Result<Vec<_>, _>>().map_err(|error| RepositoryError::Query(error.to_string()))?;
        rows.into_iter()
            .next()
            .ok_or_else(|| RepositoryError::NotFound(format!("outbox event {event_id} not found")))
    }
}

fn required<T>(value: Option<T>, field: &str) -> Result<T, RepositoryError> {
    value.ok_or_else(|| {
        RepositoryError::Serialization(format!("moderation outbox row is missing {field}"))
    })
}

fn parse_report_status(value: &str) -> Result<ReportStatus, RepositoryError> {
    match value {
        "open" => Ok(ReportStatus::Open),
        "resolved" => Ok(ReportStatus::Resolved),
        "rejected" => Ok(ReportStatus::Rejected),
        _ => Err(RepositoryError::Serialization(format!(
            "invalid report status: {value}"
        ))),
    }
}
