fn send_feed_media_promise(
    channel_id: i64,
    channel_access_hash: i64,
    feed_id: String,
    content_kind: i32,
    title: Option<String>,
    summary: Option<String>,
    caption: Option<String>,
    payload: Option<Vec<u8>>,
    source_channel_id: Option<i64>,
    source_message_id: Option<i64>,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if channel_id <= 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "channel_id must be positive",
            ));
        }
        if channel_access_hash == 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "channel_access_hash must be non-zero",
            ));
        }
        let feed_content_kind = FeedContentKindValue::try_from(content_kind).map_err(|_| {
            to_js_sdk_error(
                "InvalidInput",
                format!("unsupported content_kind value: {}", content_kind),
            )
        })?;

        let session = runtime_channel_session(channel_id, channel_access_hash, false).await?;
        let options = FeedMediaPublishOptions {
            feed_id,
            content_kind: feed_content_kind,
            title,
            summary,
            caption,
            payload,
            source_channel_id,
            source_message_id,
        };
        let request_id = session
            .send_feed_media(options)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_str(&request_id.to_string()))
    })
}

fn forward_messages_promise(
    from_channel_id: i64,
    from_access_hash: i64,
    to_channel_id: i64,
    to_access_hash: i64,
    message_ids: Vec<i64>,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if from_channel_id <= 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "from_channel_id must be positive",
            ));
        }
        if from_access_hash == 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "from_access_hash must be non-zero",
            ));
        }
        if to_channel_id <= 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "to_channel_id must be positive",
            ));
        }
        if to_access_hash == 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "to_access_hash must be non-zero",
            ));
        }
        if message_ids.is_empty() || message_ids.iter().any(|value| *value <= 0) {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "message_ids must be non-empty and all positive",
            ));
        }
        let session = runtime_channel_session(to_channel_id, to_access_hash, false).await?;
        let options = ChannelForwardMessagesOptions {
            from_channel_id,
            from_access_hash,
            message_ids,
        };
        let request_id = session
            .forward_messages_from_channel(options)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_str(&request_id.to_string()))
    })
}

fn send_message_to_peer_promise(peer: PeerId, content: String) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if content.trim().is_empty() {
            return Err(to_js_sdk_error("InvalidInput", "content cannot be empty"));
        }
        let request_id = match peer.peer_type {
            PeerType::Chat => {
                require_chat_or_channel_peer(&peer, "peer")?;
                let session = runtime_group_session(peer.id).await?;
                session
                    .send_message(&content)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                require_chat_or_channel_peer(&peer, "peer")?;
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .send_message(&content)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::User => {
                let input_peer = to_protocol_account_input_peer(&peer, "peer")?;
                let session = runtime_account_session().await?;
                let response = session
                    .messages_send_message_to_peer(input_peer, content)
                    .await
                    .map_err(map_core_error)?;
                response
                    .result
                    .as_ref()
                    .and_then(extract_message_id_from_updates)
                    .filter(|value| *value > 0)
                    .ok_or_else(|| {
                        to_js_sdk_error(
                            "CoreError",
                            "messages.sendMessage user peer response missing message id",
                        )
                    })?
            }
        };
        Ok(JsValue::from_str(&request_id.to_string()))
    })
}

fn edit_peer_message_promise(peer: PeerId, message_id: i64, new_content: String) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if message_id <= 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "message_id must be positive",
            ));
        }
        if new_content.trim().is_empty() {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "new_content cannot be empty",
            ));
        }
        match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .edit_message(message_id, &new_content)
                    .await
                    .map_err(map_core_error)?;
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .edit_message(message_id, &new_content)
                    .await
                    .map_err(map_core_error)?;
            }
            PeerType::User => {
                return Err(to_js_sdk_error(
                    "FeatureNotSupported",
                    "user peer is not supported",
                ))
            }
        }
        Ok(JsValue::UNDEFINED)
    })
}

fn delete_peer_messages_promise(peer: PeerId, message_ids: Vec<i64>, revoke: bool) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if message_ids.is_empty() || message_ids.iter().any(|value| *value <= 0) {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "message_ids must be non-empty and all positive",
            ));
        }
        match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .delete_messages(&message_ids, revoke)
                    .await
                    .map_err(map_core_error)?;
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .delete_messages(&message_ids)
                    .await
                    .map_err(map_core_error)?;
            }
            PeerType::User => {
                return Err(to_js_sdk_error(
                    "FeatureNotSupported",
                    "user peer is not supported",
                ))
            }
        }
        Ok(JsValue::UNDEFINED)
    })
}

fn read_peer_history_promise(peer: PeerId, max_id: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if max_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "max_id must be positive"));
        }
        match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session.read_history(max_id).await.map_err(map_core_error)?;
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session.read_history(max_id).await.map_err(map_core_error)?;
            }
            PeerType::User => {
                return Err(to_js_sdk_error(
                    "FeatureNotSupported",
                    "user peer is not supported",
                ))
            }
        }
        Ok(JsValue::UNDEFINED)
    })
}

fn read_peer_message_contents_promise(peer: PeerId, message_ids: Vec<i64>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if message_ids.is_empty() || message_ids.iter().any(|value| *value <= 0) {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "message_ids must be non-empty and all positive",
            ));
        }
        match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .read_message_contents(&message_ids)
                    .await
                    .map_err(map_core_error)?;
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .read_message_contents(&message_ids)
                    .await
                    .map_err(map_core_error)?;
            }
            PeerType::User => {
                return Err(to_js_sdk_error(
                    "FeatureNotSupported",
                    "user peer is not supported",
                ))
            }
        }
        Ok(JsValue::UNDEFINED)
    })
}

fn received_peer_messages_promise(peer: PeerId, max_id: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if max_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "max_id must be positive"));
        }
        match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .received_messages(max_id)
                    .await
                    .map_err(map_core_error)?;
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .received_messages(max_id)
                    .await
                    .map_err(map_core_error)?;
            }
            PeerType::User => {
                return Err(to_js_sdk_error(
                    "FeatureNotSupported",
                    "user peer is not supported",
                ))
            }
        }
        Ok(JsValue::UNDEFINED)
    })
}

fn set_peer_typing_promise(peer: PeerId, is_typing: bool) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        match peer.peer_type {
            PeerType::Chat => {
                require_chat_or_channel_peer(&peer, "peer")?;
                let session = runtime_group_session(peer.id).await?;
                session
                    .set_typing(is_typing)
                    .await
                    .map_err(map_core_error)?;
            }
            PeerType::Channel => {
                require_chat_or_channel_peer(&peer, "peer")?;
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .set_typing(is_typing)
                    .await
                    .map_err(map_core_error)?;
            }
            PeerType::User => {
                let input_peer = to_protocol_account_input_peer(&peer, "peer")?;
                let request = im_protocol::protocol::MessagesSetTypingRequest {
                    peer: Some(input_peer),
                    top_msg_id: None,
                    action: Some(im_protocol::protocol::SendMessageAction {
                        kind: Some(if is_typing {
                            im_protocol::protocol::send_message_action::Kind::SendMessageTypingAction(
                                im_protocol::protocol::SendMessageTypingActionCtor {},
                            )
                        } else {
                            im_protocol::protocol::send_message_action::Kind::SendMessageCancelAction(
                                im_protocol::protocol::SendMessageCancelActionCtor {},
                            )
                        }),
                    }),
                };
                let payload = ProstMessage::encode_to_vec(&request);
                let runtime_state = protocol_runtime_state();
                let runtime = {
                    let guard = runtime_state.lock().await;
                    let runtime_state = guard.as_ref().ok_or_else(|| {
                        to_js_sdk_error(
                            "NotReady",
                            "protocol runtime not configured; call configure_protocol_runtime first",
                        )
                    })?;
                    runtime_state.runtime.clone()
                };
                runtime
                    .client()
                    .send_request(
                        im_protocol::protocol::ApiMethodId::ApiMessagesSettyping as i32,
                        payload,
                        None,
                    )
                    .await
                    .map_err(map_core_error)?;
            }
        }
        Ok(JsValue::UNDEFINED)
    })
}

