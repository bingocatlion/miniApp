#![cfg(all(feature = "im", not(target_arch = "wasm32")))]

use futures::{FutureExt, SinkExt, StreamExt};
use im_protocol::client::{ClientConfig, WireClientConfig};
use im_protocol::protocol::{
    api_response, message_content, message_envelope, peer, qts_entry, uk_message, uk_update,
    uk_updates, updates_difference, updates_state, ApiError, ApiMethodId, ApiResponse,
    ConversationKind, ConversationPolicy, ConversationRef, DeviceUpdate, DialogCtor, DialogItem,
    DialogPinnedState, MessageContent, MessageEnvelope, MessageKey, MessageRelation,
    MessageZymixCtor, MessagesAckInboxRequest, MessagesAckInboxResponse,
    MessagesGetDialogsResponse, MessagesGetHistoryRequest, MessagesGetHistoryResponse,
    MessagesGetInboxRequest, MessagesGetInboxResponse, Peer, PeerUserCtor, QtsEntry, RelationKind,
    ReplyQuote, StateEntry, StoredMessage, SyncState, TextContent, UkMessage, UkUpdate, UkUpdates,
    UpdateMessageCtor, UpdateQtsCtor, UpdateReadHistoryInboxCtor, UpdateReadHistoryOutboxCtor,
    UpdateStateCtor, UpdatesCtor, UpdatesDifference, UpdatesDifferenceCtor,
    UpdatesDifferenceEmptyCtor, UpdatesDifferenceSliceCtor, UpdatesGetDifferenceRequest,
    UpdatesGetDifferenceResponse, UpdatesGetStateResponse, UpdatesState, UpdatesStateCtor,
};
use im_protocol::wire2::auth::session_message;
use im_protocol::wire2::control::{
    session_state, wakeup_reason, SessionState, MESSAGE_ENVELOPE_V2,
};
use im_protocol::wire2::keys::{x25519_public, PinnedServerKey, ServerKeySet};
use im_protocol::wire2::noise::RekeyPolicy;
use im_protocol::wire2::session::DefaultAcceptPolicy;
use im_protocol::wire2::{uk, Fields, ServerEndpoint, ServerEvent, TransportKind, WireMessage};
use mp_sdk_core::errors::SdkError;
use mp_sdk_core::group_channel_session::{ProtocolClientRpcTransport, SessionRpcTransport};
use mp_sdk_core::im_protocol_adapter::ProtocolClientRuntime;
use mp_sdk_core::platform_adapter::TransportType;
use mp_sdk_core::sdk_api::SdkApi;
use mp_sdk_core::transport_manager::TransportConfig;
use mp_sdk_core::updates::native_storage::RusqliteUpdatesStorage;
use mp_sdk_core::updates::{
    LocalDialog, LocalUpdatesState, SdkUpdate, SyncErrorReason, SyncPositionQueue, UpdateListener,
    UpdatesConfig, UpdatesStorage, UpdatesSyncManager,
};
use mp_sdk_core::wire2_config::EnvelopeSyncScope;
use prost::Message;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{oneshot, Notify};
use tokio_tungstenite::tungstenite::Message as WsMessage;

const SERVER_KEY: [u8; 32] = [0x51; 32];
const DEVICE_KEY: [u8; 32] = [0x52; 32];
const WIDE_CONVERSATION_SEQ: i64 = (1 << 53) + 7;
const PINNED_DM_KEY: &str = "dialog:dm:3301:8801:pinned";

/// Selects the contents of the difference response after a successful baseline.
#[derive(Clone, Copy)]
enum FixturePage {
    Plain,
    Wakeup,
    PlainPush,
    StatePush,
    PinnedDialogPush,
    MixedAccountPush,
    StateGapPush,
    CanonicalDifference,
    CanonicalReply,
    CanonicalReadReceipts,
    CanonicalReadReceiptsPush,
    DeviceInboxUpdate,
    DeviceInboxSlice,
    DeviceInboxRemainder,
    DeviceInboxAck { reject: bool },
    DeviceInboxTimedAck { reject_first: bool },
    DeviceInboxDeliveryGuard { reject_retry: bool },
    DeviceInboxRecoveryAhead { repeat: bool },
    DeviceInboxLivePush { fail_commit: bool },
    DeviceInboxLiveGap,
    DeviceInboxLiveInFlight,
    DeviceInboxLiveRetry,
    DeviceInboxPositionAhead,
    DeviceInboxPositionAheadTwice,
    DeviceInboxLiveAhead { repeat: bool },
    DeviceInboxLiveReorder,
    DeviceInboxLiveOverflow,
    ProtectedCanonicalDifference,
    MixedSlice,
    InvalidCanonicalDifference,
    LazyInitialization,
    DialogSnapshot,
    DialogSnapshotAuto,
    DialogSnapshotResume,
    DialogSnapshotRace { wakeup: bool },
    CanonicalHistory,
    CanonicalHistoryReset(HistoryResetMode),
    CanonicalHistoryRebuilt,
    InvalidStateQueue,
    CoalescedStateQueue,
    MissingCursor,
    Resumed,
    Reauthorized,
}

/// Selects the wire response used to invalidate the prepared private history page.
#[derive(Clone, Copy)]
enum HistoryResetMode {
    ExpiredPts,
    AheadSeq,
    InterruptedBaseline,
}

/// Builds the same canonical DM update for a live packet or a difference page.
fn plain_dm_update(pts: i64) -> UkUpdate {
    let envelope = MessageEnvelope {
        version: 1,
        conversation: Some(ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: 3301,
            user_hi: 8801,
            ..Default::default()
        }),
        random_id: 777,
        sender_user_id: 3301,
        payload: Some(message_envelope::Payload::Plain(MessageContent {
            kind: Some(message_content::Kind::Text(TextContent {
                text: "wide realtime message".into(),
                ..Default::default()
            })),
            ..Default::default()
        })),
        ..Default::default()
    };
    UkUpdate {
        kind: Some(uk_update::Kind::UpdateMessage(UpdateMessageCtor {
            message: Some(StoredMessage {
                key: Some(MessageKey {
                    conv_seq: WIDE_CONVERSATION_SEQ,
                    author_user_id: 3301,
                    random_id: 777,
                }),
                date_ms: 123_456,
                envelope: Some(envelope),
                ..Default::default()
            }),
            pts,
            pts_count: 1,
        })),
    }
}

/// Encodes a live typed PLAIN DM on the negotiated transport.
fn plain_dm_push(pts: i64) -> WireMessage {
    account_push(vec![plain_dm_update(pts)])
}

/// Advances the same DM with a second timeline position.
fn next_plain_dm_update(pts: i64) -> UkUpdate {
    let mut update = plain_dm_update(pts);
    let Some(uk_update::Kind::UpdateMessage(message)) = update.kind.as_mut() else {
        unreachable!()
    };
    let top = message.message.as_mut().unwrap();
    top.key.as_mut().unwrap().conv_seq += 1;
    top.date_ms += 1_000;
    update
}

/// Creates a server-normalized reply pointing to the first message in the fixture.
fn plain_dm_reply(pts: i64) -> UkUpdate {
    let mut update = next_plain_dm_update(pts);
    let Some(uk_update::Kind::UpdateMessage(message)) = update.kind.as_mut() else {
        unreachable!();
    };
    let message = message.message.as_mut().unwrap();
    message.key.as_mut().unwrap().random_id = 778;
    let envelope = message.envelope.as_mut().unwrap();
    envelope.random_id = 778;
    envelope.relation = Some(MessageRelation {
        kind: RelationKind::Reply as i32,
        target: Some(MessageKey {
            conv_seq: WIDE_CONVERSATION_SEQ,
            author_user_id: 3301,
            random_id: 777,
        }),
    });
    let Some(message_envelope::Payload::Plain(content)) = envelope.payload.as_mut() else {
        unreachable!();
    };
    content.reply_quote = Some(ReplyQuote {
        text: "wide".into(),
        ..Default::default()
    });
    update
}

/// Places a read between two incoming messages and follows it with the peer's receipt.
fn canonical_read_sequence(pts: i64) -> Vec<UkUpdate> {
    let conversation = ConversationRef {
        kind: ConversationKind::Dm as i32,
        user_lo: 3301,
        user_hi: 8801,
        ..Default::default()
    };
    vec![
        plain_dm_update(pts + 1),
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateReadHistoryInbox(
                UpdateReadHistoryInboxCtor {
                    conversation: Some(conversation.clone()),
                    max_conv_seq: WIDE_CONVERSATION_SEQ,
                    pts: pts + 2,
                    pts_count: 1,
                    ..Default::default()
                },
            )),
        },
        plain_dm_reply(pts + 3),
        UkUpdate {
            kind: Some(uk_update::Kind::UpdateReadHistoryOutbox(
                UpdateReadHistoryOutboxCtor {
                    conversation: Some(conversation),
                    max_conv_seq: WIDE_CONVERSATION_SEQ,
                    pts: pts + 4,
                    pts_count: 1,
                    ..Default::default()
                },
            )),
        },
    ]
}

/// Builds an open device update the account sync engine can skip by design.
fn fixture_device_update(qts: i64) -> QtsEntry {
    QtsEntry {
        qts,
        date_ms: 1_730_000_000_000,
        kind: Some(qts_entry::Kind::DeviceUpdate(DeviceUpdate {
            r#type: "device.feature.future".into(),
            data: vec![1, 2, 3],
        })),
    }
}

/// Builds the live form of the same device inbox entry.
fn device_inbox_push_update(qts: i64) -> UkUpdate {
    UkUpdate {
        kind: Some(uk_update::Kind::UpdateQts(UpdateQtsCtor {
            entry: Some(fixture_device_update(qts)),
        })),
    }
}

/// Encodes a typed live account packet on the negotiated transport.
fn account_push(updates: Vec<UkUpdate>) -> WireMessage {
    uk::push_message(&UkUpdates {
        kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
            updates,
            ..Default::default()
        })),
    })
}

/// Builds a canonical state pointer with the queue position carried by the entry.
fn state_update(seq: i64) -> UkUpdate {
    UkUpdate {
        kind: Some(uk_update::Kind::UpdateState(UpdateStateCtor {
            entry: Some(StateEntry {
                seq,
                entity_key: "state-push".into(),
                rev: 3,
                ..Default::default()
            }),
        })),
    }
}

/// Builds a complete pin value for a PUSH or a coalesced difference page.
fn dialog_pin_entry(seq: i64, key: &str, order: i32) -> StateEntry {
    StateEntry {
        seq,
        entity_key: key.into(),
        rev: seq,
        data: Some(
            DialogPinnedState {
                pinned: order > 0,
                order,
            }
            .encode_to_vec(),
        ),
        ..Default::default()
    }
}

/// Builds the typed packet the fixture sends immediately after authentication.
fn initial_account_push(page: FixturePage, baseline: &SyncState) -> Option<WireMessage> {
    match page {
        FixturePage::PlainPush => Some(plain_dm_push(baseline.pts + 1)),
        FixturePage::CanonicalReadReceiptsPush => {
            Some(account_push(canonical_read_sequence(baseline.pts)))
        }
        FixturePage::StatePush => Some(account_push(vec![state_update(baseline.seq + 1)])),
        FixturePage::PinnedDialogPush => Some(account_push(vec![UkUpdate {
            kind: Some(uk_update::Kind::UpdateState(UpdateStateCtor {
                entry: Some(dialog_pin_entry(baseline.seq + 1, PINNED_DM_KEY, 4)),
            })),
        }])),
        FixturePage::MixedAccountPush => Some(account_push(vec![
            state_update(baseline.seq),
            plain_dm_update(baseline.pts + 1),
            state_update(baseline.seq + 1),
        ])),
        FixturePage::StateGapPush => Some(account_push(vec![
            plain_dm_update(baseline.pts + 1),
            state_update(baseline.seq + 3),
        ])),
        _ => None,
    }
}

/// Matches the server-confirmed identity for the fixture's Noise key.
fn scope_for_key(key: &[u8; 32]) -> EnvelopeSyncScope {
    EnvelopeSyncScope {
        app_id: 91,
        account_ref: "test-account".into(),
        device_ref: format!(
            "dev_{}",
            im_protocol::wire2::device_id_for_static_key(&x25519_public(key))
        ),
    }
}

/// Returns a baseline with positions that cannot be represented by the legacy wire fields.
fn wide_baseline() -> SyncState {
    SyncState {
        pts: i64::from(i32::MAX) + 21,
        qts: (1_i64 << 53) + 1,
        seq: i64::from(i32::MAX) + 41,
        date: i64::from(i32::MAX) + 55,
    }
}

/// Builds the legacy projection that accompanies a v2 position on the service response.
fn legacy_projection() -> UpdatesState {
    UpdatesState {
        kind: Some(updates_state::Kind::UpdatesState(UpdatesStateCtor {
            pts: i32::MAX,
            qts: i32::MAX,
            seq: i32::MAX,
            date: i32::MAX,
            has_im_state: true,
            ..Default::default()
        })),
    }
}

