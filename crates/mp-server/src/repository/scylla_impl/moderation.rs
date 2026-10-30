//! ScyllaDB Report + ModerationKeyword repositories (native)

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use scylla::value::{CqlValue, Row};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use uuid::Uuid;

use crate::repository::chat_channel_entities::{
    validate_new_report, ModerationKeywordEntity, NewModerationKeywordEntity, NewReportEntity,
    ReportEntity, ReportFilter, ReportStatus, UpdateModerationKeywordEntity,
};
use crate::repository::chat_channel_traits::{ModerationKeywordRepository, ReportRepository};
use crate::repository::traits::{PagedResult, Pagination};
use crate::repository::RepositoryError;

// ============================================================================
// Row types
// ============================================================================

type ReportRow = (
    i64,                   // id
    String,                // tenant_id (uuid as text)
    i64,                   // app_id
    Option<i64>,           // reporter_user_id
    String,                // idempotency_key
    String,                // target_type
    Option<String>,        // target_id
    Option<String>,        // reason
    Option<String>,        // details (JSON)
    String,                // status
    Option<String>,        // reviewed_by
    Option<String>,        // review_reason
    Option<DateTime<Utc>>, // reviewed_at
    DateTime<Utc>,         // created_at
    DateTime<Utc>,         // updated_at
);

type ModerationKeywordRow = (
    i64,           // id
    String,        // tenant_id (uuid as text)
    String,        // keyword
    bool,          // enabled
    i64,           // version
    DateTime<Utc>, // created_at
    DateTime<Utc>, // updated_at
);

fn status_from_str(s: &str) -> Result<ReportStatus, RepositoryError> {
    match s {
        "open" => Ok(ReportStatus::Open),
        "resolved" => Ok(ReportStatus::Resolved),
        "rejected" => Ok(ReportStatus::Rejected),
        _ => Err(RepositoryError::Serialization(format!(
            "invalid report status: {}",
            s
        ))),
    }
}

fn report_row_to_entity(row: ReportRow) -> Result<ReportEntity, RepositoryError> {
    let tenant_id =
        Uuid::parse_str(&row.1).map_err(|e| RepositoryError::Serialization(e.to_string()))?;
    let details = row
        .8
        .as_deref()
        .map(|s| serde_json::from_str(s))
        .transpose()
        .map_err(|e| RepositoryError::Serialization(e.to_string()))?;
    Ok(ReportEntity {
        id: row.0,
        tenant_id,
        app_id: row.2,
        reporter_user_id: row.3,
        idempotency_key: row.4.clone(),
        target_type: row.5,
        target_id: row.6,
        reason: row.7.clone(),
        details,
        status: status_from_str(&row.9)?,
        reviewed_by: row.10,
        review_reason: row.11,
        reviewed_at: row.12,
        created_at: row.13,
        updated_at: row.14,
    })
}

fn keyword_row_to_entity(
    row: ModerationKeywordRow,
) -> Result<ModerationKeywordEntity, RepositoryError> {
    let tenant_id =
        Uuid::parse_str(&row.1).map_err(|e| RepositoryError::Serialization(e.to_string()))?;
    Ok(ModerationKeywordEntity {
        id: row.0,
        tenant_id,
        keyword: row.2,
        enabled: row.3,
        version: row.4,
        created_at: row.5,
        updated_at: row.6,
    })
}

fn report_id_from_idempotency_key(key: &str) -> Result<i64, RepositoryError> {
    i64::from_str_radix(&key[..15], 16).map_err(|error| {
        RepositoryError::Validation(format!("invalid report idempotency key: {error}"))
    })
}