fn get_peer_message_views_promise(peer: PeerId, message_ids: Vec<i64>, increment: bool) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if message_ids.is_empty() || message_ids.iter().any(|value| *value <= 0) {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "message_ids must be non-empty and all positive",
            ));
        }
        let views = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_message_views(&message_ids, increment)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_message_views(&message_ids, increment)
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
        to_js_value(&views).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize message views: {}", error),
            )
        })
    })
}

fn get_peer_message_views_summary_promise(
    peer: PeerId,
    message_ids: Vec<i64>,
    increment: bool,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if message_ids.is_empty() || message_ids.iter().any(|value| *value <= 0) {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "message_ids must be non-empty positive integers",
            ));
        }
        let summaries = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_message_views_summary(&message_ids, increment)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_message_views_summary(&message_ids, increment)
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
                format!("failed to serialize message view summaries: {}", error),
            )
        })
    })
}

fn get_peer_replies_count_promise(
    peer: PeerId,
    msg_id: i64,
    limit: i32,
    offset_id: i32,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if msg_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "msg_id must be positive"));
        }
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let count = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_replies_count(msg_id, limit, offset_id)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_replies_count(msg_id, limit, offset_id)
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

fn get_peer_replies_summary_promise(
    peer: PeerId,
    msg_id: i64,
    limit: i32,
    offset_id: i32,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if msg_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "msg_id must be positive"));
        }
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let summaries = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_replies_summary(msg_id, limit, offset_id)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_replies_summary(msg_id, limit, offset_id)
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
                format!("failed to serialize replies summary: {}", error),
            )
        })
    })
}

fn get_peer_discussion_unread_count_promise(peer: PeerId, msg_id: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if msg_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "msg_id must be positive"));
        }
        let unread_count = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_discussion_unread_count(msg_id)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_discussion_unread_count(msg_id)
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
        Ok(JsValue::from_f64(unread_count as f64))
    })
}

fn get_peer_discussion_summary_promise(peer: PeerId, msg_id: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if msg_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "msg_id must be positive"));
        }
        let summary = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_discussion_summary(msg_id)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_discussion_summary(msg_id)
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
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize discussion summary: {}", error),
            )
        })
    })
}

fn get_messages_views_promise(peer: PeerId, message_ids: Vec<i64>, increment: bool) -> Promise {
    get_peer_message_views_summary_promise(peer, message_ids, increment)
}

fn get_replies_promise(peer: PeerId, msg_id: i64, limit: i32, offset_id: i32) -> Promise {
    get_peer_replies_summary_promise(peer, msg_id, limit, offset_id)
}

fn get_discussion_message_promise(peer: PeerId, msg_id: i64) -> Promise {
    get_peer_discussion_summary_promise(peer, msg_id)
}

fn get_unread_mentions_promise(
    peer: PeerId,
    limit: i32,
    offset_id: i32,
    top_msg_id: Option<i32>,
) -> Promise {
    get_peer_unread_mentions_summary_promise(peer, limit, offset_id, top_msg_id)
}

fn get_peer_dialogs_promise(peer: PeerId) -> Promise {
    get_peer_dialogs_summary_promise(peer)
}

fn get_dialog_filters_promise() -> Promise {
    get_dialog_filters_summary_promise()
}

fn get_dialog_unread_marks_promise() -> Promise {
    get_dialog_unread_marks_summary_promise()
}

fn get_saved_dialogs_promise(limit: i32, hash: i64) -> Promise {
    get_saved_dialogs_summary_promise(limit, hash)
}

fn get_saved_dialogs_by_id_promise(peer: PeerId) -> Promise {
    get_peer_saved_dialogs_by_id_summary_promise(peer)
}

fn get_peer_unread_mentions_count_promise(
    peer: PeerId,
    limit: i32,
    offset_id: i32,
    top_msg_id: Option<i32>,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let count = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_unread_mentions_count(limit, offset_id, top_msg_id)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_unread_mentions_count(limit, offset_id, top_msg_id)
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

fn get_peer_unread_mentions_summary_promise(
    peer: PeerId,
    limit: i32,
    offset_id: i32,
    top_msg_id: Option<i32>,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let summaries = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_unread_mentions_summary(limit, offset_id, top_msg_id)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_unread_mentions_summary(limit, offset_id, top_msg_id)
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
                format!("failed to serialize unread mentions summary: {}", error),
            )
        })
    })
}

fn read_peer_mentions_promise(peer: PeerId, top_msg_id: Option<i32>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        let pts = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .read_mentions(top_msg_id)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .read_mentions(top_msg_id)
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
        Ok(JsValue::from_f64(pts as f64))
    })
}

fn get_peer_recent_locations_count_promise(peer: PeerId, limit: i32, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let count = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_recent_locations_count(limit, hash)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_recent_locations_count(limit, hash)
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

fn get_peer_recent_locations_summary_promise(peer: PeerId, limit: i32, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let summaries = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_recent_locations_summary(limit, hash)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_recent_locations_summary(limit, hash)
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
                format!("failed to serialize recent locations summary: {}", error),
            )
        })
    })
}

fn get_peer_settings_related_count_promise(peer: PeerId) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        let count = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_peer_settings_related_count()
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_peer_settings_related_count()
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

fn get_peer_settings_summary_promise(peer: PeerId) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        let summary = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_peer_settings_summary()
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_peer_settings_summary()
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
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize peer settings summary: {}", error),
            )
        })
    })
}

fn get_peer_dialogs_count_promise(peer: PeerId) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        let count = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_peer_dialogs_count()
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_peer_dialogs_count()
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

fn get_peer_dialogs_summary_promise(peer: PeerId) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        let summaries = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_peer_dialogs_summary()
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_peer_dialogs_summary()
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
                format!("failed to serialize peer dialogs summary: {}", error),
            )
        })
    })
}

fn get_dialog_filters_count_promise() -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_dialog_filters_count()
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_suggested_dialog_filters_count_promise() -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_suggested_dialog_filters_count()
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_dialog_filters_summary_promise() -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_dialog_filters_summary()
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize dialog filters summary: {}", error),
            )
        })
    })
}

