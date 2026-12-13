//! Read-only Wire2 snapshots of canonical private dialogs and basic-group memberships.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel::sql_types::{Array, BigInt, Binary, Bool, Integer, Nullable, Text, Timestamptz, Uuid};
use im_protocol::protocol::{
    ConversationKind, ConversationPolicy, ConversationRef, DialogItem, MessagesGetDialogsRequest,
    MessagesGetDialogsResponse, MessagesGetPeerDialogsResponse, SyncState,
};

use super::history::{project_stored_message, StoredAnnotations};
use super::send::dm_conversation_id;
use super::sync::{read_sync_positions_in_scope, with_envelope_scope};
use super::EnvelopeStorageError;
use crate::protocol::auth_scope::AuthSessionScope;
use crate::routing::dialog_unread::DIALOG_UNREAD_MARKS_KEY;

#[derive(QueryableByName)]
struct DialogSnapshotRow {
    #[diesel(sql_type = Text)]
    conversation_id: String,
    #[diesel(sql_type = BigInt)]
    user_lo: i64,
    #[diesel(sql_type = BigInt)]
    user_hi: i64,
    #[diesel(sql_type = BigInt)]
    basic_group_id: i64,
    #[diesel(sql_type = BigInt)]
    info_rev: i64,
    #[diesel(sql_type = Timestamptz)]
    sort_key: DateTime<Utc>,
    #[diesel(sql_type = BigInt)]
    top_conv_seq: i64,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    top_date: Option<DateTime<Utc>>,
    #[diesel(sql_type = Nullable<Binary>)]
    top_envelope: Option<Vec<u8>>,
    #[diesel(embed)]
    annotations: StoredAnnotations,
    #[diesel(sql_type = BigInt)]
    read_inbox_max_conv_seq: i64,
    #[diesel(sql_type = BigInt)]
    read_outbox_max_conv_seq: i64,
    #[diesel(sql_type = BigInt)]
    unread_count: i64,
    #[diesel(sql_type = BigInt)]
    unread_mentions_count: i64,
    #[diesel(sql_type = Bool)]
    unread_mark: bool,
    #[diesel(sql_type = Nullable<Integer>)]
    pinned_order: Option<i32>,
}

impl DialogSnapshotRow {
    /// Projects a private dialog or a basic-group membership reference at full width.
    fn into_item(self, owner_id: i64) -> Result<DialogItem, EnvelopeStorageError> {
        if self.basic_group_id > 0 {
            return Ok(DialogItem {
                conversation: Some(ConversationRef {
                    kind: ConversationKind::Chat as i32,
                    id: self.basic_group_id,
                    ..Default::default()
                }),
                policy: ConversationPolicy::Plain as i32,
                top_date_ms: self.sort_key.timestamp_millis(),
                info_rev: self.info_rev,
                unread_mark: self.unread_mark,
                pinned: self.pinned_order.is_some(),
                pinned_order: self.pinned_order.unwrap_or_default(),
                ..Default::default()
            });
        }
        let top_date_ms = self.top_date.map_or(0, |date| date.timestamp_millis());
        let annotations = self.annotations;
        let top_message = self
            .top_envelope
            .as_deref()
            .map(|data| {
                project_stored_message(data, self.top_conv_seq, top_date_ms, owner_id, annotations)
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
            unread_mark: self.unread_mark,
            pinned: self.pinned_order.is_some(),
            pinned_order: self.pinned_order.unwrap_or_default(),
            ..Default::default()
        })
    }
}

