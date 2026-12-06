//! One tenant transaction for PLAIN DM messages, their receipts, dialogs and account PTS.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Instant;

use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel::sql_types::{Array, BigInt, Binary, Bool, SmallInt, Text, Timestamptz, Uuid};
use im_protocol::protocol::{
    geo_point, message_content, message_entity, message_envelope, uk_update, ConversationKind,
    MediaContent, MediaType, MessageEnvelope, MessageKey, MessagesSendRequest, RelationKind,
    SendResult, SenderKind, StoredMessage, UkUpdate, UpdateMessageCtor,
};
use prost::Message;
use sha2::{Digest, Sha256};

use super::sync::{has_sync_baseline_in_scope, with_envelope_scope};
use super::EnvelopeStorageError;
use crate::protocol::auth_scope::AuthSessionScope;
use crate::updates::backends::diesel_unified_backend::{
    append_pts_message_on, next_counter_on, PTS_COUNTERS_TABLE,
};
use crate::updates::types::{UpdateMessage, UpdatePartitionKey, UpdatesEvent};
use crate::updates::write::build_write_pts_event;

/// A validated batch can only address one canonical DM in the caller's app.
pub(crate) struct PlainDmBatch {
    id: String,
    lo: i64,
    hi: i64,
    messages: Vec<PreparedMessage>,
}

/// Constructs a canonical DM conversation ID from the two IM user IDs.
pub fn dm_conversation_id(user_id: i64, peer_id: i64) -> String {
    let lo = user_id.min(peer_id);
    let hi = user_id.max(peer_id);
    format!("dm:{lo}:{hi}")
}

struct PreparedMessage {
    envelope: MessageEnvelope,
    payload_sha256: [u8; 32],
}

/// The immutable receipt and the account updates eligible for publication after commit.
pub(crate) enum PlainSendOutcome {
    Sent {
        results: Vec<SendResult>,
        updates: Vec<UpdateMessage>,
    },
    Conflict {
        random_id: i64,
        conv_seq: i64,
    },
}

impl PlainDmBatch {
    /// Checks the batch shape and rewrites sender and mention fields from trusted inputs.
    pub(crate) fn prepare(
        scope: &AuthSessionScope,
        request: MessagesSendRequest,
    ) -> Result<Self, EnvelopeStorageError> {
        if !(1..=30).contains(&request.envelopes.len()) {
            return Err(invalid("ENVELOPE_INVALID"));
        }
        if request.e2ee.is_some() {
            return Err(invalid("E2EE_CONVERSATION_NOT_ENCRYPTED"));
        }
        let conversation = request.envelopes[0]
            .conversation
            .clone()
            .ok_or_else(|| invalid("CONVERSATION_INVALID"))?;
        let (lo, hi) = (conversation.user_lo, conversation.user_hi);
        if conversation.kind != ConversationKind::Dm as i32
            || conversation.id != 0
            || lo <= 0
            || lo > hi
            || ![lo, hi].contains(&scope.user_id)
        {
            return Err(invalid("CONVERSATION_INVALID"));
        }
        let mut random_ids = HashSet::new();
        let mut messages = Vec::with_capacity(request.envelopes.len());
        for envelope in request.envelopes {
            if envelope.conversation.as_ref() != Some(&conversation) {
                return Err(invalid("ENVELOPE_INVALID"));
            }
            if envelope.random_id == 0 || !random_ids.insert(envelope.random_id) {
                return Err(invalid("RANDOM_ID_INVALID"));
            }
            messages.push(prepare_message(scope, [lo, hi], envelope)?);
        }
        Ok(Self {
            id: dm_conversation_id(lo, hi),
            lo,
            hi,
            messages,
        })
    }

    /// Visits both account queues in ascending user order, including a self-DM only once.
    fn participants(&self) -> impl Iterator<Item = i64> {
        [Some(self.lo), (self.hi != self.lo).then_some(self.hi)]
            .into_iter()
            .flatten()
    }
}

