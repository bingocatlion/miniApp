//! Application-scoped storage for the PostgreSQL compatibility host.

use diesel::pg::PgConnection;
use diesel::sql_types::{BigInt, Bool, Text, Uuid as SqlUuid};
use diesel::{QueryResult, RunQueryDsl};
use uuid::Uuid;

use super::DIALOG_UNREAD_MARKS_KEY;

#[derive(diesel::QueryableByName)]
struct MarkRow {
    #[diesel(sql_type = Text)]
    mark_key: String,
}

/// Changes a single mark inside the application's tenant transaction.
pub fn set_mark(
    conn: &mut PgConnection,
    tenant: Uuid,
    app_id: i64,
    user_id: i64,
    key: &str,
    unread: bool,
    read_legacy: bool,
) -> Result<(), diesel::result::Error> {
    if !unread && !read_legacy {
        diesel::sql_query(
            "DELETE FROM ab_im.dialog_unread_marks
             WHERE tenant_id = $1 AND app_id = $2 AND owner_user_id = $3 AND mark_key = $4",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<BigInt, _>(app_id)
        .bind::<BigInt, _>(user_id)
        .bind::<Text, _>(key)
        .execute(conn)?;
    } else {
        diesel::sql_query(
            "INSERT INTO ab_im.dialog_unread_marks (tenant_id, app_id, owner_user_id, mark_key, unread)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (tenant_id, app_id, owner_user_id, mark_key)
             DO UPDATE SET unread = EXCLUDED.unread",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<BigInt, _>(app_id)
        .bind::<BigInt, _>(user_id)
        .bind::<Text, _>(key)
        .bind::<Bool, _>(unread)
        .execute(conn)?;
    }
    Ok(())
}

/// Writes a canonical mark only when its persisted value changes. False also masks historical defaults.
pub(crate) fn set_mark_if_changed(
    tx: &mut PgConnection,
    tenant: Uuid,
    app_id: i64,
    user_id: i64,
    key: &str,
    unread: bool,
) -> QueryResult<bool> {
    diesel::sql_query(
        "INSERT INTO ab_im.dialog_unread_marks AS mark (tenant_id, app_id, owner_user_id, mark_key, unread)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (tenant_id, app_id, owner_user_id, mark_key) DO UPDATE
         SET unread = EXCLUDED.unread WHERE mark.unread IS DISTINCT FROM EXCLUDED.unread",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<BigInt, _>(app_id)
    .bind::<BigInt, _>(user_id)
    .bind::<Text, _>(key)
    .bind::<Bool, _>(unread)
    .execute(tx)
    .map(|changed| changed == 1)
}

/// Loads the scoped marks and applies current values over the default app's historical rows.
pub fn read_marks(
    conn: &mut PgConnection,
    tenant: Uuid,
    app_id: i64,
    user_id: i64,
    read_legacy: bool,
) -> Result<Vec<String>, diesel::result::Error> {
    let rows = diesel::sql_query(
        "WITH current_marks AS (
             SELECT mark_key, unread FROM ab_im.dialog_unread_marks
             WHERE tenant_id = $1 AND app_id = $2 AND owner_user_id = $3
         )
         SELECT mark_key FROM current_marks WHERE unread
         UNION
         SELECT legacy.rule_variant AS mark_key FROM ab_im.user_privacy_rules AS legacy
         WHERE $4 AND legacy.tenant_id = $1 AND legacy.app_id = $2
           AND legacy.owner_user_id = $3 AND legacy.privacy_key = $5
           AND NOT EXISTS (SELECT 1 FROM current_marks WHERE mark_key = legacy.rule_variant)",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<BigInt, _>(app_id)
    .bind::<BigInt, _>(user_id)
    .bind::<Bool, _>(read_legacy)
    .bind::<Text, _>(DIALOG_UNREAD_MARKS_KEY)
    .load::<MarkRow>(conn)?;
    Ok(rows.into_iter().map(|row| row.mark_key).collect())
}
