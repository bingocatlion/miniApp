//! Full-width cursors for negotiated Wire2 account synchronization.

use super::dialog_pin::USER_PEER_TYPE;
use super::types::{extract_peer_coords, extract_update_list, LocalMessage, CHAT_PEER_TYPE};
use crate::errors::SdkError;
use crate::update_state::UpdatesStateSnapshot;
use im_protocol::protocol::{
    geo_point, message_content, message_envelope, message_media, peer, qts_entry, uk_message,
    uk_update, uk_updates, updates_difference, updates_state, Chat, ConversationKind,
    ConversationRef, MediaContent, MediaType, MessageCtor, MessageEntity, MessageKey, MessageMedia,
    MessageMediaGeoCtor, Peer, PeerUserCtor, RelationKind, StateEntry, StoredMessage, SyncState,
    UkMessage, UkUpdates, UpdatesDifference, UpdatesGetStateResponse, User,
};

/// Encodes all account positions for the current Wire2 difference request.
pub(super) fn encode_cursor(state: UpdatesStateSnapshot) -> SyncState {
    SyncState {
        pts: state.pts,
        qts: state.qts,
        seq: state.seq,
        date: state.date,
    }
}

/// Reads a v2 baseline established on the authenticated connection.
pub(super) fn decode_baseline(
    response: UpdatesGetStateResponse,
) -> Result<UpdatesStateSnapshot, SdkError> {
    let legacy = response.result.and_then(|state| state.kind);
    if !matches!(legacy, Some(updates_state::Kind::UpdatesState(state)) if state.has_im_state) {
        return Err(SdkError::Serialization(
            "envelope v2 getState lacks an established baseline".into(),
        ));
    }
    decode_cursor(response.sync_state)
}

/// Validates a full-width response position before it goes into local storage.
fn decode_cursor(value: Option<SyncState>) -> Result<UpdatesStateSnapshot, SdkError> {
    let value = value
        .ok_or_else(|| SdkError::Serialization("envelope v2 response lacks sync_state".into()))?;
    if value.pts < 0 || value.qts < 0 || value.seq < 0 || value.date < 0 {
        return Err(SdkError::Serialization(
            "envelope v2 response contains a negative position".into(),
        ));
    }
    Ok(UpdatesStateSnapshot {
        pts: value.pts,
        qts: value.qts,
        seq: value.seq,
        date: value.date,
    })
}

/// Verifies the full-width position carried by both layers of a plain cache reset response.
pub(super) fn validate_plain_reset(
    reset: &im_protocol::protocol::UpdatesDifferenceTooLongCtor,
    state: Option<&SyncState>,
) -> Result<(), SdkError> {
    if (!reset.pts_too_long && !reset.seq_too_long) || reset.state.as_ref() != state {
        return Err(unsupported_page());
    }
    decode_cursor(state.cloned()).map(|_| ())
}

/// Identifies out-of-range PTS or SEQ reports without treating inbox recovery as a plain reset.
pub(super) fn plain_position_ahead(error: &SdkError) -> bool {
    position_ahead_details(error)
        .is_some_and(|details| matches!(details["queue"].as_str(), Some("pts" | "seq")))
}

/// Accepts a lower device head only when the reported source equals the request position.
pub(super) fn inbox_position_ahead(error: &SdkError, requested_qts: i64) -> Option<i64> {
    let details = position_ahead_details(error)?;
    let client = details["client"].as_str()?.parse::<i64>().ok()?;
    let server = details["server"].as_str()?.parse::<i64>().ok()?;
    (details["queue"].as_str() == Some("qts")
        && client == requested_qts
        && (0..client).contains(&server))
    .then_some(server)
}

/// Decodes a named range error from either the gateway message or its direct form.
fn position_ahead_details(error: &SdkError) -> Option<serde_json::Value> {
    let crate::SdkError {
        diagnostic: crate::SdkErrorKind::Api { code: 400, message },
        ..
    } = error
    else {
        return None;
    };
    let message = message.strip_prefix("RPC error: 400 - ").unwrap_or(message);
    message
        .strip_prefix("SYNC_POSITION_AHEAD: ")
        .and_then(|details| serde_json::from_str::<serde_json::Value>(details).ok())
}

/// Recognizes the guard that reports an ACK beyond this connection's delivery watermark.
pub(super) fn inbox_ack_beyond_delivered(error: &SdkError) -> bool {
    let crate::SdkError {
        diagnostic: crate::SdkErrorKind::Api { code: 400, message },
        ..
    } = error
    else {
        return false;
    };
    let message = message.strip_prefix("RPC error: 400 - ").unwrap_or(message);
    let reason = message
        .split_once(": ")
        .map_or(message, |(reason, _)| reason);
    reason == "QTS_ACK_BEYOND_DELIVERED"
}

