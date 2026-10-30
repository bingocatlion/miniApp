//! Real WebSocket client for the backend service-process updates smoke.
//!
//! The helper authenticates a receiver WebSocket on node-2, authenticates a
//! sender WebSocket on node-1, sends a binary im-protocol
//! `messages.sendMessage` request through node-1, and waits until node-2
//! receives a binary push frame.

use std::env;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use im_protocol::protocol::{
    api_response, input_channel, input_peer, message, uk_message, uk_update, uk_updates,
    updates_channel_difference, updates_difference, ApiMethodId, ApiRequest, ApiResponse,
    InputChannel, InputChannelCtor, InputPeer, InputPeerUserCtor, MessagesSendMessageRequest,
    UpdatesChannelDifference, UpdatesDifference, UpdatesGetChannelDifferenceRequest,
    UpdatesGetChannelDifferenceResponse, UpdatesGetDifferenceRequest, UpdatesGetDifferenceResponse,
};
use im_protocol::wire2::{uk, ClientEndpoint, ClientEvent, Fields, SessionHandle, WireMessage};
use prost::Message as ProstMessage;
use tokio_tungstenite::{connect_async, tungstenite::Message as WsMessage};

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// WebSocket carrying a wire2 session (ADR-0019). `send(Binary(api_request_bytes))` seals the ApiRequest in a
/// REQUEST record; `next()` opens RECORD frames and yields each message serialized (`WireMessage::encode`).
/// Replaces the retired AES-IGE encryption with the fixed TEST_DEVICE_KEY.
struct Wire2Ws {
    ws: Ws,
    session: SessionHandle,
    pending: std::collections::VecDeque<Vec<u8>>,
}

impl Wire2Ws {
    async fn send(&mut self, message: WsMessage) -> Result<(), Box<dyn std::error::Error>> {
        match message {
            WsMessage::Binary(api_request) => {
                let request = ApiRequest::decode(api_request.as_slice())?;
                let id = self.session.session.lock().next_request_id();
                for frame in self
                    .session
                    .seal(&uk::request_message(id, &request, 20_000))?
                {
                    self.ws.send(WsMessage::Binary(frame)).await?;
                }
                Ok(())
            }
            other => Ok(self.ws.send(other).await?),
        }
    }

    async fn next(&mut self) -> Option<Result<WsMessage, tokio_tungstenite::tungstenite::Error>> {
        loop {
            if let Some(message) = self.pending.pop_front() {
                return Some(Ok(WsMessage::Binary(message)));
            }
            match self.ws.next().await {
                Some(Ok(WsMessage::Binary(frame))) => match self.session.open(&frame) {
                    Ok(opened) => {
                        for out in opened.outbound {
                            if let Err(error) = self.ws.send(WsMessage::Binary(out)).await {
                                return Some(Err(error));
                            }
                        }
                        for message in opened.messages {
                            if let Ok(bytes) = message.encode() {
                                self.pending.push_back(bytes);
                            }
                        }
                    }
                    Err(error) => {
                        eprintln!("wire2 record rejected: {error}");
                        return None;
                    }
                },
                other => return other,
            }
        }
    }
}

