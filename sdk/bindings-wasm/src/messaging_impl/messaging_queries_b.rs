fn chatlists_check_chatlist_invite_promise(slug: String) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized_slug = slug.trim().to_string();
        if normalized_slug.is_empty() {
            return Err(to_js_sdk_error("InvalidInput", "slug cannot be empty"));
        }
        let session = runtime_account_session().await?;
        let result = session
            .chatlists_check_chatlist_invite_exists(normalized_slug)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn chatlists_export_chatlist_invite_promise(
    filter_id: i32,
    title: String,
    peers: Vec<PeerId>,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized_filter_id = normalize_chatlist_filter_id(filter_id)?;
        let normalized_title = title.trim().to_string();
        if normalized_title.is_empty() {
            return Err(to_js_sdk_error("InvalidInput", "title cannot be empty"));
        }
        let mut core_peers = Vec::with_capacity(peers.len());
        for peer in &peers {
            core_peers.push(to_core_dialog_filter_peer(peer)?);
        }
        let session = runtime_account_session().await?;
        let result = session
            .chatlists_export_chatlist_invite_simple(
                normalized_filter_id,
                normalized_title,
                core_peers,
            )
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn chatlists_get_exported_invites_count_promise(filter_id: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized_filter_id = normalize_chatlist_filter_id(filter_id)?;
        let session = runtime_account_session().await?;
        let count = session
            .chatlists_get_exported_invites_count(normalized_filter_id)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn chatlists_get_chatlist_updates_missing_peers_count_promise(filter_id: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized_filter_id = normalize_chatlist_filter_id(filter_id)?;
        let session = runtime_account_session().await?;
        let count = session
            .chatlists_get_chatlist_updates_missing_peers_count(normalized_filter_id)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn chatlists_leave_chatlist_promise(filter_id: i32, peers: Vec<PeerId>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized_filter_id = normalize_chatlist_filter_id(filter_id)?;
        let mut core_peers = Vec::with_capacity(peers.len());
        for peer in &peers {
            core_peers.push(to_core_dialog_filter_peer(peer)?);
        }
        let session = runtime_account_session().await?;
        let result = session
            .chatlists_leave_chatlist_simple(normalized_filter_id, core_peers)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn chatlists_delete_exported_invite_promise(filter_id: i32, slug: String) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized_filter_id = normalize_chatlist_filter_id(filter_id)?;
        let normalized_slug = slug.trim().to_string();
        if normalized_slug.is_empty() {
            return Err(to_js_sdk_error("InvalidInput", "slug cannot be empty"));
        }
        let session = runtime_account_session().await?;
        let result = session
            .chatlists_delete_exported_invite_simple(normalized_filter_id, normalized_slug)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn chatlists_edit_exported_invite_promise(
    filter_id: i32,
    slug: String,
    title: Option<String>,
    peers: Vec<PeerId>,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized_filter_id = normalize_chatlist_filter_id(filter_id)?;
        let normalized_slug = slug.trim().to_string();
        if normalized_slug.is_empty() {
            return Err(to_js_sdk_error("InvalidInput", "slug cannot be empty"));
        }
        if title
            .as_deref()
            .is_some_and(|value| value.trim().is_empty())
        {
            return Err(to_js_sdk_error("InvalidInput", "title cannot be empty"));
        }
        let mut core_peers = Vec::with_capacity(peers.len());
        for peer in &peers {
            core_peers.push(to_core_dialog_filter_peer(peer)?);
        }
        let session = runtime_account_session().await?;
        let result = session
            .chatlists_edit_exported_invite_simple(
                normalized_filter_id,
                normalized_slug,
                title,
                core_peers,
            )
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn chatlists_join_chatlist_invite_promise(slug: String, peers: Vec<PeerId>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized_slug = slug.trim().to_string();
        if normalized_slug.is_empty() {
            return Err(to_js_sdk_error("InvalidInput", "slug cannot be empty"));
        }
        let mut core_peers = Vec::with_capacity(peers.len());
        for peer in &peers {
            core_peers.push(to_core_dialog_filter_peer(peer)?);
        }
        let session = runtime_account_session().await?;
        let result = session
            .chatlists_join_chatlist_invite_simple(normalized_slug, core_peers)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn chatlists_join_chatlist_updates_promise(filter_id: i32, peers: Vec<PeerId>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized_filter_id = normalize_chatlist_filter_id(filter_id)?;
        let mut core_peers = Vec::with_capacity(peers.len());
        for peer in &peers {
            core_peers.push(to_core_dialog_filter_peer(peer)?);
        }
        let session = runtime_account_session().await?;
        let result = session
            .chatlists_join_chatlist_updates_simple(normalized_filter_id, core_peers)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn chatlists_hide_chatlist_updates_promise(filter_id: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized_filter_id = normalize_chatlist_filter_id(filter_id)?;
        let session = runtime_account_session().await?;
        let result = session
            .chatlists_hide_chatlist_updates_simple(normalized_filter_id)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn chatlists_get_leave_chatlist_suggestions_count_promise(filter_id: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized_filter_id = normalize_chatlist_filter_id(filter_id)?;
        let session = runtime_account_session().await?;
        let count = session
            .chatlists_get_leave_chatlist_suggestions_count(normalized_filter_id)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn folders_edit_peer_folder_promise(peer: PeerId, folder_id: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if folder_id < 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "folder_id must be non-negative",
            ));
        }
        let core_peer = to_core_dialog_filter_peer(&peer)?;
        let session = runtime_account_session().await?;
        let result = session
            .folders_edit_single_peer_folder(core_peer, folder_id)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn get_peer_saved_dialogs_count_promise(peer: PeerId, limit: i32, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let count = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_saved_dialogs_count(limit, hash)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_saved_dialogs_count(limit, hash)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::User => {
                return Err(to_js_sdk_error(
                    "FeatureNotSupported",
                    "user peer is not supported",
                ))
            }
        };
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_peer_saved_dialogs_by_id_count_promise(peer: PeerId) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        let count = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_saved_dialogs_by_id_count()
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_saved_dialogs_by_id_count()
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::User => {
                return Err(to_js_sdk_error(
                    "FeatureNotSupported",
                    "user peer is not supported",
                ))
            }
        };
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_peer_saved_dialogs_by_id_summary_promise(peer: PeerId) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        let summaries = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_saved_dialogs_by_id_summary()
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_saved_dialogs_by_id_summary()
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::User => {
                return Err(to_js_sdk_error(
                    "FeatureNotSupported",
                    "user peer is not supported",
                ))
            }
        };
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize saved dialogs by id summary: {}", error),
            )
        })
    })
}

