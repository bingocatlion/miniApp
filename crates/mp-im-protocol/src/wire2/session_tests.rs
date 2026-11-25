//! Behaviour tests of the sans-IO sessions (handshake, records, limits, rekey, keepalive, pushes).

use super::control::{
    session_state, wakeup_reason, ClientAuth, ClientOffer, Compression, ServerAccept, Status,
};
use super::endpoint::SessionHandle;
use super::frame::{self, FrameType};
use super::keys::{x25519_public, PinnedServerKey, ServerKeySet};
use super::message::{Fields, MessageKind, WireMessage};
use super::noise::RekeyPolicy;
use super::prologue::TransportKind;
use super::reason::{WireError, WireReason};
use super::session::*;
use crate::time::{Duration, Instant};
use prost::Message as _;
use std::sync::Arc;

const NOW_US: i64 = 1_800_000_000_000_000;
const SERVER_PRIV: [u8; 32] = [0x11; 32];
const CLIENT_PRIV: [u8; 32] = [0x22; 32];

fn keys() -> Arc<ServerKeySet> {
    Arc::new(ServerKeySet::single_active(SERVER_PRIV, NOW_US - 1))
}

fn offer(compression: bool, push_window: u32) -> ClientOffer {
    ClientOffer {
        contract_release_id: "2026-10-27.test".into(),
        sdk_version: "0.1.0-test".into(),
        capabilities: vec![
            "im.core".into(),
            "push.resume".into(),
            "media.inband".into(),
        ],
        max_message_bytes: 1_048_576,
        push_window,
        compression: if compression {
            vec![Compression::Zstd as i32]
        } else {
            vec![]
        },
        platform: "linux".into(),
    }
}

fn client_config(offer: ClientOffer, rekey: RekeyPolicy) -> ClientHandshakeConfig {
    ClientHandshakeConfig {
        server_key: PinnedServerKey::from_public(x25519_public(&SERVER_PRIV)),
        app_ref: "app_01jbx7c1v0a2b3c4d5e6f7g8h9".into(),
        client_build: "ab-sdk-rust/0.1.0-test (session; linux)".into(),
        transport: TransportKind::Wss,
        client_static_private: CLIENT_PRIV,
        offer,
        rekey,
    }
}

fn policy() -> DefaultAcceptPolicy {
    DefaultAcceptPolicy {
        capabilities: vec!["im.core".into(), "push.resume".into()],
        apps: None,
        min_compatible_contract_release_id: "2026-10-26.baseline.5".into(),
    }
}

struct Pair {
    client: EstablishedSession,
    server: EstablishedSession,
    accept: ServerAccept,
    auth: ClientAuth,
    client_static: [u8; 32],
}

fn handshake(cfg: ClientHandshakeConfig, rekey: RekeyPolicy, auth: ClientAuth) -> Pair {
    let mut c = ClientHandshake::new(cfg).unwrap();
    let mut s = ServerHandshake::new(keys(), TransportKind::Wss, rekey);
    let init = c.start().unwrap();
    let si = s.on_init(&init, NOW_US).unwrap();
    let accept = policy().accept(&si.prologue, &si.offer).unwrap();
    let resp = s.respond(&accept).unwrap();
    let done = c.on_response(&resp, &auth).unwrap();
    let sd = s.on_finish(&done.finish_frame).unwrap();
    Pair {
        client: done.session,
        server: sd.session,
        accept: done.accept,
        auth: sd.auth,
        client_static: sd.client_static,
    }
}

fn pair() -> Pair {
    handshake(
        client_config(offer(true, 256), RekeyPolicy::default()),
        RekeyPolicy::default(),
        ClientAuth::default(),
    )
}

/// Both session handles retain only the capabilities selected in their own handshake.
#[test]
fn established_handles_retain_only_negotiated_capabilities() {
    let selected = pair();
    for session in [selected.client, selected.server] {
        let handle = SessionHandle::new(session);
        assert!(handle.has_capability("im.core"));
        assert!(handle.has_capability("push.resume"));
        assert!(!handle.has_capability("media.inband"));
    }

    let legacy = handshake(
        client_config(ClientOffer::default(), RekeyPolicy::default()),
        RekeyPolicy::default(),
        ClientAuth::default(),
    );
    for session in [legacy.client, legacy.server] {
        let handle = SessionHandle::new(session);
        assert!(!handle.has_capability("im.core"));
        assert!(!handle.has_capability("push.resume"));
    }
}