/// Encodes the fixture state and one ordinary message using the server's legacy projection and v2 fields.
fn response_for(method: i32, baseline: &SyncState, negotiated: bool, page: FixturePage) -> Vec<u8> {
    if method == ApiMethodId::ApiUkAuthLogout as i32 {
        assert!(negotiated && matches!(page, FixturePage::CanonicalHistory));
        return im_protocol::protocol::AuthLogOutResponse {
            result: Some(im_protocol::protocol::AuthLoggedOut::default()),
        }
        .encode_to_vec();
    }
    if method == ApiMethodId::ApiMessagesGethistory as i32 {
        assert!(negotiated);
        if matches!(page, FixturePage::CanonicalHistoryRebuilt) {
            return MessagesGetHistoryResponse::default().encode_to_vec();
        }
        assert!(matches!(
            page,
            FixturePage::CanonicalHistory | FixturePage::CanonicalHistoryReset(_)
        ));
        let Some(uk_update::Kind::UpdateMessage(update)) = plain_dm_update(baseline.pts).kind
        else {
            unreachable!();
        };
        return MessagesGetHistoryResponse {
            messages: vec![update.message.unwrap()],
            users: vec![im_protocol::protocol::User {
                kind: Some(im_protocol::protocol::user::Kind::UserEmpty(
                    im_protocol::protocol::UserEmptyCtor { id: 3301 },
                )),
            }],
            top_conv_seq: WIDE_CONVERSATION_SEQ + 1,
            ..Default::default()
        }
        .encode_to_vec();
    }
    if method == ApiMethodId::ApiUpdatesGetstate as i32 {
        assert!(
            !matches!(page, FixturePage::Resumed),
            "cached scope should skip getState"
        );
        return UpdatesGetStateResponse {
            result: Some(legacy_projection()),
            sync_state: negotiated.then(|| {
                if matches!(page, FixturePage::Reauthorized) {
                    SyncState {
                        pts: baseline.pts + 20,
                        ..baseline.clone()
                    }
                } else {
                    baseline.clone()
                }
            }),
        }
        .encode_to_vec();
    }
    if method == ApiMethodId::ApiMessagesGetdialogs as i32 {
        assert!(negotiated);
        let items = if matches!(page, FixturePage::DialogSnapshotResume) {
            vec![DialogItem {
                conversation: Some(ConversationRef {
                    kind: ConversationKind::Dm as i32,
                    user_lo: 4402,
                    user_hi: 8801,
                    ..Default::default()
                }),
                policy: ConversationPolicy::Plain as i32,
                ..Default::default()
            }]
        } else if matches!(
            page,
            FixturePage::DialogSnapshot
                | FixturePage::DialogSnapshotAuto
                | FixturePage::DialogSnapshotRace { .. }
        ) {
            let newer = matches!(page, FixturePage::DialogSnapshotRace { .. })
                && baseline.pts > wide_baseline().pts;
            let message = if newer {
                next_plain_dm_update(baseline.pts)
            } else {
                plain_dm_update(baseline.pts)
            };
            let Some(uk_update::Kind::UpdateMessage(update)) = message.kind else {
                unreachable!();
            };
            let top = update.message.unwrap();
            let conversation = top.envelope.as_ref().unwrap().conversation.clone();
            vec![DialogItem {
                conversation,
                policy: ConversationPolicy::Plain as i32,
                top_conv_seq: top.key.as_ref().unwrap().conv_seq,
                top_date_ms: top.date_ms,
                top_message: Some(top),
                unread_count: if newer { 3 } else { 2 },
                pinned: !newer,
                pinned_order: if newer { 0 } else { 3 },
                ..Default::default()
            }]
        } else {
            Vec::new()
        };
        return MessagesGetDialogsResponse {
            state: Some(baseline.clone()),
            items,
            has_more: matches!(
                page,
                FixturePage::DialogSnapshot | FixturePage::DialogSnapshotAuto
            ),
            next_cursor: if matches!(
                page,
                FixturePage::DialogSnapshot | FixturePage::DialogSnapshotAuto
            ) {
                "dialog-page-2".into()
            } else {
                String::new()
            },
            ..Default::default()
        }
        .encode_to_vec();
    }
    assert_eq!(method, ApiMethodId::ApiUpdatesGetdifference as i32);
    if matches!(
        page,
        FixturePage::Resumed
            | FixturePage::DeviceInboxLivePush { .. }
            | FixturePage::DeviceInboxLiveGap
            | FixturePage::DeviceInboxLiveInFlight
            | FixturePage::DeviceInboxLiveRetry
            | FixturePage::DeviceInboxLiveAhead { .. }
            | FixturePage::DeviceInboxLiveReorder
            | FixturePage::DeviceInboxLiveOverflow
            | FixturePage::DialogSnapshot
            | FixturePage::DialogSnapshotAuto
            | FixturePage::DialogSnapshotResume
            | FixturePage::DialogSnapshotRace { .. }
            | FixturePage::CanonicalHistory
            | FixturePage::CanonicalHistoryReset(_)
    ) {
        return UpdatesGetDifferenceResponse {
            result: Some(UpdatesDifference {
                kind: Some(updates_difference::Kind::UpdatesDifferenceEmpty(
                    UpdatesDifferenceEmptyCtor {
                        date: i32::MAX,
                        seq: i32::MAX,
                    },
                )),
            }),
            sync_state: Some(baseline.clone()),
        }
        .encode_to_vec();
    }
    let peer = Peer {
        kind: Some(peer::Kind::PeerUser(PeerUserCtor {
            user_id: 8801,
            ..Default::default()
        })),
    };
    let state_entries = match page {
        FixturePage::PinnedDialogPush => vec![dialog_pin_entry(baseline.seq + 1, PINNED_DM_KEY, 0)],
        FixturePage::InvalidStateQueue => vec![StateEntry {
            seq: baseline.seq + 1,
            removed: true,
            data: Some(vec![1]),
            entity_key: "state-fixture".into(),
            ..Default::default()
        }],
        FixturePage::CoalescedStateQueue | FixturePage::StateGapPush => vec![
            StateEntry {
                seq: baseline.seq + 3,
                entity_key: "state-fixture".into(),
                rev: 7,
                data: Some(vec![1, 2, 3]),
                ..Default::default()
            },
            StateEntry {
                seq: baseline.seq + 4,
                entity_key: "pointer".into(),
                rev: 9,
                ..Default::default()
            },
            StateEntry {
                seq: baseline.seq + 6,
                entity_key: "deleted".into(),
                rev: 11,
                removed: true,
                ..Default::default()
            },
        ],
        _ => Vec::new(),
    };
    let seq = state_entries.last().map_or(baseline.seq, |entry| entry.seq);
    let legacy_message = UkMessage {
        kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
            id: 601,
            from_id: Some(peer.clone()),
            peer_id: Some(peer),
            date: 123,
            payload: "welcome".into(),
        })),
    };
    let kind = match page {
        FixturePage::DeviceInboxUpdate => {
            updates_difference::Kind::UpdatesDifference(UpdatesDifferenceCtor {
                other_updates: vec![plain_dm_update(baseline.pts + 1)],
                state: Some(legacy_projection()),
                qts_entries: vec![
                    fixture_device_update(baseline.qts + 1),
                    fixture_device_update(baseline.qts + 3),
                ],
                ..Default::default()
            })
        }
        FixturePage::DeviceInboxSlice
        | FixturePage::DeviceInboxAck { .. }
        | FixturePage::DeviceInboxTimedAck { .. }
        | FixturePage::DeviceInboxDeliveryGuard { .. }
        | FixturePage::DeviceInboxRecoveryAhead { .. } => {
            updates_difference::Kind::UpdatesDifferenceSlice(UpdatesDifferenceSliceCtor {
                other_updates: vec![plain_dm_update(baseline.pts + 1)],
                intermediate_state: Some(legacy_projection()),
                qts_entries: vec![fixture_device_update(baseline.qts + 3)],
                ..Default::default()
            })
        }
        FixturePage::DeviceInboxRemainder => {
            updates_difference::Kind::UpdatesDifference(UpdatesDifferenceCtor {
                state: Some(legacy_projection()),
                qts_entries: vec![fixture_device_update(baseline.qts + 1)],
                ..Default::default()
            })
        }
        FixturePage::CanonicalReadReceipts | FixturePage::CanonicalReadReceiptsPush => {
            updates_difference::Kind::UpdatesDifference(UpdatesDifferenceCtor {
                other_updates: canonical_read_sequence(baseline.pts),
                state: Some(legacy_projection()),
                ..Default::default()
            })
        }
        FixturePage::PinnedDialogPush => {
            updates_difference::Kind::UpdatesDifference(UpdatesDifferenceCtor {
                state: Some(legacy_projection()),
                state_entries,
                ..Default::default()
            })
        }
        FixturePage::MixedSlice => {
            updates_difference::Kind::UpdatesDifferenceSlice(UpdatesDifferenceSliceCtor {
                new_messages: vec![legacy_message],
                other_updates: vec![plain_dm_update(baseline.pts + 2)],
                intermediate_state: Some(legacy_projection()),
                ..Default::default()
            })
        }
        FixturePage::CanonicalReply => {
            updates_difference::Kind::UpdatesDifference(UpdatesDifferenceCtor {
                other_updates: vec![
                    plain_dm_update(baseline.pts + 1),
                    plain_dm_reply(baseline.pts + 2),
                ],
                state: Some(legacy_projection()),
                ..Default::default()
            })
        }
        FixturePage::CanonicalDifference
        | FixturePage::ProtectedCanonicalDifference
        | FixturePage::InvalidCanonicalDifference => {
            let position = if matches!(page, FixturePage::InvalidCanonicalDifference) {
                baseline.pts + 2
            } else {
                baseline.pts + 1
            };
            let mut update = plain_dm_update(position);
            if matches!(page, FixturePage::ProtectedCanonicalDifference) {
                let Some(uk_update::Kind::UpdateMessage(message)) = update.kind.as_mut() else {
                    unreachable!();
                };
                let envelope = message.message.as_mut().unwrap().envelope.as_mut().unwrap();
                let Some(message_envelope::Payload::Plain(content)) = envelope.payload.as_mut()
                else {
                    unreachable!();
                };
                content.noforwards = true;
            }
            updates_difference::Kind::UpdatesDifference(UpdatesDifferenceCtor {
                other_updates: vec![update],
                state: Some(legacy_projection()),
                ..Default::default()
            })
        }
        _ => updates_difference::Kind::UpdatesDifference(UpdatesDifferenceCtor {
            new_messages: vec![legacy_message],
            state: Some(legacy_projection()),
            state_entries,
            ..Default::default()
        }),
    };
    UpdatesGetDifferenceResponse {
        result: Some(UpdatesDifference { kind: Some(kind) }),
        sync_state: (negotiated && !matches!(page, FixturePage::MissingCursor)).then(|| {
            SyncState {
                pts: baseline.pts
                    + match page {
                        FixturePage::PinnedDialogPush | FixturePage::DeviceInboxRemainder => 0,
                        FixturePage::MixedSlice | FixturePage::CanonicalReply => 2,
                        FixturePage::CanonicalReadReceipts
                        | FixturePage::CanonicalReadReceiptsPush => 4,
                        _ => 1,
                    },
                seq,
                qts: baseline.qts
                    + match page {
                        FixturePage::DeviceInboxUpdate
                        | FixturePage::DeviceInboxSlice
                        | FixturePage::DeviceInboxAck { .. }
                        | FixturePage::DeviceInboxTimedAck { .. }
                        | FixturePage::DeviceInboxDeliveryGuard { .. }
                        | FixturePage::DeviceInboxRecoveryAhead { .. } => 3,
                        FixturePage::DeviceInboxRemainder => 1,
                        _ => 0,
                    },
                date: baseline.date + 1,
                ..baseline.clone()
            }
        }),
    }
    .encode_to_vec()
}

/// Runs a real Noise handshake and captures one difference request over a local WebSocket.
async fn serve_ws(
    listener: TcpListener,
    select_envelope: bool,
    page: FixturePage,
    baseline: SyncState,
    observed: oneshot::Sender<UpdatesGetDifferenceRequest>,
) {
    serve_ws_with_continuation(listener, select_envelope, page, baseline, observed, None).await;
}

