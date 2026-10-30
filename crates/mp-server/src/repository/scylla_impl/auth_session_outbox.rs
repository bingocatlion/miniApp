//! Native ScyllaDB authorization-session transactional outbox.
//!
//! Session revocation and both outbox intents share one SessionScope partition.
//! Materialized views are read-only locators maintained by Scylla; all state
//! transitions are conditional writes against the aggregate partition.

use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use scylla::{DeserializeRow, SerializeRow};
use std::sync::Arc;
use uuid::Uuid;

use super::auth_refresh_session::{
    ensure_auth_session_aggregate_schema, SESSION_EVENT_ID, SESSION_ROW_KIND,
};
use crate::repository::{
    AuthSessionOutboxEntity, AuthSessionOutboxEventKind, AuthSessionOutboxPayload,
    AuthSessionOutboxRepository, AuthSessionOutboxStatus, AuthSessionScope, RepositoryError,
};

const DUE_SHARD_COUNT: i8 = 16;
const MAX_REASON_LENGTH: usize = 512;
const MAX_ERROR_LENGTH: usize = 1_024;

#[derive(DeserializeRow)]
#[scylla(crate = scylla)]
struct EventRow {
    event_id: Option<Uuid>,
    tenant_id: Uuid,
    app_id: i64,
    user_id: i64,
    device_id: i64,
    protocol_session_id: i64,
    auth_session_id: Uuid,
    event_kind: Option<String>,
    payload_reason: Option<String>,
    status: Option<String>,
    retry_count: Option<i32>,
    next_attempt_at: Option<DateTime<Utc>>,
    lease_owner: Option<String>,
    lease_token: Option<Uuid>,
    lease_expires_at: Option<DateTime<Utc>>,
    last_error: Option<String>,
    event_created_at: Option<DateTime<Utc>>,
    delivered_at: Option<DateTime<Utc>>,
    due_shard: Option<i8>,
    due_at: Option<DateTime<Utc>>,
}

// A conditional batch uses more bind values than Scylla's tuple impl supports.
// Its field order is locked to the CQL statement below.
#[derive(SerializeRow)]
#[scylla(crate = scylla, flavor = "enforce_order", skip_name_checks)]
struct RevokeWithOutboxValues<'a> {
    revoked_at: DateTime<Utc>,
    session_tenant_id: Uuid,
    session_app_id: i64,
    session_user_id: i64,
    session_device_id: i64,
    session_protocol_session_id: i64,
    session_auth_session_id: Uuid,
    session_row_kind: &'a str,
    session_due_shard: i8,
    session_event_id: Uuid,
    first_tenant_id: Uuid,
    first_app_id: i64,
    first_user_id: i64,
    first_device_id: i64,
    first_protocol_session_id: i64,
    first_auth_session_id: Uuid,
    first_row_kind: &'a str,
    first_event_id: Uuid,
    first_event_kind: &'a str,
    first_payload_reason: &'a str,
    first_status: &'a str,
    first_retry_count: i32,
    first_next_attempt_at: DateTime<Utc>,
    first_created_at: DateTime<Utc>,
    first_due_shard: i8,
    first_due_at: DateTime<Utc>,
    second_tenant_id: Uuid,
    second_app_id: i64,
    second_user_id: i64,
    second_device_id: i64,
    second_protocol_session_id: i64,
    second_auth_session_id: Uuid,
    second_row_kind: &'a str,
    second_event_id: Uuid,
    second_event_kind: &'a str,
    second_payload_reason: &'a str,
    second_status: &'a str,
    second_retry_count: i32,
    second_next_attempt_at: DateTime<Utc>,
    second_created_at: DateTime<Utc>,
    second_due_shard: i8,
    second_due_at: DateTime<Utc>,
}