/// Noise XK handshake with the server key pinned from `MP_WIRE2_SERVER_PUBKEY`; msg3 carries `access_token` and
/// the device proves `device_key` (the token's device id must be derived from it, wire2-spec §11). Returns once
/// the server's terminal SESSION arrived (error unless AUTHENTICATED).
async fn wire2_connect(
    url: &str,
    access_token: &str,
    device_key: [u8; 32],
) -> Result<Wire2Ws, Box<dyn std::error::Error>> {
    let raw = env_required("MP_WIRE2_SERVER_PUBKEY")?;
    let public: [u8; 32] = hex::decode(raw.trim())?
        .try_into()
        .map_err(|_| "MP_WIRE2_SERVER_PUBKEY must be 32 bytes")?;
    let config = im_protocol::wire2::ClientHandshakeConfig {
        server_key: im_protocol::wire2::PinnedServerKey::from_public(public),
        app_ref: env::var("MP_WIRE2_APP_REF").unwrap_or_else(|_| "app_default".to_string()),
        client_build: "updates_ws_send_message_client".to_string(),
        transport: im_protocol::wire2::TransportKind::Wss,
        client_static_private: device_key,
        offer: Default::default(),
        rekey: Default::default(),
    };
    let (mut ws, _) = connect_async(url).await?;
    let auth = im_protocol::wire2::control::ClientAuth {
        access_token: access_token.to_string(),
        ..Default::default()
    };
    let (mut endpoint, init) = ClientEndpoint::connect(config, auth)?;
    ws.send(WsMessage::Binary(init)).await?;
    loop {
        match tokio::time::timeout(Duration::from_secs(15), ws.next()).await {
            Ok(Some(Ok(WsMessage::Binary(frame)))) => {
                let (event, out) = endpoint.on_frame(&frame)?;
                for f in out {
                    ws.send(WsMessage::Binary(f)).await?;
                }
                if let ClientEvent::Messages(messages) = event {
                    let terminal = messages
                        .iter()
                        .filter_map(im_protocol::wire2::auth::decode_session_state)
                        .find(|(state, _)| {
                            *state != im_protocol::wire2::control::session_state::RESUME_REJECTED
                        });
                    if let Some((state, body)) = terminal {
                        if state != im_protocol::wire2::control::session_state::AUTHENTICATED {
                            return Err(format!(
                                "auth failed from {url}: {:?}",
                                body.reason.map(|r| r.safe_message)
                            )
                            .into());
                        }
                        let session = endpoint.session().ok_or("no session")?;
                        return Ok(Wire2Ws {
                            ws,
                            session,
                            pending: Default::default(),
                        });
                    }
                }
            }
            Ok(Some(Ok(_))) => {}
            Ok(Some(Err(error))) => return Err(error.into()),
            Ok(None) => {
                return Err(format!("websocket closed during wire2 handshake with {url}").into())
            }
            Err(_) => return Err(format!("timeout waiting for SESSION from {url}").into()),
        }
    }
}

fn env_required(key: &str) -> Result<String, Box<dyn std::error::Error>> {
    env::var(key).map_err(|_| format!("missing required env var: {key}").into())
}

fn env_i64(key: &str) -> Result<i64, Box<dyn std::error::Error>> {
    Ok(env_required(key)?.parse::<i64>()?)
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn encrypted_api_request_payload(
    app_id: i64,
    request_id: i64,
    method: &str,
    method_id: ApiMethodId,
    params: Vec<u8>,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let request = ApiRequest {
        request_id,
        method: method.to_string(),
        method_id: method_id as i32,
        params,
        request_time: now_secs(),
        timeout: 10,
        app_id,
        invoke_mode: 0,
        invoke_layer: 0,
        invoke_scope: None,
    };
    // sealed into a wire2 REQUEST record by Wire2Ws::send
    Ok(request.encode_to_vec())
}

fn encrypted_send_message_payload(
    app_id: i64,
    recipient_user_id: i64,
    text: String,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let request_id = now_secs();
    let params = MessagesSendMessageRequest {
        no_webpage: None,
        silent: None,
        background: None,
        clear_draft: None,
        noforwards: None,
        update_stickersets_order: None,
        invert_media: None,
        allow_paid_floodskip: None,
        peer: Some(InputPeer {
            kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                user_id: recipient_user_id,
                access_hash: 0,
                app_id: Some(app_id),
            })),
        }),
        reply_to: None,
        message: text,
        random_id: request_id,
        reply_markup: None,
        entities: Vec::new(),
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    }
    .encode_to_vec();

    encrypted_api_request_payload(
        app_id,
        request_id,
        "messages.sendMessage",
        ApiMethodId::ApiMessagesSendmessage,
        params,
    )
}

fn env_i32_or_default(key: &str, default: i32) -> Result<i32, Box<dyn std::error::Error>> {
    match env::var(key) {
        Ok(value) if !value.trim().is_empty() => Ok(value.parse::<i32>()?),
        _ => Ok(default),
    }
}

