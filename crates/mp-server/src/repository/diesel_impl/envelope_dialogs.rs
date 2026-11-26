//! Read-only Wire2 snapshots of canonical private dialogs.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel::sql_types::{Array, BigInt, Binary, Bool, Integer, Nullable, Text, Timestamptz, Uuid};
use im_protocol::protocol::{
    ConversationKind, ConversationPolicy, ConversationRef, DialogItem, MessageEnvelope, MessageKey,
    MessagesGetDialogsRequest, MessagesGetDialogsResponse, MessagesGetPeerDialogsResponse,
    StoredMessage, SyncState,
};
use prost::Message;

use super::envelope_send::dm_conversation_id;
use super::envelope_sync::{read_sync_positions_in_scope, with_envelope_scope};
use crate::repository::{AuthSessionScope, RepositoryError};

#[derive(QueryableByName)]
struct DialogSnapshotRow {
    #[diesel(sql_type = Text)]
    conversation_id: String,
    #[diesel(sql_type = BigInt)]
    user_lo: i64,
    #[diesel(sql_type = BigInt)]
    user_hi: i64,
    #[diesel(sql_type = Timestamptz)]
    sort_key: DateTime<Utc>,
    #[diesel(sql_type = BigInt)]
    top_conv_seq: i64,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    top_date: Option<DateTime<Utc>>,
    #[diesel(sql_type = Nullable<Binary>)]
    top_envelope: Option<Vec<u8>>,
    #[diesel(sql_type = BigInt)]
    read_inbox_max_conv_seq: i64,
    #[diesel(sql_type = BigInt)]
    read_outbox_max_conv_seq: i64,
    #[diesel(sql_type = BigInt)]
    unread_count: i64,
    #[diesel(sql_type = BigInt)]
    unread_mentions_count: i64,
    #[diesel(sql_type = Nullable<Integer>)]
    pinned_order: Option<i32>,
}

impl DialogSnapshotRow {
    /// Converts one visible dialog and its current top envelope at full protocol width.
    fn into_item(self, owner_id: i64) -> Result<DialogItem, RepositoryError> {
        let top_date_ms = self.top_date.map_or(0, |date| date.timestamp_millis());
        let top_message = self
            .top_envelope
            .map(|data| {
                let envelope = MessageEnvelope::decode(data.as_slice())
                    .map_err(|error| RepositoryError::Serialization(error.to_string()))?;
                let out = envelope.sender_user_id == owner_id;
                Ok::<_, RepositoryError>(StoredMessage {
                    key: Some(MessageKey {
                        conv_seq: self.top_conv_seq,
                        author_user_id: envelope.sender_user_id,
                        random_id: envelope.random_id,
                    }),
                    date_ms: top_date_ms,
                    out,
                    mentioned: !out && envelope.mentioned_user_ids.contains(&owner_id),
                    envelope: Some(envelope),
                    ..Default::default()
                })
            })
            .transpose()?;
        Ok(DialogItem {
            conversation: Some(ConversationRef {
                kind: ConversationKind::Dm as i32,
                user_lo: self.user_lo,
                user_hi: self.user_hi,
                ..Default::default()
            }),
            policy: ConversationPolicy::Plain as i32,
            top_conv_seq: self.top_conv_seq,
            top_date_ms,
            top_message,
            read_inbox_max_conv_seq: self.read_inbox_max_conv_seq,
            read_outbox_max_conv_seq: self.read_outbox_max_conv_seq,
            unread_count: self.unread_count.min(i64::from(i32::MAX)) as i32,
            unread_mentions_count: self.unread_mentions_count.min(i64::from(i32::MAX)) as i32,
            pinned: self.pinned_order.is_some(),
            pinned_order: self.pinned_order.unwrap_or_default(),
            ..Default::default()
        })
    }
}

/// Reads positions first, then serves a keyset page from the same tenant snapshot.
pub(super) fn read_dialog_page(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    request: &MessagesGetDialogsRequest,
) -> Result<MessagesGetDialogsResponse, RepositoryError> {
    let folder_id = request.folder_id.unwrap_or_default();
    if request.limit < 0 || folder_id < 0 {
        return Err(invalid_page());
    }
    let limit = if request.limit == 0 {
        20
    } else {
        request.limit.min(100)
    };
    let cursor = if request.cursor.is_empty() {
        None
    } else {
        Some(decode_cursor(&request.cursor, scope.user_id).ok_or_else(invalid_page)?)
    };
    let (state, mut rows) = read_dialog_snapshot(conn, scope, |tx| {
        if folder_id != 0 {
            return Ok(Vec::new());
        }
        load_dialog_rows(
            tx,
            scope,
            request.exclude_pinned.unwrap_or(false),
            cursor.as_ref(),
            i64::from(limit) + 1,
            None,
        )
    })?;
    let has_more = rows.len() > limit as usize;
    let next_cursor = if has_more {
        rows.pop();
        let tail = rows.last().expect("page limit is positive");
        URL_SAFE_NO_PAD.encode(format!(
            "{}:{}",
            tail.sort_key.timestamp_millis(),
            tail.conversation_id
        ))
    } else {
        String::new()
    };
    let items = project_dialog_rows(rows, scope.user_id)?;
    tracing::debug!(
        app_id = scope.app_id,
        user_id = scope.user_id,
        seq = state.seq,
        folder_id,
        item_count = items.len(),
        has_more,
        "read Wire2 dialog snapshot"
    );
    Ok(MessagesGetDialogsResponse {
        result: None,
        state: Some(state),
        items,
        has_more,
        next_cursor,
    })
}