fn get_suggested_dialog_filters_summary_promise() -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_suggested_dialog_filters_summary()
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize suggested dialog filters summary: {}",
                    error
                ),
            )
        })
    })
}

fn remove_dialog_filter_promise(id: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "id must be positive"));
        }
        let session = runtime_account_session().await?;
        let result = session
            .messages_delete_dialog_filter(id)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn update_dialog_filters_order_promise(order: Vec<i32>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if order.is_empty() || order.iter().any(|id| *id <= 0) {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "order must contain positive ids",
            ));
        }
        let session = runtime_account_session().await?;
        let result = session
            .messages_update_dialog_filters_order_apply(order)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn toggle_dialog_filter_tags_promise(enabled: bool) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let result = session
            .messages_toggle_dialog_filter_tags_enabled(enabled)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

#[allow(clippy::too_many_arguments)]
fn upsert_dialog_filter_basic_promise(
    id: i32,
    title: String,
    emoticon: Option<String>,
    title_noanimate: bool,
    color: Option<i32>,
    contacts: bool,
    non_contacts: bool,
    groups: bool,
    broadcasts: bool,
    bots: bool,
    exclude_muted: bool,
    exclude_read: bool,
    exclude_archived: bool,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let result = session
            .messages_upsert_dialog_filter_basic(
                id,
                title,
                emoticon,
                title_noanimate,
                color,
                contacts,
                non_contacts,
                groups,
                broadcasts,
                bots,
                exclude_muted,
                exclude_read,
                exclude_archived,
            )
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

#[allow(clippy::too_many_arguments)]
fn upsert_dialog_filter_with_peers_promise(
    id: i32,
    title: String,
    emoticon: Option<String>,
    title_noanimate: bool,
    color: Option<i32>,
    contacts: bool,
    non_contacts: bool,
    groups: bool,
    broadcasts: bool,
    bots: bool,
    exclude_muted: bool,
    exclude_read: bool,
    exclude_archived: bool,
    pinned_peers: Vec<PeerId>,
    include_peers: Vec<PeerId>,
    exclude_peers: Vec<PeerId>,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let mut core_pinned = Vec::with_capacity(pinned_peers.len());
        for peer in &pinned_peers {
            core_pinned.push(to_core_dialog_filter_peer(peer)?);
        }
        let mut core_include = Vec::with_capacity(include_peers.len());
        for peer in &include_peers {
            core_include.push(to_core_dialog_filter_peer(peer)?);
        }
        let mut core_exclude = Vec::with_capacity(exclude_peers.len());
        for peer in &exclude_peers {
            core_exclude.push(to_core_dialog_filter_peer(peer)?);
        }

        let session = runtime_account_session().await?;
        let result = session
            .messages_upsert_dialog_filter_with_peers(
                id,
                title,
                emoticon,
                title_noanimate,
                color,
                contacts,
                non_contacts,
                groups,
                broadcasts,
                bots,
                exclude_muted,
                exclude_read,
                exclude_archived,
                core_pinned,
                core_include,
                core_exclude,
            )
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

#[allow(clippy::too_many_arguments)]
fn upsert_dialog_filter_chatlist_promise(
    id: i32,
    title: String,
    emoticon: Option<String>,
    title_noanimate: bool,
    color: Option<i32>,
    has_my_invites: bool,
    pinned_peers: Vec<PeerId>,
    include_peers: Vec<PeerId>,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let mut core_pinned = Vec::with_capacity(pinned_peers.len());
        for peer in &pinned_peers {
            core_pinned.push(to_core_dialog_filter_peer(peer)?);
        }
        let mut core_include = Vec::with_capacity(include_peers.len());
        for peer in &include_peers {
            core_include.push(to_core_dialog_filter_peer(peer)?);
        }

        let session = runtime_account_session().await?;
        let result = session
            .messages_upsert_dialog_filter_chatlist(
                id,
                title,
                emoticon,
                title_noanimate,
                color,
                has_my_invites,
                core_pinned,
                core_include,
            )
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn get_peer_dialog_unread_marks_count_promise(peer: PeerId) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        let count = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_dialog_unread_marks_count()
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_dialog_unread_marks_count()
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

fn get_dialog_unread_marks_count_promise() -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let count = session
            .messages_get_dialog_unread_marks_count(None)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_f64(count as f64))
    })
}

fn get_dialog_unread_marks_summary_promise() -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let summaries = session
            .messages_get_dialog_unread_marks_summary(None)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summaries).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize dialog unread marks summary: {}", error),
            )
        })
    })
}

fn get_peer_dialog_unread_marks_summary_promise(peer: PeerId) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        let summaries = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .get_dialog_unread_marks_summary()
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .get_dialog_unread_marks_summary()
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
                format!(
                    "failed to serialize peer dialog unread marks summary: {}",
                    error
                ),
            )
        })
    })
}

