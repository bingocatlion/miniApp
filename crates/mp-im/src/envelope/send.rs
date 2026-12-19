//! One tenant transaction for PLAIN messages, their receipts, dialogs and account PTS.

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel::sql_types::{Array, BigInt, Binary, Bool, Nullable, SmallInt, Text, Timestamptz, Uuid};
use im_protocol::protocol::{
    geo_point, message_content, message_entity, message_envelope, uk_update, ConversationKind,
    ConversationRef, MediaContent, MediaType, MessageEnvelope, MessageKey, MessagesSendRequest,
    RelationKind, SendResult, SenderKind, StoredMessage, UkUpdate, UpdateMessageCtor,
};
use prost::Message;
use sha2::{Digest, Sha256};

use super::attachment;
use super::sync::{has_sync_baseline_in_scope, with_envelope_scope};
use super::EnvelopeStorageError;
use crate::groups::{
    lock_message_roster, GroupStorageError, GROUP_SEND_MESSAGES, GROUP_SEND_PLAIN,
};
use crate::protocol::auth_scope::AuthSessionScope;
use crate::updates::backends::diesel_unified_backend::{
    append_pts_message_on, next_counter_on, PTS_COUNTERS_TABLE,
};
use crate::updates::types::{UpdateMessage, UpdatePartitionKey, UpdatesEvent};
use crate::updates::write::build_write_pts_event;

mod edit;
mod forward;
mod mutation;
mod reaction;
#[cfg(test)]
mod reaction_tests;
mod retract;

const GROUP_SEND_MEDIA: i64 = 1 << 2;
const MAX_PLAIN_CONTENT_BYTES: usize = 65_536;

#[derive(Clone, Copy)]
enum PlainTarget {
    Private { lo: i64, hi: i64 },
    Group(i64),
}

impl PlainTarget {
    /// Resolves a canonical PLAIN conversation selector in the caller's scope.
    fn resolve(
        scope: &AuthSessionScope,
        conversation: &ConversationRef,
    ) -> Result<Self, EnvelopeStorageError> {
        let (lo, hi) = (conversation.user_lo, conversation.user_hi);
        match ConversationKind::try_from(conversation.kind) {
            Ok(ConversationKind::Dm)
                if conversation.id == 0
                    && lo > 0
                    && lo <= hi
                    && [lo, hi].contains(&scope.user_id) =>
            {
                Ok(Self::Private { lo, hi })
            }
            Ok(ConversationKind::Chat) if conversation.id > 0 && lo == 0 && hi == 0 => {
                Ok(Self::Group(conversation.id))
            }
            _ => Err(invalid("CONVERSATION_INVALID")),
        }
    }

    /// Returns the persistent conversation partition key.
    fn id(self) -> String {
        match self {
            Self::Private { lo, hi } => dm_conversation_id(lo, hi),
            Self::Group(id) => format!("chat:{id}"),
        }
    }
}

/// A validated batch addresses one canonical conversation in the caller's app.
pub(crate) struct PlainBatch {
    id: String,
    target: PlainTarget,
    messages: Vec<PreparedMessage>,
}

/// Constructs a canonical DM conversation ID from the two IM user IDs.
pub fn dm_conversation_id(user_id: i64, peer_id: i64) -> String {
    let lo = user_id.min(peer_id);
    let hi = user_id.max(peer_id);
    format!("dm:{lo}:{hi}")
}

#[derive(Clone)]
struct PreparedMessage {
    envelope: MessageEnvelope,
    payload_sha256: [u8; 32],
    attachment_id: Option<uuid::Uuid>,
    forwarded: bool,
    group_send_mask: i64,
}

