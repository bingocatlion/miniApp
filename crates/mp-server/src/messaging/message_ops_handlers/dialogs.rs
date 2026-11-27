//! Dialog list, peer dialogs, dialog filters, folders, unread marks, saved dialogs and dialog pin handlers.
//!
//! Split out of `message_ops_handlers.rs` (Phase 2 refactor, no behavior change).

use super::*;
use crate::messaging::auth_handlers::auth_session_scope_from_context;
use crate::repository::{AuthSessionScope, PrivateHistoryQuery};

/// Selects the verified Wire2 scope once the connection has opened its sync gate.
fn dialog_snapshot_scope(context: &RpcContext) -> ProtocolResult<Option<AuthSessionScope>> {
    if !context.message_envelope_v2() {
        return Ok(None);
    }
    let scope = auth_session_scope_from_context(context)?;
    if !context.envelope_sync_gate_open() {
        return Err(ProtocolError::RpcError {
            code: 428,
            message: "SYNC_BASELINE_REQUIRED".into(),
        });
    }
    Ok(Some(scope))
}

pub struct MessagesGetDialogsHandler {
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    pub(super) message_repo: Arc<dyn MessageRepository>,
    pub(super) tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesGetDialogsHandler {
    /// Creates a new `MessagesGetDialogsHandler`.
    pub fn new(
        dialog_repo: Arc<dyn DialogRepository>,
        chat_repo: Arc<dyn ChatRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
        message_repo: Arc<dyn MessageRepository>,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self {
            dialog_repo,
            chat_repo,
            channel_repo,
            channel_participant_repo,
            message_repo,
            tenant_app_mappings,
        }
    }
}

impl RpcHandler for MessagesGetDialogsHandler {
    /// Serves a scoped Wire2 snapshot and the legacy list for clients with transitional dialog data.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let app_id =
            context
                .app_id()
                .filter(|value| *value > 0)
                .ok_or_else(|| ProtocolError::RpcError {
                    code: 400,
                    message: "APP_ID_REQUIRED".to_string(),
                })?;
        let tenant_id = context
            .tenant_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("tenant required".to_string()))?
            .parse()
            .map_err(|_| ProtocolError::AuthenticationFailed("invalid tenant".to_string()))?;
        ensure_tenant_app_scope(&self.tenant_app_mappings, tenant_id, app_id)?;
        let envelope_scope = dialog_snapshot_scope(context)?;
        let req = MessagesGetDialogsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let envelope = if let Some(scope) = envelope_scope {
            self.dialog_repo.read_envelope_dialog_page(&scope, &req)?
        } else {
            None
        };
        if !req.cursor.is_empty() {
            if let Some(page) = &envelope {
                return Ok(page.encode_to_vec());
            }
        }
        let limit = req.limit.clamp(1, 100) as usize;

        #[derive(Clone)]
        enum DialogPeerItem {
            User(i64),
            Chat(i64),
            Channel(i64),
        }

        #[derive(Clone)]
        struct DialogListEntry {
            peer: DialogPeerItem,
            sort_id: i64,
            sort_ts: i64,
            top_message_sort_id: i64,
            pinned_order: Option<i32>,
            peer_sort_key: &'static str,
            dialog: Dialog,
            top_message: Option<MessageEntity>,
            chat: Option<Chat>,
            user: Option<User>,
        }

        #[derive(Clone)]
        struct DialogSortBoundary {
            sort_id: i64,
            sort_ts: i64,
            top_message_sort_id: i64,
            pinned_order: Option<i32>,
            peer_sort_key: &'static str,
        }