/// A validated v2 page for the account PTS and state queues.
pub(super) struct EnvelopeDifferencePage {
    pub cursor: UpdatesStateSnapshot,
    pub has_more: bool,
    pub users: Vec<User>,
    pub chats: Vec<Chat>,
    pub state_entries: Vec<StateEntry>,
    pub inbox_confirmation_items: usize,
    from_pts: i64,
    updates: Vec<PlainDifferenceUpdate>,
}

/// The server assigns legacy messages to the slots between canonical updates.
pub(super) enum PlainDifferenceUpdate {
    Legacy(Box<UkMessage>),
    Canonical(CanonicalAccountUpdate),
}

/// A canonical PLAIN effect that advances the account PTS by one.
pub(super) enum CanonicalAccountUpdate {
    Message(Box<CanonicalMessage>),
    Read(PlainReadReceipt),
}

/// A validated read position in the authenticated account's private dialog.
pub(super) struct PlainReadReceipt {
    pub peer_id: i64,
    pub max_conv_seq: i64,
    pub direction: ReadDirection,
    pub pts: i64,
}

/// Inbox receipts carry the reader's authoritative remaining unread count.
pub(super) enum ReadDirection {
    Inbox { unread_count: i32 },
    Outbox,
}

/// Carries both the typed message and its validated local projection to the atomic batch.
pub(super) struct CanonicalMessage {
    pub local: LocalMessage,
    pub stored: StoredMessage,
    pub pts: i64,
}

impl CanonicalMessage {
    /// Distinguishes a revision of the original row from an incoming message.
    pub(super) fn rewrites_existing(&self) -> bool {
        self.local.edit_date.is_some()
            || im_protocol::wire2::retraction::withdrawal_position(&self.stored).is_some()
            || self
                .stored
                .annotations
                .as_ref()
                .is_some_and(|value| value.reaction_revision.is_some())
    }
}

impl EnvelopeDifferencePage {
    /// Skips the prefix covered by a live packet while the difference request was in flight.
    pub fn updates_after(&self, committed_pts: i64) -> &[PlainDifferenceUpdate] {
        let covered = committed_pts.saturating_sub(self.from_pts).max(0);
        let skip = usize::try_from(covered).unwrap_or(usize::MAX);
        &self.updates[skip.min(self.updates.len())..]
    }
}

/// Validates every covered PTS and the bounds of the coalesced SEQ entries.
pub(super) fn decode_difference_page(
    from: &SyncState,
    difference: &UpdatesDifference,
    sync_state: Option<SyncState>,
    app_id: i64,
    current_user: Option<i64>,
    applied_qts: i64,
) -> Result<EnvelopeDifferencePage, SdkError> {
    let covered = decode_cursor(sync_state)?;
    if covered.qts < from.qts || covered.seq < from.seq {
        return Err(unsupported_page());
    }
    let (legacy, canonical, users, chats, state_entries, qts_entries, has_more) =
        match difference.kind.as_ref() {
            Some(updates_difference::Kind::UpdatesDifference(page))
                if page.new_encrypted_messages.is_empty() && page.channel_hints.is_empty() =>
            {
                (
                    page.new_messages.as_slice(),
                    page.other_updates.as_slice(),
                    page.users.as_slice(),
                    page.chats.as_slice(),
                    page.state_entries.as_slice(),
                    page.qts_entries.as_slice(),
                    false,
                )
            }
            Some(updates_difference::Kind::UpdatesDifferenceSlice(page))
                if page.new_encrypted_messages.is_empty() && page.channel_hints.is_empty() =>
            {
                (
                    page.new_messages.as_slice(),
                    page.other_updates.as_slice(),
                    page.users.as_slice(),
                    page.chats.as_slice(),
                    page.state_entries.as_slice(),
                    page.qts_entries.as_slice(),
                    true,
                )
            }
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(_))
                if covered.seq == from.seq && covered.qts == from.qts =>
            {
                (&[][..], &[][..], &[][..], &[][..], &[][..], &[][..], false)
            }
            _ => return Err(unsupported_page()),
        };
    let inbox_confirmation_items =
        inbox_confirmation_count(qts_entries, from.qts, covered.qts, applied_qts)
            .ok_or_else(unsupported_page)?;
    // Superseded entries leave holes in SEQ, so only order and the covered interval constrain them.
    let mut previous_seq = from.seq;
    for entry in state_entries {
        if entry.seq <= previous_seq || entry.seq > covered.seq || !is_valid_state_entry(entry) {
            return Err(SdkError::Serialization(
                "invalid envelope v2 state entry in difference".into(),
            ));
        }
        previous_seq = entry.seq;
    }

    let count = i64::try_from(legacy.len() + canonical.len()).map_err(|_| unsupported_page())?;
    if from.pts.checked_add(count) != Some(covered.pts) {
        return Err(unsupported_page());
    }

    let mut updates = Vec::with_capacity(legacy.len() + canonical.len());
    let mut legacy = legacy.iter();
    let mut pts = from.pts;
    for update in canonical {
        let kind = update.kind.as_ref().ok_or_else(unsupported_page)?;
        let position = canonical_account_pts(kind).ok_or_else(unsupported_page)?;
        if position <= pts || position > covered.pts {
            return Err(unsupported_page());
        }
        // Canonical entries identify their own PTS. Legacy messages occupy the intervening slots.
        for _ in pts + 1..position {
            updates.push(next_legacy_message(&mut legacy)?);
        }
        let update = decode_canonical_account_update(kind, app_id, current_user)
            .ok_or_else(unsupported_page)?;
        updates.push(PlainDifferenceUpdate::Canonical(update));
        pts = position;
    }
    for _ in pts..covered.pts {
        updates.push(next_legacy_message(&mut legacy)?);
    }

    Ok(EnvelopeDifferencePage {
        cursor: covered,
        has_more,
        users: users.to_vec(),
        chats: chats.to_vec(),
        state_entries: state_entries.to_vec(),
        inbox_confirmation_items,
        from_pts: from.pts,
        updates,
    })
}

