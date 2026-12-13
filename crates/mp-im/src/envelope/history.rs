//! Snapshot reads for canonical PLAIN private and basic-group timelines.

use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Bool, Integer, Nullable, Text, Timestamptz, Uuid};
use im_protocol::protocol::{
    MessageAnnotations, MessageContent, MessageEnvelope, MessageKey, StoredMessage,
};
use prost::Message;

use super::{send::dm_conversation_id, sync::with_envelope_scope, EnvelopeStorageError};
use crate::protocol::auth_scope::AuthSessionScope;

/// The position of one canonical conversation page, using full-width sequence numbers.
#[derive(Debug, Clone, Copy)]
pub enum EnvelopeHistoryPosition {
    Latest,
    Before(i64),
    After(i64),
    Around(i64),
}

/// A canonical history target resolved within the authenticated host.
#[derive(Debug, Clone, Copy)]
pub enum EnvelopeHistoryTarget {
    /// The other endpoint of a private conversation.
    Private(i64),
    /// The ID of a basic group whose membership is checked during the read.
    BasicGroup(i64),
}

/// A validated history query in the authenticated host.
#[derive(Debug, Clone)]
pub struct EnvelopeHistoryQuery {
    pub scope: AuthSessionScope,
    pub target: EnvelopeHistoryTarget,
    pub position: EnvelopeHistoryPosition,
    pub limit: i64,
}

/// The canonical messages and conversation head captured in one read snapshot.
#[derive(Debug, Default)]
pub struct EnvelopeHistoryPage {
    pub top_conv_seq: i64,
    pub messages: Vec<StoredMessage>,
}

#[derive(QueryableByName)]
struct VisibleHead {
    #[diesel(sql_type = BigInt)]
    top_conv_seq: i64,
    #[diesel(sql_type = Bool)]
    plain: bool,
}

#[derive(QueryableByName)]
struct HistoryMessage {
    #[diesel(sql_type = BigInt)]
    conv_seq: i64,
    #[diesel(sql_type = Timestamptz)]
    date: DateTime<Utc>,
    #[diesel(sql_type = Binary)]
    envelope: Vec<u8>,
    #[diesel(embed)]
    annotations: StoredAnnotations,
}

/// Per-message annotation columns shared by history and dialog snapshots.
#[derive(QueryableByName)]
pub(super) struct StoredAnnotations {
    #[diesel(sql_type = Integer)]
    reply_count: i32,
    #[diesel(sql_type = BigInt)]
    as_of_conv_seq: i64,
    #[diesel(sql_type = Nullable<Binary>)]
    edited_content: Option<Vec<u8>>,
    #[diesel(sql_type = BigInt)]
    edit_date_ms: i64,
    #[diesel(sql_type = Integer)]
    edit_revision: i32,
    #[diesel(sql_type = BigInt)]
    retracted_at_conv_seq: i64,
}

impl StoredAnnotations {
    /// Decodes persisted edit content alongside the timeline's latest annotation position.
    fn project(self) -> Result<Option<MessageAnnotations>, EnvelopeStorageError> {
        if self.retracted_at_conv_seq != 0 {
            return Ok(Some(MessageAnnotations {
                retracted_at_conv_seq: self.retracted_at_conv_seq,
                ..Default::default()
            }));
        }
        if self.reply_count == 0 && self.as_of_conv_seq == 0 && self.edited_content.is_none() {
            return Ok(None);
        }
        let edited_content = self
            .edited_content
            .as_deref()
            .map(MessageContent::decode)
            .transpose()
            .map_err(|error| EnvelopeStorageError::Serialization(error.to_string()))?;
        Ok(Some(MessageAnnotations {
            edited_content,
            edit_date_ms: self.edit_date_ms,
            revision: self.edit_revision,
            reply_count: self.reply_count,
            as_of_conv_seq: self.as_of_conv_seq,
            ..Default::default()
        }))
    }
}

#[derive(QueryableByName)]
struct GroupHistoryRow {
    #[diesel(sql_type = BigInt)]
    top_conv_seq: i64,
    #[diesel(embed)]
    message: HistoryMessage,
}