        let app_id = normalized_context_app_id(context).ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "app_id is required".to_string(),
        })?;
        let mut entries = Vec::<DialogListEntry>::new();
        let mut used_dialog_repository_source = false;
        let repository_homepage_fast_path = req.offset_date == 0
            && req.offset_id == 0
            && req.offset_peer.as_ref().is_none_or(|peer| {
                matches!(
                    peer.kind.as_ref(),
                    None | Some(input_peer::Kind::InputPeerSelf(_))
                )
            });

        let mut visible_count = 0usize;
        let mut repository_total_count = None;

        {
            let (mut db_dialogs, repository_has_dialog_source) = if let Some(folder_id) =
                req.folder_id
            {
                let raw_dialogs = self.dialog_repo.list_dialogs_by_folder_for_owner(
                    app_id,
                    caller_id,
                    folder_id,
                    i32::MAX,
                )?;
                let repository_has_dialog_source = !raw_dialogs.is_empty();
                (raw_dialogs, repository_has_dialog_source)
            } else {
                let db_dialogs =
                    self.dialog_repo
                        .list_all_dialogs_for_owner(app_id, caller_id, 0, i32::MAX)?;
                let repository_has_dialog_source = !db_dialogs.is_empty()
                    || !self.dialog_repo.list_all_dialogs(app_id, 0, 1)?.is_empty();
                (db_dialogs, repository_has_dialog_source)
            };
            if req.folder_id.is_some() || repository_has_dialog_source {
                used_dialog_repository_source = true;
            }
            if req.exclude_pinned.unwrap_or(false) {
                db_dialogs.retain(|dialog| dialog.pinned_order.is_none());
            }
            db_dialogs.sort_by(|left, right| {
                let left_pinned_rank = if left.pinned_order.is_some() { 0 } else { 1 };
                let right_pinned_rank = if right.pinned_order.is_some() { 0 } else { 1 };
                left_pinned_rank
                    .cmp(&right_pinned_rank)
                    .then_with(|| {
                        left.pinned_order
                            .unwrap_or(i32::MAX)
                            .cmp(&right.pinned_order.unwrap_or(i32::MAX))
                    })
                    .then_with(|| right.top_message.cmp(&left.top_message))
                    .then_with(|| left.peer_type.cmp(&right.peer_type))
                    .then_with(|| left.peer_id.cmp(&right.peer_id))
            });

            if repository_homepage_fast_path {
                repository_total_count = Some(db_dialogs.len());
            }
            for db_dialog in db_dialogs {
                if repository_homepage_fast_path && entries.len() >= limit {
                    break;
                }
                match db_dialog.peer_type.as_str() {
                    peer_type if peer_type.eq_ignore_ascii_case("chat") => {
                        let Some(chat) = block_on_repo(
                            self.chat_repo.find_by_id_for_app(app_id, db_dialog.peer_id),
                        )?
                        else {
                            continue;
                        };
                        if chat.deleted_at.is_some() {
                            continue;
                        }
                        visible_count += 1;
                        if entries.len() >= limit {
                            continue;
                        }
                        let dialog_messages = protocol_messages_for_dialog(
                            &self.message_repo,
                            caller_id,
                            &db_dialog,
                        )?;
                        let top_message = if db_dialog.top_message > 0 {
                            dialog_messages
                                .iter()
                                .find(|message| {
                                    i64::from(protocol_message_id_from_entity(message))
                                        == db_dialog.top_message
                                })
                                .cloned()
                        } else {
                            None
                        };
                        let mut dialog = dialog_for_chat(
                            &chat,
                            clamp_i64_to_i32(db_dialog.top_message),
                            Some(app_id),
                        );
                        apply_dialog_repository_metadata(&mut dialog, &db_dialog);
                        apply_derived_dialog_counters_from_messages(
                            &mut dialog,
                            caller_id,
                            &db_dialog,
                            &dialog_messages,
                        );
                        entries.push(DialogListEntry {
                            peer: DialogPeerItem::Chat(chat.id),
                            sort_id: chat.id,
                            sort_ts: db_dialog.updated_at,
                            top_message_sort_id: db_dialog.top_message,
                            pinned_order: db_dialog.pinned_order,
                            peer_sort_key: "chat",
                            dialog,
                            top_message,
                            chat: Some(to_chat_result(&chat)),
                            user: None,
                        });
                    }
                    peer_type if peer_type.eq_ignore_ascii_case("channel") => {
                        let Some(channel) = block_on_repo(
                            self.channel_repo
                                .find_by_id_for_app(app_id, db_dialog.peer_id),
                        )?
                        else {
                            continue;
                        };
                        if channel.deleted_at.is_some() {
                            continue;
                        }
                        let is_member = block_on_repo(
                            self.channel_participant_repo
                                .is_member_for_app(app_id, channel.id, caller_id),
                        )?;
                        if channel.creator_id != caller_id && !is_member {
                            continue;
                        }
                        visible_count += 1;
                        if entries.len() >= limit {
                            continue;
                        }
                        let dialog_messages = protocol_messages_for_dialog(
                            &self.message_repo,
                            caller_id,
                            &db_dialog,
                        )?;
                        let top_message = if db_dialog.top_message > 0 {
                            dialog_messages
                                .iter()
                                .find(|message| {
                                    i64::from(protocol_message_id_from_entity(message))
                                        == db_dialog.top_message
                                })
                                .cloned()
                        } else {
                            None
                        };
                        let mut dialog = dialog_for_channel(
                            &channel,
                            clamp_i64_to_i32(db_dialog.top_message),
                            Some(app_id),
                        );
                        apply_dialog_repository_metadata(&mut dialog, &db_dialog);
                        apply_derived_dialog_counters_from_messages(
                            &mut dialog,
                            caller_id,
                            &db_dialog,
                            &dialog_messages,
                        );
                        entries.push(DialogListEntry {
                            peer: DialogPeerItem::Channel(channel.id),
                            sort_id: channel.id,
                            sort_ts: db_dialog.updated_at,
                            top_message_sort_id: db_dialog.top_message,
                            pinned_order: db_dialog.pinned_order,
                            peer_sort_key: "channel",
                            dialog,
                            top_message,
                            chat: Some(to_channel_chat_result(&channel)),
                            user: None,
                        });
                    }
                    peer_type if peer_type.eq_ignore_ascii_case("user") => {
                        if !user_dialog_belongs_to_caller(
                            &self.message_repo,
                            caller_id,
                            &db_dialog,
                        )? {
                            continue;
                        }
                        visible_count += 1;
                        if entries.len() >= limit {
                            continue;
                        }
                        let dialog_messages = protocol_messages_for_dialog(
                            &self.message_repo,
                            caller_id,
                            &db_dialog,
                        )?;
                        let top_message = if db_dialog.top_message > 0 {
                            dialog_messages
                                .iter()
                                .find(|message| {
                                    i64::from(protocol_message_id_from_entity(message))
                                        == db_dialog.top_message
                                })
                                .cloned()
                        } else {
                            None
                        };
                        let mut dialog = dialog_for_user(
                            db_dialog.peer_id,
                            clamp_i64_to_i32(db_dialog.top_message),
                            Some(app_id),
                        );
                        apply_dialog_repository_metadata(&mut dialog, &db_dialog);
                        apply_derived_dialog_counters_from_messages(
                            &mut dialog,
                            caller_id,
                            &db_dialog,
                            &dialog_messages,
                        );
                        entries.push(DialogListEntry {
                            peer: DialogPeerItem::User(db_dialog.peer_id),
                            sort_id: db_dialog.peer_id,
                            sort_ts: db_dialog.updated_at,
                            top_message_sort_id: db_dialog.top_message,
                            pinned_order: db_dialog.pinned_order,
                            peer_sort_key: "user",
                            dialog,
                            top_message,
                            chat: None,
                            user: Some(user_empty_result(db_dialog.peer_id)),
                        });
                    }
                    _ => continue,
                }
            }
        }

        if !used_dialog_repository_source {
            let chats = block_on_repo(self.chat_repo.list_by_user_for_app(app_id, caller_id))?
                .into_iter()
                .filter(|item| item.deleted_at.is_none())
                .collect::<Vec<_>>();
            for chat in chats {
                let latest_message =
                    block_on_repo(self.message_repo.find_latest_by_target_for_app(
                        app_id,
                        "chat",
                        chat.id.to_string().as_str(),
                        1,
                    ))?
                    .into_iter()
                    .next();
                let top_message = latest_message
                    .as_ref()
                    .map(protocol_message_id_from_entity)
                    .filter(|value| *value > 0)
                    .unwrap_or(0);
                let sort_ts = latest_message
                    .as_ref()
                    .map(|message| message.created_at.timestamp())
                    .unwrap_or(chat.updated_at.timestamp());
                let mut dialog = dialog_for_chat(&chat, top_message, Some(app_id));
                if let Some(db_dialog) = self.dialog_repo.get_dialog(app_id, "chat", chat.id)? {
                    apply_dialog_repository_metadata(&mut dialog, &db_dialog);
                    apply_derived_dialog_counters(
                        &mut dialog,
                        &self.message_repo,
                        caller_id,
                        &db_dialog,
                    )?;
                } else {
                    let derived_dialog = derived_dialog_data_for_peer(
                        app_id,
                        None,
                        "chat",
                        chat.id,
                        i64::from(top_message),
                    );
                    apply_derived_dialog_counters(
                        &mut dialog,
                        &self.message_repo,
                        caller_id,
                        &derived_dialog,
                    )?;
                }
                entries.push(DialogListEntry {
                    peer: DialogPeerItem::Chat(chat.id),
                    sort_id: chat.id,
                    sort_ts,
                    top_message_sort_id: i64::from(top_message),
                    pinned_order: None,
                    peer_sort_key: "chat",
                    dialog,
                    top_message: latest_message,
                    chat: Some(to_chat_result(&chat)),
                    user: None,
                });
            }

            let channels = list_visible_channels_for_app(
                &self.channel_repo,
                &self.channel_participant_repo,
                app_id,
                caller_id,
            )?;
            for channel in channels {
                let latest_message =
                    block_on_repo(self.message_repo.find_latest_by_target_for_app(
                        app_id,
                        "channel",
                        channel.id.to_string().as_str(),
                        1,
                    ))?
                    .into_iter()
                    .next();
                let top_message = latest_message
                    .as_ref()
                    .map(protocol_message_id_from_entity)
                    .filter(|value| *value > 0)
                    .unwrap_or(0);
                let sort_ts = latest_message
                    .as_ref()
                    .map(|message| message.created_at.timestamp())
                    .unwrap_or(channel.updated_at.timestamp());
                let mut dialog = dialog_for_channel(&channel, top_message, Some(app_id));
                if let Some(db_dialog) =
                    self.dialog_repo.get_dialog(app_id, "channel", channel.id)?
                {
                    apply_dialog_repository_metadata(&mut dialog, &db_dialog);
                    apply_derived_dialog_counters(
                        &mut dialog,
                        &self.message_repo,
                        caller_id,
                        &db_dialog,
                    )?;
                } else {
                    let derived_dialog = derived_dialog_data_for_peer(
                        app_id,
                        None,
                        "channel",
                        channel.id,
                        i64::from(top_message),
                    );
                    apply_derived_dialog_counters(
                        &mut dialog,
                        &self.message_repo,
                        caller_id,
                        &derived_dialog,
                    )?;
                }
                entries.push(DialogListEntry {
                    peer: DialogPeerItem::Channel(channel.id),
                    sort_id: channel.id,
                    sort_ts,
                    top_message_sort_id: i64::from(top_message),
                    pinned_order: None,
                    peer_sort_key: "channel",
                    dialog,
                    top_message: latest_message,
                    chat: Some(to_channel_chat_result(&channel)),
                    user: None,
                });
            }

            let private_dialog_cap = limit.saturating_mul(5).max(200);
            let latest_private_messages = load_private_dialog_latest_messages(
                &self.message_repo,
                app_id,
                caller_id,
                private_dialog_cap,
            )?;
            for (peer_user_id, message) in latest_private_messages {
                let top_message = protocol_message_id_from_entity(&message).max(0);
                let mut dialog = dialog_for_user(peer_user_id, top_message, Some(app_id));
                if let Some(db_dialog) = self.dialog_repo.get_dialog_for_owner_or_legacy(
                    app_id,
                    Some(caller_id),
                    "user",
                    peer_user_id,
                )? {
                    apply_dialog_repository_metadata(&mut dialog, &db_dialog);
                    apply_derived_dialog_counters(
                        &mut dialog,
                        &self.message_repo,
                        caller_id,
                        &db_dialog,
                    )?;
                } else {
                    let derived_dialog = derived_dialog_data_for_peer(
                        app_id,
                        Some(caller_id),
                        "user",
                        peer_user_id,
                        i64::from(top_message),
                    );
                    apply_derived_dialog_counters(
                        &mut dialog,
                        &self.message_repo,
                        caller_id,
                        &derived_dialog,
                    )?;
                }
                entries.push(DialogListEntry {
                    peer: DialogPeerItem::User(peer_user_id),
                    sort_id: peer_user_id,
                    sort_ts: message.created_at.timestamp(),
                    top_message_sort_id: i64::from(top_message),
                    pinned_order: None,
                    peer_sort_key: "user",
                    dialog,
                    top_message: Some(message),
                    chat: None,
                    user: Some(user_empty_result(peer_user_id)),
                });
            }
        }

        entries.sort_by(|left, right| {
            let left_pinned_rank = if left.pinned_order.is_some() { 0 } else { 1 };
            let right_pinned_rank = if right.pinned_order.is_some() { 0 } else { 1 };
            left_pinned_rank
                .cmp(&right_pinned_rank)
                .then_with(|| {
                    left.pinned_order
                        .unwrap_or(i32::MAX)
                        .cmp(&right.pinned_order.unwrap_or(i32::MAX))
                })
                .then_with(|| right.sort_ts.cmp(&left.sort_ts))
                .then_with(|| right.top_message_sort_id.cmp(&left.top_message_sort_id))
                .then_with(|| left.peer_sort_key.cmp(right.peer_sort_key))
                .then_with(|| left.sort_id.cmp(&right.sort_id))
        });

        let cursor_peer_from_input = |offset_peer: Option<&InputPeer>| -> Option<DialogPeerItem> {
            match offset_peer.and_then(|peer| peer.kind.as_ref()) {
                Some(input_peer::Kind::InputPeerUser(peer)) => {
                    Some(DialogPeerItem::User(peer.user_id))
                }
                Some(input_peer::Kind::InputPeerUserFromMessage(peer)) => {
                    Some(DialogPeerItem::User(peer.user_id))
                }
                Some(input_peer::Kind::InputPeerExtendedUser(peer)) => {
                    peer.user_id.parse::<i64>().ok().map(DialogPeerItem::User)
                }
                Some(input_peer::Kind::InputPeerChat(peer)) => {
                    Some(DialogPeerItem::Chat(peer.chat_id))
                }
                Some(input_peer::Kind::InputPeerExtendedChat(peer)) => {
                    peer.chat_id.parse::<i64>().ok().map(DialogPeerItem::Chat)
                }
                Some(input_peer::Kind::InputPeerChannel(peer)) => {
                    Some(DialogPeerItem::Channel(peer.channel_id))
                }
                Some(input_peer::Kind::InputPeerChannelFromMessage(peer)) => {
                    Some(DialogPeerItem::Channel(peer.channel_id))
                }
                Some(input_peer::Kind::InputPeerExtendedChannel(peer)) => peer
                    .channel_id
                    .parse::<i64>()
                    .ok()
                    .map(DialogPeerItem::Channel),
                _ => None,
            }
        };

        let peer_matches = |left: &DialogPeerItem, right: &DialogPeerItem| match (left, right) {
            (DialogPeerItem::User(left), DialogPeerItem::User(right)) => left == right,
            (DialogPeerItem::Chat(left), DialogPeerItem::Chat(right)) => left == right,
            (DialogPeerItem::Channel(left), DialogPeerItem::Channel(right)) => left == right,
            _ => false,
        };

        let peer_sort_tuple = |peer: &DialogPeerItem| -> (&'static str, i64) {
            match peer {
                DialogPeerItem::Channel(id) => ("channel", *id),
                DialogPeerItem::Chat(id) => ("chat", *id),
                DialogPeerItem::User(id) => ("user", *id),
            }
        };

        let is_after_sort_boundary =
            |entry: &DialogListEntry, boundary: &DialogSortBoundary| -> bool {
                let entry_pinned_rank = if entry.pinned_order.is_some() { 0 } else { 1 };
                let boundary_pinned_rank = if boundary.pinned_order.is_some() {
                    0
                } else {
                    1
                };
                if entry_pinned_rank != boundary_pinned_rank {
                    return entry_pinned_rank > boundary_pinned_rank;
                }

                let entry_pinned_order = entry.pinned_order.unwrap_or(i32::MAX);
                let boundary_pinned_order = boundary.pinned_order.unwrap_or(i32::MAX);
                if entry_pinned_order != boundary_pinned_order {
                    return entry_pinned_order > boundary_pinned_order;
                }

                if entry.sort_ts != boundary.sort_ts {
                    return entry.sort_ts < boundary.sort_ts;
                }
                if entry.top_message_sort_id != boundary.top_message_sort_id {
                    return entry.top_message_sort_id < boundary.top_message_sort_id;
                }
                entry.peer_sort_key > boundary.peer_sort_key
                    || (entry.peer_sort_key == boundary.peer_sort_key
                        && entry.sort_id > boundary.sort_id)
            };

        let find_cursor_index =
            |entries: &[DialogListEntry], offset_peer: Option<&InputPeer>| -> Option<usize> {
                let cursor_peer = cursor_peer_from_input(offset_peer)?;

                entries
                    .iter()
                    .position(|entry| peer_matches(&entry.peer, &cursor_peer))
            };

        let repository_cursor_boundary = if used_dialog_repository_source {
            cursor_peer_from_input(req.offset_peer.as_ref()).and_then(|cursor_peer| {
                let (peer_type, peer_id) = peer_sort_tuple(&cursor_peer);
                let owner_user_id = if peer_type == "user" {
                    Some(caller_id)
                } else {
                    None
                };
                self.dialog_repo
                    .get_dialog_for_owner(app_id, owner_user_id, peer_type, peer_id)
                    .ok()
                    .flatten()
                    .map(|dialog| DialogSortBoundary {
                        sort_id: dialog.peer_id,
                        sort_ts: dialog.updated_at,
                        top_message_sort_id: dialog.top_message,
                        pinned_order: dialog.pinned_order,
                        peer_sort_key: peer_type,
                    })
            })
        } else {
            None
        };

        let is_after_cursor_sort_boundary = |entry: &DialogListEntry| -> bool {
            let offset_date = i64::from(req.offset_date);
            let offset_id = i64::from(req.offset_id);

            if offset_date > 0 {
                if entry.sort_ts != offset_date {
                    return entry.sort_ts < offset_date;
                }
                if offset_id > 0 && entry.top_message_sort_id != offset_id {
                    return entry.top_message_sort_id < offset_id;
                }
            } else if offset_id > 0 {
                if entry.top_message_sort_id != offset_id {
                    return entry.top_message_sort_id < offset_id;
                }
            } else {
                return false;
            }

            let Some(cursor_peer) = cursor_peer_from_input(req.offset_peer.as_ref()) else {
                return false;
            };
            let (cursor_peer_key, cursor_peer_id) = peer_sort_tuple(&cursor_peer);
            entry.peer_sort_key > cursor_peer_key
                || (entry.peer_sort_key == cursor_peer_key && entry.sort_id > cursor_peer_id)
        };

        if used_dialog_repository_source {
            if let Some(cursor_index) = find_cursor_index(&entries, req.offset_peer.as_ref()) {
                entries = entries.into_iter().skip(cursor_index + 1).collect();
            } else if let Some(boundary) = repository_cursor_boundary.as_ref() {
                entries.retain(|entry| is_after_sort_boundary(entry, boundary));
            } else if req.offset_date > 0 || req.offset_id > 0 {
                entries.retain(is_after_cursor_sort_boundary);
            }
        } else if req.offset_id > 0 {
            entries.retain(|entry| entry.sort_id < req.offset_id as i64);
        }

        let total_count = if used_dialog_repository_source {
            repository_total_count.unwrap_or(visible_count)
        } else {
            entries.len()
        };
        let selected = entries.into_iter().take(limit).collect::<Vec<_>>();
        let mut result_chats = Vec::new();
        let mut users = Vec::new();
        let mut seen_chats = HashSet::new();
        let mut seen_users = HashSet::new();
        let mut dialogs = Vec::with_capacity(selected.len());
        let mut messages = Vec::new();

        for entry in selected {
            if let Some(chat) = entry.chat {
                let chat_id = match chat.kind.as_ref() {
                    Some(chat::Kind::Chat(inner)) => inner.id,
                    Some(chat::Kind::Channel(inner)) => inner.id,
                    _ => 0,
                };
                if chat_id > 0 && seen_chats.insert(chat_id) {
                    result_chats.push(chat);
                }
            }
            if let Some(user) = entry.user {
                let user_id = match user.kind.as_ref() {
                    Some(user::Kind::User(inner)) => inner.id,
                    Some(user::Kind::UserEmpty(inner)) => inner.id,
                    None => 0,
                };
                if user_id > 0 && seen_users.insert(user_id) {
                    users.push(user);
                }
            }
            dialogs.push(entry.dialog);
            if let Some(entity) = entry.top_message {
                let peer = match entry.peer {
                    DialogPeerItem::User(user_id) => Some(Peer {
                        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                            user_id,
                            app_id: Some(app_id),
                        })),
                    }),
                    DialogPeerItem::Chat(chat_id) => Some(Peer {
                        kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                            chat_id,
                            app_id: Some(app_id),
                        })),
                    }),
                    DialogPeerItem::Channel(channel_id) => Some(Peer {
                        kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                            channel_id,
                            app_id: Some(app_id),
                        })),
                    }),
                };
                if let Some(message) = uk_message_zymix_from_entity(&entity, peer, Some(app_id)) {
                    messages.push(message);
                }
            };
        }

        let mut response = envelope.unwrap_or_default();
        // Legacy welcome messages and dialogs can coexist with canonical messages during rollout.
        if response.state.is_none() || total_count > 0 || !dialogs.is_empty() {
            response.result = Some(legacy_dialogs_result(
                dialogs,
                messages,
                result_chats,
                users,
                total_count,
            ));
        }
        Ok(response.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetdialogs as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesGetPeerDialogsHandler {
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    pub(super) message_repo: Arc<dyn MessageRepository>,
    pub(super) tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesGetPeerDialogsHandler {
    /// Creates a new `MessagesGetPeerDialogsHandler`.
    pub fn new(
        dialog_repo: Arc<dyn DialogRepository>,
        chat_repo: Arc<dyn ChatRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
        message_repo: Arc<dyn MessageRepository>,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self {
            dialog_repo,
            chat_repo,
            chat_participant_repo,
            channel_repo,
            channel_participant_repo,
            message_repo,
            tenant_app_mappings,
        }
    }
}

impl RpcHandler for MessagesGetPeerDialogsHandler {
    /// Reads the requested dialogs within the authenticated tenant, host and account.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let context_app_id = required_explicit_context_app_id(context)?;
        let tenant_id = required_context_tenant_id(context)?;
        ensure_tenant_app_scope(&self.tenant_app_mappings, tenant_id, context_app_id)?;
        let envelope_scope = dialog_snapshot_scope(context)?;
        let req = MessagesGetPeerDialogsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if let Some(session_ref) = req.session_ref.as_deref() {
            if !req.peers.is_empty() {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "DIALOG_SELECTOR_CONFLICT".into(),
                });
            }
            let scope = envelope_scope.ok_or_else(|| ProtocolError::RpcError {
                code: 501,
                message: "MESSAGE_ENVELOPE_V2_REQUIRED".into(),
            })?;
            let push_ref = mp_kernel::ids::PublicIdKind::ImConversation
                .decode(session_ref)
                .map(uuid::Uuid::from_u128)
                .ok_or_else(|| ProtocolError::RpcError {
                    code: 400,
                    message: "SESSION_REF_INVALID".into(),
                })?;
            let response = self
                .dialog_repo
                .read_envelope_peer_dialogs(&scope, &[], Some(push_ref))?
                .ok_or_else(|| ProtocolError::RpcError {
                    code: 501,
                    message: "IM_DIALOG_SNAPSHOT_UNAVAILABLE".into(),
                })?;
            return Ok(response.encode_to_vec());
        }
        if req.peers.is_empty() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "peers must not be empty".to_string(),
            });
        }
        if envelope_scope.is_some() && req.peers.len() > 100 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "LIMIT_INVALID".into(),
            });
        }
        let mut envelope_peer_ids = Vec::new();
        let mut dialogs = Vec::<Dialog>::new();
        let mut messages = Vec::<UkMessage>::new();
        let mut chats = Vec::<Chat>::new();
        let mut seen_dialog_peers = HashSet::<String>::new();
        let mut seen_messages = HashSet::<(String, i32)>::new();
        let mut seen_chats = HashSet::<i64>::new();

        for peer in &req.peers {
            match peer.kind.as_ref() {
                Some(input_dialog_peer::Kind::InputDialogPeer(inner)) => {
                    let input_peer =
                        inner.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
                            code: 400,
                            message: "input dialog peer is missing peer".to_string(),
                        })?;
                    let (resolved_peer, _) = resolve_input_peer_with_default(
                        input_peer,
                        caller_id,
                        Some(context_app_id),
                    )?;
                    let (peer_chats, target_type, target_id, peer_for_messages) =
                        resolve_messages_peer_scope_for_app(
                            context_app_id,
                            caller_id,
                            &resolved_peer,
                            &self.chat_repo,
                            &self.chat_participant_repo,
                            &self.channel_repo,
                            &self.channel_participant_repo,
                        )?;
                    let Some(dialog_peer) = peer_for_messages else {
                        continue;
                    };
                    let dialog_key = format!("{}:{}", target_type, target_id);
                    if !seen_dialog_peers.insert(dialog_key.clone()) {
                        continue;
                    }

                    for chat in peer_chats {
                        let chat_id = match chat.kind.as_ref() {
                            Some(chat::Kind::Chat(inner)) => inner.id,
                            Some(chat::Kind::Channel(inner)) => inner.id,
                            _ => 0,
                        };
                        if chat_id > 0 && seen_chats.insert(chat_id) {
                            chats.push(chat);
                        }
                    }

                    let latest_message = match (&resolved_peer.kind, &envelope_scope) {
                        (Some(peer::Kind::PeerUser(user)), Some(_)) => {
                            envelope_peer_ids.push(user.user_id);
                            // During rollout a peer can also have a legacy DM in this host.
                            block_on_repo(self.message_repo.read_private_history(
                                PrivateHistoryQuery {
                                    tenant_id,
                                    app_id: context_app_id,
                                    caller_id,
                                    peer_id: user.user_id,
                                    before_id: None,
                                    after_id: 0,
                                    skip: 0,
                                    limit: 1,
                                },
                            ))?
                            .unwrap_or_default()
                            .into_iter()
                            .next()
                        }
                        _ => block_on_repo(self.message_repo.find_latest_by_target_for_app(
                            context_app_id,
                            target_type,
                            target_id.as_str(),
                            1,
                        ))?
                        .into_iter()
                        .next(),
                    };

                    let top_message = latest_message
                        .as_ref()
                        .map(protocol_message_id_from_entity)
                        .filter(|value| *value > 0)
                        .unwrap_or(0);
                    dialogs.push(Dialog {
                        kind: Some(dialog::Kind::Dialog(DialogCtor {
                            app_id: Some(context_app_id),
                            pinned: None,
                            unread_mark: None,
                            view_forum_as_messages: None,
                            peer: Some(dialog_peer.clone()),
                            top_message,
                            read_inbox_max_id: 0,
                            read_outbox_max_id: 0,
                            unread_count: 0,
                            unread_mentions_count: 0,
                            unread_reactions_count: 0,
                            notify_settings: Some(default_peer_notify_settings()),
                            pts: None,
                            draft: None,
                            folder_id: None,
                            ttl_period: None,
                        })),
                    });

                    if let Some(entity) = latest_message {
                        if let Some(uk_message) = uk_message_zymix_from_entity(
                            &entity,
                            Some(dialog_peer.clone()),
                            Some(context_app_id),
                        ) {
                            if let Some((peer_id_key, message_id)) =
                                uk_message.kind.as_ref().and_then(|kind| match kind {
                                    uk_message::Kind::MessageZymix(inner) => {
                                        let peer_key = inner.peer_id.as_ref().and_then(|peer| {
                                            match peer.kind.as_ref() {
                                                Some(peer::Kind::PeerChat(value)) => {
                                                    Some(format!("chat:{}", value.chat_id))
                                                }
                                                Some(peer::Kind::PeerChannel(value)) => {
                                                    Some(format!("channel:{}", value.channel_id))
                                                }
                                                Some(peer::Kind::PeerUser(value)) => {
                                                    Some(format!("user:{}", value.user_id))
                                                }
                                                _ => None,
                                            }
                                        })?;
                                        Some((peer_key, inner.id))
                                    }
                                    _ => None,
                                })
                            {
                                if seen_messages.insert((peer_id_key, message_id)) {
                                    messages.push(uk_message);
                                }
                            }
                        }
                    }
                }
                Some(input_dialog_peer::Kind::InputDialogPeerFolder(folder)) => {
                    if folder.folder_id < 0 {
                        return Err(ProtocolError::RpcError {
                            code: 400,
                            message: "folder_id must be non-negative".to_string(),
                        });
                    }
                }
                None => {
                    return Err(ProtocolError::RpcError {
                        code: 400,
                        message: "invalid input dialog peer".to_string(),
                    });
                }
            }
        }
        let legacy = get_peer_dialogs_response(dialogs, messages, chats, vec![]);
        let mut response = if let Some(scope) = envelope_scope {
            self.dialog_repo
                .read_envelope_peer_dialogs(&scope, &envelope_peer_ids, None)?
                .unwrap_or_default()
        } else {
            MessagesGetPeerDialogsResponse::default()
        };
        response.result = legacy.result;
        Ok(response.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetpeerdialogs as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[derive(Default)]
pub struct MessagesGetDialogFiltersHandler;

impl MessagesGetDialogFiltersHandler {
    /// Creates a new `MessagesGetDialogFiltersHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesGetDialogFiltersHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesGetDialogFiltersRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        require_user_id(context)?;
        Err(user_state_query_pending("messages.getDialogFilters"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetdialogfilters as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[derive(Default)]
pub struct MessagesGetSuggestedDialogFiltersHandler;

impl MessagesGetSuggestedDialogFiltersHandler {
    /// Creates a new `MessagesGetSuggestedDialogFiltersHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesGetSuggestedDialogFiltersHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesGetSuggestedDialogFiltersRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        require_user_id(context)?;
        Err(user_state_query_pending(
            "messages.getSuggestedDialogFilters",
        ))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetsuggesteddialogfilters as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[derive(Default)]
pub struct MessagesUpdateDialogFilterHandler;

impl MessagesUpdateDialogFilterHandler {
    /// Creates a new `MessagesUpdateDialogFilterHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesUpdateDialogFilterHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesUpdateDialogFilterRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        require_user_id(context)?;
        Err(user_state_mutation_pending("messages.updateDialogFilter"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesUpdatedialogfilter as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[derive(Default)]
pub struct MessagesUpdateDialogFiltersOrderHandler;

impl MessagesUpdateDialogFiltersOrderHandler {
    /// Creates a new `MessagesUpdateDialogFiltersOrderHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesUpdateDialogFiltersOrderHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesUpdateDialogFiltersOrderRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        require_user_id(context)?;
        Err(user_state_mutation_pending(
            "messages.updateDialogFiltersOrder",
        ))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesUpdatedialogfiltersorder as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[derive(Default)]
pub struct MessagesToggleDialogFilterTagsHandler;

impl MessagesToggleDialogFilterTagsHandler {
    /// Creates a new `MessagesToggleDialogFilterTagsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesToggleDialogFilterTagsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesToggleDialogFilterTagsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        require_user_id(context)?;
        Err(user_state_mutation_pending(
            "messages.toggleDialogFilterTags",
        ))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesToggledialogfiltertags as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct FoldersEditPeerFoldersHandler {
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) updates_manager: Arc<UpdatesManager>,
}

impl FoldersEditPeerFoldersHandler {
    /// Creates a `FoldersEditPeerFoldersHandler` wired with the given manager.
    pub(super) fn new_with_manager(
        dialog_repo: Arc<dyn DialogRepository>,
        updates_manager: Arc<UpdatesManager>,
    ) -> Self {
        Self {
            dialog_repo,
            updates_manager,
        }
    }
}

impl RpcHandler for FoldersEditPeerFoldersHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = FoldersEditPeerFoldersRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if req.folder_peers.is_empty() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "folder_peers must not be empty".to_string(),
            });
        }
        let caller_id = require_user_id(context)?;
        let app_id =
            normalized_context_app_id(context).unwrap_or_else(crate::config::get_default_app_id);
        let default_app_id = normalized_context_app_id(context);
        let pts_count = i32::try_from(req.folder_peers.len()).unwrap_or(i32::MAX);
        let mut folder_peers = Vec::with_capacity(req.folder_peers.len());
        let mut changed_dialogs = Vec::with_capacity(req.folder_peers.len());

        for input_folder_peer in req.folder_peers {
            let inner = match input_folder_peer.kind {
                Some(input_folder_peer::Kind::InputFolderPeer(inner)) => inner,
                None => {
                    return Err(ProtocolError::RpcError {
                        code: 400,
                        message: "input folder peer is required".to_string(),
                    });
                }
            };
            if inner.folder_id < 0 {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "folder_id must be non-negative".to_string(),
                });
            }
            let input_peer = inner.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "input folder peer is missing peer".to_string(),
            })?;
            let (peer, _) = resolve_input_peer_with_default(input_peer, caller_id, default_app_id)?;
            let Some((peer_type, peer_id)) = peer_to_dialog_coords(&peer) else {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "unsupported folder peer".to_string(),
                });
            };
            let owner_user_id = if peer_type == "user" {
                Some(caller_id)
            } else {
                None
            };
            self.dialog_repo.update_dialog_fields_for_owner(
                app_id,
                owner_user_id,
                peer_type,
                peer_id,
                None,
                None,
                None,
                Some(inner.folder_id),
            )?;
            changed_dialogs.push((owner_user_id, peer_type.to_string(), peer_id));
            folder_peers.push(peer_to_folder_peer(peer, inner.folder_id));
        }

        let state = record_folder_peers_update_for_user(
            &self.updates_manager,
            app_id,
            caller_id,
            context.device_id(),
            folder_peers.clone(),
            pts_count,
        );
        let update =
            build_folder_peers_update(folder_peers, clamp_i64_to_i32(state.pts), pts_count);
        let result = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![update],
                users: vec![],
                chats: vec![],
                date: clamp_i64_to_i32(state.date),
                seq: clamp_i64_to_i32(state.seq),
            })),
        };
        for (owner_user_id, peer_type, peer_id) in changed_dialogs {
            if let Some(dialog) =
                self.dialog_repo
                    .get_dialog_for_owner(app_id, owner_user_id, &peer_type, peer_id)?
            {
                record_dialog_state_update_for_user(
                    &self.updates_manager,
                    app_id,
                    caller_id,
                    context.device_id(),
                    &dialog,
                );
            }
        }
        Ok(FoldersEditPeerFoldersResponse {
            result: Some(result),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFoldersEditpeerfolders as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesMarkDialogUnreadHandler {
    pub(super) contact_repo: Arc<dyn ContactRepository>,
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    pub(super) updates_manager: Arc<UpdatesManager>,
}

impl MessagesMarkDialogUnreadHandler {
    /// Creates a new `MessagesMarkDialogUnreadHandler`.
    pub fn new(
        contact_repo: Arc<dyn ContactRepository>,
        chat_repo: Arc<dyn ChatRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    ) -> Self {
        Self::new_with_manager(
            contact_repo,
            chat_repo,
            chat_participant_repo,
            channel_repo,
            channel_participant_repo,
            Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
                crate::messaging::update_state::UpdateStateManager::new(),
            ))),
        )
    }

    /// Creates a `MessagesMarkDialogUnreadHandler` wired with the given manager.
    pub fn new_with_manager(
        contact_repo: Arc<dyn ContactRepository>,
        chat_repo: Arc<dyn ChatRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
        updates_manager: Arc<UpdatesManager>,
    ) -> Self {
        Self {
            contact_repo,
            chat_repo,
            chat_participant_repo,
            channel_repo,
            channel_participant_repo,
            updates_manager,
        }
    }
}