/// Counts valid device entries plus one when the covered interval contains any holes.
pub(super) fn inbox_confirmation_count(
    entries: &[im_protocol::protocol::QtsEntry],
    after: i64,
    covered: i64,
    applied: i64,
) -> Option<usize> {
    let mut previous = after;
    let mut covered_hole = false;
    for entry in entries {
        if entry.qts <= previous || entry.qts > covered || entry.date_ms < 0 {
            return None;
        }
        // Replays already consumed by the SDK can be dropped. New entries need a known policy.
        if entry.qts > applied && !can_skip_device_update(entry) {
            return None;
        }
        covered_hole |= entry.qts > previous.saturating_add(1);
        previous = entry.qts;
    }
    covered_hole |= covered > previous;
    Some(entries.len() + usize::from(covered_hole))
}

/// Allows open device updates whose type is unknown to this SDK generation.
fn can_skip_device_update(entry: &im_protocol::protocol::QtsEntry) -> bool {
    matches!(entry.kind.as_ref(), Some(qts_entry::Kind::DeviceUpdate(update)) if !update.r#type.is_empty())
}

/// Matches the bounds and tombstone invariant of the server's canonical state table.
fn is_valid_state_entry(entry: &StateEntry) -> bool {
    !entry.entity_key.is_empty()
        && !entry.entity_key.contains('\0')
        && entry.entity_key.chars().count() <= 200
        && entry.rev >= 0
        && entry
            .data
            .as_ref()
            .is_none_or(|data| !entry.removed && data.len() <= 65_536)
}

/// Validates the legacy message assigned to one position in a negotiated page.
fn next_legacy_message<'a>(
    messages: &mut impl Iterator<Item = &'a UkMessage>,
) -> Result<PlainDifferenceUpdate, SdkError> {
    messages
        .next()
        .filter(|message| is_valid_envelope_plain_message(message))
        .map(|message| PlainDifferenceUpdate::Legacy(Box::new(message.clone())))
        .ok_or_else(unsupported_page)
}

/// Checks that a v2 plain message has coordinates understood by the local message applier.
fn is_valid_envelope_plain_message(message: &UkMessage) -> bool {
    let (id, target) = match message.kind.as_ref() {
        Some(uk_message::Kind::Message(inner)) => (inner.id, inner.peer_id.as_ref()),
        Some(uk_message::Kind::MessageZymix(inner)) => (inner.id, inner.peer_id.as_ref()),
        _ => return false,
    };
    id > 0 && extract_peer_coords(target).is_some_and(|(kind, id)| kind > 0 && id > 0)
}

/// Reports that the caller must keep the previous cursor because the page needs more sync handlers.
fn unsupported_page() -> SdkError {
    SdkError::Serialization(
        "envelope v2 difference is outside the supported plain-message page contract".into(),
    )
}

