//! `message_ops_handlers` tests: send.

use super::*;

#[test]
fn messages_send_message_records_pts_changed_for_user_peer() {
    let updates_state = make_updates_state();
    let dialog_repo = Arc::new(StubDialogRepo::default());
    let handler = MessagesSendMessageHandler::new_with_manager(
        make_admin_log(),
        Arc::new(UpdatesManager::in_memory_legacy(updates_state.clone())),
        make_message_repo(),
        dialog_repo.clone(),
        Arc::new(StubChatParticipantRepo::default()),
    );
    let req = MessagesSendMessageRequest {
        no_webpage: None,
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_user(2)),
        reply_to: None,
        message: "hello".to_string(),
        random_id: 123,
        reply_markup: None,
        entities: vec![],
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesSendmessage as i32);

    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("send message should succeed");
    let decoded =
        MessagesSendMessageResponse::decode(encoded.as_slice()).expect("response should decode");
    let updates = decoded.result.expect("result should exist");
    let uk_updates::Kind::Updates(inner) = updates.kind.expect("updates should exist") else {
        panic!("unexpected updates kind");
    };
    assert_eq!(inner.updates.len(), 1);
    let update = inner.updates.first().expect("single update");
    match update.kind.as_ref() {
        Some(uk_update::Kind::UpdateNewMessage(inner)) => {
            let message = inner.message.as_ref().expect("message should exist");
            match message.kind.as_ref() {
                Some(uk_message::Kind::MessageZymix(payload)) => {
                    assert_eq!(payload.payload, "hello");
                    assert_eq!(payload.id, 1);
                }
                other => panic!("unexpected message kind: {:?}", other),
            }
        }
        other => panic!("unexpected update kind: {:?}", other),
    }

    let app_id = crate::config::get_default_app_id();
    let sender_dialog = dialog_repo
        .get_dialog(app_id, "user", 2)
        .expect("sender dialog lookup should succeed")
        .expect("sender dialog should exist");
    assert_eq!(sender_dialog.top_message, 1);
    assert_eq!(sender_dialog.read_inbox_max, 1);
    assert_eq!(sender_dialog.unread_count, 0);

    let recipient_dialog = dialog_repo
        .get_dialog(app_id, "user", 1)
        .expect("recipient dialog lookup should succeed")
        .expect("recipient dialog should exist");
    assert_eq!(recipient_dialog.top_message, 1);
    assert_eq!(recipient_dialog.read_inbox_max, 0);
    assert_eq!(recipient_dialog.unread_count, 1);
}

#[test]
fn messages_send_message_creates_core_observability_spans() {
    let updates_state = make_updates_state();
    let dialog_repo = Arc::new(StubDialogRepo::default());
    let handler = MessagesSendMessageHandler::new_with_manager(
        make_admin_log(),
        Arc::new(UpdatesManager::in_memory_legacy(updates_state)),
        make_message_repo(),
        dialog_repo,
        Arc::new(StubChatParticipantRepo::default()),
    );
    let req = MessagesSendMessageRequest {
        no_webpage: None,
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_user(2)),
        reply_to: None,
        message: "trace me".to_string(),
        random_id: 124,
        reply_markup: None,
        entities: vec![],
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };
    let capture = CaptureLayer::default();
    let subscriber = tracing_subscriber::registry().with(capture.clone());

    tracing::subscriber::with_default(subscriber, || {
        handler
            .handle(
                &context_for_user(1, ApiMethodId::ApiMessagesSendmessage as i32),
                &req.encode_to_vec(),
            )
            .expect("send message should succeed");
    });

    let auth_spans = capture.spans_named(AUTH_CHECK_SPAN);
    assert_eq!(auth_spans.len(), 1);
    assert_eq!(
        auth_spans[0].fields.get("auth.state").map(String::as_str),
        Some("authenticated")
    );
    assert_eq!(
        auth_spans[0].fields.get("status").map(String::as_str),
        Some("ok")
    );

    let route_spans = capture.spans_named(MESSAGE_ROUTE_SPAN);
    assert_eq!(route_spans.len(), 1);
    assert_eq!(
        route_spans[0].fields.get("chat.type").map(String::as_str),
        Some("private")
    );

    let update_write_spans = capture.spans_named(UPDATES_WRITE_SPAN);
    assert!(
        update_write_spans.len() >= 2,
        "sender and recipient PTS writes should both create updates.write spans"
    );
    assert!(update_write_spans.iter().all(|span| {
        !span.fields.contains_key("user_id") && !span.fields.contains_key("message_id")
    }));

    let persist_spans = capture.spans_named(MESSAGE_PERSIST_SPAN);
    assert_eq!(persist_spans.len(), 1);
    assert_eq!(
        persist_spans[0].fields.get("chat.type").map(String::as_str),
        Some("private")
    );
    assert_eq!(
        persist_spans[0]
            .fields
            .get("error.type")
            .map(String::as_str),
        Some("none")
    );
}

#[cfg(feature = "otel")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "slow: requires a live OTLP Collector; run explicitly with --ignored --exact"]
async fn messages_send_message_exports_live_im_trace() {
    use opentelemetry::trace::TracerProvider as _;
    use opentelemetry::KeyValue;
    use opentelemetry_otlp::{SpanExporter, WithExportConfig};
    use opentelemetry_sdk::{trace::SdkTracerProvider, Resource};
    use tracing_subscriber::EnvFilter;

    let endpoint = std::env::var("MP_LIVE_OTLP_TRACES_ENDPOINT")
        .unwrap_or_else(|_| "http://127.0.0.1:14319".to_string());
    let exporter = SpanExporter::builder()
        .with_tonic()
        .with_endpoint(endpoint)
        .build()
        .expect("live OTLP exporter should initialize");
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter)
        .with_resource(
            Resource::builder()
                .with_service_name("mp-server-live-im-send-message")
                .with_attributes([
                    KeyValue::new("service.namespace", "mp-platform"),
                    KeyValue::new("deployment.environment", "acceptance"),
                    KeyValue::new("lane", "business-im-send-message-live"),
                ])
                .build(),
        )
        .build();
    let tracer = provider.tracer("im-send-message-live");
    let subscriber = tracing_subscriber::registry()
        .with(EnvFilter::new("info,backend=info"))
        .with(tracing_opentelemetry::layer().with_tracer(tracer));

    let handler = MessagesSendMessageHandler::new_with_manager(
        make_admin_log(),
        Arc::new(UpdatesManager::in_memory_legacy(make_updates_state())),
        make_message_repo(),
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
    );
    let req = MessagesSendMessageRequest {
        peer: Some(make_input_peer_user(2)),
        message: "live trace acceptance".to_string(),
        random_id: 125,
        entities: vec![],
        ..Default::default()
    };

    tracing::subscriber::with_default(subscriber, || {
        let trace = tracing::info_span!("im.live.acceptance");
        let _guard = trace.enter();
        handler
            .handle(
                &context_for_user(1, ApiMethodId::ApiMessagesSendmessage as i32),
                &req.encode_to_vec(),
            )
            .expect("live sendMessage should succeed");
    });
    provider
        .force_flush()
        .expect("live IM spans should flush to the Collector");
    provider
        .shutdown()
        .expect("live IM tracer provider should shut down");
}

#[test]
fn messages_send_message_does_not_auto_archive_without_scoped_settings() {
    let updates_state = make_updates_state();
    let dialog_repo = Arc::new(StubDialogRepo::default());
    let contact_repo = Arc::new(StubContactRepo::default());
    let handler =
        MessagesSendMessageHandler::new_with_manager_contact_channel_participants_and_billing(
            make_admin_log(),
            Arc::new(UpdatesManager::in_memory_legacy(updates_state)),
            make_message_repo(),
            dialog_repo.clone(),
            Some(contact_repo),
            Arc::new(StubChatParticipantRepo::default()),
            None,
            Arc::new(NoOpBillingChecker),
        );
    let req = MessagesSendMessageRequest {
        no_webpage: None,
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_user(2)),
        reply_to: None,
        message: "archive me".to_string(),
        random_id: 1234,
        reply_markup: None,
        entities: vec![],
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };

    handler
        .handle(
            &context_for_user_with_app(1, 700, ApiMethodId::ApiMessagesSendmessage as i32),
            &req.encode_to_vec(),
        )
        .expect("send message should succeed");

    let recipient_dialog = dialog_repo
        .get_dialog_for_owner(700, Some(2), "user", 1)
        .expect("recipient dialog lookup should succeed")
        .expect("recipient dialog should exist");
    assert_eq!(recipient_dialog.folder_id, 0);

    let sender_dialog = dialog_repo
        .get_dialog_for_owner(700, Some(1), "user", 2)
        .expect("sender dialog lookup should succeed")
        .expect("sender dialog should exist");
    assert_eq!(sender_dialog.folder_id, 0);
}