impl RpcHandler for MessagesMarkDialogUnreadHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = MessagesMarkDialogUnreadRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let caller_id = context
            .user_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".to_string()))?;
        let input_dialog_peer = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;
        if let Some(parent_peer) = req.parent_peer.as_ref() {
            let (resolved_parent_peer, _) = resolve_input_peer_with_default(
                parent_peer,
                caller_id,
                normalized_context_app_id(context),
            )?;
            resolve_messages_peer_scope(
                caller_id,
                &resolved_parent_peer,
                &self.chat_repo,
                &self.chat_participant_repo,
                &self.channel_repo,
                &self.channel_participant_repo,
            )?;
        }

        let app_id =
            normalized_context_app_id(context).unwrap_or_else(crate::config::get_default_app_id);
        let default_app_id = normalized_context_app_id(context);
        let mark_key = resolve_dialog_unread_mark_key(
            input_dialog_peer,
            caller_id,
            default_app_id,
            &self.chat_repo,
            &self.chat_participant_repo,
            &self.channel_repo,
            &self.channel_participant_repo,
        )?;
        let mut keys = load_dialog_unread_mark_keys(&self.contact_repo, caller_id)?;
        let unread = req.unread.unwrap_or(true);
        if unread {
            keys.insert(mark_key);
        } else {
            keys.remove(&mark_key);
        }
        save_dialog_unread_mark_keys(&self.contact_repo, caller_id, &keys)?;
        record_dialog_unread_mark_update_for_user(
            &self.updates_manager,
            app_id,
            caller_id,
            context.device_id(),
            mark_key,
            unread,
            default_app_id,
        );
        Ok(mark_dialog_unread_response(true))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesMarkdialogunread as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