/// A packet whose PTS, SEQ, and QTS positions can be committed from the current device cursor.
pub(super) struct EnvelopePush {
    pub cursor: UpdatesStateSnapshot,
    pub account_updates: Vec<CanonicalAccountUpdate>,
    pub state_entries: Vec<StateEntry>,
    pub inbox_confirmation_items: usize,
    pub held_inbox_positions: Vec<i64>,
}

/// Describes how the current link may consume device entries in a push.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InboxPushMode {
    AwaitDifference,
    Apply,
    Buffer,
}

/// Validates each queue position before staging any of the packet's effects.
pub(super) fn decode_push(
    updates: &UkUpdates,
    mut cursor: UpdatesStateSnapshot,
    app_id: i64,
    current_user: Option<i64>,
    inbox_mode: InboxPushMode,
) -> Option<EnvelopePush> {
    if !has_canonical_push_wrapper(updates) {
        return None;
    }
    let mut account_updates = Vec::new();
    let mut state_entries = Vec::new();
    let mut inbox_confirmation_items = 0;
    let mut held_inbox_positions = Vec::new();
    for update in extract_update_list(updates) {
        match update.kind.as_ref()? {
            uk_update::Kind::UpdateState(update) => {
                let entry = update.entry.as_ref()?;
                if entry.seq <= 0 || !is_valid_state_entry(entry) {
                    return None;
                }
                if entry.seq <= cursor.seq {
                    continue;
                }
                if cursor.seq.checked_add(1) != Some(entry.seq) {
                    return None;
                }
                state_entries.push(entry.clone());
                cursor.seq = entry.seq;
            }
            uk_update::Kind::UpdateQts(update) => {
                let entry = update.entry.as_ref()?;
                if inbox_mode == InboxPushMode::AwaitDifference
                    || entry.qts <= 0
                    || entry.date_ms < 0
                {
                    return None;
                }
                if entry.qts <= cursor.qts {
                    continue;
                }
                if !can_skip_device_update(entry) {
                    return None;
                }
                if inbox_mode == InboxPushMode::Buffer
                    || cursor.qts.checked_add(1) != Some(entry.qts)
                {
                    held_inbox_positions.push(entry.qts);
                    continue;
                }
                inbox_confirmation_items += 1;
                cursor.qts = entry.qts;
            }
            kind => {
                let pts = canonical_account_pts(kind)?;
                if pts <= cursor.pts {
                    continue;
                }
                if cursor.pts.checked_add(1) != Some(pts) {
                    return None;
                }
                account_updates.push(decode_canonical_account_update(kind, app_id, current_user)?);
                cursor.pts = pts;
            }
        }
    }
    Some(EnvelopePush {
        cursor,
        account_updates,
        state_entries,
        inbox_confirmation_items,
        held_inbox_positions,
    })
}

/// Checks the wrapper shared by the canonical PTS, QTS, and SEQ packets.
fn has_canonical_push_wrapper(updates: &UkUpdates) -> bool {
    match updates.kind.as_ref() {
        Some(uk_updates::Kind::UpdateShort(_)) => true,
        Some(uk_updates::Kind::Updates(packet)) => {
            packet.seq == 0 && packet.users.is_empty() && packet.chats.is_empty()
        }
        Some(uk_updates::Kind::UpdatesCombined(packet)) => {
            packet.seq == 0
                && packet.seq_start == 0
                && packet.users.is_empty()
                && packet.chats.is_empty()
        }
        _ => false,
    }
}

/// Reads account positions advertised by a typed push before its effects reach local storage.
pub(super) fn observed_dialog_positions(updates: &UkUpdates) -> (i64, i64) {
    if !has_canonical_push_wrapper(updates) {
        return (0, 0);
    }
    let (mut pts, mut seq) = (0, 0);
    for update in extract_update_list(updates) {
        match update.kind.as_ref() {
            Some(uk_update::Kind::UpdateState(state)) => {
                if let Some(entry) = state
                    .entry
                    .as_ref()
                    .filter(|entry| is_valid_state_entry(entry))
                {
                    seq = seq.max(entry.seq);
                }
            }
            Some(kind)
                if update.is_canonical_read_receipt()
                    || matches!(kind, uk_update::Kind::UpdateMessage(message)
                        if message.message.as_ref().is_some_and(|message| message.envelope.is_some())) =>
            {
                pts = pts.max(canonical_account_pts(kind).unwrap_or_default());
            }
            _ => {}
        }
    }
    (pts, seq)
}

/// Extracts a positive PTS from a canonical update that covers exactly one position.
fn canonical_account_pts(kind: &uk_update::Kind) -> Option<i64> {
    let (pts, count) = match kind {
        uk_update::Kind::UpdateMessage(update) => (update.pts, update.pts_count),
        uk_update::Kind::UpdateReadHistoryInbox(update) => (update.pts, update.pts_count),
        uk_update::Kind::UpdateReadHistoryOutbox(update) => (update.pts, update.pts_count),
        _ => return None,
    };
    (pts > 0 && count == 1).then_some(pts)
}