fn mark_peer_dialog_unread_promise(peer: PeerId, unread: bool) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        require_chat_or_channel_peer(&peer, "peer")?;
        let result = match peer.peer_type {
            PeerType::Chat => {
                let session = runtime_group_session(peer.id).await?;
                session
                    .mark_dialog_unread(unread)
                    .await
                    .map_err(map_core_error)?
            }
            PeerType::Channel => {
                let session = runtime_channel_session(peer.id, peer.access_hash, false).await?;
                session
                    .mark_dialog_unread(unread)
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

fn build_dialogs_details_payload(
    kind: &str,
    count: i32,
    dialogs: Vec<im_protocol::protocol::Dialog>,
    messages: Vec<im_protocol::protocol::UkMessage>,
    chats: Vec<im_protocol::protocol::Chat>,
    users: Vec<im_protocol::protocol::User>,
) -> RawDialogsDetailsPayload {
    let parsed_messages = messages
        .iter()
        .filter_map(extract_dialog_top_message_entry)
        .collect::<Vec<_>>();

    let dialogs_payload = dialogs
        .iter()
        .filter_map(|dialog_value| match dialog_value.kind.as_ref()? {
            im_protocol::protocol::dialog::Kind::Dialog(inner) => {
                let (peer_type, peer_id) = extract_dialog_peer_type_and_id(inner.peer.as_ref()?)?;
                let top_message = parsed_messages.iter().find_map(
                    |(message_peer_type, message_peer_id, entry)| {
                        if *message_peer_type == peer_type
                            && *message_peer_id == peer_id
                            && entry.id == inner.top_message
                        {
                            Some(entry.clone())
                        } else {
                            None
                        }
                    },
                );
                Some(RawDialogDetailsEntry {
                    folder_id: inner.folder_id,
                    peer_id,
                    peer_type,
                    pinned: inner.pinned.unwrap_or(false),
                    top_message,
                    top_message_id: inner.top_message,
                    unread_count: inner.unread_count,
                    unread_mark: inner.unread_mark.unwrap_or(false),
                    unread_mentions_count: inner.unread_mentions_count,
                    unread_reactions_count: inner.unread_reactions_count,
                })
            }
            im_protocol::protocol::dialog::Kind::DialogFolder(inner) => {
                let folder_id = inner
                    .folder
                    .as_ref()
                    .and_then(|folder| folder.kind.as_ref())
                    .map(|value| match value {
                        im_protocol::protocol::folder::Kind::Folder(folder_inner) => {
                            folder_inner.id
                        }
                    })?;
                Some(RawDialogDetailsEntry {
                    folder_id: Some(folder_id),
                    peer_id: folder_id.to_string(),
                    peer_type: "folder".to_string(),
                    pinned: inner.pinned.unwrap_or(false),
                    top_message: None,
                    top_message_id: inner.top_message,
                    unread_count: inner
                        .unread_muted_messages_count
                        .saturating_add(inner.unread_unmuted_messages_count),
                    unread_mark: false,
                    unread_mentions_count: 0,
                    unread_reactions_count: 0,
                })
            }
        })
        .collect::<Vec<_>>();

    let users_payload = users
        .iter()
        .filter_map(|user_value| match user_value.kind.as_ref()? {
            user::Kind::User(inner) => Some(RawDialogUserEntry {
                first_name: inner.first_name.clone(),
                last_name: inner.last_name.clone(),
                user_id: positive_i64_to_string(inner.id)?,
                username: inner.username.clone(),
            }),
            user::Kind::UserEmpty(inner) => Some(RawDialogUserEntry {
                first_name: None,
                last_name: None,
                user_id: positive_i64_to_string(inner.id)?,
                username: None,
            }),
        })
        .collect::<Vec<_>>();

    let chats_payload = chats
        .iter()
        .filter_map(|chat_value| match chat_value.kind.as_ref()? {
            im_protocol::protocol::chat::Kind::Chat(inner) => Some(RawDialogChatEntry {
                peer_id: positive_i64_to_string(inner.id)?,
                peer_type: "chat".to_string(),
                title: Some(inner.title.clone()),
                username: None,
            }),
            im_protocol::protocol::chat::Kind::Channel(inner) => Some(RawDialogChatEntry {
                peer_id: positive_i64_to_string(inner.id)?,
                peer_type: "channel".to_string(),
                title: Some(inner.title.clone()),
                username: inner.username.clone(),
            }),
            im_protocol::protocol::chat::Kind::ChatEmpty(inner) => Some(RawDialogChatEntry {
                peer_id: positive_i64_to_string(inner.id)?,
                peer_type: "chat".to_string(),
                title: None,
                username: None,
            }),
            im_protocol::protocol::chat::Kind::ChannelForbidden(inner) => {
                Some(RawDialogChatEntry {
                    peer_id: positive_i64_to_string(inner.id)?,
                    peer_type: "channel".to_string(),
                    title: Some(inner.title.clone()),
                    username: None,
                })
            }
            _ => None,
        })
        .collect::<Vec<_>>();

    RawDialogsDetailsPayload {
        chats: chats_payload,
        count,
        dialogs: dialogs_payload,
        kind: kind.to_string(),
        users: users_payload,
    }
}

fn get_dialogs_promise(
    limit: i32,
    offset_date: i32,
    offset_id: i32,
    offset_peer: Option<PeerId>,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let normalized_offset_peer = match offset_peer {
            Some(peer) => Some(to_protocol_account_input_peer(&peer, "offset_peer")?),
            None => None,
        };
        let session = runtime_account_session().await?;
        let response = session
            .messages_get_dialogs_page(limit, offset_date, offset_id, normalized_offset_peer)
            .await
            .map_err(map_core_error)?;
        let summary = match response.result.and_then(|dialogs| dialogs.kind) {
            Some(im_protocol::protocol::messages_dialogs::Kind::MessagesDialogs(inner)) => {
                RawDialogsSummary {
                    chat_count: inner.chats.len(),
                    count: inner.dialogs.len() as i32,
                    dialog_count: inner.dialogs.len(),
                    kind: "messages_dialogs".to_string(),
                    message_count: inner.messages.len(),
                    user_count: inner.users.len(),
                }
            }
            Some(im_protocol::protocol::messages_dialogs::Kind::MessagesDialogsSlice(inner)) => {
                RawDialogsSummary {
                    chat_count: inner.chats.len(),
                    count: inner.count,
                    dialog_count: inner.dialogs.len(),
                    kind: "messages_dialogs_slice".to_string(),
                    message_count: inner.messages.len(),
                    user_count: inner.users.len(),
                }
            }
            Some(im_protocol::protocol::messages_dialogs::Kind::MessagesDialogsNotModified(
                inner,
            )) => RawDialogsSummary {
                chat_count: 0,
                count: inner.count,
                dialog_count: 0,
                kind: "messages_dialogs_not_modified".to_string(),
                message_count: 0,
                user_count: 0,
            },
            None => RawDialogsSummary {
                chat_count: 0,
                count: 0,
                dialog_count: 0,
                kind: "empty".to_string(),
                message_count: 0,
                user_count: 0,
            },
        };
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize messages.getDialogs summary: {}", error),
            )
        })
    })
}

/// Requires the API configured on the requesting client.
fn local_dialog_sdk_api(api: &Option<Rc<SdkApi>>) -> Result<&SdkApi, JsValue> {
    api.as_deref().ok_or_else(|| {
        to_js_sdk_error("NotReady", "configure this client's protocol runtime first")
    })
}

/// Reads a local folder page while holding the client binding through the query.
fn get_local_dialogs_page_promise(instance_api: ProtocolSdkApi, folder_id: i32, limit: u32, offset: u32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let binding = instance_api.lock().await;
        let sdk_api = local_dialog_sdk_api(&binding)?;
        let page = sdk_api
            .get_dialogs_page(folder_id, limit as usize, offset as usize)
            .await
            .map_err(map_core_error)?;
        to_js_value(&WasmDialogPage::from(page)).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize local dialog page: {}", error),
            )
        })
    })
}

/// Reads one cached dialog from the current client binding.
fn get_local_dialog_promise(instance_api: ProtocolSdkApi, peer: PeerId) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let binding = instance_api.lock().await;
        let sdk_api = local_dialog_sdk_api(&binding)?;
        let peer_type = match peer.peer_type {
            PeerType::User => CORE_PEER_TYPE_USER,
            PeerType::Chat => CORE_PEER_TYPE_CHAT,
            PeerType::Channel => CORE_PEER_TYPE_CHANNEL,
        };
        let dialog = sdk_api
            .get_dialog(peer_type, peer.id)
            .await
            .map_err(map_core_error)?
            .map(WasmDialogSummary::from);
        to_js_value(&dialog).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize local dialog: {}", error),
            )
        })
    })
}

/// Reads a composite dialog identifier under the same runtime and app partition.
fn get_local_dialog_by_id_promise(instance_api: ProtocolSdkApi, dialog_id: DialogId) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let binding = instance_api.lock().await;
        let sdk_api = local_dialog_sdk_api(&binding)?;
        let dialog = sdk_api
            .get_dialog_by_id(dialog_id.to_core())
            .await
            .map_err(map_core_error)?
            .map(WasmDialogSummary::from);
        to_js_value(&dialog).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize local dialog by id: {}", error),
            )
        })
    })
}