#[test]
fn messages_send_message_auto_archive_preserves_existing_private_folder() {
    let updates_state = make_updates_state();
    let dialog_repo = Arc::new(StubDialogRepo::with_dialogs(vec![
        crate::repository::dialog_repository::DialogData {
            app_id: 701,
            owner_user_id: Some(2),
            peer_type: "user".to_string(),
            peer_id: 1,
            top_message: 10,
            read_inbox_max: 0,
            unread_count: 1,
            pts: 10,
            folder_id: 3,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 10,
        },
    ]));
    let contact_repo = Arc::new(StubContactRepo::default());
    let handler =
        MessagesSendMessageHandler::new_with_manager_contact_channel_participants_and_billing(
            make_admin_log(),
            Arc::new(UpdatesManager::in_memory_legacy(updates_state)),
            make_message_repo(),
            dialog_repo.clone(),
            Some(contact_repo),
            Arc::new(StubChatParticipantRepo::default()),
            None,
            Arc::new(NoOpBillingChecker),
        );
    let req = MessagesSendMessageRequest {
        no_webpage: None,
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_user(2)),
        reply_to: None,
        message: "keep folder".to_string(),
        random_id: 1235,
        reply_markup: None,
        entities: vec![],
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };

    handler
        .handle(
            &context_for_user_with_app(1, 701, ApiMethodId::ApiMessagesSendmessage as i32),
            &req.encode_to_vec(),
        )
        .expect("send message should succeed");

    let recipient_dialog = dialog_repo
        .get_dialog_for_owner(701, Some(2), "user", 1)
        .expect("recipient dialog lookup should succeed")
        .expect("recipient dialog should exist");
    assert_eq!(recipient_dialog.folder_id, 3);
    assert_eq!(recipient_dialog.unread_count, 2);
}

#[test]
fn messages_send_message_keeps_new_private_dialog_in_inbox_without_scoped_settings() {
    let updates_state = make_updates_state();
    let dialog_repo = Arc::new(StubDialogRepo::default());
    let contact_repo = Arc::new(StubContactRepo::default());
    let handler =
        MessagesSendMessageHandler::new_with_manager_contact_channel_participants_and_billing(
            make_admin_log(),
            Arc::new(UpdatesManager::in_memory_legacy(updates_state)),
            make_message_repo(),
            dialog_repo.clone(),
            Some(contact_repo),
            Arc::new(StubChatParticipantRepo::default()),
            None,
            Arc::new(NoOpBillingChecker),
        );
    let req = MessagesSendMessageRequest {
        no_webpage: None,
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_user(2)),
        reply_to: None,
        message: "contact stays inbox".to_string(),
        random_id: 1236,
        reply_markup: None,
        entities: vec![],
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };

    handler
        .handle(
            &context_for_user_with_app(1, 702, ApiMethodId::ApiMessagesSendmessage as i32),
            &req.encode_to_vec(),
        )
        .expect("send message should succeed");

    let recipient_dialog = dialog_repo
        .get_dialog_for_owner(702, Some(2), "user", 1)
        .expect("recipient dialog lookup should succeed")
        .expect("recipient dialog should exist");
    assert_eq!(recipient_dialog.folder_id, 0);
}

#[test]
fn messages_send_message_user_peer_non_default_app_is_visible_to_difference() {
    let updates_manager = make_updates_manager_with_new_backend();
    let dialog_repo = Arc::new(StubDialogRepo::default());
    let handler = MessagesSendMessageHandler::new_with_manager(
        make_admin_log(),
        Arc::clone(&updates_manager),
        make_message_repo(),
        dialog_repo,
        Arc::new(StubChatParticipantRepo::default()),
    );
    let app_id = 600_i64;
    let sender_user_id = 9001_i64;
    let recipient_user_id = 9002_i64;
    let req = MessagesSendMessageRequest {
        no_webpage: None,
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_user(recipient_user_id)),
        reply_to: None,
        message: "offline app scoped hello".to_string(),
        random_id: 991,
        reply_markup: None,
        entities: vec![],
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };

    handler
        .handle(
            &context_for_user_with_app(
                sender_user_id,
                app_id,
                ApiMethodId::ApiMessagesSendmessage as i32,
            ),
            &req.encode_to_vec(),
        )
        .expect("send message should succeed");

    let state = updates_manager.compute_get_state(app_id, recipient_user_id, 0);
    assert_eq!(
        state.pts, 1,
        "recipient app-scoped PTS must advance before getDifference"
    );

    let difference = updates_manager
        .compute_get_difference(
            app_id,
            recipient_user_id,
            0,
            &UpdatesGetDifferenceRequest {
                pts: 0,
                pts_limit: Some(10),
                pts_total_limit: Some(10),
                date: 0,
                qts: 0,
                qts_limit: None,
                ..Default::default()
            },
        )
        .expect("recipient getDifference should succeed");
    let other_updates = match difference.kind {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            inner.other_updates
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            inner.other_updates
        }
        other => panic!("unexpected difference kind: {:?}", other),
    };
    assert_eq!(other_updates.len(), 1);
    match other_updates[0].kind.as_ref() {
        Some(uk_update::Kind::UpdateNewMessage(inner)) => {
            assert_eq!(inner.pts, 1);
            let message = inner.message.as_ref().expect("message should exist");
            match message.kind.as_ref() {
                Some(uk_message::Kind::MessageZymix(payload)) => {
                    assert_eq!(payload.payload, "offline app scoped hello");
                    let Some(from_id) = payload.from_id.as_ref() else {
                        panic!("from_id should exist");
                    };
                    let Some(peer_id) = payload.peer_id.as_ref() else {
                        panic!("peer_id should exist");
                    };
                    let Some(peer::Kind::PeerUser(from_user)) = from_id.kind.as_ref() else {
                        panic!("from_id should be user peer");
                    };
                    let Some(peer::Kind::PeerUser(to_user)) = peer_id.kind.as_ref() else {
                        panic!("peer_id should be user peer");
                    };
                    assert_eq!(from_user.user_id, sender_user_id);
                    assert_eq!(to_user.user_id, sender_user_id);
                }
                other => panic!("unexpected message kind: {:?}", other),
            }
        }
        other => panic!("unexpected update kind in difference: {:?}", other),
    }
}