/// Captures the conversation head before reading the selected messages in the same snapshot.
pub fn read_page(
    conn: &mut PgConnection,
    query: &EnvelopeHistoryQuery,
) -> Result<EnvelopeHistoryPage, EnvelopeStorageError> {
    let scope = &query.scope;
    conn.build_transaction()
        .read_only()
        .repeatable_read()
        .run(|conn| {
            with_envelope_scope(conn, scope, |tx| {
                let peer_id = match query.target {
                    EnvelopeHistoryTarget::Private(peer_id) => peer_id,
                    EnvelopeHistoryTarget::BasicGroup(group_id) => {
                        return read_group_page_in_scope(tx, query, group_id);
                    }
                };
                let conversation_id = dm_conversation_id(scope.user_id, peer_id);
                let head = diesel::sql_query(
                    "SELECT c.top_conv_seq, c.policy = 1 AS plain
                       FROM ab_im.im_dialogs d
                       JOIN ab_im.im_conversations c USING (tenant_id, app_id, conversation_id)
                      WHERE d.tenant_id = $1 AND d.app_id = $2 AND d.conversation_id = $3
                        AND d.user_id = $4 AND $4 IN (c.user_lo, c.user_hi)",
                )
                .bind::<Uuid, _>(scope.tenant_id)
                .bind::<BigInt, _>(scope.app_id)
                .bind::<Text, _>(&conversation_id)
                .bind::<BigInt, _>(scope.user_id)
                .get_result::<VisibleHead>(tx)
                .optional()?;
                let Some(head) = head else {
                    return Ok(EnvelopeHistoryPage::default());
                };
                if !head.plain {
                    return Err(EnvelopeStorageError::Validation(
                        "IM_HISTORY_POLICY_UNSUPPORTED".into(),
                    ));
                }
                let rows = select_messages(tx, query, &conversation_id, head.top_conv_seq)?;
                let messages = project_history(tx, scope, &conversation_id, rows.into_iter())?;
                Ok(EnvelopeHistoryPage {
                    top_conv_seq: head.top_conv_seq,
                    messages,
                })
            })
        })
}

/// Reads an authorized group page with no account or conversation head outside the visible intervals.
fn read_group_page_in_scope(
    tx: &mut PgConnection,
    query: &EnvelopeHistoryQuery,
    group_id: i64,
) -> Result<EnvelopeHistoryPage, EnvelopeStorageError> {
    use EnvelopeHistoryPosition::{After, Around, Before, Latest};
    let (upper, older_limit, lower, newer_limit) = match query.position {
        Latest => (i64::MAX, query.limit, 0, 0),
        Before(seq) => (seq.saturating_sub(1), query.limit, 0, 0),
        After(seq) => (0, 0, seq, query.limit),
        Around(seq) => (seq, query.limit - query.limit / 2, seq, query.limit / 2),
    };
    let scope = &query.scope;
    let rows = diesel::sql_query(include_str!("history/group_page.sql"))
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(scope.user_id)
        .bind::<BigInt, _>(group_id)
        .bind::<BigInt, _>(upper)
        .bind::<BigInt, _>(older_limit)
        .bind::<BigInt, _>(lower)
        .bind::<BigInt, _>(newer_limit)
        .load::<GroupHistoryRow>(tx)?;
    let top_conv_seq = rows
        .first()
        .ok_or_else(|| EnvelopeStorageError::Validation("GROUP_HISTORY_NOT_AVAILABLE".into()))?
        .top_conv_seq;
    // A zero sequence represents the authorized head of an empty page and is never stored.
    let messages = project_history(
        tx,
        scope,
        &format!("chat:{group_id}"),
        rows.into_iter()
            .map(|row| row.message)
            .filter(|message| message.conv_seq > 0),
    )?;
    Ok(EnvelopeHistoryPage {
        top_conv_seq,
        messages,
    })
}