fn get_dialogs_details_promise(
    limit: i32,
    offset_date: i32,
    offset_id: i32,
    offset_peer: Option<PeerId>,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let normalized_offset_peer = match offset_peer {
            Some(peer) => Some(to_protocol_account_input_peer(&peer, "offset_peer")?),
            None => None,
        };
        let session = runtime_account_session().await?;
        let response = session
            .messages_get_dialogs_page(limit, offset_date, offset_id, normalized_offset_peer)
            .await
            .map_err(map_core_error)?;

        let payload = match response.result.and_then(|dialogs| dialogs.kind) {
            Some(im_protocol::protocol::messages_dialogs::Kind::MessagesDialogs(inner)) => {
                build_dialogs_details_payload(
                    "messages_dialogs",
                    inner.dialogs.len() as i32,
                    inner.dialogs,
                    inner.messages,
                    inner.chats,
                    inner.users,
                )
            }
            Some(im_protocol::protocol::messages_dialogs::Kind::MessagesDialogsSlice(inner)) => {
                build_dialogs_details_payload(
                    "messages_dialogs_slice",
                    inner.count,
                    inner.dialogs,
                    inner.messages,
                    inner.chats,
                    inner.users,
                )
            }
            Some(im_protocol::protocol::messages_dialogs::Kind::MessagesDialogsNotModified(
                inner,
            )) => RawDialogsDetailsPayload {
                chats: Vec::new(),
                count: inner.count,
                dialogs: Vec::new(),
                kind: "messages_dialogs_not_modified".to_string(),
                users: Vec::new(),
            },
            None => RawDialogsDetailsPayload {
                chats: Vec::new(),
                count: 0,
                dialogs: Vec::new(),
                kind: "empty".to_string(),
                users: Vec::new(),
            },
        };

        to_js_value(&payload).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize messages.getDialogs details: {}", error),
            )
        })
    })
}

fn get_history_promise(peer: PeerId, limit: i32, offset_id: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        log_messaging_warn(
            "get_history is a diagnostic raw messages.getHistory helper and is disabled by default; use get_message_history for application history loading",
        );
        if !raw_history_diagnostic_enabled() {
            return Err(to_js_sdk_error(
                "PermissionDenied",
                "raw get_history is disabled by default; call set_raw_history_diagnostic_enabled(true) only for diagnostics",
            ));
        }
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let input_peer = to_protocol_chat_or_channel_input_peer(&peer, "peer")?;
        let session = runtime_account_session().await?;
        let response = session
            .messages_get_history_page(input_peer, limit, offset_id)
            .await
            .map_err(map_core_error)?;
        let summary = match response.result.and_then(|messages| messages.kind) {
            Some(im_protocol::protocol::messages_messages::Kind::MessagesMessages(inner)) => {
                RawMessagesSummary {
                    chat_count: inner.chats.len(),
                    count: inner.messages.len() as i32,
                    kind: "messages_messages".to_string(),
                    message_count: inner.messages.len(),
                    topic_count: inner.topics.len(),
                    user_count: inner.users.len(),
                }
            }
            Some(im_protocol::protocol::messages_messages::Kind::MessagesMessagesSlice(inner)) => {
                RawMessagesSummary {
                    chat_count: inner.chats.len(),
                    count: inner.count,
                    kind: "messages_messages_slice".to_string(),
                    message_count: inner.messages.len(),
                    topic_count: inner.topics.len(),
                    user_count: inner.users.len(),
                }
            }
            Some(im_protocol::protocol::messages_messages::Kind::MessagesChannelMessages(
                inner,
            )) => RawMessagesSummary {
                chat_count: inner.chats.len(),
                count: inner.count,
                kind: "messages_channel_messages".to_string(),
                message_count: inner.messages.len(),
                topic_count: inner.topics.len(),
                user_count: inner.users.len(),
            },
            Some(im_protocol::protocol::messages_messages::Kind::MessagesMessagesNotModified(
                inner,
            )) => RawMessagesSummary {
                chat_count: 0,
                count: inner.count,
                kind: "messages_messages_not_modified".to_string(),
                message_count: 0,
                topic_count: 0,
                user_count: 0,
            },
            None => RawMessagesSummary {
                chat_count: 0,
                count: 0,
                kind: "empty".to_string(),
                message_count: 0,
                topic_count: 0,
                user_count: 0,
            },
        };
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize messages.getHistory summary: {}", error),
            )
        })
    })
}

fn get_messages_promise(message_ids: Vec<i32>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let response = session
            .messages_get_messages_by_ids(message_ids)
            .await
            .map_err(map_core_error)?;
        let summary = match response.result.and_then(|messages| messages.kind) {
            Some(im_protocol::protocol::messages_messages::Kind::MessagesMessages(inner)) => {
                RawMessagesSummary {
                    chat_count: inner.chats.len(),
                    count: inner.messages.len() as i32,
                    kind: "messages_messages".to_string(),
                    message_count: inner.messages.len(),
                    topic_count: inner.topics.len(),
                    user_count: inner.users.len(),
                }
            }
            Some(im_protocol::protocol::messages_messages::Kind::MessagesMessagesSlice(inner)) => {
                RawMessagesSummary {
                    chat_count: inner.chats.len(),
                    count: inner.count,
                    kind: "messages_messages_slice".to_string(),
                    message_count: inner.messages.len(),
                    topic_count: inner.topics.len(),
                    user_count: inner.users.len(),
                }
            }
            Some(im_protocol::protocol::messages_messages::Kind::MessagesChannelMessages(
                inner,
            )) => RawMessagesSummary {
                chat_count: inner.chats.len(),
                count: inner.count,
                kind: "messages_channel_messages".to_string(),
                message_count: inner.messages.len(),
                topic_count: inner.topics.len(),
                user_count: inner.users.len(),
            },
            Some(im_protocol::protocol::messages_messages::Kind::MessagesMessagesNotModified(
                inner,
            )) => RawMessagesSummary {
                chat_count: 0,
                count: inner.count,
                kind: "messages_messages_not_modified".to_string(),
                message_count: 0,
                topic_count: 0,
                user_count: 0,
            },
            None => RawMessagesSummary {
                chat_count: 0,
                count: 0,
                kind: "empty".to_string(),
                message_count: 0,
                topic_count: 0,
                user_count: 0,
            },
        };
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize messages.getMessages summary: {}",
                    error
                ),
            )
        })
    })
}

fn get_chats_promise(chat_ids: Vec<i64>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = runtime_account_session().await?;
        let response = session
            .messages_get_chats_by_ids(chat_ids)
            .await
            .map_err(map_core_error)?;
        let summary = match response.result.and_then(|chats| chats.kind) {
            Some(im_protocol::protocol::messages_chats::Kind::MessagesChats(inner)) => {
                RawChatsSummary {
                    chat_count: inner.chats.len(),
                    count: inner.chats.len() as i32,
                    kind: "messages_chats".to_string(),
                }
            }
            Some(im_protocol::protocol::messages_chats::Kind::MessagesChatsSlice(inner)) => {
                RawChatsSummary {
                    chat_count: inner.chats.len(),
                    count: inner.count,
                    kind: "messages_chats_slice".to_string(),
                }
            }
            None => RawChatsSummary {
                chat_count: 0,
                count: 0,
                kind: "empty".to_string(),
            },
        };
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize messages.getChats summary: {}", error),
            )
        })
    })
}