fn get_peer_saved_dialogs_summary_promise(peer: PeerId, limit: i32, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let summaries = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_saved_dialogs_summary(limit, hash)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_saved_dialogs_summary(limit, hash)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::User => {
                return Err(to_js_sdk_error(
                    "FeatureNotSupported",
                    "user peer is not supported",
                ))
            }
        };
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize peer saved dialogs summary: {}", error),
            )
        })
    })
}

fn get_saved_dialogs_summary_promise(limit: i32, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_saved_dialogs_summary(limit, hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize saved dialogs summary: {}", error),
            )
        })
    })
}

fn get_saved_dialogs_count_promise(limit: i32, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_saved_dialogs_count(limit, hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_pinned_saved_dialogs_count_promise() -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_pinned_saved_dialogs_count()
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_pinned_saved_dialogs_summary_promise() -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_pinned_saved_dialogs_summary()
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize pinned saved dialogs summary: {}",
                    error
                ),
            )
        })
    })
}

fn toggle_peer_saved_dialog_pin_promise(peer: PeerId, pinned: bool) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let core_peer = to_core_saved_dialog_peer(&peer)?;
        let session = runtime_account_session().await?;
        let result = session
            .messages_toggle_saved_dialog_pin_for_peer_id(core_peer, pinned)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn reorder_pinned_saved_dialogs_promise(order: Vec<PeerId>, force: bool) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let mut core_order = Vec::with_capacity(order.len());
        for peer in &order {
            core_order.push(to_core_saved_dialog_peer(peer)?);
        }
        let session = runtime_account_session().await?;
        let result = session
            .messages_reorder_pinned_saved_dialogs_for_peer_ids(core_order, force)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn search_sticker_sets_count_promise(query: String, exclude_featured: bool, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let q = query.trim().to_string();
        if q.chars().count() > 256 {
            return Err(to_js_sdk_error("InvalidInput", "query is too long"));
        }
        let session = runtime_account_session().await?;
        let count = session
            .messages_search_sticker_sets_count(q, exclude_featured, hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn search_sticker_sets_summary_promise(
    query: String,
    exclude_featured: bool,
    hash: i64,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let q = query.trim().to_string();
        if q.chars().count() > 256 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "query must be at most 256 characters",
            ));
        }
        let account = runtime_account_session().await?;
        let summaries = account
            .messages_search_sticker_sets_summary(q, exclude_featured, hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize sticker set summaries: {}", error),
            )
        })
    })
}

fn clear_recent_stickers_promise(attached: bool) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let result = session
            .messages_clear_recent_stickers_by_attached(attached)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn get_recent_stickers_count_promise(attached: bool, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_recent_stickers_count(attached, hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_recent_stickers_summary_promise(attached: bool, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_recent_stickers_summary(attached, hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize recent sticker summaries: {}", error),
            )
        })
    })
}

fn get_all_stickers_count_promise(hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_all_stickers_count(hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_all_stickers_summary_promise(hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_all_stickers_summary(hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize all sticker summaries: {}", error),
            )
        })
    })
}

fn get_sticker_set_documents_count_promise(short_name: String, hash: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized = short_name.trim().to_string();
        if normalized.is_empty() || normalized.chars().count() > 256 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "short_name must be non-empty and at most 256 chars",
            ));
        }
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_sticker_set_documents_count_by_short_name(normalized, hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_sticker_set_documents_summary_promise(short_name: String, hash: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized = short_name.trim().to_string();
        if normalized.is_empty() || normalized.chars().count() > 256 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "short_name must be non-empty and at most 256 chars",
            ));
        }
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_sticker_set_documents_summary_by_short_name(normalized, hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize sticker set document summaries: {}",
                    error
                ),
            )
        })
    })
}

fn get_saved_gifs_count_promise(hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_saved_gifs_count(hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_saved_gifs_summary_promise(hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_saved_gifs_summary(hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize saved gif summaries: {}", error),
            )
        })
    })
}

fn get_faved_stickers_count_promise(hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_faved_stickers_count(hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_faved_stickers_summary_promise(hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_faved_stickers_summary(hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize faved sticker summaries: {}", error),
            )
        })
    })
}

fn save_recent_sticker_promise(
    attached: bool,
    document_id: i64,
    document_access_hash: i64,
    unsave: bool,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if document_id <= 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "document_id must be positive",
            ));
        }
        let session = runtime_account_session().await?;
        let result = session
            .messages_save_recent_sticker_by_document(
                attached,
                document_id,
                document_access_hash,
                unsave,
            )
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn get_attached_stickers_count_promise(document_id: i64, document_access_hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if document_id <= 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "document_id must be positive",
            ));
        }
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_attached_stickers_count_by_document(document_id, document_access_hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_attached_stickers_summary_promise(document_id: i64, document_access_hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if document_id <= 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "document_id must be positive",
            ));
        }
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_attached_stickers_summary_by_document(document_id, document_access_hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize attached sticker summaries: {}", error),
            )
        })
    })
}

fn get_featured_stickers_count_promise(hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_featured_stickers_count(hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_featured_stickers_summary_promise(hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_featured_stickers_summary(hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize featured sticker summaries: {}", error),
            )
        })
    })
}

fn get_old_featured_stickers_count_promise(offset: i32, limit: i32, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if offset < 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "offset must be non-negative",
            ));
        }
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_old_featured_stickers_count(offset, limit, hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_old_featured_stickers_summary_promise(offset: i32, limit: i32, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if offset < 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "offset must be non-negative",
            ));
        }
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_old_featured_stickers_summary(offset, limit, hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize old featured sticker summaries: {}",
                    error
                ),
            )
        })
    })
}

fn get_archived_stickers_count_promise(
    masks: bool,
    emojis: bool,
    offset_id: i64,
    limit: i32,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_archived_stickers_count(masks, emojis, offset_id, limit)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_archived_stickers_summary_promise(
    masks: bool,
    emojis: bool,
    offset_id: i64,
    limit: i32,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_archived_stickers_summary(masks, emojis, offset_id, limit)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize archived sticker summaries: {}", error),
            )
        })
    })
}

