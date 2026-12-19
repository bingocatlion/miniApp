//! Loads an exact authored row and commits message revisions under the conversation lock.

use diesel::prelude::*;
use diesel::sql_types::{Array, BigInt, Binary, Integer, Nullable, Text, Timestamptz, Uuid};
use im_protocol::protocol::{
    MessageContent, MessageEditRevision, MessageEnvelope, MessageKey, SendResult, StoredMessage,
};
use prost::Message;

use super::{
    append_account_updates, invalid, store_send_receipt, AuthSessionScope, DateTime,
    EnvelopeStorageError, PlainBatch, PlainSendOutcome, PlainTarget, Utc,
};

#[derive(QueryableByName)]
struct OriginalRow {
    #[diesel(sql_type = Binary)]
    envelope: Vec<u8>,
    #[diesel(sql_type = Timestamptz)]
    date: DateTime<Utc>,
    #[diesel(sql_type = Integer)]
    reply_count: i32,
    #[diesel(sql_type = Integer)]
    edit_revision: i32,
    #[diesel(sql_type = BigInt)]
    retracted_at_conv_seq: i64,
    #[diesel(sql_type = Nullable<Binary>)]
    edited_content: Option<Vec<u8>>,
    #[diesel(sql_type = BigInt)]
    edit_date_ms: i64,
    #[diesel(sql_type = BigInt)]
    as_of_conv_seq: i64,
}

#[derive(QueryableByName)]
struct Reader {
    #[diesel(sql_type = BigInt)]
    user_id: i64,
}

/// The authorized original message and its currently entitled audience.
pub(super) struct MutationTarget {
    pub(super) key: MessageKey,
    pub(super) envelope: MessageEnvelope,
    pub(super) date: DateTime<Utc>,
    pub(super) reply_count: i32,
    pub(super) edit_revision: i32,
    pub(super) retracted_at_conv_seq: i64,
    pub(super) recipients: Vec<i64>,
    edit_payload: Option<Vec<u8>>,
    edit_date_ms: i64,
    annotation_position: i64,
}

impl MutationTarget {
    /// Checks the complete key and each group reader's access to the original message.
    pub(super) fn load(
        tx: &mut PgConnection,
        scope: &AuthSessionScope,
        batch: &PlainBatch,
        recipients: Vec<i64>,
    ) -> Result<Self, EnvelopeStorageError> {
        let requested = &batch.messages[0].envelope;
        let key = requested
            .relation
            .as_ref()
            .and_then(|relation| relation.target.as_ref())
            .ok_or_else(|| invalid("RELATION_INVALID"))?;
        let row = diesel::sql_query(
            "SELECT envelope,date,reply_count,edit_revision,retracted_at_conv_seq,edited_content,edit_date_ms,as_of_conv_seq
             FROM ab_im.im_messages
             WHERE (tenant_id,app_id,conversation_id,conv_seq,sender_user_id,random_id)=($1,$2,$3,$4,$5,$6)",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<Text, _>(&batch.id)
        .bind::<BigInt, _>(key.conv_seq)
        .bind::<BigInt, _>(key.author_user_id)
        .bind::<BigInt, _>(key.random_id)
        .get_result::<OriginalRow>(tx)
        .optional()?
        .ok_or_else(|| invalid("MESSAGE_NOT_FOUND"))?;
        let recipients = if let PlainTarget::Group(group_id) = batch.target {
            visible_readers(tx, scope, &batch.id, group_id, key.conv_seq, &recipients)?
        } else {
            recipients
        };
        if !recipients.contains(&scope.user_id) {
            return Err(invalid("MESSAGE_NOT_FOUND"));
        }
        let envelope = MessageEnvelope::decode(row.envelope.as_slice())
            .map_err(|error| EnvelopeStorageError::Serialization(error.to_string()))?;
        if envelope.sender_user_id != key.author_user_id
            || envelope.random_id != key.random_id
            || envelope.conversation != requested.conversation
        {
            return Err(EnvelopeStorageError::Internal(
                "stored mutation key mismatch".into(),
            ));
        }
        Ok(Self {
            key: key.clone(),
            envelope,
            date: row.date,
            reply_count: row.reply_count,
            edit_revision: row.edit_revision,
            retracted_at_conv_seq: row.retracted_at_conv_seq,
            recipients,
            edit_payload: row.edited_content,
            edit_date_ms: row.edit_date_ms,
            annotation_position: row.as_of_conv_seq,
        })
    }

    /// Carries the current edited body, if any, alongside an independent reaction revision.
    pub(super) fn live_edit(&self) -> Result<Option<MessageEditRevision>, EnvelopeStorageError> {
        self.edit_payload
            .as_deref()
            .map(|data| {
                MessageContent::decode(data).map(|content| MessageEditRevision {
                    content: Some(content),
                    edit_date_ms: self.edit_date_ms,
                    revision: self.edit_revision,
                    as_of_conv_seq: self.annotation_position,
                    reply_count: self.reply_count,
                })
            })
            .transpose()
            .map_err(|error| EnvelopeStorageError::Serialization(error.to_string()))
    }
}

/// Requires an exact key authored by the current account before opening a transaction.
pub(super) fn validate_target(
    scope: &AuthSessionScope,
    key: Option<&MessageKey>,
    invalid_reason: &str,
    forbidden_reason: &str,
) -> Result<(), EnvelopeStorageError> {
    let key = exact_target(key, invalid_reason)?;
    if key.author_user_id != scope.user_id {
        return Err(invalid(forbidden_reason));
    }
    Ok(())
}

/// Requires all server-issued message coordinates without requiring the viewer to be its author.
pub(super) fn exact_target<'a>(
    key: Option<&'a MessageKey>,
    reason: &str,
) -> Result<&'a MessageKey, EnvelopeStorageError> {
    key.filter(|key| key.conv_seq > 0 && key.author_user_id > 0 && key.random_id != 0)
        .ok_or_else(|| invalid(reason))
}

