//! PLAIN message reactions through actual Wire2 dispatch and tenant-scoped PostgreSQL.

use super::*;
use im_protocol::{
    protocol::{
        message_content, message_envelope, uk_update, ConversationRef, MessageContent,
        MessageEnvelope, MessageRelation, MessagesGetHistoryRequest, MessagesGetHistoryResponse,
        MessagesSendRequest, MessagesSendResponse, ReactionContent, RelationKind, StoredMessage,
        TextContent,
    },
    server::session_auth::Wire2SessionAuth,
};
use mp_im::{
    envelope::sync::{read_account_pts, AccountPtsDifference},
    protocol::websocket::gateway::{Wire2WebSocketConfig, Wire2WebSocketGateway},
};

/// A peer's reaction has a durable receipt without appearing as a new chat message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_commit_a_reaction_without_advancing_private_history() {
    verify_reaction_projection(false).await;
}

/// A basic group projects the same selection and receipt to its historically entitled viewers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_commit_a_reaction_without_advancing_group_history() {
    verify_reaction_projection(true).await;
}

/// Runs the exact add, duplicate and remove contract for the selected canonical conversation kind.
async fn verify_reaction_projection(group: bool) {
    let pool = restricted_pool();
    let (owner_server, owner) = bound_server(pool.clone()).await;
    let bob = AuthSessionScope {
        user_id: 9_007_199_254_740_994,
        auth_session_id: Uuid::new_v4(),
        ..owner.clone()
    };
    let (bob_server, bob) = bound_server_for_query(pool.clone(), bob).await;
    let published = Arc::new(Mutex::new(Vec::new()));
    let gateway = |server| {
        let updates = published.clone();
        Wire2WebSocketGateway::new(
            server,
            Arc::new(Wire2SessionAuth::new(Arc::new(AlreadyBoundAuthority))),
            tokio::runtime::Handle::current(),
            Wire2WebSocketConfig::default(),
        )
        .with_postgres_envelope(
            pool.clone(),
            UpdatesConfig::default(),
            |_| Ok(()),
            move |event| {
                if let Some(uk_update::Kind::UpdateMessage(update)) = event.update.kind.as_ref() {
                    if let Some(message) = update.message.as_ref() {
                        updates
                            .lock()
                            .unwrap()
                            .push((event.user_id, message.clone()));
                    }
                }
                Ok(())
            },
        )
    };
    let owner_gateway = gateway(owner_server);
    let bob_gateway = gateway(bob_server);
    let owner_server = owner_gateway.message_server().read().await;
    let bob_server = bob_gateway.message_server().read().await;
    for (server, viewer) in [(&*owner_server, &owner), (&*bob_server, &bob)] {
        assert!(
            invoke(
                server,
                viewer,
                ApiMethodId::ApiUpdatesGetstate,
                2700,
                Vec::new()
            )
            .await
            .success
        );
    }
    let conversation = if group {
        let id = mp_im::groups::create_group_with_state(
            &mut pool.get().unwrap(),
            &owner,
            "规范回应",
            &[bob.user_id],
        )
        .unwrap()
        .group
        .id;
        ConversationRef {
            kind: ConversationKind::Chat as i32,
            id,
            ..Default::default()
        }
    } else {
        ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: owner.user_id,
            user_hi: bob.user_id,
            ..Default::default()
        }
    };
    let send = |random_id, kind, relation| {
        MessagesSendRequest {
            envelopes: vec![MessageEnvelope {
                version: 1,
                random_id,
                relation,
                conversation: Some(conversation.clone()),
                payload: Some(message_envelope::Payload::Plain(MessageContent {
                    kind: Some(kind),
                    ..Default::default()
                })),
                ..Default::default()
            }],
            ..Default::default()
        }
        .encode_to_vec()
    };
    let original = invoke(
        &owner_server,
        &owner,
        ApiMethodId::ApiMessagesSend,
        2701,
        send(
            if group { 709_933 } else { 709_934 },
            message_content::Kind::Text(TextContent {
                text: "可回应的原消息".into(),
                ..Default::default()
            }),
            None,
        ),
    )
    .await;
    let original_receipt = decode::<MessagesSendResponse>(original).results.remove(0);
    let key = original_receipt.key.unwrap();
    let history_request = || {
        MessagesGetHistoryRequest {
            conversation: Some(conversation.clone()),
            limit: 10,
            ..Default::default()
        }
        .encode_to_vec()
    };
    let before = decode::<MessagesGetHistoryResponse>(
        invoke(
            &owner_server,
            &owner,
            ApiMethodId::ApiMessagesGethistory,
            2704,
            history_request(),
        )
        .await,
    );
    let timeline_keys: Vec<_> = before
        .messages
        .iter()
        .map(|message| message.key.as_ref().unwrap())
        .collect();
    assert_eq!(timeline_keys.first(), Some(&&key));
    let selection = |random_id, remove| {
        send(
            random_id,
            message_content::Kind::Reaction(ReactionContent {
                emoji: "👍".into(),
                remove,
            }),
            Some(MessageRelation {
                kind: RelationKind::Reaction as i32,
                target: Some(key.clone()),
            }),
        )
    };
    let operation = selection(-9_007_199_254_740_995, false);

    let response = invoke(
        &bob_server,
        &bob,
        ApiMethodId::ApiMessagesSend,
        2702,
        operation.clone(),
    )
    .await;

    let receipt = decode::<MessagesSendResponse>(response).results.remove(0);
    assert_eq!(receipt.key.as_ref().unwrap().author_user_id, bob.user_id);
    let added_at = receipt.key.as_ref().unwrap().conv_seq;
    assert_eq!(added_at, key.conv_seq + 1);
    let duplicate = invoke(
        &bob_server,
        &bob,
        ApiMethodId::ApiMessagesSend,
        2703,
        operation,
    )
    .await;
    let duplicate = decode::<MessagesSendResponse>(duplicate).results.remove(0);
    assert!(duplicate.duplicate);
    assert_eq!(duplicate.key, receipt.key);
    assert_eq!(duplicate.pts, receipt.pts);
    let online = published.lock().unwrap().clone();
    let reactions: Vec<_> = online
        .iter()
        .filter(|(_, message)| {
            message
                .annotations
                .as_ref()
                .is_some_and(|annotations| annotations.reaction_revision.is_some())
        })
        .collect();
    assert_eq!(reactions.len(), 2);
    for (viewer, message) in reactions {
        assert_eq!(message.key.as_ref(), Some(&key));
        assert_eq!(message.out, *viewer == owner.user_id);
        assert_selection(message, added_at, *viewer == bob.user_id, bob.user_id);
    }
    for (server, viewer) in [(&*owner_server, &owner), (&*bob_server, &bob)] {
        let response = invoke(
            server,
            viewer,
            ApiMethodId::ApiMessagesGethistory,
            2704,
            history_request(),
        )
        .await;
        let history = decode::<MessagesGetHistoryResponse>(response);
        assert_eq!(history.top_conv_seq, key.conv_seq);
        assert_eq!(
            history
                .messages
                .iter()
                .map(|message| message.key.as_ref().unwrap())
                .collect::<Vec<_>>(),
            timeline_keys
        );
        assert_eq!(history.messages[0].key.as_ref(), Some(&key));
        assert_selection(
            &history.messages[0],
            added_at,
            viewer.user_id == bob.user_id,
            bob.user_id,
        );
    }
    let AccountPtsDifference::Page {
        updates,
        covered_pts,
        ..
    } = read_account_pts(
        &mut pool.get().unwrap(),
        &owner,
        original_receipt.pts,
        Some(10),
        &UpdatesConfig::default(),
    )
    .unwrap()
    else {
        panic!("original author must recover reactions from account PTS");
    };
    assert_eq!(covered_pts, original_receipt.pts + 1);
    let [update] = updates.as_slice() else {
        panic!("duplicate add must not allocate another PTS");
    };
    let Some(uk_update::Kind::UpdateMessage(update)) = update.kind.as_ref() else {
        panic!("canonical reaction update required");
    };
    let projected = update.message.as_ref().unwrap();
    assert!(
        projected.out,
        "the message direction stays relative to the original author"
    );
    assert_selection(projected, added_at, false, bob.user_id);

    let removed = invoke(
        &bob_server,
        &bob,
        ApiMethodId::ApiMessagesSend,
        2705,
        selection(-9_007_199_254_740_996, true),
    )
    .await;
    let removed_at = decode::<MessagesSendResponse>(removed).results[0]
        .key
        .as_ref()
        .unwrap()
        .conv_seq;
    assert_eq!(removed_at, added_at + 1);
    let response = invoke(
        &owner_server,
        &owner,
        ApiMethodId::ApiMessagesGethistory,
        2706,
        history_request(),
    )
    .await;
    let history = decode::<MessagesGetHistoryResponse>(response);
    assert_eq!(
        history
            .messages
            .iter()
            .map(|message| message.key.as_ref().unwrap())
            .collect::<Vec<_>>(),
        timeline_keys
    );
    let revision = history.messages[0]
        .annotations
        .as_ref()
        .unwrap()
        .reaction_revision
        .as_ref()
        .unwrap();
    assert_eq!(revision.as_of_conv_seq, removed_at);
    assert!(
        revision.results.is_empty(),
        "an empty list remains versioned after removal"
    );

    let mut incorrect_key = key.clone();
    incorrect_key.random_id += 1;
    let incorrect = send(
        709_935,
        message_content::Kind::Reaction(ReactionContent {
            emoji: "👍".into(),
            remove: false,
        }),
        Some(MessageRelation {
            kind: RelationKind::Reaction as i32,
            target: Some(incorrect_key),
        }),
    );
    expect_error(
        invoke(
            &bob_server,
            &bob,
            ApiMethodId::ApiMessagesSend,
            2707,
            incorrect,
        )
        .await,
        404,
        "MESSAGE_NOT_FOUND",
    );
    if group {
        let carol = AuthSessionScope {
            user_id: 9_007_199_254_740_995,
            auth_session_id: Uuid::new_v4(),
            ..owner.clone()
        };
        mp_im::groups::invite_group_member(
            &mut pool.get().unwrap(),
            &owner,
            conversation.id,
            carol.user_id,
        )
        .unwrap();
        let (carol_server, carol) = bound_server_for_query(pool.clone(), carol).await;
        let carol_gateway = gateway(carol_server);
        let carol_server = carol_gateway.message_server().read().await;
        assert!(
            invoke(
                &carol_server,
                &carol,
                ApiMethodId::ApiUpdatesGetstate,
                2708,
                Vec::new()
            )
            .await
            .success
        );
        expect_error(
            invoke(
                &carol_server,
                &carol,
                ApiMethodId::ApiMessagesSend,
                2709,
                selection(709_936, false),
            )
            .await,
            404,
            "MESSAGE_NOT_FOUND",
        );
        mp_im::groups::remove_group_member(
            &mut pool.get().unwrap(),
            &owner,
            conversation.id,
            bob.user_id,
        )
        .unwrap();
        expect_error(
            invoke(
                &bob_server,
                &bob,
                ApiMethodId::ApiMessagesSend,
                2710,
                selection(709_936, false),
            )
            .await,
            404,
            "GROUP_NOT_AVAILABLE",
        );
    } else {
        let added = invoke(
            &bob_server,
            &bob,
            ApiMethodId::ApiMessagesSend,
            2711,
            selection(709_936, false),
        )
        .await;
        assert!(!decode::<MessagesSendResponse>(added).results[0].duplicate);
        let withdraw = send(
            709_937,
            message_content::Kind::Delete(im_protocol::protocol::DeleteContent {}),
            Some(MessageRelation {
                kind: RelationKind::Delete as i32,
                target: Some(key.clone()),
            }),
        );
        let withdrawn = invoke(
            &owner_server,
            &owner,
            ApiMethodId::ApiMessagesSend,
            2712,
            withdraw,
        )
        .await;
        let withdrawal_position = decode::<MessagesSendResponse>(withdrawn).results[0]
            .key
            .as_ref()
            .unwrap()
            .conv_seq;
        let history = decode::<MessagesGetHistoryResponse>(
            invoke(
                &owner_server,
                &owner,
                ApiMethodId::ApiMessagesGethistory,
                2713,
                history_request(),
            )
            .await,
        );
        assert_eq!(
            im_protocol::wire2::retraction::withdrawal_position(&history.messages[0]),
            Some(withdrawal_position)
        );
        let stored = diesel::sql_query("SELECT count(*) AS value FROM ab_im.im_message_reactions WHERE app_id=$1 AND conversation_id=$2 AND conv_seq=$3")
            .bind::<BigInt, _>(owner.app_id).bind::<Text, _>(format!("dm:{}:{}", owner.user_id, bob.user_id))
            .bind::<BigInt, _>(key.conv_seq).get_result::<Scalar>(&mut connection()).unwrap();
        assert_eq!(stored.value, 0);
        expect_error(
            invoke(
                &bob_server,
                &bob,
                ApiMethodId::ApiMessagesSend,
                2714,
                selection(709_938, false),
            )
            .await,
            404,
            "MESSAGE_NOT_FOUND",
        );
    }
}

/// Confirms that counts are shared and the selection flag depends on the actual reader.
fn assert_selection(message: &StoredMessage, added_at: i64, chosen: bool, actor: i64) {
    let revision = message
        .annotations
        .as_ref()
        .unwrap()
        .reaction_revision
        .as_ref()
        .unwrap();
    assert_eq!(revision.as_of_conv_seq, added_at);
    let [result] = revision.results.as_slice() else {
        panic!("one committed emoji expected");
    };
    assert_eq!(
        (result.emoji.as_str(), result.count, result.chosen),
        ("👍", 1, chosen)
    );
    assert_eq!(result.recent_user_ids, [actor]);
}

/// Verifies a successful dispatch before decoding the method-specific response.
fn decode<T: Message + Default>(response: ApiResponse) -> T {
    assert!(
        response.success,
        "expected successful canonical dispatch: {response:?}"
    );
    let Some(api_response::Result::Data(bytes)) = response.result else {
        panic!("successful API reply must carry data");
    };
    T::decode(bytes.as_slice()).unwrap()
}