/// Validates content and calculates the protocol's fingerprint before replacing untrusted fields.
fn prepare_message(
    scope: &AuthSessionScope,
    participants: [i64; 2],
    mut envelope: MessageEnvelope,
) -> Result<PreparedMessage, EnvelopeStorageError> {
    if envelope.version != 1
        || ![0, scope.user_id].contains(&envelope.sender_user_id)
        || ![0, scope.device_id].contains(&envelope.sender_device_id)
        || envelope.sender_kind != 0
    {
        return Err(invalid("ENVELOPE_INVALID"));
    }
    let is_reply = match envelope.relation.as_ref() {
        None => false,
        Some(relation) if *relation == Default::default() => false,
        Some(relation)
            if relation.kind == RelationKind::Reply as i32
                && relation
                    .target
                    .as_ref()
                    .is_some_and(|target| target.conv_seq > 0) =>
        {
            true
        }
        _ => return Err(invalid("RELATION_INVALID")),
    };
    let content = match envelope.payload.as_mut() {
        Some(message_envelope::Payload::Plain(content)) => content,
        Some(message_envelope::Payload::Sealed(_)) => {
            return Err(invalid("E2EE_CONVERSATION_NOT_ENCRYPTED"));
        }
        None => return Err(invalid("ENVELOPE_INVALID")),
    };
    if content.origin.is_some()
        || content.external_author.is_some()
        || (content.reply_quote.is_some() && !is_reply)
    {
        return Err(invalid("CONTENT_KIND_FORBIDDEN"));
    }
    let entities = match content.kind.as_ref() {
        Some(message_content::Kind::Text(text)) => {
            if text.text.trim().is_empty() {
                return Err(invalid("MESSAGE_EMPTY"));
            }
            if text.text.chars().count() > 4_096 {
                return Err(invalid("MESSAGE_TOO_LARGE"));
            }
            &text.entities
        }
        Some(message_content::Kind::Media(media)) if media.r#type == MediaType::Location as i32 => {
            validate_location(media)?;
            &media.caption_entities
        }
        _ => return Err(invalid("CONTENT_KIND_FORBIDDEN")),
    };
    let size = content.encoded_len();
    if size > 65_536 {
        return Err(invalid("MESSAGE_TOO_LARGE"));
    }
    let mentions = entities
        .iter()
        .filter_map(|entity| match entity.kind.as_ref() {
            Some(message_entity::Kind::MessageEntityMentionName(mention)) => Some(mention.user_id),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    if envelope.mentioned_user_ids.len() > 50
        || mentions.len() > 50
        || mentions
            .iter()
            .any(|mention| !participants.contains(mention))
    {
        return Err(invalid("MENTIONS_INVALID"));
    }
    // §10.3 uses the request relation and content before replacing any client-supplied fields.
    let relation = envelope
        .relation
        .as_ref()
        .map_or_else(Vec::new, Message::encode_to_vec);
    let mut hash = Sha256::new();
    hash.update(b"zymi.envelope.v1");
    hash.update([0x0a]);
    hash.update((relation.len() as u32).to_be_bytes());
    hash.update(relation);
    hash.update((size as u32).to_be_bytes());
    hash.update(content.encode_to_vec());
    let payload_sha256 = hash.finalize().into();
    let mentions: Vec<_> = mentions.into_iter().collect();
    content.mentioned_user_ids = mentions.clone();
    envelope.mentioned_user_ids = mentions;
    envelope.sender_user_id = scope.user_id;
    envelope.sender_device_id = scope.device_id;
    envelope.sender_kind = SenderKind::Human as i32;
    Ok(PreparedMessage {
        envelope,
        payload_sha256,
    })
}

/// Validates the position and caption of a static PLAIN location.
fn validate_location(media: &MediaContent) -> Result<(), EnvelopeStorageError> {
    let Some(geo_point::Kind::GeoPoint(point)) =
        media.geo.as_ref().and_then(|geo| geo.kind.as_ref())
    else {
        return Err(invalid("ENVELOPE_INVALID"));
    };
    if !(-90.0..=90.0).contains(&point.lat)
        || !(-180.0..=180.0).contains(&point.long)
        || point.accuracy_radius.is_some_and(|radius| radius < 0)
        || media.file.is_some()
        || media.thumbnail.is_some()
        || media.contact.is_some()
        || media.custom.is_some()
    {
        return Err(invalid("ENVELOPE_INVALID"));
    }
    if media.caption.chars().count() > 1_024 {
        return Err(invalid("MESSAGE_TOO_LARGE"));
    }
    Ok(())
}

/// Executes the durable send. Only a committed outcome contains online updates.
pub(crate) fn send_plain_dm(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    batch: &PlainDmBatch,
    durable_dispatch: bool,
) -> Result<PlainSendOutcome, EnvelopeStorageError> {
    let started = (durable_dispatch
        && batch.lo != batch.hi
        && tracing::enabled!(target: "mp_im::gateway_telemetry", tracing::Level::DEBUG))
    .then(Instant::now);
    let outcome = with_envelope_scope(conn, scope, |tx| {
        if !has_sync_baseline_in_scope(tx, scope)? {
            return Err(invalid("SYNC_BASELINE_REQUIRED"));
        }
        let head = lock_conversation(tx, scope, batch)?;
        let peer = if batch.lo == scope.user_id {
            batch.hi
        } else {
            batch.lo
        };
        let allowed: Allowed =
            diesel::sql_query("SELECT mp_im.plain_dm_allowed($1,$2,$3,$4) AS allowed")
                .bind::<Uuid, _>(scope.tenant_id)
                .bind::<BigInt, _>(scope.app_id)
                .bind::<BigInt, _>(scope.user_id)
                .bind::<BigInt, _>(peer)
                .get_result(tx)?;
        if !allowed.allowed {
            return Err(invalid("CONVERSATION_NOT_ALLOWED"));
        }
        if head.policy != 1 {
            return Err(invalid("E2EE_PLAINTEXT_FORBIDDEN"));
        }
        if let Some(retry) = find_retry(tx, scope, batch)? {
            return Ok(retry);
        }
        let date = Utc::now();
        let end = head
            .next_conv_seq
            .checked_add(batch.messages.len() as i64)
            .ok_or_else(|| {
                EnvelopeStorageError::Internal("conversation sequence exhausted".into())
            })?;
        update_head_and_dialogs(tx, scope, batch, end, date)?;
        let mut results = Vec::with_capacity(batch.messages.len());
        let mut updates = Vec::new();
        for (sequence, prepared) in (head.next_conv_seq..end).zip(&batch.messages) {
            let mut envelope = prepared.envelope.clone();
            update_reply_target(
                tx,
                scope,
                &batch.id,
                &mut envelope,
                head.next_conv_seq,
                sequence,
            )?;
            let message = StoredMessage {
                key: Some(MessageKey {
                    conv_seq: sequence,
                    author_user_id: scope.user_id,
                    random_id: prepared.envelope.random_id,
                }),
                date_ms: date.timestamp_millis(),
                envelope: Some(envelope),
                ..Default::default()
            };
            let sender_pts =
                append_account_updates(tx, scope, batch, &message, &mut updates, durable_dispatch)?;
            store_message_and_receipt(
                tx,
                scope,
                batch,
                &message,
                &prepared.payload_sha256,
                date,
                sender_pts,
            )?;
            results.push(SendResult {
                key: message.key,
                date_ms: message.date_ms,
                pts: sender_pts,
                duplicate: false,
            });
        }
        tracing::debug!(
            app_id = scope.app_id,
            messages = results.len(),
            first_seq = head.next_conv_seq,
            last_seq = end - 1,
            "stored PLAIN DM batch"
        );
        Ok(PlainSendOutcome::Sent { results, updates })
    })?;
    // Exact retries have no new updates or dispatch intents.
    if let (Some(started), PlainSendOutcome::Sent { results, updates }) = (started, &outcome) {
        if !updates.is_empty() {
            tracing::debug!(
                target: "mp_im::gateway_telemetry",
                offline_dispatch_commit_us = started.elapsed().as_secs_f64() * 1_000_000.0,
                committed_intents = results.len(),
                "IM offline dispatch intent transaction committed"
            );
        }
    }
    Ok(outcome)
}

#[derive(QueryableByName)]
struct Allowed {
    #[diesel(sql_type = Bool)]
    allowed: bool,
}

#[derive(QueryableByName)]
struct ConversationHead {
    #[diesel(sql_type = BigInt)]
    next_conv_seq: i64,
    #[diesel(sql_type = SmallInt)]
    policy: i16,
}

/// Serializes retries and sequence allocation for one conversation (L1).
fn lock_conversation(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    batch: &PlainDmBatch,
) -> Result<ConversationHead, EnvelopeStorageError> {
    diesel::sql_query(
        "INSERT INTO ab_im.im_conversations (tenant_id,app_id,conversation_id,kind,user_lo,user_hi)
         VALUES ($1,$2,$3,1,$4,$5) ON CONFLICT DO NOTHING",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(&batch.id)
    .bind::<BigInt, _>(batch.lo)
    .bind::<BigInt, _>(batch.hi)
    .execute(tx)?;
    let head = diesel::sql_query(
        "SELECT next_conv_seq,policy FROM ab_im.im_conversations
         WHERE tenant_id=$1 AND app_id=$2 AND conversation_id=$3 FOR UPDATE",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(&batch.id)
    .get_result(tx)?;
    Ok(head)
}

#[derive(QueryableByName)]
struct PriorSend {
    #[diesel(sql_type = BigInt)]
    random_id: i64,
    #[diesel(sql_type = BigInt)]
    conv_seq: i64,
    #[diesel(sql_type = BigInt)]
    pts: i64,
    #[diesel(sql_type = Timestamptz)]
    date: DateTime<Utc>,
    #[diesel(sql_type = Binary)]
    payload_sha256: Vec<u8>,
}

/// Resolves exact whole-batch retries and changed or overlapping submissions while holding L1.
fn find_retry(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    batch: &PlainDmBatch,
) -> Result<Option<PlainSendOutcome>, EnvelopeStorageError> {
    let random_ids: Vec<_> = batch
        .messages
        .iter()
        .map(|message| message.envelope.random_id)
        .collect();
    let rows = diesel::sql_query(
        "SELECT random_id,conv_seq,pts,date,payload_sha256 FROM ab_im.im_envelope_dedup
         WHERE tenant_id=$1 AND app_id=$2 AND conversation_id=$3 AND sender_user_id=$4
           AND random_id=ANY($5)",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(&batch.id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<Array<BigInt>, _>(&random_ids)
    .load::<PriorSend>(tx)?;
    if rows.is_empty() {
        return Ok(None);
    }
    let by_id: HashMap<_, _> = rows.into_iter().map(|row| (row.random_id, row)).collect();
    let partial = by_id.len() != random_ids.len();
    let mut results = Vec::with_capacity(random_ids.len());
    for prepared in &batch.messages {
        let Some(row) = by_id.get(&prepared.envelope.random_id) else {
            continue;
        };
        if partial || row.payload_sha256 != prepared.payload_sha256 {
            return Ok(Some(PlainSendOutcome::Conflict {
                random_id: row.random_id,
                conv_seq: row.conv_seq,
            }));
        }
        results.push(SendResult {
            key: Some(MessageKey {
                conv_seq: row.conv_seq,
                author_user_id: scope.user_id,
                random_id: row.random_id,
            }),
            date_ms: row.date.timestamp_millis(),
            pts: row.pts,
            duplicate: true,
        });
    }
    Ok(Some(PlainSendOutcome::Sent {
        results,
        updates: Vec::new(),
    }))
}

/// Updates the timeline head and the per-member dialog rows (L2).
fn update_head_and_dialogs(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    batch: &PlainDmBatch,
    end: i64,
    date: DateTime<Utc>,
) -> Result<(), EnvelopeStorageError> {
    diesel::sql_query(
        "UPDATE ab_im.im_conversations SET next_conv_seq=$4,top_conv_seq=$4-1,top_date=$5
         WHERE tenant_id=$1 AND app_id=$2 AND conversation_id=$3",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(&batch.id)
    .bind::<BigInt, _>(end)
    .bind::<Timestamptz, _>(date)
    .execute(tx)?;
    for user in batch.participants() {
        let out = user == scope.user_id;
        let mentions = batch
            .messages
            .iter()
            .filter(|message| message.envelope.mentioned_user_ids.contains(&user))
            .count() as i64;
        diesel::sql_query(
            "INSERT INTO ab_im.im_dialogs
               (tenant_id,app_id,conversation_id,user_id,read_inbox_max_conv_seq,
                unread_count,unread_mentions_count,sort_date)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
             ON CONFLICT (tenant_id,app_id,user_id,conversation_id) DO UPDATE SET
               read_inbox_max_conv_seq=greatest(im_dialogs.read_inbox_max_conv_seq,$5),
               unread_count=im_dialogs.unread_count+$6,
               unread_mentions_count=im_dialogs.unread_mentions_count+$7,
               sort_date=$8",
        )
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<Text, _>(&batch.id)
        .bind::<BigInt, _>(user)
        .bind::<BigInt, _>(if out { end - 1 } else { 0 })
        .bind::<BigInt, _>(if out { 0 } else { batch.messages.len() as i64 })
        .bind::<BigInt, _>(if out { 0 } else { mentions })
        .bind::<Timestamptz, _>(date)
        .execute(tx)?;
    }
    Ok(())
}

/// Appends one full-width typed update per member and returns the sender's position (L3).
fn append_account_updates(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    batch: &PlainDmBatch,
    message: &StoredMessage,
    updates: &mut Vec<UpdateMessage>,
    durable_dispatch: bool,
) -> Result<i64, EnvelopeStorageError> {
    let mut sender_pts = None;
    for user in batch.participants() {
        let key = UpdatePartitionKey::User {
            app_id: scope.app_id,
            user_id: user,
        };
        let pts = next_counter_on(tx, PTS_COUNTERS_TABLE, key)?;
        let out = user == scope.user_id;
        if out {
            sender_pts = Some(pts);
        }
        let mentioned = message
            .envelope
            .as_ref()
            .is_some_and(|e| e.mentioned_user_ids.contains(&user));
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateMessage(UpdateMessageCtor {
                message: Some(StoredMessage {
                    out,
                    mentioned,
                    ..message.clone()
                }),
                pts,
                pts_count: 1,
            })),
        };
        let UpdatesEvent::WritePts(written) = build_write_pts_event(
            scope.app_id,
            user,
            if out { scope.device_id } else { 0 },
            pts,
            0,
            update,
        ) else {
            unreachable!("the PTS event builder returns WritePts");
        };
        append_pts_message_on(tx, key, &written)?;
        if durable_dispatch && !out {
            crate::push::offline_outbox::enqueue(tx, scope.tenant_id, scope.app_id, user, pts)?;
        }
        updates.push(written);
    }
    sender_pts.ok_or_else(|| EnvelopeStorageError::Internal("sender PTS missing".into()))
}

#[derive(QueryableByName)]
struct ReplyTarget {
    #[diesel(sql_type = BigInt)]
    sender_user_id: i64,
    #[diesel(sql_type = BigInt)]
    random_id: i64,
}

/// Completes a reply's target and advances its annotations under the locked conversation.
fn update_reply_target(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    conversation_id: &str,
    envelope: &mut MessageEnvelope,
    first_new_seq: i64,
    reply_seq: i64,
) -> Result<(), EnvelopeStorageError> {
    let Some(target) = envelope
        .relation
        .as_mut()
        .and_then(|relation| relation.target.as_mut())
    else {
        return Ok(());
    };
    if target.conv_seq >= first_new_seq {
        return Err(invalid("MESSAGE_NOT_FOUND"));
    }
    let row = diesel::sql_query(
        "UPDATE ab_im.im_messages
            SET reply_count = reply_count + 1, as_of_conv_seq = $5
          WHERE tenant_id = $1 AND app_id = $2 AND conversation_id = $3 AND conv_seq = $4
          RETURNING sender_user_id, random_id",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(conversation_id)
    .bind::<BigInt, _>(target.conv_seq)
    .bind::<BigInt, _>(reply_seq)
    .get_result::<ReplyTarget>(tx)
    .optional()?
    .ok_or_else(|| invalid("MESSAGE_NOT_FOUND"))?;
    target.author_user_id = row.sender_user_id;
    target.random_id = row.random_id;
    tracing::debug!(
        app_id = scope.app_id,
        reply_seq,
        "updated canonical DM reply annotations"
    );
    Ok(())
}

/// Persists the canonical message and the original send result in the same transaction.
fn store_message_and_receipt(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    batch: &PlainDmBatch,
    message: &StoredMessage,
    payload_sha256: &[u8; 32],
    date: DateTime<Utc>,
    pts: i64,
) -> Result<(), EnvelopeStorageError> {
    let key = message.key.as_ref().expect("assigned PLAIN DM key");
    let envelope = message
        .envelope
        .as_ref()
        .expect("validated PLAIN DM envelope");
    diesel::sql_query(
        "INSERT INTO ab_im.im_messages
          (tenant_id,app_id,conversation_id,sender_user_id,random_id,conv_seq,date,envelope)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(&batch.id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<BigInt, _>(key.random_id)
    .bind::<BigInt, _>(key.conv_seq)
    .bind::<Timestamptz, _>(date)
    .bind::<Binary, _>(envelope.encode_to_vec())
    .execute(tx)?;
    diesel::sql_query(
        "INSERT INTO ab_im.im_envelope_dedup
          (tenant_id,app_id,conversation_id,sender_user_id,random_id,conv_seq,date,pts,payload_sha256)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)",
    ).bind::<Uuid, _>(scope.tenant_id).bind::<BigInt, _>(scope.app_id).bind::<Text, _>(&batch.id)
        .bind::<BigInt, _>(scope.user_id).bind::<BigInt, _>(key.random_id)
        .bind::<BigInt, _>(key.conv_seq).bind::<Timestamptz, _>(date).bind::<BigInt, _>(pts)
        .bind::<Binary, _>(payload_sha256.as_slice()).execute(tx)?;
    Ok(())
}

/// Returns a domain validation error without attaching database details.
fn invalid(reason: &str) -> EnvelopeStorageError {
    EnvelopeStorageError::Validation(reason.to_owned())
}