fn read_featured_stickers_promise(sticker_set_ids: Vec<i64>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if sticker_set_ids.is_empty() {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "sticker_set_ids must not be empty",
            ));
        }
        if sticker_set_ids.iter().any(|value| *value <= 0) {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "sticker_set_ids must contain positive integers",
            ));
        }
        let session = runtime_account_session().await?;
        let result = session
            .messages_read_featured_stickers_by_ids(sticker_set_ids)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn get_mask_stickers_count_promise(hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_mask_stickers_count(hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_mask_stickers_summary_promise(hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_mask_stickers_summary(hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize mask sticker summaries: {}", error),
            )
        })
    })
}

fn get_emoji_stickers_count_promise(hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_emoji_stickers_count(hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_emoji_stickers_summary_promise(hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_emoji_stickers_summary(hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize emoji sticker summaries: {}", error),
            )
        })
    })
}

fn get_featured_emoji_stickers_count_promise(hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_featured_emoji_stickers_count(hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_featured_emoji_stickers_summary_promise(hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_featured_emoji_stickers_summary(hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize featured emoji sticker summaries: {}",
                    error
                ),
            )
        })
    })
}

fn get_custom_emoji_documents_count_promise(document_ids: Vec<i64>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if document_ids.iter().any(|value| *value <= 0) {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "document_ids must contain positive integers",
            ));
        }
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_custom_emoji_documents_count(document_ids)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_custom_emoji_documents_summary_promise(document_ids: Vec<i64>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if document_ids.iter().any(|value| *value <= 0) {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "document_ids must contain positive integers",
            ));
        }
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_custom_emoji_documents_summary(document_ids)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize custom emoji document summaries: {}",
                    error
                ),
            )
        })
    })
}

fn get_emoji_groups_count_promise(hash: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_emoji_groups_count(hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_emoji_groups_summary_promise(hash: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_emoji_groups_summary(hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize emoji group summaries: {}", error),
            )
        })
    })
}

fn get_emoji_status_groups_count_promise(hash: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_emoji_status_groups_count(hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_emoji_status_groups_summary_promise(hash: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_emoji_status_groups_summary(hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize emoji status group summaries: {}",
                    error
                ),
            )
        })
    })
}

fn get_top_reactions_count_promise(limit: i32, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_top_reactions_count(limit, hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_top_reactions_summary_promise(limit: i32, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_top_reactions_summary(limit, hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize top reactions summaries: {}", error),
            )
        })
    })
}

fn get_recent_reactions_count_promise(limit: i32, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_recent_reactions_count(limit, hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_recent_reactions_summary_promise(limit: i32, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_recent_reactions_summary(limit, hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize recent reactions summaries: {}", error),
            )
        })
    })
}

fn get_default_tag_reactions_count_promise(hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_default_tag_reactions_count(hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_default_tag_reactions_summary_promise(hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_default_tag_reactions_summary(hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize default tag reactions summaries: {}",
                    error
                ),
            )
        })
    })
}

fn get_emoji_profile_photo_groups_count_promise(hash: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_emoji_profile_photo_groups_count(hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_emoji_profile_photo_groups_summary_promise(hash: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_emoji_profile_photo_groups_summary(hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize emoji profile photo group summaries: {}",
                    error
                ),
            )
        })
    })
}

fn search_custom_emoji_count_promise(emoticon: String, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if emoticon.trim().is_empty() {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "emoticon must not be empty",
            ));
        }
        let session = runtime_account_session().await?;
        let count = session
            .messages_search_custom_emoji_count(emoticon, hash)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn search_custom_emoji_summary_promise(emoticon: String, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if emoticon.trim().is_empty() {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "emoticon must not be empty",
            ));
        }
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_search_custom_emoji_summary(emoticon, hash)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize custom emoji search summaries: {}",
                    error
                ),
            )
        })
    })
}

fn clear_all_drafts_promise() -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let result = session
            .messages_clear_all_drafts_now()
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn clear_recent_reactions_promise() -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let result = session
            .messages_clear_recent_reactions_now()
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn messages_request_encryption_promise(user_id: i64, random_id: i64, g_a: Vec<u8>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if user_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "user_id must be positive"));
        }
        if random_id == 0 {
            return Err(to_js_sdk_error("InvalidInput", "random_id cannot be zero"));
        }
        let random_id = i32::try_from(random_id).map_err(|_| {
            to_js_sdk_error(
                "InvalidInput",
                "random_id must be within int32 range for messages.requestEncryption",
            )
        })?;
        if g_a.is_empty() {
            return Err(to_js_sdk_error("InvalidInput", "g_a cannot be empty"));
        }
        let session = runtime_account_session().await?;
        let request = im_protocol::protocol::MessagesRequestEncryptionRequest {
            user_id: Some(im_protocol::protocol::InputUser {
                kind: Some(im_protocol::protocol::input_user::Kind::InputUser(
                    im_protocol::protocol::InputUserCtor {
                        user_id,
                        access_hash: 0,
                        app_id: None,
                    },
                )),
            }),
            random_id,
            g_a,
        };
        let response = session
            .messages_request_encryption(request)
            .await
            .map_err(map_core_error)?;
        let chat = response.result.as_ref().ok_or_else(|| {
            to_js_sdk_error(
                "CoreError",
                "messages.requestEncryption returned empty result",
            )
        })?;
        let (chat_id, access_hash) = match chat.kind.as_ref() {
            Some(im_protocol::protocol::encrypted_chat::Kind::EncryptedChatRequested(inner)) => {
                (inner.id, inner.access_hash)
            }
            Some(im_protocol::protocol::encrypted_chat::Kind::EncryptedChat(inner)) => {
                (inner.id, inner.access_hash)
            }
            _ => {
                return Err(to_js_sdk_error(
                    "CoreError",
                    "messages.requestEncryption returned unsupported encrypted chat kind",
                ))
            }
        };
        to_js_json_value(&serde_json::json!({
            "chat_id": chat_id,
            "access_hash": access_hash,
        }))
        .map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize requestEncryption result: {}", error),
            )
        })
    })
}

