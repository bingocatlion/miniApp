//! PostgreSQL synchronization state for message envelope v2.

use diesel::sql_types::{Array, BigInt, Binary, Bool, Integer, Nullable, Text, Uuid};
use diesel::Connection;
use diesel::{PgConnection, QueryableByName, RunQueryDsl};
use im_protocol::protocol::{uk_update, ConversationKind, StateEntry, UkUpdate};
use prost::Message;

use super::EnvelopeStorageError;
use crate::protocol::auth_scope::AuthSessionScope;
use crate::tenancy;
use crate::updates::config::UpdatesConfig;
use crate::updates::types::UpdatePartitionKey;

mod retraction;

const DEFAULT_SEQ_PAGE_SIZE: i32 = 500;
const MAX_SEQ_PAGE_SIZE: i32 = 1000;
const MAX_PTS_PAGE_SIZE: i32 = 1000;

/// The next account PTS page or the head at which a fresh snapshot is required.
#[derive(Debug, PartialEq)]
pub enum AccountPtsDifference {
    Page {
        updates: Vec<UkUpdate>,
        covered_pts: i64,
        head_pts: i64,
        has_more: bool,
    },
    TooLong {
        head_pts: i64,
    },
}

/// Reads a bounded page of persistent account updates for a verified authorization.
pub fn read_account_pts(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    after_pts: i64,
    limit: Option<i32>,
    config: &UpdatesConfig,
) -> Result<AccountPtsDifference, EnvelopeStorageError> {
    if after_pts < 0 {
        return Err(EnvelopeStorageError::Validation(
            "PERSISTENT_TIMESTAMP_INVALID".into(),
        ));
    }
    let limit = account_pts_page_size(limit, config)?;
    with_envelope_scope(conn, scope, |tx| {
        read_account_pts_in_scope(tx, scope, after_pts, limit, config)
    })
}

/// Resolves the configured default and the maximum PTS page size.
pub(super) fn account_pts_page_size(
    limit: Option<i32>,
    config: &UpdatesConfig,
) -> Result<i32, EnvelopeStorageError> {
    Ok(match limit.unwrap_or(0) {
        0 => config.get_difference_page_size.clamp(1, MAX_PTS_PAGE_SIZE),
        value if value < 0 => return Err(EnvelopeStorageError::Validation("LIMIT_INVALID".into())),
        value => value.min(MAX_PTS_PAGE_SIZE),
    })
}