fn encrypted_get_difference_payload(
    app_id: i64,
    pts_total_limit: Option<i32>,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let request = UpdatesGetDifferenceRequest {
        pts: 0,
        pts_limit: None,
        pts_total_limit,
        date: 0,
        qts: 0,
        qts_limit: None,
    };
    encrypted_api_request_payload(
        app_id,
        now_secs(),
        "updates.getDifference",
        ApiMethodId::ApiUpdatesGetdifference,
        request.encode_to_vec(),
    )
}

fn env_i64_or_default(key: &str, default: i64) -> Result<i64, Box<dyn std::error::Error>> {
    match env::var(key) {
        Ok(value) if !value.trim().is_empty() => Ok(value.parse::<i64>()?),
        _ => Ok(default),
    }
}

fn encrypted_get_channel_difference_payload(
    app_id: i64,
    channel_id: i64,
    pts: i32,
    limit: i32,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let request = UpdatesGetChannelDifferenceRequest {
        force: None,
        channel: Some(InputChannel {
            kind: Some(input_channel::Kind::InputChannel(InputChannelCtor {
                channel_id,
                access_hash: 0,
                app_id: Some(app_id),
            })),
        }),
        filter: None,
        pts,
        limit,
    };
    encrypted_api_request_payload(
        app_id,
        now_secs(),
        "updates.getChannelDifference",
        ApiMethodId::ApiUpdatesGetchanneldifference,
        request.encode_to_vec(),
    )
}

/// Authenticate with an auth JSON document: `token` (sent in msg3) and `wire2_device_key` (hex X25519 private
/// key the token's device id was derived from; falls back to `MP_WIRE2_DEVICE_KEY`).
async fn send_text_auth_and_wait(
    url: &str,
    auth_json: String,
) -> Result<Wire2Ws, Box<dyn std::error::Error>> {
    let value: serde_json::Value = serde_json::from_str(&auth_json)?;
    let token = value
        .get("token")
        .and_then(|t| t.as_str())
        .ok_or("auth JSON lacks a token")?
        .to_string();
    let key_hex = match value.get("wire2_device_key").and_then(|k| k.as_str()) {
        Some(k) => k.to_string(),
        None => env_required("MP_WIRE2_DEVICE_KEY")?,
    };
    let device_key: [u8; 32] = hex::decode(key_hex.trim())?
        .try_into()
        .map_err(|_| "wire2 device key must be 32 bytes")?;
    wire2_connect(url, &token, device_key).await
}

fn classify_sender_response(response: ApiResponse) -> Result<(), String> {
    match (response.success, response.result) {
        (true, Some(api_response::Result::Data(_))) => Ok(()),
        (false, Some(api_response::Result::Error(error))) => Err(format!(
            "messages.sendMessage failed: code={} message={}",
            error.code, error.message
        )),
        (success, result) => Err(format!(
            "messages.sendMessage returned malformed response: success={success} result={result:?}"
        )),
    }
}

/// RESPONSE message (serialized by Wire2Ws::next) → ApiResponse.
fn decrypt_api_response(frame: &[u8]) -> Option<ApiResponse> {
    let message = WireMessage::decode(frame, &Default::default())
        .ok()?
        .message;
    matches!(message.fields, Fields::Response { .. })
        .then(|| uk::decode_response(&message).ok())
        .flatten()
}