/// Decodes the typed effect once the update's PTS has been validated.
fn decode_canonical_account_update(
    kind: &uk_update::Kind,
    app_id: i64,
    current_user: Option<i64>,
) -> Option<CanonicalAccountUpdate> {
    let (conversation, max_conv_seq, direction, pts) = match kind {
        uk_update::Kind::UpdateMessage(update) => {
            return Some(CanonicalAccountUpdate::Message(Box::new(
                decode_canonical_message(update, app_id, current_user)?,
            )));
        }
        uk_update::Kind::UpdateReadHistoryInbox(update)
            if update.max_hlc == 0 && update.still_unread_count >= 0 =>
        {
            (
                update.conversation.as_ref()?,
                update.max_conv_seq,
                ReadDirection::Inbox {
                    unread_count: update.still_unread_count,
                },
                update.pts,
            )
        }
        uk_update::Kind::UpdateReadHistoryOutbox(update) if update.max_hlc == 0 => (
            update.conversation.as_ref()?,
            update.max_conv_seq,
            ReadDirection::Outbox,
            update.pts,
        ),
        _ => return None,
    };
    let peer_id = private_peer(conversation, current_user?)?;
    (max_conv_seq > 0).then_some(CanonicalAccountUpdate::Read(PlainReadReceipt {
        peer_id,
        max_conv_seq,
        direction,
        pts,
    }))
}

/// Pairs the validated display message with its full envelope and account position.
fn decode_canonical_message(
    update: &im_protocol::protocol::UpdateMessageCtor,
    app_id: i64,
    current_user: Option<i64>,
) -> Option<CanonicalMessage> {
    let mut stored = update.message.as_ref()?.clone();
    if let Some(annotations) = stored.annotations.as_mut() {
        if let Some(edit) = annotations.live_edit.take() {
            if annotations.edited_content.is_some()
                || annotations.revision != 0
                || annotations.edit_date_ms != 0
                || annotations.as_of_conv_seq != 0
                || annotations.reply_count != 0
            {
                return None;
            }
            annotations.edited_content = Some(edit.content?);
            annotations.revision = edit.revision;
            annotations.edit_date_ms = edit.edit_date_ms;
            annotations.as_of_conv_seq = edit.as_of_conv_seq;
            annotations.reply_count = edit.reply_count;
        }
    }
    let local = decode_plain_content(&stored, app_id, current_user)?;
    Some(CanonicalMessage {
        local,
        stored,
        pts: update.pts,
    })
}

/// Returns the other participant for a private conversation with a canonical identity.
pub(crate) fn private_peer(conversation: &ConversationRef, owner_id: i64) -> Option<i64> {
    if conversation.kind != ConversationKind::Dm as i32
        || conversation.id != 0
        || conversation.user_lo <= 0
        || conversation.user_hi < conversation.user_lo
    {
        return None;
    }
    match owner_id {
        id if id == conversation.user_lo => Some(conversation.user_hi),
        id if id == conversation.user_hi => Some(conversation.user_lo),
        _ => None,
    }
}

/// Finds the target carried by a canonical reply envelope.
pub(super) fn reply_target(message: &StoredMessage) -> Option<&MessageKey> {
    message
        .envelope
        .as_ref()?
        .relation
        .as_ref()
        .filter(|relation| relation.kind == RelationKind::Reply as i32)?
        .target
        .as_ref()
}

/// Validates a basic-group reference before using its ID in a scoped cache.
pub(super) fn basic_chat_id(conversation: &ConversationRef) -> Option<i64> {
    (conversation.kind == ConversationKind::Chat as i32
        && conversation.id > 0
        && conversation.user_lo == 0
        && conversation.user_hi == 0)
        .then_some(conversation.id)
}