/// Optionally stalls a later response until the caller has inspected the preceding result.
async fn serve_ws_with_continuation(
    listener: TcpListener,
    select_envelope: bool,
    page: FixturePage,
    baseline: SyncState,
    observed: oneshot::Sender<UpdatesGetDifferenceRequest>,
    continuation: Option<(Arc<Notify>, Arc<Notify>)>,
) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
    let mut endpoint = ServerEndpoint::new(
        Arc::new(ServerKeySet::single_active(
            SERVER_KEY,
            im_protocol::wire2::channel::now_us() - 1,
        )),
        Arc::new(DefaultAcceptPolicy {
            capabilities: if select_envelope {
                vec![MESSAGE_ENVELOPE_V2.into()]
            } else {
                vec![]
            },
            ..Default::default()
        }),
        TransportKind::Wss,
        RekeyPolicy::default(),
    );
    let mut observed = Some(observed);
    let mut inbox_ack_requests = 0;
    let mut inbox_reads = 0;
    let mut inbox_read_started = None::<std::time::Instant>;
    let mut difference_requests = 0;
    let mut established_baseline = false;
    let mut last_sync_state = baseline.clone();
    let mut sent_snapshot_race = false;
    let mut sent_continuation_error = false;
    let mut served_history = false;
    let mut sent_expired_difference = false;
    let mut refreshed_after_expiry = false;
    let mut baseline_interrupted = false;
    let rebuilt_state = SyncState {
        pts: baseline.pts + 50,
        seq: baseline.seq + 3,
        ..baseline.clone()
    };
    while let Some(Ok(WsMessage::Binary(frame))) = socket.next().await {
        let (event, frames) = endpoint
            .on_frame(&frame, im_protocol::wire2::channel::now_us())
            .expect("fixture wire2 frame should be valid");
        for outgoing in frames {
            socket
                .send(WsMessage::Binary(outgoing.into()))
                .await
                .unwrap();
        }
        match event {
            ServerEvent::Established {
                session,
                auth,
                client_static,
                ..
            } => {
                assert_eq!(auth.access_token, "test-token");
                session.set_authenticated(true);
                let ready = session_message(
                    session_state::AUTHENTICATED,
                    &SessionState {
                        account_ref: "test-account".into(),
                        device_ref: format!(
                            "dev_{}",
                            im_protocol::wire2::device_id_for_static_key(&client_static)
                        ),
                        ..Default::default()
                    },
                );
                for outgoing in session.seal(&ready).unwrap() {
                    socket
                        .send(WsMessage::Binary(outgoing.into()))
                        .await
                        .unwrap();
                }
                if let Some(push) = initial_account_push(page, &baseline) {
                    for outgoing in session.seal(&push).unwrap() {
                        socket
                            .send(WsMessage::Binary(outgoing.into()))
                            .await
                            .unwrap();
                    }
                }
                if matches!(
                    page,
                    FixturePage::Wakeup | FixturePage::DialogSnapshotRace { wakeup: true }
                ) {
                    let wakeup = WireMessage::new(
                        Fields::Wakeup {
                            reason: wakeup_reason::PUSH_OVERFLOW,
                        },
                        Vec::new(),
                    );
                    for outgoing in session.seal(&wakeup).unwrap() {
                        socket
                            .send(WsMessage::Binary(outgoing.into()))
                            .await
                            .unwrap();
                    }
                }
            }
            ServerEvent::Messages(messages) => {
                let session = endpoint.session().unwrap();
                for message in messages {
                    let Fields::Request { request_id, .. } = message.fields else {
                        continue;
                    };
                    let (_, request) = uk::decode_request(&message).unwrap();
                    assert_eq!(request.app_id, 91);
                    let method_id = request.method_id;
                    let mut needs_baseline = false;
                    let mut continuation_error = false;
                    let mut rejected_difference = None;
                    let mut baseline_unavailable = false;
                    let mut inbox_ack = None;
                    let mut inbox_read = None;
                    let mut inbox_temporary_failure = false;
                    let mut inbox_position_ahead = false;
                    let mut ahead_client_qts = baseline.qts;
                    let mut fail_live_recovery = false;
                    let mut response_page = page;
                    let mut response_cursor = baseline.clone();
                    if method_id == ApiMethodId::ApiUpdatesGetdifference as i32 {
                        difference_requests += 1;
                        inbox_position_ahead =
                            matches!(page, FixturePage::DeviceInboxPositionAhead)
                                && difference_requests == 1
                                || matches!(page, FixturePage::DeviceInboxPositionAheadTwice)
                                    && difference_requests <= 2;
                        if matches!(page, FixturePage::PinnedDialogPush) {
                            response_cursor.seq += 1;
                        }
                        let difference =
                            UpdatesGetDifferenceRequest::decode(request.params.as_slice()).unwrap();
                        if let Some(observed) = observed.take() {
                            observed.send(difference).unwrap();
                        } else {
                            match page {
                                FixturePage::MixedSlice => {
                                    response_cursor.pts += 2;
                                    response_cursor.date += 1;
                                    response_page = FixturePage::Resumed;
                                }
                                FixturePage::DeviceInboxSlice
                                | FixturePage::DeviceInboxAck { .. }
                                | FixturePage::DeviceInboxTimedAck { .. }
                                | FixturePage::DeviceInboxDeliveryGuard { .. }
                                | FixturePage::DeviceInboxRecoveryAhead { .. }
                                    if difference_requests == 2 =>
                                {
                                    response_cursor.pts += 1;
                                    response_cursor.qts += 3;
                                    response_cursor.date += 1;
                                    response_page = FixturePage::DeviceInboxRemainder;
                                }
                                FixturePage::DeviceInboxDeliveryGuard { reject_retry: true } => {
                                    let mut replay_cursor = baseline.clone();
                                    replay_cursor.pts += 1;
                                    replay_cursor.date += 2;
                                    assert_eq!(
                                        difference.from_state.as_ref(),
                                        Some(&replay_cursor)
                                    );
                                    assert_eq!((inbox_reads, inbox_ack_requests), (1, 2));
                                    response_cursor = replay_cursor;
                                    response_cursor.qts += 3;
                                    response_page = FixturePage::DeviceInboxRemainder;
                                }
                                FixturePage::DeviceInboxLivePush { fail_commit: true } => {
                                    assert_eq!(difference_requests, 2);
                                    assert_eq!(inbox_ack_requests, 0);
                                    fail_live_recovery = true;
                                }
                                FixturePage::DeviceInboxLiveOverflow => {
                                    assert_eq!(
                                        (difference_requests, inbox_reads, inbox_ack_requests),
                                        (2, 0, 0)
                                    );
                                    response_page = FixturePage::DeviceInboxUpdate;
                                }
                                FixturePage::DeviceInboxPositionAhead
                                | FixturePage::DeviceInboxPositionAheadTwice => {
                                    assert_eq!(difference_requests, 2);
                                    response_cursor.qts -= 2;
                                    ahead_client_qts = response_cursor.qts;
                                    response_page = FixturePage::Resumed;
                                }
                                FixturePage::Reauthorized => {}
                                FixturePage::CanonicalHistoryReset(mode)
                                    if !sent_expired_difference =>
                                {
                                    rejected_difference = Some(mode);
                                    sent_expired_difference = true;
                                }
                                FixturePage::CanonicalHistoryReset(_) => {
                                    assert!(
                                        refreshed_after_expiry,
                                        "reset must establish a fresh baseline"
                                    );
                                    response_cursor = rebuilt_state.clone();
                                }
                                _ => panic!("unexpected second difference request"),
                            }
                            if !matches!(
                                page,
                                FixturePage::DeviceInboxDeliveryGuard { reject_retry: true }
                            ) || difference_requests <= 2
                            {
                                assert_eq!(difference.from_state.as_ref(), Some(&response_cursor));
                            }
                            if matches!(page, FixturePage::MixedSlice) {
                                response_cursor.date += 1;
                            }
                            if matches!(page, FixturePage::DeviceInboxLiveOverflow) {
                                response_cursor.qts += 1;
                            }
                        }
                        needs_baseline =
                            matches!(page, FixturePage::Reauthorized) && !established_baseline;
                    } else if method_id == ApiMethodId::ApiMessagesGetInbox as i32 {
                        inbox_reads += 1;
                        let request =
                            MessagesGetInboxRequest::decode(request.params.as_slice()).unwrap();
                        inbox_read = Some(match page {
                            FixturePage::DeviceInboxDeliveryGuard { reject_retry } => {
                                assert_eq!((inbox_reads, inbox_ack_requests), (1, 1));
                                assert_eq!(request.after_qts, baseline.qts);
                                let covered_qts = baseline.qts + if reject_retry { 5 } else { 3 };
                                MessagesGetInboxResponse {
                                    entries: vec![fixture_device_update(baseline.qts + 3)],
                                    covered_qts,
                                    head_qts: baseline.qts + 5,
                                    has_more: covered_qts < baseline.qts + 5,
                                    key_counts: None,
                                }
                            }
                            FixturePage::DeviceInboxLiveGap => {
                                assert!((1..=2).contains(&inbox_reads));
                                assert_eq!(inbox_ack_requests, 0);
                                let after = baseline.qts + 2 * (inbox_reads - 1);
                                assert_eq!(request.after_qts, after);
                                if inbox_reads == 1 {
                                    let (requested, respond) = continuation.as_ref().unwrap();
                                    requested.notify_one();
                                    respond.notified().await;
                                }
                                MessagesGetInboxResponse {
                                    entries: vec![fixture_device_update(after + 2)],
                                    covered_qts: after + 2,
                                    head_qts: baseline.qts + 4,
                                    has_more: inbox_reads == 1,
                                    key_counts: None,
                                }
                            }
                            FixturePage::DeviceInboxLiveInFlight => {
                                assert_eq!((inbox_reads, inbox_ack_requests), (1, 0));
                                assert_eq!(request.after_qts, baseline.qts);
                                let incoming = account_push(vec![
                                    device_inbox_push_update(baseline.qts + 1),
                                    device_inbox_push_update(baseline.qts + 3),
                                    plain_dm_update(baseline.pts + 1),
                                ]);
                                for outgoing in session.seal(&incoming).unwrap() {
                                    socket
                                        .send(WsMessage::Binary(outgoing.into()))
                                        .await
                                        .unwrap();
                                }
                                let (requested, respond) = continuation.as_ref().unwrap();
                                requested.notify_one();
                                respond.notified().await;
                                MessagesGetInboxResponse {
                                    entries: vec![fixture_device_update(baseline.qts + 2)],
                                    covered_qts: baseline.qts + 2,
                                    head_qts: baseline.qts + 2,
                                    has_more: false,
                                    key_counts: None,
                                }
                            }
                            FixturePage::DeviceInboxLiveRetry => {
                                assert!(inbox_reads <= 3);
                                assert_eq!(
                                    (inbox_ack_requests, request.after_qts),
                                    (0, baseline.qts)
                                );
                                if let Some(started) = inbox_read_started {
                                    assert!(
                                        started.elapsed()
                                            >= Duration::from_secs((inbox_reads - 1) as u64)
                                    );
                                }
                                if inbox_reads == 3 {
                                    let (requested, respond) = continuation.as_ref().unwrap();
                                    requested.notify_one();
                                    respond.notified().await;
                                } else {
                                    inbox_read_started = Some(std::time::Instant::now());
                                    inbox_temporary_failure = true;
                                }
                                MessagesGetInboxResponse {
                                    entries: vec![fixture_device_update(baseline.qts + 2)],
                                    covered_qts: baseline.qts + 2,
                                    head_qts: baseline.qts + 2,
                                    has_more: false,
                                    key_counts: None,
                                }
                            }
                            FixturePage::DeviceInboxLiveAhead { repeat }
                            | FixturePage::DeviceInboxRecoveryAhead { repeat } => {
                                let during_confirmation =
                                    matches!(page, FixturePage::DeviceInboxRecoveryAhead { .. });
                                assert_eq!(inbox_ack_requests, i64::from(during_confirmation));
                                let corrected_qts = baseline.qts - 2;
                                if inbox_reads == 1 {
                                    assert_eq!(request.after_qts, baseline.qts);
                                    inbox_position_ahead = true;
                                } else {
                                    assert_eq!(inbox_reads, 2);
                                    assert_eq!(request.after_qts, corrected_qts);
                                    ahead_client_qts = corrected_qts;
                                    inbox_position_ahead = repeat;
                                    if let Some((requested, respond)) =
                                        continuation.as_ref().filter(|_| !during_confirmation)
                                    {
                                        requested.notify_one();
                                        respond.notified().await;
                                    }
                                }
                                MessagesGetInboxResponse {
                                    entries: Vec::new(),
                                    covered_qts: corrected_qts,
                                    head_qts: corrected_qts,
                                    has_more: false,
                                    key_counts: None,
                                }
                            }
                            _ => panic!("unexpected inbox read"),
                        });
                    } else if method_id == ApiMethodId::ApiMessagesAckInbox as i32 {
                        inbox_ack_requests += 1;
                        let ack =
                            MessagesAckInboxRequest::decode(request.params.as_slice()).unwrap();
                        let expected_coverage = if matches!(
                            page,
                            FixturePage::DeviceInboxLivePush { .. }
                                | FixturePage::DeviceInboxLiveGap
                                | FixturePage::DeviceInboxLiveInFlight
                                | FixturePage::DeviceInboxLiveRetry
                                | FixturePage::DeviceInboxLiveAhead { .. }
                                | FixturePage::DeviceInboxLiveReorder
                        ) {
                            baseline.qts
                        } else {
                            baseline.qts + 4
                        };
                        assert_eq!(last_sync_state.qts, expected_coverage);
                        let failure = match page {
                            FixturePage::DeviceInboxAck { reject } => {
                                assert_eq!(ack.max_qts, last_sync_state.qts);
                                reject.then_some(503)
                            }
                            FixturePage::DeviceInboxTimedAck { reject_first } => {
                                assert!(inbox_ack_requests <= if reject_first { 2 } else { 1 });
                                assert_eq!(ack.max_qts, last_sync_state.qts);
                                if inbox_ack_requests == 2 {
                                    let (received, respond) =
                                        continuation.as_ref().expect("retry fixture");
                                    received.notify_one();
                                    respond.notified().await;
                                }
                                (reject_first && inbox_ack_requests == 1).then_some(503)
                            }
                            FixturePage::DeviceInboxDeliveryGuard { reject_retry } => {
                                assert!((1..=2).contains(&inbox_ack_requests));
                                assert_eq!(inbox_reads, inbox_ack_requests - 1);
                                let target = if inbox_ack_requests == 1 || reject_retry {
                                    4
                                } else {
                                    3
                                };
                                assert_eq!(ack.max_qts, baseline.qts + target);
                                (inbox_ack_requests == 1 || reject_retry).then_some(400)
                            }
                            FixturePage::DeviceInboxRecoveryAhead { .. } => {
                                assert_eq!(
                                    (difference_requests, inbox_reads, inbox_ack_requests),
                                    (2, 0, 1)
                                );
                                assert_eq!(ack.max_qts, baseline.qts + 4);
                                Some(400)
                            }
                            FixturePage::DeviceInboxLivePush { fail_commit: false } => {
                                assert_eq!((difference_requests, inbox_ack_requests), (1, 1));
                                assert_eq!(ack.max_qts, baseline.qts + 2);
                                None
                            }
                            FixturePage::DeviceInboxLiveGap => {
                                assert_eq!(
                                    (difference_requests, inbox_reads, inbox_ack_requests),
                                    (1, 2, 1)
                                );
                                assert_eq!(ack.max_qts, baseline.qts + 4);
                                None
                            }
                            FixturePage::DeviceInboxLiveReorder => {
                                assert_eq!(
                                    (difference_requests, inbox_reads, inbox_ack_requests),
                                    (1, 0, 1)
                                );
                                assert_eq!(ack.max_qts, baseline.qts + 3);
                                None
                            }
                            FixturePage::DeviceInboxLiveInFlight => {
                                assert_eq!(
                                    (difference_requests, inbox_reads, inbox_ack_requests),
                                    (1, 1, 1)
                                );
                                assert_eq!(ack.max_qts, baseline.qts + 3);
                                None
                            }
                            FixturePage::DeviceInboxLiveOverflow => {
                                assert_eq!(
                                    (difference_requests, inbox_reads, inbox_ack_requests),
                                    (2, 0, 1)
                                );
                                assert_eq!(ack.max_qts, baseline.qts + 4);
                                None
                            }
                            FixturePage::DeviceInboxLiveRetry => {
                                assert_eq!(
                                    (difference_requests, inbox_reads, inbox_ack_requests),
                                    (1, 3, 1)
                                );
                                assert_eq!(ack.max_qts, baseline.qts + 2);
                                None
                            }
                            _ => panic!("unexpected inbox acknowledgment"),
                        };
                        inbox_ack = Some(failure);
                    } else if method_id == ApiMethodId::ApiMessagesGethistory as i32 {
                        if served_history {
                            assert!(
                                refreshed_after_expiry,
                                "covered history must be read from storage"
                            );
                            response_page = FixturePage::CanonicalHistoryRebuilt;
                        }
                        served_history = true;
                        let history =
                            MessagesGetHistoryRequest::decode(request.params.as_slice()).unwrap();
                        assert_eq!(history.before_conv_seq, WIDE_CONVERSATION_SEQ + 1);
                    } else if method_id == ApiMethodId::ApiUpdatesGetstate as i32 {
                        if sent_expired_difference {
                            assert!(!refreshed_after_expiry);
                            if matches!(
                                page,
                                FixturePage::CanonicalHistoryReset(
                                    HistoryResetMode::InterruptedBaseline
                                )
                            ) && !baseline_interrupted
                            {
                                baseline_interrupted = true;
                                baseline_unavailable = true;
                            } else {
                                refreshed_after_expiry = true;
                            }
                            response_cursor = rebuilt_state.clone();
                            // The device's local acknowledged position must survive the PLAIN rebuild.
                            response_cursor.qts += 1;
                        } else {
                            assert!(!established_baseline);
                            established_baseline = true;
                        }
                    } else if method_id == ApiMethodId::ApiMessagesGetdialogs as i32 {
                        assert!(
                            observed.is_none(),
                            "a dialog snapshot must follow getDifference"
                        );
                        response_cursor = last_sync_state.clone();
                        let params = im_protocol::protocol::MessagesGetDialogsRequest::decode(
                            request.params.as_slice(),
                        )
                        .unwrap();
                        if matches!(
                            page,
                            FixturePage::DialogSnapshot | FixturePage::DialogSnapshotAuto
                        ) && !params.cursor.is_empty()
                        {
                            response_page = FixturePage::DialogSnapshotResume;
                            if !sent_continuation_error {
                                let (requested, release) =
                                    continuation.as_ref().expect("pause fixture");
                                if matches!(page, FixturePage::DialogSnapshotAuto) {
                                    last_sync_state.pts += 1;
                                    let push = account_push(vec![next_plain_dm_update(
                                        last_sync_state.pts,
                                    )]);
                                    for frame in session.seal(&push).unwrap() {
                                        socket.send(WsMessage::Binary(frame.into())).await.unwrap();
                                    }
                                    continuation_error = true;
                                    sent_continuation_error = true;
                                }
                                requested.notify_one();
                                release.notified().await;
                            }
                        }
                        let expected_cursor =
                            if matches!(response_page, FixturePage::DialogSnapshotResume) {
                                "dialog-page-2"
                            } else {
                                ""
                            };
                        assert_eq!(params.cursor, expected_cursor);
                        if matches!(page, FixturePage::DialogSnapshotRace { .. })
                            && !sent_snapshot_race
                        {
                            sent_snapshot_race = true;
                            last_sync_state.pts += 1;
                            last_sync_state.seq += 1;
                            let push = account_push(vec![
                                next_plain_dm_update(last_sync_state.pts),
                                UkUpdate {
                                    kind: Some(uk_update::Kind::UpdateState(UpdateStateCtor {
                                        entry: Some(dialog_pin_entry(
                                            last_sync_state.seq,
                                            PINNED_DM_KEY,
                                            0,
                                        )),
                                    })),
                                },
                            ]);
                            for outgoing in session.seal(&push).unwrap() {
                                socket
                                    .send(WsMessage::Binary(outgoing.into()))
                                    .await
                                    .unwrap();
                            }
                        }
                    }
                    let result = if inbox_position_ahead {
                        api_response::Result::Error(ApiError {
                            code: 400,
                            message: "RPC error: 400 - SYNC_POSITION_AHEAD".into(),
                            details: serde_json::json!({
                                "queue": "qts",
                                "client": ahead_client_qts.to_string(),
                                "server": (ahead_client_qts - 2).to_string(),
                            })
                            .to_string(),
                            ..Default::default()
                        })
                    } else if fail_live_recovery {
                        api_response::Result::Error(ApiError {
                            code: 503,
                            message: "live cursor rollback fixture".into(),
                            ..Default::default()
                        })
                    } else if inbox_temporary_failure {
                        api_response::Result::Error(ApiError {
                            code: 503,
                            message: "IM_ENVELOPE_SYNC_UNAVAILABLE".into(),
                            ..Default::default()
                        })
                    } else if let Some(page) = inbox_read {
                        api_response::Result::Data(page.encode_to_vec())
                    } else if let Some(failure) = inbox_ack {
                        if let Some(code) = failure {
                            api_response::Result::Error(ApiError {
                                code,
                                message: match code {
                                    400 if inbox_ack_requests == 1 => {
                                        im_protocol::error::ProtocolError::RpcError {
                                            code,
                                            message: "QTS_ACK_BEYOND_DELIVERED".into(),
                                        }
                                        .to_string()
                                    }
                                    400 => "QTS_ACK_BEYOND_DELIVERED".into(),
                                    _ => "fixture inbox acknowledgment unavailable".into(),
                                },
                                ..Default::default()
                            })
                        } else {
                            api_response::Result::Data(
                                MessagesAckInboxResponse {
                                    acked: 2,
                                    key_counts: None,
                                }
                                .encode_to_vec(),
                            )
                        }
                    } else if matches!(rejected_difference, Some(HistoryResetMode::AheadSeq)) {
                        api_response::Result::Error(ApiError {
                            code: 400,
                            message: "SYNC_POSITION_AHEAD".into(),
                            details:
                                r#"{"queue":"seq","client":"2147483688","server":"2147483687"}"#
                                    .into(),
                            ..Default::default()
                        })
                    } else if rejected_difference.is_some() {
                        api_response::Result::Data(
                            UpdatesGetDifferenceResponse {
                                result: Some(UpdatesDifference {
                                    kind: Some(updates_difference::Kind::UpdatesDifferenceTooLong(
                                        im_protocol::protocol::UpdatesDifferenceTooLongCtor {
                                            pts: i32::MAX,
                                            pts_too_long: true,
                                            state: Some(rebuilt_state.clone()),
                                            ..Default::default()
                                        },
                                    )),
                                }),
                                sync_state: Some(rebuilt_state.clone()),
                            }
                            .encode_to_vec(),
                        )
                    } else if baseline_unavailable {
                        api_response::Result::Error(ApiError {
                            code: 503,
                            message: "temporary baseline failure".into(),
                            ..Default::default()
                        })
                    } else if needs_baseline {
                        api_response::Result::Error(ApiError {
                            code: 428,
                            message: "SYNC_BASELINE_REQUIRED".into(),
                            ..Default::default()
                        })
                    } else if continuation_error {
                        api_response::Result::Error(ApiError {
                            code: 503,
                            message: "temporary dialog store failure".into(),
                            ..Default::default()
                        })
                    } else {
                        let data = response_for(
                            method_id,
                            &response_cursor,
                            session.has_capability(MESSAGE_ENVELOPE_V2),
                            response_page,
                        );
                        if method_id == ApiMethodId::ApiUpdatesGetdifference as i32 {
                            if let Some(state) =
                                UpdatesGetDifferenceResponse::decode(data.as_slice())
                                    .unwrap()
                                    .sync_state
                            {
                                last_sync_state = state;
                            }
                        }
                        api_response::Result::Data(data)
                    };
                    let response = uk::response_message(
                        request_id,
                        method_id,
                        &ApiResponse {
                            request_id: request.request_id,
                            success: !matches!(result, api_response::Result::Error(_)),
                            result: Some(result),
                            ..Default::default()
                        },
                    );
                    for outgoing in session.seal(&response).unwrap() {
                        socket
                            .send(WsMessage::Binary(outgoing.into()))
                            .await
                            .unwrap();
                    }
                    if method_id == ApiMethodId::ApiMessagesGetInbox as i32
                        && inbox_reads == 2
                        && inbox_position_ahead
                    {
                        let (sent, release) = continuation.as_ref().expect("fatal inbox fixture");
                        release.notified().await;
                        let push = account_push(vec![state_update(baseline.seq + 1)]);
                        for outgoing in session.seal(&push).unwrap() {
                            socket
                                .send(WsMessage::Binary(outgoing.into()))
                                .await
                                .unwrap();
                        }
                        sent.notify_one();
                    }
                    if method_id == ApiMethodId::ApiUpdatesGetdifference as i32
                        && (difference_requests == 1 || fail_live_recovery)
                        && matches!(
                            page,
                            FixturePage::DeviceInboxLivePush { .. }
                                | FixturePage::DeviceInboxLiveGap
                                | FixturePage::DeviceInboxLiveInFlight
                                | FixturePage::DeviceInboxLiveRetry
                                | FixturePage::DeviceInboxLiveReorder
                                | FixturePage::DeviceInboxLiveOverflow
                                | FixturePage::DeviceInboxLiveAhead { .. }
                        )
                    {
                        let (recovery, send_pushes) =
                            continuation.as_ref().expect("live inbox fixture");
                        if fail_live_recovery {
                            recovery.notify_one();
                            continue;
                        }
                        send_pushes.notified().await;
                        let packets = match page {
                            FixturePage::DeviceInboxLiveGap => vec![account_push(vec![
                                device_inbox_push_update(baseline.qts + 4),
                                plain_dm_update(baseline.pts + 1),
                            ])],
                            FixturePage::DeviceInboxLiveAhead { .. } => vec![account_push(vec![
                                device_inbox_push_update(baseline.qts + 2),
                                plain_dm_update(baseline.pts + 1),
                            ])],
                            FixturePage::DeviceInboxLiveInFlight
                            | FixturePage::DeviceInboxLiveRetry => {
                                vec![account_push(vec![device_inbox_push_update(
                                    baseline.qts + 2,
                                )])]
                            }
                            FixturePage::DeviceInboxLiveReorder => vec![
                                account_push(vec![device_inbox_push_update(baseline.qts + 3)]),
                                account_push(vec![device_inbox_push_update(baseline.qts + 3)]),
                                account_push(vec![device_inbox_push_update(baseline.qts + 1)]),
                                account_push(vec![
                                    device_inbox_push_update(baseline.qts + 2),
                                    plain_dm_update(baseline.pts + 1),
                                ]),
                            ],
                            FixturePage::DeviceInboxLiveOverflow => vec![
                                account_push(vec![device_inbox_push_update(baseline.qts + 3)]),
                                account_push(vec![
                                    device_inbox_push_update(baseline.qts + 4),
                                    plain_dm_update(baseline.pts + 1),
                                ]),
                            ],
                            _ => vec![
                                account_push(vec![device_inbox_push_update(baseline.qts + 1)]),
                                account_push(vec![device_inbox_push_update(baseline.qts + 1)]),
                                account_push(vec![
                                    device_inbox_push_update(baseline.qts + 2),
                                    plain_dm_update(baseline.pts + 1),
                                ]),
                            ],
                        };
                        for packet in packets {
                            for outgoing in session.seal(&packet).unwrap() {
                                socket
                                    .send(WsMessage::Binary(outgoing.into()))
                                    .await
                                    .unwrap();
                            }
                        }
                    }
                }
            }
            ServerEvent::Offered { .. } => {}
        }
    }
}

/// Starts the production SDK client and storage manager over one negotiated connection.
async fn synchronize_over_wire2(
    select_envelope: bool,
    page: FixturePage,
) -> (
    Result<(), SdkError>,
    UpdatesGetDifferenceRequest,
    Arc<RusqliteUpdatesStorage>,
) {
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
    let (result, request) = sync_with_existing_store(
        select_envelope,
        page,
        storage.clone(),
        DEVICE_KEY,
        wide_baseline(),
    )
    .await;
    (result, request, storage)
}

/// Starts an SDK authorization with a chosen device on the same application database.
async fn sync_with_existing_store(
    select_envelope: bool,
    page: FixturePage,
    storage: Arc<dyn UpdatesStorage>,
    device_key: [u8; 32],
    baseline: SyncState,
) -> (Result<(), SdkError>, UpdatesGetDifferenceRequest) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (tx, mut rx) = oneshot::channel();
    let server = tokio::spawn(serve_ws(listener, select_envelope, page, baseline, tx));
    let runtime = connect_fixture_client(url, device_key).await;
    let client = runtime.client();
    assert_eq!(
        client
            .session_handle()
            .unwrap()
            .has_capability(MESSAGE_ENVELOPE_V2),
        select_envelope
    );
    let rpc = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
    let config = UpdatesConfig {
        current_user_id: matches!(page, FixturePage::CanonicalReadReceipts).then_some(8801),
        qts_confirm_batch_size: if matches!(page, FixturePage::DeviceInboxAck { .. }) {
            1
        } else {
            UpdatesConfig::default().qts_confirm_batch_size
        },
        max_difference_recursion: if matches!(
            page,
            FixturePage::MixedSlice
                | FixturePage::DeviceInboxSlice
                | FixturePage::DeviceInboxAck { .. }
        ) {
            2
        } else {
            1
        },
        ..Default::default()
    };
    let result = async {
        if matches!(page, FixturePage::LazyInitialization) {
            return SdkApi::with_updates_runtime(storage, rpc, &config)
                .with_app_id(91)
                .trigger_updates_sync_once()
                .await;
        }
        UpdatesSyncManager::new(storage, rpc, config)
            .initialize()
            .await
    };
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::select! {
            result = result => result,
            result = client.receive_loop() => panic!("wire receive loop ended during sync: {result:?}"),
        }
    }).await.expect("SDK sync must finish on the authenticated wire2 connection");

    let request = rx.try_recv().unwrap_or_else(|error| {
        panic!(
            "fixture did not receive getDifference: {error}, synchronization returned {result:?}"
        )
    });
    server.abort();
    (result, request)
}