/// Reads the requested private dialogs with the same owner visibility and position as a list page.
pub(super) fn read_peer_dialogs(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    peer_ids: &[i64],
) -> Result<MessagesGetPeerDialogsResponse, RepositoryError> {
    let conversation_ids = peer_ids
        .iter()
        .map(|&peer_id| dm_conversation_id(scope.user_id, peer_id))
        .collect::<Vec<_>>();
    let (state, rows) = read_dialog_snapshot(conn, scope, |tx| {
        load_dialog_rows(
            tx,
            scope,
            false,
            None,
            peer_ids.len() as i64,
            Some(&conversation_ids),
        )
    })?;
    let items = project_dialog_rows(rows, scope.user_id)?;
    tracing::debug!(
        app_id = scope.app_id,
        user_id = scope.user_id,
        seq = state.seq,
        peer_count = peer_ids.len(),
        item_count = items.len(),
        "read Wire2 peer dialog snapshot"
    );
    Ok(MessagesGetPeerDialogsResponse {
        result: None,
        state: Some(state),
        items,
        has_more: false,
    })
}

/// Captures the account and device positions before selecting any dialog rows for a response.
fn read_dialog_snapshot(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    select: impl FnOnce(&mut PgConnection) -> QueryResult<Vec<DialogSnapshotRow>>,
) -> Result<(SyncState, Vec<DialogSnapshotRow>), RepositoryError> {
    conn.build_transaction()
        .read_only()
        .repeatable_read()
        .run(|conn| {
            with_envelope_scope(conn, scope, |tx| {
                let positions = read_sync_positions_in_scope(tx, scope)?;
                let state = SyncState {
                    pts: positions.pts,
                    seq: positions.seq,
                    qts: positions.acked_qts,
                    date: Utc::now().timestamp(),
                };
                Ok((state, select(tx)?))
            })
        })
}

/// Projects a selected page or peer set without narrowing protocol positions.
fn project_dialog_rows(
    rows: Vec<DialogSnapshotRow>,
    owner_id: i64,
) -> Result<Vec<DialogItem>, RepositoryError> {
    rows.into_iter()
        .map(|row| row.into_item(owner_id))
        .collect()
}

/// Selects a bounded account page before attaching its exact conversation heads.
fn load_dialog_rows(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    exclude_pinned: bool,
    cursor: Option<&(DateTime<Utc>, String)>,
    limit: i64,
    conversation_ids: Option<&[String]>,
) -> QueryResult<Vec<DialogSnapshotRow>> {
    diesel::sql_query(
        "WITH visible AS (
            SELECT d.tenant_id, d.app_id, d.conversation_id, c.user_lo, c.user_hi,
                   date_trunc('milliseconds', greatest(d.sort_date, c.top_date)) AS sort_key,
                   c.top_conv_seq, c.top_date, d.read_inbox_max_conv_seq,
                   d.unread_count, d.unread_mentions_count, d.pinned_order
              FROM ab_im.im_dialogs d
              JOIN ab_im.im_conversations c USING (tenant_id, app_id, conversation_id)
             WHERE d.tenant_id = $1 AND d.app_id = $2 AND d.user_id = $3
               AND c.policy = 1 AND $3 IN (c.user_lo, c.user_hi)
               AND (NOT $4 OR d.pinned_order IS NULL)
               AND ($8::text[] IS NULL OR d.conversation_id = ANY($8))
         ), page AS (
            SELECT * FROM visible
             WHERE $5::timestamptz IS NULL OR (sort_key, conversation_id) < ($5, $6)
             ORDER BY sort_key DESC, conversation_id DESC
             LIMIT $7
         )
         SELECT page.*, message.envelope AS top_envelope,
                coalesce(peer_dialog.read_inbox_max_conv_seq, 0) AS read_outbox_max_conv_seq
           FROM page
           LEFT JOIN ab_im.im_messages message
             ON (message.tenant_id, message.app_id, message.conversation_id, message.conv_seq) =
                (page.tenant_id, page.app_id, page.conversation_id, page.top_conv_seq)
           LEFT JOIN ab_im.im_dialogs peer_dialog
             ON (peer_dialog.tenant_id, peer_dialog.app_id, peer_dialog.conversation_id, peer_dialog.user_id) =
                (page.tenant_id, page.app_id, page.conversation_id,
                 CASE WHEN page.user_lo = $3 THEN page.user_hi ELSE page.user_lo END)
          ORDER BY page.sort_key DESC, page.conversation_id DESC",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<Bool, _>(exclude_pinned)
    .bind::<Nullable<Timestamptz>, _>(cursor.map(|(date, _)| *date))
    .bind::<Nullable<Text>, _>(cursor.map(|(_, id)| id.as_str()))
    .bind::<BigInt, _>(limit)
    .bind::<Nullable<Array<Text>>, _>(conversation_ids)
    .load(tx)
}

/// Parses the millisecond sort key and validates its canonical private-dialog ID for this owner.
fn decode_cursor(cursor: &str, owner_id: i64) -> Option<(DateTime<Utc>, String)> {
    let decoded = String::from_utf8(URL_SAFE_NO_PAD.decode(cursor).ok()?).ok()?;
    let (date, id) = decoded.split_once(':')?;
    let date = DateTime::from_timestamp_millis(date.parse().ok()?)?;
    let (lo, hi) = id.strip_prefix("dm:")?.split_once(':')?;
    let lo: i64 = lo.parse().ok()?;
    let hi: i64 = hi.parse().ok()?;
    (lo > 0 && [lo, hi].contains(&owner_id) && id == dm_conversation_id(lo, hi))
        .then(|| (date, id.to_owned()))
}

/// Uses the dialog-list validation error defined for invalid paging parameters.
fn invalid_page() -> RepositoryError {
    RepositoryError::Validation("LIMIT_INVALID".into())
}