fn messages_accept_encryption_promise(
    chat_id: i32,
    access_hash: i64,
    g_b: Vec<u8>,
    key_fingerprint: i64,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if chat_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "chat_id must be positive"));
        }
        if g_b.is_empty() {
            return Err(to_js_sdk_error("InvalidInput", "g_b cannot be empty"));
        }
        if key_fingerprint == 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "key_fingerprint cannot be zero",
            ));
        }
        let session = runtime_account_session().await?;
        let request = im_protocol::protocol::MessagesAcceptEncryptionRequest {
            peer: Some(im_protocol::protocol::InputEncryptedChat {
                kind: Some(
                    im_protocol::protocol::input_encrypted_chat::Kind::InputEncryptedChat(
                        im_protocol::protocol::InputEncryptedChatCtor {
                            chat_id,
                            access_hash,
                        },
                    ),
                ),
            }),
            g_b,
            key_fingerprint,
        };
        let response = session
            .messages_accept_encryption(request)
            .await
            .map_err(map_core_error)?;
        let chat = response.result.as_ref().ok_or_else(|| {
            to_js_sdk_error(
                "CoreError",
                "messages.acceptEncryption returned empty result",
            )
        })?;
        let (result_chat_id, result_access_hash) = match chat.kind.as_ref() {
            Some(im_protocol::protocol::encrypted_chat::Kind::EncryptedChat(inner)) => {
                (inner.id, inner.access_hash)
            }
            Some(im_protocol::protocol::encrypted_chat::Kind::EncryptedChatRequested(inner)) => {
                (inner.id, inner.access_hash)
            }
            _ => {
                return Err(to_js_sdk_error(
                    "CoreError",
                    "messages.acceptEncryption returned unsupported encrypted chat kind",
                ))
            }
        };
        to_js_json_value(&serde_json::json!({
            "chat_id": result_chat_id,
            "access_hash": result_access_hash,
        }))
        .map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize acceptEncryption result: {}", error),
            )
        })
    })
}

fn messages_discard_encryption_promise(chat_id: i32, delete_history: bool) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if chat_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "chat_id must be positive"));
        }
        let session = runtime_account_session().await?;
        let response = session
            .messages_discard_encryption(im_protocol::protocol::MessagesDiscardEncryptionRequest {
                chat_id,
                delete_history: Some(delete_history),
            })
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(response.result))
    })
}

fn messages_set_encrypted_typing_promise(
    chat_id: i32,
    access_hash: i64,
    is_typing: bool,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if chat_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "chat_id must be positive"));
        }
        let session = runtime_account_session().await?;
        let response = session
            .messages_set_encrypted_typing(
                im_protocol::protocol::MessagesSetEncryptedTypingRequest {
                    peer: Some(im_protocol::protocol::InputEncryptedChat {
                        kind: Some(
                            im_protocol::protocol::input_encrypted_chat::Kind::InputEncryptedChat(
                                im_protocol::protocol::InputEncryptedChatCtor {
                                    chat_id,
                                    access_hash,
                                },
                            ),
                        ),
                    }),
                    typing: is_typing,
                },
            )
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(response.result))
    })
}

fn messages_read_encrypted_history_promise(
    chat_id: i32,
    access_hash: i64,
    max_date: i32,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if chat_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "chat_id must be positive"));
        }
        if max_date < 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "max_date cannot be negative",
            ));
        }
        let session = runtime_account_session().await?;
        let response = session
            .messages_read_encrypted_history(
                im_protocol::protocol::MessagesReadEncryptedHistoryRequest {
                    peer: Some(im_protocol::protocol::InputEncryptedChat {
                        kind: Some(
                            im_protocol::protocol::input_encrypted_chat::Kind::InputEncryptedChat(
                                im_protocol::protocol::InputEncryptedChatCtor {
                                    chat_id,
                                    access_hash,
                                },
                            ),
                        ),
                    }),
                    max_date,
                },
            )
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(response.result))
    })
}

fn messages_send_encrypted_promise(
    chat_id: i32,
    access_hash: i64,
    random_id: i64,
    data: Vec<u8>,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if chat_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "chat_id must be positive"));
        }
        if random_id == 0 {
            return Err(to_js_sdk_error("InvalidInput", "random_id cannot be zero"));
        }
        if data.is_empty() {
            return Err(to_js_sdk_error("InvalidInput", "data cannot be empty"));
        }
        let session = runtime_account_session().await?;
        let response = session
            .messages_send_encrypted(im_protocol::protocol::MessagesSendEncryptedRequest {
                silent: None,
                peer: Some(im_protocol::protocol::InputEncryptedChat {
                    kind: Some(
                        im_protocol::protocol::input_encrypted_chat::Kind::InputEncryptedChat(
                            im_protocol::protocol::InputEncryptedChatCtor {
                                chat_id,
                                access_hash,
                            },
                        ),
                    ),
                }),
                random_id,
                data,
            })
            .await
            .map_err(map_core_error)?;
        let date = response
            .result
            .as_ref()
            .and_then(|value| value.kind.as_ref())
            .map(|kind| match kind {
                im_protocol::protocol::messages_sent_encrypted_message::Kind::MessagesSentEncryptedMessage(inner) => {
                    i64::from(inner.date)
                }
                im_protocol::protocol::messages_sent_encrypted_message::Kind::MessagesSentEncryptedFile(inner) => {
                    i64::from(inner.date)
                }
            })
            .unwrap_or_default();
        Ok(JsValue::from_str(&date.to_string()))
    })
}

fn messages_send_encrypted_file_promise(
    chat_id: i32,
    access_hash: i64,
    random_id: i64,
    data: Vec<u8>,
    file_id: String,
    key_fingerprint: i32,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if chat_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "chat_id must be positive"));
        }
        if random_id == 0 {
            return Err(to_js_sdk_error("InvalidInput", "random_id cannot be zero"));
        }
        if data.is_empty() {
            return Err(to_js_sdk_error("InvalidInput", "data cannot be empty"));
        }
        let normalized_file_id = file_id.trim().to_string();
        if normalized_file_id.is_empty() {
            return Err(to_js_sdk_error("InvalidInput", "file_id is required"));
        }
        let session = runtime_account_session().await?;
        let response = session
            .messages_send_encrypted_file(im_protocol::protocol::MessagesSendEncryptedFileRequest {
                silent: None,
                peer: Some(im_protocol::protocol::InputEncryptedChat {
                    kind: Some(
                        im_protocol::protocol::input_encrypted_chat::Kind::InputEncryptedChat(
                            im_protocol::protocol::InputEncryptedChatCtor {
                                chat_id,
                                access_hash,
                            },
                        ),
                    ),
                }),
                random_id,
                data,
                file: Some(im_protocol::protocol::InputEncryptedFile {
                    kind: Some(
                        im_protocol::protocol::input_encrypted_file::Kind::InputEncryptedFileUploaded(
                            im_protocol::protocol::InputEncryptedFileUploadedCtor {
                                id: normalized_file_id,
                                parts: 1,
                                md5_checksum: String::new(),
                                key_fingerprint,
                            },
                        ),
                    ),
                }),
            })
            .await
            .map_err(map_core_error)?;
        let date = response
            .result
            .as_ref()
            .and_then(|value| value.kind.as_ref())
            .map(|kind| match kind {
                im_protocol::protocol::messages_sent_encrypted_message::Kind::MessagesSentEncryptedMessage(inner) => {
                    i64::from(inner.date)
                }
                im_protocol::protocol::messages_sent_encrypted_message::Kind::MessagesSentEncryptedFile(inner) => {
                    i64::from(inner.date)
                }
            })
            .unwrap_or_default();
        Ok(JsValue::from_str(&date.to_string()))
    })
}