/// Connects an authenticated production runtime with the fixture's app and device key.
async fn connect_fixture_client(url: String, device_key: [u8; 32]) -> ProtocolClientRuntime {
    let mut wire = WireClientConfig::new(
        PinnedServerKey::from_public(x25519_public(&SERVER_KEY)),
        "test-host",
    );
    wire.static_private_key = Some(device_key);
    wire.access_token = Some("test-token".into());
    wire.capabilities.push(MESSAGE_ENVELOPE_V2.into());
    let runtime = ProtocolClientRuntime::connect_with_client_config(
        TransportConfig {
            server_url: url,
            preferred_transport: Some(TransportType::WebSocket),
            ..Default::default()
        },
        ClientConfig {
            wire: Some(wire),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    runtime.set_app_id(91).unwrap();
    runtime.client().start().await.unwrap();
    runtime
}

#[derive(Default)]
struct MessageCommitted(Notify);

impl UpdateListener for MessageCommitted {
    /// Wakes the assertion after the difference page publishes its committed message.
    fn on_update(&self, update: SdkUpdate) {
        if matches!(update, SdkUpdate::NewMessage { .. }) {
            self.0.notify_one();
        }
    }
}

/// Captures the device reset event published after an atomic correction.
struct InboxResets(tokio::sync::mpsc::UnboundedSender<(i64, i64)>);

impl UpdateListener for InboxResets {
    /// Records the affected range when the server's confirmed QTS replaces a local position.
    fn on_update(&self, update: SdkUpdate) {
        if let SdkUpdate::EncryptedSessionGap {
            from_qts,
            to_qts,
            reason,
            ..
        } = update
        {
            if reason == "position_reset" {
                self.0
                    .send((from_qts, to_qts))
                    .expect("inbox reset listener is active");
            }
        }
    }
}

/// Captures public sync errors from the authenticated updates runtime.
struct SyncErrors(tokio::sync::mpsc::UnboundedSender<(SyncErrorReason, bool)>);

impl UpdateListener for SyncErrors {
    /// Records the public error reason and whether the connection remains usable.
    fn on_update(&self, update: SdkUpdate) {
        if let SdkUpdate::SyncError { reason, fatal } = update {
            self.0
                .send((reason, fatal))
                .expect("sync error listener is active");
        }
    }
}

/// Retains dialog updates emitted by the SDK after a committed sync batch.
struct DialogChanges(tokio::sync::mpsc::UnboundedSender<LocalDialog>);

impl UpdateListener for DialogChanges {
    fn on_update(&self, update: SdkUpdate) {
        if let SdkUpdate::DialogUpdated { dialog } = update {
            self.0.send(dialog).expect("dialog listener is active");
        }
    }
}

/// The real Wire2 receiver writes a contiguous PLAIN DM and its device cursor without polling.
#[tokio::test]
async fn should_atomically_commit_a_contiguous_full_width_plain_dm_push() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (observed, mut request) = oneshot::channel();
    let baseline = wide_baseline();
    let server = tokio::spawn(serve_ws(
        listener,
        true,
        FixturePage::PlainPush,
        baseline.clone(),
        observed,
    ));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let scope = scope_for_key(&DEVICE_KEY);
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
    let before = LocalUpdatesState {
        app_id: 91,
        pts: baseline.pts,
        qts: baseline.qts,
        seq: baseline.seq,
        date: baseline.date,
    };
    storage
        .save_envelope_sync_state(&scope, &before)
        .await
        .unwrap();
    let api = SdkApi::with_updates_runtime(
        storage.clone(),
        Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime)),
        &UpdatesConfig {
            current_user_id: Some(8801),
            ..Default::default()
        },
    )
    .with_app_id(91);
    let committed = Arc::new(MessageCommitted::default());
    api.register_update_listener(committed.clone()).unwrap();
    runtime.start_receive_loop();

    tokio::time::timeout(Duration::from_secs(3), committed.0.notified())
        .await
        .expect("Wire2 PLAIN DM PUSH should commit a message");
    assert!(storage
        .message_exists(1, 3301, WIDE_CONVERSATION_SEQ)
        .await
        .unwrap());
    let messages = storage
        .get_messages_backward(1, 3301, i64::MAX, 1)
        .await
        .unwrap();
    let message = &messages[0];
    assert_eq!(message.message_id, WIDE_CONVERSATION_SEQ);
    assert_eq!(message.from_id, 3301);
    assert_eq!(message.date, 123);
    assert_eq!(
        message.message_text.as_deref(),
        Some("wide realtime message")
    );
    assert!(!message.is_outgoing);
    assert_eq!(
        storage
            .get_dialog(1, 3301)
            .await
            .unwrap()
            .unwrap()
            .top_message,
        WIDE_CONVERSATION_SEQ
    );
    assert_eq!(
        storage.get_envelope_sync_state(&scope).await.unwrap(),
        Some(LocalUpdatesState {
            pts: before.pts + 1,
            ..before
        })
    );
    assert!(matches!(
        request.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    assert!(runtime.drain_received_updates().is_empty());
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// State-only and mixed packets update independent queues and ignore an already covered SEQ.
#[tokio::test]
async fn should_commit_a_contiguous_wire2_state_push_without_requesting_a_difference() {
    for (page, adds_message) in [
        (FixturePage::StatePush, false),
        (FixturePage::MixedAccountPush, true),
    ] {
        assert_contiguous_state_push(page, adds_message).await;
    }
}

/// Dialog reads and listeners both reflect the same committed device pin.
#[tokio::test]
async fn should_project_and_notify_when_the_wire2_pin_is_committed() {
    use mp_sdk_core::updates::redb_storage::RedbUpdatesStorage;
    let dir = tempfile::tempdir().unwrap();
    let redb = dir.path().join("dialog-pins.redb");
    for storage in [
        Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap())
            as Arc<dyn UpdatesStorage>,
        Arc::new(RedbUpdatesStorage::open_with_app_id(redb.to_str().unwrap(), 91).unwrap()),
    ] {
        assert_committed_dialog_pin_lifecycle(storage).await;
    }
}

/// Checks sorting, scoped storage and notifications on one production backend.
async fn assert_committed_dialog_pin_lifecycle(storage: Arc<dyn UpdatesStorage>) {
    // given
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (observed, request) = oneshot::channel();
    let baseline = wide_baseline();
    let server = tokio::spawn(serve_ws(
        listener,
        true,
        FixturePage::PinnedDialogPush,
        baseline.clone(),
        observed,
    ));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let scope = scope_for_key(&DEVICE_KEY);
    storage
        .save_envelope_sync_state(
            &scope,
            &LocalUpdatesState {
                app_id: 91,
                pts: baseline.pts,
                qts: baseline.qts,
                seq: baseline.seq,
                date: baseline.date,
            },
        )
        .await
        .unwrap();
    for (user_id, updated_at) in [(3301, 10), (4402, 40), (5503, 30), (6604, 20)] {
        let mut dialog = LocalDialog::from_proto(&DialogCtor {
            peer: Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id,
                    app_id: Some(91),
                })),
            }),
            ..Default::default()
        });
        dialog.updated_at = updated_at;
        storage.upsert_dialog(&dialog).await.unwrap();
    }
    for other_scope in [
        scope_for_key(&[0x66; 32]),
        EnvelopeSyncScope {
            account_ref: "another-account".into(),
            ..scope.clone()
        },
    ] {
        storage
            .save_envelope_state_entry(
                &other_scope,
                &dialog_pin_entry(baseline.seq + 15, "dialog:dm:4402:8801:pinned", 9),
            )
            .await
            .unwrap();
    }
    storage
        .save_envelope_state_entry(
            &scope,
            &dialog_pin_entry(baseline.seq, "dialog:dm:4402:9910:pinned", 10),
        )
        .await
        .unwrap();
    let api = SdkApi::with_updates_runtime(
        storage.clone(),
        Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime)),
        &UpdatesConfig {
            current_user_id: Some(8801),
            ..Default::default()
        },
    )
    .with_app_id(91);
    let (changes, mut changed_dialogs) = tokio::sync::mpsc::unbounded_channel();
    api.register_update_listener(Arc::new(DialogChanges(changes)))
        .unwrap();
    runtime.start_receive_loop();
    tokio::time::timeout(Duration::from_secs(3), async {
        while storage
            .get_envelope_state_entry(&scope, PINNED_DM_KEY)
            .await
            .unwrap()
            .is_none()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("expected the committed device state");

    // when
    let first = api.get_dialogs_page(0, 1, 0).await.unwrap();
    let second = api.get_dialogs_page(0, 1, 1).await.unwrap();
    let detail = api.get_dialog(1, 3301).await.unwrap().unwrap();
    let event = tokio::time::timeout(Duration::from_secs(3), changed_dialogs.recv())
        .await
        .expect("expected a dialog update after the committed device pin")
        .unwrap();
    // then
    assert_eq!(
        (first.dialogs[0].peer_id, first.dialogs[0].pinned_order),
        (3301, 4)
    );
    assert_eq!(
        (second.dialogs[0].peer_id, second.dialogs[0].pinned_order),
        (4402, 0)
    );
    assert!(detail.is_pinned);
    assert_eq!(detail.pinned_order, 4);
    assert_eq!(
        (event.peer_id, event.is_pinned, event.pinned_order),
        (3301, true, 4)
    );
    assert_eq!(
        storage
            .get_envelope_sync_state(&scope)
            .await
            .unwrap()
            .unwrap()
            .seq,
        baseline.seq + 1
    );
    assert!(
        !storage
            .get_dialog(1, 3301)
            .await
            .unwrap()
            .unwrap()
            .is_pinned
    );
    api.trigger_updates_sync_once().await.unwrap();
    let requested = request.await.unwrap().from_state.unwrap();
    assert_eq!(
        (requested.pts, requested.seq, requested.qts),
        (baseline.pts, baseline.seq + 1, baseline.qts)
    );
    let event = tokio::time::timeout(Duration::from_secs(3), changed_dialogs.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (event.peer_id, event.is_pinned, event.pinned_order),
        (3301, false, 0)
    );
    assert!(matches!(
        changed_dialogs.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    let first = api.get_dialogs_page(0, 1, 0).await.unwrap();
    assert_eq!(first.dialogs[0].peer_id, 4402);
    assert_eq!(
        storage
            .get_envelope_sync_state(&scope)
            .await
            .unwrap()
            .unwrap()
            .seq,
        baseline.seq + 2
    );
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// Checks real socket delivery with and without an accompanying PTS update.
async fn assert_contiguous_state_push(page: FixturePage, adds_message: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (observed, mut request) = oneshot::channel();
    let baseline = wide_baseline();
    let server = tokio::spawn(serve_ws(listener, true, page, baseline.clone(), observed));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let scope = scope_for_key(&DEVICE_KEY);
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
    let before = LocalUpdatesState {
        app_id: 91,
        pts: baseline.pts,
        qts: baseline.qts,
        seq: baseline.seq,
        date: baseline.date,
    };
    storage
        .save_envelope_sync_state(&scope, &before)
        .await
        .unwrap();
    let api = SdkApi::with_updates_runtime(
        storage.clone(),
        Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime)),
        &UpdatesConfig::default(),
    )
    .with_app_id(91);
    runtime.start_receive_loop();
    let entry = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(entry) = storage
                .get_envelope_state_entry(&scope, "state-push")
                .await
                .unwrap()
            {
                return entry;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("a contiguous state PUSH should commit its entry");
    assert_eq!(
        (entry.seq, entry.rev, entry.data),
        (before.seq + 1, 3, None)
    );
    assert_eq!(
        storage.get_envelope_sync_state(&scope).await.unwrap(),
        Some(LocalUpdatesState {
            pts: before.pts + i64::from(adds_message),
            seq: before.seq + 1,
            ..before
        })
    );
    assert_eq!(
        storage
            .message_exists(1, 3301, WIDE_CONVERSATION_SEQ)
            .await
            .unwrap(),
        adds_message
    );
    assert!(matches!(
        request.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    assert!(runtime.drain_received_updates().is_empty());
    drop(api);
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// The entire mixed PUSH defers to difference if a later entry skips the next SEQ.
#[tokio::test]
async fn should_recover_a_state_push_gap_from_the_last_committed_positions() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (observed, request) = oneshot::channel();
    let baseline = wide_baseline();
    let server = tokio::spawn(serve_ws(
        listener,
        true,
        FixturePage::StateGapPush,
        baseline.clone(),
        observed,
    ));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let scope = scope_for_key(&DEVICE_KEY);
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
    let before = LocalUpdatesState {
        app_id: 91,
        pts: baseline.pts,
        qts: baseline.qts,
        seq: baseline.seq,
        date: baseline.date,
    };
    storage
        .save_envelope_sync_state(&scope, &before)
        .await
        .unwrap();
    let api = SdkApi::with_updates_runtime(
        storage.clone(),
        Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime)),
        &UpdatesConfig::default(),
    )
    .with_app_id(91);
    let committed = Arc::new(MessageCommitted::default());
    api.register_update_listener(committed.clone()).unwrap();
    runtime.start_receive_loop();

    let request = tokio::time::timeout(Duration::from_secs(3), request)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(request.from_state, Some(baseline));
    tokio::time::timeout(Duration::from_secs(3), committed.0.notified())
        .await
        .unwrap();
    assert_eq!(
        storage.get_envelope_sync_state(&scope).await.unwrap(),
        Some(LocalUpdatesState {
            pts: before.pts + 1,
            seq: before.seq + 6,
            date: before.date + 1,
            ..before
        })
    );
    assert!(storage
        .get_envelope_state_entry(&scope, "state-fixture")
        .await
        .unwrap()
        .is_some());
    assert!(storage
        .get_envelope_state_entry(&scope, "state-push")
        .await
        .unwrap()
        .is_none());
    assert!(!storage
        .message_exists(1, 3301, WIDE_CONVERSATION_SEQ)
        .await
        .unwrap());
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// Rejected PTS persistence must roll back the account packet and recover from its durable position.
#[tokio::test]
async fn should_request_difference_from_the_old_cursor_after_a_push_batch_rolls_back() {
    for page in [
        FixturePage::MixedAccountPush,
        FixturePage::CanonicalReadReceiptsPush,
    ] {
        assert_push_batch_rollback(page).await;
    }
}

/// Forces the cursor write to fail after staging messages, read receipts and dialog state.
async fn assert_push_batch_rollback(page: FixturePage) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("updates.sqlite");
    let storage =
        Arc::new(RusqliteUpdatesStorage::open_with_app_id(db.to_str().unwrap(), 91).unwrap());
    let baseline = wide_baseline();
    let scope = scope_for_key(&DEVICE_KEY);
    let durable = LocalUpdatesState {
        app_id: 91,
        pts: baseline.pts,
        qts: baseline.qts,
        seq: baseline.seq,
        date: baseline.date,
    };
    storage
        .save_envelope_sync_state(&scope, &durable)
        .await
        .unwrap();
    let injection = rusqlite::Connection::open(&db).unwrap();
    injection
        .execute_batch(
            "CREATE TRIGGER reject_account_push_cursor BEFORE UPDATE ON envelope_sync_state
         BEGIN SELECT RAISE(ABORT, 'fixture rejected PUSH position'); END;",
        )
        .unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (observed, request) = oneshot::channel();
    let server = tokio::spawn(serve_ws(listener, true, page, baseline.clone(), observed));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let api = SdkApi::with_updates_runtime(
        storage.clone(),
        Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime)),
        &UpdatesConfig {
            current_user_id: Some(8801),
            ..Default::default()
        },
    )
    .with_app_id(91);
    let committed = Arc::new(MessageCommitted::default());
    api.register_update_listener(committed.clone()).unwrap();
    runtime.start_receive_loop();

    let request = tokio::time::timeout(Duration::from_secs(3), request)
        .await
        .expect("a failed direct push should trigger durable recovery")
        .unwrap();
    assert_eq!(request.from_state, Some(baseline));
    assert!(!storage
        .message_exists(1, 3301, WIDE_CONVERSATION_SEQ)
        .await
        .unwrap());
    assert!(storage.get_dialog(1, 3301).await.unwrap().is_none());
    assert!(storage
        .get_envelope_dialog_record(&scope, 3301)
        .await
        .unwrap()
        .is_none());
    assert!(storage
        .get_envelope_state_entry(&scope, "state-push")
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        storage.get_envelope_sync_state(&scope).await.unwrap(),
        Some(durable)
    );
    assert!(committed.0.notified().now_or_never().is_none());
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// Recovers dropped pushes from a real WAKEUP through the production receive loop.
#[tokio::test]
async fn should_catch_up_from_the_saved_device_cursor_when_wire2_sends_wakeup() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (observed, request) = oneshot::channel();
    let cached = wide_baseline();
    let server = tokio::spawn(serve_ws(
        listener,
        true,
        FixturePage::Wakeup,
        cached.clone(),
        observed,
    ));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
    let scope = scope_for_key(&DEVICE_KEY);
    storage
        .save_envelope_sync_state(
            &scope,
            &LocalUpdatesState {
                app_id: 91,
                pts: cached.pts,
                qts: cached.qts,
                seq: cached.seq,
                date: cached.date,
            },
        )
        .await
        .unwrap();
    let api = SdkApi::with_updates_runtime(
        storage.clone(),
        Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime)),
        &UpdatesConfig::default(),
    )
    .with_app_id(91);
    let committed = Arc::new(MessageCommitted::default());
    api.register_update_listener(committed.clone()).unwrap();
    runtime.start_receive_loop();

    let request = tokio::time::timeout(Duration::from_secs(3), request)
        .await
        .expect("received WAKEUP should initiate getDifference")
        .unwrap();
    assert_eq!(request.from_state, Some(cached.clone()));
    tokio::time::timeout(Duration::from_secs(3), committed.0.notified())
        .await
        .expect("the recovered message should be committed");
    assert!(storage.message_exists(1, 8801, 601).await.unwrap());
    assert_eq!(
        storage
            .get_envelope_sync_state(&scope)
            .await
            .unwrap()
            .unwrap()
            .pts,
        cached.pts + 1
    );
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// The public manual-sync entrypoint restores the negotiated cursor after a preauthenticated login.
#[tokio::test]
async fn should_initialize_a_pre_authenticated_wire2_cursor_when_the_sdk_api_syncs() {
    let (result, request, storage) =
        synchronize_over_wire2(true, FixturePage::LazyInitialization).await;
    result.unwrap();
    assert_eq!(request.from_state, Some(wide_baseline()));
    assert!(storage.message_exists(1, 8801, 601).await.unwrap());
}

