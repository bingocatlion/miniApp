use std::fs;

use mp_im_protocol::protocol::P2pPeerRegisterRequest;
use prost::Message;

/// Proves the original peer and TTL tags and both proof fields survive a wire round trip.
#[test]
fn p2p_peer_registration_carries_device_certificate_and_endpoint_signature() {
    let certificate = b"Y2Jvcg";
    let signature = [0x42; 64];
    let mut wire = vec![0x0a, 0, 0x10, 30, 0x1a, certificate.len() as u8];
    wire.extend_from_slice(certificate);
    wire.extend_from_slice(&[0x22, signature.len() as u8]);
    wire.extend_from_slice(&signature);

    let request = P2pPeerRegisterRequest::decode(wire.as_slice()).unwrap();
    assert!(request.peer.is_some());
    assert_eq!(request.ttl_seconds, 30);
    assert_eq!(request.device_cert.as_bytes(), certificate);
    assert_eq!(request.endpoint_sig, signature);
    assert_eq!(request.encode_to_vec(), wire);
    let legacy = P2pPeerRegisterRequest::decode(&wire[..4]).unwrap();
    assert!(legacy.device_cert.is_empty());
    assert!(legacy.endpoint_sig.is_empty());
}

fn extract_message_name(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if !trimmed.starts_with("message ") {
        return None;
    }
    let mut parts = trimmed.split_whitespace();
    let _keyword = parts.next()?;
    parts.next()
}

#[test]
fn types_proto_keeps_only_shared_types_for_request_response_suffixes() {
    let types_proto =
        fs::read_to_string("proto/types.proto").expect("failed to read proto/types.proto");

    let allowed_in_types = ["InputPasskeyResponse"];
    let mut violations = Vec::new();

    for line in types_proto.lines() {
        if let Some(message_name) = extract_message_name(line) {
            if (message_name.ends_with("Request") || message_name.ends_with("Response"))
                && !allowed_in_types.contains(&message_name)
            {
                violations.push(message_name.to_string());
            }
        }
    }

    assert!(
        violations.is_empty(),
        "types.proto should not define business Request/Response wrappers; found: {:?}",
        violations
    );
}

#[test]
fn api_proto_contains_custom_business_request_response_wrappers() {
    let api_proto = fs::read_to_string("proto/api.proto").expect("failed to read proto/api.proto");

    let required_messages = [
        "RegisterRequest",
        "RegisterResponse",
        "LoginRequest",
        "LoginResponse",
        "RefreshTokenRequest",
        "RefreshTokenResponse",
        "VerifyDeviceRequest",
        "VerifyDeviceResponse",
        "CreateChatRequest",
        "CreateChatResponse",
        "MatchmakingCreateRequest",
        "MatchmakingCreateResponse",
        "MatchmakingActionRequest",
        "MatchmakingActionResponse",
        "MatchmakingGetRequest",
        "MatchmakingGetResponse",
        "MatchmakingSearchRequest",
        "MatchmakingSearchResponse",
        "FileGetFsConfigRequest",
        "FileGetFsConfigResponse",
        "FileCheckMd5Request",
        "FileCheckMd5Response",
        "FileUploadRequest",
        "FileUploadResponse",
        "FileDownloadRequest",
        "FileDownloadResponse",
        "FileMultipartInitRequest",
        "FileMultipartInitResponse",
        "FileMultipartUploadPartRequest",
        "FileMultipartUploadPartResponse",
        "FileMultipartCompleteRequest",
        "FileMultipartCompleteResponse",
        "FileMultipartAbortRequest",
        "FileMultipartAbortResponse",
        "FilePresignedUploadRequest",
        "FilePresignedUploadResponse",
        "FilePresignedDownloadRequest",
        "FilePresignedDownloadResponse",
        "FilePresignedMultipartInitRequest",
        "FilePresignedMultipartInitResponse",
        "FilePresignedMultipartRefreshRequest",
        "FilePresignedMultipartRefreshResponse",
        "FileConfirmUploadRequest",
        "FileConfirmUploadResponse",
        "FileConfirmMultipartRequest",
        "FileConfirmMultipartResponse",
        "FeedBindMessageRequest",
        "FeedBindMessageResponse",
        "FeedGetMessageRefRequest",
        "FeedGetMessageRefResponse",
        "FeedGetInteractionRequest",
        "FeedGetInteractionResponse",
        "FeedSetFavoriteRequest",
        "FeedSetFavoriteResponse",
    ];

    let missing: Vec<&str> = required_messages
        .iter()
        .copied()
        .filter(|message_name| !api_proto.contains(&format!("message {} ", message_name)))
        .collect();

    assert!(
        missing.is_empty(),
        "api.proto is missing required custom Request/Response wrappers: {:?}",
        missing
    );
}

