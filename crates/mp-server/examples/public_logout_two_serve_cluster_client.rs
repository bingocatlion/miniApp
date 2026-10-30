//! Exercise public Logout across two independently running Backend processes.
//!
//! The runner owns process lifecycle and durable-store readback. This client
//! owns only the real authenticated WebSocket observations.

use std::{env, time::Duration};

use futures_util::{SinkExt, StreamExt};
use im_protocol::{
    protocol::{api_response, ApiMethodId, ApiRequest, ApiResponse},
    wire2::{uk, ClientEndpoint, ClientEvent, SessionHandle},
};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{protocol::frame::coding::CloseCode, Message as WsMessage},
    MaybeTlsStream, WebSocketStream,
};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

fn required(key: &str) -> Result<String, Box<dyn std::error::Error>> {
    env::var(key).map_err(|_| format!("missing required environment variable: {key}").into())
}

fn parse_i64(key: &str) -> Result<i64, Box<dyn std::error::Error>> {
    Ok(required(key)?.parse()?)
}

/// Access token of an auth JSON document (`{"token": …}`; the other fields are carried by the signed token).
fn token_of(auth_json: &str) -> Result<String, Box<dyn std::error::Error>> {
    let value: serde_json::Value = serde_json::from_str(auth_json)?;
    Ok(value
        .get("token")
        .and_then(|t| t.as_str())
        .ok_or("auth JSON lacks a token")?
        .to_string())
}

/// Noise XK handshake carrying the access token in msg3; returns the session once SESSION(AUTHENTICATED) arrives.
async fn authenticated_socket(
    url: &str,
    auth_json: &str,
) -> Result<(Ws, SessionHandle), Box<dyn std::error::Error>> {
    let (mut socket, _) = connect_async(url).await?;
    let (session, state) = wire2_handshake(&mut socket, url, &token_of(auth_json)?).await?;
    if state != im_protocol::wire2::control::session_state::AUTHENTICATED {
        return Err(format!("authentication rejected by {url} (SESSION state {state})").into());
    }
    Ok((socket, session))
}

/// Handshake with the server key pinned from `AB_WIRE2_SERVER_PUBKEY` and the device Noise key from
/// `AB_WIRE2_DEVICE_KEY` (the token's device id must be derived from it); returns the terminal SESSION state.
async fn wire2_handshake(
    socket: &mut Ws,
    url: &str,
    access_token: &str,
) -> Result<(SessionHandle, u8), Box<dyn std::error::Error>> {
    let public: [u8; 32] = hex::decode(required("AB_WIRE2_SERVER_PUBKEY")?.trim())?
        .try_into()
        .map_err(|_| "AB_WIRE2_SERVER_PUBKEY must be 32 bytes")?;
    let device_key: [u8; 32] = hex::decode(required("AB_WIRE2_DEVICE_KEY")?.trim())?
        .try_into()
        .map_err(|_| "AB_WIRE2_DEVICE_KEY must be 32 bytes")?;
    let config = im_protocol::wire2::ClientHandshakeConfig {
        server_key: im_protocol::wire2::PinnedServerKey::from_public(public),
        app_ref: env::var("AB_WIRE2_APP_REF").unwrap_or_else(|_| "app_default".to_string()),
        client_build: "public_logout_two_serve_cluster_client".to_string(),
        transport: im_protocol::wire2::TransportKind::Wss,
        client_static_private: device_key,
        offer: Default::default(),
        rekey: Default::default(),
    };
    let auth = im_protocol::wire2::control::ClientAuth {
        access_token: access_token.to_string(),
        ..Default::default()
    };
    let (mut endpoint, init) = ClientEndpoint::connect(config, auth)?;
    socket.send(WsMessage::Binary(init)).await?;
    loop {
        let frame = timeout(Duration::from_secs(15), socket.next())
            .await?
            .ok_or_else(|| format!("socket closed during the wire2 handshake with {url}"))??;
        let WsMessage::Binary(bytes) = frame else {
            continue;
        };
        let (event, out) = endpoint.on_frame(&bytes)?;
        for f in out {
            socket.send(WsMessage::Binary(f)).await?;
        }
        if let ClientEvent::Messages(messages) = event {
            let terminal = messages
                .iter()
                .filter_map(im_protocol::wire2::auth::decode_session_state)
                .map(|(state, _)| state)
                .find(|state| {
                    *state != im_protocol::wire2::control::session_state::RESUME_REJECTED
                });
            if let Some(state) = terminal {
                return Ok((endpoint.session().ok_or("no wire2 session")?, state));
            }
        }
    }
}

