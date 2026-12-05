//! Full-width cursors for negotiated Wire2 account synchronization.

use super::types::{extract_peer_coords, extract_update_list, LocalMessage};
use crate::errors::SdkError;
use crate::update_state::UpdatesStateSnapshot;
use im_protocol::protocol::{
    geo_point, message_content, message_envelope, message_media, peer, qts_entry, uk_message,
    uk_update, uk_updates, updates_difference, updates_state, Chat, ConversationKind,
    ConversationRef, MediaType, MessageCtor, MessageKey, MessageMedia, MessageMediaGeoCtor, Peer,
    PeerUserCtor, RelationKind, StateEntry, StoredMessage, SyncState, UkMessage, UkUpdates,
    UpdatesDifference, UpdatesGetStateResponse, User,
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
    let stored = update.message.as_ref()?;
    let local = decode_dm_content(stored, app_id, current_user)?;
    Some(CanonicalMessage {
        local,
        stored: stored.clone(),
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

/// Maps the canonical DM's reader and author to the SDK's local dialog coordinates.
fn decode_dm_content(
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
        || stored
            .annotations
            .as_ref()
            .is_some_and(|annotations| *annotations != Default::default())
    {
        return None;
    }
    let other = private_peer(conversation, author)?;
    let (reader, peer_id) = if stored.out {
        (author, other)
    } else {
        (other, author)
    };
    if current_user.is_some_and(|user| user != reader) {
        return None;
    }
    let Some(message_envelope::Payload::Plain(content)) = envelope.payload.as_ref() else {
        return None;
    };
    let reply = if envelope
        .relation
        .as_ref()
        .is_some_and(|relation| *relation != Default::default())
    {
        let target = reply_target(stored)?;
        if target.conv_seq <= 0
            || target.conv_seq >= key.conv_seq
            || target.random_id == 0
            || private_peer(conversation, target.author_user_id).is_none()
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
    let (text, entities, media) = match content.kind.as_ref()? {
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
            message: text.clone(),
            entities: entities.clone(),
            media,
            out: Some(stored.out),
            mentioned: Some(stored.mentioned),
            silent: envelope.options.as_ref().map(|options| options.silent),
            grouped_id: (content.group_id > 0).then_some(content.group_id),
            ..Default::default()
        },
        1,
        peer_id,
    );
    message.message_id = key.conv_seq;
    message.reply_to_msg_id = reply;
    message.date = stored.date_ms / 1_000;
    message.raw_data = None;
    Some(message)
}