/// Checks that all non-kind content fields take their protocol defaults.
pub(super) fn undecorated(content: &im_protocol::protocol::MessageContent) -> bool {
    content.origin.is_none()
        && content.group_id == 0
        && !content.noforwards
        && content.mentioned_user_ids.is_empty()
        && content.reply_quote.is_none()
        && content.external_author.is_none()
}

/// Advances the relation position and stores per-reader updates and the operation's stable receipt.
pub(super) fn finish(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    batch: &PlainBatch,
    operation_seq: i64,
    date: DateTime<Utc>,
    recipients: &[i64],
    project: impl Fn(i64) -> StoredMessage,
) -> Result<PlainSendOutcome, EnvelopeStorageError> {
    let next_seq = operation_seq
        .checked_add(1)
        .ok_or_else(|| EnvelopeStorageError::Internal("conversation sequence exhausted".into()))?;
    diesel::sql_query(
        "UPDATE ab_im.im_conversations SET next_conv_seq=$4
         WHERE (tenant_id,app_id,conversation_id)=($1,$2,$3)",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(&batch.id)
    .bind::<BigInt, _>(next_seq)
    .execute(tx)?;
    let mut updates = Vec::new();
    let pts = append_account_updates(tx, scope, recipients, project, &mut updates, false)?;
    let prepared = &batch.messages[0];
    let operation = MessageKey {
        conv_seq: operation_seq,
        author_user_id: scope.user_id,
        random_id: prepared.envelope.random_id,
    };
    store_send_receipt(tx, scope, batch, &operation, date, pts, prepared)?;
    Ok(PlainSendOutcome::Sent {
        results: vec![SendResult {
            key: Some(operation),
            date_ms: date.timestamp_millis(),
            pts,
            duplicate: false,
        }],
        updates,
    })
}

/// Intersects the locked group roster with each member's access to the original message.
fn visible_readers(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    conversation_id: &str,
    group_id: i64,
    source_seq: i64,
    recipients: &[i64],
) -> QueryResult<Vec<i64>> {
    diesel::sql_query(include_str!("mutation_readers.sql"))
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<Text, _>(conversation_id)
        .bind::<BigInt, _>(group_id)
        .bind::<BigInt, _>(source_seq)
        .bind::<Array<BigInt>, _>(recipients)
        .load::<Reader>(tx)
        .map(|rows| rows.into_iter().map(|row| row.user_id).collect())
}