#[test]
fn api_method_id_enum_does_not_use_legacy_method_prefix_anymore() {
    let api_proto = fs::read_to_string("proto/api.proto").expect("failed to read proto/api.proto");

    // "TL_METHOD_" is the retired legacy enum prefix; the literal stays only as the forbidden pattern.
    assert!(
        !api_proto.contains("TL_METHOD_"),
        "api.proto still contains deprecated TL_METHOD_ enum prefix"
    );
    assert!(
        api_proto.contains("API_USERS_GETUSERS"),
        "api.proto should contain API_ prefixed UK-derived method entries"
    );
}

/// Collects proto identifiers (outside comments) that still use the retired legacy schema prefix
/// (`Tl*` types, `TL_*` enum values, `tl_*` fields). Upstream renamed them to `Uk*` / `UK_*` / `uk_*`
/// (docs/naming.md); method/constructor numbers are unchanged.
fn legacy_prefixed_identifiers(proto: &str) -> Vec<String> {
    let mut hits = std::collections::BTreeSet::new();
    for line in proto.lines() {
        let code = line.split("//").next().unwrap_or("");
        for word in code.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
            let legacy_type = word.len() > 2
                && word.starts_with("Tl")
                && word[2..].starts_with(|c: char| c.is_ascii_uppercase());
            let legacy_snake =
                word.starts_with("TL_") || word.starts_with("tl_") || word.contains("_TL_");
            if legacy_type || legacy_snake {
                hits.insert(word.to_string());
            }
        }
    }
    hits.into_iter().collect()
}

#[test]
fn proto_schema_uses_uk_prefix_not_legacy_tl_prefix() {
    for file in ["proto/base.proto", "proto/api.proto", "proto/types.proto"] {
        let proto = fs::read_to_string(file).unwrap_or_else(|_| panic!("failed to read {file}"));
        let hits = legacy_prefixed_identifiers(&proto);
        assert!(
            hits.is_empty(),
            "{file} still uses legacy Tl/TL_/tl_ identifiers: {:?}",
            &hits[..hits.len().min(10)]
        );
    }
    let base = fs::read_to_string("proto/base.proto").expect("failed to read proto/base.proto");
    assert!(
        base.contains("UkUpdates uk_updates = 200;"),
        "envelope field 200 must be UkUpdates uk_updates (number unchanged)"
    );
    let api = fs::read_to_string("proto/api.proto").expect("failed to read proto/api.proto");
    assert!(
        api.contains("API_UK_AUTH_LOGOUT = 1047706137;"),
        "auth.logOut method id must keep its number under the UK name"
    );

    // Third-party IM name removed (user decision 2026-10-27): renamed to Zymix, numbers unchanged.
    let types = fs::read_to_string("proto/types.proto").expect("failed to read proto/types.proto");
    for (file, text) in [
        ("proto/base.proto", &base),
        ("proto/api.proto", &api),
        ("proto/types.proto", &types),
    ] {
        assert!(
            !text.to_ascii_lowercase().contains("wukong"),
            "{file} still contains the retired WuKong name"
        );
    }
    assert!(
        types.contains("UK_CONSTRUCTOR_MESSAGEZYMIX = 687427331;"),
        "messageZymix constructor id must be unchanged"
    );
    assert!(
        types.contains("MessageZymixCtor message_zymix = 4;"),
        "Message oneof field 4 must keep its number under the Zymix name"
    );
}

