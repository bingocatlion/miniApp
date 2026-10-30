//! `message_ops_handlers` tests: misc.

use super::*;

#[test]
fn required_context_app_id_uses_default_scope_for_missing_or_non_positive_context() {
    let missing = context_for_user(1, ApiMethodId::ApiMessagesSendmessage as i32);
    assert_eq!(
        required_context_app_id(&missing),
        crate::config::get_default_app_id()
    );

    let zero = context_for_user_with_app(1, 0, ApiMethodId::ApiMessagesSendmessage as i32);
    assert_eq!(
        required_context_app_id(&zero),
        crate::config::get_default_app_id()
    );

    let positive = context_for_user_with_app(1, 42, ApiMethodId::ApiMessagesSendmessage as i32);
    assert_eq!(required_context_app_id(&positive), 42);
}

#[test]
fn affected_messages_encoding() {
    let bytes = affected_messages_response(10, 3);
    let decoded = MessagesDeleteMessagesResponse::decode(bytes.as_slice()).unwrap();
    let result = decoded.result.unwrap();
    match result.kind {
        Some(messages_affected_messages::Kind::MessagesAffectedMessages(inner)) => {
            assert_eq!(inner.pts, 10);
            assert_eq!(inner.pts_count, 3);
        }
        other => panic!("unexpected affected messages kind: {:?}", other),
    }
}

#[test]
fn messages_delete_top_message_recompute_p95_under_100ms_contract() {
    let mut samples = Vec::with_capacity(32);

    for sample_index in 0..32 {
        let app_id = 1_i64;
        let caller_id = 42_i64;
        let chat_id = 30_000 + sample_index as i64;
        let message_repo = make_message_repo();
        let now = Utc::now();
        for message_id in 1..=200_i64 {
            message_repo.insert_app_protocol_message(
                app_id,
                "chat",
                chat_id,
                &format!("delete-top-perf-{sample_index}-{message_id}"),
                7,
                message_id,
                now + chrono::Duration::milliseconds(message_id),
            );
        }

        let dialog_repo: Arc<dyn DialogRepository> = Arc::new(StubDialogRepo::with_dialogs(vec![
            crate::repository::dialog_repository::DialogData {
                app_id,
                owner_user_id: None,
                peer_type: "chat".to_string(),
                peer_id: chat_id,
                top_message: 200,
                read_inbox_max: 150,
                unread_count: 50,
                pts: 0,
                folder_id: 0,
                pinned_order: None,
                notify_settings: None,
                notify_settings_from: None,
                updated_at: 0,
            },
        ]));

        let delete_handler = DeleteMessagesHandler::new_with_manager_and_chat_participants(
            make_admin_log(),
            message_repo.clone(),
            Arc::clone(&dialog_repo),
            make_updates_manager(),
            chat_participant_repo_with_member(chat_id, caller_id),
        );
        let delete_req = MessagesDeleteMessagesRequest {
            revoke: Some(true),
            id: vec![200],
        };

        let started = Instant::now();
        delete_handler
            .handle(
                &context_for_user_with_app(
                    caller_id,
                    app_id,
                    ApiMethodId::ApiMessagesDeletemessages as i32,
                ),
                &delete_req.encode_to_vec(),
            )
            .expect("messages.deleteMessages should succeed");
        samples.push(started.elapsed().as_micros());

        let updated = dialog_repo
            .get_dialog(app_id, "chat", chat_id)
            .expect("dialog repo lookup should succeed")
            .expect("dialog should exist");
        assert_eq!(updated.top_message, 199);
        assert_eq!(updated.unread_count, 49);
        assert_eq!(updated.read_inbox_max, 150);
    }

    let p95 = p95_duration_us(samples.as_mut_slice());
    assert!(
            p95 < 100_000,
            "messages.deleteMessages top-message recompute p95 {}us exceeded target 100_000us; samples={:?}",
            p95,
            samples
        );
    eprintln!(
        "messages.deleteMessages top-message recompute p95={}us over {} samples",
        p95,
        samples.len()
    );
}

#[test]
fn messages_get_peer_settings_method_id() {
    let handler = MessagesGetPeerSettingsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiMessagesGetpeersettings as i32
    );
}

#[test]
fn messages_get_peer_settings_rejects_even_when_input_peer_is_present() {
    let handler = MessagesGetPeerSettingsHandler::new();
    let req = MessagesGetPeerSettingsRequest {
        peer: Some(make_input_peer_user(2)),
    };
    let context = context_for_user(1, ApiMethodId::ApiMessagesGetpeersettings as i32);
    let error = handler
        .handle(&context, &req.encode_to_vec())
        .expect_err("peer settings require app-scoped contact state");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}