impl MessagesGetDialogUnreadMarksHandler {
    /// Creates a new `MessagesGetDialogUnreadMarksHandler`.
    pub fn new(
        contact_repo: Arc<dyn ContactRepository>,
        chat_repo: Arc<dyn ChatRepository>,
        chat_participant_repo: Arc<dyn ChatParticipantRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    ) -> Self {
        Self {
            contact_repo,
            chat_repo,
            chat_participant_repo,
            channel_repo,
            channel_participant_repo,
        }
    }
}

pub struct MessagesGetDialogUnreadMarksHandler {
    pub(super) contact_repo: Arc<dyn ContactRepository>,
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) chat_participant_repo: Arc<dyn ChatParticipantRepository>,
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
}

impl RpcHandler for MessagesGetDialogUnreadMarksHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = MessagesGetDialogUnreadMarksRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let caller_id = context
            .user_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".to_string()))?;

        let resolved_parent_peer = if let Some(parent_peer) = req.parent_peer.as_ref() {
            let (resolved_parent_peer, _) = resolve_input_peer_with_default(
                parent_peer,
                caller_id,
                normalized_context_app_id(context),
            )?;
            resolve_messages_peer_scope(
                caller_id,
                &resolved_parent_peer,
                &self.chat_repo,
                &self.chat_participant_repo,
                &self.channel_repo,
                &self.channel_participant_repo,
            )?;
            Some(resolved_parent_peer)
        } else {
            None
        };

        let keys = load_dialog_unread_mark_keys(&self.contact_repo, caller_id)?;
        let mut result = Vec::new();
        for key in keys {
            if let Some(parent_peer) = resolved_parent_peer.as_ref() {
                let Some(candidate_peer) =
                    dialog_unread_mark_key_to_peer(key, normalized_context_app_id(context))
                else {
                    continue;
                };
                if candidate_peer.kind != parent_peer.kind {
                    continue;
                }
            }
            if let Some(candidate_peer) =
                dialog_unread_mark_key_to_peer(key, normalized_context_app_id(context))
            {
                if resolve_messages_peer_scope(
                    caller_id,
                    &candidate_peer,
                    &self.chat_repo,
                    &self.chat_participant_repo,
                    &self.channel_repo,
                    &self.channel_participant_repo,
                )
                .is_err()
                {
                    continue;
                }
            }
            result.push(dialog_unread_mark_key_to_dialog_peer(
                key,
                normalized_context_app_id(context),
            ));
        }
        Ok(get_dialog_unread_marks_response(result))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetdialogunreadmarks as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesGetSavedDialogsHandler {
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    pub(super) connection_manager: Arc<ConnectionManager>,
    pub(super) message_repo: Arc<dyn MessageRepository>,
}