#[test]
fn legacy_prefix_detector_flags_old_names_and_ignores_comments() {
    let sample = "message TlUpdate {}\n  TlUpdates tl_updates = 200; // TL comment\n  API_TL_AUTH_LOGOUT = 1;\n  TL_CONSTRUCTOR_X = 2;\n  UkUpdate ok = 3; // TlIgnored\n  int32 ttl_seconds = 4;";
    assert_eq!(
        legacy_prefixed_identifiers(sample),
        vec![
            "API_TL_AUTH_LOGOUT",
            "TL_CONSTRUCTOR_X",
            "TlUpdate",
            "TlUpdates",
            "tl_updates"
        ]
    );
}

#[test]
fn api_method_id_values_are_unique() {
    let api_proto = fs::read_to_string("proto/api.proto").expect("failed to read proto/api.proto");
    let mut seen = std::collections::BTreeMap::<i32, String>::new();
    let mut duplicates = Vec::new();
    let mut in_api_method_id = false;

    for line in api_proto.lines() {
        let trimmed = line.trim();
        if trimmed == "enum ApiMethodId {" {
            in_api_method_id = true;
            continue;
        }
        if in_api_method_id && trimmed == "}" {
            break;
        }
        if !in_api_method_id {
            continue;
        }
        if !trimmed.starts_with("API_") || !trimmed.contains('=') {
            continue;
        }

        let Some((name, rest)) = trimmed.split_once('=') else {
            continue;
        };
        let Some(value_text) = rest.split(';').next() else {
            continue;
        };
        let Ok(value) = value_text.trim().parse::<i32>() else {
            continue;
        };

        if let Some(previous) = seen.insert(value, name.trim().to_string()) {
            duplicates.push((value, previous, name.trim().to_string()));
        }
    }

    assert!(
        duplicates.is_empty(),
        "ApiMethodId values must be unique; duplicates: {:?}",
        duplicates
    );
}

#[test]
fn types_proto_contains_final_dialog_state_update_contract() {
    let types_proto =
        fs::read_to_string("proto/types.proto").expect("failed to read proto/types.proto");

    let required_fragments = [
        "message UpdateDialogStateCtor {",
        "Peer peer = 1;",
        "int64 top_message = 2;",
        "int64 read_inbox_max = 3;",
        "int64 read_outbox_max = 4;",
        "int32 unread_count = 5;",
        "int32 unread_mentions = 6;",
        "int32 unread_reactions = 7;",
        "int32 pts = 8;",
        "int32 folder_id = 9;",
        "optional int32 ttl_period = 10;",
        "bool has_draft = 11;",
        "int32 pinned_order = 12;",
        "bool is_pinned = 13;",
        "bool is_unread_mark = 14;",
        "optional int64 notify_mute_until = 15;",
        "int64 updated_at = 16;",
        "UpdateDialogStateCtor update_dialog_state = 164;",
    ];
    let missing: Vec<&str> = required_fragments
        .iter()
        .copied()
        .filter(|fragment| !types_proto.contains(fragment))
        .collect();

    assert!(
        missing.is_empty(),
        "types.proto is missing final dialog state update contract fragments: {:?}",
        missing
    );
}