fn decode_receiver_new_message_payload(frame: &[u8]) -> Result<String, Box<dyn std::error::Error>> {
    let pushed = WireMessage::decode(frame, &Default::default())?.message;
    if !matches!(pushed.fields, Fields::Push { .. }) {
        return Err("expected a PUSH message".into());
    }
    let container = uk::message_container_view(&pushed)?;
    for protocol_message in container.messages {
        let Some(message::Payload::UkUpdates(updates)) = protocol_message.payload else {
            continue;
        };
        let Some(uk_updates::Kind::Updates(updates)) = updates.kind else {
            continue;
        };
        for update in updates.updates {
            let Some(uk_update::Kind::UpdateNewMessage(new_message)) = update.kind else {
                continue;
            };
            let message = new_message
                .message
                .ok_or("UpdateNewMessage missing message")?;
            let Some(uk_message::Kind::MessageZymix(message)) = message.kind else {
                return Err("UpdateNewMessage is not MessageZymix".into());
            };
            return Ok(message.payload);
        }
    }
    Err("receiver push missing UpdateNewMessage payload".into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DifferenceKind {
    Empty,
    Updates,
    Slice,
    TooLong,
    None,
}

fn difference_kind(difference: &UpdatesDifference) -> DifferenceKind {
    match difference.kind.as_ref() {
        Some(updates_difference::Kind::UpdatesDifference(_)) => DifferenceKind::Updates,
        Some(updates_difference::Kind::UpdatesDifferenceSlice(_)) => DifferenceKind::Slice,
        Some(updates_difference::Kind::UpdatesDifferenceEmpty(_)) => DifferenceKind::Empty,
        Some(updates_difference::Kind::UpdatesDifferenceTooLong(_)) => DifferenceKind::TooLong,
        None => DifferenceKind::None,
    }
}

fn difference_update_count(difference: &UpdatesDifference) -> usize {
    match difference.kind.as_ref() {
        Some(updates_difference::Kind::UpdatesDifference(value)) => {
            value.new_messages.len() + value.other_updates.len()
        }
        Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
            value.new_messages.len() + value.other_updates.len()
        }
        Some(updates_difference::Kind::UpdatesDifferenceEmpty(_)) => 0,
        Some(updates_difference::Kind::UpdatesDifferenceTooLong(_)) => 1,
        None => 0,
    }
}

fn decode_difference_from_response(
    response: ApiResponse,
) -> Result<UpdatesDifference, Box<dyn std::error::Error>> {
    if !response.success {
        return Err(format!("updates.getDifference failed: {:?}", response.result).into());
    }
    let data = match response.result {
        Some(api_response::Result::Data(data)) => data,
        other => return Err(format!("updates.getDifference missing data: {other:?}").into()),
    };
    let response = UpdatesGetDifferenceResponse::decode(data.as_slice())?;
    let difference = response
        .result
        .ok_or("updates.getDifference response missing result")?;
    Ok(difference)
}

fn decode_difference_update_count_from_response(
    response: ApiResponse,
) -> Result<usize, Box<dyn std::error::Error>> {
    let difference = decode_difference_from_response(response)?;
    Ok(difference_update_count(&difference))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChannelDifferenceKind {
    Empty,
    Updates,
    TooLong,
    None,
}

fn channel_difference_kind(difference: &UpdatesChannelDifference) -> ChannelDifferenceKind {
    match difference.kind.as_ref() {
        Some(updates_channel_difference::Kind::UpdatesChannelDifference(_)) => {
            ChannelDifferenceKind::Updates
        }
        Some(updates_channel_difference::Kind::UpdatesChannelDifferenceEmpty(_)) => {
            ChannelDifferenceKind::Empty
        }
        Some(updates_channel_difference::Kind::UpdatesChannelDifferenceTooLong(_)) => {
            ChannelDifferenceKind::TooLong
        }
        None => ChannelDifferenceKind::None,
    }
}

fn decode_channel_difference_from_response(
    response: ApiResponse,
) -> Result<UpdatesChannelDifference, Box<dyn std::error::Error>> {
    if !response.success {
        return Err(format!("updates.getChannelDifference failed: {:?}", response.result).into());
    }
    let data = match response.result {
        Some(api_response::Result::Data(data)) => data,
        other => {
            return Err(format!("updates.getChannelDifference missing data: {other:?}").into())
        }
    };
    let response = UpdatesGetChannelDifferenceResponse::decode(data.as_slice())?;
    let difference = response
        .result
        .ok_or("updates.getChannelDifference response missing result")?;
    Ok(difference)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let node1_ws_url = env_required("NODE1_WS_URL")?;
    let node2_ws_url = env_required("NODE2_WS_URL")?;
    let sender_auth_json = env_required("SENDER_AUTH_JSON")?;
    let receiver_auth_json = env_required("RECEIVER_AUTH_JSON")?;
    let app_id = env_i64("APP_ID")?;
    let recipient_protocol_user_id = env_i64("RECIPIENT_PROTOCOL_USER_ID")?;
    let text = env::var("MESSAGE_TEXT")
        .unwrap_or_else(|_| format!("service-process-cross-node-smoke-{}", now_secs()));

    let smoke_mode = env::var("SMOKE_MODE").unwrap_or_else(|_| "online_push".to_string());
    match smoke_mode.as_str() {
        "online_push" => {
            run_online_push(
                node1_ws_url,
                node2_ws_url,
                sender_auth_json,
                receiver_auth_json,
                app_id,
                recipient_protocol_user_id,
                text,
            )
            .await
        }
        "offline_difference" => {
            run_offline_difference(
                node1_ws_url,
                node2_ws_url,
                sender_auth_json,
                receiver_auth_json,
                app_id,
                recipient_protocol_user_id,
                text,
            )
            .await
        }
        "offline_difference_too_long" => {
            run_offline_difference_too_long(
                node1_ws_url,
                node2_ws_url,
                sender_auth_json,
                receiver_auth_json,
                app_id,
                recipient_protocol_user_id,
                text,
            )
            .await
        }
        "channel_difference" => {
            run_channel_difference(node1_ws_url, receiver_auth_json, app_id).await
        }
        other => Err(format!("unsupported SMOKE_MODE: {other}").into()),
    }
}

async fn run_channel_difference(
    ws_url: String,
    auth_json: String,
    app_id: i64,
) -> Result<(), Box<dyn std::error::Error>> {
    let channel_id = env_i64_or_default("CHANNEL_ID", 70001)?;
    let pts = env_i32_or_default("CHANNEL_PTS", 0)?;
    let limit = env_i32_or_default("CHANNEL_LIMIT", 10)?.max(0);
    let mut ws = send_text_auth_and_wait(&ws_url, auth_json).await?;
    let request = encrypted_get_channel_difference_payload(app_id, channel_id, pts, limit)?;
    ws.send(WsMessage::Binary(request)).await?;

    let deadline = tokio::time::sleep(Duration::from_secs(20));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => return Err("timeout waiting for updates.getChannelDifference ApiResponse".into()),
            frame = ws.next() => {
                match frame {
                    Some(Ok(WsMessage::Binary(bytes))) => {
                        let Some(response) = decrypt_api_response(&bytes) else {
                            continue;
                        };
                        let difference = decode_channel_difference_from_response(response)?;
                        println!(
                            "updates_ws_send_message_client channel_difference ok: channel_id={} kind={:?}",
                            channel_id,
                            channel_difference_kind(&difference),
                        );
                        return Ok(());
                    }
                    Some(Ok(WsMessage::Text(text))) if text.contains("protocol_error") => {
                        return Err(format!("channel difference protocol error: {text}").into());
                    }
                    Some(Ok(WsMessage::Ping(bytes))) => ws.send(WsMessage::Pong(bytes)).await?,
                    Some(Ok(_)) => {}
                    Some(Err(error)) => return Err(error.into()),
                    None => return Err("websocket closed before channel difference".into()),
                }
            }
        }
    }
}