fn get_full_chat_promise(chat_id: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if chat_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "chat_id must be positive"));
        }
        let session = runtime_account_session().await?;
        let response = session
            .messages_get_full_chat_by_id(chat_id)
            .await
            .map_err(map_core_error)?;
        let summary = match response.result.and_then(|full_chat| full_chat.kind) {
            Some(im_protocol::protocol::messages_chat_full::Kind::MessagesChatFull(inner)) => {
                RawFullChatSummary {
                    chat_count: inner.chats.len(),
                    has_full_chat: inner.full_chat.is_some(),
                    kind: "messages_chat_full".to_string(),
                    user_count: inner.users.len(),
                }
            }
            None => RawFullChatSummary {
                chat_count: 0,
                has_full_chat: false,
                kind: "empty".to_string(),
                user_count: 0,
            },
        };
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize messages.getFullChat summary: {}",
                    error
                ),
            )
        })
    })
}

fn get_common_chats_promise(user_id: i64, limit: i32, max_id: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if user_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "user_id must be positive"));
        }
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        if max_id < 0 {
            return Err(to_js_sdk_error("InvalidInput", "max_id cannot be negative"));
        }
        let session = runtime_account_session().await?;
        let response = session
            .messages_get_common_chats(im_protocol::protocol::MessagesGetCommonChatsRequest {
                user_id: Some(InputUser {
                    kind: Some(input_user::Kind::InputUser(InputUserCtor {
                        user_id,
                        access_hash: 0,
                        app_id: None,
                    })),
                }),
                max_id,
                limit,
            })
            .await
            .map_err(map_core_error)?;
        let summary = match response.result.and_then(|chats| chats.kind) {
            Some(im_protocol::protocol::messages_chats::Kind::MessagesChats(inner)) => {
                RawChatsSummary {
                    chat_count: inner.chats.len(),
                    count: inner.chats.len() as i32,
                    kind: "messages_chats".to_string(),
                }
            }
            Some(im_protocol::protocol::messages_chats::Kind::MessagesChatsSlice(inner)) => {
                RawChatsSummary {
                    chat_count: inner.chats.len(),
                    count: inner.count,
                    kind: "messages_chats_slice".to_string(),
                }
            }
            None => RawChatsSummary {
                chat_count: 0,
                count: 0,
                kind: "empty".to_string(),
            },
        };
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize messages.getCommonChats summary: {}",
                    error
                ),
            )
        })
    })
}

fn normalize_optional_text(value: Option<String>) -> Option<String> {
    value.and_then(|raw| {
        let normalized = raw.trim().to_string();
        if normalized.is_empty() {
            None
        } else {
            Some(normalized)
        }
    })
}

fn derive_domain_from_url(url: Option<&str>) -> Option<String> {
    let raw = url?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    url::Url::parse(trimmed)
        .ok()
        .and_then(|value| value.host_str().map(|host| host.to_string()))
}

fn infer_image_url(embed_url: Option<&str>, content_type: Option<&str>) -> Option<String> {
    let raw = embed_url?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let content_type_is_image = content_type
        .map(|value| {
            let lower = value.to_ascii_lowercase();
            lower.contains("image")
                || lower.contains("photo")
                || lower.contains("gif")
                || lower.contains("sticker")
        })
        .unwrap_or(false);
    if content_type_is_image {
        return Some(trimmed.to_string());
    }

    let extension_is_image = trimmed
        .split('?')
        .next()
        .map(|path| {
            let lower = path.to_ascii_lowercase();
            lower.ends_with(".png")
                || lower.ends_with(".jpg")
                || lower.ends_with(".jpeg")
                || lower.ends_with(".gif")
                || lower.ends_with(".webp")
                || lower.ends_with(".avif")
                || lower.ends_with(".svg")
        })
        .unwrap_or(false);
    if extension_is_image {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn empty_web_page_summary(has_result: bool) -> RawWebPageSummary {
    RawWebPageSummary {
        author: None,
        canonical_url: None,
        content_type: None,
        description: None,
        domain: None,
        has_result,
        image_url: None,
        published_at: None,
        site_name: None,
        title: None,
        url: None,
    }
}

fn summarize_web_page_result(
    page: im_protocol::protocol::WebPage,
    has_result: bool,
) -> RawWebPageSummary {
    match page.kind {
        Some(im_protocol::protocol::web_page::Kind::WebPage(inner)) => {
            let canonical_url = normalize_optional_text(Some(inner.url));
            let url =
                normalize_optional_text(Some(inner.display_url)).or_else(|| canonical_url.clone());
            let domain = derive_domain_from_url(canonical_url.as_deref().or(url.as_deref()));
            let content_type = normalize_optional_text(inner.r#type)
                .or_else(|| normalize_optional_text(inner.embed_type));
            let embed_url = normalize_optional_text(inner.embed_url);
            let image_url = infer_image_url(embed_url.as_deref(), content_type.as_deref());
            RawWebPageSummary {
                author: normalize_optional_text(inner.author),
                canonical_url,
                content_type,
                description: normalize_optional_text(inner.description),
                domain,
                has_result,
                image_url,
                published_at: None,
                site_name: normalize_optional_text(inner.site_name),
                title: normalize_optional_text(inner.title),
                url,
            }
        }
        Some(im_protocol::protocol::web_page::Kind::WebPagePending(inner)) => {
            let canonical_url = normalize_optional_text(inner.url);
            let domain = derive_domain_from_url(canonical_url.as_deref());
            RawWebPageSummary {
                author: None,
                canonical_url: canonical_url.clone(),
                content_type: Some("pending".to_string()),
                description: None,
                domain,
                has_result,
                image_url: None,
                published_at: Some(inner.date.to_string()),
                site_name: None,
                title: None,
                url: canonical_url,
            }
        }
        Some(im_protocol::protocol::web_page::Kind::WebPageEmpty(inner)) => {
            let canonical_url = normalize_optional_text(inner.url);
            let domain = derive_domain_from_url(canonical_url.as_deref());
            RawWebPageSummary {
                author: None,
                canonical_url: canonical_url.clone(),
                content_type: Some("empty".to_string()),
                description: None,
                domain,
                has_result,
                image_url: None,
                published_at: None,
                site_name: None,
                title: None,
                url: canonical_url,
            }
        }
        Some(im_protocol::protocol::web_page::Kind::WebPageNotModified(_)) => {
            empty_web_page_summary(has_result)
        }
        None => empty_web_page_summary(has_result),
    }
}

fn get_web_page_promise(url: String, hash: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized_url = url.trim().to_string();
        if normalized_url.is_empty() {
            return Err(to_js_sdk_error("InvalidInput", "url cannot be empty"));
        }
        let session = runtime_account_session().await?;
        let response = session
            .messages_get_webpage(im_protocol::protocol::MessagesGetWebPageRequest {
                url: normalized_url,
                hash,
            })
            .await
            .map_err(map_core_error)?;
        let has_result = response.result.is_some();
        let summary = response
            .result
            .and_then(|page| match page.kind {
                Some(im_protocol::protocol::messages_web_page::Kind::MessagesWebPage(inner)) => {
                    inner.webpage
                }
                None => None,
            })
            .map(|page| summarize_web_page_result(page, has_result))
            .unwrap_or_else(|| empty_web_page_summary(has_result));
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize messages.getWebPage summary: {}", error),
            )
        })
    })
}