#[test]
fn p2p_protocol_contract_contains_required_types_and_apis() {
    let api_proto = fs::read_to_string("proto/api.proto").expect("failed to read proto/api.proto");
    let types_proto =
        fs::read_to_string("proto/types.proto").expect("failed to read proto/types.proto");

    let required_type_messages = [
        "P2pEndpointInfo",
        "P2pDevicePeer",
        "P2pTransportEnvelope",
        "P2pPairingInvite",
        "P2pPairingProof",
        "P2pPresence",
        "P2pDeliveryAck",
        "P2pMailboxItem",
        "P2pMailboxState",
        "P2pMailboxPullCursor",
        "P2pSyncSpace",
        "P2pSyncItem",
        "P2pClipboardPayload",
        "P2pFileSyncManifest",
        "P2pCallSignal",
        "P2pCallDeviceTarget",
        "P2pProfileRef",
    ];
    let missing_types: Vec<&str> = required_type_messages
        .iter()
        .copied()
        .filter(|message_name| !types_proto.contains(&format!("message {} ", message_name)))
        .collect();
    assert!(
        missing_types.is_empty(),
        "types.proto is missing P2P shared types: {:?}",
        missing_types
    );

    let required_enums = [
        "P2pRouteValue",
        "P2pPayloadTypeValue",
        "P2pMailboxItemStateValue",
        "P2pSyncItemStateValue",
        "P2pCallSignalTypeValue",
    ];
    let missing_enums: Vec<&str> = required_enums
        .iter()
        .copied()
        .filter(|enum_name| !types_proto.contains(&format!("enum {} ", enum_name)))
        .collect();
    assert!(
        missing_enums.is_empty(),
        "types.proto is missing P2P enums: {:?}",
        missing_enums
    );

    let required_api_messages = [
        "P2pPeerRegisterRequest",
        "P2pPeerRegisterResponse",
        "P2pPeerUnregisterRequest",
        "P2pPeerUnregisterResponse",
        "P2pPeerListRequest",
        "P2pPeerListResponse",
        "P2pPeerGetEndpointRequest",
        "P2pPeerGetEndpointResponse",
        "P2pPeerGetProfileRequest",
        "P2pPeerGetProfileResponse",
        "P2pPairingCreateInviteRequest",
        "P2pPairingCreateInviteResponse",
        "P2pPairingAcceptInviteRequest",
        "P2pPairingAcceptInviteResponse",
        "P2pPairingRevokeDeviceRequest",
        "P2pPairingRevokeDeviceResponse",
        "P2pPairingListTrustedDevicesRequest",
        "P2pPairingListTrustedDevicesResponse",
        "P2pMailboxPutBatchRequest",
        "P2pMailboxPutBatchResponse",
        "P2pMailboxGetStateRequest",
        "P2pMailboxGetStateResponse",
        "P2pMailboxPullRequest",
        "P2pMailboxPullResponse",
        "P2pMailboxAckDeleteRequest",
        "P2pMailboxAckDeleteResponse",
        "P2pMailboxClearExpiredRequest",
        "P2pMailboxClearExpiredResponse",
        "P2pCallRequestRequest",
        "P2pCallRequestResponse",
        "P2pCallAcceptRequest",
        "P2pCallAcceptResponse",
        "P2pCallRejectRequest",
        "P2pCallRejectResponse",
        "P2pCallHangupRequest",
        "P2pCallHangupResponse",
        "P2pCallSendSignalRequest",
        "P2pCallSendSignalResponse",
        "P2pCallGetStateRequest",
        "P2pCallGetStateResponse",
        "P2pCallGetIceServersRequest",
        "P2pCallGetIceServersResponse",
    ];
    let missing_api_messages: Vec<&str> = required_api_messages
        .iter()
        .copied()
        .filter(|message_name| !api_proto.contains(&format!("message {} ", message_name)))
        .collect();
    assert!(
        missing_api_messages.is_empty(),
        "api.proto is missing P2P Request/Response wrappers: {:?}",
        missing_api_messages
    );

    let required_api_ids = [
        "API_P2P_PEERREGISTER",
        "API_P2P_PEERUNREGISTER",
        "API_P2P_PEERLIST",
        "API_P2P_PEERGETENDPOINT",
        "API_P2P_PEERGETPROFILE",
        "API_P2P_PAIRINGCREATEINVITE",
        "API_P2P_PAIRINGACCEPTINVITE",
        "API_P2P_PAIRINGREVOKEDEVICE",
        "API_P2P_PAIRINGLISTTRUSTEDDEVICES",
        "API_P2P_MAILBOXPUTBATCH",
        "API_P2P_MAILBOXGETSTATE",
        "API_P2P_MAILBOXPULL",
        "API_P2P_MAILBOXACKDELETE",
        "API_P2P_MAILBOXCLEAREXPIRED",
        "API_P2P_CALLREQUEST",
        "API_P2P_CALLACCEPT",
        "API_P2P_CALLREJECT",
        "API_P2P_CALLHANGUP",
        "API_P2P_CALLSENDSIGNAL",
        "API_P2P_CALLGETSTATE",
        "API_P2P_CALLGETICESERVERS",
    ];
    let missing_api_ids: Vec<&str> = required_api_ids
        .iter()
        .copied()
        .filter(|api_id| !api_proto.contains(api_id))
        .collect();
    assert!(
        missing_api_ids.is_empty(),
        "api.proto is missing P2P ApiMethodId entries: {:?}",
        missing_api_ids
    );
}