fn messages_send_encrypted_service_promise(
    chat_id: i32,
    access_hash: i64,
    random_id: i64,
    data: Vec<u8>,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if chat_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "chat_id must be positive"));
        }
        if random_id == 0 {
            return Err(to_js_sdk_error("InvalidInput", "random_id cannot be zero"));
        }
        if data.is_empty() {
            return Err(to_js_sdk_error("InvalidInput", "data cannot be empty"));
        }
        let session = runtime_account_session().await?;
        let response = session
            .messages_send_encrypted_service(
                im_protocol::protocol::MessagesSendEncryptedServiceRequest {
                    peer: Some(im_protocol::protocol::InputEncryptedChat {
                        kind: Some(
                            im_protocol::protocol::input_encrypted_chat::Kind::InputEncryptedChat(
                                im_protocol::protocol::InputEncryptedChatCtor {
                                    chat_id,
                                    access_hash,
                                },
                            ),
                        ),
                    }),
                    random_id,
                    data,
                },
            )
            .await
            .map_err(map_core_error)?;
        let date = response
            .result
            .as_ref()
            .and_then(|value| value.kind.as_ref())
            .map(|kind| match kind {
                im_protocol::protocol::messages_sent_encrypted_message::Kind::MessagesSentEncryptedMessage(inner) => {
                    i64::from(inner.date)
                }
                im_protocol::protocol::messages_sent_encrypted_message::Kind::MessagesSentEncryptedFile(inner) => {
                    i64::from(inner.date)
                }
            })
            .unwrap_or_default();
        Ok(JsValue::from_str(&date.to_string()))
    })
}

fn upload_encrypted_file_promise(
    encrypted_chat_id: i32,
    encrypted_chat_access_hash: i64,
    backend_file_id: String,
    key_fingerprint: i32,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if encrypted_chat_id <= 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "encrypted_chat_id must be positive",
            ));
        }
        let normalized_backend_file_id = backend_file_id.trim().to_string();
        if normalized_backend_file_id.is_empty() {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "backend_file_id is required",
            ));
        }
        let session = runtime_account_session().await?;
        let encrypted_file_id = session
            .messages_upload_encrypted_file_by_ids(
                encrypted_chat_id,
                encrypted_chat_access_hash,
                normalized_backend_file_id,
                key_fingerprint,
            )
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_str(&encrypted_file_id.to_string()))
    })
}

fn read_peer_discussion_promise(peer: PeerId, msg_id: i64, read_max_id: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if msg_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "msg_id must be positive"));
        }
        if read_max_id <= 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "read_max_id must be positive",
            ));
        }
        let result = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .read_discussion(msg_id, read_max_id)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .read_discussion(msg_id, read_max_id)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::User => {
                return Err(to_js_sdk_error(
                    "FeatureNotSupported",
                    "user peer is not supported",
                ))
            }
        };
        Ok(JsValue::from_bool(result))
    })
}

fn contacts_get_statuses_promise() -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let response = session
            .contacts_get_statuses()
            .await
            .map_err(map_core_error)?;
        let payload = ContactsStatusesPayload {
            result: response
                .result
                .into_iter()
                .filter_map(|item| match item.kind {
                    Some(contact_status::Kind::ContactStatus(inner)) => {
                        Some(ContactStatusSummary {
                            user_id: to_js_safe_positive_user_id(inner.user_id)?,
                            status: match inner.status.and_then(|value| value.kind) {
                                Some(user_status::Kind::UserStatusOnline(_)) => {
                                    "online".to_string()
                                }
                                Some(user_status::Kind::UserStatusOffline(_)) => {
                                    "offline".to_string()
                                }
                                Some(user_status::Kind::UserStatusRecently(_)) => {
                                    "recently".to_string()
                                }
                                Some(user_status::Kind::UserStatusLastWeek(_)) => {
                                    "last_week".to_string()
                                }
                                Some(user_status::Kind::UserStatusLastMonth(_)) => {
                                    "last_month".to_string()
                                }
                                Some(user_status::Kind::UserStatusEmpty(_)) => "empty".to_string(),
                                None => "unknown".to_string(),
                            },
                        })
                    }
                    _ => None,
                })
                .collect(),
        };
        log_contacts_search_step("contacts.search: serialize");
        to_js_value(&payload).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize contacts statuses: {}", error),
            )
        })
    })
}

fn contacts_get_contacts_promise(hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let response = session
            .contacts_get_contacts(ContactsGetContactsRequest { hash })
            .await
            .map_err(map_core_error)?;
        let mut payload = ContactsListPayload {
            contacts: Vec::new(),
            not_modified: true,
            saved_count: 0,
            user_ids: Vec::new(),
        };
        if let Some(result) = response.result {
            match result.kind {
                Some(contacts_contacts::Kind::ContactsContacts(inner)) => {
                    payload.not_modified = false;
                    payload.saved_count = inner.saved_count;
                    payload.contacts = inner
                        .contacts
                        .into_iter()
                        .filter_map(|item| match item.kind {
                            Some(contact::Kind::Contact(entry)) => Some(ContactListEntry {
                                mutual: entry.mutual,
                                user_id: to_js_safe_positive_user_id(entry.user_id)?,
                            }),
                            _ => None,
                        })
                        .collect();
                    payload.user_ids = inner
                        .users
                        .iter()
                        .filter_map(extract_user_id_from_user)
                        .collect();
                }
                Some(contacts_contacts::Kind::ContactsContactsNotModified(_)) | None => {}
            }
        }
        log_contacts_search_step("contacts.search: serialize");
        to_js_value(&payload).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize contacts list: {}", error),
            )
        })
    })
}