fn get_web_page_preview_promise(message: String) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized_message = message.trim().to_string();
        if normalized_message.is_empty() {
            return Err(to_js_sdk_error("InvalidInput", "message cannot be empty"));
        }
        let session = runtime_account_session().await?;
        let response = session
            .messages_get_webpage_preview(im_protocol::protocol::MessagesGetWebPagePreviewRequest {
                message: normalized_message,
                entities: Vec::new(),
            })
            .await
            .map_err(map_core_error)?;
        let has_result = response.result.is_some();
        let summary = response
            .result
            .and_then(|preview| match preview.kind {
                Some(
                    im_protocol::protocol::messages_web_page_preview::Kind::MessagesWebPagePreview(
                        inner,
                    ),
                ) => inner.media,
                None => None,
            })
            .and_then(|media| match media.kind {
                Some(im_protocol::protocol::message_media::Kind::MessageMediaWebPage(inner)) => {
                    inner.webpage
                }
                _ => None,
            })
            .map(|page| summarize_web_page_result(page, has_result))
            .unwrap_or_else(|| empty_web_page_summary(has_result));
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize messages.getWebPagePreview summary: {}",
                    error
                ),
            )
        })
    })
}

fn get_onlines_promise(peer: PeerId) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let input_peer = to_protocol_chat_or_channel_input_peer(&peer, "peer")?;
        let session = runtime_account_session().await?;
        let response = session
            .messages_get_onlines(im_protocol::protocol::MessagesGetOnlinesRequest {
                peer: Some(input_peer),
            })
            .await
            .map_err(map_core_error)?;
        let summary = match response.result.and_then(|chat_onlines| chat_onlines.kind) {
            Some(im_protocol::protocol::chat_onlines::Kind::ChatOnlines(inner)) => {
                RawOnlinesSummary {
                    has_result: true,
                    onlines: inner.onlines,
                }
            }
            None => RawOnlinesSummary {
                has_result: false,
                onlines: 0,
            },
        };
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize messages.getOnlines summary: {}", error),
            )
        })
    })
}

fn get_emoji_url_promise(lang_code: String) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let normalized_lang_code = lang_code.trim().to_string();
        if normalized_lang_code.is_empty() {
            return Err(to_js_sdk_error("InvalidInput", "lang_code cannot be empty"));
        }
        let session = runtime_account_session().await?;
        let response = session
            .messages_get_emoji_url(im_protocol::protocol::MessagesGetEmojiUrlRequest {
                lang_code: normalized_lang_code,
            })
            .await
            .map_err(map_core_error)?;
        let summary = match response.result.and_then(|emoji_url| emoji_url.kind) {
            Some(im_protocol::protocol::emoji_url::Kind::EmojiUrl(inner)) => RawEmojiUrlSummary {
                has_result: true,
                url: inner.url,
            },
            None => RawEmojiUrlSummary {
                has_result: false,
                url: String::new(),
            },
        };
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize messages.getEmojiURL summary: {}",
                    error
                ),
            )
        })
    })
}

fn get_recent_locations_promise(peer: PeerId, limit: i32, hash: i64) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if limit <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "limit must be positive"));
        }
        let input_peer = to_protocol_chat_or_channel_input_peer(&peer, "peer")?;
        let session = runtime_account_session().await?;
        let response = session
            .messages_get_recent_locations(
                im_protocol::protocol::MessagesGetRecentLocationsRequest {
                    peer: Some(input_peer),
                    limit,
                    hash,
                },
            )
            .await
            .map_err(map_core_error)?;
        let summary = match response.result.and_then(|messages| messages.kind) {
            Some(im_protocol::protocol::messages_messages::Kind::MessagesMessages(inner)) => {
                RawMessagesSummary {
                    chat_count: inner.chats.len(),
                    count: inner.messages.len() as i32,
                    kind: "messages_messages".to_string(),
                    message_count: inner.messages.len(),
                    topic_count: inner.topics.len(),
                    user_count: inner.users.len(),
                }
            }
            Some(im_protocol::protocol::messages_messages::Kind::MessagesMessagesSlice(inner)) => {
                RawMessagesSummary {
                    chat_count: inner.chats.len(),
                    count: inner.count,
                    kind: "messages_messages_slice".to_string(),
                    message_count: inner.messages.len(),
                    topic_count: inner.topics.len(),
                    user_count: inner.users.len(),
                }
            }
            Some(im_protocol::protocol::messages_messages::Kind::MessagesChannelMessages(
                inner,
            )) => RawMessagesSummary {
                chat_count: inner.chats.len(),
                count: inner.count,
                kind: "messages_channel_messages".to_string(),
                message_count: inner.messages.len(),
                topic_count: inner.topics.len(),
                user_count: inner.users.len(),
            },
            Some(im_protocol::protocol::messages_messages::Kind::MessagesMessagesNotModified(
                inner,
            )) => RawMessagesSummary {
                chat_count: 0,
                count: inner.count,
                kind: "messages_messages_not_modified".to_string(),
                message_count: 0,
                topic_count: 0,
                user_count: 0,
            },
            None => RawMessagesSummary {
                chat_count: 0,
                count: 0,
                kind: "empty".to_string(),
                message_count: 0,
                topic_count: 0,
                user_count: 0,
            },
        };
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize messages.getRecentLocations summary: {}",
                    error
                ),
            )
        })
    })
}

fn get_peer_settings_promise(peer: PeerId) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let input_peer = to_protocol_chat_or_channel_input_peer(&peer, "peer")?;
        let session = runtime_account_session().await?;
        let response = session
            .messages_get_peer_settings(im_protocol::protocol::MessagesGetPeerSettingsRequest {
                peer: Some(input_peer),
            })
            .await
            .map_err(map_core_error)?;
        let summary = match response.result.and_then(|peer_settings| peer_settings.kind) {
            Some(im_protocol::protocol::messages_peer_settings::Kind::MessagesPeerSettings(
                inner,
            )) => {
                let settings_ctor = inner
                    .settings
                    .as_ref()
                    .and_then(|settings| settings.kind.as_ref())
                    .and_then(|settings_kind| match settings_kind {
                        im_protocol::protocol::peer_settings::Kind::PeerSettings(settings_ctor) => {
                            Some(settings_ctor)
                        }
                    });
                RawPeerSettingsSummary {
                    add_contact: settings_ctor
                        .and_then(|value| value.add_contact)
                        .unwrap_or(false),
                    autoarchived: settings_ctor
                        .and_then(|value| value.autoarchived)
                        .unwrap_or(false),
                    block_contact: settings_ctor
                        .and_then(|value| value.block_contact)
                        .unwrap_or(false),
                    business_bot_can_reply: settings_ctor
                        .and_then(|value| value.business_bot_can_reply)
                        .unwrap_or(false),
                    business_bot_paused: settings_ctor
                        .and_then(|value| value.business_bot_paused)
                        .unwrap_or(false),
                    has_result: true,
                    invite_members: settings_ctor
                        .and_then(|value| value.invite_members)
                        .unwrap_or(false),
                    need_contacts_exception: settings_ctor
                        .and_then(|value| value.need_contacts_exception)
                        .unwrap_or(false),
                    related_chats_count: inner.chats.len() as i32,
                    related_users_count: inner.users.len() as i32,
                    report_spam: settings_ctor
                        .and_then(|value| value.report_spam)
                        .unwrap_or(false),
                    request_chat_broadcast: settings_ctor
                        .and_then(|value| value.request_chat_broadcast)
                        .unwrap_or(false),
                    share_contact: settings_ctor
                        .and_then(|value| value.share_contact)
                        .unwrap_or(false),
                }
            }
            None => RawPeerSettingsSummary {
                add_contact: false,
                autoarchived: false,
                block_contact: false,
                business_bot_can_reply: false,
                business_bot_paused: false,
                has_result: false,
                invite_members: false,
                need_contacts_exception: false,
                related_chats_count: 0,
                related_users_count: 0,
                report_spam: false,
                request_chat_broadcast: false,
                share_contact: false,
            },
        };
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize messages.getPeerSettings summary: {}",
                    error
                ),
            )
        })
    })
}

