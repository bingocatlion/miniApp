//! Per-update-kind handlers dispatched by `apply_typed_update`.
//!
//! Each function is one former match arm of `apply_typed_update`, moved verbatim
//! (Phase 2 refactor, no behavior change).

use super::*;

/// Applies `UkUpdate::UpdateMessageId` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_message_id(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateMessageIdCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let random_id = value.random_id;
        let mapped_local_request_id =
            resolve_local_request_id_from_random_id(storage, random_id).await?;

        let mut lookup_ids = Vec::new();
        if random_id > 0 {
            lookup_ids.push(random_id);
        }
        if let Some(mapped_local_request_id) = mapped_local_request_id {
            if mapped_local_request_id > 0 && !lookup_ids.contains(&mapped_local_request_id) {
                lookup_ids.push(mapped_local_request_id);
            }
        }

        let mut resolved_lookup_id = None;
        let mut message = None;
        for lookup_id in lookup_ids {
            if let Some(found) = storage.get_message_by_local_request_id(lookup_id).await? {
                resolved_lookup_id = Some(lookup_id);
                message = Some(found);
                break;
            }
        }

        let Some(mut message) = message else {
            return Ok(Vec::new());
        };

        let local_request_id = mapped_local_request_id
            .or(resolved_lookup_id)
            .unwrap_or(random_id);

        let local_message_id = message.message_id;
        let server_message_id = i64::from(value.id);
        if server_message_id <= 0 {
            return Ok(Vec::new());
        }

        message.message_id = server_message_id;
        message.is_pending = false;
        message.local_request_id = Some(local_request_id);
        message.pending_request_status = None;
        storage.upsert_message(&message).await?;
        if local_message_id != server_message_id {
            storage
                .delete_messages(
                    message.peer_type,
                    message.peer_id,
                    std::slice::from_ref(&local_message_id),
                )
                .await?;
            storage
                .update_dialog_top_message(
                    message.peer_type,
                    message.peer_id,
                    server_message_id,
                    message.date,
                )
                .await?;
        }

        vec![SdkUpdate::MessageSentSuccess {
            local_request_id,
            local_message_id,
            server_message: message,
        }]
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateChannelAvailableMessages` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_channel_available_messages(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateChannelAvailableMessagesCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let available_min_id = i64::from(value.available_min_id);
        let mut message_ids =
            collect_channel_message_ids_before(storage, value.channel_id, available_min_id).await?;
        if message_ids.is_empty() {
            return Ok(Vec::new());
        }
        message_ids.sort_unstable();
        message_ids.dedup();
        apply_delete_messages_for_peer(storage, 3, value.channel_id, message_ids.as_slice()).await?
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateChannelMessageViews` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_channel_message_views(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateChannelMessageViewsCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        if let Some(message) = mutate_message_by_id_if_changed(
            storage,
            3,
            value.channel_id,
            i64::from(value.id),
            |message| {
                if message.views == Some(value.views) {
                    return false;
                }
                message.views = Some(value.views);
                true
            },
        )
        .await?
        {
            vec![SdkUpdate::MessageEdited { message }]
        } else {
            Vec::new()
        }
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateChannelMessageForwards` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_channel_message_forwards(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateChannelMessageForwardsCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        if let Some(message) = mutate_message_by_id_if_changed(
            storage,
            3,
            value.channel_id,
            i64::from(value.id),
            |message| {
                if message.forwards == Some(value.forwards) {
                    return false;
                }
                message.forwards = Some(value.forwards);
                true
            },
        )
        .await?
        {
            vec![SdkUpdate::MessageEdited { message }]
        } else {
            Vec::new()
        }
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateChatParticipant` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_chat_participant(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateChatParticipantCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let participant_delta = match (
            value.prev_participant.is_some(),
            value.new_participant.is_some(),
        ) {
            (false, true) => 1,
            (true, false) => -1,
            _ => 0,
        };
        apply_chat_participant_delta_update(storage, value.chat_id, participant_delta, None).await?
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateChannelParticipant` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_channel_participant(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateChannelParticipantCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let participant_delta = match (
            value.prev_participant.is_some(),
            value.new_participant.is_some(),
        ) {
            (false, true) => 1,
            (true, false) => -1,
            _ => 0,
        };
        apply_channel_participant_delta_update(storage, value.channel_id, participant_delta).await?
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateDeleteGroupCallMessages` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_delete_group_call_messages(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateDeleteGroupCallMessagesCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let mut message_ids: Vec<i64> = value.messages.iter().copied().map(i64::from).collect();
        message_ids.sort_unstable();
        message_ids.dedup();
        if message_ids.is_empty() {
            return Ok(Vec::new());
        }
        if let Some(call_id) = extract_input_group_call_peer_hint(value.call.as_ref()) {
            storage
                .delete_messages(3, call_id, message_ids.as_slice())
                .await?;
            vec![SdkUpdate::MessagesDeleted {
                peer_type: 3,
                peer_id: call_id,
                message_ids,
            }]
        } else {
            apply_delete_messages_by_lookup(storage, message_ids.as_slice()).await?
        }
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateDeleteScheduledMessages` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_delete_scheduled_messages(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateDeleteScheduledMessagesCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let Some((peer_type, peer_id)) = extract_peer_coords(value.peer.as_ref()) else {
            return Ok(Vec::new());
        };
        let mut message_ids: Vec<i64> = value.messages.iter().copied().map(i64::from).collect();
        message_ids.extend(value.sent_messages.iter().copied().map(i64::from));
        message_ids.sort_unstable();
        message_ids.dedup();
        if message_ids.is_empty() {
            return Ok(Vec::new());
        }
        storage
            .delete_messages(peer_type, peer_id, message_ids.as_slice())
            .await?;
        vec![SdkUpdate::MessagesDeleted {
            peer_type,
            peer_id,
            message_ids,
        }]
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateBotDeleteBusinessMessage` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_bot_delete_business_message(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateBotDeleteBusinessMessageCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let mut message_ids: Vec<i64> = value.messages.iter().copied().map(i64::from).collect();
        message_ids.sort_unstable();
        message_ids.dedup();
        if message_ids.is_empty() {
            return Ok(Vec::new());
        }
        if let Some((peer_type, peer_id)) = extract_peer_coords(value.peer.as_ref()) {
            storage
                .delete_messages(peer_type, peer_id, message_ids.as_slice())
                .await?;
            vec![SdkUpdate::MessagesDeleted {
                peer_type,
                peer_id,
                message_ids,
            }]
        } else {
            apply_delete_messages_by_lookup(storage, message_ids.as_slice()).await?
        }
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdatePinnedMessages` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_pinned_messages(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdatePinnedMessagesCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        if let Some((peer_type, peer_id)) = extract_peer_coords(value.peer.as_ref()) {
            let is_pinned = value.pinned.unwrap_or(false);
            let mut events = Vec::new();
            for message_id in &value.messages {
                if let Some(message) = mutate_message_by_id_if_changed(
                    storage,
                    peer_type,
                    peer_id,
                    i64::from(*message_id),
                    |message| {
                        if message.is_pinned == is_pinned {
                            return false;
                        }
                        message.is_pinned = is_pinned;
                        true
                    },
                )
                .await?
                {
                    events.push(SdkUpdate::MessageEdited { message });
                }
            }
            events
        } else {
            Vec::new()
        }
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdatePinnedChannelMessages` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_pinned_channel_messages(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdatePinnedChannelMessagesCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let is_pinned = value.pinned.unwrap_or(false);
        let mut events = Vec::new();
        for message_id in &value.messages {
            if let Some(message) = mutate_message_by_id_if_changed(
                storage,
                3,
                value.channel_id,
                i64::from(*message_id),
                |message| {
                    if message.is_pinned == is_pinned {
                        return false;
                    }
                    message.is_pinned = is_pinned;
                    true
                },
            )
            .await?
            {
                events.push(SdkUpdate::MessageEdited { message });
            }
        }
        events
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateFolderPeers` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_folder_peers(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateFolderPeersCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let mut events = Vec::new();
        for folder_peer in &value.folder_peers {
            let Some((peer_type, peer_id, folder_id)) = extract_folder_peer_assignment(folder_peer)
            else {
                continue;
            };
            if let Some(dialog) =
                mutate_dialog_by_coords_if_changed(storage, peer_type, peer_id, |dialog| {
                    if dialog.folder_id == folder_id {
                        return false;
                    }
                    dialog.folder_id = folder_id;
                    dialog.updated_at = now_seconds();
                    true
                })
                .await?
            {
                events.push(SdkUpdate::DialogUpdated { dialog });
            }
        }
        events
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateDialogPinned` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_dialog_pinned(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateDialogPinnedCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        if let Some((peer_type, peer_id)) = extract_dialog_peer_coords(value.peer.as_ref()) {
            let is_pinned = value.pinned.unwrap_or(false);
            let folder_id = value.folder_id;
            if let Some(dialog) =
                mutate_dialog_by_coords_if_changed(storage, peer_type, peer_id, |dialog| {
                    let next_pinned_order = if is_pinned {
                        dialog.pinned_order.max(1)
                    } else {
                        0
                    };
                    let next_folder_id = folder_id.unwrap_or(dialog.folder_id);
                    if dialog.is_pinned == is_pinned
                        && dialog.pinned_order == next_pinned_order
                        && dialog.folder_id == next_folder_id
                    {
                        return false;
                    }
                    dialog.is_pinned = is_pinned;
                    dialog.pinned_order = next_pinned_order;
                    dialog.folder_id = next_folder_id;
                    dialog.updated_at = now_seconds();
                    true
                })
                .await?
            {
                vec![SdkUpdate::DialogUpdated { dialog }]
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        }
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateSavedDialogPinned` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_saved_dialog_pinned(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateSavedDialogPinnedCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        if let Some((peer_type, peer_id)) = extract_dialog_peer_coords(value.peer.as_ref()) {
            let is_pinned = value.pinned.unwrap_or(false);
            if let Some(dialog) =
                mutate_dialog_by_coords_if_changed(storage, peer_type, peer_id, |dialog| {
                    let next_pinned_order = if is_pinned {
                        dialog.pinned_order.max(1)
                    } else {
                        0
                    };
                    if dialog.is_pinned == is_pinned && dialog.pinned_order == next_pinned_order {
                        return false;
                    }
                    dialog.is_pinned = is_pinned;
                    dialog.pinned_order = next_pinned_order;
                    dialog.updated_at = now_seconds();
                    true
                })
                .await?
            {
                vec![SdkUpdate::DialogUpdated { dialog }]
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        }
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateDialogUnreadMark` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_dialog_unread_mark(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateDialogUnreadMarkCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let peer_coords = value
            .saved_peer_id
            .as_ref()
            .and_then(|peer| extract_peer_coords(Some(peer)))
            .or_else(|| extract_dialog_peer_coords(value.peer.as_ref()));
        let Some((peer_type, peer_id)) = peer_coords else {
            return Ok(Vec::new());
        };
        let unread = value.unread.unwrap_or(false);
        if let Some(dialog) =
            mutate_dialog_by_coords_if_changed(storage, peer_type, peer_id, |dialog| {
                if dialog.is_unread_mark == unread {
                    return false;
                }
                dialog.is_unread_mark = unread;
                dialog.updated_at = now_seconds();
                true
            })
            .await?
        {
            vec![SdkUpdate::DialogUpdated { dialog }]
        } else {
            Vec::new()
        }
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateDraftMessage` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_draft_message(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateDraftMessageCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let peer_coords = value
            .saved_peer_id
            .as_ref()
            .and_then(|peer| extract_peer_coords(Some(peer)))
            .or_else(|| extract_peer_coords(value.peer.as_ref()));
        let Some((peer_type, peer_id)) = peer_coords else {
            return Ok(Vec::new());
        };
        let has_draft = draft_has_content(value.draft.as_ref());
        let top_msg_id = value.top_msg_id.map(i64::from);
        if let Some(dialog) =
            mutate_dialog_by_coords_if_changed(storage, peer_type, peer_id, |dialog| {
                let next_top_message = top_msg_id.unwrap_or(dialog.top_message);
                if dialog.has_draft == has_draft && dialog.top_message == next_top_message {
                    return false;
                }
                dialog.has_draft = has_draft;
                dialog.top_message = next_top_message;
                dialog.updated_at = now_seconds();
                true
            })
            .await?
        {
            vec![SdkUpdate::DialogUpdated { dialog }]
        } else {
            Vec::new()
        }
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateMessageReactions` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_message_reactions(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateMessageReactionsCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let peer_coords = value
            .saved_peer_id
            .as_ref()
            .and_then(|peer| extract_peer_coords(Some(peer)))
            .or_else(|| extract_peer_coords(value.peer.as_ref()));
        let Some((peer_type, peer_id)) = peer_coords else {
            return Ok(Vec::new());
        };
        let next_reactions_data = value.reactions.as_ref().map(Message::encode_to_vec);
        let Some(message) = mutate_message_by_id_if_changed(
            storage,
            peer_type,
            peer_id,
            i64::from(value.msg_id),
            |message| {
                if message.reactions_data == next_reactions_data {
                    return false;
                }
                message.reactions_data = next_reactions_data.clone();
                true
            },
        )
        .await?
        else {
            return Ok(Vec::new());
        };
        let mut events = vec![SdkUpdate::MessageEdited { message }];
        events.extend(apply_dialog_touch_update(storage, peer_type, peer_id).await?);
        events
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateMessageExtendedMedia` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_message_extended_media(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateMessageExtendedMediaCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let Some((peer_type, peer_id)) = extract_peer_coords(value.peer.as_ref()) else {
            return Ok(Vec::new());
        };
        let message_id = i64::from(value.msg_id);
        let existing = storage
            .get_messages_around(peer_type, peer_id, message_id, 3)
            .await?
            .into_iter()
            .find(|message| message.message_id == message_id);
        let Some(mut message) = existing else {
            return Ok(Vec::new());
        };
        if !rewrite_message_extended_media(&mut message, value.extended_media.as_slice()) {
            return Ok(Vec::new());
        }
        storage.upsert_message(&message).await?;
        vec![SdkUpdate::MessageEdited { message }]
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateTranscribedAudio` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_transcribed_audio(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateTranscribedAudioCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let Some((peer_type, peer_id)) = extract_peer_coords(value.peer.as_ref()) else {
            return Ok(Vec::new());
        };
        let message_id = i64::from(value.msg_id);
        if message_id <= 0 || value.text.trim().is_empty() {
            return Ok(Vec::new());
        }
        let transcribed_text = value.text.clone();
        if let Some(message) =
            mutate_message_by_id_if_changed(storage, peer_type, peer_id, message_id, |message| {
                if message.message_text.as_deref() == Some(transcribed_text.as_str()) {
                    return false;
                }
                message.message_text = Some(transcribed_text.clone());
                true
            })
            .await?
        {
            vec![SdkUpdate::MessageEdited { message }]
        } else {
            Vec::new()
        }
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateMessagePoll` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_message_poll(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateMessagePollCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let Some(results) = value.results.as_ref() else {
            return Ok(Vec::new());
        };
        apply_message_poll_update(storage, value.poll_id, value.poll.as_ref(), results)
            .await?
            .into_iter()
            .map(|message| SdkUpdate::MessageEdited { message })
            .collect()
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateMessagePollVote` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_message_poll_vote(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateMessagePollVoteCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let Some(peer) = value.peer.as_ref() else {
            return Ok(Vec::new());
        };
        apply_message_poll_vote_update(storage, value.poll_id, peer, !value.options.is_empty())
            .await?
            .into_iter()
            .map(|message| SdkUpdate::MessageEdited { message })
            .collect()
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateWebPage` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_web_page(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateWebPageCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        apply_web_page_update(storage, value.webpage.as_ref())
            .await?
            .into_iter()
            .map(|message| SdkUpdate::MessageEdited { message })
            .collect()
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateBotMessageReactions` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_bot_message_reactions(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateBotMessageReactionsCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let Some((peer_type, peer_id)) = extract_peer_coords(value.peer.as_ref()) else {
            return Ok(Vec::new());
        };
        let next_reactions_data = Some(encode_message_reaction_counts(value.reactions.clone()));
        let Some(message) = mutate_message_by_id_if_changed(
            storage,
            peer_type,
            peer_id,
            i64::from(value.msg_id),
            |message| {
                if message.reactions_data == next_reactions_data {
                    return false;
                }
                message.reactions_data = next_reactions_data.clone();
                true
            },
        )
        .await?
        else {
            return Ok(Vec::new());
        };
        vec![SdkUpdate::MessageEdited { message }]
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateBotMessageReaction` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_bot_message_reaction(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateBotMessageReactionCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let Some((peer_type, peer_id)) = extract_peer_coords(value.peer.as_ref()) else {
            return Ok(Vec::new());
        };
        let Some(message) = mutate_message_by_id(
            storage,
            peer_type,
            peer_id,
            i64::from(value.msg_id),
            |message| {
                let mut counts = decode_message_reaction_counts(message.reactions_data.as_ref());
                for old_reaction in &value.old_reactions {
                    apply_reaction_delta(&mut counts, old_reaction, -1);
                }
                for new_reaction in &value.new_reactions {
                    apply_reaction_delta(&mut counts, new_reaction, 1);
                }
                message.reactions_data = Some(encode_message_reaction_counts(counts));
            },
        )
        .await?
        else {
            return Ok(Vec::new());
        };
        vec![SdkUpdate::MessageEdited { message }]
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateGroupCallChainBlocks` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_group_call_chain_blocks(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateGroupCallChainBlocksCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let Some(call_id) = extract_input_group_call_peer_hint(value.call.as_ref()) else {
            return Ok(Vec::new());
        };
        apply_dialog_touch_update(storage, 3, call_id).await?
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdatePeerBlocked` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_peer_blocked(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdatePeerBlockedCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        if value.blocked.unwrap_or(false) {
            if let Some(user_id) = extract_user_id(value.peer_id.as_ref()) {
                storage.delete_contact(user_id).await?;
            }
        }
        Vec::new()
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateMonoForumNoPaidException` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_mono_forum_no_paid_exception(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateMonoForumNoPaidExceptionCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let peer_coords = value
            .saved_peer_id
            .as_ref()
            .and_then(|peer| extract_peer_coords(Some(peer)))
            .or_else(|| (value.channel_id > 0).then_some((3, value.channel_id)));
        let Some((peer_type, peer_id)) = peer_coords else {
            return Ok(Vec::new());
        };
        apply_dialog_touch_update(storage, peer_type, peer_id).await?
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateBotBusinessConnect` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_bot_business_connect(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateBotBusinessConnectCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        if let Some(user_id) = extract_bot_business_connection_user_id(value.connection.as_ref()) {
            apply_user_touch_update(storage, user_id).await?
        } else {
            Vec::new()
        }
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateUserName` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_user_name(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateUserNameCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let first_name = value.first_name.clone();
        let last_name = value.last_name.clone();
        let username = extract_primary_username(value.usernames.as_slice());
        upsert_user_with_patch_if_changed(storage, value.user_id, move |user| {
            if user.first_name == first_name
                && user.last_name == last_name
                && user.username == username
            {
                return false;
            }
            user.first_name = first_name.clone();
            user.last_name = last_name.clone();
            user.username = username.clone();
            user.updated_at = now_seconds();
            true
        })
        .await?;
        Vec::new()
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateUserPhone` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_user_phone(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateUserPhoneCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let phone = if value.phone.is_empty() {
            None
        } else {
            Some(value.phone.clone())
        };
        upsert_user_with_patch_if_changed(storage, value.user_id, move |user| {
            if user.phone == phone {
                return false;
            }
            user.phone = phone.clone();
            user.updated_at = now_seconds();
            true
        })
        .await?;
        Vec::new()
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateUserStatus` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_user_status(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateUserStatusCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let Some(status) = value.status.as_ref().map(user_status_from_proto) else {
            return Ok(Vec::new());
        };
        let status_for_storage = status.clone();
        let updated_user = upsert_user_with_patch_if_changed(storage, value.user_id, move |user| {
            if user.status == status_for_storage {
                return false;
            }
            user.status = status_for_storage.clone();
            user.updated_at = now_seconds();
            true
        })
        .await?;
        if updated_user.is_some() {
            vec![SdkUpdate::UserStatusChanged {
                user_id: value.user_id,
                status,
            }]
        } else {
            Vec::new()
        }
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateNotifySettings` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_notify_settings(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateNotifySettingsCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let Some((peer_type, peer_id)) = extract_notify_peer_coords(value.peer.as_ref()) else {
            return Ok(Vec::new());
        };
        let notify_mute_until = value
            .notify_settings
            .as_ref()
            .and_then(extract_notify_settings_mute_until);
        let notify_settings = value.notify_settings.as_ref().map(Message::encode_to_vec);
        if let Some(dialog) =
            mutate_dialog_by_coords_if_changed(storage, peer_type, peer_id, |dialog| {
                if dialog.notify_mute_until == notify_mute_until
                    && dialog.notify_settings == notify_settings
                {
                    return false;
                }
                dialog.notify_mute_until = notify_mute_until;
                dialog.notify_settings = notify_settings.clone();
                dialog.updated_at = now_seconds();
                true
            })
            .await?
        {
            vec![SdkUpdate::DialogUpdated { dialog }]
        } else {
            Vec::new()
        }
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdatePeerHistoryTtl` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_peer_history_ttl(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdatePeerHistoryTtlCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let Some((peer_type, peer_id)) = extract_peer_coords(value.peer.as_ref()) else {
            return Ok(Vec::new());
        };
        if let Some(dialog) =
            mutate_dialog_by_coords_if_changed(storage, peer_type, peer_id, |dialog| {
                if dialog.ttl_period == value.ttl_period {
                    return false;
                }
                dialog.ttl_period = value.ttl_period;
                dialog.updated_at = now_seconds();
                true
            })
            .await?
        {
            vec![SdkUpdate::DialogUpdated { dialog }]
        } else {
            Vec::new()
        }
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateEncryption` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_encryption(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateEncryptionCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let Some(chat_id) = extract_encrypted_chat_id(value.chat.as_ref()) else {
            return Ok(Vec::new());
        };
        apply_dialog_touch_update(storage, 2, chat_id).await?
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateEncryptedMessagesRead` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_encrypted_messages_read(
    storage: &dyn UpdatesStorage,
    read: &im_protocol::protocol::UpdateEncryptedMessagesReadCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let peer_type = 2;
        let peer_id = i64::from(read.chat_id);
        let max_date = i64::from(read.max_date);
        if peer_id <= 0 || max_date <= 0 {
            return Ok(Vec::new());
        }
        let Some(max_id) =
            collect_peer_max_message_id_before_date(storage, peer_type, peer_id, max_date).await?
        else {
            return Ok(Vec::new());
        };
        apply_dialog_read_update(storage, peer_type, peer_id, max_id, false, None).await?
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateBotCallbackQuery` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_bot_callback_query(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateBotCallbackQueryCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let Some((peer_type, peer_id)) = extract_peer_coords(value.peer.as_ref()) else {
            return Ok(Vec::new());
        };
        let max_id = i64::from(value.msg_id);
        if max_id <= 0 {
            return Ok(Vec::new());
        }
        apply_dialog_read_update(storage, peer_type, peer_id, max_id, false, None).await?
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateBusinessBotCallbackQuery` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_business_bot_callback_query(
    storage: &dyn UpdatesStorage,
    value: &im_protocol::protocol::UpdateBusinessBotCallbackQueryCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let Some(message) = local_message_from_uk(value.message.as_ref()) else {
            return Ok(Vec::new());
        };
        if message.message_id <= 0 {
            return Ok(Vec::new());
        }
        apply_dialog_read_update(
            storage,
            message.peer_type,
            message.peer_id,
            message.message_id,
            false,
            None,
        )
        .await?
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateReadHistoryInbox` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_read_history_inbox(
    storage: &dyn UpdatesStorage,
    read: &im_protocol::protocol::UpdateReadHistoryInboxCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        if let Some((peer_type, peer_id)) = extract_peer_coords(read.peer.as_ref()) {
            apply_dialog_read_update(
                storage,
                peer_type,
                peer_id,
                i64::from(read.max_id),
                false,
                Some(read.still_unread_count),
            )
            .await?
        } else {
            Vec::new()
        }
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateReadHistoryOutbox` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_read_history_outbox(
    storage: &dyn UpdatesStorage,
    read: &im_protocol::protocol::UpdateReadHistoryOutboxCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        if let Some((peer_type, peer_id)) = extract_peer_coords(read.peer.as_ref()) {
            apply_dialog_read_update(
                storage,
                peer_type,
                peer_id,
                i64::from(read.max_id),
                true,
                None,
            )
            .await?
        } else {
            Vec::new()
        }
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateReadChannelInbox` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_read_channel_inbox(
    storage: &dyn UpdatesStorage,
    read: &im_protocol::protocol::UpdateReadChannelInboxCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        apply_dialog_read_update(
            storage,
            3,
            read.channel_id,
            i64::from(read.max_id),
            false,
            Some(read.still_unread_count),
        )
        .await?
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateReadChannelOutbox` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_read_channel_outbox(
    storage: &dyn UpdatesStorage,
    read: &im_protocol::protocol::UpdateReadChannelOutboxCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        apply_dialog_read_update(
            storage,
            3,
            read.channel_id,
            i64::from(read.max_id),
            true,
            None,
        )
        .await?
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateReadChannelDiscussionInbox` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_read_channel_discussion_inbox(
    storage: &dyn UpdatesStorage,
    read: &im_protocol::protocol::UpdateReadChannelDiscussionInboxCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        apply_dialog_read_update(
            storage,
            3,
            read.channel_id,
            i64::from(read.read_max_id),
            false,
            None,
        )
        .await?
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateReadChannelDiscussionOutbox` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_read_channel_discussion_outbox(
    storage: &dyn UpdatesStorage,
    read: &im_protocol::protocol::UpdateReadChannelDiscussionOutboxCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        apply_dialog_read_update(
            storage,
            3,
            read.channel_id,
            i64::from(read.read_max_id),
            true,
            None,
        )
        .await?
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateReadMonoForumInbox` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_read_mono_forum_inbox(
    storage: &dyn UpdatesStorage,
    read: &im_protocol::protocol::UpdateReadMonoForumInboxCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let (peer_type, peer_id) = read
            .saved_peer_id
            .as_ref()
            .and_then(|peer| extract_peer_coords(Some(peer)))
            .unwrap_or((3, read.channel_id));
        apply_dialog_read_update(
            storage,
            peer_type,
            peer_id,
            i64::from(read.read_max_id),
            false,
            None,
        )
        .await?
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateReadMonoForumOutbox` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_read_mono_forum_outbox(
    storage: &dyn UpdatesStorage,
    read: &im_protocol::protocol::UpdateReadMonoForumOutboxCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let (peer_type, peer_id) = read
            .saved_peer_id
            .as_ref()
            .and_then(|peer| extract_peer_coords(Some(peer)))
            .unwrap_or((3, read.channel_id));
        apply_dialog_read_update(
            storage,
            peer_type,
            peer_id,
            i64::from(read.read_max_id),
            true,
            None,
        )
        .await?
    };
    Ok(events)
}

/// Applies `UkUpdate::UpdateChannelReadMessagesContents` (extracted from `apply_typed_update`).
pub(super) async fn apply_update_channel_read_messages_contents(
    storage: &dyn UpdatesStorage,
    read: &im_protocol::protocol::UpdateChannelReadMessagesContentsCtor,
) -> std::result::Result<Vec<SdkUpdate>, SdkError> {
    let events = {
        let Some(max_id) = read
            .top_msg_id
            .map(i64::from)
            .or_else(|| read.messages.iter().copied().max().map(i64::from))
        else {
            return Ok(Vec::new());
        };
        let (peer_type, peer_id) = read
            .saved_peer_id
            .as_ref()
            .and_then(|peer| extract_peer_coords(Some(peer)))
            .unwrap_or((3, read.channel_id));
        apply_dialog_read_update(storage, peer_type, peer_id, max_id, false, None).await?
    };
    Ok(events)
}