fn contacts_search_promise(instance: Arc<Mutex<Option<ProtocolRuntimeState>>>, q: String, limit: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        init_panic_hook();
        log_contacts_search_step("contacts.search: start");
        let result = AssertUnwindSafe(async move {
            let normalized = q.trim().to_string();
            if normalized.is_empty() {
                return Err(to_js_sdk_error("InvalidInput", "q must not be empty"));
            }
            if limit <= 0 {
                return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
            }

            let state = instance;
            let (runtime, protocol_user_id) = {
                let guard = state.lock().await;
                let runtime_state = guard.as_ref().ok_or_else(|| {
                    to_js_sdk_error(
                        "NotReady",
                        "protocol runtime not configured; call configure_protocol_runtime first",
                    )
                })?;
                (runtime_state.runtime.clone(), runtime_state.protocol_user_id)
            };
            log_contacts_search_step("contacts.search: runtime ready");

            let session = AccountSession::from_runtime(protocol_user_id, &runtime);
            log_contacts_search_step("contacts.search: before rpc");
            let response = session
                .contacts_search(ContactsSearchRequest {
                    q: normalized,
                    limit,
                })
                .await
                .map_err(map_core_error)?;

            let mut payload = ContactsSearchPayload {
                users: Vec::new(),
                results: Vec::new(),
                my_results: Vec::new(),
            };
            if let Some(result) = response.result {
                if let Some(contacts_found::Kind::ContactsFound(inner)) = result.kind {
                    let raw_users_len = inner.users.len();
                    let raw_results_len = inner.results.len();
                    let raw_my_results_len = inner.my_results.len();
                    let raw_user_ids: Vec<i64> = inner
                        .users
                        .iter()
                        .filter_map(extract_raw_user_id_from_user)
                        .collect();
                    let raw_result_ids: Vec<i64> = inner
                        .results
                        .iter()
                        .filter_map(extract_raw_user_id_from_peer)
                        .collect();
                    let raw_my_result_ids: Vec<i64> = inner
                        .my_results
                        .iter()
                        .filter_map(extract_raw_user_id_from_peer)
                        .collect();
                    log_contacts_search_step(&format!(
                        "contacts.search: raw ids users_raw={} users_parsed={} results_raw={} results_parsed={} my_results_raw={} my_results_parsed={} sample_users={:?} sample_results={:?} sample_my_results={:?}",
                        raw_users_len,
                        raw_user_ids.len(),
                        raw_results_len,
                        raw_result_ids.len(),
                        raw_my_results_len,
                        raw_my_result_ids.len(),
                        sample_user_ids(&raw_user_ids, 5),
                        sample_user_ids(&raw_result_ids, 5),
                        sample_user_ids(&raw_my_result_ids, 5),
                    ));
                    payload.users = inner
                        .users
                        .iter()
                        .filter_map(build_contacts_search_user_entry)
                        .collect();
                    payload.results = inner
                        .results
                        .iter()
                        .filter_map(extract_raw_user_id_from_peer)
                        .filter_map(to_positive_user_id)
                        .collect();
                    payload.my_results = inner
                        .my_results
                        .iter()
                        .filter_map(extract_raw_user_id_from_peer)
                        .filter_map(to_positive_user_id)
                        .collect();
                    let dropped_users = raw_users_len.saturating_sub(payload.users.len());
                    let dropped_results = raw_results_len.saturating_sub(payload.results.len());
                    let dropped_my_results =
                        raw_my_results_len.saturating_sub(payload.my_results.len());
                    let unsafe_raw_users = count_js_unsafe_positive_user_ids(&raw_user_ids);
                    let unsafe_raw_results = count_js_unsafe_positive_user_ids(&raw_result_ids);
                    let unsafe_raw_my_results =
                        count_js_unsafe_positive_user_ids(&raw_my_result_ids);
                    if unsafe_raw_users > 0 || unsafe_raw_results > 0 || unsafe_raw_my_results > 0
                    {
                        log_contacts_search_warn(&format!(
                            "contacts.search: detected js-unsafe ids users={} results={} my_results={} serialized_as_bigint=true sample_users={:?} sample_results={:?} sample_my_results={:?}",
                            unsafe_raw_users,
                            unsafe_raw_results,
                            unsafe_raw_my_results,
                            sample_user_ids(&raw_user_ids, 5),
                            sample_user_ids(&payload.results, 5),
                            sample_user_ids(&payload.my_results, 5),
                        ));
                    }
                    log_contacts_search_step(&format!(
                        "contacts.search: filtered ids users={} results={} my_results={} dropped_users={} dropped_results={} dropped_my_results={}",
                        payload.users.len(),
                        payload.results.len(),
                        payload.my_results.len(),
                        dropped_users,
                        dropped_results,
                        dropped_my_results
                    ));
                }
            }

            log_contacts_search_step("contacts.search: serialize");
            // Keep nullable directory fields explicit while preserving the legacy BigInt ID contract.
            payload.serialize(&serde_wasm_bindgen::Serializer::json_compatible()
                .serialize_large_number_types_as_bigints(true)).map_err(|error| {
                to_js_sdk_error(
                    "SerializationError",
                    format!("failed to serialize contacts search response: {}", error),
                )
            })
        })
        .catch_unwind()
        .await;

        match result {
            Ok(inner) => inner,
            Err(payload) => {
                let message = if let Some(msg) = payload.downcast_ref::<&str>() {
                    (*msg).to_string()
                } else if let Some(msg) = payload.downcast_ref::<String>() {
                    msg.clone()
                } else {
                    "unknown panic payload".to_string()
                };
                Err(to_js_sdk_error("Panic", message))
            }
        }
    })
}
fn contacts_import_contacts_promise(user_ids: Vec<i64>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized_user_ids = normalize_positive_unique_user_ids(user_ids, "user_ids")?;
        let request = ContactsImportContactsRequest {
            contacts: normalized_user_ids
                .into_iter()
                .map(|user_id| InputContact {
                    kind: Some(input_contact::Kind::InputPhoneContact(
                        InputPhoneContactCtor {
                            client_id: user_id,
                            phone: format!("uid-{}", user_id),
                            first_name: "User".to_string(),
                            last_name: user_id.to_string(),
                            note: None,
                        },
                    )),
                })
                .collect(),
        };
        let session = runtime_account_session().await?;
        let response = session
            .contacts_import_contacts(request)
            .await
            .map_err(map_core_error)?;
        let mut payload = ImportContactsPayload {
            imported_user_ids: Vec::new(),
            retry_contacts: Vec::new(),
            user_ids: Vec::new(),
        };
        if let Some(result) = response.result {
            if let Some(contacts_imported_contacts::Kind::ContactsImportedContacts(inner)) =
                result.kind
            {
                payload.imported_user_ids = inner
                    .imported
                    .into_iter()
                    .filter_map(|item| match item.kind {
                        Some(imported_contact::Kind::ImportedContact(entry)) => {
                            to_js_safe_positive_user_id(entry.user_id)
                        }
                        _ => None,
                    })
                    .collect();
                payload.retry_contacts = inner
                    .retry_contacts
                    .into_iter()
                    .filter_map(to_js_safe_positive_user_id)
                    .collect();
                payload.user_ids = inner
                    .users
                    .iter()
                    .filter_map(extract_user_id_from_user)
                    .collect();
            }
        }
        log_contacts_search_step("contacts.search: serialize");
        to_js_value(&payload).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize import contacts response: {}", error),
            )
        })
    })
}