/// Reopens a cache for a narrower Wire2 page while the server accepts only one history RPC.
async fn check_persisted_canonical_history(open: impl Fn(&str) -> Arc<dyn UpdatesStorage>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (observed, _difference) = oneshot::channel();
    let server = tokio::spawn(serve_ws(
        listener,
        true,
        FixturePage::CanonicalHistory,
        wide_baseline(),
        observed,
    ));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("updates.db");
    let path = path.to_str().unwrap();
    let attach = |store: Arc<dyn UpdatesStorage>| {
        SdkApi::with_updates_runtime(
            store,
            Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime)),
            &UpdatesConfig {
                current_user_id: Some(8801),
                ..Default::default()
            },
        )
        .with_app_id(91)
    };
    let storage = open(path);
    let api = attach(storage.clone());
    runtime.start_receive_loop();
    api.trigger_updates_sync_once().await.unwrap();
    let request = MessagesGetHistoryRequest {
        conversation: Some(ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: 3301,
            user_hi: 8801,
            ..Default::default()
        }),
        before_conv_seq: WIDE_CONVERSATION_SEQ + 1,
        limit: 2,
        ..Default::default()
    };
    let scope = scope_for_key(&DEVICE_KEY);
    let cursor = storage.get_envelope_sync_state(&scope).await.unwrap();
    let page = api.get_envelope_history(request.clone()).await.unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(
        page.messages[0].key.as_ref().unwrap().conv_seq,
        WIDE_CONVERSATION_SEQ
    );
    drop(api);
    drop(storage);
    let storage = open(path);
    let covered = attach(storage.clone())
        .get_envelope_history(MessagesGetHistoryRequest {
            limit: 1,
            ..request
        })
        .await
        .unwrap();
    assert_eq!(covered, page);
    assert_eq!(
        storage.get_envelope_sync_state(&scope).await.unwrap(),
        cursor
    );
    for other in [
        EnvelopeSyncScope {
            account_ref: "other-account".into(),
            ..scope.clone()
        },
        scope_for_key(&[0x61; 32]),
    ] {
        assert!(storage
            .read_envelope_history_records(&other, 3301, 0..=i64::MAX, 10, false)
            .await
            .unwrap()
            .is_empty());
    }
    assert!(!storage
        .message_exists(1, 3301, WIDE_CONVERSATION_SEQ)
        .await
        .unwrap());
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// SQLite retains verified Wire2 coverage after reopening its migrated database.
#[tokio::test]
async fn should_reuse_verified_canonical_history_without_a_second_rpc() {
    check_persisted_canonical_history(|path| {
        Arc::new(RusqliteUpdatesStorage::open_with_app_id(path, 91).unwrap())
    })
    .await;
}

/// The default native Redb backend persists the same scoped timeline and anchor.
#[tokio::test]
async fn should_reopen_redb_canonical_history_without_a_second_rpc() {
    use mp_sdk_core::updates::redb_storage::RedbUpdatesStorage;

    check_persisted_canonical_history(|path| {
        Arc::new(RedbUpdatesStorage::open_with_app_id(path, 91).unwrap())
    })
    .await;
}

/// Prepares an authenticated socket and commits the initial dialog snapshot for history tests.
async fn ready_history_fixture(
    page: FixturePage,
) -> (
    ProtocolClientRuntime,
    SdkApi,
    tokio::task::JoinHandle<()>,
    MessagesGetHistoryRequest,
) {
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
    ready_history_fixture_with_storage(page, storage).await
}

/// Attaches the requested durable backend to the same Wire2 history contract.
async fn ready_history_fixture_with_storage(
    page: FixturePage,
    storage: Arc<dyn UpdatesStorage>,
) -> (
    ProtocolClientRuntime,
    SdkApi,
    tokio::task::JoinHandle<()>,
    MessagesGetHistoryRequest,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (observed, _difference) = oneshot::channel();
    let server = tokio::spawn(serve_ws(listener, true, page, wide_baseline(), observed));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    runtime.start_receive_loop();
    let api = history_fixture_api(&runtime, storage);
    api.trigger_updates_sync_once().await.unwrap();
    let request = MessagesGetHistoryRequest {
        conversation: Some(ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: 3301,
            user_hi: 8801,
            ..Default::default()
        }),
        before_conv_seq: WIDE_CONVERSATION_SEQ + 1,
        limit: 2,
        ..Default::default()
    };
    (runtime, api, server, request)
}

/// Creates a fresh SDK synchronizer without changing the current Wire2 authorization.
fn history_fixture_api(
    runtime: &ProtocolClientRuntime,
    storage: Arc<dyn UpdatesStorage>,
) -> SdkApi {
    SdkApi::with_updates_runtime(
        storage,
        Arc::new(ProtocolClientRpcTransport::from_runtime(runtime)),
        &UpdatesConfig {
            current_user_id: Some(8801),
            ..Default::default()
        },
    )
    .with_app_id(91)
}

/// Drops the socket from the server side and waits for the live account authorization to end.
async fn drop_fixture_bearer(runtime: &ProtocolClientRuntime, server: tokio::task::JoinHandle<()>) {
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
    let client = runtime.client();
    tokio::time::timeout(Duration::from_secs(3), async {
        while client.authenticated_account_device_refs().is_some() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("wait for real socket loss to end the live authorization");
}

/// Keeps only covered history readable after an unexpected socket loss until the client closes.
#[tokio::test]
async fn should_read_verified_wire2_history_during_connection_loss() {
    let (runtime, api, server, request) =
        ready_history_fixture(FixturePage::CanonicalHistory).await;
    let fetched = api.get_envelope_history(request.clone()).await.unwrap();
    drop_fixture_bearer(&runtime, server).await;

    let cached = api.get_envelope_history(request.clone()).await.unwrap();
    assert_eq!(cached, fetched);
    let uncovered = api
        .get_envelope_history(MessagesGetHistoryRequest {
            before_conv_seq: 0,
            ..request.clone()
        })
        .await
        .unwrap_err();
    assert!(matches!(uncovered, SdkError::NotConnected(_)));

    runtime.disconnect().await.unwrap();
    assert!(matches!(
        api.get_envelope_history(request).await,
        Err(SdkError::Config(_))
    ));
}

/// A protected PLAIN message advances PTS and retains its forwarding restriction in history.
#[tokio::test]
async fn should_apply_wire2_plain_text_with_forwarding_disabled() {
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
    let (runtime, api, server, request) = ready_history_fixture_with_storage(
        FixturePage::ProtectedCanonicalDifference,
        storage.clone(),
    )
    .await;
    let saved = storage
        .get_envelope_sync_state(&scope_for_key(&DEVICE_KEY))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.pts, wide_baseline().pts + 1);
    let page = api
        .get_envelope_history(MessagesGetHistoryRequest {
            limit: 1,
            ..request
        })
        .await
        .unwrap();
    let [message] = page.messages.as_slice() else {
        panic!("expected one committed message");
    };
    let Some(message_envelope::Payload::Plain(content)) =
        message.envelope.as_ref().unwrap().payload.as_ref()
    else {
        panic!("expected protected PLAIN text");
    };
    assert!(content.noforwards);
    assert!(storage
        .message_exists(1, 3301, WIDE_CONVERSATION_SEQ)
        .await
        .unwrap());
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// Stores the reply relation and updates its original message's annotations with the same PTS batch.
#[tokio::test]
async fn should_apply_wire2_reply_and_annotate_the_original_message() {
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
    let (runtime, api, server, request) =
        ready_history_fixture_with_storage(FixturePage::CanonicalReply, storage.clone()).await;
    let local = storage
        .get_messages_backward(1, 3301, WIDE_CONVERSATION_SEQ + 2, 2)
        .await
        .unwrap();
    assert_eq!(local.len(), 2);
    assert_eq!(local[0].message_id, WIDE_CONVERSATION_SEQ + 1);
    assert_eq!(local[0].reply_to_msg_id, Some(WIDE_CONVERSATION_SEQ));
    let page = api
        .get_envelope_history(MessagesGetHistoryRequest {
            limit: 1,
            ..request
        })
        .await
        .unwrap();
    let [original] = page.messages.as_slice() else {
        panic!("expected the original message from the committed difference");
    };
    let annotations = original.annotations.as_ref().unwrap();
    assert_eq!(
        (annotations.reply_count, annotations.as_of_conv_seq),
        (1, WIDE_CONVERSATION_SEQ + 1)
    );
    let saved = storage
        .get_envelope_sync_state(&scope_for_key(&DEVICE_KEY))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.pts, wide_baseline().pts + 2);
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// Keeps the committed Wire2 conversation list and pin projection through an unexpected socket loss.
#[tokio::test]
async fn should_read_wire2_dialogs_during_connection_loss() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (observed, _difference) = oneshot::channel();
    let continuing = Arc::new(Notify::new());
    let server = tokio::spawn(serve_ws_with_continuation(
        listener,
        true,
        FixturePage::DialogSnapshot,
        wide_baseline(),
        observed,
        Some((continuing.clone(), Arc::new(Notify::new()))),
    ));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    runtime.start_receive_loop();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("offline-dialogs.sqlite");
    let storage =
        Arc::new(RusqliteUpdatesStorage::open_with_app_id(path.to_str().unwrap(), 91).unwrap());
    let api = history_fixture_api(&runtime, storage);
    api.trigger_updates_sync_once().await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), continuing.notified())
        .await
        .expect("wait until the second page is in flight");
    let online = api.get_dialog(1, 3301).await.unwrap().unwrap();
    assert_eq!(
        (online.top_message, online.unread_count, online.pinned_order),
        (WIDE_CONVERSATION_SEQ, 2, 3)
    );

    drop_fixture_bearer(&runtime, server).await;
    let offline = api.get_dialogs_page(0, 10, 0).await.unwrap();
    assert_eq!(offline.dialogs, [online.clone()]);
    assert_eq!(api.get_dialog(1, 3301).await.unwrap(), Some(online));
    assert!(api.get_dialog(1, 4402).await.unwrap().is_none());

    runtime.disconnect().await.unwrap();
    assert!(api
        .get_dialogs_page(0, 10, 0)
        .await
        .unwrap()
        .dialogs
        .is_empty());
    assert!(api.get_dialog(1, 3301).await.unwrap().is_none());
}

/// An authenticated device that disconnects before its first snapshot has no offline view yet.
#[tokio::test]
async fn should_wait_for_a_snapshot_before_offline_wire2_dialog_reads() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (observed, _difference) = oneshot::channel();
    let server = tokio::spawn(serve_ws(
        listener,
        true,
        FixturePage::CanonicalHistory,
        wide_baseline(),
        observed,
    ));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    runtime.start_receive_loop();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unsynced-dialogs.sqlite");
    let storage =
        Arc::new(RusqliteUpdatesStorage::open_with_app_id(path.to_str().unwrap(), 91).unwrap());
    let api = history_fixture_api(&runtime, storage);
    drop_fixture_bearer(&runtime, server).await;

    assert!(matches!(
        api.get_dialogs_page(0, 10, 0).await,
        Err(SdkError::Config(_))
    ));
    assert!(matches!(
        api.get_dialog(1, 3301).await,
        Err(SdkError::Config(_))
    ));
    runtime.disconnect().await.unwrap();
}

/// Revokes the local grant as soon as the logout receipt arrives on a still-open socket.
#[tokio::test]
async fn should_deny_cached_wire2_history_after_confirmed_logout() {
    let (runtime, api, server, request) =
        ready_history_fixture(FixturePage::CanonicalHistory).await;
    assert_eq!(
        api.get_envelope_history(request.clone())
            .await
            .unwrap()
            .messages
            .len(),
        1
    );
    api.logout().await.unwrap();
    assert!(runtime
        .client()
        .authenticated_account_device_refs()
        .is_some());
    assert!(matches!(
        api.get_envelope_history(request).await,
        Err(SdkError::Config(_))
    ));
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// Drops a cached page when an expired PTS skips the server-side removal of that message.
#[tokio::test]
async fn should_rebuild_wire2_history_after_expired_pts_position() {
    let (runtime, api, server, request) = ready_history_fixture(
        FixturePage::CanonicalHistoryReset(HistoryResetMode::ExpiredPts),
    )
    .await;
    assert_eq!(
        api.get_envelope_history(request.clone())
            .await
            .unwrap()
            .messages
            .len(),
        1
    );
    api.trigger_updates_sync_once()
        .await
        .expect("recover the expired Wire2 positions");
    assert!(api
        .get_envelope_history(request)
        .await
        .unwrap()
        .messages
        .is_empty());
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// Clears the selected Redb scope when SEQ is ahead and leaves another device's data available.
#[tokio::test]
async fn should_rebuild_redb_history_after_server_seq_rewind() {
    use mp_sdk_core::updates::redb_storage::RedbUpdatesStorage;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("history.redb");
    let storage =
        Arc::new(RedbUpdatesStorage::open_with_app_id(path.to_str().unwrap(), 91).unwrap());
    let (runtime, api, server, request) = ready_history_fixture_with_storage(
        FixturePage::CanonicalHistoryReset(HistoryResetMode::AheadSeq),
        storage.clone(),
    )
    .await;
    let other = scope_for_key(&[0x61; 32]);
    storage
        .save_envelope_history_record(&other, 3301, 10, b"other device")
        .await
        .unwrap();
    assert_eq!(
        api.get_envelope_history(request.clone())
            .await
            .unwrap()
            .messages
            .len(),
        1
    );
    api.trigger_updates_sync_once().await.unwrap();
    assert!(api
        .get_envelope_history(request)
        .await
        .unwrap()
        .messages
        .is_empty());
    assert_eq!(
        storage
            .read_envelope_history_records(&other, 3301, 10..=10, 1, true)
            .await
            .unwrap(),
        [b"other device"]
    );
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// A failed baseline call leaves a reset checkpoint that a reopened SDK can continue.
#[tokio::test]
async fn should_resume_history_rebuild_after_reopening_an_interrupted_baseline() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("history.sqlite");
    let path = path.to_str().unwrap();
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(path, 91).unwrap());
    let (runtime, api, server, request) = ready_history_fixture_with_storage(
        FixturePage::CanonicalHistoryReset(HistoryResetMode::InterruptedBaseline),
        storage.clone(),
    )
    .await;
    assert_eq!(
        api.get_envelope_history(request.clone())
            .await
            .unwrap()
            .messages
            .len(),
        1
    );
    assert!(matches!(
        api.trigger_updates_sync_once().await,
        Err(SdkError::Api { code: 503, .. })
    ));
    drop(api);
    drop(storage);
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(path, 91).unwrap());
    let scope = scope_for_key(&DEVICE_KEY);
    let pending = storage
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (pending.pts, pending.seq, pending.date, pending.qts),
        (0, 0, 0, wide_baseline().qts)
    );
    let api = history_fixture_api(&runtime, storage.clone());
    assert!(matches!(
        api.get_envelope_history(request.clone()).await,
        Err(SdkError::Config(_))
    ));
    assert!(matches!(
        api.get_dialogs_page(0, 10, 0).await,
        Err(SdkError::Config(_))
    ));
    assert!(matches!(
        api.get_dialog(1, 3301).await,
        Err(SdkError::Config(_))
    ));
    api.trigger_updates_sync_once().await.unwrap();
    assert!(api
        .get_dialogs_page(0, 10, 0)
        .await
        .unwrap()
        .dialogs
        .is_empty());
    assert!(api
        .get_envelope_history(request)
        .await
        .unwrap()
        .messages
        .is_empty());
    assert_eq!(
        storage
            .get_envelope_sync_state(&scope)
            .await
            .unwrap()
            .unwrap()
            .qts,
        pending.qts
    );
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// Publishes the first page before the automatic continuation becomes available.
#[tokio::test]
async fn should_complete_first_sync_before_loading_the_rest_of_the_dialogs() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (observed, _difference) = oneshot::channel();
    let requested = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let server = tokio::spawn(serve_ws_with_continuation(
        listener,
        true,
        FixturePage::DialogSnapshotAuto,
        wide_baseline(),
        observed,
        Some((requested.clone(), release.clone())),
    ));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let store = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
    let api = SdkApi::with_updates_runtime(
        store.clone(),
        Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime)),
        &UpdatesConfig {
            current_user_id: Some(8801),
            ..Default::default()
        },
    )
    .with_app_id(91);
    let (changes, mut events) = tokio::sync::mpsc::unbounded_channel();
    api.register_update_listener(Arc::new(DialogChanges(changes)))
        .unwrap();
    runtime.start_receive_loop();
    tokio::time::timeout(Duration::from_secs(3), api.trigger_updates_sync_once())
        .await
        .expect("first sync must complete while the second page cannot respond")
        .unwrap();
    assert_eq!(events.recv().await.unwrap().peer_id, 3301);
    assert!(api.get_dialog(1, 4402).await.unwrap().is_none());
    tokio::time::timeout(Duration::from_secs(3), requested.notified())
        .await
        .expect("SDK must request the second page without another difference");
    let pushed = tokio::time::timeout(Duration::from_secs(3), events.recv())
        .await
        .expect("an in-flight snapshot must allow live messages")
        .unwrap();
    assert_eq!(
        (pushed.peer_id, pushed.top_message),
        (3301, WIDE_CONVERSATION_SEQ + 1)
    );
    release.notify_one();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(3), events.recv())
            .await
            .expect("the second page must publish after committing")
            .unwrap()
            .peer_id,
        4402
    );
    let progress = store
        .get_envelope_dialog_record(&scope_for_key(&DEVICE_KEY), 0)
        .await
        .unwrap()
        .unwrap();
    assert!(progress.next_cursor.is_empty());
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// First sync restores a preexisting private dialog that has no updates after the baseline.
#[tokio::test]
async fn should_reopen_the_preexisting_wire2_dialog_after_first_sync() {
    use mp_sdk_core::updates::redb_storage::RedbUpdatesStorage;
    let dir = tempfile::tempdir().unwrap();
    let sqlite = dir.path().join("dialog-snapshot.sqlite");
    assert_reopened_dialog_snapshot(FixturePage::DialogSnapshot, || {
        RusqliteUpdatesStorage::open_with_app_id(sqlite.to_str().unwrap(), 91)
            .map(|store| Arc::new(store) as Arc<dyn UpdatesStorage>)
    })
    .await;
    assert_resumed_dialog_snapshot(Arc::new(
        RusqliteUpdatesStorage::open_with_app_id(sqlite.to_str().unwrap(), 91).unwrap(),
    ))
    .await;
    let redb = dir.path().join("dialog-snapshot.redb");
    assert_reopened_dialog_snapshot(FixturePage::DialogSnapshot, || {
        RedbUpdatesStorage::open_with_app_id(redb.to_str().unwrap(), 91)
            .map(|store| Arc::new(store) as Arc<dyn UpdatesStorage>)
    })
    .await;
    assert_resumed_dialog_snapshot(Arc::new(
        RedbUpdatesStorage::open_with_app_id(redb.to_str().unwrap(), 91).unwrap(),
    ))
    .await;
}

