//! Active consent receipts for the authenticated account.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Array, BigInt, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
};
use serde::Serialize;
use uuid::Uuid;

use crate::repository::RepositoryError;

/// Public receipt used by the in-app and host authorization views.
#[derive(QueryableByName, Serialize)]
pub(crate) struct AuthorizationReceipt {
    #[diesel(sql_type = SqlUuid)]
    pub(crate) id: Uuid,
    #[diesel(sql_type = Text)]
    app_id: String,
    #[diesel(sql_type = Text)]
    name: String,
    #[diesel(sql_type = Array<Text>)]
    scopes: Vec<String>,
    #[diesel(sql_type = Timestamptz)]
    pub(crate) granted_at: DateTime<Utc>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    last_used_at: Option<DateTime<Utc>>,
}

/// Reads one page of non-revoked receipts within the caller's verified tenant transaction.
pub(crate) fn list(
    conn: &mut PgConnection,
    tenant: Uuid,
    user: Uuid,
    app: Option<Uuid>,
    after: Option<(DateTime<Utc>, Uuid)>,
    limit: u32,
) -> Result<Vec<AuthorizationReceipt>, RepositoryError> {
    Ok(diesel::sql_query(
        "SELECT c.id, m.app_id, m.name, c.scopes, c.granted_at, c.last_used_at
         FROM mp_auth.consent c
         JOIN mp_miniapp.miniapp m ON m.tenant_id = c.tenant_id AND m.id = c.miniapp_id
         WHERE c.tenant_id = $1 AND c.user_id = $2 AND c.revoked_at IS NULL
           AND ($3 IS NULL OR c.miniapp_id = $3)
           AND ($4 IS NULL OR (c.granted_at, c.id) < ($4, $5))
         ORDER BY c.granted_at DESC, c.id DESC
         LIMIT $6",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(user)
    .bind::<Nullable<SqlUuid>, _>(app)
    .bind::<Nullable<Timestamptz>, _>(after.map(|(at, _)| at))
    .bind::<Nullable<SqlUuid>, _>(after.map(|(_, id)| id))
    .bind::<BigInt, _>(i64::from(limit) + 1)
    .load(conn)?)
}