/// Account and group positions assigned to one committed message.
struct MessagePositions {
    sender_pts: i64,
    group_pts: Option<i64>,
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

impl PlainBatch {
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
        let target = PlainTarget::resolve(scope, &conversation)?;
        let id = target.id();
        let known_members = match target {
            PlainTarget::Private { lo, hi } => Some([lo, hi]),
            PlainTarget::Group(_) => None,
        };
        let mut random_ids = HashSet::new();
        let mut messages = Vec::with_capacity(request.envelopes.len());
        for envelope in request.envelopes {
            if envelope.conversation.as_ref() != Some(&conversation) {
                return Err(invalid("ENVELOPE_INVALID"));
            }
            if envelope.random_id == 0 || !random_ids.insert(envelope.random_id) {
                return Err(invalid("RANDOM_ID_INVALID"));
            }
            messages.push(prepare_message(scope, known_members, envelope)?);
        }
        if messages.len() != 1 && messages.iter().any(edit::is_edit) {
            return Err(invalid("EDIT_BATCH_UNSUPPORTED"));
        }
        if messages.len() != 1 && messages.iter().any(retract::is_retract) {
            return Err(invalid("RETRACT_BATCH_UNSUPPORTED"));
        }
        if messages.len() != 1 && messages.iter().any(reaction::is_reaction) {
            return Err(invalid("REACTION_BATCH_UNSUPPORTED"));
        }
        Ok(Self {
            id,
            target,
            messages,
        })
    }
}