async fn run_online_push(
    node1_ws_url: String,
    node2_ws_url: String,
    sender_auth_json: String,
    receiver_auth_json: String,
    app_id: i64,
    recipient_protocol_user_id: i64,
    text: String,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut receiver_ws = send_text_auth_and_wait(&node2_ws_url, receiver_auth_json).await?;
    let mut sender_ws = send_text_auth_and_wait(&node1_ws_url, sender_auth_json).await?;
    let request = encrypted_send_message_payload(app_id, recipient_protocol_user_id, text.clone())?;
    sender_ws.send(WsMessage::Binary(request)).await?;

    let mut sender_response_ok = false;
    let mut receiver_push_bytes = None;
    let mut sender_open = true;
    let push_deadline = tokio::time::sleep(Duration::from_secs(30));
    tokio::pin!(push_deadline);
    loop {
        tokio::select! {
            _ = &mut push_deadline => return Err("timeout waiting for receiver binary push frame".into()),
            frame = sender_ws.next(), if sender_open => {
                match frame {
                    Some(Ok(WsMessage::Binary(bytes))) => {
                        if let Some(response) = decrypt_api_response(&bytes) {
                            classify_sender_response(response)?;
                            sender_response_ok = true;
                            if let Some(push_bytes) = receiver_push_bytes {
                                println!(
                                    "updates_ws_send_message_client ok: sender_response=ok receiver_binary_push_bytes={push_bytes}",
                                );
                                return Ok(());
                            }
                        }
                    }
                    Some(Ok(WsMessage::Text(text))) if text.contains("protocol_error") => {
                        return Err(format!("sender protocol error: {text}").into());
                    }
                    Some(Ok(WsMessage::Ping(bytes))) => sender_ws.send(WsMessage::Pong(bytes)).await?,
                    Some(Ok(_)) => {}
                    Some(Err(error)) => return Err(error.into()),
                    None => sender_open = false,
                }
            }
            frame = receiver_ws.next(), if receiver_push_bytes.is_none() => {
                match frame {
                    Some(Ok(WsMessage::Binary(bytes))) => {
                        let received_payload = decode_receiver_new_message_payload(&bytes)?;
                        if received_payload != text {
                            return Err(format!(
                                "receiver message payload mismatch: expected={text:?} actual={received_payload:?}"
                            )
                            .into());
                        }
                        receiver_push_bytes = Some(bytes.len());
                        if sender_response_ok {
                            println!(
                                "updates_ws_send_message_client ok: sender_response=ok receiver_binary_push_bytes={}",
                                bytes.len(),
                            );
                            return Ok(());
                        }
                    }
                    Some(Ok(WsMessage::Text(text))) if text.contains("protocol_error") => {
                        return Err(format!("receiver protocol error: {text}").into());
                    }
                    Some(Ok(WsMessage::Ping(bytes))) => receiver_ws.send(WsMessage::Pong(bytes)).await?,
                    Some(Ok(_)) => {}
                    Some(Err(error)) => return Err(error.into()),
                    None => return Err("receiver websocket closed before push".into()),
                }
            }
        }
    }
}