/// Reads a validated PTS page in an existing envelope scope.
pub(super) fn read_account_pts_in_scope(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    after_pts: i64,
    limit: i32,
    config: &UpdatesConfig,
) -> Result<AccountPtsDifference, EnvelopeStorageError> {
    let max_gap = config.max_pts_gap.max(0);
    let partition_key = UpdatePartitionKey::User {
        app_id: scope.app_id,
        user_id: scope.user_id,
    }
    .to_db_key();
    tracing::debug!(
        app_id = scope.app_id,
        after_pts,
        limit,
        "reading IM account PTS"
    );

    // The head and bounded rows share the same PostgreSQL statement snapshot.
    let rows = diesel::sql_query(
        "WITH position AS (
             SELECT coalesce((
                 SELECT counter_value FROM ab_im.pts_counters WHERE partition_key = $4
             ), 0) AS head_pts
         )
         SELECT p.head_pts, entry.pts, coalesce(entry.pts_count, 1) AS pts_count,
                coalesce(entry.message_data, ''::bytea) AS message_data
         FROM position p
         LEFT JOIN LATERAL (
             SELECT e.pts, e.pts_count, e.message_data
             FROM ab_im.pts_messages e
             WHERE e.tenant_id = $1 AND e.app_id = $2 AND e.user_id = $3
               AND e.partition_key = $4 AND e.pts > $5 AND e.pts <= p.head_pts
               AND p.head_pts <= $5::numeric + $6
             ORDER BY e.pts LIMIT $7
         ) AS entry ON true
         ORDER BY entry.pts",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<Text, _>(partition_key)
    .bind::<BigInt, _>(after_pts)
    .bind::<BigInt, _>(max_gap)
    .bind::<BigInt, _>(i64::from(limit) + 1)
    .load::<AccountPtsRow>(tx)?;
    let head_pts = rows
        .first()
        .map(|row| row.head_pts)
        .ok_or_else(|| EnvelopeStorageError::Internal("missing IM account PTS head".into()))?;
    if after_pts > head_pts {
        return Err(EnvelopeStorageError::Validation(
            "SYNC_POSITION_AHEAD".into(),
        ));
    }
    let needs_snapshot = || {
        tracing::debug!(
            app_id = scope.app_id,
            after_pts,
            head_pts,
            "IM account PTS needs a snapshot"
        );
        AccountPtsDifference::TooLong { head_pts }
    };
    if head_pts - after_pts > max_gap {
        return Ok(needs_snapshot());
    }

    let limit = limit as usize;
    let has_more = rows.len() > limit;
    let mut previous_end = None;
    for (pts, width) in rows
        .iter()
        .filter_map(|row| row.pts.map(|pts| (pts, i64::from(row.pts_count))))
    {
        if !(1..=pts).contains(&width) {
            return Ok(needs_snapshot());
        }
        let start = pts - width;
        let connected = match previous_end {
            Some(end) => start == end,
            None => start <= after_pts,
        };
        if !connected {
            return Ok(needs_snapshot());
        }
        previous_end = Some(pts);
    }
    if !has_more && previous_end.unwrap_or(after_pts) != head_pts {
        return Ok(needs_snapshot());
    }

    let mut updates = Vec::with_capacity(rows.len().min(limit));
    let mut covered_pts = after_pts;
    for row in rows.into_iter().take(limit) {
        if let Some(pts) = row.pts {
            let update = UkUpdate::decode(row.message_data.as_slice()).map_err(|error| {
                tracing::debug!(app_id = scope.app_id, pts, %error, "invalid IM account PTS payload");
                EnvelopeStorageError::Internal("invalid IM account PTS payload".into())
            })?;
            updates.push(update);
            covered_pts = pts;
        }
    }
    if !group_updates_are_visible(tx, scope, &updates)? {
        // A difference page must cover consecutive account PTS. Rebuild without exposing a removed group's message.
        return Ok(needs_snapshot());
    }
    retraction::redact_retained_updates(tx, scope, &mut updates)?;
    tracing::debug!(
        app_id = scope.app_id,
        head_pts,
        covered_pts,
        has_more,
        updates = updates.len(),
        "read IM account PTS"
    );
    Ok(AccountPtsDifference::Page {
        updates,
        covered_pts,
        head_pts,
        has_more,
    })
}

/// Rechecks the current membership and original message ranges for all canonical group updates in a page.
fn group_updates_are_visible(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    updates: &[UkUpdate],
) -> Result<bool, EnvelopeStorageError> {
    let mut groups = Vec::new();
    let mut sequences = Vec::new();
    for update in updates {
        let Some(uk_update::Kind::UpdateMessage(update)) = update.kind.as_ref() else {
            continue;
        };
        let Some(message) = update.message.as_ref() else {
            continue;
        };
        let Some(conversation) = message
            .envelope
            .as_ref()
            .and_then(|envelope| envelope.conversation.as_ref())
        else {
            continue;
        };
        if conversation.kind == ConversationKind::Chat as i32 {
            let Some(key) = message.key.as_ref() else {
                return Ok(false);
            };
            groups.push(conversation.id);
            sequences.push(key.conv_seq);
        }
    }
    if groups.is_empty() {
        return Ok(true);
    }
    let result = diesel::sql_query(include_str!("sync/group_updates_visible.sql"))
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<Array<BigInt>, _>(groups)
        .bind::<Array<BigInt>, _>(sequences)
        .get_result::<VisibleGroupUpdates>(tx)?;
    Ok(result.visible)
}

#[derive(QueryableByName)]
struct VisibleGroupUpdates {
    #[diesel(sql_type = Bool)]
    visible: bool,
}