/// Maps a PLAIN DM or basic-group message to full-width typed dialog coordinates.
pub(super) fn decode_plain_content(
    stored: &StoredMessage,
    app_id: i64,
    current_user: Option<i64>,
) -> Option<LocalMessage> {
    let key = stored.key.as_ref()?;
    let envelope = stored.envelope.as_ref()?;
    let conversation = envelope.conversation.as_ref()?;
    let author = envelope.sender_user_id;
    if envelope.version != 1
        || key.conv_seq <= 0
        || key.author_user_id != author
        || key.random_id == 0
        || key.random_id != envelope.random_id
        || stored.date_ms <= 0
        || !supports_delivery_annotations(stored)
    {
        return None;
    }
    let (peer_type, peer_id) = if let Some(chat_id) = basic_chat_id(conversation) {
        let reader = current_user.filter(|id| *id > 0)?;
        if author <= 0 || stored.out != (reader == author) {
            return None;
        }
        (CHAT_PEER_TYPE, chat_id)
    } else {
        let other = private_peer(conversation, author)?;
        let (reader, peer_id) = if stored.out {
            (author, other)
        } else {
            (other, author)
        };
        if current_user.is_some_and(|user| user != reader) {
            return None;
        }
        (USER_PEER_TYPE, peer_id)
    };
    let Some(message_envelope::Payload::Plain(original)) = envelope.payload.as_ref() else {
        return None;
    };
    let content = stored
        .annotations
        .as_ref()
        .and_then(|annotations| annotations.edited_content.as_ref())
        .unwrap_or(original);
    let reply = if envelope
        .relation
        .as_ref()
        .is_some_and(|relation| *relation != Default::default())
    {
        let target = reply_target(stored)?;
        if target.conv_seq <= 0
            || target.conv_seq >= key.conv_seq
            || target.random_id == 0
            || target.author_user_id <= 0
            || (peer_type == USER_PEER_TYPE
                && private_peer(conversation, target.author_user_id).is_none())
        {
            return None;
        }
        Some(target.conv_seq)
    } else {
        None
    };
    if content.origin.is_some()
        || content.external_author.is_some()
        || (content.reply_quote.is_some() && reply.is_none())
    {
        return None;
    }
    let (text, entities, media): (&str, &[MessageEntity], Option<MessageMedia>) =
        match content.kind.as_ref()? {
            message_content::Kind::Text(text) => (&text.text, &text.entities, None),
            message_content::Kind::Media(media) if media.r#type == MediaType::Location as i32 => {
                let geo = media.geo.as_ref()?;
                if !matches!(geo.kind.as_ref(), Some(geo_point::Kind::GeoPoint(_))) {
                    return None;
                }
                let converted = MessageMedia {
                    kind: Some(message_media::Kind::MessageMediaGeo(MessageMediaGeoCtor {
                        geo: Some(geo.clone()),
                    })),
                };
                (&media.caption, &media.caption_entities, Some(converted))
            }
            message_content::Kind::Media(media) => {
                let entities = if media.caption.is_empty() {
                    &[][..]
                } else {
                    &media.caption_entities
                };
                (attachment_preview(media)?, entities, None)
            }
            _ => return None,
        };
    // Reuse the local message projection and set the v2 coordinates at full width.
    let mut message = LocalMessage::from_proto(
        &MessageCtor {
            app_id: Some(app_id),
            from_id: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: author,
                    app_id: Some(app_id),
                })),
            }),
            message: text.to_owned(),
            entities: entities.to_vec(),
            media,
            out: Some(stored.out),
            mentioned: Some(stored.mentioned),
            silent: envelope.options.as_ref().map(|options| options.silent),
            grouped_id: (content.group_id > 0).then_some(content.group_id),
            ..Default::default()
        },
        peer_type,
        peer_id,
    );
    message.message_id = key.conv_seq;
    message.reply_to_msg_id = reply;
    message.date = stored.date_ms / 1_000;
    message.edit_date = stored
        .annotations
        .as_ref()
        .filter(|annotations| annotations.edited_content.is_some())
        .map(|annotations| annotations.edit_date_ms / 1_000);
    message.raw_data = None;
    Some(message)
}

/// Accepts only the annotations supported by the local message projection.
fn supports_delivery_annotations(stored: &StoredMessage) -> bool {
    let Some(annotations) = stored.annotations.as_ref() else {
        return true;
    };
    if annotations.retracted_at_conv_seq != 0 {
        return im_protocol::wire2::retraction::withdrawal_position(stored).is_some();
    }
    if !annotations.reactions.is_empty()
        || annotations.live_edit.is_some()
        || annotations.link_preview.is_some()
        || annotations.pinned
        || annotations.views != 0
        || annotations.forwards != 0
        || annotations
            .reaction_revision
            .as_ref()
            .is_some_and(|revision| {
                !stored.key.as_ref().is_some_and(|key| {
                    im_protocol::wire2::reactions::valid_revision(revision, key.conv_seq)
                })
            })
        || annotations
            .forward_origin
            .as_ref()
            .is_some_and(|origin| !valid_forward_origin(origin))
    {
        return false;
    }
    match annotations.edited_content.as_ref() {
        None => {
            annotations.revision == 0
                && annotations.edit_date_ms == 0
                && match annotations.reply_count {
                    0 => annotations.as_of_conv_seq == 0,
                    count if count > 0 => stored
                        .key
                        .as_ref()
                        .is_some_and(|key| annotations.as_of_conv_seq > key.conv_seq),
                    _ => false,
                }
        }
        Some(replacement) => {
            annotations.revision > 0
                && annotations.edit_date_ms >= stored.date_ms
                && annotations.reply_count >= 0
                && stored
                    .key
                    .as_ref()
                    .is_some_and(|key| annotations.as_of_conv_seq > key.conv_seq)
                && is_text_replacement(stored, replacement)
        }
    }
}