fn contacts_delete_contacts_promise(user_ids: Vec<i64>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized_user_ids = normalize_positive_unique_user_ids(user_ids, "user_ids")?;
        let request = ContactsDeleteContactsRequest {
            id: normalized_user_ids
                .into_iter()
                .map(|user_id| InputUser {
                    kind: Some(input_user::Kind::InputUser(InputUserCtor {
                        user_id,
                        access_hash: 0,
                        app_id: None,
                    })),
                })
                .collect(),
        };
        let session = runtime_account_session().await?;
        let response = session
            .contacts_delete_contacts(request)
            .await
            .map_err(map_core_error)?;
        let _ = response;
        let payload = DeleteContactsPayload { success: true };
        log_contacts_search_step("contacts.search: serialize");
        to_js_value(&payload).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize delete contacts response: {}", error),
            )
        })
    })
}

fn contacts_block_promise(peer: PeerId, my_stories_from: bool) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (user_id, access_hash) = require_user_peer(&peer, "peer")?;
        let request = ContactsBlockRequest {
            my_stories_from: Some(my_stories_from),
            id: Some(InputPeer {
                kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                    user_id,
                    access_hash,
                    app_id: None,
                })),
            }),
        };
        let session = runtime_account_session().await?;
        let response = session
            .contacts_block(request)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(response.result))
    })
}

fn contacts_unblock_promise(peer: PeerId) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (user_id, access_hash) = require_user_peer(&peer, "peer")?;
        let request = ContactsUnblockRequest {
            my_stories_from: None,
            id: Some(InputPeer {
                kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                    user_id,
                    access_hash,
                    app_id: None,
                })),
            }),
        };
        let session = runtime_account_session().await?;
        let response = session
            .contacts_unblock(request)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(response.result))
    })
}

fn contacts_get_blocked_promise(offset: i32, limit: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if offset < 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "offset must be non-negative",
            ));
        }
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let session = runtime_account_session().await?;
        let response = session
            .contacts_get_blocked(ContactsGetBlockedRequest {
                my_stories_from: None,
                offset,
                limit,
            })
            .await
            .map_err(map_core_error)?;
        let mut payload = BlockedContactsPayload {
            count: 0,
            user_ids: Vec::new(),
        };
        if let Some(result) = response.result {
            match result.kind {
                Some(contacts_blocked::Kind::ContactsBlocked(inner)) => {
                    payload.count = i32::try_from(inner.blocked.len()).unwrap_or(i32::MAX);
                    payload.user_ids = inner
                        .blocked
                        .into_iter()
                        .filter_map(|item| match item.kind {
                            Some(peer_blocked::Kind::PeerBlocked(entry)) => {
                                entry.peer_id.as_ref().and_then(extract_user_id_from_peer)
                            }
                            _ => None,
                        })
                        .collect();
                }
                Some(contacts_blocked::Kind::ContactsBlockedSlice(inner)) => {
                    payload.count = inner.count;
                    payload.user_ids = inner
                        .blocked
                        .into_iter()
                        .filter_map(|item| match item.kind {
                            Some(peer_blocked::Kind::PeerBlocked(entry)) => {
                                entry.peer_id.as_ref().and_then(extract_user_id_from_peer)
                            }
                            _ => None,
                        })
                        .collect();
                }
                None => {}
            }
        }
        log_contacts_search_step("contacts.search: serialize");
        to_js_value(&payload).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize blocked contacts response: {}", error),
            )
        })
    })
}

fn users_get_full_user_promise(peer: PeerId) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (user_id, access_hash) = require_user_peer(&peer, "peer")?;
        let request = UsersGetFullUserRequest {
            id: Some(InputUser {
                kind: Some(input_user::Kind::InputUser(InputUserCtor {
                    user_id,
                    access_hash,
                    app_id: None,
                })),
            }),
        };
        let session = runtime_account_session().await?;
        let response = session
            .users_get_full_user(request)
            .await
            .map_err(map_core_error)?;
        let mut payload = FullUserPayload {
            about: None,
            blocked: false,
            common_chats_count: 0,
            user_id: 0,
            user_ids: Vec::new(),
        };
        if let Some(result) = response.result {
            if let Some(users_user_full::Kind::UsersUserFull(inner)) = result.kind {
                payload.user_ids = inner
                    .users
                    .iter()
                    .filter_map(extract_user_id_from_user)
                    .collect();
                if let Some(full_user_value) = inner.full_user {
                    if let Some(user_full::Kind::UserFull(full_user_entry)) = full_user_value.kind {
                        payload.about = full_user_entry.about;
                        payload.blocked = full_user_entry.blocked.unwrap_or(false);
                        payload.common_chats_count = full_user_entry.common_chats_count;
                        payload.user_id =
                            to_js_safe_positive_user_id(full_user_entry.id).unwrap_or(0);
                    }
                }
            }
        }
        log_contacts_search_step("contacts.search: serialize");
        to_js_value(&payload).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize users.getFullUser response: {}", error),
            )
        })
    })
}

fn map_slow_mode(seconds: i32) -> Result<SlowMode, JsValue> {
    match seconds {
        0 | 10 | 30 | 60 | 300 | 900 | 3600 => Ok(SlowMode::from_seconds(seconds)),
        _ => Err(to_js_sdk_error(
            "InvalidInput",
            "seconds must be one of 0/10/30/60/300/900/3600",
        )),
    }
}