#[derive(QueryableByName)]
struct AccountPtsRow {
    #[diesel(sql_type = BigInt)]
    head_pts: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    pts: Option<i64>,
    #[diesel(sql_type = Integer)]
    pts_count: i32,
    #[diesel(sql_type = Binary)]
    message_data: Vec<u8>,
}

/// The account's next state page or the head at which a new snapshot is required.
pub enum AccountStateDifference {
    Page {
        entries: Vec<StateEntry>,
        covered_seq: i64,
        head_seq: i64,
        has_more: bool,
    },
    TooLong {
        head_seq: i64,
    },
}

/// Reads account-scoped state changes through one captured sequence head.
pub fn read_account_state(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    after_seq: i64,
    limit: Option<i32>,
) -> Result<AccountStateDifference, EnvelopeStorageError> {
    if after_seq < 0 {
        return Err(EnvelopeStorageError::Validation(
            "PERSISTENT_TIMESTAMP_INVALID".into(),
        ));
    }
    let limit = account_state_page_size(limit)?;
    with_envelope_scope(conn, scope, |tx| {
        read_account_state_in_scope(tx, scope, after_seq, limit)
    })
}

/// Resolves the default and the maximum account state page size.
pub(super) fn account_state_page_size(limit: Option<i32>) -> Result<i32, EnvelopeStorageError> {
    Ok(match limit.unwrap_or(0) {
        0 => DEFAULT_SEQ_PAGE_SIZE,
        value if value < 0 => return Err(EnvelopeStorageError::Validation("LIMIT_INVALID".into())),
        value => value.min(MAX_SEQ_PAGE_SIZE),
    })
}

/// Reads a validated account state page in an existing envelope scope.
pub(super) fn read_account_state_in_scope(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    after_seq: i64,
    limit: i32,
) -> Result<AccountStateDifference, EnvelopeStorageError> {
    tracing::debug!(
        app_id = scope.app_id,
        after_seq,
        limit,
        "reading IM account state"
    );

    // Read the floor, head and entries in one statement so pruning cannot split the snapshot.
    let rows = diesel::sql_query(
        "WITH positions AS (
             SELECT coalesce(c.seq, 0) AS head_seq, coalesce(c.seq_floor, 0) AS seq_floor
             FROM (VALUES (1)) AS anchor(n)
             LEFT JOIN ab_im.im_state_counters c
               ON c.tenant_id = $1 AND c.app_id = $2 AND c.user_id = $3
         )
         SELECT p.head_seq, p.seq_floor, entry.seq, coalesce(entry.entity_key, '') AS entity_key,
                coalesce(entry.removed, false) AS removed, entry.data, coalesce(entry.rev, 0) AS rev
         FROM positions p
         LEFT JOIN LATERAL (
             SELECT e.seq, e.entity_key, e.removed, e.data, e.rev
             FROM ab_im.im_state_entries e
             WHERE e.tenant_id = $1 AND e.app_id = $2 AND e.user_id = $3
               AND $4 >= p.seq_floor AND e.seq > $4 AND e.seq <= p.head_seq
             ORDER BY e.seq LIMIT $5
         ) AS entry ON true
         ORDER BY entry.seq",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<BigInt, _>(after_seq)
    .bind::<BigInt, _>(i64::from(limit) + 1)
    .load::<AccountStateRow>(tx)?;
    let positions = rows.first().ok_or_else(|| {
        EnvelopeStorageError::Internal("missing IM account state positions".into())
    })?;
    let head_seq = positions.head_seq;
    if after_seq > head_seq {
        return Err(EnvelopeStorageError::Validation(
            "SYNC_POSITION_AHEAD".into(),
        ));
    }
    if after_seq < positions.seq_floor {
        tracing::debug!(
            app_id = scope.app_id,
            after_seq,
            head_seq,
            "IM account state needs a snapshot"
        );
        return Ok(AccountStateDifference::TooLong { head_seq });
    }

    let has_more = rows.len() > limit as usize;
    let entries: Vec<_> = rows
        .into_iter()
        .take(limit as usize)
        .filter_map(|row| {
            row.seq.map(|seq| StateEntry {
                seq,
                entity_key: row.entity_key,
                removed: row.removed,
                data: row.data,
                rev: row.rev,
            })
        })
        .collect();
    let covered_seq = if has_more {
        entries.last().map_or(head_seq, |entry| entry.seq)
    } else {
        head_seq
    };
    tracing::debug!(
        app_id = scope.app_id,
        head_seq,
        covered_seq,
        has_more,
        entries = entries.len(),
        "read IM account state"
    );
    Ok(AccountStateDifference::Page {
        entries,
        covered_seq,
        head_seq,
        has_more,
    })
}