/// Checks that a replacement preserves metadata and contains a valid text body.
fn is_text_replacement(
    message: &StoredMessage,
    replacement: &im_protocol::protocol::MessageContent,
) -> bool {
    let Some(message_envelope::Payload::Plain(original)) = message
        .envelope
        .as_ref()
        .and_then(|envelope| envelope.payload.as_ref())
    else {
        return false;
    };
    let Some(message_content::Kind::Text(text)) = replacement.kind.as_ref() else {
        return false;
    };
    matches!(original.kind, Some(message_content::Kind::Text(_)))
        && !text.text.trim().is_empty()
        && text.text.chars().count() <= 4_096
        && replacement.origin == original.origin
        && replacement.group_id == original.group_id
        && replacement.noforwards == original.noforwards
        && replacement.mentioned_user_ids == original.mentioned_user_ids
        && replacement.reply_quote == original.reply_quote
        && replacement.external_author == original.external_author
}

/// Validates either the disclosed or anonymous server-attested source.
fn valid_forward_origin(origin: &im_protocol::protocol::ForwardOrigin) -> bool {
    origin.attested
        && match (origin.conversation.as_ref(), origin.source.as_ref()) {
            (None, None) => {
                origin.author_user_id == 0 && origin.author_name.is_empty() && origin.date_ms == 0
            }
            (Some(conversation), Some(key)) => {
                origin.author_user_id > 0
                    && origin.author_user_id == key.author_user_id
                    && key.conv_seq > 0
                    && key.random_id != 0
                    && origin.date_ms > 0
                    && (basic_chat_id(conversation).is_some()
                        || private_peer(conversation, origin.author_user_id).is_some())
            }
            _ => false,
        }
}