#[test]
fn messages_send_screenshot_notification_writes_service_updates_and_dialogs() {
    let updates_manager = make_updates_manager_with_new_backend();
    let dialog_repo = Arc::new(StubDialogRepo::default());
    let message_repo = make_message_repo();
    let handler = MessagesSendScreenshotNotificationHandler::new_with_manager(
        make_admin_log(),
        Arc::clone(&updates_manager),
        Arc::clone(&message_repo) as Arc<dyn MessageRepository>,
        dialog_repo.clone(),
        Arc::new(StubChatParticipantRepo::default()),
    );
    let app_id = 777_i64;
    let sender_user_id = 9101_i64;
    let recipient_user_id = 9102_i64;
    let req = MessagesSendScreenshotNotificationRequest {
        peer: Some(make_input_peer_user(recipient_user_id)),
        reply_to: Some(InputReplyTo {
            kind: Some(input_reply_to::Kind::InputReplyToMessage(
                InputReplyToMessageCtor {
                    reply_to_msg_id: 41,
                    top_msg_id: None,
                    reply_to_peer_id: None,
                    quote_text: None,
                    quote_entities: vec![],
                    quote_offset: None,
                    monoforum_peer_id: None,
                    todo_item_id: None,
                },
            )),
        }),
        random_id: 665544,
    };

    let encoded = handler
        .handle(
            &context_for_user_with_app(
                sender_user_id,
                app_id,
                ApiMethodId::ApiMessagesSendscreenshotnotification as i32,
            ),
            &req.encode_to_vec(),
        )
        .expect("screenshot notification should succeed");
    let decoded = MessagesSendScreenshotNotificationResponse::decode(encoded.as_slice())
        .expect("response should decode");
    let updates = decoded.result.expect("result should exist");
    let uk_updates::Kind::Updates(inner) = updates.kind.expect("updates should exist") else {
        panic!("unexpected updates kind");
    };
    assert_eq!(inner.updates.len(), 1);
    match inner.updates[0].kind.as_ref() {
        Some(uk_update::Kind::UpdateNewMessage(inner)) => {
            assert_eq!(inner.pts, 1);
            let message = inner.message.as_ref().expect("message should exist");
            match message.kind.as_ref() {
                Some(uk_message::Kind::MessageService(service)) => {
                    assert_eq!(service.id, 1);
                    let reply = service.reply_to.as_ref().expect("reply_to should exist");
                    let Some(message_reply_header::Kind::MessageReplyHeader(header)) =
                        reply.kind.as_ref()
                    else {
                        panic!("reply_to should be a message reply header");
                    };
                    assert_eq!(header.reply_to_msg_id, Some(41));
                    let action = service.action.as_ref().expect("action should exist");
                    assert!(
                        matches!(
                            action.kind.as_ref(),
                            Some(message_action::Kind::MessageActionScreenshotTaken(
                                MessageActionScreenshotTakenCtor {}
                            ))
                        ),
                        "expected screenshot taken service action"
                    );
                    let from_id = service.from_id.as_ref().expect("from_id should exist");
                    let peer_id = service.peer_id.as_ref().expect("peer_id should exist");
                    let Some(peer::Kind::PeerUser(from_user)) = from_id.kind.as_ref() else {
                        panic!("from_id should be a user peer");
                    };
                    let Some(peer::Kind::PeerUser(peer_user)) = peer_id.kind.as_ref() else {
                        panic!("peer_id should be a user peer");
                    };
                    assert_eq!(from_user.user_id, sender_user_id);
                    assert_eq!(peer_user.user_id, recipient_user_id);
                }
                other => panic!("unexpected message kind: {:?}", other),
            }
        }
        other => panic!("unexpected update kind: {:?}", other),
    }

    let sender_dialog = dialog_repo
        .get_dialog_for_owner(app_id, Some(sender_user_id), "user", recipient_user_id)
        .expect("sender dialog lookup should succeed")
        .expect("sender dialog should exist");
    assert_eq!(sender_dialog.top_message, 1);
    assert_eq!(sender_dialog.read_inbox_max, 1);
    assert_eq!(sender_dialog.unread_count, 0);

    let recipient_dialog = dialog_repo
        .get_dialog_for_owner(app_id, Some(recipient_user_id), "user", sender_user_id)
        .expect("recipient dialog lookup should succeed")
        .expect("recipient dialog should exist");
    assert_eq!(recipient_dialog.top_message, 1);
    assert_eq!(recipient_dialog.read_inbox_max, 0);
    assert_eq!(recipient_dialog.unread_count, 1);

    let stored_message = block_on_repo(message_repo.find_latest_by_target_for_app(
        app_id,
        "user",
        &recipient_user_id.to_string(),
        1,
    ))
    .expect("recipient-targeted message lookup should succeed");
    assert_eq!(stored_message.len(), 1);
    let stored_message = &stored_message[0];
    assert_eq!(stored_message.sender_id, sender_user_id);
    assert_eq!(stored_message.target_type, "user");
    assert_eq!(stored_message.target_id.as_deref(), Some("9102"));
    assert_eq!(stored_message.message_type, "service");
    let metadata = stored_message
        .metadata
        .as_ref()
        .expect("service message metadata should exist");
    assert_eq!(
        metadata
            .get("protocol_sender_id")
            .and_then(|value| value.as_i64()),
        Some(sender_user_id)
    );
    assert_eq!(
        metadata
            .get("protocol_peer_type")
            .and_then(|value| value.as_str()),
        Some("user")
    );
    assert_eq!(
        metadata
            .get("protocol_peer_id")
            .and_then(|value| value.as_i64()),
        Some(recipient_user_id)
    );
    assert_eq!(
        metadata
            .get("protocol_message_id")
            .and_then(|value| value.as_i64()),
        Some(1)
    );

    let difference = updates_manager
        .compute_get_difference(
            app_id,
            recipient_user_id,
            0,
            &UpdatesGetDifferenceRequest {
                pts: 0,
                pts_limit: Some(10),
                pts_total_limit: Some(10),
                date: 0,
                qts: 0,
                qts_limit: None,
                ..Default::default()
            },
        )
        .expect("recipient getDifference should succeed");
    let other_updates = match difference.kind {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            inner.other_updates
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            inner.other_updates
        }
        other => panic!("unexpected difference kind: {:?}", other),
    };
    assert_eq!(other_updates.len(), 1);
    match other_updates[0].kind.as_ref() {
        Some(uk_update::Kind::UpdateNewMessage(inner)) => {
            let message = inner.message.as_ref().expect("message should exist");
            match message.kind.as_ref() {
                Some(uk_message::Kind::MessageService(service)) => {
                    let reply = service.reply_to.as_ref().expect("reply_to should exist");
                    let Some(message_reply_header::Kind::MessageReplyHeader(header)) =
                        reply.kind.as_ref()
                    else {
                        panic!("reply_to should be a message reply header");
                    };
                    assert_eq!(header.reply_to_msg_id, Some(41));
                    let action = service.action.as_ref().expect("action should exist");
                    assert!(
                        matches!(
                            action.kind.as_ref(),
                            Some(message_action::Kind::MessageActionScreenshotTaken(
                                MessageActionScreenshotTakenCtor {}
                            ))
                        ),
                        "expected recipient service action"
                    );
                }
                other => panic!("unexpected message kind in difference: {:?}", other),
            }
        }
        other => panic!("unexpected update kind in difference: {:?}", other),
    }
}