/// Reconnects with the saved device and verifies the next RPC uses the committed page cursor.
async fn assert_resumed_dialog_snapshot(storage: Arc<dyn UpdatesStorage>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (observed, request) = oneshot::channel();
    let baseline = wide_baseline();
    let server = tokio::spawn(serve_ws(
        listener,
        true,
        FixturePage::DialogSnapshotResume,
        baseline.clone(),
        observed,
    ));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let api = SdkApi::with_updates_runtime(
        storage,
        Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime)),
        &UpdatesConfig {
            current_user_id: Some(8801),
            ..Default::default()
        },
    )
    .with_app_id(91);
    let cached = api.get_dialog(1, 3301).await.unwrap().unwrap();
    assert_eq!(
        (cached.top_message, cached.pinned_order),
        (WIDE_CONVERSATION_SEQ, 3)
    );
    let (changes, mut events) = tokio::sync::mpsc::unbounded_channel();
    api.register_update_listener(Arc::new(DialogChanges(changes)))
        .unwrap();
    runtime.start_receive_loop();
    api.trigger_updates_sync_once().await.unwrap();
    assert_eq!(request.await.unwrap().from_state, Some(baseline));
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(3), events.recv())
            .await
            .expect("reconnect must resume the persisted dialog cursor")
            .unwrap()
            .peer_id,
        4402
    );
    let page = api.get_dialogs_page(0, 10, 0).await.unwrap();
    assert_eq!(
        page.dialogs
            .iter()
            .map(|dialog| dialog.peer_id)
            .collect::<Vec<_>>(),
        [3301, 4402]
    );
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// An older page cannot overwrite a racing PTS or SEQ update.
#[tokio::test]
async fn should_retry_the_bootstrap_page_after_a_new_wire2_message() {
    let dir = tempfile::tempdir().unwrap();
    let sqlite = dir.path().join("dialog-race.sqlite");
    assert_reopened_dialog_snapshot(FixturePage::DialogSnapshotRace { wakeup: false }, || {
        RusqliteUpdatesStorage::open_with_app_id(sqlite.to_str().unwrap(), 91)
            .map(|store| Arc::new(store) as Arc<dyn UpdatesStorage>)
    })
    .await;
}

/// The account worker's own bootstrap must observe PUSH frames queued while it awaits the page.
#[tokio::test]
async fn should_commit_the_fresh_dialog_on_wakeup_with_a_queued_wire2_push() {
    let dir = tempfile::tempdir().unwrap();
    let sqlite = dir.path().join("dialog-wakeup-race.sqlite");
    assert_reopened_dialog_snapshot(FixturePage::DialogSnapshotRace { wakeup: true }, || {
        RusqliteUpdatesStorage::open_with_app_id(sqlite.to_str().unwrap(), 91)
            .map(|store| Arc::new(store) as Arc<dyn UpdatesStorage>)
    })
    .await;
}

/// Exercises the normal public sync and dialog reads, including the persisted scope boundary.
async fn assert_reopened_dialog_snapshot(
    fixture: FixturePage,
    open_store: impl Fn() -> Result<Arc<dyn UpdatesStorage>, SdkError>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (observed, request) = oneshot::channel();
    let baseline = wide_baseline();
    let requested = Arc::new(Notify::new());
    let server = tokio::spawn(serve_ws_with_continuation(
        listener,
        true,
        fixture,
        baseline.clone(),
        observed,
        Some((requested.clone(), Arc::new(Notify::new()))),
    ));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let rpc = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
    let config = UpdatesConfig {
        current_user_id: Some(8801),
        ..Default::default()
    };
    let store = open_store().unwrap();
    let api = SdkApi::with_updates_runtime(store, rpc, &config).with_app_id(91);
    if matches!(fixture, FixturePage::DialogSnapshotRace { wakeup: true }) {
        let (changes, mut events) = tokio::sync::mpsc::unbounded_channel();
        api.register_update_listener(Arc::new(DialogChanges(changes)))
            .unwrap();
        runtime.start_receive_loop();
        let dialog = tokio::time::timeout(Duration::from_secs(3), events.recv())
            .await
            .expect("account worker must commit a dialog snapshot")
            .unwrap();
        assert_eq!(dialog.top_message, WIDE_CONVERSATION_SEQ + 1);
        assert_eq!(dialog.unread_count, 3);
        assert_eq!(dialog.pinned_order, 0);
        drop(api);
        runtime.disconnect().await.unwrap();
        server.abort();
        return;
    }
    runtime.start_receive_loop();
    api.trigger_updates_sync_once().await.unwrap();
    assert_eq!(request.await.unwrap().from_state, Some(baseline.clone()));
    if matches!(fixture, FixturePage::DialogSnapshot) {
        tokio::time::timeout(Duration::from_secs(3), requested.notified())
            .await
            .expect("fixture must have an uncommitted continuation before disconnect");
    }
    let dialog = api
        .get_dialog(1, 3301)
        .await
        .unwrap()
        .expect("fresh device should reopen the private dialog from its server snapshot");
    let raced = matches!(fixture, FixturePage::DialogSnapshotRace { .. });
    assert_eq!(dialog.top_message, WIDE_CONVERSATION_SEQ + i64::from(raced));
    assert_eq!(dialog.unread_count, if raced { 3 } else { 2 });
    assert_eq!(dialog.pinned_order, if raced { 0 } else { 3 });
    let page = api.get_dialogs_page(0, 10, 0).await.unwrap();
    assert_eq!(page.dialogs.len(), 1);
    assert_eq!(page.dialogs[0].peer_id, 3301);
    server.abort();
    runtime.disconnect().await.unwrap();
    drop(api);
    let storage = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match open_store() {
                Ok(storage) => break storage,
                Err(SdkError::StorageError(message))
                    if message.contains("Database already open") =>
                {
                    tokio::task::yield_now().await;
                }
                Err(error) => panic!("failed to reopen dialog store: {error}"),
            }
        }
    })
    .await
    .expect("the disconnected snapshot worker must release storage before reopening");

    let scope = scope_for_key(&DEVICE_KEY);
    let record = storage
        .get_envelope_dialog_record(&scope, 3301)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        record
            .item
            .unwrap()
            .top_message
            .unwrap()
            .key
            .unwrap()
            .conv_seq,
        dialog.top_message
    );
    assert_eq!(
        storage
            .get_envelope_sync_state(&scope)
            .await
            .unwrap()
            .unwrap()
            .pts,
        baseline.pts + i64::from(raced)
    );
    for other in [
        scope_for_key(&[0x66; 32]),
        EnvelopeSyncScope {
            account_ref: "other-account".into(),
            ..scope
        },
    ] {
        assert!(storage
            .list_envelope_dialog_records(&other)
            .await
            .unwrap()
            .is_empty());
    }
}

/// A second authenticated device must start from its own server baseline in the shared local database.
#[tokio::test]
async fn should_read_its_own_baseline_when_a_second_device_uses_the_same_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("updates.sqlite");
    let open_store =
        || Arc::new(RusqliteUpdatesStorage::open_with_app_id(path.to_str().unwrap(), 91).unwrap());
    let storage = open_store();
    let legacy = LocalUpdatesState {
        app_id: 91,
        pts: 7,
        qts: 9,
        ..Default::default()
    };
    storage.save_updates_state(&legacy).await.unwrap();
    let first = wide_baseline();
    let (result, request) =
        sync_with_existing_store(true, FixturePage::Plain, storage, DEVICE_KEY, first.clone())
            .await;
    result.unwrap();
    assert_eq!(request.from_state, Some(first.clone()));

    let second = SyncState {
        qts: first.qts + 190,
        ..first.clone()
    };
    let other_device = [0x55; 32];
    let (result, request) = sync_with_existing_store(
        true,
        FixturePage::Plain,
        open_store(),
        other_device,
        second.clone(),
    )
    .await;
    assert_eq!(request.from_state, Some(second));
    result.unwrap();

    let resumed = SyncState {
        pts: first.pts + 1,
        date: first.date + 1,
        ..first
    };
    let storage = open_store();
    let (result, request) = sync_with_existing_store(
        true,
        FixturePage::Resumed,
        storage.clone(),
        DEVICE_KEY,
        resumed.clone(),
    )
    .await;
    assert_eq!(request.from_state, Some(resumed));
    result.unwrap();
    assert_eq!(storage.get_updates_state().await.unwrap(), legacy);
}

/// Getting a new server authorization for the same device preserves its last committed page.
#[tokio::test]
async fn should_retry_from_the_local_cursor_after_a_new_authorization_requires_a_baseline() {
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
    let scope = scope_for_key(&DEVICE_KEY);
    let cached = wide_baseline();
    let state = LocalUpdatesState {
        app_id: 91,
        pts: cached.pts,
        qts: cached.qts,
        seq: cached.seq,
        date: cached.date,
    };
    storage
        .save_envelope_sync_state(&scope, &state)
        .await
        .unwrap();

    let (result, request) = sync_with_existing_store(
        true,
        FixturePage::Reauthorized,
        storage.clone(),
        DEVICE_KEY,
        cached.clone(),
    )
    .await;

    assert_eq!(request.from_state, Some(cached));
    result.unwrap();
    assert_eq!(
        storage.get_envelope_sync_state(&scope).await.unwrap(),
        Some(LocalUpdatesState {
            pts: state.pts + 1,
            date: state.date + 1,
            ..state
        })
    );
    assert!(storage.message_exists(1, 8801, 601).await.unwrap());
}

/// Rejecting a scoped cursor write must roll back the incoming message in the same batch.
#[tokio::test]
async fn should_rollback_the_wire2_message_when_the_scoped_cursor_write_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("updates.sqlite");
    let storage =
        Arc::new(RusqliteUpdatesStorage::open_with_app_id(path.to_str().unwrap(), 91).unwrap());
    let database = rusqlite::Connection::open(&path).unwrap();
    database
        .execute_batch(
            "CREATE TRIGGER reject_cursor_update BEFORE UPDATE ON envelope_sync_state
         BEGIN SELECT RAISE(ABORT, 'fixture rejected scoped cursor'); END;",
        )
        .unwrap();

    for page in [
        FixturePage::Plain,
        FixturePage::CanonicalDifference,
        FixturePage::CoalescedStateQueue,
    ] {
        let (result, request) =
            sync_with_existing_store(true, page, storage.clone(), DEVICE_KEY, wide_baseline())
                .await;
        assert_eq!(request.from_state, Some(wide_baseline()));
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("fixture rejected scoped cursor"));
        assert_baseline_unchanged(storage.as_ref()).await;
        assert!(!storage
            .message_exists(1, 3301, WIDE_CONVERSATION_SEQ)
            .await
            .unwrap());
        assert!(storage.get_dialog(1, 3301).await.unwrap().is_none());
        assert!(storage
            .get_envelope_state_entry(&scope_for_key(&DEVICE_KEY), "state-fixture")
            .await
            .unwrap()
            .is_none());
    }
}

/// Uses the negotiated mode on the real socket and atomically persists the server's full-width positions.
#[tokio::test]
async fn should_send_and_commit_full_positions_when_wire2_selects_envelope_v2() {
    let (result, request, storage) = synchronize_over_wire2(true, FixturePage::Plain).await;
    result.unwrap();
    let baseline = wide_baseline();
    assert_eq!(request.from_state, Some(baseline.clone()));
    let scope = scope_for_key(&DEVICE_KEY);
    let cursor = storage
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (cursor.pts, cursor.qts, cursor.seq, cursor.date),
        (
            baseline.pts + 1,
            baseline.qts,
            baseline.seq,
            baseline.date + 1
        )
    );
    assert!(storage.message_exists(1, 8801, 601).await.unwrap());
}

/// An open device update consumes a QTS slot without blocking another account queue's effects.
#[tokio::test]
async fn should_commit_sparse_wire2_device_updates_with_account_difference() {
    let (result, request, storage) =
        synchronize_over_wire2(true, FixturePage::DeviceInboxUpdate).await;
    result.unwrap();
    let baseline = wide_baseline();
    assert_eq!(request.from_state, Some(baseline.clone()));
    assert!(storage
        .message_exists(1, 3301, WIDE_CONVERSATION_SEQ)
        .await
        .unwrap());
    let scope = scope_for_key(&DEVICE_KEY);
    let cursor = storage
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (cursor.pts, cursor.qts),
        (baseline.pts + 1, baseline.qts + 3)
    );
    assert_eq!(
        storage.get_envelope_acked_qts(&scope).await.unwrap(),
        Some(baseline.qts)
    );
    let other_device = scope_for_key(&[0x53; 32]);
    assert_eq!(
        storage.get_envelope_acked_qts(&other_device).await.unwrap(),
        None
    );
}

/// Continues a split inbox from its covered QTS without changing the saved confirmation.
#[tokio::test]
async fn should_continue_wire2_inbox_slices_from_the_page_coverage() {
    let (result, request, storage) =
        synchronize_over_wire2(true, FixturePage::DeviceInboxSlice).await;
    result.unwrap();
    let baseline = wide_baseline();
    assert_eq!(request.from_state, Some(baseline.clone()));
    let scope = scope_for_key(&DEVICE_KEY);
    let cursor = storage
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (cursor.pts, cursor.qts),
        (baseline.pts + 1, baseline.qts + 4)
    );
    assert_eq!(
        storage.get_envelope_acked_qts(&scope).await.unwrap(),
        Some(baseline.qts)
    );
}

/// Confirms a ready inbox batch only after the last committed difference page.
#[tokio::test]
async fn should_confirm_wire2_qts_after_first_difference_and_persist_only_success() {
    let baseline = wide_baseline();
    let scope = scope_for_key(&DEVICE_KEY);
    for reject in [false, true] {
        let (result, request, storage) =
            synchronize_over_wire2(true, FixturePage::DeviceInboxAck { reject }).await;
        result.unwrap();
        assert_eq!(request.from_state, Some(baseline.clone()));
        assert_eq!(
            storage
                .get_envelope_sync_state(&scope)
                .await
                .unwrap()
                .unwrap()
                .qts,
            baseline.qts + 4
        );
        let expected = Some(if reject {
            baseline.qts
        } else {
            baseline.qts + 4
        });
        assert_eq!(
            storage.get_envelope_acked_qts(&scope).await.unwrap(),
            expected
        );
        storage
            .save_envelope_acked_qts(&scope, baseline.qts - 1)
            .await
            .unwrap();
        assert_eq!(
            storage.get_envelope_acked_qts(&scope).await.unwrap(),
            expected
        );
    }
}

/// Confirms the last committed difference through the normal runtime when the batch stays small.
#[tokio::test]
async fn should_confirm_small_wire2_inbox_batch_after_the_interval() {
    check_timed_inbox_confirmation(false).await;
}

/// A failed timed confirmation retains the cursor until the bounded retry succeeds.
#[tokio::test]
async fn should_retry_a_transient_wire2_inbox_confirmation_once() {
    check_timed_inbox_confirmation(true).await;
}

/// Checks the timed path over the normal runtime, with an optional transient response.
async fn check_timed_inbox_confirmation(reject_first: bool) {
    let baseline = wide_baseline();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (tx, observed) = oneshot::channel();
    let retry_received = Arc::new(Notify::new());
    let respond_to_retry = Arc::new(Notify::new());
    let server = tokio::spawn(serve_ws_with_continuation(
        listener,
        true,
        FixturePage::DeviceInboxTimedAck { reject_first },
        baseline.clone(),
        tx,
        reject_first.then(|| (retry_received.clone(), respond_to_retry.clone())),
    ));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
    let rpc = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
    let scope = rpc.envelope_sync_scope().unwrap();
    let api = SdkApi::with_updates_runtime(
        storage.clone(),
        rpc,
        &UpdatesConfig {
            max_difference_recursion: 2,
            qts_confirm_interval_secs: 1,
            ..Default::default()
        },
    )
    .with_app_id(91);
    runtime.start_receive_loop();

    api.trigger_updates_sync_once().await.unwrap();
    assert_eq!(observed.await.unwrap().from_state, Some(baseline.clone()));
    assert_eq!(
        storage.get_envelope_acked_qts(&scope).await.unwrap(),
        Some(baseline.qts)
    );
    if reject_first {
        tokio::time::timeout(Duration::from_secs(4), retry_received.notified())
            .await
            .expect("503 should schedule a retry");
        assert_eq!(
            storage.get_envelope_acked_qts(&scope).await.unwrap(),
            Some(baseline.qts)
        );
        respond_to_retry.notify_one();
    }
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if storage.get_envelope_acked_qts(&scope).await.unwrap() == Some(baseline.qts + 4) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("the live runtime must confirm a sub-threshold batch when its interval elapses");

    runtime.disconnect().await.unwrap();
    server.abort();
}