/// Keeps canonical attachments in the sync stream while projecting only text to the legacy cache.
fn attachment_preview(media: &MediaContent) -> Option<&str> {
    if !matches!(
        MediaType::try_from(media.r#type).ok()?,
        MediaType::Photo | MediaType::Video | MediaType::Audio | MediaType::File
    ) || media.geo.is_some()
        || media.contact.is_some()
        || media.custom.is_some()
    {
        return None;
    }
    let file = media.file.as_ref()?;
    if file.size <= 0
        || file.key.is_some()
        || file.mime_type.is_empty()
        || uuid::Uuid::parse_str(&file.file_id).ok()?.is_nil()
    {
        return None;
    }
    if !media.caption.is_empty() {
        return Some(&media.caption);
    }
    Some(
        media
            .attributes
            .as_ref()
            .map(|attrs| attrs.file_name.as_str())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or("附件"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::{
        FileKey, FileRef, MediaAttributes, MessageContent, MessageEnvelope,
    };

    /// Builds one canonical file message as received by a different authenticated user.
    fn media_message(kind: MediaType, group: bool) -> StoredMessage {
        let conversation = if group {
            ConversationRef {
                kind: ConversationKind::Chat as i32,
                id: 9007199254740993,
                ..Default::default()
            }
        } else {
            ConversationRef {
                kind: ConversationKind::Dm as i32,
                user_lo: 41,
                user_hi: 42,
                ..Default::default()
            }
        };
        StoredMessage {
            key: Some(MessageKey {
                conv_seq: 9007199254741004,
                author_user_id: 41,
                random_id: 8,
            }),
            envelope: Some(MessageEnvelope {
                conversation: Some(conversation),
                version: 1,
                sender_user_id: 41,
                random_id: 8,
                payload: Some(message_envelope::Payload::Plain(MessageContent {
                    kind: Some(message_content::Kind::Media(MediaContent {
                        r#type: kind as i32,
                        file: Some(FileRef {
                            file_id: "157d2199-8e18-485e-8d54-02611efc12a2".into(),
                            size: 171,
                            mime_type: "application/octet-stream".into(),
                            ..Default::default()
                        }),
                        attributes: Some(MediaAttributes {
                            file_name: "files.bin".into(),
                            ..Default::default()
                        }),
                        ..Default::default()
                    })),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            date_ms: 1_700_000,
            ..Default::default()
        }
    }

    #[test]
    fn should_project_attachment_names_without_dropping_private_or_group_messages() {
        for kind in [
            MediaType::Photo,
            MediaType::Video,
            MediaType::Audio,
            MediaType::File,
        ] {
            for (group, peer_type) in [(false, USER_PEER_TYPE), (true, CHAT_PEER_TYPE)] {
                let message = media_message(kind, group);
                let local = decode_plain_content(&message, 901, Some(42))
                    .expect("valid attachment must be applied");
                assert_eq!(local.peer_type, peer_type);
                assert_eq!(local.message_id, 9007199254741004);
                assert_eq!(local.message_text.as_deref(), Some("files.bin"));
                assert_eq!(local.media_data, None);
            }
        }
    }

    /// Keeps attested forwarded attachments in the PTS stream while fencing unsupported mutations.
    #[test]
    fn should_project_attested_forwarded_media_in_the_live_difference() {
        use im_protocol::protocol::{ForwardOrigin, MessageAnnotations};
        let mut message = media_message(MediaType::File, false);
        message.annotations = Some(MessageAnnotations {
            forward_origin: Some(ForwardOrigin {
                attested: true,
                ..Default::default()
            }),
            ..Default::default()
        });
        let view =
            decode_plain_content(&message, 901, Some(42)).expect("attested media must apply");
        assert_eq!(view.message_text.as_deref(), Some("files.bin"));
        message.annotations.as_mut().unwrap().pinned = true;
        assert!(decode_plain_content(&message, 901, Some(42)).is_none());
        message.annotations.as_mut().unwrap().pinned = false;
        message
            .annotations
            .as_mut()
            .unwrap()
            .forward_origin
            .as_mut()
            .unwrap()
            .attested = false;
        assert!(decode_plain_content(&message, 901, Some(42)).is_none());
    }

    /// Retains the original message identity and timestamp when decoding an authoritative text edit.
    #[test]
    fn should_project_the_committed_text_revision_without_changing_original_coordinates() {
        use im_protocol::protocol::{MessageAnnotations, TextContent};

        for group in [false, true] {
            let mut message = media_message(MediaType::File, group);
            let text = |value: &str| MessageContent {
                kind: Some(message_content::Kind::Text(TextContent {
                    text: value.into(),
                    ..Default::default()
                })),
                ..Default::default()
            };
            message.envelope.as_mut().unwrap().payload =
                Some(message_envelope::Payload::Plain(text("original")));
            message.annotations = Some(MessageAnnotations {
                edited_content: Some(text("corrected")),
                edit_date_ms: 1_800_000,
                revision: 2,
                as_of_conv_seq: 9_007_199_254_741_008,
                ..Default::default()
            });
            let projected = decode_plain_content(&message, 901, Some(42))
                .expect("the server's text revision must be readable");
            assert_eq!(projected.message_text.as_deref(), Some("corrected"));
            assert_eq!(projected.message_id, 9_007_199_254_741_004);
            assert_eq!(projected.date, 1_700);
            assert_eq!(projected.edit_date, Some(1_800));
            assert_eq!(projected.from_id, 41);
            assert!(!projected.is_outgoing);

            message.annotations.as_mut().unwrap().revision = 0;
            assert!(decode_plain_content(&message, 901, Some(42)).is_none());
            message.annotations.as_mut().unwrap().revision = 2;
            message.annotations.as_mut().unwrap().edit_date_ms = 1_699_999;
            assert!(decode_plain_content(&message, 901, Some(42)).is_none());
            message.annotations.as_mut().unwrap().edit_date_ms = 1_800_000;
            message.annotations.as_mut().unwrap().as_of_conv_seq = 9_007_199_254_741_004;
            assert!(decode_plain_content(&message, 901, Some(42)).is_none());
        }
    }

    #[test]
    fn should_reject_non_attachment_media_and_sealed_keys_in_plain_messages() {
        assert!(
            decode_plain_content(&media_message(MediaType::Sticker, false), 901, Some(42))
                .is_none()
        );
        let mut message = media_message(MediaType::File, false);
        let Some(message_envelope::Payload::Plain(content)) =
            message.envelope.as_mut().unwrap().payload.as_mut()
        else {
            unreachable!()
        };
        let Some(message_content::Kind::Media(media)) = content.kind.as_mut() else {
            unreachable!()
        };
        media.file.as_mut().unwrap().key = Some(FileKey::default());
        assert!(decode_plain_content(&message, 901, Some(42)).is_none());
    }
}