#[test]
fn messages_send_message_chat_peer_delivers_to_other_members() {
    let updates_state = make_updates_state();
    let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(updates_state.clone()));
    let dialog_repo = Arc::new(StubDialogRepo::default());
    let dialog_repo_trait: Arc<dyn DialogRepository> = dialog_repo.clone();
    let app_id = 600_i64;
    let chat_id = 701_i64;
    let chat_participant_repo: Arc<dyn ChatParticipantRepository> =
        Arc::new(StubChatParticipantRepo {
            by_chat: RwLock::new(HashMap::from([(
                chat_id,
                vec![
                    ChatParticipantEntity {
                        chat_id,
                        user_id: 1,
                        role: ParticipantRole::Creator,
                        admin_rights: 0,
                        banned_rights: 0,
                        inviter_id: None,
                        joined_at: Utc::now(),
                    },
                    ChatParticipantEntity {
                        chat_id,
                        user_id: 2,
                        role: ParticipantRole::Member,
                        admin_rights: 0,
                        banned_rights: 0,
                        inviter_id: Some(1),
                        joined_at: Utc::now(),
                    },
                    ChatParticipantEntity {
                        chat_id,
                        user_id: 3,
                        role: ParticipantRole::Member,
                        admin_rights: 0,
                        banned_rights: 0,
                        inviter_id: Some(1),
                        joined_at: Utc::now(),
                    },
                ],
            )])),
        });
    let handler = MessagesSendMessageHandler::new_with_manager(
        make_admin_log(),
        Arc::clone(&updates_manager),
        make_message_repo(),
        dialog_repo_trait,
        chat_participant_repo,
    );
    let req = MessagesSendMessageRequest {
        no_webpage: None,
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_chat(chat_id)),
        reply_to: None,
        message: "group hello".to_string(),
        random_id: 778899,
        reply_markup: None,
        entities: vec![],
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };
    let context = context_for_user_with_app(1, app_id, ApiMethodId::ApiMessagesSendmessage as i32);

    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("send message should succeed");
    let decoded =
        MessagesSendMessageResponse::decode(encoded.as_slice()).expect("response should decode");
    let updates = decoded.result.expect("result should exist");
    let uk_updates::Kind::Updates(inner) = updates.kind.expect("updates should exist") else {
        panic!("unexpected updates kind");
    };
    assert_eq!(inner.updates.len(), 1);
    match inner.updates[0].kind.as_ref() {
        Some(uk_update::Kind::UpdateNewMessage(inner)) => {
            let message = inner.message.as_ref().expect("message should exist");
            match message.kind.as_ref() {
                Some(uk_message::Kind::MessageZymix(payload)) => {
                    assert_eq!(payload.payload, "group hello");
                    assert_eq!(payload.id, 1);
                    let peer = payload.peer_id.as_ref().expect("peer should exist");
                    let Some(peer::Kind::PeerChat(chat)) = peer.kind.as_ref() else {
                        panic!("expected chat peer");
                    };
                    assert_eq!(chat.chat_id, chat_id);
                }
                other => panic!("unexpected message kind: {:?}", other),
            }
        }
        other => panic!("unexpected update kind: {:?}", other),
    }

    let sender_dialog = dialog_repo
        .get_dialog_for_owner(app_id, Some(1), "chat", chat_id)
        .expect("sender dialog lookup should succeed")
        .expect("sender dialog should exist");
    assert_eq!(sender_dialog.top_message, 1);
    assert_eq!(sender_dialog.read_inbox_max, 1);
    assert_eq!(sender_dialog.unread_count, 0);

    let recipient_dialog = dialog_repo
        .get_dialog_for_owner(app_id, Some(2), "chat", chat_id)
        .expect("recipient dialog lookup should succeed")
        .expect("recipient dialog should exist");
    assert_eq!(recipient_dialog.top_message, 1);
    assert_eq!(recipient_dialog.read_inbox_max, 0);
    assert_eq!(recipient_dialog.unread_count, 1);

    let difference = updates_manager
        .compute_get_difference(
            app_id,
            2,
            9,
            &UpdatesGetDifferenceRequest {
                pts: 0,
                pts_limit: None,
                pts_total_limit: None,
                date: 0,
                qts: 0,
                qts_limit: None,
                ..Default::default()
            },
        )
        .expect("recipient getDifference should succeed");
    let other_updates = match difference.kind {
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifference(inner)) => {
            inner.other_updates
        }
        Some(im_protocol::protocol::updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
            inner.other_updates
        }
        other => panic!("unexpected difference kind: {:?}", other),
    };
    assert_eq!(other_updates.len(), 1);
    match other_updates[0].kind.as_ref() {
        Some(uk_update::Kind::UpdateNewMessage(inner)) => {
            let message = inner.message.as_ref().expect("message should exist");
            match message.kind.as_ref() {
                Some(uk_message::Kind::MessageZymix(payload)) => {
                    assert_eq!(payload.payload, "group hello");
                    let peer = payload.peer_id.as_ref().expect("peer should exist");
                    let Some(peer::Kind::PeerChat(chat)) = peer.kind.as_ref() else {
                        panic!("expected chat peer");
                    };
                    assert_eq!(chat.chat_id, chat_id);
                }
                other => panic!("unexpected message kind: {:?}", other),
            }
        }
        other => panic!("unexpected update kind in difference: {:?}", other),
    }

    let bus = updates_manager
        .basu_event_bus()
        .expect("default manager should have basu event bus");
    let events = bus.poll_batch(16).expect("poll basu batch");
    let mut recipient_write_seen = false;
    for event in events {
        if let crate::updates::types::UpdatesEvent::WritePts(message) = event {
            if message.app_id == app_id && message.user_id == 2 {
                recipient_write_seen = true;
                assert_eq!(
                    message.device_id, 0,
                    "chat recipient pts write must target all recipient devices"
                );
            }
        }
    }
    assert!(
        recipient_write_seen,
        "expected recipient pts write event for chat fanout"
    );
}

#[test]
fn messages_send_message_chat_peer_updates_recipient_dialog_snapshot() {
    let updates_manager = make_updates_manager();
    let dialog_repo = Arc::new(StubDialogRepo::default());
    let dialog_repo_trait: Arc<dyn DialogRepository> = dialog_repo.clone();
    let app_id = 601_i64;
    let chat_id = 702_i64;
    let chat_participant_repo: Arc<dyn ChatParticipantRepository> =
        Arc::new(StubChatParticipantRepo {
            by_chat: RwLock::new(HashMap::from([(
                chat_id,
                vec![
                    ChatParticipantEntity {
                        chat_id,
                        user_id: 1,
                        role: ParticipantRole::Creator,
                        admin_rights: 0,
                        banned_rights: 0,
                        inviter_id: None,
                        joined_at: Utc::now(),
                    },
                    ChatParticipantEntity {
                        chat_id,
                        user_id: 2,
                        role: ParticipantRole::Member,
                        admin_rights: 0,
                        banned_rights: 0,
                        inviter_id: Some(1),
                        joined_at: Utc::now(),
                    },
                ],
            )])),
        });
    let handler = MessagesSendMessageHandler::new_with_manager(
        make_admin_log(),
        updates_manager,
        make_message_repo(),
        dialog_repo_trait,
        chat_participant_repo,
    );
    let req = MessagesSendMessageRequest {
        no_webpage: None,
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_chat(chat_id)),
        reply_to: None,
        message: "group dialog snapshot".to_string(),
        random_id: 778900,
        reply_markup: None,
        entities: vec![],
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };

    handler
        .handle(
            &context_for_user_with_app(1, app_id, ApiMethodId::ApiMessagesSendmessage as i32),
            &req.encode_to_vec(),
        )
        .expect("send message should succeed");

    let recipient_dialog = dialog_repo
        .list_all_dialogs_for_owner(app_id, 2, 0, 10)
        .expect("recipient dialog list should succeed")
        .into_iter()
        .find(|dialog| dialog.peer_type == "chat" && dialog.peer_id == chat_id)
        .expect("recipient chat dialog should exist");
    assert_eq!(recipient_dialog.top_message, 1);
    assert_eq!(recipient_dialog.read_inbox_max, 0);
    assert_eq!(recipient_dialog.unread_count, 1);

    let sender_dialog = dialog_repo
        .list_all_dialogs_for_owner(app_id, 1, 0, 10)
        .expect("sender dialog list should succeed")
        .into_iter()
        .find(|dialog| dialog.peer_type == "chat" && dialog.peer_id == chat_id)
        .expect("sender chat dialog should exist");
    assert_eq!(sender_dialog.top_message, 1);
    assert_eq!(sender_dialog.read_inbox_max, 1);
    assert_eq!(sender_dialog.unread_count, 0);
}

#[test]
fn messages_send_message_records_channel_too_long_for_channel_peer() {
    let handler = MessagesSendMessageHandler::new_with_manager(
        make_admin_log(),
        make_updates_manager(),
        make_message_repo(),
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
    );
    let req = MessagesSendMessageRequest {
        no_webpage: None,
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
                channel_id: 100,
                access_hash: 0,
                app_id: None,
            })),
        }),
        reply_to: None,
        message: "channel message".to_string(),
        random_id: 456,
        reply_markup: None,
        entities: vec![],
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesSendmessage as i32);

    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("send message should succeed");
    let decoded =
        MessagesSendMessageResponse::decode(encoded.as_slice()).expect("response should decode");
    let updates = decoded.result.expect("result should exist");
    let uk_updates::Kind::Updates(inner) = updates.kind.expect("updates should exist") else {
        panic!("unexpected updates kind");
    };
    assert_eq!(inner.updates.len(), 1);
    let update = inner.updates.first().expect("single update");
    match update.kind.as_ref() {
        Some(uk_update::Kind::UpdateChannelTooLong(UpdateChannelTooLongCtor {
            channel_id,
            ..
        })) => assert_eq!(*channel_id, 100),
        other => panic!("unexpected update kind: {:?}", other),
    }
}

