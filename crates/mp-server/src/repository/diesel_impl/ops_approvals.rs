//! Reads paginated approval history using the operations read-only role.

use chrono::{DateTime, Utc};
use diesel::{
    prelude::*,
    sql_types::{BigInt, Nullable, Text, Timestamptz, Uuid as SqlUuid},
};
use serde::Serialize;
use uuid::Uuid;

use crate::{
    pagination::{CreatedAtOnly, PageParams, SortDir},
    repository::RepositoryError,
};

use super::{SystemScope, TenantTx};

/// Public fields for the approval directory and polling clients.
#[derive(QueryableByName, Serialize)]
pub(crate) struct ApprovalRow {
    #[diesel(sql_type = SqlUuid)]
    approval_id: Uuid,
    #[diesel(sql_type = Text)]
    action: String,
    #[diesel(sql_type = Text)]
    resource_ref: String,
    #[diesel(sql_type = BigInt)]
    requested_by: i64,
    #[diesel(sql_type = Nullable<Text>)]
    reason: Option<String>,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
    #[diesel(sql_type = Timestamptz)]
    expires_at: DateTime<Utc>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    executed_at: Option<DateTime<Utc>>,
}

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    total: i64,
}

/// Reads both the page and its count under the same verified selection.
pub(crate) fn list(
    conn: &mut PgConnection,
    scope: Option<Uuid>,
    params: PageParams<CreatedAtOnly>,
) -> Result<(Vec<ApprovalRow>, i64), RepositoryError> {
    let direction = match params.sort.dir {
        SortDir::Asc => "ASC",
        SortDir::Desc => "DESC",
    };
    TenantTx::run_system(conn, SystemScope::OpsReadonly, |conn| {
        let count = diesel::sql_query(
            "SELECT count(*) AS total FROM mp_audit.approval
             WHERE ($1 IS NULL OR tenant_id = $1)",
        )
        .bind::<Nullable<SqlUuid>, _>(scope)
        .get_result::<Count>(conn)?;
        let rows = diesel::sql_query(format!(
            "SELECT id AS approval_id, action, resource_ref, requested_by, state,
                    created_at, expires_at, executed_at,
                    CASE WHEN jsonb_typeof(payload -> 'reason') = 'string'
                         THEN payload ->> 'reason' END AS reason
             FROM mp_audit.approval WHERE ($1 IS NULL OR tenant_id = $1)
             ORDER BY created_at {direction}, id {direction} LIMIT $2 OFFSET $3",
        ))
        .bind::<Nullable<SqlUuid>, _>(scope)
        .bind::<BigInt, _>(i64::from(params.page_size))
        .bind::<BigInt, _>(params.offset() as i64)
        .load(conn)?;
        Ok((rows, count.total))
    })
}