#[derive(QueryableByName)]
struct AccountStateRow {
    #[diesel(sql_type = BigInt)]
    head_seq: i64,
    #[diesel(sql_type = BigInt)]
    seq_floor: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    seq: Option<i64>,
    #[diesel(sql_type = Text)]
    entity_key: String,
    #[diesel(sql_type = Bool)]
    removed: bool,
    #[diesel(sql_type = Nullable<Binary>)]
    data: Option<Vec<u8>>,
    #[diesel(sql_type = BigInt)]
    rev: i64,
}

/// Durable positions and the first-sync outcome for a verified authorization.
#[derive(Debug, Eq, PartialEq)]
pub struct InitialSyncPositions {
    pub pts: i64,
    pub seq: i64,
    pub acked_qts: i64,
    pub established_baseline: bool,
}

/// Establishes the authorization baseline and reads its device and account positions.
pub fn begin_envelope_sync(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<InitialSyncPositions, EnvelopeStorageError> {
    with_envelope_scope(conn, scope, |tx| {
        let positions = read_sync_positions_in_scope(tx, scope)?;
        let established_baseline = match tx.transaction(|write| {
            let established = record_sync_baseline_in_scope(write, scope)?;
            if established {
                enqueue_device_ready(write, scope)?;
            }
            Ok::<_, EnvelopeStorageError>(established)
        }) {
            Ok(established) => established,
            Err(_) => {
                tracing::warn!(
                    app_id = scope.app_id,
                    "IM first sync baseline and DeviceReady write rolled back"
                );
                false
            }
        };
        tracing::debug!(
            app_id = scope.app_id,
            pts = positions.pts,
            seq = positions.seq,
            acked_qts = positions.acked_qts,
            established_baseline,
            "began IM envelope sync"
        );
        Ok(InitialSyncPositions {
            pts: positions.pts,
            seq: positions.seq,
            acked_qts: positions.acked_qts,
            established_baseline,
        })
    })
}

/// Enqueues a held DeviceReady job inside the transaction that established the baseline.
fn enqueue_device_ready(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<(), EnvelopeStorageError> {
    diesel::sql_query("SELECT ab_im.enqueue_device_ready($1, $2, $3, $4)")
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<BigInt, _>(scope.device_id)
        .bind::<Uuid, _>(scope.auth_session_id)
        .execute(tx)?;
    tracing::debug!(app_id = scope.app_id, "IM DeviceReady job enqueued");
    Ok(())
}

/// Releases the held job only once this authorization has received an enqueued first-sync response.
pub fn release_device_ready(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<(), EnvelopeStorageError> {
    with_envelope_scope(conn, scope, |tx| {
        diesel::sql_query("SELECT ab_im.release_device_ready($1, $2, $3, $4)")
            .bind::<BigInt, _>(scope.app_id)
            .bind::<BigInt, _>(scope.user_id)
            .bind::<BigInt, _>(scope.device_id)
            .bind::<Uuid, _>(scope.auth_session_id)
            .execute(tx)?;
        tracing::debug!(app_id = scope.app_id, "checked IM DeviceReady eligibility");
        Ok(())
    })
}

#[derive(QueryableByName)]
pub struct StoredSyncPositions {
    #[diesel(sql_type = BigInt)]
    pub pts: i64,
    #[diesel(sql_type = BigInt)]
    pub seq: i64,
    #[diesel(sql_type = BigInt)]
    pub acked_qts: i64,
}

/// Reads account and device positions without establishing a new sync session.
pub fn read_sync_positions_in_scope(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
) -> diesel::QueryResult<StoredSyncPositions> {
    let account_partition = UpdatePartitionKey::User {
        app_id: scope.app_id,
        user_id: scope.user_id,
    };
    diesel::sql_query(
        "SELECT coalesce((
             SELECT seq FROM ab_im.im_state_counters
             WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3
         ), 0) AS seq,
         coalesce((
             SELECT acked_qts FROM ab_im.im_device_qts
             WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND device_id = $4
         ), 0) AS acked_qts,
         coalesce((
             SELECT counter_value FROM ab_im.pts_counters WHERE partition_key = $5
         ), 0) AS pts",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<BigInt, _>(scope.device_id)
    .bind::<Text, _>(account_partition.to_db_key())
    .get_result(tx)
}

/// Reports whether the verified authorization has completed its first sync.
pub fn has_sync_baseline(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<bool, EnvelopeStorageError> {
    with_envelope_scope(conn, scope, |tx| has_sync_baseline_in_scope(tx, scope))
}

/// Creates the authorization's sync session on first authentication.
pub fn record_sync_authentication(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<(), EnvelopeStorageError> {
    with_envelope_scope(conn, scope, |tx| {
        let inserted = diesel::sql_query(
            "INSERT INTO ab_im.im_sync_sessions
                 (tenant_id, app_id, user_id, device_id, auth_session_id)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (tenant_id, app_id, user_id, device_id, auth_session_id) DO NOTHING",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<BigInt, _>(scope.device_id)
        .bind::<Uuid, _>(scope.auth_session_id)
        .execute(tx)?;
        tracing::debug!(
            app_id = scope.app_id,
            inserted = inserted == 1,
            "recorded IM sync authentication"
        );
        Ok(())
    })
}

/// Refreshes a verified authorization's activity when first selected as a main connection.
pub fn refresh_main_connection_activity(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<(), EnvelopeStorageError> {
    refresh_activity(conn, scope, false)
}

/// Refreshes an established authorization's activity at most once per hour.
pub fn refresh_sync_activity(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<(), EnvelopeStorageError> {
    refresh_activity(conn, scope, true)
}

/// Applies the same hourly write threshold to classification and successful sync reads.
fn refresh_activity(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    require_baseline: bool,
) -> Result<(), EnvelopeStorageError> {
    with_envelope_scope(conn, scope, |tx| {
        let changed = diesel::sql_query(
            "UPDATE ab_im.im_sync_sessions
             SET last_seen_at = now()
             WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND device_id = $4
               AND auth_session_id = $5 AND (NOT $6 OR first_state_at IS NOT NULL)
               AND last_seen_at < now() - interval '1 hour'",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<BigInt, _>(scope.device_id)
        .bind::<Uuid, _>(scope.auth_session_id)
        .bind::<Bool, _>(require_baseline)
        .execute(tx)?;
        tracing::debug!(
            app_id = scope.app_id,
            refreshed = changed != 0,
            "checked IM sync activity"
        );
        Ok(())
    })
}

/// The account, device and authorization UUID within a known tenant and app.
pub type SyncSessionKey = (i64, i64, uuid::Uuid);

/// Refreshes the stale online sessions in one tenant-scoped batch.
pub fn refresh_online_sync_activity(
    conn: &mut PgConnection,
    tenant_id: uuid::Uuid,
    app_id: i64,
    keys: &[SyncSessionKey],
) -> Result<(), EnvelopeStorageError> {
    use diesel::sql_types::Array;

    let mut users = Vec::with_capacity(keys.len());
    let mut devices = Vec::with_capacity(keys.len());
    let mut authorizations = Vec::with_capacity(keys.len());
    for &(user_id, device_id, auth_session_id) in keys {
        users.push(user_id);
        devices.push(device_id);
        authorizations.push(auth_session_id);
    }
    tenancy::run_for_app(conn, app_id, unbound_app, |tx, mapped_tenant| {
        if mapped_tenant != tenant_id {
            return Err(EnvelopeStorageError::Validation(
                "IM app scope mismatch".into(),
            ));
        }
        let refreshed = diesel::sql_query(
            "UPDATE ab_im.im_sync_sessions AS s SET last_seen_at = now()
             FROM unnest($3::bigint[], $4::bigint[], $5::uuid[]) AS k(user_id, device_id, auth_session_id)
             WHERE s.tenant_id = $1 AND s.app_id = $2
               AND s.user_id = k.user_id AND s.device_id = k.device_id
               AND s.auth_session_id = k.auth_session_id
               AND s.last_seen_at < now() - interval '1 day'",
        )
        .bind::<Uuid, _>(tenant_id)
        .bind::<BigInt, _>(app_id)
        .bind::<Array<BigInt>, _>(users)
        .bind::<Array<BigInt>, _>(devices)
        .bind::<Array<Uuid>, _>(authorizations)
        .execute(tx)?;
        tracing::debug!(
            app_id,
            candidates = keys.len(),
            refreshed,
            "checked online IM sync activity"
        );
        Ok(())
    })
}

/// Checks whether the authorization established a baseline inside its tenant scope.
pub fn has_sync_baseline_in_scope(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<bool, EnvelopeStorageError> {
    let baseline = diesel::sql_query(
        "SELECT EXISTS (
             SELECT 1 FROM ab_im.im_sync_sessions
             WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3 AND device_id = $4
               AND auth_session_id = $5 AND first_state_at IS NOT NULL
         ) AS ready",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<BigInt, _>(scope.device_id)
    .bind::<Uuid, _>(scope.auth_session_id)
    .get_result::<SyncBaseline>(tx)?;
    tracing::debug!(
        app_id = scope.app_id,
        ready = baseline.ready,
        "read IM sync baseline"
    );
    Ok(baseline.ready)
}

/// Records first sync and reports whether this call established the baseline.
pub fn record_sync_baseline(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<bool, EnvelopeStorageError> {
    with_envelope_scope(conn, scope, |tx| record_sync_baseline_in_scope(tx, scope))
}

/// Records the baseline once within an open tenant and application scope.
fn record_sync_baseline_in_scope(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
) -> Result<bool, EnvelopeStorageError> {
    let changed = diesel::sql_query(
        "INSERT INTO ab_im.im_sync_sessions AS session
             (tenant_id, app_id, user_id, device_id, auth_session_id, first_state_at)
         VALUES ($1, $2, $3, $4, $5, now())
         ON CONFLICT (tenant_id, app_id, user_id, device_id, auth_session_id) DO UPDATE
         SET first_state_at = greatest(session.created_at, excluded.first_state_at),
             last_seen_at = greatest(session.last_seen_at, excluded.last_seen_at)
         WHERE session.first_state_at IS NULL",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<BigInt, _>(scope.device_id)
    .bind::<Uuid, _>(scope.auth_session_id)
    .execute(tx)?;
    let established = changed == 1;
    tracing::debug!(
        app_id = scope.app_id,
        established,
        "recorded IM sync baseline"
    );
    Ok(established)
}

#[derive(QueryableByName)]
struct SyncBaseline {
    #[diesel(sql_type = Bool)]
    ready: bool,
}

/// Executes envelope storage queries within the verified tenant, app and authorization scope.
pub fn with_envelope_scope<T, E>(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    operation: impl FnOnce(&mut PgConnection) -> Result<T, E>,
) -> Result<T, E>
where
    E: From<EnvelopeStorageError> + From<diesel::result::Error>,
{
    scope.validate().map_err(EnvelopeStorageError::Validation)?;
    if scope.tenant_id.is_nil() {
        return Err(EnvelopeStorageError::Validation("tenant_id must not be nil".into()).into());
    }
    tenancy::run_for_app(
        conn,
        scope.app_id,
        |app_id| unbound_app(app_id).into(),
        |tx, tenant_id| {
            if tenant_id != scope.tenant_id {
                return Err(
                    EnvelopeStorageError::Validation("IM app scope mismatch".into()).into(),
                );
            }
            operation(tx)
        },
    )
}

/// Reports missing applications with the established repository reason.
fn unbound_app(app_id: i64) -> EnvelopeStorageError {
    EnvelopeStorageError::Validation(format!("app_id {app_id} is not bound to a tenant"))
}