fn logout_request(app_id: i64) -> ApiRequest {
    ApiRequest {
        request_id: 9_101_001,
        method: "auth.logout".to_string(),
        method_id: ApiMethodId::ApiAuthLogout as i32,
        params: Vec::new(),
        request_time: 1_786_000_000,
        timeout: 10,
        app_id,
        invoke_mode: 0,
        invoke_layer: 0,
        invoke_scope: None,
    }
}

fn decode_response(
    session: &SessionHandle,
    frame: &[u8],
) -> Result<ApiResponse, Box<dyn std::error::Error>> {
    let opened = session.open(frame)?;
    let message = opened
        .messages
        .into_iter()
        .next()
        .ok_or("record carried no message")?;
    Ok(uk::decode_response(&message)?)
}

async fn expect_policy_close(
    socket: &mut Ws,
    label: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let frame = timeout(Duration::from_secs(30), socket.next())
        .await?
        .ok_or("WebSocket stream ended unexpectedly")??;
    match frame {
        WsMessage::Close(Some(reason))
            if reason.code == CloseCode::Policy && reason.reason == "admin_disconnect" =>
        {
            Ok(())
        }
        other => Err(format!("{label} expected Policy/admin_disconnect, got {other:?}").into()),
    }
}

async fn assert_target_auth_is_rejected(
    url: &str,
    auth_json: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let (mut socket, _) = connect_async(url).await?;
    let (_, state) = wire2_handshake(&mut socket, url, &token_of(auth_json)?).await?;
    if state == im_protocol::wire2::control::session_state::PENDING_AUTH {
        Ok(())
    } else {
        Err(format!("revoked target unexpectedly authenticated (SESSION state {state})").into())
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let node1_url = required("NODE1_WS_URL")?;
    let node2_url = required("NODE2_WS_URL")?;
    let target_auth_json = required("TARGET_AUTH_JSON")?;
    let sibling_auth_json = required("SIBLING_AUTH_JSON")?;
    let app_id = parse_i64("TARGET_APP_ID")?;
    let target_device_id = parse_i64("TARGET_DEVICE_ID")?;
    let target_session_id = parse_i64("TARGET_SESSION_ID")?;

    let (mut target_node1, target_session) =
        authenticated_socket(&node1_url, &target_auth_json).await?;
    let (mut target_node2, _) = authenticated_socket(&node2_url, &target_auth_json).await?;
    let (mut sibling_node2, _) = authenticated_socket(&node2_url, &sibling_auth_json).await?;
    // device/session are bound by the gateway-authenticated scope, never by client input
    let _ = (target_device_id, target_session_id);

    let wire_id = target_session.session.lock().next_request_id();
    for frame in target_session.seal(&uk::request_message(
        wire_id,
        &logout_request(app_id),
        10_000,
    ))? {
        target_node1.send(WsMessage::Binary(frame)).await?;
    }
    let response_frame = timeout(Duration::from_secs(10), target_node1.next())
        .await?
        .ok_or("Logout did not return a response")??;
    let response = match response_frame {
        WsMessage::Binary(bytes) => decode_response(&target_session, &bytes)?,
        other => {
            return Err(format!("expected encrypted auth.logout response, got {other:?}").into())
        }
    };
    if response.request_id != 9_101_001
        || !response.success
        || !matches!(response.result, Some(api_response::Result::Data(_)))
    {
        return Err(format!("auth.logout did not report public success: {response:?}").into());
    }
    expect_policy_close(&mut target_node1, "node one target").await?;
    expect_policy_close(&mut target_node2, "node two target").await?;

    sibling_node2
        .send(WsMessage::Ping(vec![0x51, 0x52]))
        .await?;
    let sibling_frame = timeout(Duration::from_secs(5), sibling_node2.next())
        .await?
        .ok_or("sibling socket closed after target Logout")??;
    match sibling_frame {
        WsMessage::Pong(bytes) if bytes == vec![0x51, 0x52] => {}
        other => {
            return Err(
                format!("sibling did not remain live after target Logout: {other:?}").into(),
            )
        }
    }

    assert_target_auth_is_rejected(&node2_url, &target_auth_json).await?;
    let _sibling_probe = authenticated_socket(&node2_url, &sibling_auth_json).await?;
    println!("two-serve logout WebSocket observations passed");
    Ok(())
}