impl MessagesGetSavedDialogsHandler {
    /// Creates a new `MessagesGetSavedDialogsHandler`.
    pub fn new(
        chat_repo: Arc<dyn ChatRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
        connection_manager: Arc<ConnectionManager>,
        message_repo: Arc<dyn MessageRepository>,
    ) -> Self {
        Self {
            chat_repo,
            channel_repo,
            channel_participant_repo,
            connection_manager,
            message_repo,
        }
    }
}

impl RpcHandler for MessagesGetSavedDialogsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = MessagesGetSavedDialogsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if req.limit <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "limit must be positive".to_string(),
            });
        }
        let caller_id = context
            .user_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".to_string()))?;
        let app_id = normalized_context_app_id(context).ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "app_id is required".to_string(),
        })?;
        let offset_peer = req
            .offset_peer
            .as_ref()
            .ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "offset_peer is required".to_string(),
            })?;
        let (resolved_offset_peer, _) =
            resolve_input_peer_with_default(offset_peer, caller_id, Some(app_id))?;
        let resolved_parent_peer = if let Some(parent_peer) = req.parent_peer.as_ref() {
            Some(resolve_input_peer_with_default(parent_peer, caller_id, Some(app_id))?.0)
        } else {
            None
        };

        let limit = req.limit.clamp(1, 100) as usize;
        let mut chats = block_on_repo(self.chat_repo.list_by_user_for_app(app_id, caller_id))?
            .into_iter()
            .filter(|item| item.deleted_at.is_none())
            .collect::<Vec<_>>();
        let channels = list_visible_channels_for_app(
            &self.channel_repo,
            &self.channel_participant_repo,
            app_id,
            caller_id,
        )?;

        let mut items = Vec::with_capacity(chats.len() + channels.len());
        items.extend(chats.drain(..).map(SavedDialogItem::Chat));
        items.extend(channels.into_iter().map(SavedDialogItem::Channel));
        items.sort_by(|left, right| {
            right
                .updated_at_ts()
                .cmp(&left.updated_at_ts())
                .then_with(|| right.id().cmp(&left.id()))
        });

        if let Some(parent_peer_kind) = resolved_parent_peer
            .as_ref()
            .and_then(|peer| peer.kind.as_ref())
        {
            match parent_peer_kind {
                peer::Kind::PeerChat(parent_chat) => {
                    items.retain(|item| matches!(item, SavedDialogItem::Chat(chat) if chat.id == parent_chat.chat_id));
                }
                peer::Kind::PeerChannel(parent_channel) => {
                    items.retain(|item| matches!(item, SavedDialogItem::Channel(channel) if channel.id == parent_channel.channel_id));
                }
                _ => {}
            }
        }

        if req.offset_id > 0 {
            items.retain(|item| item.id() < req.offset_id as i64);
        } else if let Some(offset_peer_kind) = resolved_offset_peer.kind.as_ref() {
            match offset_peer_kind {
                peer::Kind::PeerChat(offset_chat) => {
                    items.retain(|item| item.id() < offset_chat.chat_id);
                }
                peer::Kind::PeerChannel(offset_channel) => {
                    items.retain(|item| item.id() < offset_channel.channel_id);
                }
                _ => {}
            }
        }

        let total_count = items.len();
        let selected = items.into_iter().take(limit).collect::<Vec<_>>();
        if req.hash != 0 && req.hash == saved_dialogs_content_hash(&selected) {
            return Ok(MessagesGetSavedDialogsResponse {
                result: Some(get_saved_dialogs_not_modified_response(total_count)),
            }
            .encode_to_vec());
        }
        let (top_message_by_dialog, messages) =
            saved_dialog_messages(&selected, &self.message_repo, Some(app_id))?;
        let users = saved_dialog_creator_users(&selected, &self.connection_manager);
        Ok(MessagesGetSavedDialogsResponse {
            result: Some(get_saved_dialogs_response(
                &selected,
                total_count,
                users,
                &top_message_by_dialog,
                messages,
                Some(app_id),
            )),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetsaveddialogs as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesGetSavedDialogsByIdHandler {
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    pub(super) channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
    pub(super) connection_manager: Arc<ConnectionManager>,
    pub(super) message_repo: Arc<dyn MessageRepository>,
}

impl MessagesGetSavedDialogsByIdHandler {
    /// Creates a new `MessagesGetSavedDialogsByIdHandler`.
    pub fn new(
        chat_repo: Arc<dyn ChatRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        channel_participant_repo: Arc<dyn ChannelParticipantRepository>,
        connection_manager: Arc<ConnectionManager>,
        message_repo: Arc<dyn MessageRepository>,
    ) -> Self {
        Self {
            chat_repo,
            channel_repo,
            channel_participant_repo,
            connection_manager,
            message_repo,
        }
    }
}

impl RpcHandler for MessagesGetSavedDialogsByIdHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = MessagesGetSavedDialogsByIdRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if req.ids.is_empty() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "ids must not be empty".to_string(),
            });
        }
        let caller_id = context
            .user_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".to_string()))?;
        let app_id = normalized_context_app_id(context).ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "app_id is required".to_string(),
        })?;
        let resolved_parent_peer = if let Some(parent_peer) = req.parent_peer.as_ref() {
            Some(resolve_input_peer_with_default(parent_peer, caller_id, Some(app_id))?.0)
        } else {
            None
        };

        enum RequestedSavedPeer {
            Chat(i64),
            Channel(i64),
        }
        let mut requested_peers = Vec::new();
        for input_peer in &req.ids {
            let (resolved_peer, _) =
                resolve_input_peer_with_default(input_peer, caller_id, Some(app_id))?;
            match resolved_peer.kind {
                Some(peer::Kind::PeerChat(chat_peer)) => {
                    requested_peers.push(RequestedSavedPeer::Chat(chat_peer.chat_id))
                }
                Some(peer::Kind::PeerChannel(channel_peer)) => {
                    requested_peers.push(RequestedSavedPeer::Channel(channel_peer.channel_id))
                }
                _ => {}
            }
        }

        let mut chats_by_id =
            block_on_repo(self.chat_repo.list_by_user_for_app(app_id, caller_id))?
                .into_iter()
                .filter(|item| item.deleted_at.is_none())
                .map(|item| (item.id, item))
                .collect::<HashMap<_, _>>();

        let visible_channels = list_visible_channels_for_app(
            &self.channel_repo,
            &self.channel_participant_repo,
            app_id,
            caller_id,
        )?;
        let mut channels_by_id = visible_channels
            .into_iter()
            .map(|item| (item.id, item))
            .collect::<HashMap<_, _>>();

        let parent_chat_id =
            resolved_parent_peer
                .as_ref()
                .and_then(|peer| match peer.kind.as_ref() {
                    Some(peer::Kind::PeerChat(chat_peer)) => Some(chat_peer.chat_id),
                    _ => None,
                });
        let parent_channel_id =
            resolved_parent_peer
                .as_ref()
                .and_then(|peer| match peer.kind.as_ref() {
                    Some(peer::Kind::PeerChannel(channel_peer)) => Some(channel_peer.channel_id),
                    _ => None,
                });

        let mut seen_chat_ids = HashSet::new();
        let mut seen_channel_ids = HashSet::new();
        let mut selected: Vec<SavedDialogItem> = Vec::new();
        for requested_peer in requested_peers {
            match requested_peer {
                RequestedSavedPeer::Chat(chat_id) => {
                    if !seen_chat_ids.insert(chat_id) {
                        continue;
                    }
                    if let Some(parent_chat_id) = parent_chat_id {
                        if chat_id != parent_chat_id {
                            continue;
                        }
                    }
                    if let Some(chat) = chats_by_id.remove(&chat_id) {
                        selected.push(SavedDialogItem::Chat(chat));
                    }
                }
                RequestedSavedPeer::Channel(channel_id) => {
                    if !seen_channel_ids.insert(channel_id) {
                        continue;
                    }
                    if let Some(parent_channel_id) = parent_channel_id {
                        if channel_id != parent_channel_id {
                            continue;
                        }
                    }
                    if let Some(channel) = channels_by_id.remove(&channel_id) {
                        selected.push(SavedDialogItem::Channel(channel));
                    }
                }
            }
        }

        let total_count = selected.len();
        let (top_message_by_dialog, messages) =
            saved_dialog_messages(&selected, &self.message_repo, Some(app_id))?;
        let users = saved_dialog_creator_users(&selected, &self.connection_manager);
        Ok(MessagesGetSavedDialogsByIdResponse {
            result: Some(get_saved_dialogs_response(
                &selected,
                total_count,
                users,
                &top_message_by_dialog,
                messages,
                Some(app_id),
            )),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetsaveddialogsbyid as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesGetPinnedSavedDialogsHandler;

impl MessagesGetPinnedSavedDialogsHandler {
    /// Creates a new `MessagesGetPinnedSavedDialogsHandler`.
    pub(super) fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesGetPinnedSavedDialogsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesGetPinnedSavedDialogsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        require_user_id(context)?;
        Err(user_state_query_pending("messages.getPinnedSavedDialogs"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetpinnedsaveddialogs as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesToggleSavedDialogPinHandler;

impl MessagesToggleSavedDialogPinHandler {
    /// Creates a new `MessagesToggleSavedDialogPinHandler`.
    pub(super) fn new(_contact_repo: Arc<dyn ContactRepository>) -> Self {
        Self
    }
}

impl RpcHandler for MessagesToggleSavedDialogPinHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = MessagesToggleSavedDialogPinRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let caller_id = context
            .user_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".to_string()))?;
        let input_dialog_peer = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;
        let key = resolve_saved_dialog_pin_key(
            input_dialog_peer,
            caller_id,
            normalized_context_app_id(context),
        )?
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "folder peer is not supported for saved dialog pin".to_string(),
        })?;
        let _ = key;
        Err(user_state_mutation_pending("messages.toggleSavedDialogPin"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesTogglesaveddialogpin as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesReorderPinnedSavedDialogsHandler;

impl MessagesReorderPinnedSavedDialogsHandler {
    /// Creates a new `MessagesReorderPinnedSavedDialogsHandler`.
    pub(super) fn new(_contact_repo: Arc<dyn ContactRepository>) -> Self {
        Self
    }
}

impl RpcHandler for MessagesReorderPinnedSavedDialogsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = MessagesReorderPinnedSavedDialogsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let caller_id = context
            .user_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".to_string()))?;
        let mut order = Vec::new();
        for peer in &req.order {
            if let Some(key) =
                resolve_saved_dialog_pin_key(peer, caller_id, normalized_context_app_id(context))?
            {
                order.push(key);
            }
        }
        let mut deduped = Vec::new();
        let mut seen = HashSet::new();
        for key in order {
            if seen.insert(key) {
                deduped.push(key);
            }
        }
        let _ = (deduped, caller_id, req.force);
        Err(user_state_mutation_pending(
            "messages.reorderPinnedSavedDialogs",
        ))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesReorderpinnedsaveddialogs as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

// ---------------------------------------------------------------------------
// Regular dialog pin handlers (toggleDialogPin / reorderPinnedDialogs / getPinnedDialogs)
// ---------------------------------------------------------------------------

pub struct MessagesToggleDialogPinHandler {
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) updates_manager: Arc<UpdatesManager>,
}

impl MessagesToggleDialogPinHandler {
    /// Creates a new `MessagesToggleDialogPinHandler`.
    #[cfg(test)]
    pub(super) fn new(
        dialog_repo: Arc<dyn DialogRepository>,
        contact_repo: Arc<dyn ContactRepository>,
    ) -> Self {
        Self::new_with_manager(
            dialog_repo,
            contact_repo,
            Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
                crate::messaging::update_state::UpdateStateManager::new(),
            ))),
        )
    }

    /// Creates a `MessagesToggleDialogPinHandler` wired with the given manager.
    pub fn new_with_manager(
        dialog_repo: Arc<dyn DialogRepository>,
        _contact_repo: Arc<dyn ContactRepository>,
        updates_manager: Arc<UpdatesManager>,
    ) -> Self {
        Self {
            dialog_repo,
            updates_manager,
        }
    }
}

impl RpcHandler for MessagesToggleDialogPinHandler {
    /// Persists canonical Wire2 DM pins with SEQ and uses the legacy repository for other dialogs.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = MessagesToggleDialogPinRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let caller_id = require_user_id(context)?;
        let app_id = normalized_context_app_id(context);
        let input_dialog_peer = req.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;
        let wire2 = context.message_envelope_v2();
        let key = resolve_dialog_pin_key(input_dialog_peer, caller_id, app_id, wire2)?.ok_or_else(
            || ProtocolError::RpcError {
                code: 400,
                message: "folder peer is not supported for dialog pin".to_string(),
            },
        )?;

        let pinned = req.pinned.unwrap_or(false);
        if let (true, DialogPinKey::User(peer_id)) = (wire2, key) {
            let scope = auth_session_scope_from_context(context)?;
            if !context.envelope_sync_gate_open() {
                return Err(ProtocolError::RpcError {
                    code: 428,
                    message: "SYNC_BASELINE_REQUIRED".into(),
                });
            }
            if let Some(entry) = self
                .dialog_repo
                .set_envelope_dm_pinned(&scope, peer_id, pinned)?
            {
                self.updates_manager
                    .publish_committed_state(scope.app_id, scope.user_id, entry);
                return Ok(MessagesToggleDialogPinResponse { result: true }.encode_to_vec());
            }
        }
        let (peer_type, peer_id) = dialog_pin_key_to_peer(&key);
        let owner_user_id = if peer_type == "user" {
            Some(caller_id)
        } else {
            None
        };

        // Resolve effective app_id for dialogs storage
        let effective_app_id = app_id.unwrap_or(caller_id);

        if pinned {
            // 获取下一个固定顺序值，将对话固定
            let next_order = self.dialog_repo.get_next_pinned_order(effective_app_id)?;
            // 先 upsert 确保对话存在，再更新 pinned_order
            self.dialog_repo.update_pinned_order_for_owner(
                effective_app_id,
                owner_user_id,
                &peer_type,
                peer_id,
                Some(next_order),
            )?;
        } else {
            self.dialog_repo.update_pinned_order_for_owner(
                effective_app_id,
                owner_user_id,
                &peer_type,
                peer_id,
                None,
            )?;
        }
        record_dialog_pinned_update_for_user(
            &self.updates_manager,
            effective_app_id,
            caller_id,
            context.device_id(),
            key,
            pinned,
            app_id,
        );
        if let Some(dialog) = self.dialog_repo.get_dialog_for_owner(
            effective_app_id,
            owner_user_id,
            &peer_type,
            peer_id,
        )? {
            record_dialog_state_update_for_user(
                &self.updates_manager,
                effective_app_id,
                caller_id,
                context.device_id(),
                &dialog,
            );
        }

        Ok(MessagesToggleDialogPinResponse { result: true }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesToggledialogpin as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesReorderPinnedDialogsHandler {
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) updates_manager: Arc<UpdatesManager>,
}

impl MessagesReorderPinnedDialogsHandler {
    /// Creates a new `MessagesReorderPinnedDialogsHandler`.
    #[cfg(test)]
    pub(super) fn new(
        dialog_repo: Arc<dyn DialogRepository>,
        contact_repo: Arc<dyn ContactRepository>,
    ) -> Self {
        Self::new_with_manager(
            dialog_repo,
            contact_repo,
            Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
                crate::messaging::update_state::UpdateStateManager::new(),
            ))),
        )
    }

    /// Creates a `MessagesReorderPinnedDialogsHandler` wired with the given manager.
    pub fn new_with_manager(
        dialog_repo: Arc<dyn DialogRepository>,
        _contact_repo: Arc<dyn ContactRepository>,
        updates_manager: Arc<UpdatesManager>,
    ) -> Self {
        Self {
            dialog_repo,
            updates_manager,
        }
    }
}