/// Failure transitions have more than Scylla's tuple serialization limit.
/// Keep the binding order coupled to the guarded CAS statement below.
#[derive(SerializeRow)]
#[scylla(crate = scylla, flavor = "enforce_order", skip_name_checks)]
struct MarkDeliveryFailedValues<'a> {
    status: &'a str,
    retry_count: i32,
    next_attempt_at: DateTime<Utc>,
    last_error: String,
    due_at: DateTime<Utc>,
    tenant_id: Uuid,
    app_id: i64,
    user_id: i64,
    device_id: i64,
    protocol_session_id: i64,
    auth_session_id: Uuid,
    row_kind: &'a str,
    due_shard: i8,
    event_id: Uuid,
    expected_status: &'a str,
    lease_owner: &'a str,
    lease_token: Uuid,
}

/// Scylla-backed durable authorization-session event delivery.
pub struct ScyllaAuthSessionOutboxRepository {
    session: Arc<Session>,
}

impl ScyllaAuthSessionOutboxRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        ensure_auth_session_aggregate_schema(self.session.as_ref()).await?;
        self.session
            .query_unpaged(
                "CREATE MATERIALIZED VIEW IF NOT EXISTS auth_session_aggregate_by_session AS \
                 SELECT * FROM auth_session_aggregate \
                 WHERE event_id IS NOT NULL AND tenant_id IS NOT NULL AND app_id IS NOT NULL \
                 AND user_id IS NOT NULL AND device_id IS NOT NULL AND protocol_session_id IS NOT NULL \
                 AND auth_session_id IS NOT NULL AND row_kind IS NOT NULL AND due_shard IS NOT NULL AND event_id IS NOT NULL \
                 PRIMARY KEY ((app_id, auth_session_id), row_kind, due_shard, event_id, tenant_id, user_id, device_id, protocol_session_id)",
                &[],
            )
            .await?;
        Ok(())
    }

    fn due_shard(event_id: Uuid) -> i8 {
        (event_id.as_bytes()[0] & (DUE_SHARD_COUNT as u8 - 1)) as i8
    }

    fn bounded(value: &str, max: usize) -> String {
        value.chars().take(max).collect()
    }

    fn event_kind_row(kind: AuthSessionOutboxEventKind) -> &'static str {
        kind.as_str()
    }

    fn event_from_row(row: EventRow) -> Result<AuthSessionOutboxEntity, RepositoryError> {
        let event_id = row.event_id.ok_or_else(|| {
            RepositoryError::Query("outbox locator returned a non-event aggregate row".into())
        })?;
        let event_kind = row
            .event_kind
            .ok_or_else(|| RepositoryError::Query("outbox event is missing event_kind".into()))?;
        let payload_reason = row.payload_reason.ok_or_else(|| {
            RepositoryError::Query("outbox event is missing payload_reason".into())
        })?;
        let status = row
            .status
            .ok_or_else(|| RepositoryError::Query("outbox event is missing status".into()))?;
        let retry_count =
            u32::try_from(row.retry_count.ok_or_else(|| {
                RepositoryError::Query("outbox event is missing retry_count".into())
            })?)
            .map_err(|_| RepositoryError::Serialization("negative outbox retry count".into()))?;
        let next_attempt_at = row.next_attempt_at.ok_or_else(|| {
            RepositoryError::Query("outbox event is missing next_attempt_at".into())
        })?;
        let created_at = row
            .event_created_at
            .ok_or_else(|| RepositoryError::Query("outbox event is missing created_at".into()))?;
        let kind = AuthSessionOutboxEventKind::parse(&event_kind)?;
        let status = AuthSessionOutboxStatus::parse(&status)?;
        Ok(AuthSessionOutboxEntity {
            event_id,
            tenant_id: row.tenant_id,
            app_id: row.app_id,
            user_id: row.user_id,
            device_id: row.device_id,
            protocol_session_id: row.protocol_session_id,
            auth_session_id: row.auth_session_id,
            event_kind: kind,
            payload: AuthSessionOutboxPayload::for_event(kind, &payload_reason),
            status,
            retry_count,
            next_attempt_at,
            lease_owner: row.lease_owner,
            lease_token: row.lease_token,
            lease_expires_at: row.lease_expires_at,
            last_error: row.last_error,
            created_at,
            delivered_at: row.delivered_at,
        })
    }

    async fn rows(
        &self,
        result: scylla::response::query_result::QueryResult,
    ) -> Result<Vec<EventRow>, RepositoryError> {
        result
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .rows::<EventRow>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| RepositoryError::Query(error.to_string()))
    }

    async fn lookup_event(
        &self,
        app_id: i64,
        event_id: Uuid,
    ) -> Result<Option<AuthSessionOutboxEntity>, RepositoryError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT event_id, tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id, event_kind, payload_reason, status, retry_count, next_attempt_at, lease_owner, lease_token, lease_expires_at, last_error, event_created_at, delivered_at, due_shard, due_at \
                 FROM auth_session_aggregate_by_event WHERE app_id = ? AND event_id = ?",
                (app_id, event_id),
            )
            .await?;
        self.rows(result)
            .await?
            .into_iter()
            .filter(|row| row.event_kind.is_some())
            .next()
            .map(Self::event_from_row)
            .transpose()
    }

    async fn apply_lwt(
        &self,
        query: &str,
        values: impl scylla::serialize::row::SerializeRow,
    ) -> Result<bool, RepositoryError> {
        let result = self.session.query_unpaged(query, values).await?;
        let rows = result
            .into_rows_result()
            .map_err(|error| RepositoryError::Query(error.to_string()))?;
        let row = rows
            .maybe_first_row::<scylla::value::Row>()
            .map_err(|error| RepositoryError::Query(error.to_string()))?
            .ok_or_else(|| RepositoryError::Query("Scylla LWT returned no row".into()))?;
        match row.columns.first() {
            Some(Some(scylla::value::CqlValue::Boolean(applied))) => Ok(*applied),
            _ => Err(RepositoryError::Query(
                "Scylla LWT result did not contain [applied]".into(),
            )),
        }
    }

    async fn transition(
        &self,
        event: &AuthSessionOutboxEntity,
        query: &str,
        values: impl scylla::serialize::row::SerializeRow,
    ) -> Result<(), RepositoryError> {
        if self.apply_lwt(query, values).await? {
            Ok(())
        } else {
            Err(RepositoryError::Query(format!(
                "outbox event {} has a stale lease or state",
                event.event_id
            )))
        }
    }
}