#[test]
fn messages_send_message_channel_peer_updates_participant_dialog_snapshot() {
    let app_id = 602_i64;
    let channel_id = 703_i64;
    let now = Utc::now();
    let (chat_repo, chat_participant_repo, connection_manager, contact_repo) =
        make_status_dependencies(1, vec![], vec![]);
    let channel_repo: Arc<dyn ChannelRepository> = Arc::new(StubChannelRepo::default());
    let channel_participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::with_participants(vec![
            ChannelParticipantEntity {
                channel_id,
                user_id: 1,
                role: ChannelParticipantRole::Creator,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: now,
                banned_until: None,
            },
            ChannelParticipantEntity {
                channel_id,
                user_id: 2,
                role: ChannelParticipantRole::Subscriber,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: Some(1),
                joined_at: now,
                banned_until: None,
            },
        ]));
    let dialog_repo = Arc::new(StubDialogRepo::default());
    let dialog_repo_trait: Arc<dyn DialogRepository> = dialog_repo.clone();
    let user_repo = make_user_repo_with_mapping(&connection_manager, 1, "user_1", None);
    let entries = register_message_op_handlers_with_manager(
        make_admin_log(),
        make_updates_manager(),
        make_feed_repo(),
        make_message_repo(),
        chat_repo,
        chat_participant_repo,
        channel_repo,
        channel_participant_repo,
        connection_manager,
        contact_repo,
        user_repo,
        dialog_repo_trait,
        mapped_tenant_app_mappings(),
    );
    let (_, handler) = entries
        .iter()
        .find(|(meta, _)| meta.name == "messages.sendMessage")
        .expect("messages.sendMessage should be registered");
    let req = MessagesSendMessageRequest {
        no_webpage: None,
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_channel(channel_id)),
        reply_to: None,
        message: "channel dialog snapshot".to_string(),
        random_id: 778901,
        reply_markup: None,
        entities: vec![],
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };

    handler
        .handle(
            &context_for_user_with_app(1, app_id, ApiMethodId::ApiMessagesSendmessage as i32),
            &req.encode_to_vec(),
        )
        .expect("send channel message should succeed");

    let sender_dialog = dialog_repo
        .get_dialog_for_owner(app_id, Some(1), "channel", channel_id)
        .expect("sender dialog lookup should succeed")
        .expect("sender channel dialog should exist");
    assert_eq!(sender_dialog.top_message, 1);
    assert_eq!(sender_dialog.read_inbox_max, 1);
    assert_eq!(sender_dialog.unread_count, 0);

    let recipient_dialog = dialog_repo
        .get_dialog_for_owner(app_id, Some(2), "channel", channel_id)
        .expect("recipient dialog lookup should succeed")
        .expect("recipient channel dialog should exist");
    assert_eq!(recipient_dialog.top_message, 1);
    assert_eq!(recipient_dialog.read_inbox_max, 0);
    assert_eq!(recipient_dialog.unread_count, 1);
}

#[test]
fn messages_send_message_billing_quota_denied_then_recovers_after_quota_update() {
    let app_id = 91001;
    let billing_service = Arc::new(BillingService::new(BillingQuotaConfig::default()));
    billing_service.set_quota(
        app_id,
        BillingQuotaConfig {
            message_per_minute: 1,
            ..Default::default()
        },
    );
    let billing_checker = Arc::new(InMemoryBillingChecker::new(billing_service.clone()));

    let handler = MessagesSendMessageHandler::new_with_manager_and_billing(
        make_admin_log(),
        make_updates_manager(),
        make_message_repo(),
        Arc::new(StubDialogRepo::default()),
        Arc::new(StubChatParticipantRepo::default()),
        billing_checker,
    );
    let context = context_for_user_with_app(1, app_id, ApiMethodId::ApiMessagesSendmessage as i32);

    let make_req = |random_id: i64, message: &str| MessagesSendMessageRequest {
        no_webpage: None,
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_user(2)),
        reply_to: None,
        message: message.to_string(),
        random_id,
        reply_markup: None,
        entities: vec![],
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };

    let first = handler.handle(&context, &make_req(1001, "first").encode_to_vec());
    assert!(first.is_ok(), "first send should pass under quota");

    let denied = handler
        .handle(&context, &make_req(1002, "second").encode_to_vec())
        .expect_err("second send should be denied by quota");
    assert!(matches!(denied, ProtocolError::RpcError { code: 429, .. }));

    billing_service.set_quota(
        app_id,
        BillingQuotaConfig {
            message_per_minute: 3,
            ..Default::default()
        },
    );

    let recovered = handler.handle(&context, &make_req(1003, "third").encode_to_vec());
    assert!(
        recovered.is_ok(),
        "send should recover after increasing quota: {:?}",
        recovered
    );
}

#[test]
fn messages_send_media_requires_media() {
    let handler = MessagesSendMediaHandler::new_with_manager(
        make_admin_log(),
        make_updates_manager(),
        make_feed_repo(),
        make_message_repo(),
        Arc::new(StubDialogRepo::default()),
    );
    let req = MessagesSendMediaRequest {
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_user(2)),
        reply_to: None,
        media: None,
        message: String::new(),
        random_id: 999,
        reply_markup: None,
        entities: vec![],
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesSendmedia as i32);

    let err = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("send media without media should fail");
    match err {
        ProtocolError::RpcError { code, message } => {
            assert_eq!(code, 400);
            assert_eq!(message, "media is required");
        }
        other => panic!("unexpected error: {:?}", other),
    }
}

#[test]
fn messages_send_media_auto_binds_feed_for_channel_peer() {
    let feed_repo = make_feed_repo();
    let feed_repo_trait: Arc<dyn FeedInteractionRepository> = feed_repo.clone();
    let handler = MessagesSendMediaHandler::new_with_manager(
        make_admin_log(),
        make_updates_manager(),
        feed_repo_trait,
        make_message_repo(),
        Arc::new(StubDialogRepo::default()),
    );
    let req = MessagesSendMediaRequest {
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
                channel_id: 300,
                access_hash: 0,
                app_id: None,
            })),
        }),
        reply_to: None,
        media: Some(InputMedia {
            kind: Some(input_media::Kind::InputMediaFeed(InputMediaFeedCtor {
                feed_id: "feed-auto-bind".to_string(),
                content_kind: 0,
                title: None,
                summary: None,
                source_ref: Some(FeedSourceRef {
                    source_channel_id: Some(101),
                    source_message_id: Some(202),
                }),
                payload: None,
            })),
        }),
        message: "feed post".to_string(),
        random_id: 10001,
        reply_markup: None,
        entities: vec![],
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesSendmedia as i32);

    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("send media should succeed");
    let decoded =
        MessagesSendMediaResponse::decode(encoded.as_slice()).expect("response should decode");
    let updates = decoded.result.expect("result should exist");
    let uk_updates::Kind::Updates(inner) = updates.kind.expect("updates should exist") else {
        panic!("unexpected updates kind");
    };
    assert_eq!(inner.updates.len(), 1);

    let bound = feed_repo
        .message_refs
        .read()
        .expect("lock poisoned")
        .get(&(300, 1))
        .cloned()
        .expect("feed binding should exist");
    assert_eq!(bound.feed_id, "feed-auto-bind");
    assert_eq!(bound.source_channel_id, Some(101));
    assert_eq!(bound.source_message_id, Some(202));
}

#[test]
fn messages_send_media_creates_dialogs_for_user_peer() {
    let updates_state = make_updates_state();
    let dialog_repo = Arc::new(StubDialogRepo::default());
    let handler = MessagesSendMediaHandler::new_with_manager(
        make_admin_log(),
        Arc::new(UpdatesManager::in_memory_legacy(updates_state)),
        make_feed_repo(),
        make_message_repo(),
        dialog_repo.clone(),
    );
    let req = MessagesSendMediaRequest {
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_user(2)),
        reply_to: None,
        media: Some(InputMedia {
            kind: Some(input_media::Kind::InputMediaFeed(InputMediaFeedCtor {
                feed_id: "feed-direct-media".to_string(),
                content_kind: 0,
                title: None,
                summary: None,
                source_ref: None,
                payload: None,
            })),
        }),
        message: "photo".to_string(),
        random_id: 4242,
        reply_markup: None,
        entities: vec![],
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesSendmedia as i32);

    handler
        .handle(&context, &req.encode_to_vec())
        .expect("send media should succeed");

    let app_id = crate::config::get_default_app_id();
    let sender_dialog = dialog_repo
        .get_dialog(app_id, "user", 2)
        .expect("sender dialog lookup should succeed")
        .expect("sender dialog should exist");
    assert_eq!(sender_dialog.read_inbox_max, 1);
    assert_eq!(sender_dialog.unread_count, 0);

    let recipient_dialog = dialog_repo
        .get_dialog(app_id, "user", 1)
        .expect("recipient dialog lookup should succeed")
        .expect("recipient dialog should exist");
    assert_eq!(recipient_dialog.unread_count, 1);
}