/// Projects stored history with the same per-reader envelope fields on private and group pages.
fn project_history(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    conversation_id: &str,
    rows: impl Iterator<Item = HistoryMessage>,
) -> Result<Vec<StoredMessage>, EnvelopeStorageError> {
    let mut messages = rows
        .map(|row| {
            project_stored_message(
                &row.envelope,
                row.conv_seq,
                row.date.timestamp_millis(),
                scope.user_id,
                row.annotations,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    let sequences = messages
        .iter()
        .filter_map(|message| message.key.as_ref().map(|key| key.conv_seq))
        .collect();
    let snapshots =
        super::reactions::revisions(tx, scope, conversation_id, sequences, &[scope.user_id])?;
    for message in &mut messages {
        if let Some(snapshot) = message
            .key
            .as_ref()
            .and_then(|key| snapshots.get(&key.conv_seq))
        {
            message
                .annotations
                .get_or_insert_with(Default::default)
                .reaction_revision = Some(snapshot.for_reader(scope.user_id));
        }
    }
    Ok(messages)
}

/// Selects the nearest page for each offset and normalizes the result to descending order.
fn select_messages(
    tx: &mut PgConnection,
    query: &EnvelopeHistoryQuery,
    conversation_id: &str,
    head: i64,
) -> QueryResult<Vec<HistoryMessage>> {
    use EnvelopeHistoryPosition::{After, Around, Before, Latest};
    let scope = &query.scope;
    match query.position {
        Latest => load_range(tx, scope, conversation_id, 0, head, query.limit, false),
        Before(seq) => load_range(
            tx,
            scope,
            conversation_id,
            0,
            head.min(seq - 1),
            query.limit,
            false,
        ),
        After(seq) => {
            let mut rows = load_range(tx, scope, conversation_id, seq, head, query.limit, true)?;
            rows.reverse();
            Ok(rows)
        }
        Around(seq) => {
            let following = query.limit / 2;
            let mut rows = load_range(tx, scope, conversation_id, seq, head, following, true)?;
            rows.reverse();
            rows.extend(load_range(
                tx,
                scope,
                conversation_id,
                0,
                head.min(seq),
                query.limit - following,
                false,
            )?);
            Ok(rows)
        }
    }
}

/// Reads a bounded primary-key range in its natural scan direction.
fn load_range(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    conversation_id: &str,
    after: i64,
    through: i64,
    limit: i64,
    ascending: bool,
) -> QueryResult<Vec<HistoryMessage>> {
    if after >= through || limit == 0 {
        return Ok(Vec::new());
    }
    let order = if ascending { "ASC" } else { "DESC" };
    diesel::sql_query(format!(
        "SELECT conv_seq, date, envelope, reply_count, as_of_conv_seq, edited_content, edit_date_ms, edit_revision,
                retracted_at_conv_seq FROM ab_im.im_messages
          WHERE tenant_id = $1 AND app_id = $2 AND conversation_id = $3
            AND conv_seq > $4 AND conv_seq <= $5
          ORDER BY conv_seq {order}
          LIMIT $6"
    ))
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(conversation_id)
    .bind::<BigInt, _>(after)
    .bind::<BigInt, _>(through)
    .bind::<BigInt, _>(limit)
    .load(tx)
}

/// Projects stored bytes into the reader's view for history and dialog snapshots.
pub(super) fn project_stored_message(
    data: &[u8],
    conv_seq: i64,
    date_ms: i64,
    reader_id: i64,
    annotations: StoredAnnotations,
) -> Result<StoredMessage, EnvelopeStorageError> {
    let envelope = MessageEnvelope::decode(data)
        .map_err(|error| EnvelopeStorageError::Serialization(error.to_string()))?;
    let out = envelope.sender_user_id == reader_id;
    let mut message = StoredMessage {
        key: Some(MessageKey {
            conv_seq,
            author_user_id: envelope.sender_user_id,
            random_id: envelope.random_id,
        }),
        date_ms,
        out,
        mentioned: !out && envelope.mentioned_user_ids.contains(&reader_id),
        envelope: Some(envelope),
        annotations: annotations.project()?,
    };
    super::project_forward_origin(&mut message);
    Ok(message)
}