/// Generate a process-local monotonic identifier for the legacy moderation-keyword
/// table. The table key remains scoped by tenant.
fn next_time_id() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};

    static LAST_TIME_ID: AtomicI64 = AtomicI64::new(0);

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as i64;
    let mut previous = LAST_TIME_ID.load(Ordering::Relaxed);

    loop {
        let next = now.max(previous.saturating_add(1));
        match LAST_TIME_ID.compare_exchange_weak(
            previous,
            next,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => return next,
            Err(actual) => previous = actual,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_row_preserves_reason_and_json_details() {
        let tenant_id = Uuid::new_v4();
        let row = (
            41,
            tenant_id.to_string(),
            42,
            Some(7),
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string(),
            "user".to_string(),
            Some("99".to_string()),
            Some("spam".to_string()),
            Some(r#"{"source":"messages.reportSpam"}"#.to_string()),
            "open".to_string(),
            None,
            None,
            None,
            Utc::now(),
            Utc::now(),
        );

        let report = report_row_to_entity(row).expect("report row should decode");
        assert_eq!(report.reason.as_deref(), Some("spam"));
        assert_eq!(report.app_id, 42);
    }

    #[test]
    fn moderation_keyword_time_identifier_is_positive() {
        assert!(next_time_id() > 0);
    }

    #[test]
    fn moderation_keyword_time_identifiers_are_strictly_increasing() {
        let ids = (0..128).map(|_| next_time_id()).collect::<Vec<_>>();

        assert!(
            ids.windows(2).all(|pair| pair[0] < pair[1]),
            "keyword identifiers must not collide during a rapid local create sequence"
        );
    }

    #[test]
    fn moderation_keyword_time_identifiers_are_unique_for_concurrent_creators() {
        use std::sync::{Arc, Barrier, Mutex};

        const CREATOR_COUNT: usize = 64;
        let barrier = Arc::new(Barrier::new(CREATOR_COUNT));
        let ids = Arc::new(Mutex::new(Vec::with_capacity(CREATOR_COUNT)));

        std::thread::scope(|scope| {
            for _ in 0..CREATOR_COUNT {
                let barrier = Arc::clone(&barrier);
                let ids = Arc::clone(&ids);
                scope.spawn(move || {
                    barrier.wait();
                    ids.lock().expect("collect identifier").push(next_time_id());
                });
            }
        });

        let mut ids = Arc::try_unwrap(ids)
            .expect("all creators release identifier collection")
            .into_inner()
            .expect("read identifier collection");
        ids.sort_unstable();
        assert!(
            ids.windows(2).all(|pair| pair[0] < pair[1]),
            "concurrent keyword creation must not reuse a clustering key"
        );
    }
}

// ============================================================================
// ScyllaReportRepository
// ============================================================================

#[derive(Clone)]
pub struct ScyllaReportRepository {
    session: Arc<Session>,
}

impl ScyllaReportRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS moderation_reports (\
                    tenant_id text,\
                    id bigint,\
                    app_id bigint,\
                    reporter_user_id bigint,\
                    idempotency_key text,\
                    target_type text,\
                    target_id text,\
                    reason text,\
                    details text,\
                    status text,\
                    reviewed_by text,\
                    review_reason text,\
                    reviewed_at timestamp,\
                    created_at timestamp,\
                    updated_at timestamp,\
                    PRIMARY KEY ((tenant_id), id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(())
    }

    async fn find_row(
        &self,
        tenant_id: Uuid,
        id: i64,
    ) -> Result<Option<ReportRow>, RepositoryError> {
        self.init_schema().await?;
        let tid = tenant_id.to_string();
        let result = self
            .session
            .query_unpaged(
                "SELECT id, tenant_id, app_id, reporter_user_id, idempotency_key, target_type, target_id, reason, details, \
                 status, reviewed_by, review_reason, reviewed_at, created_at, updated_at \
                 FROM moderation_reports WHERE tenant_id = ? AND id = ?",
                (&tid, id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let mut iter = rows
            .rows::<ReportRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        if let Some(row) = iter.next() {
            return Ok(Some(
                row.map_err(|e| RepositoryError::Query(e.to_string()))?,
            ));
        }
        Ok(None)
    }
}

#[async_trait]
impl ReportRepository for ScyllaReportRepository {
    async fn find_by_id(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        id: i64,
    ) -> Result<Option<ReportEntity>, RepositoryError> {
        let row = self.find_row(tenant_id, id).await?;
        row.map(report_row_to_entity)
            .transpose()
            .map(|report| report.filter(|report| report.app_id == app_id))
    }

    async fn create(&self, entity: NewReportEntity) -> Result<ReportEntity, RepositoryError> {
        self.create_or_get(entity).await.map(|(report, _)| report)
    }

    async fn create_or_get(
        &self,
        entity: NewReportEntity,
    ) -> Result<(ReportEntity, bool), RepositoryError> {
        validate_new_report(&entity)?;
        self.init_schema().await?;
        let id = report_id_from_idempotency_key(&entity.idempotency_key)?;
        let now = Utc::now();
        let tid = entity.tenant_id.to_string();
        let details_str = entity.details.as_ref().map(|v| v.to_string());
        let applied = parse_lwt_applied(
            self.session
            .query_unpaged(
                "INSERT INTO moderation_reports (tenant_id, id, app_id, reporter_user_id, idempotency_key, target_type, \
                 target_id, reason, details, status, reviewed_by, review_reason, reviewed_at, \
                 created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS",
                (
                    &tid,
                    id,
                    entity.app_id,
                    entity.reporter_user_id,
                    &entity.idempotency_key,
                    &entity.target_type,
                    &entity.target_id,
                    &entity.reason,
                    &details_str,
                    "open",
                    Option::<String>::None,
                    Option::<String>::None,
                    Option::<DateTime<Utc>>::None,
                    now,
                    now,
                ),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?,
        )?;

        let row = self.find_row(entity.tenant_id, id).await?.ok_or_else(|| {
            RepositoryError::Internal("report not found after insert".to_string())
        })?;
        let report = report_row_to_entity(row)?;
        if report.app_id != entity.app_id
            || report.reporter_user_id != entity.reporter_user_id
            || report.idempotency_key != entity.idempotency_key
        {
            return Err(RepositoryError::AlreadyExists(
                "report idempotency digest collided with an unrelated report".to_string(),
            ));
        }
        Ok((report, applied))
    }

    async fn search(
        &self,
        tenant_id: Uuid,
        filter: ReportFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<ReportEntity>, RepositoryError> {
        self.init_schema().await?;
        let tid = tenant_id.to_string();
        let result = self
            .session
            .query_unpaged(
                "SELECT id, tenant_id, app_id, reporter_user_id, idempotency_key, target_type, target_id, reason, details, \
                 status, reviewed_by, review_reason, reviewed_at, created_at, updated_at \
                 FROM moderation_reports WHERE tenant_id = ?",
                (&tid,),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows_result = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let mut all: Vec<ReportEntity> = rows_result
            .rows::<ReportRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
            .filter_map(|r| r.ok())
            .filter_map(|r| report_row_to_entity(r).ok())
            .collect();

        if let Some(status) = filter.status {
            let s = status.to_string();
            all.retain(|e| e.status.to_string() == s);
        }
        if let Some(app_id) = filter.app_id {
            all.retain(|entity| entity.app_id == app_id);
        }
        if let Some(reporter) = filter.reporter_user_id {
            all.retain(|e| e.reporter_user_id == Some(reporter));
        }
        if let Some(ref tt) = filter.target_type {
            let normalized = tt.trim().to_string();
            all.retain(|e| e.target_type == normalized);
        }

        all.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
        let total = all.len() as i64;
        let page = pagination.page.max(1);
        let page_size = pagination.page_size.max(1);
        let offset = ((page - 1) * page_size) as usize;
        let items = all
            .into_iter()
            .skip(offset)
            .take(page_size as usize)
            .collect();

        Ok(PagedResult {
            items,
            total,
            page,
            page_size,
        })
    }

    async fn update_status(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        id: i64,
        status: ReportStatus,
        reviewed_by: Option<String>,
        review_reason: Option<String>,
    ) -> Result<ReportEntity, RepositoryError> {
        self.init_schema().await?;
        let tid = tenant_id.to_string();
        let now = Utc::now();
        let existing = self
            .find_row(tenant_id, id)
            .await?
            .ok_or_else(|| RepositoryError::NotFound(format!("report {} not found", id)))?;
        if existing.2 != app_id {
            return Err(RepositoryError::NotFound(format!(
                "report {} not found",
                id
            )));
        }

        self.session
            .query_unpaged(
                "UPDATE moderation_reports SET status = ?, reviewed_by = ?, review_reason = ?, \
                 reviewed_at = ?, updated_at = ? WHERE tenant_id = ? AND id = ?",
                (
                    status.to_string(),
                    &reviewed_by,
                    &review_reason,
                    Some(now),
                    now,
                    &tid,
                    id,
                ),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let row = self
            .find_row(tenant_id, id)
            .await?
            .ok_or_else(|| RepositoryError::NotFound(format!("report {} not found", id)))?;
        report_row_to_entity(row)
    }
}

fn parse_lwt_applied(
    result: scylla::response::query_result::QueryResult,
) -> Result<bool, RepositoryError> {
    let rows = result
        .into_rows_result()
        .map_err(|error| RepositoryError::Query(error.to_string()))?;
    let row = rows
        .maybe_first_row::<Row>()
        .map_err(|error| RepositoryError::Query(error.to_string()))?
        .ok_or_else(|| RepositoryError::Query("Scylla LWT returned no row".to_string()))?;
    match row.columns.first() {
        Some(Some(CqlValue::Boolean(applied))) => Ok(*applied),
        _ => Err(RepositoryError::Query(
            "Scylla LWT result did not contain an [applied] boolean".to_string(),
        )),
    }
}

// ============================================================================
// ScyllaModerationKeywordRepository
// ============================================================================

#[derive(Clone)]
pub struct ScyllaModerationKeywordRepository {
    session: Arc<Session>,
}

impl ScyllaModerationKeywordRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS moderation_keywords (\
                    tenant_id text,\
                    id bigint,\
                    keyword text,\
                    enabled boolean,\
                    version bigint,\
                    created_at timestamp,\
                    updated_at timestamp,\
                    PRIMARY KEY ((tenant_id), id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(())
    }

    async fn list_rows(&self, tid: &str) -> Result<Vec<ModerationKeywordRow>, RepositoryError> {
        self.init_schema().await?;
        let result = self
            .session
            .query_unpaged(
                "SELECT id, tenant_id, keyword, enabled, version, created_at, updated_at \
                 FROM moderation_keywords WHERE tenant_id = ?",
                (tid,),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows_result = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows: Vec<ModerationKeywordRow> = rows_result
            .rows::<ModerationKeywordRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(rows)
    }
}

#[async_trait]
impl ModerationKeywordRepository for ScyllaModerationKeywordRepository {
    async fn list_by_tenant(
        &self,
        tenant_id: Uuid,
    ) -> Result<Vec<ModerationKeywordEntity>, RepositoryError> {
        let tid = tenant_id.to_string();
        let mut rows = self.list_rows(&tid).await?;
        rows.sort_by(|a, b| a.2.cmp(&b.2).then(a.0.cmp(&b.0)));
        rows.into_iter().map(keyword_row_to_entity).collect()
    }

    async fn create(
        &self,
        entity: NewModerationKeywordEntity,
    ) -> Result<ModerationKeywordEntity, RepositoryError> {
        let normalized = entity.keyword.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return Err(RepositoryError::Validation(
                "keyword cannot be empty".to_string(),
            ));
        }
        let tid = entity.tenant_id.to_string();
        let rows = self.list_rows(&tid).await?;
        if rows.iter().any(|r| r.2.eq_ignore_ascii_case(&normalized)) {
            return Err(RepositoryError::AlreadyExists(format!(
                "keyword '{}' already exists",
                normalized
            )));
        }

        let id = next_time_id();
        let now = Utc::now();
        self.session
            .query_unpaged(
                "INSERT INTO moderation_keywords (tenant_id, id, keyword, enabled, version, created_at, updated_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
                (&tid, id, normalized, true, 1i64, now, now),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        // read back
        let result = self
            .session
            .query_unpaged(
                "SELECT id, tenant_id, keyword, enabled, version, created_at, updated_at \
                 FROM moderation_keywords WHERE tenant_id = ? AND id = ?",
                (&tid, id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let rows_result = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let row = rows_result
            .rows::<ModerationKeywordRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
            .next()
            .ok_or_else(|| RepositoryError::Internal("keyword not found after insert".to_string()))?
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        keyword_row_to_entity(row)
    }

    async fn update(
        &self,
        tenant_id: Uuid,
        id: i64,
        update: UpdateModerationKeywordEntity,
    ) -> Result<ModerationKeywordEntity, RepositoryError> {
        let tid = tenant_id.to_string();
        let rows = self.list_rows(&tid).await?;
        let current = rows
            .iter()
            .find(|r| r.0 == id)
            .ok_or_else(|| RepositoryError::NotFound(format!("keyword {} not found", id)))?
            .clone();

        let new_keyword = if let Some(ref kw) = update.keyword {
            let normalized = kw.trim().to_ascii_lowercase();
            if normalized.is_empty() {
                return Err(RepositoryError::Validation(
                    "keyword cannot be empty".to_string(),
                ));
            }
            if rows
                .iter()
                .any(|r| r.0 != id && r.2.eq_ignore_ascii_case(&normalized))
            {
                return Err(RepositoryError::AlreadyExists(format!(
                    "keyword '{}' already exists",
                    normalized
                )));
            }
            normalized
        } else {
            current.2.clone()
        };

        if update.keyword.is_none() && update.enabled.is_none() {
            return keyword_row_to_entity(current);
        }

        let new_enabled = update.enabled.unwrap_or(current.3);
        let new_version = current.4.saturating_add(1);
        let now = Utc::now();

        self.session
            .query_unpaged(
                "UPDATE moderation_keywords SET keyword = ?, enabled = ?, version = ?, updated_at = ? \
                 WHERE tenant_id = ? AND id = ?",
                (new_keyword, new_enabled, new_version, now, &tid, id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let result = self
            .session
            .query_unpaged(
                "SELECT id, tenant_id, keyword, enabled, version, created_at, updated_at \
                 FROM moderation_keywords WHERE tenant_id = ? AND id = ?",
                (&tid, id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let rows_result = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        let row = rows_result
            .rows::<ModerationKeywordRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
            .next()
            .ok_or_else(|| RepositoryError::NotFound(format!("keyword {} not found", id)))?
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        keyword_row_to_entity(row)
    }

    async fn delete(&self, tenant_id: Uuid, id: i64) -> Result<(), RepositoryError> {
        let tid = tenant_id.to_string();
        let rows = self.list_rows(&tid).await?;
        if !rows.iter().any(|r| r.0 == id) {
            return Err(RepositoryError::NotFound(format!(
                "keyword {} not found",
                id
            )));
        }
        self.session
            .query_unpaged(
                "DELETE FROM moderation_keywords WHERE tenant_id = ? AND id = ?",
                (&tid, id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(())
    }
}