#[test]
fn messages_send_media_chat_peer_updates_recipient_dialog_snapshot() {
    let updates_manager = make_updates_manager();
    let dialog_repo = Arc::new(StubDialogRepo::default());
    let dialog_repo_trait: Arc<dyn DialogRepository> = dialog_repo.clone();
    let app_id = 602_i64;
    let chat_id = 703_i64;
    let chat_participant_repo: Arc<dyn ChatParticipantRepository> =
        Arc::new(StubChatParticipantRepo {
            by_chat: RwLock::new(HashMap::from([(
                chat_id,
                vec![
                    ChatParticipantEntity {
                        chat_id,
                        user_id: 1,
                        role: ParticipantRole::Creator,
                        admin_rights: 0,
                        banned_rights: 0,
                        inviter_id: None,
                        joined_at: Utc::now(),
                    },
                    ChatParticipantEntity {
                        chat_id,
                        user_id: 2,
                        role: ParticipantRole::Member,
                        admin_rights: 0,
                        banned_rights: 0,
                        inviter_id: Some(1),
                        joined_at: Utc::now(),
                    },
                ],
            )])),
        });
    let handler = MessagesSendMediaHandler::new_with_manager_and_chat_participants(
        make_admin_log(),
        updates_manager,
        make_feed_repo(),
        make_message_repo(),
        dialog_repo_trait,
        chat_participant_repo,
    );
    let req = MessagesSendMediaRequest {
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_chat(chat_id)),
        reply_to: None,
        media: Some(InputMedia {
            kind: Some(input_media::Kind::InputMediaFeed(InputMediaFeedCtor {
                feed_id: "chat-media-dialog".to_string(),
                content_kind: 0,
                title: None,
                summary: None,
                source_ref: None,
                payload: None,
            })),
        }),
        message: "photo".to_string(),
        random_id: 779001,
        reply_markup: None,
        entities: vec![],
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };

    handler
        .handle(
            &context_for_user_with_app(1, app_id, ApiMethodId::ApiMessagesSendmedia as i32),
            &req.encode_to_vec(),
        )
        .expect("send media should succeed");

    let recipient_dialog = dialog_repo
        .list_all_dialogs_for_owner(app_id, 2, 0, 10)
        .expect("recipient dialog list should succeed")
        .into_iter()
        .find(|dialog| dialog.peer_type == "chat" && dialog.peer_id == chat_id)
        .expect("recipient chat dialog should exist");
    assert_eq!(recipient_dialog.top_message, 1);
    assert_eq!(recipient_dialog.read_inbox_max, 0);
    assert_eq!(recipient_dialog.unread_count, 1);

    let sender_dialog = dialog_repo
        .list_all_dialogs_for_owner(app_id, 1, 0, 10)
        .expect("sender dialog list should succeed")
        .into_iter()
        .find(|dialog| dialog.peer_type == "chat" && dialog.peer_id == chat_id)
        .expect("sender chat dialog should exist");
    assert_eq!(sender_dialog.top_message, 1);
    assert_eq!(sender_dialog.read_inbox_max, 1);
    assert_eq!(sender_dialog.unread_count, 0);
}

#[test]
fn messages_send_media_channel_peer_updates_participant_dialog_snapshot() {
    let app_id = 604_i64;
    let channel_id = 705_i64;
    let now = Utc::now();
    let (chat_repo, chat_participant_repo, connection_manager, contact_repo) =
        make_status_dependencies(1, vec![], vec![]);
    let channel_repo: Arc<dyn ChannelRepository> = Arc::new(StubChannelRepo::default());
    let channel_participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::with_participants(vec![
            ChannelParticipantEntity {
                channel_id,
                user_id: 1,
                role: ChannelParticipantRole::Creator,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: now,
                banned_until: None,
            },
            ChannelParticipantEntity {
                channel_id,
                user_id: 2,
                role: ChannelParticipantRole::Subscriber,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: Some(1),
                joined_at: now,
                banned_until: None,
            },
        ]));
    let dialog_repo = Arc::new(StubDialogRepo::default());
    let dialog_repo_trait: Arc<dyn DialogRepository> = dialog_repo.clone();
    let user_repo = make_user_repo_with_mapping(&connection_manager, 1, "user_1", None);
    let entries = register_message_op_handlers_with_manager(
        make_admin_log(),
        make_updates_manager(),
        make_feed_repo(),
        make_message_repo(),
        chat_repo,
        chat_participant_repo,
        channel_repo,
        channel_participant_repo,
        connection_manager,
        contact_repo,
        user_repo,
        dialog_repo_trait,
        mapped_tenant_app_mappings(),
    );
    let (_, handler) = entries
        .iter()
        .find(|(meta, _)| meta.name == "messages.sendMedia")
        .expect("messages.sendMedia should be registered");
    let req = MessagesSendMediaRequest {
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_channel(channel_id)),
        reply_to: None,
        media: Some(InputMedia {
            kind: Some(input_media::Kind::InputMediaFeed(InputMediaFeedCtor {
                feed_id: "channel-media-dialog".to_string(),
                content_kind: 0,
                title: None,
                summary: None,
                source_ref: None,
                payload: None,
            })),
        }),
        message: "channel photo".to_string(),
        random_id: 779201,
        reply_markup: None,
        entities: vec![],
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };

    handler
        .handle(
            &context_for_user_with_app(1, app_id, ApiMethodId::ApiMessagesSendmedia as i32),
            &req.encode_to_vec(),
        )
        .expect("send channel media should succeed");

    let sender_dialog = dialog_repo
        .get_dialog_for_owner(app_id, Some(1), "channel", channel_id)
        .expect("sender dialog lookup should succeed")
        .expect("sender channel dialog should exist");
    assert_eq!(sender_dialog.top_message, 1);
    assert_eq!(sender_dialog.read_inbox_max, 1);
    assert_eq!(sender_dialog.unread_count, 0);

    let recipient_dialog = dialog_repo
        .get_dialog_for_owner(app_id, Some(2), "channel", channel_id)
        .expect("recipient dialog lookup should succeed")
        .expect("recipient channel dialog should exist");
    assert_eq!(recipient_dialog.top_message, 1);
    assert_eq!(recipient_dialog.read_inbox_max, 0);
    assert_eq!(recipient_dialog.unread_count, 1);
}

#[test]
fn messages_send_media_persists_media_encryption_metadata() {
    let message_repo = make_message_repo();
    let message_repo_trait: Arc<dyn MessageRepository> = message_repo.clone();
    let handler = MessagesSendMediaHandler::new_with_manager(
        make_admin_log(),
        make_updates_manager(),
        make_feed_repo(),
        message_repo_trait,
        Arc::new(StubDialogRepo::default()),
    );
    let payload = serde_json::json!({
        "file_id": "rpc-file-001",
        "encrypt_type": 2,
        "encryption_key": "base64-media-key"
    })
    .to_string()
    .into_bytes();
    let req = MessagesSendMediaRequest {
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_user(2)),
        reply_to: None,
        media: Some(InputMedia {
            kind: Some(input_media::Kind::InputMediaFeed(InputMediaFeedCtor {
                feed_id: "feed-media-meta".to_string(),
                content_kind: 0,
                title: None,
                summary: None,
                source_ref: None,
                payload: Some(payload),
            })),
        }),
        message: "encrypted-media".to_string(),
        random_id: 812345,
        reply_markup: None,
        entities: vec![],
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesSendmedia as i32);

    handler
        .handle(&context, &req.encode_to_vec())
        .expect("send media should succeed");

    let messages = message_repo
        .by_id
        .read()
        .expect("lock poisoned")
        .values()
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(messages.len(), 1, "expected one persisted message");

    let metadata = messages[0]
        .metadata
        .as_ref()
        .expect("message metadata should exist");
    let media = metadata
        .get("media")
        .and_then(|value| value.as_object())
        .expect("media metadata should exist");
    assert_eq!(
        media.get("file_id").and_then(|value| value.as_str()),
        Some("rpc-file-001")
    );
    assert_eq!(
        media.get("encrypt_type").and_then(|value| value.as_i64()),
        Some(2)
    );
    assert_eq!(
        media.get("encryption_key").and_then(|value| value.as_str()),
        Some("base64-media-key")
    );
}