impl RpcHandler for MessagesReorderPinnedDialogsHandler {
    /// Commits canonical Wire2 pins with SEQ and routes legacy dialog requests to their existing path.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = MessagesReorderPinnedDialogsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let caller_id = require_user_id(context)?;
        let app_id = normalized_context_app_id(context);
        let effective_app_id = app_id.unwrap_or(caller_id);
        let wire2 = context.message_envelope_v2();
        let force = req.force.unwrap_or(false);

        // 解析请求中的 peer 顺序
        let mut requested_peers: Vec<(String, i64)> = Vec::new();
        let mut seen = HashSet::new();
        let mut contains_other_peers = false;
        for peer in &req.order {
            if let Some(key) = resolve_dialog_pin_key(peer, caller_id, app_id, wire2)? {
                contains_other_peers |= !matches!(key, DialogPinKey::User(_));
                if seen.insert(key) {
                    let (pt, pid) = dialog_pin_key_to_peer(&key);
                    requested_peers.push((pt, pid));
                }
            } else {
                contains_other_peers = true;
            }
        }

        if wire2 {
            let scope = auth_session_scope_from_context(context)?;
            if !context.envelope_sync_gate_open() {
                return Err(ProtocolError::RpcError {
                    code: 428,
                    message: "SYNC_BASELINE_REQUIRED".into(),
                });
            }
            let dm_peers = requested_peers
                .iter()
                .filter_map(|(peer_type, peer_id)| (peer_type == "user").then_some(*peer_id))
                .collect::<Vec<_>>();
            if let Some(entries) = self.dialog_repo.reorder_envelope_dm_pins(
                &scope,
                req.folder_id,
                &dm_peers,
                contains_other_peers,
                force,
            )? {
                for entry in entries {
                    self.updates_manager.publish_committed_state(
                        scope.app_id,
                        scope.user_id,
                        entry,
                    );
                }
                return Ok(MessagesReorderPinnedDialogsResponse { result: true }.encode_to_vec());
            }
        }

