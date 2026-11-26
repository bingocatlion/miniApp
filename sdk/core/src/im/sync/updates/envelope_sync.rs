//! Full-width cursors for negotiated Wire2 account synchronization.

use super::types::{extract_update_list, LocalMessage};
use super::update_applier::is_valid_envelope_plain_message;
use crate::errors::SdkError;
use crate::update_state::UpdatesStateSnapshot;
use im_protocol::protocol::{
    message_content, message_envelope, peer, uk_update, uk_updates, updates_difference,
    updates_state, ConversationKind, MessageCtor, Peer, PeerUserCtor, StoredMessage, SyncState,
    UkUpdates, UpdatesDifference, UpdatesGetStateResponse,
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

/// Accepts a page only when each PTS position can be applied by the current plain-message pipeline.
pub(super) fn decode_plain_page_cursor(
    from: &SyncState,
    difference: &UpdatesDifference,
    sync_state: Option<SyncState>,
) -> Result<UpdatesStateSnapshot, SdkError> {
    let covered = decode_cursor(sync_state)?;
    if covered.qts != from.qts || covered.seq != from.seq {
        return Err(unsupported_page());
    }
    let messages = match difference.kind.as_ref() {
        Some(updates_difference::Kind::UpdatesDifference(page))
            if page.new_encrypted_messages.is_empty()
                && page.other_updates.is_empty()
                && page.state_entries.is_empty()
                && page.qts_entries.is_empty()
                && page.channel_hints.is_empty() =>
        {
            page.new_messages.as_slice()
        }
        Some(updates_difference::Kind::UpdatesDifferenceSlice(page))
            if page.new_encrypted_messages.is_empty()
                && page.other_updates.is_empty()
                && page.state_entries.is_empty()
                && page.qts_entries.is_empty()
                && page.channel_hints.is_empty() =>
        {
            page.new_messages.as_slice()
        }
        Some(updates_difference::Kind::UpdatesDifferenceEmpty(_)) => &[],
        _ => return Err(unsupported_page()),
    };
    let count = i64::try_from(messages.len()).map_err(|_| unsupported_page())?;
    if from.pts.checked_add(count) != Some(covered.pts)
        || !messages.iter().all(is_valid_envelope_plain_message)
    {
        return Err(unsupported_page());
    }
    Ok(covered)
}

/// Reports that the caller must keep the previous cursor because the page needs more sync handlers.
fn unsupported_page() -> SdkError {
    SdkError::Serialization(
        "envelope v2 difference is outside the supported plain-message page contract".into(),
    )
}

/// Validates the entire PLAIN account packet before staging its messages or cursor.
pub(super) fn decode_plain_push(
    updates: &UkUpdates,
    mut cursor: UpdatesStateSnapshot,
    app_id: i64,
    current_user: Option<i64>,
) -> Option<(UpdatesStateSnapshot, Vec<LocalMessage>)> {
    match updates.kind.as_ref()? {
        uk_updates::Kind::UpdateShort(_) => {}
        uk_updates::Kind::Updates(packet)
            if packet.seq == 0 && packet.users.is_empty() && packet.chats.is_empty() => {}
        uk_updates::Kind::UpdatesCombined(packet)
            if packet.seq == 0
                && packet.seq_start == 0
                && packet.users.is_empty()
                && packet.chats.is_empty() => {}
        _ => return None,
    }
    let mut messages = Vec::new();
    for update in extract_update_list(updates) {
        let Some(uk_update::Kind::UpdateMessage(update)) = update.kind.as_ref() else {
            return None;
        };
        if update.pts <= 0 || update.pts_count != 1 {
            return None;
        }
        if update.pts <= cursor.pts {
            continue;
        }
        if cursor.pts.checked_add(1) != Some(update.pts) {
            return None;
        }
        messages.push(decode_dm_text(
            update.message.as_ref()?,
            app_id,
            current_user,
        )?);
        cursor.pts = update.pts;
    }
    Some((cursor, messages))
}

/// Maps the canonical DM's reader and author to the SDK's local dialog coordinates.
fn decode_dm_text(
    stored: &StoredMessage,
    app_id: i64,
    current_user: Option<i64>,
) -> Option<LocalMessage> {
    let key = stored.key.as_ref()?;
    let envelope = stored.envelope.as_ref()?;
    let conversation = envelope.conversation.as_ref()?;
    let author = envelope.sender_user_id;
    if envelope.version != 1
        || conversation.kind != ConversationKind::Dm as i32
        || conversation.id != 0
        || conversation.user_lo <= 0
        || conversation.user_hi < conversation.user_lo
        || key.conv_seq <= 0
        || key.author_user_id != author
        || key.random_id == 0
        || key.random_id != envelope.random_id
        || stored.date_ms <= 0
        || envelope
            .relation
            .as_ref()
            .is_some_and(|relation| *relation != Default::default())
        || stored
            .annotations
            .as_ref()
            .is_some_and(|annotations| *annotations != Default::default())
    {
        return None;
    }
    let other = match author {
        user if user == conversation.user_lo => conversation.user_hi,
        user if user == conversation.user_hi => conversation.user_lo,
        _ => return None,
    };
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
    let Some(message_content::Kind::Text(text)) = content.kind.as_ref() else {
        return None;
    };
    if content.origin.is_some()
        || content.reply_quote.is_some()
        || content.external_author.is_some()
        || content.noforwards
    {
        return None;
    }
    // Use the local message's existing text/entity mapping and set the v2 coordinates at full width.
    let mut message = LocalMessage::from_proto(
        &MessageCtor {
            app_id: Some(app_id),
            from_id: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: author,
                    app_id: Some(app_id),
                })),
            }),
            message: text.text.clone(),
            entities: text.entities.clone(),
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
    message.date = stored.date_ms / 1_000;
    message.raw_data = None;
    Some(message)
}