fn get_pinned_dialogs_promise(folder_id: i32) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if folder_id < 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "folder_id cannot be negative",
            ));
        }
        let session = runtime_account_session().await?;
        let response = session
            .messages_get_pinned_dialogs(im_protocol::protocol::MessagesGetPinnedDialogsRequest {
                folder_id,
            })
            .await
            .map_err(map_core_error)?;
        let summary = match response.result.and_then(|dialogs| dialogs.kind) {
            Some(im_protocol::protocol::messages_peer_dialogs::Kind::MessagesPeerDialogs(
                inner,
            )) => RawPeerDialogsSummary {
                chat_count: inner.chats.len(),
                dialog_count: inner.dialogs.len(),
                kind: "messages_peer_dialogs".to_string(),
                message_count: inner.messages.len(),
                user_count: inner.users.len(),
            },
            None => RawPeerDialogsSummary {
                chat_count: 0,
                dialog_count: 0,
                kind: "empty".to_string(),
                message_count: 0,
                user_count: 0,
            },
        };
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize messages.getPinnedDialogs summary: {}",
                    error
                ),
            )
        })
    })
}

fn toggle_dialog_pin_promise(peer: PeerId, pinned: bool) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let dialog_peer = to_protocol_input_dialog_peer(&peer, "peer")?;
        let session = runtime_account_session().await?;
        let result = session
            .messages_toggle_dialog_pin(im_protocol::protocol::MessagesToggleDialogPinRequest {
                pinned: Some(pinned),
                peer: Some(dialog_peer),
            })
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn reorder_pinned_dialogs_promise(order: Vec<PeerId>, folder_id: i32, force: bool) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if folder_id < 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "folder_id cannot be negative",
            ));
        }
        if order.is_empty() && (!force || folder_id != 0) {
            return Err(to_js_sdk_error("InvalidInput", "order must not be empty"));
        }
        let mut normalized_order = Vec::with_capacity(order.len());
        for peer in &order {
            normalized_order.push(to_protocol_input_dialog_peer(peer, "order_peer")?);
        }
        let session = runtime_account_session().await?;
        if order.is_empty() && !session.supports_clearing_pinned_dialogs() {
            return Err(to_js_sdk_error("InvalidInput", "order must not be empty"));
        }
        let result = session
            .messages_reorder_pinned_dialogs(
                im_protocol::protocol::MessagesReorderPinnedDialogsRequest {
                    force: Some(force),
                    folder_id,
                    order: normalized_order,
                },
            )
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(result))
    })
}

fn unpin_all_messages_promise(
    peer: PeerId,
    top_msg_id: Option<i32>,
    saved_peer_id: Option<PeerId>,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let input_peer = to_protocol_chat_or_channel_input_peer(&peer, "peer")?;
        if let Some(top_msg_id) = top_msg_id {
            if top_msg_id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "top_msg_id must be positive when provided",
                ));
            }
        }
        let input_saved_peer_id = match saved_peer_id {
            Some(saved_peer_id) => Some(to_protocol_chat_or_channel_input_peer(
                &saved_peer_id,
                "saved_peer_id",
            )?),
            None => None,
        };
        let session = runtime_account_session().await?;
        let response = session
            .messages_unpin_all_messages(im_protocol::protocol::MessagesUnpinAllMessagesRequest {
                peer: Some(input_peer),
                top_msg_id,
                saved_peer_id: input_saved_peer_id,
            })
            .await
            .map_err(map_core_error)?;
        let summary = match response.result.and_then(|history| history.kind) {
            Some(
                im_protocol::protocol::messages_affected_history::Kind::MessagesAffectedHistory(
                    inner,
                ),
            ) => RawAffectedHistorySummary {
                kind: "messages_affected_history".to_string(),
                offset: inner.offset,
                pts: inner.pts,
                pts_count: inner.pts_count,
            },
            None => RawAffectedHistorySummary {
                kind: "empty".to_string(),
                offset: 0,
                pts: 0,
                pts_count: 0,
            },
        };
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!(
                    "failed to serialize messages.unpinAllMessages summary: {}",
                    error
                ),
            )
        })
    })
}

fn get_chat_list_summary_promise(page: i32, page_size: i32, query: Option<String>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if page <= 0 || page_size <= 0 {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "page/page_size must be positive",
            ));
        }
        if query
            .as_deref()
            .is_some_and(|value| value.trim().is_empty())
        {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "query cannot be empty string",
            ));
        }
        let session = runtime_account_session().await?;
        let summary = session
            .chat_get_list_summary(page, page_size, query)
            .await
            .map_err(map_core_error)?;
        to_js_value(&summary).map_err(|error| {
            to_js_sdk_error(
                "SerializationError",
                format!("failed to serialize chat list summary: {}", error),
            )
        })
    })
}

fn delete_chat_promise(chat_id: i64, hard_delete: Option<bool>) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if chat_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "chat_id must be positive"));
        }
        let session = runtime_account_session().await?;
        let deleted = session
            .chat_delete_by_id(chat_id, hard_delete)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(deleted))
    })
}

fn update_chat_settings_promise(
    chat_id: i64,
    title: Option<String>,
    description: Option<String>,
    mute: Option<bool>,
    pinned: Option<bool>,
    archived: Option<bool>,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        if chat_id <= 0 {
            return Err(to_js_sdk_error("InvalidInput", "chat_id must be positive"));
        }
        if title
            .as_deref()
            .is_some_and(|value| value.trim().is_empty())
            || description
                .as_deref()
                .is_some_and(|value| value.trim().is_empty())
        {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "title/description cannot be empty string",
            ));
        }
        let session = runtime_account_session().await?;
        let updated = session
            .chat_update_settings_simple(chat_id, title, description, mute, pinned, archived)
            .await
            .map_err(map_core_error)?;
        Ok(JsValue::from_bool(updated))
    })
}