#[async_trait]
impl AuthSessionOutboxRepository for ScyllaAuthSessionOutboxRepository {
    async fn revoke_current_session_with_outbox(
        &self,
        scope: &AuthSessionScope,
        reason: &str,
    ) -> Result<bool, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        self.init_schema().await?;
        let reason = Self::bounded(reason, MAX_REASON_LENGTH);
        if reason.is_empty() {
            return Err(RepositoryError::Validation(
                "logout reason must not be empty".into(),
            ));
        }
        let now = Utc::now();
        let first_id = Uuid::new_v4();
        let second_id = Uuid::new_v4();
        let first_kind = AuthSessionOutboxEventKind::DeviceLogout;
        let second_kind = AuthSessionOutboxEventKind::AuthorizationSessionRevoked;
        let query = "BEGIN UNLOGGED BATCH \
            UPDATE auth_session_aggregate SET revoked_at = ?, active = false \
              WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND device_id = ? AND protocol_session_id = ? AND auth_session_id = ? AND row_kind = ? AND due_shard = ? AND event_id = ? IF active = true; \
            INSERT INTO auth_session_aggregate (tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id, row_kind, event_id, event_kind, payload_reason, status, retry_count, next_attempt_at, event_created_at, due_shard, due_at) \
              VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS; \
            INSERT INTO auth_session_aggregate (tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id, row_kind, event_id, event_kind, payload_reason, status, retry_count, next_attempt_at, event_created_at, due_shard, due_at) \
              VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS; \
            APPLY BATCH";
        self.apply_lwt(
            query,
            RevokeWithOutboxValues {
                revoked_at: now,
                session_tenant_id: scope.tenant_id,
                session_app_id: scope.app_id,
                session_user_id: scope.user_id,
                session_device_id: scope.device_id,
                session_protocol_session_id: scope.protocol_session_id,
                session_auth_session_id: scope.auth_session_id,
                session_row_kind: SESSION_ROW_KIND,
                session_due_shard: 0,
                session_event_id: SESSION_EVENT_ID,
                first_tenant_id: scope.tenant_id,
                first_app_id: scope.app_id,
                first_user_id: scope.user_id,
                first_device_id: scope.device_id,
                first_protocol_session_id: scope.protocol_session_id,
                first_auth_session_id: scope.auth_session_id,
                first_row_kind: Self::event_kind_row(first_kind),
                first_event_id: first_id,
                first_event_kind: first_kind.as_str(),
                first_payload_reason: reason.as_str(),
                first_status: AuthSessionOutboxStatus::Pending.as_str(),
                first_retry_count: 0,
                first_next_attempt_at: now,
                first_created_at: now,
                first_due_shard: Self::due_shard(first_id),
                first_due_at: now,
                second_tenant_id: scope.tenant_id,
                second_app_id: scope.app_id,
                second_user_id: scope.user_id,
                second_device_id: scope.device_id,
                second_protocol_session_id: scope.protocol_session_id,
                second_auth_session_id: scope.auth_session_id,
                second_row_kind: Self::event_kind_row(second_kind),
                second_event_id: second_id,
                second_event_kind: second_kind.as_str(),
                second_payload_reason: reason.as_str(),
                second_status: AuthSessionOutboxStatus::Pending.as_str(),
                second_retry_count: 0,
                second_next_attempt_at: now,
                second_created_at: now,
                second_due_shard: Self::due_shard(second_id),
                second_due_at: now,
            },
        )
        .await
    }

    async fn list_by_authorization_session(
        &self,
        app_id: i64,
        auth_session_id: Uuid,
    ) -> Result<Vec<AuthSessionOutboxEntity>, RepositoryError> {
        self.init_schema().await?;
        let result = self
            .session
            .query_unpaged(
                "SELECT event_id, tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id, event_kind, payload_reason, status, retry_count, next_attempt_at, lease_owner, lease_token, lease_expires_at, last_error, event_created_at, delivered_at, due_shard, due_at \
                 FROM auth_session_aggregate_by_session WHERE app_id = ? AND auth_session_id = ?",
                (app_id, auth_session_id),
            )
            .await?;
        let mut events = self
            .rows(result)
            .await?
            .into_iter()
            .filter(|row| row.event_kind.is_some())
            .map(Self::event_from_row)
            .collect::<Result<Vec<_>, _>>()?;
        events.sort_by_key(|event| event.event_kind);
        Ok(events)
    }

    async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<AuthSessionOutboxEntity>, RepositoryError> {
        if lease_owner.trim().is_empty() || limit == 0 {
            return Err(RepositoryError::Validation(
                "lease owner and limit are required".into(),
            ));
        }
        self.init_schema().await?;
        let lease_expires_at = now
            + chrono::Duration::from_std(lease_duration)
                .map_err(|error| RepositoryError::Validation(error.to_string()))?;
        let mut candidates = Vec::new();
        for shard in 0..DUE_SHARD_COUNT {
            let result = self
                .session
                .query_unpaged(
                    "SELECT event_id, tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id, event_kind, payload_reason, status, retry_count, next_attempt_at, lease_owner, lease_token, lease_expires_at, last_error, event_created_at, delivered_at, due_shard, due_at \
                     FROM auth_session_aggregate_due WHERE due_shard = ? AND due_at <= ? LIMIT ?",
                    (shard, now, limit as i32),
                )
                .await?;
            candidates.extend(
                self.rows(result)
                    .await?
                    .into_iter()
                    .filter(|row| row.event_kind.is_some()),
            );
            if candidates.len() >= limit {
                break;
            }
        }
        let mut claimed = Vec::new();
        for row in candidates {
            if claimed.len() >= limit {
                break;
            }
            let event = Self::event_from_row(row)?;
            if event.status == AuthSessionOutboxStatus::Delivered {
                continue;
            }
            let due_at = match event.status {
                AuthSessionOutboxStatus::Pending => event.next_attempt_at,
                AuthSessionOutboxStatus::Leased => {
                    event.lease_expires_at.unwrap_or(event.next_attempt_at)
                }
                AuthSessionOutboxStatus::Delivered => continue,
            };
            if due_at > now {
                continue;
            }
            let lease_token = Uuid::new_v4();
            let applied = self
                .apply_lwt(
                    "UPDATE auth_session_aggregate SET status = ?, lease_owner = ?, lease_token = ?, lease_expires_at = ?, last_error = null, due_at = ? \
                     WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND device_id = ? AND protocol_session_id = ? AND auth_session_id = ? AND row_kind = ? AND due_shard = ? AND event_id = ? \
                     IF status = ? AND due_at = ?",
                    (
                        AuthSessionOutboxStatus::Leased.as_str(),
                        lease_owner,
                        lease_token,
                        lease_expires_at,
                        lease_expires_at,
                        event.tenant_id,
                        event.app_id,
                        event.user_id,
                        event.device_id,
                        event.protocol_session_id,
                        event.auth_session_id,
                        Self::event_kind_row(event.event_kind),
                        Self::due_shard(event.event_id),
                        event.event_id,
                        event.status.as_str(),
                        due_at,
                    ),
                )
                .await?;
            if applied {
                let mut event = event;
                event.status = AuthSessionOutboxStatus::Leased;
                event.lease_owner = Some(lease_owner.to_owned());
                event.lease_token = Some(lease_token);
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
        self.transition(
            &event,
            "UPDATE auth_session_aggregate SET status = ?, retry_count = ?, next_attempt_at = ?, lease_owner = null, lease_token = null, lease_expires_at = null, last_error = ?, due_at = ? \
             WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND device_id = ? AND protocol_session_id = ? AND auth_session_id = ? AND row_kind = ? AND due_shard = ? AND event_id = ? \
             IF status = ? AND lease_owner = ? AND lease_token = ?",
            MarkDeliveryFailedValues {
                status: AuthSessionOutboxStatus::Pending.as_str(),
                retry_count: event.retry_count.saturating_add(1) as i32,
                next_attempt_at,
                last_error: Self::bounded(error, MAX_ERROR_LENGTH),
                due_at: next_attempt_at,
                tenant_id: event.tenant_id,
                app_id: event.app_id,
                user_id: event.user_id,
                device_id: event.device_id,
                protocol_session_id: event.protocol_session_id,
                auth_session_id: event.auth_session_id,
                row_kind: Self::event_kind_row(event.event_kind),
                due_shard: Self::due_shard(event.event_id),
                event_id: event.event_id,
                expected_status: AuthSessionOutboxStatus::Leased.as_str(),
                lease_owner,
                lease_token: token,
            },
        )
        .await
    }

    async fn mark_delivered(
        &self,
        app_id: i64,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
    ) -> Result<(), RepositoryError> {
        self.init_schema().await?;
        let event = self.lookup_event(app_id, event_id).await?.ok_or_else(|| {
            RepositoryError::NotFound(format!("outbox event {event_id} not found"))
        })?;
        let token = lease_token
            .parse::<Uuid>()
            .map_err(|error| RepositoryError::Validation(error.to_string()))?;
        self.transition(
            &event,
            "UPDATE auth_session_aggregate SET status = ?, lease_owner = null, lease_token = null, lease_expires_at = null, delivered_at = ?, due_at = null \
             WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND device_id = ? AND protocol_session_id = ? AND auth_session_id = ? AND row_kind = ? AND due_shard = ? AND event_id = ? \
             IF status = ? AND lease_owner = ? AND lease_token = ?",
            (
                AuthSessionOutboxStatus::Delivered.as_str(),
                Utc::now(),
                event.tenant_id,
                event.app_id,
                event.user_id,
                event.device_id,
                event.protocol_session_id,
                event.auth_session_id,
                Self::event_kind_row(event.event_kind),
                Self::due_shard(event.event_id),
                event.event_id,
                AuthSessionOutboxStatus::Leased.as_str(),
                lease_owner,
                token,
            ),
        )
        .await
    }
}