async fn run_offline_difference(
    node1_ws_url: String,
    node2_ws_url: String,
    sender_auth_json: String,
    receiver_auth_json: String,
    app_id: i64,
    recipient_protocol_user_id: i64,
    text: String,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut sender_ws = send_text_auth_and_wait(&node1_ws_url, sender_auth_json).await?;
    let request = encrypted_send_message_payload(app_id, recipient_protocol_user_id, text)?;
    sender_ws.send(WsMessage::Binary(request)).await?;

    let mut sender_response_ok = false;
    let sender_deadline = tokio::time::sleep(Duration::from_secs(5));
    tokio::pin!(sender_deadline);
    loop {
        tokio::select! {
            _ = &mut sender_deadline => break,
            frame = sender_ws.next() => {
                match frame {
                    Some(Ok(WsMessage::Binary(bytes))) => {
                        if let Some(response) = decrypt_api_response(&bytes) {
                            classify_sender_response(response)?;
                            sender_response_ok = true;
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Text(text))) if text.contains("protocol_error") => {
                        return Err(format!("offline sender protocol error: {text}").into());
                    }
                    Some(Ok(WsMessage::Ping(bytes))) => sender_ws.send(WsMessage::Pong(bytes)).await?,
                    Some(Ok(_)) => {}
                    Some(Err(error)) => return Err(error.into()),
                    None => break,
                }
            }
        }
    }

    if !sender_response_ok {
        return Err("timeout waiting for successful messages.sendMessage response".into());
    }

    let mut receiver_ws = send_text_auth_and_wait(&node2_ws_url, receiver_auth_json).await?;
    let request = encrypted_get_difference_payload(app_id, None)?;
    receiver_ws.send(WsMessage::Binary(request)).await?;
    let mut ignored_push_frames = 0usize;
    let difference_deadline = tokio::time::sleep(Duration::from_secs(20));
    tokio::pin!(difference_deadline);
    loop {
        tokio::select! {
            _ = &mut difference_deadline => return Err("timeout waiting for receiver updates.getDifference ApiResponse".into()),
            frame = receiver_ws.next() => {
                match frame {
                    Some(Ok(WsMessage::Binary(bytes))) => {
                        let Some(response) = decrypt_api_response(&bytes) else {
                            WireMessage::decode(&bytes, &Default::default())?;
                            ignored_push_frames += 1;
                            continue;
                        };
                        let update_count = decode_difference_update_count_from_response(response)?;
                        if update_count == 0 {
                            return Err("updates.getDifference returned no offline updates".into());
                        }
                        println!(
                            "updates_ws_send_message_client offline_difference ok: sender_response={} difference_update_count={} ignored_push_frames={}",
                            "ok",
                            update_count,
                            ignored_push_frames,
                        );
                        return Ok(());
                    }
                    Some(Ok(WsMessage::Text(text))) if text.contains("protocol_error") => {
                        return Err(format!("offline receiver protocol error: {text}").into());
                    }
                    Some(Ok(WsMessage::Ping(bytes))) => receiver_ws.send(WsMessage::Pong(bytes)).await?,
                    Some(Ok(_)) => {}
                    Some(Err(error)) => return Err(error.into()),
                    None => return Err("offline receiver websocket closed before difference".into()),
                }
            }
        }
    }
}