/// Validates content and calculates the protocol's fingerprint before replacing untrusted fields.
fn prepare_message(
    scope: &AuthSessionScope,
    known_members: Option<[i64; 2]>,
    mut envelope: MessageEnvelope,
) -> Result<PreparedMessage, EnvelopeStorageError> {
    if envelope.version != 1
        || ![0, scope.user_id].contains(&envelope.sender_user_id)
        || ![0, scope.device_id].contains(&envelope.sender_device_id)
        || envelope.sender_kind != 0
    {
        return Err(invalid("ENVELOPE_INVALID"));
    }
    let relation_kind = match envelope.relation.as_ref() {
        None => RelationKind::None,
        Some(relation) if *relation == Default::default() => RelationKind::None,
        Some(relation)
            if relation.kind == RelationKind::Reply as i32
                && relation
                    .target
                    .as_ref()
                    .is_some_and(|target| target.conv_seq > 0) =>
        {
            RelationKind::Reply
        }
        Some(relation) if relation.kind == RelationKind::Edit as i32 => {
            mutation::validate_target(
                scope,
                relation.target.as_ref(),
                "EDIT_TARGET_INVALID",
                "EDIT_FORBIDDEN",
            )?;
            RelationKind::Edit
        }
        Some(relation) if relation.kind == RelationKind::Delete as i32 => {
            mutation::validate_target(
                scope,
                relation.target.as_ref(),
                "RETRACT_TARGET_INVALID",
                "RETRACT_FORBIDDEN",
            )?;
            RelationKind::Delete
        }
        Some(relation) if relation.kind == RelationKind::Reaction as i32 => {
            mutation::exact_target(relation.target.as_ref(), "REACTION_TARGET_INVALID")?;
            RelationKind::Reaction
        }
        _ => return Err(invalid("RELATION_INVALID")),
    };
    let is_reply = relation_kind == RelationKind::Reply;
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
    let (entities, attachment_id, group_send_mask): (
        &[im_protocol::protocol::MessageEntity],
        _,
        _,
    ) = match content.kind.as_ref() {
        Some(message_content::Kind::Edit(input)) if relation_kind == RelationKind::Edit => {
            edit::validate_content(input, content)?;
            (&[], None, GROUP_SEND_PLAIN)
        }
        _ if relation_kind == RelationKind::Edit => return Err(invalid("EDIT_CONTENT_INVALID")),
        _ if relation_kind == RelationKind::Delete => {
            retract::validate_content(content)?;
            (&[], None, 0)
        }
        _ if relation_kind == RelationKind::Reaction => {
            reaction::validate_content(content)?;
            (&[], None, 0)
        }
        Some(message_content::Kind::Text(text)) => {
            if text.text.trim().is_empty() {
                return Err(invalid("MESSAGE_EMPTY"));
            }
            if text.text.chars().count() > 4_096 {
                return Err(invalid("MESSAGE_TOO_LARGE"));
            }
            (&text.entities, None, GROUP_SEND_PLAIN)
        }
        Some(message_content::Kind::Media(media)) if media.r#type == MediaType::Location as i32 => {
            validate_location(media)?;
            (&media.caption_entities, None, GROUP_SEND_MEDIA)
        }
        Some(message_content::Kind::Media(media)) => {
            let specific_restriction = attachment::group_send_restriction(media.r#type)
                .ok_or_else(|| invalid("CONTENT_KIND_FORBIDDEN"))?;
            (
                &media.caption_entities,
                Some(attachment::object_id(media)?),
                GROUP_SEND_MEDIA | specific_restriction,
            )
        }
        Some(message_content::Kind::Forward(input)) => {
            forward::validate_input(scope, input, content, is_reply)?;
            (&[][..], None, 0)
        }
        _ => return Err(invalid("CONTENT_KIND_FORBIDDEN")),
    };
    let size = content.encoded_len();
    if size > MAX_PLAIN_CONTENT_BYTES {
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
        || known_members
            .is_some_and(|members| mentions.iter().any(|mention| !members.contains(mention)))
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
        attachment_id,
        forwarded: false,
        group_send_mask,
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
pub(crate) fn send_plain(
    conn: &mut PgConnection,
    scope: &AuthSessionScope,
    batch: &PlainBatch,
    durable_dispatch: bool,
) -> Result<PlainSendOutcome, EnvelopeStorageError> {
    with_envelope_scope(conn, scope, |tx| {
        if !has_sync_baseline_in_scope(tx, scope)? {
            return Err(invalid("SYNC_BASELINE_REQUIRED"));
        }
        let is_retract = retract::is_retract(&batch.messages[0]);
        // Group membership is locked before its canonical conversation and account queues.
        let (head, recipients, group) = match batch.target {
            PlainTarget::Group(group_id) => {
                let (pts, recipients, restrictions) = lock_message_roster(tx, scope, group_id)
                    .map_err(|error| match error {
                        GroupStorageError::Validation(_) => invalid("GROUP_NOT_AVAILABLE"),
                        GroupStorageError::Database(error) => error.into(),
                    })?;
                (
                    lock_conversation(tx, scope, batch)?,
                    recipients,
                    Some((group_id, pts, restrictions)),
                )
            }
            PlainTarget::Private { lo, hi } => {
                let head = lock_conversation(tx, scope, batch)?;
                let peer = if lo == scope.user_id { hi } else { lo };
                if !is_retract {
                    require_private_recipient(tx, scope, peer)?;
                }
                let recipients = if lo == hi { vec![lo] } else { vec![lo, hi] };
                (head, recipients, None)
            }
        };
        if head.policy != 1 {
            return Err(invalid("E2EE_PLAINTEXT_FORBIDDEN"));
        }
        if let Some(retry) = find_retry(tx, scope, batch)? {
            return Ok(retry);
        }
        if is_retract {
            return retract::apply(tx, scope, batch, head.next_conv_seq, recipients);
        }
        if edit::is_edit(&batch.messages[0]) {
            if let Some((_, _, restrictions)) = group {
                check_group_content(batch.messages.iter(), &recipients, restrictions)?;
            }
            return edit::apply(tx, scope, batch, head.next_conv_seq, recipients);
        }
        if reaction::is_reaction(&batch.messages[0]) {
            return reaction::apply(tx, scope, batch, head.next_conv_seq, recipients);
        }
        let messages = batch
            .messages
            .iter()
            .map(|prepared| forward::resolve(tx, scope, batch.target, prepared))
            .collect::<Result<Vec<_>, _>>()?;
        let date = Utc::now();
        let end = head
            .next_conv_seq
            .checked_add(batch.messages.len() as i64)
            .ok_or_else(|| {
                EnvelopeStorageError::Internal("conversation sequence exhausted".into())
            })?;
        if let Some((group_id, pts, restrictions)) = group {
            check_group_content(
                messages.iter().map(|message| message.as_ref()),
                &recipients,
                restrictions,
            )?;
            advance_group_position(tx, scope, group_id, pts, batch.messages.len())?;
        }
        update_head_and_dialogs(tx, scope, batch, &recipients, end, date)?;
        let mut results = Vec::with_capacity(batch.messages.len());
        let mut updates = Vec::new();
        for (sequence, prepared) in (head.next_conv_seq..end).zip(messages) {
            let prepared = prepared.as_ref();
            let mut envelope = prepared.envelope.clone();
            if let Some(id) = prepared.attachment_id.filter(|_| !prepared.forwarded) {
                attachment::bind_confirmed(tx, scope, &batch.id, id, &mut envelope)?;
            }
            update_reply_target(
                tx,
                scope,
                &batch.id,
                &mut envelope,
                head.next_conv_seq,
                sequence,
                group.map(|(id, _, _)| id),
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
            let sender_pts = append_account_updates(
                tx,
                scope,
                &recipients,
                |_| message.clone(),
                &mut updates,
                durable_dispatch,
            )?;
            store_message_and_receipt(
                tx,
                scope,
                batch,
                &message,
                prepared,
                date,
                MessagePositions {
                    sender_pts,
                    group_pts: group.map(|(_, pts, _)| pts + (sequence - head.next_conv_seq) + 1),
                },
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
            basic_group = group.is_some(),
            "stored PLAIN message batch"
        );
        Ok(PlainSendOutcome::Sent { results, updates })
    })
}

#[derive(QueryableByName)]
struct Allowed {
    #[diesel(sql_type = Bool)]
    allowed: bool,
}

/// Preserves the private recipient and block-list policy.
fn require_private_recipient(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    peer: i64,
) -> Result<(), EnvelopeStorageError> {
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
    Ok(())
}

/// Checks the same target and media admission used by send before staging unencrypted bytes.
#[cfg(feature = "gateway-bin")]
pub(crate) fn authorize_attachment_target(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    conversation: &ConversationRef,
) -> Result<String, EnvelopeStorageError> {
    let target = PlainTarget::resolve(scope, conversation)?;
    let id = target.id();
    match target {
        PlainTarget::Private { lo, hi } => {
            require_private_recipient(tx, scope, if lo == scope.user_id { hi } else { lo })?;
            let state: Allowed = diesel::sql_query(
                "SELECT EXISTS(SELECT 1 FROM mp_im.read_protocol_user_profile($1,$2,$3))
                 AND NOT EXISTS(SELECT 1 FROM ab_im.im_conversations WHERE tenant_id=$1 AND app_id=$2
                     AND conversation_id=$4 AND policy<>1) AS allowed",
            )
            .bind::<Uuid, _>(scope.tenant_id)
            .bind::<BigInt, _>(scope.app_id)
            .bind::<BigInt, _>(scope.user_id)
            .bind::<Text, _>(&id)
            .get_result(tx)?;
            if !state.allowed {
                return Err(invalid("CONVERSATION_NOT_ALLOWED"));
            }
        }
        PlainTarget::Group(group) => {
            let (_, _, restrictions) =
                lock_message_roster(tx, scope, group).map_err(|error| match error {
                    GroupStorageError::Validation(_) => invalid("GROUP_NOT_AVAILABLE"),
                    GroupStorageError::Database(error) => error.into(),
                })?;
            if restrictions & (GROUP_SEND_MESSAGES | GROUP_SEND_MEDIA) != 0 {
                return Err(invalid("GROUP_SEND_FORBIDDEN"));
            }
        }
    }
    Ok(id)
}

/// Applies current send restrictions and verifies mentions against the committed audience.
fn check_group_content<'a>(
    messages: impl Iterator<Item = &'a PreparedMessage>,
    recipients: &[i64],
    restrictions: i64,
) -> Result<(), EnvelopeStorageError> {
    for prepared in messages {
        let envelope = &prepared.envelope;
        if restrictions & (GROUP_SEND_MESSAGES | prepared.group_send_mask) != 0 {
            return Err(invalid("GROUP_SEND_FORBIDDEN"));
        }
        if envelope
            .mentioned_user_ids
            .iter()
            .any(|id| recipients.binary_search(id).is_err())
        {
            return Err(invalid("MENTIONS_INVALID"));
        }
    }
    Ok(())
}

/// Advances the membership-visible position while the group's roster row is locked.
fn advance_group_position(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    group_id: i64,
    start: i64,
    count: usize,
) -> Result<(), EnvelopeStorageError> {
    let end = start
        .checked_add(count as i64)
        .ok_or_else(|| EnvelopeStorageError::Internal("group position exhausted".into()))?;
    diesel::sql_query("UPDATE ab_im.chats SET pts=$4 WHERE tenant_id=$1 AND app_id=$2 AND id=$3")
        .bind::<Uuid, _>(scope.tenant_id)
        .bind::<BigInt, _>(scope.app_id)
        .bind::<BigInt, _>(group_id)
        .bind::<BigInt, _>(end)
        .execute(tx)?;
    Ok(())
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
    batch: &PlainBatch,
) -> Result<ConversationHead, EnvelopeStorageError> {
    let (kind, lo, hi, chat_id) = match batch.target {
        PlainTarget::Private { lo, hi } => (ConversationKind::Dm as i16, lo, hi, None),
        PlainTarget::Group(id) => (ConversationKind::Chat as i16, 0, 0, Some(id)),
    };
    diesel::sql_query(
        "INSERT INTO ab_im.im_conversations (tenant_id,app_id,conversation_id,kind,user_lo,user_hi,chat_id)
         VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(&batch.id)
    .bind::<SmallInt, _>(kind)
    .bind::<BigInt, _>(lo)
    .bind::<BigInt, _>(hi)
    .bind::<Nullable<BigInt>, _>(chat_id)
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
    batch: &PlainBatch,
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
    batch: &PlainBatch,
    recipients: &[i64],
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
    for &user in recipients {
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
    recipients: &[i64],
    project: impl Fn(i64) -> StoredMessage,
    updates: &mut Vec<UpdateMessage>,
    durable_dispatch: bool,
) -> Result<i64, EnvelopeStorageError> {
    let mut sender_pts = None;
    for &user in recipients {
        let key = UpdatePartitionKey::User {
            app_id: scope.app_id,
            user_id: user,
        };
        let pts = next_counter_on(tx, PTS_COUNTERS_TABLE, key)?;
        let submits = user == scope.user_id;
        if submits {
            sender_pts = Some(pts);
        }
        let mut message = project(user);
        super::project_forward_origin(&mut message);
        message.out = message
            .key
            .as_ref()
            .is_some_and(|key| key.author_user_id == user);
        message.mentioned = message
            .envelope
            .as_ref()
            .is_some_and(|e| e.mentioned_user_ids.contains(&user));
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateMessage(UpdateMessageCtor {
                message: Some(message),
                pts,
                pts_count: 1,
            })),
        };
        let UpdatesEvent::WritePts(written) = build_write_pts_event(
            scope.app_id,
            user,
            if submits { scope.device_id } else { 0 },
            pts,
            0,
            update,
        ) else {
            unreachable!("the PTS event builder returns WritePts");
        };
        append_pts_message_on(tx, key, &written)?;
        if durable_dispatch && !submits {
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
    group_id: Option<i64>,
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
            AND retracted_at_conv_seq = 0
            AND ($6::bigint IS NULL OR EXISTS (
                SELECT 1 FROM ab_im.group_member_period m
                WHERE m.tenant_id=$1 AND m.app_id=$2 AND m.peer_id=$6 AND m.peer_type='chat'
                  AND m.user_id=$7 AND ab_im.im_messages.group_pts > m.joined_pts
                  AND (m.left_pts IS NULL OR ab_im.im_messages.group_pts <= m.left_pts)
                  AND (m.state='joined' OR m.left_pts IS NOT NULL)
            ))
          RETURNING sender_user_id, random_id",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(conversation_id)
    .bind::<BigInt, _>(target.conv_seq)
    .bind::<BigInt, _>(reply_seq)
    .bind::<Nullable<BigInt>, _>(group_id)
    .bind::<BigInt, _>(scope.user_id)
    .get_result::<ReplyTarget>(tx)
    .optional()?
    .ok_or_else(|| invalid("MESSAGE_NOT_FOUND"))?;
    target.author_user_id = row.sender_user_id;
    target.random_id = row.random_id;
    tracing::debug!(
        app_id = scope.app_id,
        reply_seq,
        "updated canonical reply annotations"
    );
    Ok(())
}

/// Persists the canonical message and the original send result in the same transaction.
fn store_message_and_receipt(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    batch: &PlainBatch,
    message: &StoredMessage,
    prepared: &PreparedMessage,
    date: DateTime<Utc>,
    positions: MessagePositions,
) -> Result<(), EnvelopeStorageError> {
    let key = message.key.as_ref().expect("assigned PLAIN message key");
    let envelope = message.envelope.as_ref().expect("validated PLAIN envelope");
    diesel::sql_query(
        "INSERT INTO ab_im.im_messages
          (tenant_id,app_id,conversation_id,sender_user_id,random_id,conv_seq,date,envelope,group_pts,attachment_id,forwarded_attachment_id)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)",
    )
    .bind::<Uuid, _>(scope.tenant_id)
    .bind::<BigInt, _>(scope.app_id)
    .bind::<Text, _>(&batch.id)
    .bind::<BigInt, _>(scope.user_id)
    .bind::<BigInt, _>(key.random_id)
    .bind::<BigInt, _>(key.conv_seq)
    .bind::<Timestamptz, _>(date)
    .bind::<Binary, _>(envelope.encode_to_vec())
    .bind::<Nullable<BigInt>, _>(positions.group_pts)
    .bind::<Nullable<Uuid>, _>(prepared.attachment_id.filter(|_| !prepared.forwarded))
    .bind::<Nullable<Uuid>, _>(prepared.attachment_id.filter(|_| prepared.forwarded))
    .execute(tx)?;
    store_send_receipt(tx, scope, batch, key, date, positions.sender_pts, prepared)
}

/// Records the immutable result used by regular sends and timeline mutations.
fn store_send_receipt(
    tx: &mut PgConnection,
    scope: &AuthSessionScope,
    batch: &PlainBatch,
    key: &MessageKey,
    date: DateTime<Utc>,
    pts: i64,
    prepared: &PreparedMessage,
) -> Result<(), EnvelopeStorageError> {
    diesel::sql_query(
        "INSERT INTO ab_im.im_envelope_dedup
          (tenant_id,app_id,conversation_id,sender_user_id,random_id,conv_seq,date,pts,payload_sha256)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)",
    ).bind::<Uuid, _>(scope.tenant_id).bind::<BigInt, _>(scope.app_id).bind::<Text, _>(&batch.id)
        .bind::<BigInt, _>(scope.user_id).bind::<BigInt, _>(key.random_id)
        .bind::<BigInt, _>(key.conv_seq).bind::<Timestamptz, _>(date).bind::<BigInt, _>(pts)
        .bind::<Binary, _>(prepared.payload_sha256.as_slice()).execute(tx)?;
    Ok(())
}

/// Returns a domain validation error without attaching database details.
fn invalid(reason: &str) -> EnvelopeStorageError {
    EnvelopeStorageError::Validation(reason.to_owned())
}

#[cfg(test)]
mod forward_tests {
    use super::*;
    use im_protocol::protocol::{ForwardContent, MessageContent};

    /// Accepts a reference-only forward for resolution under the authenticated send transaction.
    #[test]
    fn should_prepare_a_full_width_forward_without_trusting_client_content() {
        let owner = 9_007_199_254_740_993;
        let scope = AuthSessionScope {
            tenant_id: uuid::Uuid::from_u128(1),
            app_id: 91,
            user_id: owner,
            device_id: 5,
            protocol_session_id: 7,
            auth_session_id: uuid::Uuid::from_u128(2),
        };
        let chat = |id| ConversationRef {
            kind: ConversationKind::Chat as i32,
            id,
            ..Default::default()
        };
        let request = MessagesSendRequest {
            envelopes: vec![MessageEnvelope {
                version: 1,
                random_id: 801,
                conversation: Some(chat(21)),
                payload: Some(message_envelope::Payload::Plain(MessageContent {
                    kind: Some(message_content::Kind::Forward(ForwardContent {
                        from: Some(chat(20)),
                        source: Some(MessageKey {
                            conv_seq: owner + 9,
                            author_user_id: owner + 1,
                            random_id: 83,
                        }),
                        ..Default::default()
                    })),
                    ..Default::default()
                })),
                ..Default::default()
            }],
            ..Default::default()
        };
        let batch = PlainBatch::prepare(&scope, request)
            .expect("reference must reach the scoped transaction");
        assert_eq!(batch.id, "chat:21");
        assert_eq!(batch.messages[0].envelope.sender_user_id, owner);
    }
}

#[cfg(test)]
mod retract_tests {
    use super::*;
    use im_protocol::protocol::{DeleteContent, MessageContent, MessageRelation};

    /// Resolves a delete-for-everyone operation with immutable, full-width author and message keys.
    #[test]
    fn should_prepare_a_retract_without_accepting_a_forged_author() {
        let author = 9_007_199_254_740_993;
        let scope = AuthSessionScope {
            tenant_id: uuid::Uuid::from_u128(1),
            app_id: 91,
            user_id: author,
            device_id: 5,
            protocol_session_id: 7,
            auth_session_id: uuid::Uuid::from_u128(2),
        };
        let key = MessageKey {
            conv_seq: author + 5,
            author_user_id: author,
            random_id: -author,
        };
        let request = |target: MessageKey| MessagesSendRequest {
            envelopes: vec![MessageEnvelope {
                version: 1,
                conversation: Some(ConversationRef {
                    kind: ConversationKind::Dm as i32,
                    user_lo: author,
                    user_hi: author + 1,
                    ..Default::default()
                }),
                random_id: 37,
                relation: Some(MessageRelation {
                    kind: RelationKind::Delete as i32,
                    target: Some(target),
                }),
                payload: Some(message_envelope::Payload::Plain(MessageContent {
                    kind: Some(message_content::Kind::Delete(DeleteContent {})),
                    ..Default::default()
                })),
                ..Default::default()
            }],
            ..Default::default()
        };
        let batch = PlainBatch::prepare(&scope, request(key.clone()))
            .expect("valid withdrawal must reach storage");
        assert_eq!(
            batch.messages[0]
                .envelope
                .relation
                .as_ref()
                .unwrap()
                .target
                .as_ref(),
            Some(&key)
        );
        assert!(matches!(
            PlainBatch::prepare(&scope, request(MessageKey { author_user_id: author + 1, ..key })),
            Err(EnvelopeStorageError::Validation(reason)) if reason == "RETRACT_FORBIDDEN"
        ));
    }
}

#[cfg(test)]
mod edit_tests {
    use super::*;
    use im_protocol::protocol::{EditContent, MessageContent, MessageRelation, TextContent};

    /// A text edit addresses a committed row by all three server-issued coordinates.
    #[test]
    fn should_prepare_an_author_owned_text_edit_with_the_full_message_key() {
        let owner = 9_007_199_254_740_993;
        let scope = AuthSessionScope {
            tenant_id: uuid::Uuid::from_u128(1),
            app_id: 91,
            user_id: owner,
            device_id: 5,
            protocol_session_id: 7,
            auth_session_id: uuid::Uuid::from_u128(2),
        };
        let original = MessageKey {
            conv_seq: owner + 9,
            author_user_id: owner,
            random_id: -83,
        };
        let request = MessagesSendRequest {
            envelopes: vec![MessageEnvelope {
                version: 1,
                random_id: 801,
                conversation: Some(ConversationRef {
                    kind: ConversationKind::Dm as i32,
                    user_lo: owner,
                    user_hi: owner + 1,
                    ..Default::default()
                }),
                relation: Some(MessageRelation {
                    kind: RelationKind::Edit as i32,
                    target: Some(original.clone()),
                }),
                payload: Some(message_envelope::Payload::Plain(MessageContent {
                    kind: Some(message_content::Kind::Edit(Box::new(EditContent {
                        content: Some(Box::new(MessageContent {
                            kind: Some(message_content::Kind::Text(TextContent {
                                text: "corrected".into(),
                                ..Default::default()
                            })),
                            ..Default::default()
                        })),
                    }))),
                    ..Default::default()
                })),
                ..Default::default()
            }],
            ..Default::default()
        };
        let batch = PlainBatch::prepare(&scope, request).expect("valid edit must reach storage");
        let edit = &batch.messages[0].envelope;
        assert_eq!(edit.sender_user_id, owner);
        assert_eq!(
            edit.relation.as_ref().unwrap().target.as_ref(),
            Some(&original)
        );
        assert_ne!(edit.random_id, original.random_id);
    }
}