/// Reads positions first, then serves a keyset page from the same tenant snapshot.
pub fn read_dialog_page(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    request: &MessagesGetDialogsRequest,
) -> Result<MessagesGetDialogsResponse, EnvelopeStorageError> {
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
        Some(
            decode_cursor(&request.cursor, scope, request.include_basic_groups)
                .ok_or_else(invalid_page)?,
        )
    };
    let (state, mut rows) = read_dialog_snapshot(conn, scope, |tx| {
        if folder_id != 0 {
            return Ok(Vec::new());
        }
        load_dialog_rows(
            tx,
            scope,
            DialogSelection {
                exclude_pinned: request.exclude_pinned.unwrap_or(false),
                include_basic_groups: request.include_basic_groups,
                cursor: cursor.as_ref(),
                limit: i64::from(limit) + 1,
                conversation_ids: None,
                push_ref: None,
            },
        )
    })?;
    let has_more = rows.len() > limit as usize;
    let next_cursor = if has_more {
        rows.pop();
        let tail = rows.last().expect("page limit is positive");
        encode_cursor(tail, scope)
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

/// Reads private dialogs by peers or push reference using the same owner scope as a list page.
pub fn read_peer_dialogs(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    peer_ids: &[i64],
    push_ref: Option<uuid::Uuid>,
) -> Result<MessagesGetPeerDialogsResponse, EnvelopeStorageError> {
    let conversation_ids = peer_ids
        .iter()
        .map(|&peer_id| dm_conversation_id(scope.user_id, peer_id))
        .collect::<Vec<_>>();
    let (state, rows) = read_dialog_snapshot(conn, scope, |tx| {
        load_dialog_rows(
            tx,
            scope,
            DialogSelection {
                exclude_pinned: false,
                include_basic_groups: false,
                cursor: None,
                limit: if push_ref.is_some() {
                    1
                } else {
                    peer_ids.len() as i64
                },
                conversation_ids: push_ref.is_none().then_some(conversation_ids.as_slice()),
                push_ref,
            },
        )
    })?;
    let items = project_dialog_rows(rows, scope.user_id)?;
    tracing::debug!(
        app_id = scope.app_id,
        user_id = scope.user_id,
        seq = state.seq,
        peer_count = peer_ids.len(),
        by_push_ref = push_ref.is_some(),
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
) -> Result<(SyncState, Vec<DialogSnapshotRow>), EnvelopeStorageError> {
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
) -> Result<Vec<DialogItem>, EnvelopeStorageError> {
    rows.into_iter()
        .map(|row| row.into_item(owner_id))
        .collect()
}

struct DialogSelection<'a> {
    exclude_pinned: bool,
    include_basic_groups: bool,
    cursor: Option<&'a (DateTime<Utc>, String)>,
    limit: i64,
    conversation_ids: Option<&'a [String]>,
    push_ref: Option<uuid::Uuid>,
}

/// Attaches top messages only to private entries after selecting a bounded account page.
fn load_dialog_rows(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    selection: DialogSelection<'_>,
) -> QueryResult<Vec<DialogSnapshotRow>> {
    diesel::sql_query(include_str!("dialogs/page.sql"))
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<Bool, _>(selection.exclude_pinned)
        .bind::<Nullable<Timestamptz>, _>(selection.cursor.map(|(date, _)| *date))
        .bind::<Nullable<Text>, _>(selection.cursor.map(|(_, id)| id.as_str()))
        .bind::<BigInt, _>(selection.limit)
        .bind::<Nullable<Array<Text>>, _>(selection.conversation_ids)
        .bind::<Nullable<Uuid>, _>(selection.push_ref)
        .bind::<Bool, _>(selection.include_basic_groups)
        .bind::<Text, _>(DIALOG_UNREAD_MARKS_KEY)
        .load(tx)
}

/// Retains the legacy cursor for private rows and binds a group continuation to its reader.
fn encode_cursor(row: &DialogSnapshotRow, scope: &AuthSessionScope) -> String {
    let date = row.sort_key.timestamp_millis();
    if row.basic_group_id > 0 {
        URL_SAFE_NO_PAD.encode(format!(
            "{date}:{}:{}:{}",
            row.conversation_id, scope.app_id, scope.user_id
        ))
    } else {
        URL_SAFE_NO_PAD.encode(format!("{date}:{}", row.conversation_id))
    }
}

/// Parses a millisecond sort key and validates its conversation and reader scope.
fn decode_cursor(
    cursor: &str,
    scope: &AuthSessionScope,
    include_basic_groups: bool,
) -> Option<(DateTime<Utc>, String)> {
    let decoded = String::from_utf8(URL_SAFE_NO_PAD.decode(cursor).ok()?).ok()?;
    let (date, id) = decoded.split_once(':')?;
    let date = DateTime::from_timestamp_millis(date.parse().ok()?)?;
    if let Some(group) = id.strip_prefix("chat:") {
        let (id_text, reader) = group.split_once(':')?;
        let group_id: i64 = id_text.parse().ok()?;
        return (include_basic_groups
            && group_id > 0
            && id_text == group_id.to_string()
            && reader == format!("{}:{}", scope.app_id, scope.user_id))
        .then(|| (date, format!("chat:{group_id}")));
    }
    let (lo, hi) = id.strip_prefix("dm:")?.split_once(':')?;
    let lo: i64 = lo.parse().ok()?;
    let hi: i64 = hi.parse().ok()?;
    (lo > 0 && [lo, hi].contains(&scope.user_id) && id == dm_conversation_id(lo, hi))
        .then(|| (date, id.to_owned()))
}

/// Uses the dialog-list validation error defined for invalid paging parameters.
fn invalid_page() -> EnvelopeStorageError {
    EnvelopeStorageError::Validation("LIMIT_INVALID".into())
}