#[test]
fn messages_send_multi_media_method_id() {
    let handler = MessagesSendMultiMediaHandler::new_with_manager(
        make_admin_log(),
        make_updates_manager(),
        make_feed_repo(),
        make_message_repo(),
        Arc::new(StubDialogRepo::default()),
    );
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesSendmultimedia as i32
    );
}

#[test]
fn messages_send_multi_media_requires_items() {
    let handler = MessagesSendMultiMediaHandler::new_with_manager(
        make_admin_log(),
        make_updates_manager(),
        make_feed_repo(),
        make_message_repo(),
        Arc::new(StubDialogRepo::default()),
    );
    let req = MessagesSendMultiMediaRequest {
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_user(2)),
        reply_to: None,
        multi_media: vec![],
        schedule_date: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesSendmultimedia as i32);

    let err = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("send multi media without items should fail");
    match err {
        ProtocolError::RpcError { code, message } => {
            assert_eq!(code, 400);
            assert_eq!(message, "multi_media is required");
        }
        other => panic!("unexpected error: {:?}", other),
    }
}

#[test]
fn messages_send_multi_media_auto_binds_feed_for_channel_peer() {
    let feed_repo = make_feed_repo();
    let feed_repo_trait: Arc<dyn FeedInteractionRepository> = feed_repo.clone();
    let handler = MessagesSendMultiMediaHandler::new_with_manager(
        make_admin_log(),
        make_updates_manager(),
        feed_repo_trait,
        make_message_repo(),
        Arc::new(StubDialogRepo::default()),
    );
    let req = MessagesSendMultiMediaRequest {
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
                channel_id: 330,
                access_hash: 0,
                app_id: None,
            })),
        }),
        reply_to: None,
        multi_media: vec![
            make_input_single_media_feed("feed-multi-1", 90001),
            make_input_single_media_feed("feed-multi-2", 90002),
        ],
        schedule_date: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesSendmultimedia as i32);

    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("send multi media should succeed");
    let decoded =
        MessagesSendMultiMediaResponse::decode(encoded.as_slice()).expect("response should decode");
    let updates = decoded.result.expect("result should exist");
    let uk_updates::Kind::Updates(inner) = updates.kind.expect("updates should exist") else {
        panic!("unexpected updates kind");
    };
    assert_eq!(inner.updates.len(), 1);

    let first_bound = feed_repo
        .message_refs
        .read()
        .expect("lock poisoned")
        .get(&(330, 1))
        .cloned()
        .expect("first feed binding should exist");
    assert_eq!(first_bound.feed_id, "feed-multi-1");
    assert_eq!(first_bound.source_channel_id, Some(101));
    assert_eq!(first_bound.source_message_id, Some(202));

    let second_bound = feed_repo
        .message_refs
        .read()
        .expect("lock poisoned")
        .get(&(330, 2))
        .cloned()
        .expect("second feed binding should exist");
    assert_eq!(second_bound.feed_id, "feed-multi-2");
}

#[test]
fn messages_send_multi_media_chat_peer_updates_recipient_dialog_snapshot() {
    let dialog_repo = Arc::new(StubDialogRepo::default());
    let dialog_repo_trait: Arc<dyn DialogRepository> = dialog_repo.clone();
    let chat_participant_repo = Arc::new(StubChatParticipantRepo {
        by_chat: RwLock::new(HashMap::from([(
            77,
            vec![
                ChatParticipantEntity {
                    chat_id: 77,
                    user_id: 1,
                    role: ParticipantRole::Creator,
                    admin_rights: 0,
                    banned_rights: 0,
                    inviter_id: None,
                    joined_at: Utc::now(),
                },
                ChatParticipantEntity {
                    chat_id: 77,
                    user_id: 2,
                    role: ParticipantRole::Member,
                    admin_rights: 0,
                    banned_rights: 0,
                    inviter_id: Some(1),
                    joined_at: Utc::now(),
                },
            ],
        )])),
    });
    let handler = MessagesSendMultiMediaHandler::new_with_manager_and_chat_participants(
        make_admin_log(),
        make_updates_manager(),
        make_feed_repo(),
        make_message_repo(),
        dialog_repo_trait,
        chat_participant_repo,
    );
    let req = MessagesSendMultiMediaRequest {
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_chat(77)),
        reply_to: None,
        multi_media: vec![
            make_input_single_media_feed("feed-chat-multi-1", 0),
            make_input_single_media_feed("feed-chat-multi-2", 0),
        ],
        schedule_date: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
    };

    handler
        .handle(
            &context_for_user_with_app(1, 1001, ApiMethodId::ApiMessagesSendmultimedia as i32),
            &req.encode_to_vec(),
        )
        .expect("send multi media to chat should succeed");

    let recipient_dialog = dialog_repo
        .get_dialog_for_owner(1001, Some(2), "chat", 77)
        .expect("recipient dialog lookup should succeed")
        .expect("recipient chat dialog should exist");
    assert_eq!(recipient_dialog.top_message, 2);
    assert_eq!(recipient_dialog.read_inbox_max, 0);
    assert_eq!(recipient_dialog.unread_count, 2);

    let sender_dialog = dialog_repo
        .get_dialog_for_owner(1001, Some(1), "chat", 77)
        .expect("sender dialog lookup should succeed")
        .expect("sender chat dialog should exist");
    assert_eq!(sender_dialog.top_message, 2);
    assert_eq!(sender_dialog.read_inbox_max, 2);
    assert_eq!(sender_dialog.unread_count, 0);
}

#[test]
fn messages_send_multi_media_channel_peer_updates_participant_dialog_snapshot() {
    let app_id = 1604_i64;
    let channel_id = 1705_i64;
    let now = Utc::now();
    let (chat_repo, chat_participant_repo, connection_manager, contact_repo) =
        make_status_dependencies(1, vec![], vec![]);
    let channel_repo: Arc<dyn ChannelRepository> = Arc::new(StubChannelRepo::default());
    let channel_participant_repo: Arc<dyn ChannelParticipantRepository> =
        Arc::new(StubChannelParticipantRepo::with_participants(vec![
            ChannelParticipantEntity {
                channel_id,
                user_id: 1,
                role: ChannelParticipantRole::Creator,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: None,
                joined_at: now,
                banned_until: None,
            },
            ChannelParticipantEntity {
                channel_id,
                user_id: 2,
                role: ChannelParticipantRole::Subscriber,
                admin_rights: 0,
                banned_rights: 0,
                inviter_id: Some(1),
                joined_at: now,
                banned_until: None,
            },
        ]));
    let dialog_repo = Arc::new(StubDialogRepo::default());
    let dialog_repo_trait: Arc<dyn DialogRepository> = dialog_repo.clone();
    let user_repo = make_user_repo_with_mapping(&connection_manager, 1, "user_1", None);
    let entries = register_message_op_handlers_with_manager(
        make_admin_log(),
        make_updates_manager(),
        make_feed_repo(),
        make_message_repo(),
        chat_repo,
        chat_participant_repo,
        channel_repo,
        channel_participant_repo,
        connection_manager,
        contact_repo,
        user_repo,
        dialog_repo_trait,
        mapped_tenant_app_mappings(),
    );
    let (_, handler) = entries
        .iter()
        .find(|(meta, _)| meta.name == "messages.sendMultiMedia")
        .expect("messages.sendMultiMedia should be registered");
    let req = MessagesSendMultiMediaRequest {
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_channel(channel_id)),
        reply_to: None,
        multi_media: vec![
            make_input_single_media_feed("feed-channel-multi-1", 0),
            make_input_single_media_feed("feed-channel-multi-2", 0),
        ],
        schedule_date: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
    };

    handler
        .handle(
            &context_for_user_with_app(1, app_id, ApiMethodId::ApiMessagesSendmultimedia as i32),
            &req.encode_to_vec(),
        )
        .expect("send channel multi media should succeed");

    let sender_dialog = dialog_repo
        .get_dialog_for_owner(app_id, Some(1), "channel", channel_id)
        .expect("sender dialog lookup should succeed")
        .expect("sender channel dialog should exist");
    assert_eq!(sender_dialog.top_message, 2);
    assert_eq!(sender_dialog.read_inbox_max, 2);
    assert_eq!(sender_dialog.unread_count, 0);

    let recipient_dialog = dialog_repo
        .get_dialog_for_owner(app_id, Some(2), "channel", channel_id)
        .expect("recipient dialog lookup should succeed")
        .expect("recipient channel dialog should exist");
    assert_eq!(recipient_dialog.top_message, 2);
    assert_eq!(recipient_dialog.read_inbox_max, 0);
    assert_eq!(recipient_dialog.unread_count, 2);
}