async fn send_offline_message(
    sender_ws: &mut Wire2Ws,
    app_id: i64,
    recipient_protocol_user_id: i64,
    text: String,
) -> Result<bool, Box<dyn std::error::Error>> {
    let request = encrypted_send_message_payload(app_id, recipient_protocol_user_id, text)?;
    sender_ws.send(WsMessage::Binary(request)).await?;

    let mut sender_response_ok = false;
    let sender_deadline = tokio::time::sleep(Duration::from_secs(5));
    tokio::pin!(sender_deadline);
    loop {
        tokio::select! {
            _ = &mut sender_deadline => break,
            frame = sender_ws.next() => {
                match frame {
                    Some(Ok(WsMessage::Binary(bytes))) => {
                        if let Some(response) = decrypt_api_response(&bytes) {
                            classify_sender_response(response)?;
                            sender_response_ok = true;
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Text(text))) if text.contains("protocol_error") => {
                        return Err(format!("offline sender protocol error: {text}").into());
                    }
                    Some(Ok(WsMessage::Ping(bytes))) => sender_ws.send(WsMessage::Pong(bytes)).await?,
                    Some(Ok(_)) => {}
                    Some(Err(error)) => return Err(error.into()),
                    None => break,
                }
            }
        }
    }
    if sender_response_ok {
        Ok(true)
    } else {
        Err("timeout waiting for successful messages.sendMessage response".into())
    }
}