fn deliver(frames: Vec<Vec<u8>>, to: &mut EstablishedSession) -> Opened {
    let mut all = Opened::default();
    for f in frames {
        let o = to.open(&f).unwrap();
        all.messages.extend(o.messages);
        all.outbound.extend(o.outbound);
    }
    all
}

fn reason<T: std::fmt::Debug>(r: Result<T, WireError>) -> WireReason {
    r.expect_err("expected a wire error").reason
}

/// Deterministic incompressible bytes (xorshift).
fn noise_bytes(n: usize) -> Vec<u8> {
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// `im.Login` (Uk `API_AUTH_LOGIN`): allowed on a PENDING_AUTH channel.
const LOGIN: u32 = 101;
/// `messages.sendMessage` (Uk): requires an authenticated channel.
const SEND_MESSAGE: u32 = 0x545c_d15a;

fn request(id: u64, method: u32, body: Vec<u8>) -> WireMessage {
    WireMessage::new(
        Fields::Request {
            request_id: id,
            method_id: method,
            deadline_ms: 15_000,
        },
        body,
    )
}

#[test]
fn full_handshake_binds_keys_and_exchanges_request_and_response() {
    let mut p = handshake(
        client_config(offer(true, 256), RekeyPolicy::default()),
        RekeyPolicy::default(),
        ClientAuth {
            access_token: "TEST-ONLY".into(),
            device_ref: "dev_x".into(),
            ..Default::default()
        },
    );
    assert_eq!(
        p.client_static,
        x25519_public(&CLIENT_PRIV),
        "server learns the device static key"
    );
    assert_eq!(p.server.remote_static(), Some(x25519_public(&CLIENT_PRIV)));
    assert_eq!(p.client.handshake_hash(), p.server.handshake_hash());
    assert_eq!(p.auth.access_token, "TEST-ONLY", "msg3 carries ClientAuth");
    assert_eq!(
        p.accept.capabilities,
        vec!["im.core".to_string(), "push.resume".to_string()],
        "offer ∩ server"
    );
    assert_eq!(p.accept.ping_interval_ms, defaults::PING_INTERVAL_MS);
    assert_eq!(p.accept.compression, Compression::Zstd as i32);
    assert!(
        !p.server.is_authenticated(),
        "Noise handshake success != user authorized"
    );
    // the adapter verified the msg3 credential (wire2-spec §11); business methods need an authenticated channel
    p.server.set_authenticated(true);

    let id = p.client.next_request_id();
    assert_eq!(id, 1);
    let got = deliver(
        p.client
            .seal(&request(id, 0x545c_d15a, b"payload".to_vec()))
            .unwrap(),
        &mut p.server,
    );
    assert_eq!(
        got.messages,
        vec![request(1, 0x545c_d15a, b"payload".to_vec())]
    );
    assert_eq!(p.server.inflight_requests(), 1);
    let resp = WireMessage::new(
        Fields::Response {
            request_id: 1,
            method_id: 0x545c_d15a,
        },
        b"ok".to_vec(),
    );
    let back = deliver(p.server.seal(&resp).unwrap(), &mut p.client);
    assert_eq!(back.messages, vec![resp]);
    assert_eq!(p.server.inflight_requests(), 0);
}

#[test]
fn unknown_server_key_id_is_rejected_with_hs_reject() {
    let mut cfg = client_config(offer(false, 256), RekeyPolicy::default());
    cfg.server_key = PinnedServerKey::from_public(x25519_public(&[0x33; 32]));
    let mut c = ClientHandshake::new(cfg).unwrap();
    let mut s = ServerHandshake::new(keys(), TransportKind::Wss, RekeyPolicy::default());
    let e = s.on_init(&c.start().unwrap(), NOW_US).unwrap_err();
    assert_eq!(e.reason, WireReason::HsUnknownKeyId);
    let reject = reject_for(&e, 0).expect("HS_UNKNOWN_KEY_ID is announced");
    assert_eq!(
        reason(c.on_response(&reject, &ClientAuth::default())),
        WireReason::HsUnknownKeyId,
        "client surfaces the advisory reason"
    );
}

#[test]
fn handshake_rejects_legacy_and_out_of_state_frames() {
    let mut s = ServerHandshake::new(keys(), TransportKind::Wss, RekeyPolicy::default());
    let mcav = hex::decode("4d4341560001000000000004000000040000000100000000").unwrap();
    let e = s.on_init(&mcav, NOW_US).unwrap_err();
    assert_eq!(e.reason, WireReason::WireLegacyMcav);
    assert!(
        reject_for(&e, 0).is_some(),
        "MCAV gets HS_REJECT(WIRE_LEGACY_MCAV) then close"
    );
    let record = frame::encode_frame(FrameType::Record, &[], &[0u8; 32]).unwrap();
    assert_eq!(
        reason(
            ServerHandshake::new(keys(), TransportKind::Wss, RekeyPolicy::default())
                .on_init(&record, NOW_US)
        ),
        WireReason::WireUnexpectedFrame
    );
    let mut fresh = ServerHandshake::new(keys(), TransportKind::Wss, RekeyPolicy::default());
    assert_eq!(
        reason(fresh.respond(&ServerAccept::default())),
        WireReason::WireUnexpectedFrame,
        "respond before HS_INIT"
    );
    assert_eq!(
        reason(fresh.on_finish(&record)),
        WireReason::WireUnexpectedFrame,
        "finish before HS_INIT"
    );
}

#[test]
fn prologue_transport_must_match_the_bearer_and_app_policy_applies() {
    let mut c =
        ClientHandshake::new(client_config(offer(false, 256), RekeyPolicy::default())).unwrap();
    let mut s = ServerHandshake::new(keys(), TransportKind::Tls, RekeyPolicy::default());
    assert_eq!(
        reason(s.on_init(&c.start().unwrap(), NOW_US)),
        WireReason::WireHeaderExtInvalid
    );

    let mut c =
        ClientHandshake::new(client_config(offer(false, 256), RekeyPolicy::default())).unwrap();
    let mut s = ServerHandshake::new(keys(), TransportKind::Wss, RekeyPolicy::default());
    let si = s.on_init(&c.start().unwrap(), NOW_US).unwrap();
    let only = DefaultAcceptPolicy {
        apps: Some(vec!["app_other".into()]),
        ..policy()
    };
    let e = only.accept(&si.prologue, &si.offer).unwrap_err();
    assert_eq!(e.reason, WireReason::HsAppUnknown);
    assert!(reject_for(&e, 0).is_some());
}

#[test]
fn tampered_or_replayed_records_are_fatal_rec_decrypt_failed() {
    let mut p = pair();
    let mut frames = p.client.seal(&request(1, 7, vec![1, 2, 3])).unwrap();
    let mut tampered = frames[0].clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0x01;
    assert_eq!(
        reason(p.server.open(&tampered)),
        WireReason::RecDecryptFailed
    );
    assert_eq!(
        reason(p.server.open(&frames.remove(0))),
        WireReason::RecDecryptFailed,
        "session stays poisoned"
    );
    assert_eq!(
        p.server.closed().map(|e| e.reason),
        Some(WireReason::RecDecryptFailed)
    );

    let mut p = pair();
    let f = p.client.seal(&request(1, 7, vec![])).unwrap().remove(0);
    p.server.open(&f).unwrap();
    assert_eq!(
        reason(p.server.open(&f)),
        WireReason::RecDecryptFailed,
        "replay"
    );
}

#[test]
fn large_messages_are_fragmented_and_reassembled() {
    let mut p = pair();
    p.server.set_authenticated(true);
    let body = noise_bytes(300_000);
    let frames = p.client.seal(&request(1, 9, body.clone())).unwrap();
    assert!(
        frames.len() >= 5,
        "300 KB needs several records, got {}",
        frames.len()
    );
    for f in &frames {
        assert!(f.len() <= frame::HEADER_LEN + frame::MAX_RECORD_BODY);
    }
    let got = deliver(frames, &mut p.server);
    assert_eq!(got.messages.len(), 1);
    assert_eq!(got.messages[0].body, body);
}

#[test]
fn pending_auth_channels_are_limited_to_64_kib_messages() {
    let mut p = pair();
    let frames = p.client.seal(&request(1, 9, noise_bytes(70_000))).unwrap();
    let mut last = Ok(Opened::default());
    for f in &frames {
        last = p.server.open(f);
        if last.is_err() {
            break;
        }
    }
    assert_eq!(reason(last), WireReason::MsgTooLarge);
}

#[test]
fn request_ids_must_strictly_increase() {
    let mut p = pair();
    deliver(
        p.client.seal(&request(5, 1, vec![])).unwrap(),
        &mut p.server,
    );
    let f = p.client.seal(&request(5, 1, vec![])).unwrap();
    assert_eq!(reason(p.server.open(&f[0])), WireReason::MsgRequestIdReused);
}

#[test]
fn messages_in_the_wrong_direction_are_unexpected() {
    let mut p = pair();
    let push = WireMessage::new(
        Fields::Push {
            push_seq: 1,
            update_id: 1,
        },
        vec![],
    );
    let f = p.client.seal(&push).unwrap();
    assert_eq!(
        reason(p.server.open(&f[0])),
        WireReason::WireUnexpectedFrame
    );
    let mut p = pair();
    let f = p.server.seal(&request(1, 1, vec![])).unwrap();
    assert_eq!(
        reason(p.client.open(&f[0])),
        WireReason::WireUnexpectedFrame
    );
}

#[test]
fn handshake_frames_after_establishment_are_unexpected() {
    let mut p = pair();
    let hs = frame::encode_frame(FrameType::HsFinish, &[], &[0u8; 64]).unwrap();
    assert_eq!(reason(p.server.open(&hs)), WireReason::WireUnexpectedFrame);
    let mcav = hex::decode("4d4341560001000000000004000000040000000100000000").unwrap();
    let mut p = pair();
    assert_eq!(reason(p.server.open(&mcav)), WireReason::WireLegacyMcav);
}

#[test]
fn sender_announces_rekey_when_the_record_budget_is_spent() {
    let small = RekeyPolicy {
        max_records: 3,
        ..RekeyPolicy::default()
    };
    let mut p = handshake(
        client_config(offer(false, 256), small),
        small,
        ClientAuth::default(),
    );
    p.server.set_authenticated(true);
    let mut seen = 0;
    for i in 1..=10u64 {
        let frames = p.client.seal(&request(i, 1, vec![i as u8])).unwrap();
        seen += frames.len();
        let got = deliver(frames, &mut p.server);
        assert_eq!(
            got.messages,
            vec![request(i, 1, vec![i as u8])],
            "message {i} survives rekeys"
        );
        deliver(
            p.server
                .seal(&WireMessage::new(
                    Fields::Response {
                        request_id: i,
                        method_id: 1,
                    },
                    vec![],
                ))
                .unwrap(),
            &mut p.client,
        );
    }
    assert!(
        seen > 10,
        "REKEY records were interleaved ({seen} records for 10 requests)"
    );
}

#[test]
fn sender_rekeys_after_sixty_minutes() {
    let mut p = pair();
    p.server.set_authenticated(true);
    let later = Instant::now() + Duration::from_secs(3_601);
    let frames = p.client.seal_at(&request(1, 1, vec![]), later).unwrap();
    assert_eq!(frames.len(), 2, "REKEY record then the request");
    let got = deliver(frames, &mut p.server);
    assert_eq!(got.messages, vec![request(1, 1, vec![])]);
}

#[test]
fn ping_is_answered_with_an_echoing_pong() {
    let mut p = pair();
    let ping = WireMessage::new(
        Fields::Ping {
            ping_id: 42,
            sent_at_us: 123,
        },
        vec![],
    );
    let got = deliver(p.client.seal(&ping).unwrap(), &mut p.server);
    assert!(got.messages.is_empty(), "PING is consumed by the session");
    assert_eq!(got.outbound.len(), 1);
    let back = deliver(got.outbound, &mut p.client);
    assert_eq!(
        back.messages,
        vec![WireMessage::new(
            Fields::Pong {
                ping_id: 42,
                sent_at_us: 123
            },
            vec![]
        )]
    );
}

#[test]
fn concurrency_limit_answers_rate_limited_without_closing() {
    let mut p = pair();
    // im.Login (Uk 101) is on the PENDING_AUTH allowlist, so the pending concurrency limit (4) applies
    for id in 1..=4 {
        deliver(
            p.client.seal(&request(id, LOGIN, vec![])).unwrap(),
            &mut p.server,
        );
    }
    let fifth = deliver(
        p.client.seal(&request(5, LOGIN, vec![])).unwrap(),
        &mut p.server,
    );
    assert!(
        fifth.messages.is_empty(),
        "the 5th pending-auth request is not dispatched"
    );
    let err = deliver(fifth.outbound, &mut p.client);
    match &err.messages[..] {
        [m] => {
            assert_eq!(
                m.fields,
                Fields::Error {
                    request_id: 5,
                    method_id: LOGIN
                }
            );
            let status = Status::decode(m.body.as_slice()).unwrap();
            assert_eq!(status.code, super::control::error_code::RATE_LIMITED);
            assert!(status.retryable && status.retry_after_ms > 0);
        }
        other => panic!("expected one ERROR, got {other:?}"),
    }
    assert!(p.server.closed().is_none());
    p.server.set_authenticated(true);
    let sixth = deliver(
        p.client.seal(&request(6, 1, vec![])).unwrap(),
        &mut p.server,
    );
    assert_eq!(sixth.messages.len(), 1, "authenticated channels allow 64");
}

#[test]
fn server_numbers_pushes_and_enforces_the_window() {
    let mut p = handshake(
        client_config(offer(false, 2), RekeyPolicy::default()),
        RekeyPolicy::default(),
        ClientAuth::default(),
    );
    let unsequenced = |b: u8| {
        WireMessage::new(
            Fields::Push {
                push_seq: 0,
                update_id: 0x1f2b_0afd,
            },
            vec![b],
        )
    };
    let mut got = Vec::new();
    for b in 1..=3u8 {
        let frames = p
            .server
            .seal_bytes(&unsequenced(b).encode_unchecked_fields().unwrap())
            .unwrap();
        got.extend(deliver(frames, &mut p.client).messages);
    }
    assert_eq!(
        got.iter().map(|m| m.fields).collect::<Vec<_>>(),
        vec![
            Fields::Push {
                push_seq: 1,
                update_id: 0x1f2b_0afd
            },
            Fields::Push {
                push_seq: 2,
                update_id: 0x1f2b_0afd
            },
        ],
        "third push waits behind push_window = 2"
    );
    assert_eq!(p.server.buffered_pushes(), 1);
    let ack = WireMessage::new(Fields::PushAck { acked_push_seq: 2 }, vec![]);
    let released = deliver(p.client.seal(&ack).unwrap(), &mut p.server);
    assert_eq!(p.server.peer_acked_push_seq(), 2);
    assert!(released.messages.is_empty());
    let third = deliver(released.outbound, &mut p.client);
    assert_eq!(
        third.messages[0].fields,
        Fields::Push {
            push_seq: 3,
            update_id: 0x1f2b_0afd
        }
    );
}

#[test]
fn push_buffer_overflow_drops_the_buffer_and_sends_wakeup() {
    let mut p = handshake(
        client_config(offer(false, 1), RekeyPolicy::default()),
        RekeyPolicy::default(),
        ClientAuth::default(),
    );
    let unsequenced = WireMessage::new(
        Fields::Push {
            push_seq: 0,
            update_id: 9,
        },
        vec![1],
    )
    .encode_unchecked_fields()
    .unwrap();
    let mut wakeups = 0;
    for _ in 0..(1 + defaults::PUSH_BUFFER_MESSAGES + 1) {
        for m in deliver(p.server.seal_bytes(&unsequenced).unwrap(), &mut p.client).messages {
            if let Fields::Wakeup { reason } = m.fields {
                assert_eq!(reason, wakeup_reason::PUSH_OVERFLOW);
                wakeups += 1;
            }
        }
    }
    assert_eq!(wakeups, 1);
    assert_eq!(
        p.server.buffered_pushes(),
        0,
        "overflow drops the buffer (persistent updates are the truth)"
    );
}

#[test]
fn client_acks_pushes_every_32_or_after_500_ms() {
    let mut p = pair();
    let t0 = Instant::now();
    assert!(p.client.push_ack_due(t0).is_none());
    for _ in 0..31 {
        let f = p
            .server
            .seal_bytes(
                &WireMessage::new(
                    Fields::Push {
                        push_seq: 0,
                        update_id: 9,
                    },
                    vec![],
                )
                .encode_unchecked_fields()
                .unwrap(),
            )
            .unwrap();
        deliver(f, &mut p.client);
    }
    assert!(
        p.client.push_ack_due(t0).is_none(),
        "31 pushes inside 500 ms: no ack yet"
    );
    assert_eq!(
        p.client
            .push_ack_due(t0 + Duration::from_millis(600))
            .map(|m| m.fields),
        Some(Fields::PushAck { acked_push_seq: 31 })
    );
    assert!(
        p.client
            .push_ack_due(t0 + Duration::from_millis(700))
            .is_none(),
        "nothing new to ack"
    );
    for _ in 0..32 {
        let f = p
            .server
            .seal_bytes(
                &WireMessage::new(
                    Fields::Push {
                        push_seq: 0,
                        update_id: 9,
                    },
                    vec![],
                )
                .encode_unchecked_fields()
                .unwrap(),
            )
            .unwrap();
        deliver(f, &mut p.client);
    }
    assert_eq!(
        p.client
            .push_ack_due(t0 + Duration::from_millis(701))
            .map(|m| m.fields),
        Some(Fields::PushAck { acked_push_seq: 63 })
    );
}

#[test]
fn compression_is_used_only_when_negotiated() {
    let body = vec![b'a'; 8_192];
    let mut on = pair();
    on.server.set_authenticated(true);
    let frames = on.client.seal(&request(1, 1, body.clone())).unwrap();
    assert!(
        frames[0].len() < 2_000,
        "negotiated zstd shrinks the record"
    );
    assert_eq!(deliver(frames, &mut on.server).messages[0].body, body);

    let mut off = handshake(
        client_config(offer(false, 256), RekeyPolicy::default()),
        RekeyPolicy::default(),
        ClientAuth::default(),
    );
    assert_eq!(off.accept.compression, Compression::None as i32);
    off.server.set_authenticated(true);
    let frames = off.client.seal(&request(1, 1, body.clone())).unwrap();
    assert!(
        frames[0].len() > 8_192,
        "no compression without negotiation"
    );
}

#[test]
fn nonce_exhaustion_refuses_to_seal() {
    let mut p = pair();
    p.client
        .transport_mut()
        .set_nonces_for_test(super::noise::NONCE_LIMIT, 0);
    assert_eq!(
        reason(p.client.seal(&request(1, 1, vec![]))),
        WireReason::RecNonceExhausted
    );
}

#[test]
fn goaway_and_request_error_carry_registry_codes() {
    let g = goaway(WireReason::ServerDraining, 2_000, 41);
    assert_eq!(
        g.fields,
        Fields::Goaway {
            code: 0x0404,
            reconnect_after_ms: 2_000,
            last_request_id: 41
        }
    );
    assert_eq!(
        Status::decode(g.body.as_slice()).unwrap().safe_message,
        "SERVER_DRAINING"
    );
    let e = request_error(3, 77, WireReason::ReqMethodUnknown, 0);
    assert_eq!(e.kind(), MessageKind::Error);
    assert_eq!(
        Status::decode(e.body.as_slice()).unwrap().code,
        super::control::error_code::METHOD_NOT_SUPPORTED
    );
    let _ = session_state::AUTHENTICATED;
}

// ---------------------------------------------------------------------------------------------------------------
// Phase 2 (P2-WIRE): PENDING_AUTH allowlist, server-stream RESPONSEs, push replay for SESSION RESUMED.
// ---------------------------------------------------------------------------------------------------------------

fn first_error(opened: Opened, to: &mut EstablishedSession) -> (Fields, Status) {
    let back = deliver(opened.outbound, to);
    match &back.messages[..] {
        [m] => (m.fields, Status::decode(m.body.as_slice()).unwrap()),
        other => panic!("expected exactly one ERROR, got {other:?}"),
    }
}

#[test]
fn pending_auth_channel_rejects_non_allowlisted_methods_in_the_wire_layer() {
    let mut p = pair();
    let got = deliver(
        p.client
            .seal(&request(1, SEND_MESSAGE, b"x".to_vec()))
            .unwrap(),
        &mut p.server,
    );
    assert!(
        got.messages.is_empty(),
        "the application never sees a non-allowlisted pending request"
    );
    assert_eq!(
        p.server.inflight_requests(),
        0,
        "a rejected request is not in flight"
    );
    let (fields, status) = first_error(got, &mut p.client);
    assert_eq!(
        fields,
        Fields::Error {
            request_id: 1,
            method_id: SEND_MESSAGE
        }
    );
    assert_eq!(status.code, super::control::error_code::AUTH_REQUIRED);
    assert_eq!(status.safe_message, "REQ_AUTH_REQUIRED");
    assert!(
        p.server.closed().is_none(),
        "REQ_AUTH_REQUIRED is not fatal"
    );

    for (id, method) in [(2, LOGIN), (3, super::auth::WIRE_AUTHENTICATE_METHOD_ID)] {
        let got = deliver(
            p.client.seal(&request(id, method, vec![])).unwrap(),
            &mut p.server,
        );
        assert_eq!(
            got.messages.len(),
            1,
            "0x{method:08x} is allowed before authentication"
        );
        assert!(got.outbound.is_empty());
    }
    p.server.set_authenticated(true);
    let got = deliver(
        p.client.seal(&request(4, SEND_MESSAGE, vec![])).unwrap(),
        &mut p.server,
    );
    assert_eq!(
        got.messages.len(),
        1,
        "authenticated channels dispatch every method"
    );
}

#[test]
fn pending_auth_rejection_still_consumes_the_request_id() {
    let mut p = pair();
    deliver(
        p.client.seal(&request(7, SEND_MESSAGE, vec![])).unwrap(),
        &mut p.server,
    );
    let f = p.client.seal(&request(7, LOGIN, vec![])).unwrap();
    assert_eq!(
        reason(p.server.open(&f[0])),
        WireReason::MsgRequestIdReused,
        "ids stay strictly increasing"
    );
}

fn stream_item(id: u64, end: bool, body: &[u8]) -> WireMessage {
    let mut m = WireMessage::new(
        Fields::Response {
            request_id: id,
            method_id: 0x0040_0003,
        },
        body.to_vec(),
    );
    m.end_stream = end;
    m
}

#[test]
fn server_stream_keeps_the_request_open_until_end_stream() {
    let mut p = pair();
    p.server.set_authenticated(true);
    deliver(
        p.client.seal(&request(1, 0x0040_0003, vec![])).unwrap(),
        &mut p.server,
    );
    p.server.begin_stream(1).unwrap();
    for chunk in [b"a".as_slice(), b"b"] {
        let got = deliver(
            p.server.seal(&stream_item(1, false, chunk)).unwrap(),
            &mut p.client,
        );
        assert_eq!(got.messages, vec![stream_item(1, false, chunk)]);
        assert_eq!(
            p.server.inflight_requests(),
            1,
            "a stream item does not complete the request"
        );
    }
    let got = deliver(
        p.server.seal(&stream_item(1, true, b"")).unwrap(),
        &mut p.client,
    );
    assert!(got.messages[0].end_stream);
    assert_eq!(
        p.server.inflight_requests(),
        0,
        "END_STREAM completes the request"
    );
    assert_eq!(
        reason(p.server.begin_stream(1)),
        WireReason::MsgInvalidField,
        "completed requests cannot stream"
    );
}

#[test]
fn begin_stream_requires_an_inflight_request_and_unary_responses_still_complete() {
    let mut p = pair();
    p.server.set_authenticated(true);
    assert_eq!(
        reason(p.server.begin_stream(9)),
        WireReason::MsgInvalidField,
        "unknown request"
    );
    assert!(
        p.server.closed().is_none(),
        "a local API misuse does not poison the session"
    );
    deliver(
        p.client.seal(&request(1, SEND_MESSAGE, vec![])).unwrap(),
        &mut p.server,
    );
    deliver(
        p.server
            .seal(&WireMessage::new(
                Fields::Response {
                    request_id: 1,
                    method_id: SEND_MESSAGE,
                },
                vec![],
            ))
            .unwrap(),
        &mut p.client,
    );
    assert_eq!(
        p.server.inflight_requests(),
        0,
        "a RESPONSE without begin_stream is unary"
    );
}

#[test]
fn error_terminates_a_stream_and_cancel_drops_the_remaining_items() {
    let mut p = pair();
    p.server.set_authenticated(true);
    deliver(
        p.client.seal(&request(1, 0x0040_0003, vec![])).unwrap(),
        &mut p.server,
    );
    p.server.begin_stream(1).unwrap();
    deliver(
        p.server
            .seal(&request_error(
                1,
                0x0040_0003,
                WireReason::ReqDeadlineExceeded,
                0,
            ))
            .unwrap(),
        &mut p.client,
    );
    assert_eq!(
        p.server.inflight_requests(),
        0,
        "ERROR completes the stream"
    );

    deliver(
        p.client.seal(&request(2, 0x0040_0003, vec![])).unwrap(),
        &mut p.server,
    );
    p.server.begin_stream(2).unwrap();
    deliver(
        p.client
            .seal(&WireMessage::new(Fields::Cancel { request_id: 2 }, vec![]))
            .unwrap(),
        &mut p.server,
    );
    assert!(
        p.server
            .seal(&stream_item(2, false, b"late"))
            .unwrap()
            .is_empty(),
        "items after CANCEL are dropped"
    );
    assert!(
        p.server
            .seal(&stream_item(2, false, b"later"))
            .unwrap()
            .is_empty(),
        "every item after CANCEL is dropped"
    );
    assert!(
        p.server
            .seal(&stream_item(2, true, b""))
            .unwrap()
            .is_empty(),
        "END_STREAM after CANCEL is dropped too"
    );
    let unary = WireMessage::new(
        Fields::Response {
            request_id: 2,
            method_id: 0x0040_0003,
        },
        vec![],
    );
    assert_eq!(
        p.server.seal(&unary).unwrap().len(),
        1,
        "after END_STREAM the cancelled id is forgotten"
    );
}

fn unsequenced_push(b: u8) -> Vec<u8> {
    WireMessage::new(
        Fields::Push {
            push_seq: 0,
            update_id: 0x1f2b_0afd,
        },
        vec![b],
    )
    .encode_unchecked_fields()
    .unwrap()
}

#[test]
fn push_state_snapshot_keeps_unacked_pushes_and_the_counter() {
    let mut p = pair();
    for b in 1..=3u8 {
        deliver(
            p.server.seal_bytes(&unsequenced_push(b)).unwrap(),
            &mut p.client,
        );
    }
    deliver(
        p.client
            .seal(&WireMessage::new(
                Fields::PushAck { acked_push_seq: 1 },
                vec![],
            ))
            .unwrap(),
        &mut p.server,
    );
    let state = p.server.push_resume_state();
    assert_eq!(state.next_push_seq, 4);
    assert_eq!(state.peer_acked_push_seq, 1);
    assert_eq!(
        state
            .unacked
            .iter()
            .map(|(seq, _)| *seq)
            .collect::<Vec<_>>(),
        vec![2, 3],
        "acked pushes are released"
    );
    assert!(state.buffered.is_empty());
}

#[test]
fn resumed_session_replays_unacked_pushes_with_their_numbers_and_continues_the_counter() {
    let mut old = pair();
    for b in 1..=3u8 {
        deliver(
            old.server.seal_bytes(&unsequenced_push(b)).unwrap(),
            &mut old.client,
        );
    }
    let state = old.server.push_resume_state();

    let mut new = pair();
    let (replay_from, frames) = new.server.resume_pushes(state, 1).unwrap();
    assert_eq!(replay_from, 2);
    let got = deliver(frames, &mut new.client).messages;
    assert_eq!(
        got.iter()
            .map(|m| (m.fields, m.body.clone()))
            .collect::<Vec<_>>(),
        vec![
            (
                Fields::Push {
                    push_seq: 2,
                    update_id: 0x1f2b_0afd
                },
                vec![2]
            ),
            (
                Fields::Push {
                    push_seq: 3,
                    update_id: 0x1f2b_0afd
                },
                vec![3]
            ),
        ]
    );
    let next = deliver(
        new.server.seal_bytes(&unsequenced_push(4)).unwrap(),
        &mut new.client,
    )
    .messages;
    assert_eq!(
        next[0].fields,
        Fields::Push {
            push_seq: 4,
            update_id: 0x1f2b_0afd
        },
        "push_seq continues across resume"
    );
}

#[test]
fn resume_with_everything_acked_replays_nothing_and_rejects_impossible_acks() {
    let mut old = pair();
    for b in 1..=2u8 {
        deliver(
            old.server.seal_bytes(&unsequenced_push(b)).unwrap(),
            &mut old.client,
        );
    }
    let state = old.server.push_resume_state();
    let mut new = pair();
    let (replay_from, frames) = new.server.resume_pushes(state.clone(), 2).unwrap();
    assert_eq!((replay_from, frames.len()), (3, 0));
    let mut other = pair();
    assert_eq!(
        reason(other.server.resume_pushes(state, 9)),
        WireReason::MsgInvalidField,
        "acked beyond what was sent"
    );
    assert!(other.server.closed().is_none());
}

#[test]
fn resume_requeues_buffered_pushes_behind_the_window() {
    let mut old = handshake(
        client_config(offer(false, 1), RekeyPolicy::default()),
        RekeyPolicy::default(),
        ClientAuth::default(),
    );
    for b in 1..=3u8 {
        deliver(
            old.server.seal_bytes(&unsequenced_push(b)).unwrap(),
            &mut old.client,
        );
    }
    let state = old.server.push_resume_state();
    assert_eq!(state.unacked.len(), 1);
    assert_eq!(
        state.buffered.len(),
        2,
        "two pushes waited behind push_window = 1"
    );
    let mut new = handshake(
        client_config(offer(false, 1), RekeyPolicy::default()),
        RekeyPolicy::default(),
        ClientAuth::default(),
    );
    let (_, frames) = new.server.resume_pushes(state, 0).unwrap();
    let got = deliver(frames, &mut new.client).messages;
    assert_eq!(
        got.iter().map(|m| m.fields).collect::<Vec<_>>(),
        vec![Fields::Push {
            push_seq: 1,
            update_id: 0x1f2b_0afd
        }]
    );
    assert_eq!(
        new.server.buffered_pushes(),
        2,
        "the window still applies after resume"
    );
    let released = deliver(
        new.client
            .seal(&WireMessage::new(
                Fields::PushAck { acked_push_seq: 1 },
                vec![],
            ))
            .unwrap(),
        &mut new.server,
    );
    let got = deliver(released.outbound, &mut new.client).messages;
    assert_eq!(
        got[0].fields,
        Fields::Push {
            push_seq: 2,
            update_id: 0x1f2b_0afd
        }
    );
}