#[test]
fn messages_send_multi_media_persists_media_encryption_metadata_per_item() {
    let message_repo = make_message_repo();
    let message_repo_trait: Arc<dyn MessageRepository> = message_repo.clone();
    let handler = MessagesSendMultiMediaHandler::new_with_manager(
        make_admin_log(),
        make_updates_manager(),
        make_feed_repo(),
        message_repo_trait,
        Arc::new(StubDialogRepo::default()),
    );
    let payload = serde_json::json!({
        "file_id": "rpc-file-multi-01",
        "encrypt_type": 4,
        "encryption_key": "multi-key-01"
    })
    .to_string()
    .into_bytes();
    let req = MessagesSendMultiMediaRequest {
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(make_input_peer_user(2)),
        reply_to: None,
        multi_media: vec![
            InputSingleMedia {
                kind: Some(input_single_media::Kind::InputSingleMedia(
                    InputSingleMediaCtor {
                        media: Some(InputMedia {
                            kind: Some(input_media::Kind::InputMediaFeed(InputMediaFeedCtor {
                                feed_id: "feed-multi-meta-1".to_string(),
                                content_kind: 0,
                                title: None,
                                summary: None,
                                source_ref: None,
                                payload: Some(payload),
                            })),
                        }),
                        random_id: 900001,
                        message: "multi-media-1".to_string(),
                        entities: vec![],
                    },
                )),
            },
            InputSingleMedia {
                kind: Some(input_single_media::Kind::InputSingleMedia(
                    InputSingleMediaCtor {
                        media: Some(InputMedia {
                            kind: Some(input_media::Kind::InputMediaFeed(InputMediaFeedCtor {
                                feed_id: "feed-multi-meta-2".to_string(),
                                content_kind: 0,
                                title: None,
                                summary: None,
                                source_ref: None,
                                payload: None,
                            })),
                        }),
                        random_id: 900002,
                        message: "multi-media-2".to_string(),
                        entities: vec![],
                    },
                )),
            },
        ],
        schedule_date: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesSendmultimedia as i32);

    handler
        .handle(&context, &req.encode_to_vec())
        .expect("send multi media should succeed");

    let messages = message_repo
        .by_id
        .read()
        .expect("lock poisoned")
        .values()
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(messages.len(), 2, "expected two persisted messages");

    let with_media_metadata = messages
        .iter()
        .filter_map(|message| {
            message
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.get("media"))
                .and_then(|media| media.as_object())
        })
        .collect::<Vec<_>>();
    assert_eq!(
        with_media_metadata.len(),
        1,
        "only one item should include media metadata"
    );
    let media = with_media_metadata[0];
    assert_eq!(
        media.get("file_id").and_then(|value| value.as_str()),
        Some("rpc-file-multi-01")
    );
    assert_eq!(
        media.get("encrypt_type").and_then(|value| value.as_i64()),
        Some(4)
    );
    assert_eq!(
        media.get("encryption_key").and_then(|value| value.as_str()),
        Some("multi-key-01")
    );
}

#[test]
fn messages_upload_encrypted_file_method_id() {
    let handler = MessagesUploadEncryptedFileHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesUploadencryptedfile as i32
    );
}

#[test]
fn messages_upload_encrypted_file_returns_encrypted_file() {
    let handler = MessagesUploadEncryptedFileHandler::new();
    let req = MessagesUploadEncryptedFileRequest {
        peer: Some(im_protocol::protocol::InputEncryptedChat {
            kind: Some(
                im_protocol::protocol::input_encrypted_chat::Kind::InputEncryptedChat(
                    im_protocol::protocol::InputEncryptedChatCtor {
                        chat_id: 88,
                        access_hash: 99,
                    },
                ),
            ),
        }),
        file: Some(im_protocol::protocol::InputEncryptedFile {
            kind: Some(
                im_protocol::protocol::input_encrypted_file::Kind::InputEncryptedFileUploaded(
                    im_protocol::protocol::InputEncryptedFileUploadedCtor {
                        id: "backend-file-123".to_string(),
                        parts: 1,
                        md5_checksum: "md5".to_string(),
                        key_fingerprint: 7,
                    },
                ),
            ),
        }),
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesUploadencryptedfile as i32);

    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("upload encrypted file should succeed");
    let decoded = MessagesUploadEncryptedFileResponse::decode(encoded.as_slice())
        .expect("response should decode");
    match decoded.result.and_then(|value| value.kind) {
        Some(encrypted_file::Kind::EncryptedFile(inner)) => {
            assert!(inner.id > 0);
            assert!(inner.access_hash > 0);
            assert_eq!(inner.key_fingerprint, 7);
        }
        other => panic!("unexpected encrypted file result: {:?}", other),
    }
}

#[test]
fn messages_forward_messages_auto_binds_feed_for_channel_target() {
    let feed_repo = make_feed_repo();
    let feed_repo_trait: Arc<dyn FeedInteractionRepository> = feed_repo.clone();
    block_on_repo(feed_repo.bind_message_feed(
        100,
        55,
        "feed-forward".to_string(),
        Some(7),
        Some(8),
    ))
    .expect("source feed bind should succeed");

    let handler = MessagesForwardMessagesHandler::new_with_manager(
        make_admin_log(),
        make_updates_manager(),
        feed_repo_trait,
        make_message_repo(),
        Arc::new(StubDialogRepo::default()),
    );
    let req = MessagesForwardMessagesRequest {
        silent: None,
        background: None,
        with_my_score: None,
        drop_author: None,
        drop_media_captions: None,
        noforwards: None,
        allow_paid_floodskip: None,
        from_peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
                channel_id: 100,
                access_hash: 0,
                app_id: None,
            })),
        }),
        id: vec![55],
        random_id: vec![9000001],
        to_peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
                channel_id: 200,
                access_hash: 0,
                app_id: None,
            })),
        }),
        top_msg_id: None,
        reply_to: None,
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        video_timestamp: None,
        allow_paid_stars: None,
        suggested_post: None,
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesForwardmessages as i32);

    let encoded = handler
        .handle(&context, &req.encode_to_vec())
        .expect("forward messages should succeed");
    let decoded = MessagesForwardMessagesResponse::decode(encoded.as_slice())
        .expect("response should decode");
    let updates = decoded.result.expect("result should exist");
    let uk_updates::Kind::Updates(inner) = updates.kind.expect("updates should exist") else {
        panic!("unexpected updates kind");
    };
    assert_eq!(inner.updates.len(), 1);

    let bound = feed_repo
        .message_refs
        .read()
        .expect("lock poisoned")
        .get(&(200, 1))
        .cloned()
        .expect("forwarded feed binding should exist");
    assert_eq!(bound.feed_id, "feed-forward");
    assert_eq!(bound.source_channel_id, Some(7));
    assert_eq!(bound.source_message_id, Some(8));
}