        let final_peers = if force {
            requested_peers
        } else {
            // 合并模式：新请求的对话在前，原有固定对话中不在请求中的追加到末尾
            let current =
                self.dialog_repo
                    .get_pinned_dialogs_for_owner(effective_app_id, caller_id, 1000)?;
            let mut merged = requested_peers.clone();
            let requested_set: HashSet<(String, i64)> = requested_peers.into_iter().collect();
            for d in current {
                let pair = (d.peer_type.clone(), d.peer_id);
                if !requested_set.contains(&pair) {
                    merged.push(pair);
                }
            }
            merged
        };

        let update_order = final_peers
            .iter()
            .filter_map(|(peer_type, peer_id)| dialog_pin_key_from_peer(peer_type, *peer_id))
            .collect::<Vec<_>>();

        // 生成新的批量更新（pinned_order 从 1 开始递增）
        let final_peer_keys = final_peers.clone();
        let updates: Vec<(String, i64, i32)> = final_peers
            .into_iter()
            .enumerate()
            .map(|(idx, (pt, pid))| (pt, pid, idx as i32 + 1))
            .collect();

        self.dialog_repo.bulk_update_pinned_orders_for_owner(
            effective_app_id,
            caller_id,
            updates,
        )?;
        record_pinned_dialogs_update_for_user(
            &self.updates_manager,
            effective_app_id,
            caller_id,
            context.device_id(),
            update_order,
            Some(req.folder_id),
            app_id,
        );
        for (peer_type, peer_id) in final_peer_keys {
            let owner_user_id = if peer_type == "user" {
                Some(caller_id)
            } else {
                None
            };
            if let Some(dialog) = self.dialog_repo.get_dialog_for_owner(
                effective_app_id,
                owner_user_id,
                &peer_type,
                peer_id,
            )? {
                record_dialog_state_update_for_user(
                    &self.updates_manager,
                    effective_app_id,
                    caller_id,
                    context.device_id(),
                    &dialog,
                );
            }
        }
        Ok(MessagesReorderPinnedDialogsResponse { result: true }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesReorderpinneddialogs as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MessagesGetPinnedDialogsHandler {
    pub(super) dialog_repo: Arc<dyn DialogRepository>,
    pub(super) chat_repo: Arc<dyn ChatRepository>,
    pub(super) channel_repo: Arc<dyn ChannelRepository>,
    pub(super) message_repo: Arc<dyn MessageRepository>,
}

impl MessagesGetPinnedDialogsHandler {
    /// Creates a new `MessagesGetPinnedDialogsHandler`.
    pub(super) fn new(
        dialog_repo: Arc<dyn DialogRepository>,
        _contact_repo: Arc<dyn ContactRepository>,
        chat_repo: Arc<dyn ChatRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
        message_repo: Arc<dyn MessageRepository>,
    ) -> Self {
        Self {
            dialog_repo,
            chat_repo,
            channel_repo,
            message_repo,
        }
    }
}

impl RpcHandler for MessagesGetPinnedDialogsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesGetPinnedDialogsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let caller_id = require_user_id(context)?;
        let app_id = normalized_context_app_id(context);
        let effective_app_id = app_id.unwrap_or(caller_id);

        // 从 dialogs 表获取所有固定对话（按 pinned_order 排序）
        let pinned =
            self.dialog_repo
                .get_pinned_dialogs_for_owner(effective_app_id, caller_id, 100)?;
        if pinned.is_empty() {
            return Ok(get_peer_dialogs_response(vec![], vec![], vec![], vec![]).encode_to_vec());
        }

        let mut dialogs = Vec::with_capacity(pinned.len());
        let mut messages = Vec::new();
        let mut result_chats = Vec::new();
        let mut users = Vec::new();
        let mut seen_chats = HashSet::new();
        let mut seen_users = HashSet::new();

        for db_dialog in &pinned {
            match db_dialog.peer_type.as_str() {
                "user" => {
                    let user_id = db_dialog.peer_id;
                    // 使用 dialogs 表中的 top_message，回退到数据库查询
                    let top_msg_id = if db_dialog.top_message > 0 {
                        db_dialog.top_message as i32
                    } else {
                        let latest =
                            block_on_repo(self.message_repo.find_latest_by_target_for_app(
                                db_dialog.app_id,
                                "user",
                                &user_id.to_string(),
                                1,
                            ))?;
                        latest
                            .into_iter()
                            .next()
                            .map(|e| protocol_message_id_from_entity(&e))
                            .filter(|v| *v > 0)
                            .unwrap_or(0)
                    };
                    let mut dialog = dialog_for_user(user_id, top_msg_id, app_id);
                    set_dialog_pinned(&mut dialog, true);
                    // 填充 dialogs 表中的元数据
                    if let Some(dialog::Kind::Dialog(ref mut inner)) = dialog.kind {
                        inner.unread_count = db_dialog.unread_count;
                        inner.read_inbox_max_id = db_dialog.read_inbox_max as i32;
                        inner.pts = Some(db_dialog.pts as i32);
                    }
                    apply_derived_dialog_counters(
                        &mut dialog,
                        &self.message_repo,
                        caller_id,
                        db_dialog,
                    )?;
                    dialogs.push(dialog);
                    if seen_users.insert(user_id) {
                        users.push(user_empty_result(user_id));
                    }
                    // 附加最新消息（使用 top_message）
                    if db_dialog.top_message > 0 {
                        let latest_user_msgs =
                            block_on_repo(self.message_repo.find_latest_by_target_for_app(
                                db_dialog.app_id,
                                "user",
                                &user_id.to_string(),
                                1,
                            ))?;
                        if let Some(entity) = latest_user_msgs.into_iter().next() {
                            let peer = Some(Peer {
                                kind: Some(peer::Kind::PeerUser(PeerUserCtor { user_id, app_id })),
                            });
                            if let Some(msg) = uk_message_zymix_from_entity(&entity, peer, app_id) {
                                messages.push(msg);
                            }
                        }
                    }
                }
                "chat" => {
                    let chat_id = db_dialog.peer_id;
                    let chat = block_on_repo(self.chat_repo.find_by_id(chat_id))?;
                    if let Some(chat) = chat {
                        let top_msg_id = if db_dialog.top_message > 0 {
                            db_dialog.top_message as i32
                        } else {
                            let latest =
                                block_on_repo(self.message_repo.find_latest_by_target_for_app(
                                    db_dialog.app_id,
                                    "chat",
                                    &chat_id.to_string(),
                                    1,
                                ))?;
                            latest
                                .into_iter()
                                .next()
                                .map(|e| protocol_message_id_from_entity(&e))
                                .filter(|v| *v > 0)
                                .unwrap_or(0)
                        };
                        let mut dialog = dialog_for_chat(&chat, top_msg_id, app_id);
                        set_dialog_pinned(&mut dialog, true);
                        if let Some(dialog::Kind::Dialog(ref mut inner)) = dialog.kind {
                            inner.unread_count = db_dialog.unread_count;
                            inner.read_inbox_max_id = db_dialog.read_inbox_max as i32;
                            inner.pts = Some(db_dialog.pts as i32);
                        }
                        apply_derived_dialog_counters(
                            &mut dialog,
                            &self.message_repo,
                            caller_id,
                            db_dialog,
                        )?;
                        dialogs.push(dialog);
                        if seen_chats.insert(chat.id) {
                            result_chats.push(to_chat_result(&chat));
                        }
                        if db_dialog.top_message > 0 {
                            let latest_chat_msgs =
                                block_on_repo(self.message_repo.find_latest_by_target_for_app(
                                    db_dialog.app_id,
                                    "chat",
                                    &chat_id.to_string(),
                                    1,
                                ))?;
                            if let Some(entity) = latest_chat_msgs.into_iter().next() {
                                let peer = Some(Peer {
                                    kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                                        chat_id,
                                        app_id,
                                    })),
                                });
                                if let Some(msg) =
                                    uk_message_zymix_from_entity(&entity, peer, app_id)
                                {
                                    messages.push(msg);
                                }
                            }
                        }
                    }
                }
                "channel" => {
                    let channel_id = db_dialog.peer_id;
                    let channel = block_on_repo(self.channel_repo.find_by_id(channel_id))?;
                    if let Some(channel) = channel {
                        let top_msg_id = if db_dialog.top_message > 0 {
                            db_dialog.top_message as i32
                        } else {
                            let latest =
                                block_on_repo(self.message_repo.find_latest_by_target_for_app(
                                    db_dialog.app_id,
                                    "channel",
                                    &channel_id.to_string(),
                                    1,
                                ))?;
                            latest
                                .into_iter()
                                .next()
                                .map(|e| protocol_message_id_from_entity(&e))
                                .filter(|v| *v > 0)
                                .unwrap_or(0)
                        };
                        let mut dialog = dialog_for_channel(&channel, top_msg_id, app_id);
                        set_dialog_pinned(&mut dialog, true);
                        if let Some(dialog::Kind::Dialog(ref mut inner)) = dialog.kind {
                            inner.unread_count = db_dialog.unread_count;
                            inner.read_inbox_max_id = db_dialog.read_inbox_max as i32;
                            inner.pts = Some(db_dialog.pts as i32);
                        }
                        apply_derived_dialog_counters(
                            &mut dialog,
                            &self.message_repo,
                            caller_id,
                            db_dialog,
                        )?;
                        dialogs.push(dialog);
                        if seen_chats.insert(channel.id) {
                            result_chats.push(to_channel_chat_result(&channel));
                        }
                        if db_dialog.top_message > 0 {
                            let latest_chan_msgs =
                                block_on_repo(self.message_repo.find_latest_by_target_for_app(
                                    db_dialog.app_id,
                                    "channel",
                                    &channel_id.to_string(),
                                    1,
                                ))?;
                            if let Some(entity) = latest_chan_msgs.into_iter().next() {
                                let peer = Some(Peer {
                                    kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                                        channel_id,
                                        app_id,
                                    })),
                                });
                                if let Some(msg) =
                                    uk_message_zymix_from_entity(&entity, peer, app_id)
                                {
                                    messages.push(msg);
                                }
                            }
                        }
                    }
                }
                _ => {
                    warn!(
                        "unknown peer_type '{}' in pinned dialog, skipping",
                        db_dialog.peer_type
                    );
                }
            }
        }

        Ok(get_peer_dialogs_response(dialogs, messages, result_chats, users).encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetpinneddialogs as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}
/// Sets the `pinned` flag on a `Dialog`.
pub(super) fn set_dialog_pinned(dialog: &mut Dialog, pinned: bool) {
    if let Some(dialog::Kind::Dialog(ref mut inner)) = dialog.kind {
        inner.pinned = Some(pinned);
    }
}