async fn run_offline_difference_too_long(
    node1_ws_url: String,
    node2_ws_url: String,
    sender_auth_json: String,
    receiver_auth_json: String,
    app_id: i64,
    recipient_protocol_user_id: i64,
    text: String,
) -> Result<(), Box<dyn std::error::Error>> {
    let message_count = env_i32_or_default("TOO_LONG_MESSAGE_COUNT", 4)?.max(2);
    let pts_total_limit = env_i32_or_default("TOO_LONG_PTS_TOTAL_LIMIT", 1)?.max(1);
    if message_count <= pts_total_limit {
        return Err(format!(
            "TOO_LONG_MESSAGE_COUNT must exceed TOO_LONG_PTS_TOTAL_LIMIT: count={message_count} limit={pts_total_limit}"
        )
        .into());
    }

    let mut sender_ws = send_text_auth_and_wait(&node1_ws_url, sender_auth_json).await?;
    let mut sender_success_count = 0usize;
    for index in 0..message_count {
        let message_text = format!("{text}-{index}");
        if send_offline_message(
            &mut sender_ws,
            app_id,
            recipient_protocol_user_id,
            message_text,
        )
        .await?
        {
            sender_success_count += 1;
        }
    }

    let mut receiver_ws = send_text_auth_and_wait(&node2_ws_url, receiver_auth_json).await?;
    let request = encrypted_get_difference_payload(app_id, Some(pts_total_limit))?;
    receiver_ws.send(WsMessage::Binary(request)).await?;
    let mut ignored_push_frames = 0usize;
    let difference_deadline = tokio::time::sleep(Duration::from_secs(20));
    tokio::pin!(difference_deadline);
    loop {
        tokio::select! {
            _ = &mut difference_deadline => return Err("timeout waiting for receiver tooLong updates.getDifference ApiResponse".into()),
            frame = receiver_ws.next() => {
                match frame {
                    Some(Ok(WsMessage::Binary(bytes))) => {
                        let Some(response) = decrypt_api_response(&bytes) else {
                            WireMessage::decode(&bytes, &Default::default())?;
                            ignored_push_frames += 1;
                            continue;
                        };
                        let difference = decode_difference_from_response(response)?;
                        if difference_kind(&difference) != DifferenceKind::TooLong {
                            return Err(format!(
                                "updates.getDifference expected UpdatesDifferenceTooLong, got {:?} with update_count={}",
                                difference_kind(&difference),
                                difference_update_count(&difference)
                            )
                            .into());
                        }
                        println!(
                            "updates_ws_send_message_client offline_difference_too_long ok: sender_success_count={} message_count={} pts_total_limit={} ignored_push_frames={}",
                            sender_success_count,
                            message_count,
                            pts_total_limit,
                            ignored_push_frames,
                        );
                        return Ok(());
                    }
                    Some(Ok(WsMessage::Text(text))) if text.contains("protocol_error") => {
                        return Err(format!("tooLong receiver protocol error: {text}").into());
                    }
                    Some(Ok(WsMessage::Ping(bytes))) => receiver_ws.send(WsMessage::Pong(bytes)).await?,
                    Some(Ok(_)) => {}
                    Some(Err(error)) => return Err(error.into()),
                    None => return Err("tooLong receiver websocket closed before difference".into()),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::{
        message, uk_message, uk_update, uk_updates, ApiError, CompressionType,
        Message as ProtocolMessage, MessageContainer, MessageZymixCtor, UkMessage, UkUpdate,
        UkUpdates, UpdateNewMessageCtor, UpdatesCtor,
    };

    #[test]
    fn classify_sender_response_surfaces_rpc_error_details() {
        let response = ApiResponse {
            request_id: 7,
            method: "messages.sendMessage".to_string(),
            response_time: 0,
            success: false,
            app_id: 1,
            result: Some(api_response::Result::Error(ApiError {
                code: 9999,
                message: "dialog db failed".to_string(),
                details: String::new(),
            })),
        };

        let error = classify_sender_response(response).expect_err("RPC failure must fail smoke");
        assert_eq!(
            error,
            "messages.sendMessage failed: code=9999 message=dialog db failed"
        );
    }

    #[test]
    fn receiver_push_parser_requires_expected_new_message_payload() {
        let expected = "live-message-payload";
        let updates = UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![UkUpdate {
                    kind: Some(uk_update::Kind::UpdateNewMessage(UpdateNewMessageCtor {
                        message: Some(UkMessage {
                            kind: Some(uk_message::Kind::MessageZymix(MessageZymixCtor {
                                id: 77,
                                from_id: None,
                                peer_id: None,
                                date: 1,
                                payload: expected.to_string(),
                            })),
                        }),
                        pts: 1,
                        pts_count: 1,
                    })),
                }],
                users: Vec::new(),
                chats: Vec::new(),
                date: 1,
                seq: 1,
            })),
        };
        let mut push = uk::push_message(&updates);
        if let Fields::Push { push_seq, .. } = &mut push.fields {
            *push_seq = 1;
        }
        let frame = push.encode().expect("encode receiver push message");

        assert_eq!(
            decode_receiver_new_message_payload(&frame).unwrap(),
            expected
        );
    }
}