fn join_channel_peer_promise(peer: PeerId) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (channel_id, channel_access_hash) = require_channel_peer(&peer, "peer")?;
        let mut session = runtime_channel_session(channel_id, channel_access_hash, true).await?;
        session.join().await.map_err(map_core_error)?;
        Ok(JsValue::UNDEFINED)
    })
}

fn leave_channel_peer_promise(peer: PeerId) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (channel_id, channel_access_hash) = require_channel_peer(&peer, "peer")?;
        let mut session = runtime_channel_session(channel_id, channel_access_hash, true).await?;
        session.leave().await.map_err(map_core_error)?;
        Ok(JsValue::UNDEFINED)
    })
}

fn toggle_channel_join_request_promise(peer: PeerId, enabled: bool) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (channel_id, channel_access_hash) = require_channel_peer(&peer, "peer")?;
        let session = runtime_channel_session(channel_id, channel_access_hash, true).await?;
        session
            .toggle_join_request(enabled)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::UNDEFINED)
    })
}

fn get_channel_participants_summary_promise(
    peer: PeerId,
    limit: i32,
    offset: i32,
    hash: i64,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (channel_id, channel_access_hash) = require_channel_peer(&peer, "peer")?;
        let session = runtime_account_session().await?;
        let summary = session
            .channels_get_participants_summary_for_channel(
                channel_id,
                channel_access_hash,
                offset,
                limit,
                hash,
            )
            .await
            .map_err(map_core_error)?;
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize channel participants summary: {}",
                    error
                ),
            )
        })
    })
}

fn get_channel_participant_summary_promise(peer: PeerId, participant_user_id: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (channel_id, channel_access_hash) = require_channel_peer(&peer, "peer")?;
        if participant_user_id <= 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "participant_user_id must be positive",
            ));
        }
        let session = runtime_account_session().await?;
        let summary = session
            .channels_get_participant_summary_for_channel(
                channel_id,
                channel_access_hash,
                participant_user_id,
            )
            .await
            .map_err(map_core_error)?;
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize channel participant summary: {}", error),
            )
        })
    })
}

fn get_channel_participant_promise(peer: PeerId, participant_user_id: i64) -> Promise {
    // Backward-compatible alias for channels.getParticipant.
    get_channel_participant_summary_promise(peer, participant_user_id)
}

fn set_channel_stickers_promise(peer: PeerId, short_name: Option<String>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (channel_id, channel_access_hash) = require_channel_peer(&peer, "peer")?;
        let normalized_short_name = short_name
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let stickerset =
            normalized_short_name.map(|value| im_protocol::protocol::InputStickerSet {
                kind: Some(
                    im_protocol::protocol::input_sticker_set::Kind::InputStickerSetShortName(
                        im_protocol::protocol::InputStickerSetShortNameCtor { short_name: value },
                    ),
                ),
            });
        let session = runtime_channel_session(channel_id, channel_access_hash, true).await?;
        session
            .set_stickers(stickerset)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::UNDEFINED)
    })
}

fn report_channel_spam_promise(
    channel_id: i64,
    channel_access_hash: i64,
    target_user_id: i64,
    message_ids: Vec<i64>,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if target_user_id <= 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "target_user_id must be positive",
            ));
        }
        if message_ids.is_empty() {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "message_ids must not be empty",
            ));
        }
        if message_ids.iter().any(|value| *value <= 0) {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "message_ids must contain positive integers",
            ));
        }
        let session = runtime_channel_session(channel_id, channel_access_hash, true).await?;
        session
            .report_spam(target_user_id, message_ids.as_slice())
            .await
            .map_err(crate::error::sdk_error_to_js_value)?;
        Ok(JsValue::UNDEFINED)
    })
}

fn report_channel_antispam_false_positive_promise(
    channel_id: i64,
    channel_access_hash: i64,
    msg_id: i64,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if msg_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "msg_id must be positive"));
        }
        let session = runtime_channel_session(channel_id, channel_access_hash, true).await?;
        session
            .report_antispam_false_positive(msg_id)
            .await
            .map_err(crate::error::sdk_error_to_js_value)?;
        Ok(JsValue::UNDEFINED)
    })
}

fn invite_to_channel_promise(peer: PeerId, user_ids: Vec<i64>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (channel_id, channel_access_hash) = require_channel_peer(&peer, "peer")?;
        if user_ids.is_empty() {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "user_ids must not be empty",
            ));
        }
        if user_ids.iter().any(|value| *value <= 0) {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "user_ids must contain positive integers",
            ));
        }
        let mut session = runtime_channel_session(channel_id, channel_access_hash, true).await?;
        session
            .invite_users(&user_ids)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::UNDEFINED)
    })
}

fn edit_channel_admin_promise(
    peer: PeerId,
    target_user_id: i64,
    make_admin: bool,
    rank: Option<String>,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (channel_id, channel_access_hash) = require_channel_peer(&peer, "peer")?;
        if target_user_id <= 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "target_user_id must be positive",
            ));
        }
        let normalized_rank = rank
            .map(|value| value.trim().to_string())
            .unwrap_or_default();
        let rights = if make_admin {
            ChatAdminRights::all()
        } else {
            ChatAdminRights::default()
        };
        let session = runtime_channel_session(channel_id, channel_access_hash, true).await?;
        session
            .set_admin(target_user_id, rights, &normalized_rank)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::UNDEFINED)
    })
}

fn edit_channel_banned_promise(peer: PeerId, target_user_id: i64, banned: bool) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (channel_id, channel_access_hash) = require_channel_peer(&peer, "peer")?;
        if target_user_id <= 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "target_user_id must be positive",
            ));
        }
        let session = runtime_channel_session(channel_id, channel_access_hash, true).await?;
        session
            .ban_user(target_user_id, banned)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::UNDEFINED)
    })
}

fn set_channel_slow_mode_promise(peer: PeerId, seconds: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (channel_id, channel_access_hash) = require_channel_peer(&peer, "peer")?;
        let mode = map_slow_mode(seconds)?;
        let mut session = runtime_channel_session(channel_id, channel_access_hash, true).await?;
        session.set_slowmode(mode).await.map_err(map_core_error)?;
        Ok(JsValue::UNDEFINED)
    })
}

fn toggle_channel_forum_promise(peer: PeerId, enabled: bool) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let (channel_id, channel_access_hash) = require_channel_peer(&peer, "peer")?;
        let mut session = runtime_channel_session(channel_id, channel_access_hash, true).await?;
        session
            .toggle_forum(enabled)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::UNDEFINED)
    })
}
