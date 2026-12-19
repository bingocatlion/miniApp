//! Tenant-scoped release history with independent cursors for releases and events.

use crate::pagination::{CursorCodec, CursorPosition};
use mp_contract::{
    DevReleasesListRequest, DevReleasesListResponse, DevReleasesListResponseEvents,
    DevReleasesListResponseReleases,
};

use super::*;

#[derive(QueryableByName)]
struct ReleaseRow {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    version_id: Uuid,
    #[diesel(sql_type = Text)]
    version_name: String,
    #[diesel(sql_type = BigInt)]
    version_code: i64,
    #[diesel(sql_type = Text)]
    slot: String,
    #[diesel(sql_type = Integer)]
    ratio: i32,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Nullable<Text>)]
    note: Option<String>,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
}

#[derive(QueryableByName)]
struct EventRow {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    release_id: Option<Uuid>,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Jsonb)]
    payload: Value,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
}

/// Lists release slots and events belonging to the authenticated developer's organization.
pub(crate) fn list_history(
    conn: &mut PgConnection,
    actor: &ReleaseActor,
    app_ref: &str,
    query: &DevReleasesListRequest,
    cursor: &CursorCodec,
) -> Result<DevReleasesListResponse, ReleaseError> {
    let limit = query.limit.unwrap_or(20);
    if !(1..=100).contains(&limit) {
        return Err(JsonApiError::invalid_fields(&[("limit", "out_of_range")]).into());
    }
    TenantTx::run_with(conn, actor.tenant, |conn| {
        let app = member_app(conn, actor, app_ref, false)?;
        let now = Utc::now().timestamp();
        let scope = cursor.scoped(&[
            b"release-history",
            actor.tenant.as_bytes(),
            app.id.as_bytes(),
            &actor.user.to_be_bytes(),
        ]);
        let release_cursor = scope.scoped(&[b"releases"]);
        let event_cursor = scope.scoped(&[b"events"]);
        let (created_at, id) =
            position::<Uuid>(&release_cursor, query.release_cursor.as_deref(), now)?;
        let mut releases = diesel::sql_query(
            "SELECT r.id,r.version_id,v.version_name,r.version_code,r.slot,r.ratio,r.state,r.note,r.created_at
               FROM mp_release.release r
               JOIN mp_miniapp.miniapp_version v ON v.tenant_id=r.tenant_id AND v.miniapp_id=r.miniapp_id AND v.id=r.version_id
              WHERE r.tenant_id=$1 AND r.miniapp_id=$2
                AND ($3 IS NULL OR (r.created_at,r.id)<($3,$4))
              ORDER BY r.created_at DESC,r.id DESC LIMIT $5",
        )
        .bind::<SqlUuid, _>(actor.tenant)
        .bind::<SqlUuid, _>(app.id)
        .bind::<Nullable<Timestamptz>, _>(created_at)
        .bind::<Nullable<SqlUuid>, _>(id)
        .bind::<BigInt, _>(limit + 1)
        .load::<ReleaseRow>(conn)?;
        let (created_at, id) = position::<i64>(&event_cursor, query.event_cursor.as_deref(), now)?;
        let mut events = diesel::sql_query(
            "SELECT id,release_id,kind,payload,created_at FROM mp_release.release_event
              WHERE tenant_id=$1 AND miniapp_id=$2 AND ($3 IS NULL OR (created_at,id)<($3,$4))
              ORDER BY created_at DESC,id DESC LIMIT $5",
        )
        .bind::<SqlUuid, _>(actor.tenant)
        .bind::<SqlUuid, _>(app.id)
        .bind::<Nullable<Timestamptz>, _>(created_at)
        .bind::<Nullable<BigInt>, _>(id)
        .bind::<BigInt, _>(limit + 1)
        .load::<EventRow>(conn)?;
        let next_release_cursor =
            continuation(&mut releases, limit as usize, &release_cursor, now, |row| {
                (row.created_at, row.id.to_string())
            });
        let next_event_cursor =
            continuation(&mut events, limit as usize, &event_cursor, now, |row| {
                (row.created_at, row.id.to_string())
            });
        Ok(DevReleasesListResponse {
            releases: releases
                .into_iter()
                .map(|row| DevReleasesListResponseReleases {
                    release_ref: PublicIdKind::Release.encode(row.id.as_u128()),
                    version_ref: PublicIdKind::Version.encode(row.version_id.as_u128()),
                    version_name: row.version_name,
                    version_code: row.version_code,
                    slot: row.slot,
                    ratio: i64::from(row.ratio),
                    state: row.state,
                    note: row.note,
                    created_at: row.created_at.to_rfc3339(),
                })
                .collect(),
            events: events
                .into_iter()
                .map(|row| DevReleasesListResponseEvents {
                    event_ref: row.id.to_string(),
                    release_ref: row
                        .release_id
                        .map(|id| PublicIdKind::Release.encode(id.as_u128())),
                    kind: row.kind,
                    payload: row.payload,
                    created_at: row.created_at.to_rfc3339(),
                })
                .collect(),
            next_release_cursor,
            next_event_cursor,
        })
    })
}

/// Decodes the exact two-column boundary used by the database.
fn position<I: std::str::FromStr>(
    codec: &CursorCodec,
    cursor: Option<&str>,
    now: i64,
) -> Result<(Option<DateTime<Utc>>, Option<I>), JsonApiError> {
    let Some(cursor) = cursor else {
        return Ok((None, None));
    };
    let position = codec.decode(cursor, now)?;
    let invalid = |_| JsonApiError::new(ErrorCode::CursorExpired);
    let timestamp = position.sort_key.parse().map_err(invalid)?;
    let id = position
        .id
        .parse()
        .map_err(|_| JsonApiError::new(ErrorCode::CursorExpired))?;
    Ok((Some(timestamp), Some(id)))
}

/// Uses a lookahead row to report only genuine continuations.
fn continuation<T>(
    rows: &mut Vec<T>,
    limit: usize,
    codec: &CursorCodec,
    now: i64,
    key: impl Fn(&T) -> (DateTime<Utc>, String),
) -> Option<String> {
    if rows.len() <= limit {
        return None;
    }
    rows.truncate(limit);
    let (created_at, id) = key(rows.last()?);
    Some(codec.encode(
        &CursorPosition {
            sort_key: created_at.to_rfc3339(),
            id,
        },
        now,
    ))
}