/// Recovers the delivery cap once and pauses confirmations after a repeated guard error.
#[tokio::test]
async fn should_refresh_wire2_inbox_delivery_before_retrying_a_rejected_ack() {
    let baseline = wide_baseline();
    for reject_retry in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let (tx, first_difference) = oneshot::channel();
        let server = tokio::spawn(serve_ws(
            listener,
            true,
            FixturePage::DeviceInboxDeliveryGuard { reject_retry },
            baseline.clone(),
            tx,
        ));
        let runtime = connect_fixture_client(url, DEVICE_KEY).await;
        let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
        let rpc = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
        let scope = rpc.envelope_sync_scope().unwrap();
        let api = SdkApi::with_updates_runtime(
            storage.clone(),
            rpc,
            &UpdatesConfig {
                max_difference_recursion: 2,
                qts_confirm_batch_size: 1,
                ..Default::default()
            },
        )
        .with_app_id(91);
        let (errors, mut observed_errors) = tokio::sync::mpsc::unbounded_channel();
        api.register_update_listener(Arc::new(SyncErrors(errors)))
            .unwrap();
        runtime.start_receive_loop();
        tokio::time::timeout(Duration::from_secs(3), api.trigger_updates_sync_once())
            .await
            .expect("the first confirmation and guarded retry must finish")
            .unwrap();
        assert_eq!(
            first_difference.await.unwrap().from_state,
            Some(baseline.clone())
        );
        if reject_retry {
            tokio::time::timeout(Duration::from_secs(3), api.trigger_updates_sync_once())
                .await
                .expect(
                    "the paused link must continue account differences without sending another ACK",
                )
                .unwrap();
        }
        assert_eq!(
            storage.get_envelope_acked_qts(&scope).await.unwrap(),
            Some(baseline.qts + if reject_retry { 0 } else { 3 })
        );
        assert_eq!(
            storage
                .get_envelope_sync_state(&scope)
                .await
                .unwrap()
                .unwrap()
                .qts,
            baseline.qts + 4
        );
        assert_eq!(
            observed_errors
                .try_recv()
                .expect("the ACK guard must reach application listeners"),
            (SyncErrorReason::AckBeyondDelivered, false),
        );
        assert!(
            observed_errors.try_recv().is_err(),
            "report the delivery guard once per link"
        );

        runtime.disconnect().await.unwrap();
        server.abort();
    }
}

/// Combines committed live QTS updates into one ACK while ignoring a repeated position.
#[tokio::test]
async fn should_apply_and_confirm_contiguous_live_wire2_inbox_packets() {
    check_live_inbox_packets(false).await;
}

/// Rolls back a mixed live packet when its shared device cursor cannot be saved.
#[tokio::test]
async fn should_roll_back_live_wire2_inbox_and_plain_message_together() {
    check_live_inbox_packets(true).await;
}

/// Exercises mixed Wire2 packets against a real SQLite write and the live receive loop.
async fn check_live_inbox_packets(fail_commit: bool) {
    let baseline = wide_baseline();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (tx, first_difference) = oneshot::channel();
    let send_pushes = Arc::new(Notify::new());
    let recovery = Arc::new(Notify::new());
    let server = tokio::spawn(serve_ws_with_continuation(
        listener,
        true,
        FixturePage::DeviceInboxLivePush { fail_commit },
        baseline.clone(),
        tx,
        Some((recovery.clone(), send_pushes.clone())),
    ));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("live-inbox.sqlite");
    let storage =
        Arc::new(RusqliteUpdatesStorage::open_with_app_id(database.to_str().unwrap(), 91).unwrap());
    let rpc = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
    let scope = rpc.envelope_sync_scope().unwrap();
    let api = SdkApi::with_updates_runtime(
        storage.clone(),
        rpc,
        &UpdatesConfig {
            qts_confirm_batch_size: 2,
            qts_confirm_interval_secs: 10,
            ..Default::default()
        },
    )
    .with_app_id(91);
    runtime.start_receive_loop();
    api.trigger_updates_sync_once().await.unwrap();
    assert_eq!(
        first_difference.await.unwrap().from_state,
        Some(baseline.clone())
    );
    if fail_commit {
        let control = rusqlite::Connection::open(&database).unwrap();
        control
            .execute_batch(&format!(
                "CREATE TRIGGER reject_live_inbox_cursor BEFORE UPDATE ON envelope_sync_state
                 WHEN NEW.qts = {} BEGIN SELECT RAISE(ABORT, 'live cursor write blocked'); END;",
                baseline.qts + 2
            ))
            .unwrap();
    }
    send_pushes.notify_one();

    if fail_commit {
        tokio::time::timeout(Duration::from_secs(3), recovery.notified())
            .await
            .expect("a failed mixed transaction must request a durable difference");
    } else {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if storage.get_envelope_acked_qts(&scope).await.unwrap() == Some(baseline.qts + 2) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("two committed live QTS entries must coalesce into one confirmation");
    }
    let state = storage
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (state.pts, state.qts),
        if fail_commit {
            (baseline.pts, baseline.qts + 1)
        } else {
            (baseline.pts + 1, baseline.qts + 2)
        }
    );
    assert_eq!(
        storage.get_envelope_acked_qts(&scope).await.unwrap(),
        Some(if fail_commit {
            baseline.qts
        } else {
            baseline.qts + 2
        })
    );
    assert_eq!(
        storage
            .message_exists(1, 3301, WIDE_CONVERSATION_SEQ)
            .await
            .unwrap(),
        !fail_commit
    );
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// Fills a held device gap with inbox pages while applying the packet's PTS immediately.
#[tokio::test]
async fn should_fetch_only_the_wire2_device_inbox_after_a_live_gap() {
    check_live_wire2_inbox_read(FixturePage::DeviceInboxLiveGap).await;
}

/// Holds device PUSH while getInbox is in flight and drains the contiguous tail after it ends.
#[tokio::test]
async fn should_replay_live_wire2_qts_after_the_in_flight_inbox_read() {
    check_live_wire2_inbox_read(FixturePage::DeviceInboxLiveInFlight).await;
}

/// Retries a temporary inbox failure from the same committed QTS after the configured delay.
#[tokio::test]
async fn should_retry_a_transient_wire2_device_inbox_read() {
    check_live_wire2_inbox_read(FixturePage::DeviceInboxLiveRetry).await;
}

/// Checks the local positions before and after the device page is released.
async fn check_live_wire2_inbox_read(page: FixturePage) {
    let baseline = wide_baseline();
    let qts_delta = match page {
        FixturePage::DeviceInboxLiveGap => 4,
        FixturePage::DeviceInboxLiveInFlight => 3,
        FixturePage::DeviceInboxLiveRetry => 2,
        _ => unreachable!("expected a live inbox fixture"),
    };
    let applies_pts = !matches!(page, FixturePage::DeviceInboxLiveRetry);
    let pts = baseline.pts + i64::from(applies_pts);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (tx, first_difference) = oneshot::channel();
    let advance_fixture = Arc::new(Notify::new());
    let inbox_requested = Arc::new(Notify::new());
    let server = tokio::spawn(serve_ws_with_continuation(
        listener,
        true,
        page,
        baseline.clone(),
        tx,
        Some((inbox_requested.clone(), advance_fixture.clone())),
    ));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
    let rpc = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
    let scope = rpc.envelope_sync_scope().unwrap();
    let api = SdkApi::with_updates_runtime(
        storage.clone(),
        rpc,
        &UpdatesConfig {
            gap_wait_timeout_ms: 120,
            max_difference_recursion: 1,
            qts_confirm_batch_size: qts_delta as usize,
            qts_confirm_interval_secs: 10,
            get_difference_retry_delays_secs: vec![1, 2],
            ..Default::default()
        },
    )
    .with_app_id(91);
    runtime.start_receive_loop();
    api.trigger_updates_sync_once().await.unwrap();
    assert_eq!(
        first_difference.await.unwrap().from_state,
        Some(baseline.clone())
    );
    let pushed_at = std::time::Instant::now();
    advance_fixture.notify_one();

    let read_timeout = if applies_pts { 3 } else { 6 };
    tokio::time::timeout(
        Duration::from_secs(read_timeout),
        inbox_requested.notified(),
    )
    .await
    .expect("a live device gap must request messages.getInbox");
    assert!(pushed_at.elapsed() >= Duration::from_millis(120));
    if applies_pts {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if storage
                    .message_exists(1, 3301, WIDE_CONVERSATION_SEQ)
                    .await
                    .unwrap()
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("a live device read must allow the packet's PTS to commit");
    }
    let pending = storage
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((pending.pts, pending.qts), (pts, baseline.qts));
    assert_eq!(
        storage
            .get_envelope_acked_qts(&scope)
            .await
            .unwrap()
            .unwrap_or(baseline.qts),
        baseline.qts
    );
    advance_fixture.notify_one();
    let qts = baseline.qts + qts_delta;
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if storage.get_envelope_acked_qts(&scope).await.unwrap() == Some(qts) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("both committed pages and covered holes must count towards confirmation");
    let committed = storage
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((committed.pts, committed.qts), (pts, qts));
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// Replays a held position once its predecessors arrive and cancels the delayed inbox read.
#[tokio::test]
async fn should_replay_a_wire2_qts_push_after_its_predecessors_arrive() {
    check_live_inbox_buffer(false).await;
}

/// Falls back to the durable account difference when too many QTS positions are pending.
#[tokio::test]
async fn should_fetch_wire2_difference_when_the_live_inbox_buffer_fills() {
    check_live_inbox_buffer(true).await;
}

/// Checks local replay and bounded overflow on the same negotiated session path.
async fn check_live_inbox_buffer(overflow: bool) {
    let baseline = wide_baseline();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (tx, first_difference) = oneshot::channel();
    let send_pushes = Arc::new(Notify::new());
    let server = tokio::spawn(serve_ws_with_continuation(
        listener,
        true,
        if overflow {
            FixturePage::DeviceInboxLiveOverflow
        } else {
            FixturePage::DeviceInboxLiveReorder
        },
        baseline.clone(),
        tx,
        Some((Arc::new(Notify::new()), send_pushes.clone())),
    ));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
    let rpc = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
    let scope = rpc.envelope_sync_scope().unwrap();
    let api = SdkApi::with_updates_runtime(
        storage.clone(),
        rpc,
        &UpdatesConfig {
            gap_wait_timeout_ms: 1000,
            qts_confirm_batch_size: 3,
            qts_confirm_interval_secs: 10,
            max_pending_updates: if overflow {
                1
            } else {
                UpdatesConfig::default().max_pending_updates
            },
            ..Default::default()
        },
    )
    .with_app_id(91);
    runtime.start_receive_loop();
    api.trigger_updates_sync_once().await.unwrap();
    assert_eq!(
        first_difference.await.unwrap().from_state,
        Some(baseline.clone())
    );
    send_pushes.notify_one();
    let qts = baseline.qts + if overflow { 4 } else { 3 };
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if storage.get_envelope_acked_qts(&scope).await.unwrap() == Some(qts) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("the buffered session must confirm its recovered QTS without fetching the inbox again");
    assert!(storage
        .message_exists(1, 3301, WIDE_CONVERSATION_SEQ)
        .await
        .unwrap());
    tokio::time::sleep(Duration::from_millis(1050)).await;
    assert!(
        !server.is_finished(),
        "the closed gap must cancel the pending inbox read"
    );
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// Adopts the server's device head and retries the first difference on the same link.
#[tokio::test]
async fn should_reset_only_wire2_device_positions_after_an_ahead_difference() {
    check_wire2_inbox_position_reset(FixturePage::DeviceInboxPositionAhead, false).await;
}

/// The explicit QTS reset must leave both positions intact if either write fails.
#[tokio::test]
async fn should_roll_back_wire2_inbox_position_reset_on_storage_failure() {
    check_wire2_inbox_position_reset(FixturePage::DeviceInboxPositionAhead, true).await;
}

/// Stops account catch-up after a second verified QTS position error on the same Noise link.
#[tokio::test]
async fn should_halt_wire2_account_sync_when_the_device_is_ahead_twice() {
    check_wire2_inbox_position_reset(FixturePage::DeviceInboxPositionAheadTwice, false).await;
}

/// Runs the QTS recovery through a real Noise link and scoped SQLite transaction.
async fn check_wire2_inbox_position_reset(page: FixturePage, fail_write: bool) {
    let baseline = wide_baseline();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (observed, first_difference) = oneshot::channel();
    let server = tokio::spawn(serve_ws(listener, true, page, baseline.clone(), observed));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let rpc = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
    let scope = rpc.envelope_sync_scope().unwrap();
    let other_device = scope_for_key(&[0x53; 32]);
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("qts-reset.sqlite");
    let storage =
        Arc::new(RusqliteUpdatesStorage::open_with_app_id(db.to_str().unwrap(), 91).unwrap());
    let state = LocalUpdatesState {
        app_id: 91,
        pts: baseline.pts,
        seq: baseline.seq,
        qts: baseline.qts,
        date: baseline.date,
    };
    for device in [&scope, &other_device] {
        storage
            .save_envelope_sync_state(device, &state)
            .await
            .unwrap();
        storage
            .save_envelope_acked_qts(device, state.qts)
            .await
            .unwrap();
    }
    if fail_write {
        let control = rusqlite::Connection::open(&db).unwrap();
        control
            .execute_batch(&format!(
                "CREATE TRIGGER reject_qts_reset BEFORE INSERT ON envelope_acked_qts
             WHEN NEW.qts = {} BEGIN SELECT RAISE(ABORT, 'fixture rejected QTS reset'); END;",
                baseline.qts - 2
            ))
            .unwrap();
    }
    let api = SdkApi::with_updates_runtime(
        storage.clone(),
        rpc,
        &UpdatesConfig {
            max_difference_recursion: 1,
            ..Default::default()
        },
    )
    .with_app_id(91);
    let (reset_events, mut events) = tokio::sync::mpsc::unbounded_channel();
    api.register_update_listener(Arc::new(InboxResets(reset_events)))
        .unwrap();
    let (errors, mut observed_errors) = tokio::sync::mpsc::unbounded_channel();
    api.register_update_listener(Arc::new(SyncErrors(errors)))
        .unwrap();
    runtime.start_receive_loop();
    let result = api.trigger_updates_sync_once().await;
    assert_eq!(
        first_difference.await.unwrap().from_state,
        Some(baseline.clone())
    );
    let qts = if fail_write {
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("fixture rejected QTS reset"));
        assert!(events.try_recv().is_err());
        baseline.qts
    } else {
        if matches!(page, FixturePage::DeviceInboxPositionAheadTwice) {
            assert!(result
                .unwrap_err()
                .to_string()
                .contains("SYNC_POSITION_AHEAD"));
            assert_eq!(
                observed_errors
                    .try_recv()
                    .expect("the second device position error must be reported as fatal"),
                (
                    SyncErrorReason::PositionAhead {
                        queue: SyncPositionQueue::Qts
                    },
                    true
                ),
            );
            api.trigger_updates_sync_once()
                .await
                .expect("a halted link ignores another catch-up request");
            assert!(
                !server.is_finished(),
                "no third difference should be sent on the halted link"
            );
        } else {
            result.unwrap();
        }
        assert_eq!(events.try_recv().unwrap(), (baseline.qts - 2, baseline.qts));
        assert!(events.try_recv().is_err());
        baseline.qts - 2
    };
    assert!(observed_errors.try_recv().is_err());
    let after = storage
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (after.pts, after.seq, after.qts),
        (baseline.pts, baseline.seq, qts)
    );
    assert_eq!(
        storage.get_envelope_acked_qts(&scope).await.unwrap(),
        Some(qts)
    );
    assert_eq!(
        storage.get_envelope_acked_qts(&other_device).await.unwrap(),
        Some(baseline.qts)
    );
    assert_eq!(
        storage
            .get_envelope_sync_state(&other_device)
            .await
            .unwrap()
            .unwrap()
            .qts,
        baseline.qts
    );
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// Reissues a live inbox read at the server's corrected device position.
#[tokio::test]
async fn should_resume_wire2_device_inbox_read_after_server_head_moves_back() {
    check_live_wire2_inbox_position_reset(false).await;
}

/// Stops sync after an immediate second device head report in either inbox reread path.
#[tokio::test]
async fn should_halt_wire2_sync_when_a_corrected_inbox_read_is_still_ahead() {
    check_live_wire2_inbox_position_reset(true).await;
    check_wire2_confirmation_position_reset(true).await;
}

/// Verifies the live read's correction and its optional second position guard over Noise.
async fn check_live_wire2_inbox_position_reset(repeat: bool) {
    let baseline = wide_baseline();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (tx, first_difference) = oneshot::channel();
    let advance = Arc::new(Notify::new());
    let retried = Arc::new(Notify::new());
    let server = tokio::spawn(serve_ws_with_continuation(
        listener,
        true,
        FixturePage::DeviceInboxLiveAhead { repeat },
        baseline.clone(),
        tx,
        Some((retried.clone(), advance.clone())),
    ));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let rpc = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
    let scope = rpc.envelope_sync_scope().unwrap();
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
    let api = SdkApi::with_updates_runtime(
        storage.clone(),
        rpc,
        &UpdatesConfig {
            gap_wait_timeout_ms: 120,
            max_difference_recursion: 1,
            ..Default::default()
        },
    )
    .with_app_id(91);
    let (reset_events, mut events) = tokio::sync::mpsc::unbounded_channel();
    api.register_update_listener(Arc::new(InboxResets(reset_events)))
        .unwrap();
    let (errors, mut observed_errors) = tokio::sync::mpsc::unbounded_channel();
    api.register_update_listener(Arc::new(SyncErrors(errors)))
        .unwrap();
    runtime.start_receive_loop();
    api.trigger_updates_sync_once().await.unwrap();
    assert_eq!(
        first_difference.await.unwrap().from_state,
        Some(baseline.clone())
    );
    advance.notify_one();
    tokio::time::timeout(Duration::from_secs(3), retried.notified())
        .await
        .expect("the live inbox read must retry at the authoritative QTS");
    let qts = baseline.qts - 2;
    let corrected = storage
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (corrected.pts, corrected.seq, corrected.qts),
        (baseline.pts + 1, baseline.seq, qts)
    );
    assert_eq!(
        storage.get_envelope_acked_qts(&scope).await.unwrap(),
        Some(qts)
    );
    assert_eq!(events.try_recv().unwrap(), (qts, baseline.qts));
    advance.notify_one();
    if repeat {
        assert_wire2_inbox_halt(&api, &mut observed_errors).await;
        advance.notify_one();
        tokio::time::timeout(Duration::from_secs(2), retried.notified())
            .await
            .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !server.is_finished(),
        "the reset must discard pending work from the old device head"
    );
    assert!(events.try_recv().is_err());
    assert_eq!(
        storage.get_envelope_sync_state(&scope).await.unwrap(),
        Some(corrected)
    );
    assert_eq!(
        storage.get_envelope_acked_qts(&scope).await.unwrap(),
        Some(qts)
    );
    assert!(observed_errors.try_recv().is_err());
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// Recovers the device position when re-reading an ACK's delivery watermark discovers a reset.
#[tokio::test]
async fn should_reset_wire2_qts_if_confirmation_recovery_reports_an_ahead_position() {
    check_wire2_confirmation_position_reset(false).await;
}

/// Verifies confirmation recovery across a delivery guard and one or two position reports.
async fn check_wire2_confirmation_position_reset(repeat: bool) {
    let baseline = wide_baseline();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (tx, first_difference) = oneshot::channel();
    let push_sent = Arc::new(Notify::new());
    let allow_push = Arc::new(Notify::new());
    let server = tokio::spawn(serve_ws_with_continuation(
        listener,
        true,
        FixturePage::DeviceInboxRecoveryAhead { repeat },
        baseline.clone(),
        tx,
        repeat.then(|| (push_sent.clone(), allow_push.clone())),
    ));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let rpc = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
    let scope = rpc.envelope_sync_scope().unwrap();
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
    let api = SdkApi::with_updates_runtime(
        storage.clone(),
        rpc,
        &UpdatesConfig {
            max_difference_recursion: 2,
            qts_confirm_batch_size: 1,
            ..Default::default()
        },
    )
    .with_app_id(91);
    let (reset_events, mut events) = tokio::sync::mpsc::unbounded_channel();
    api.register_update_listener(Arc::new(InboxResets(reset_events)))
        .unwrap();
    let (errors, mut observed_errors) = tokio::sync::mpsc::unbounded_channel();
    api.register_update_listener(Arc::new(SyncErrors(errors)))
        .unwrap();
    runtime.start_receive_loop();
    tokio::time::timeout(Duration::from_secs(3), api.trigger_updates_sync_once())
        .await
        .expect("confirmation recovery must finish on the current connection")
        .unwrap();
    assert_eq!(
        observed_errors.try_recv().unwrap(),
        (SyncErrorReason::AckBeyondDelivered, false)
    );
    if repeat {
        assert_wire2_inbox_halt(&api, &mut observed_errors).await;
        allow_push.notify_one();
        tokio::time::timeout(Duration::from_secs(2), push_sent.notified())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(
        first_difference.await.unwrap().from_state,
        Some(baseline.clone())
    );
    let qts = baseline.qts - 2;
    let corrected = storage
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (corrected.pts, corrected.seq, corrected.qts),
        (baseline.pts + 1, baseline.seq, qts)
    );
    assert_eq!(
        storage.get_envelope_acked_qts(&scope).await.unwrap(),
        Some(qts)
    );
    assert!(storage
        .message_exists(1, 3301, WIDE_CONVERSATION_SEQ)
        .await
        .unwrap());
    assert_eq!(events.try_recv().unwrap(), (qts, baseline.qts + 4));
    assert!(events.try_recv().is_err());
    assert!(observed_errors.try_recv().is_err());
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// Awaits the fatal error marker and confirms the same link ignores a sync trigger.
async fn assert_wire2_inbox_halt(
    api: &SdkApi,
    errors: &mut tokio::sync::mpsc::UnboundedReceiver<(SyncErrorReason, bool)>,
) {
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), errors.recv())
            .await
            .expect("the second inbox guard must report a fatal position error"),
        Some((
            SyncErrorReason::PositionAhead {
                queue: SyncPositionQueue::Qts
            },
            true
        )),
    );
    api.trigger_updates_sync_once()
        .await
        .expect("a halted link ignores another catch-up request");
}

/// Rolls back the inbox metadata and account message when the cursor cannot be persisted.
#[tokio::test]
async fn should_roll_back_scoped_qts_with_a_failed_difference_cursor_write() {
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("wire2-inbox.sqlite");
    let storage =
        Arc::new(RusqliteUpdatesStorage::open_with_app_id(database.to_str().unwrap(), 91).unwrap());
    let control = rusqlite::Connection::open(database).unwrap();
    control
        .execute_batch(
            "CREATE TRIGGER reject_inbox_cursor BEFORE UPDATE ON envelope_sync_state
         BEGIN SELECT RAISE(ABORT, 'blocked inbox cursor'); END;",
        )
        .unwrap();
    let baseline = wide_baseline();
    let (result, request) = sync_with_existing_store(
        true,
        FixturePage::DeviceInboxUpdate,
        storage.clone(),
        DEVICE_KEY,
        baseline.clone(),
    )
    .await;
    assert!(result.is_err());
    assert_eq!(request.from_state, Some(baseline.clone()));
    let scope = scope_for_key(&DEVICE_KEY);
    let cursor = storage
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((cursor.pts, cursor.qts), (baseline.pts, baseline.qts));
    assert_eq!(storage.get_envelope_acked_qts(&scope).await.unwrap(), None);
    assert!(!storage
        .message_exists(1, 3301, WIDE_CONVERSATION_SEQ)
        .await
        .unwrap());
}

/// On a new connection the first request uses the saved confirmation and retains applied QTS.
#[tokio::test]
async fn should_resume_wire2_difference_from_the_acknowledged_inbox_position() {
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("resumed-wire2-inbox.sqlite");
    let store = RusqliteUpdatesStorage::open_with_app_id(database.to_str().unwrap(), 91).unwrap();
    let scope = scope_for_key(&DEVICE_KEY);
    let baseline = wide_baseline();
    let applied = LocalUpdatesState {
        app_id: 91,
        pts: baseline.pts,
        qts: baseline.qts + 3,
        seq: baseline.seq,
        date: baseline.date,
    };
    store
        .save_envelope_sync_state(&scope, &applied)
        .await
        .unwrap();
    store
        .save_envelope_acked_qts(&scope, baseline.qts)
        .await
        .unwrap();
    drop(store);

    let reopened =
        Arc::new(RusqliteUpdatesStorage::open_with_app_id(database.to_str().unwrap(), 91).unwrap());
    let (result, request) = sync_with_existing_store(
        true,
        FixturePage::Resumed,
        reopened.clone(),
        DEVICE_KEY,
        baseline.clone(),
    )
    .await;
    result.unwrap();
    assert_eq!(request.from_state, Some(baseline.clone()));
    assert_eq!(
        reopened.get_envelope_sync_state(&scope).await.unwrap(),
        Some(applied)
    );
    assert_eq!(
        reopened.get_envelope_acked_qts(&scope).await.unwrap(),
        Some(baseline.qts)
    );
}

/// Recovers the server's canonical typed difference without narrowing its message or cursor IDs.
#[tokio::test]
async fn should_apply_full_width_canonical_dm_from_a_wire2_difference() {
    let (result, request, storage) =
        synchronize_over_wire2(true, FixturePage::CanonicalDifference).await;
    result.unwrap();
    let baseline = wide_baseline();
    assert_eq!(request.from_state, Some(baseline.clone()));
    let messages = storage
        .get_messages_backward(1, 3301, i64::MAX, 1)
        .await
        .unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].message_id, WIDE_CONVERSATION_SEQ);
    assert_eq!(messages[0].from_id, 3301);
    assert_eq!(
        messages[0].message_text.as_deref(),
        Some("wide realtime message")
    );
    assert_eq!(
        storage
            .get_envelope_sync_state(&scope_for_key(&DEVICE_KEY))
            .await
            .unwrap(),
        Some(LocalUpdatesState {
            app_id: 91,
            pts: baseline.pts + 1,
            qts: baseline.qts,
            seq: baseline.seq,
            date: baseline.date + 1,
        })
    );
}

/// Checks the durable receipt and unread state shared by PUSH and difference.
async fn assert_read_receipts(
    storage: &RusqliteUpdatesStorage,
    scope: &EnvelopeSyncScope,
    baseline: &SyncState,
) {
    let item = storage
        .get_envelope_dialog_record(scope, 3301)
        .await
        .unwrap()
        .unwrap()
        .item
        .unwrap();
    assert_eq!(item.read_inbox_max_conv_seq, WIDE_CONVERSATION_SEQ);
    assert_eq!(item.read_outbox_max_conv_seq, WIDE_CONVERSATION_SEQ);
    assert_eq!(item.unread_count, 1);
    assert_eq!(item.top_conv_seq, WIDE_CONVERSATION_SEQ + 1);
    let cursor = storage
        .get_envelope_sync_state(scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (cursor.pts, cursor.seq, cursor.qts),
        (baseline.pts + 4, baseline.seq, baseline.qts,)
    );
}

/// Applies read receipts and messages in their PTS order in one real Noise difference page.
#[tokio::test]
async fn should_commit_wire2_read_receipts_in_difference_order() {
    let (result, request, storage) =
        synchronize_over_wire2(true, FixturePage::CanonicalReadReceipts).await;
    result.unwrap();
    let baseline = wide_baseline();
    assert_eq!(request.from_state, Some(baseline.clone()));
    assert_read_receipts(&storage, &scope_for_key(&DEVICE_KEY), &baseline).await;
}

/// Commits a packet of messages and read receipts together without requesting another difference.
#[tokio::test]
async fn should_commit_wire2_read_receipts_in_push_order() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (observed, mut request) = oneshot::channel();
    let baseline = wide_baseline();
    let server = tokio::spawn(serve_ws(
        listener,
        true,
        FixturePage::CanonicalReadReceiptsPush,
        baseline.clone(),
        observed,
    ));
    let runtime = connect_fixture_client(url, DEVICE_KEY).await;
    let scope = scope_for_key(&DEVICE_KEY);
    let storage = Arc::new(RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap());
    storage
        .save_envelope_sync_state(
            &scope,
            &LocalUpdatesState {
                app_id: 91,
                pts: baseline.pts,
                qts: baseline.qts,
                seq: baseline.seq,
                date: baseline.date,
            },
        )
        .await
        .unwrap();
    let api = SdkApi::with_updates_runtime(
        storage.clone(),
        Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime)),
        &UpdatesConfig {
            current_user_id: Some(8801),
            ..Default::default()
        },
    )
    .with_app_id(91);
    let (changes, mut dialogs) = tokio::sync::mpsc::unbounded_channel();
    api.register_update_listener(Arc::new(DialogChanges(changes)))
        .unwrap();
    runtime.start_receive_loop();

    let committed = tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(dialog) = dialogs.recv().await {
            if dialog.read_outbox_max == WIDE_CONVERSATION_SEQ {
                return dialog;
            }
        }
        panic!("Wire2 dialog notifications ended before the outbox receipt");
    })
    .await
    .expect("Wire2 PUSH should publish the committed outbox receipt");
    assert_eq!(committed.read_inbox_max, WIDE_CONVERSATION_SEQ);
    assert_eq!(committed.unread_count, 1);
    assert_read_receipts(&storage, &scope, &baseline).await;
    assert!(matches!(
        request.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    runtime.disconnect().await.unwrap();
    server.abort();
}

/// Continues a split legacy/canonical page using the negotiated cursor, then commits the final page.
#[tokio::test]
async fn should_continue_a_mixed_difference_slice_after_committing_both_messages() {
    let (result, request, storage) = synchronize_over_wire2(true, FixturePage::MixedSlice).await;
    result.unwrap();
    let baseline = wide_baseline();
    assert_eq!(request.from_state, Some(baseline.clone()));
    assert!(storage.message_exists(1, 8801, 601).await.unwrap());
    assert!(storage
        .message_exists(1, 3301, WIDE_CONVERSATION_SEQ)
        .await
        .unwrap());
    assert_eq!(
        storage
            .get_envelope_sync_state(&scope_for_key(&DEVICE_KEY))
            .await
            .unwrap(),
        Some(LocalUpdatesState {
            app_id: 91,
            pts: baseline.pts + 2,
            qts: baseline.qts,
            seq: baseline.seq,
            date: baseline.date + 2,
        })
    );
}

/// A second device can advance its own position without counting the same message twice locally.
#[tokio::test]
async fn should_deduplicate_a_canonical_difference_across_two_device_cursors() {
    let (result, _, storage) = synchronize_over_wire2(true, FixturePage::CanonicalDifference).await;
    result.unwrap();
    let first = scope_for_key(&DEVICE_KEY);
    let second_key = [0x53; 32];
    let second = scope_for_key(&second_key);
    let baseline = wide_baseline();
    let (result, request) = sync_with_existing_store(
        true,
        FixturePage::CanonicalDifference,
        storage.clone(),
        second_key,
        baseline.clone(),
    )
    .await;
    result.unwrap();
    assert_eq!(request.from_state, Some(baseline));
    assert_eq!(
        storage.get_envelope_sync_state(&first).await.unwrap(),
        storage.get_envelope_sync_state(&second).await.unwrap(),
    );
    let dialog = storage.get_dialog(1, 3301).await.unwrap().unwrap();
    assert_eq!(
        (dialog.top_message, dialog.unread_count),
        (WIDE_CONVERSATION_SEQ, 1)
    );
}

/// An explicit canonical PTS outside the covered positions cannot claim an omitted update.
#[tokio::test]
async fn should_keep_the_baseline_when_a_canonical_update_exceeds_the_page_cursor() {
    let (result, request, storage) =
        synchronize_over_wire2(true, FixturePage::InvalidCanonicalDifference).await;
    assert!(matches!(result, Err(SdkError::Serialization(_))));
    assert_eq!(request.from_state, Some(wide_baseline()));
    assert_baseline_unchanged(storage.as_ref()).await;
    assert!(!storage
        .message_exists(1, 3301, WIDE_CONVERSATION_SEQ)
        .await
        .unwrap());
}

/// An offered capability that the server declines leaves the connection on the legacy contract.
#[tokio::test]
async fn should_use_legacy_positions_when_wire2_declines_the_envelope_offer() {
    let (result, request, storage) = synchronize_over_wire2(false, FixturePage::Plain).await;
    result.unwrap();
    assert_eq!(request.from_state, None);
    assert_eq!(request.pts, i32::MAX);
    assert_eq!(
        storage.get_updates_state().await.unwrap().pts,
        i64::from(i32::MAX)
    );
    assert!(storage.message_exists(1, 8801, 601).await.unwrap());
}

/// Applies the coalesced account state queue alongside the independent message queue.
#[tokio::test]
async fn should_commit_coalesced_state_entries_and_the_full_width_seq_cursor() {
    let (result, request, storage) =
        synchronize_over_wire2(true, FixturePage::CoalescedStateQueue).await;
    result.unwrap();
    let baseline = wide_baseline();
    assert_eq!(request.from_state, Some(baseline.clone()));
    let scope = scope_for_key(&DEVICE_KEY);
    let cursor = storage
        .get_envelope_sync_state(&scope)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (cursor.pts, cursor.qts, cursor.seq),
        (baseline.pts + 1, baseline.qts, baseline.seq + 6)
    );
    assert!(storage.message_exists(1, 8801, 601).await.unwrap());
    let entry = storage
        .get_envelope_state_entry(&scope, "state-fixture")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (entry.seq, entry.rev, entry.removed, entry.data),
        (baseline.seq + 3, 7, false, Some(vec![1, 2, 3]))
    );
    let pointer = storage
        .get_envelope_state_entry(&scope, "pointer")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (pointer.seq, pointer.rev, pointer.removed, pointer.data),
        (baseline.seq + 4, 9, false, None)
    );
    let tombstone = storage
        .get_envelope_state_entry(&scope, "deleted")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            tombstone.seq,
            tombstone.rev,
            tombstone.removed,
            tombstone.data
        ),
        (baseline.seq + 6, 11, true, None)
    );
    assert!(storage
        .get_envelope_state_entry(&scope_for_key(&[0x66; 32]), "state-fixture")
        .await
        .unwrap()
        .is_none());
}

/// Checks that the default redb store commits the current entry and cursor, then reopens both.
#[tokio::test]
async fn should_reopen_the_redb_state_entry_and_its_scoped_seq() {
    use mp_sdk_core::updates::redb_storage::RedbUpdatesStorage;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("updates.redb");
    let path = path.to_str().unwrap();
    let storage = Arc::new(RedbUpdatesStorage::open_with_app_id(path, 91).unwrap());
    let baseline = wide_baseline();
    let (result, request) = sync_with_existing_store(
        true,
        FixturePage::CoalescedStateQueue,
        storage.clone(),
        DEVICE_KEY,
        baseline.clone(),
    )
    .await;
    result.unwrap();
    assert_eq!(request.from_state, Some(baseline.clone()));
    let scope = scope_for_key(&DEVICE_KEY);
    storage
        .save_envelope_state_entry(
            &scope,
            &StateEntry {
                seq: baseline.seq + 2,
                entity_key: "state-fixture".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    drop(storage);
    let reopened = RedbUpdatesStorage::open_with_app_id(path, 91).unwrap();
    let entry = reopened
        .get_envelope_state_entry(&scope, "state-fixture")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (entry.seq, entry.data),
        (baseline.seq + 3, Some(vec![1, 2, 3]))
    );
    assert_eq!(
        reopened
            .get_envelope_sync_state(&scope)
            .await
            .unwrap()
            .unwrap()
            .seq,
        baseline.seq + 6
    );
}

/// Preserves the baseline and the message cache when a tombstone carries an impossible inline value.
#[tokio::test]
async fn should_keep_the_baseline_when_the_negotiated_page_contains_an_invalid_state_entry() {
    let (result, request, storage) =
        synchronize_over_wire2(true, FixturePage::InvalidStateQueue).await;
    assert_eq!(request.from_state, Some(wide_baseline()));
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("invalid envelope v2 state entry"));
    assert_baseline_unchanged(storage.as_ref()).await;
}

/// Requires the full-width response field after negotiation.
#[tokio::test]
async fn should_keep_the_baseline_when_the_negotiated_page_lacks_sync_state() {
    let (result, request, storage) = synchronize_over_wire2(true, FixturePage::MissingCursor).await;
    assert_eq!(request.from_state, Some(wide_baseline()));
    assert!(result.unwrap_err().to_string().contains("lacks sync_state"));
    assert_baseline_unchanged(storage.as_ref()).await;
}

/// Verifies that rejection occurred before any page write.
async fn assert_baseline_unchanged(storage: &dyn UpdatesStorage) {
    let baseline = wide_baseline();
    let cursor = storage
        .get_envelope_sync_state(&scope_for_key(&DEVICE_KEY))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (cursor.pts, cursor.qts, cursor.seq, cursor.date),
        (baseline.pts, baseline.qts, baseline.seq, baseline.date)
    );
    assert!(!storage.message_exists(1, 8801, 601).await.unwrap());
}
