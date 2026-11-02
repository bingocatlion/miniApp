use crate::auth::AuthManager;
use crate::error::FfiResult;
use crate::helpers::{
    CoreUpdateListenerAdapter, DialogPeerType, E2eePrivateStoreBackendType, NetworkStats,
    PeerId as FfiPeerId, PeerType as FfiPeerType, StorageBackendType,
};
use crate::runtime::RUNTIME;
use futures_util::{SinkExt, StreamExt};
use prost::Message as ProstMessage;
use reqwest::StatusCode;
use serde_json::Value as JsonValue;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;
use mp_sdk_core::errors::SdkError as CoreSessionError;
use mp_sdk_core::group_channel_session::{ProtocolClientRpcTransport, SessionRpcTransport};
use mp_sdk_core::messaging_client::{
    ConnectionState as CoreConnectionState, Message as CoreMessage,
    MessagingClientConfig as CoreMessagingClientConfig,
    PlatformMessagingClient as CoreMessagingClient, UnifiedMessagingClient,
};
use mp_sdk_core::updates::{
    LocalMessage, UpdatesConfig, UpdatesStorageBackend, UpdatesStorageFactory,
};
use mp_sdk_core::{
    AccountSession, ChannelForwardMessagesOptions, ChannelSession,
    FeedContentKindValue, FeedMediaPublishOptions, GroupSession, PeerId as CorePeerId,
    PeerType as CorePeerType, SlowMode,
};

use mp_sdk_core::wire2_config::Wire2Settings;
use im_protocol::wire2::{uk, ClientEndpoint, ClientEvent, Fields, SessionHandle};
use im_protocol::protocol::{
    api_response, ApiMethodId, ApiRequest, ApiResponse, UpdatesGetDifferenceRequest,
};
use tokio_tungstenite::{connect_async, tungstenite::Message as WsMessage};

static FEED_COMPAT_SEND_MEDIA_CALLS: AtomicU64 = AtomicU64::new(0);
static FEED_COMPAT_FORWARD_CALLS: AtomicU64 = AtomicU64::new(0);
const CORE_PEER_TYPE_USER: i32 = 1;
const AUTH_JSON_TOKEN_PREFIX: &str = "AUTH_JSON:";
const AUTH_JSON_PTS_TOTAL_LIMIT_TOKEN_PREFIX: &str = "AUTH_JSON_PTS_TOTAL_LIMIT:";

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn dialog_summary_json(value: mp_sdk_core::sdk_api::SdkDialogSummary) -> JsonValue {
    let peer_type_name = value.dialog_id.peer_type.as_str();
    serde_json::json!({
        "dialog_id": {
            "app_id": value.dialog_id.app_id,
            "peer_type": peer_type_name,
            "peer_id": value.dialog_id.peer_id,
            "key": value.dialog_id.to_key(),
        },
        "app_id": value.dialog_id.app_id,
        "peer_type": value.peer_type,
        "peer_type_name": peer_type_name,
        "peer_id": value.peer_id,
        "top_message": value.top_message,
        "read_inbox_max": value.read_inbox_max,
        "read_outbox_max": value.read_outbox_max,
        "unread_count": value.unread_count,
        "unread_mentions": value.unread_mentions,
        "unread_reactions": value.unread_reactions,
        "pts": value.pts,
        "folder_id": value.folder_id,
        "ttl_period": value.ttl_period,
        "has_draft": value.has_draft,
        "pinned_order": value.pinned_order,
        "is_pinned": value.is_pinned,
        "is_unread_mark": value.is_unread_mark,
        "notify_mute_until": value.notify_mute_until,
        "updated_at": value.updated_at,
    })
}

fn optional_dialog_summary_to_json(
    value: Option<mp_sdk_core::sdk_api::SdkDialogSummary>,
) -> FfiResult<String> {
    let payload = value.map(dialog_summary_json).unwrap_or(JsonValue::Null);
    serde_json::to_string(&payload).map_err(|_| crate::error::SdkError::SerializationError)
}

fn dialog_page_to_json(value: mp_sdk_core::sdk_api::SdkDialogPage) -> FfiResult<String> {
    let payload = serde_json::json!({
        "dialogs": value.dialogs.into_iter().map(dialog_summary_json).collect::<Vec<_>>(),
        "folder_id": value.folder_id,
        "limit": value.limit,
        "offset": value.offset,
        "next_offset": value.next_offset,
    });
    serde_json::to_string(&payload).map_err(|_| crate::error::SdkError::SerializationError)
}

fn method_name(method_id: i32) -> &'static str {
    match method_id {
        value if value == ApiMethodId::ApiUpdatesGetdifference as i32 => "updates.getDifference",
        value if value == ApiMethodId::ApiUpdatesGetstate as i32 => "updates.getState",
        value if value == ApiMethodId::ApiMessagesSendmessage as i32 => "messages.sendMessage",
        value if value == ApiMethodId::ApiMessagesReadhistory as i32 => "messages.readHistory",
        value if value == ApiMethodId::ApiChannelsReadhistory as i32 => "channels.readHistory",
        value if value == ApiMethodId::ApiMessagesDeletemessages as i32 => {
            "messages.deleteMessages"
        }
        value if value == ApiMethodId::ApiChannelsDeletemessages as i32 => {
            "channels.deleteMessages"
        }
        value if value == ApiMethodId::ApiChannelsReportspam as i32 => "channels.reportSpam",
        value if value == ApiMethodId::ApiChannelsReportantispamfalsepositive as i32 => {
            "channels.reportAntiSpamFalsePositive"
        }
        value if value == ApiMethodId::ApiAccountSetauthorizationttl as i32 => {
            "account.setAuthorizationTTL"
        }
        value if value == ApiMethodId::ApiInitconnection as i32 => "initConnection",
        _ => "unknown",
    }
}

fn method_id_to_api_method(method_id: i32) -> Result<ApiMethodId, CoreSessionError> {
    match method_id {
        value if value == ApiMethodId::ApiUpdatesGetdifference as i32 => {
            Ok(ApiMethodId::ApiUpdatesGetdifference)
        }
        value if value == ApiMethodId::ApiUpdatesGetstate as i32 => {
            Ok(ApiMethodId::ApiUpdatesGetstate)
        }
        value if value == ApiMethodId::ApiMessagesSendmessage as i32 => {
            Ok(ApiMethodId::ApiMessagesSendmessage)
        }
        value if value == ApiMethodId::ApiMessagesReadhistory as i32 => {
            Ok(ApiMethodId::ApiMessagesReadhistory)
        }
        value if value == ApiMethodId::ApiChannelsReadhistory as i32 => {
            Ok(ApiMethodId::ApiChannelsReadhistory)
        }
        value if value == ApiMethodId::ApiMessagesDeletemessages as i32 => {
            Ok(ApiMethodId::ApiMessagesDeletemessages)
        }
        value if value == ApiMethodId::ApiChannelsDeletemessages as i32 => {
            Ok(ApiMethodId::ApiChannelsDeletemessages)
        }
        value if value == ApiMethodId::ApiChannelsReportspam as i32 => {
            Ok(ApiMethodId::ApiChannelsReportspam)
        }
        value if value == ApiMethodId::ApiChannelsReportantispamfalsepositive as i32 => {
            Ok(ApiMethodId::ApiChannelsReportantispamfalsepositive)
        }
        value if value == ApiMethodId::ApiAccountSetauthorizationttl as i32 => {
            Ok(ApiMethodId::ApiAccountSetauthorizationttl)
        }
        value if value == ApiMethodId::ApiInitconnection as i32 => {
            Ok(ApiMethodId::ApiInitconnection)
        }
        other => Err(CoreSessionError::InternalError(format!(
            "unsupported FFI text-auth transport method_id={other}"
        ))),
    }
}

/// Builds the `ApiRequest` carried in a wire2 REQUEST record (replaces the retired AES-IGE payload with a
/// fixed device key).
fn api_request(
    app_id: i64,
    request_id: i64,
    method: &str,
    method_id: ApiMethodId,
    params: Vec<u8>,
) -> ApiRequest {
    ApiRequest {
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
    }
}

/// Opens one wire2 RECORD frame; returns the RESPONSE (or ERROR mapped to a failed response) if it carries one,
/// plus any outbound control frames (PUSH_ACK etc.) the session wants sent.
fn open_api_response(
    session: &SessionHandle,
    frame: &[u8],
) -> Result<(Option<ApiResponse>, Vec<Vec<u8>>), CoreSessionError> {
    let opened = session
        .open(frame)
        .map_err(|err| CoreSessionError::Crypto(format!("wire2 record rejected: {err}")))?;
    let mut response = None;
    for message in &opened.messages {
        match message.fields {
            Fields::Response { .. } if response.is_none() => {
                response = Some(uk::decode_response(message).map_err(|err| {
                    CoreSessionError::Serialization(format!("decode ApiResponse failed: {err}"))
                })?);
            }
            Fields::Error { .. } if response.is_none() => {
                let status = uk::decode_status(message).unwrap_or_default();
                response = Some(uk::response_from_status(0, &status));
            }
            _ => {}
        }
    }
    Ok((response, opened.outbound))
}

/// Noise XK handshake on a fresh socket. Server key, device Noise key and access token come from the AUTH_JSON
/// configuration (`Wire2Settings`; never the environment); the token travels in msg3. Returns the session once the
/// server's terminal SESSION is AUTHENTICATED.
async fn wire2_handshake(ws: &mut FfiWs, auth_json: &str) -> Result<SessionHandle, CoreSessionError> {
    let value: JsonValue = serde_json::from_str(auth_json)
        .map_err(|err| CoreSessionError::Config(format!("invalid AUTH_JSON: {err}")))?;
    let settings = Wire2Settings::from_auth_json(&value)?;
    let now_us = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as i64;
    let wire = settings.wire_client_config(now_us)?;
    let (config, auth) = wire.handshake_config(settings.device_static_key);
    let (mut endpoint, init) = ClientEndpoint::connect(config, auth)
        .map_err(|err| CoreSessionError::Crypto(format!("wire2 HS_INIT failed: {err}")))?;
    ws.send(WsMessage::Binary(init))
        .await
        .map_err(|err| CoreSessionError::Network(format!("websocket HS_INIT send failed: {err}")))?;
    loop {
        let frame = tokio::time::timeout(std::time::Duration::from_secs(15), ws.next())
            .await
            .map_err(|_| CoreSessionError::Network("timeout waiting for the wire2 handshake / SESSION".into()))?;
        match frame {
            Some(Ok(WsMessage::Binary(bytes))) => {
                let (event, out) = endpoint
                    .on_frame(&bytes)
                    .map_err(|err| CoreSessionError::Crypto(format!("wire2 handshake failed: {err}")))?;
                for f in out {
                    ws.send(WsMessage::Binary(f))
                        .await
                        .map_err(|err| CoreSessionError::Network(format!("websocket send failed: {err}")))?;
                }
                if let ClientEvent::Messages(messages) = event {
                    let terminal = messages
                        .iter()
                        .filter_map(im_protocol::wire2::auth::decode_session_state)
                        .find(|(state, _)| *state != im_protocol::wire2::control::session_state::RESUME_REJECTED);
                    if let Some((state, body)) = terminal {
                        if state != im_protocol::wire2::control::session_state::AUTHENTICATED {
                            let reason = body.reason.map(|r| r.safe_message).unwrap_or_else(|| "PENDING_AUTH".into());
                            return Err(CoreSessionError::Auth(format!("wire2 authentication rejected: {reason}")));
                        }
                        return endpoint
                            .session()
                            .ok_or_else(|| CoreSessionError::Crypto("wire2 handshake finished without a session".into()));
                    }
                }
            }
            Some(Ok(WsMessage::Text(_))) => {
                return Err(CoreSessionError::Network("WIRE_UNEXPECTED_FRAME: text frame on a wire2 channel".into()));
            }
            Some(Ok(_)) => {}
            Some(Err(error)) => {
                return Err(CoreSessionError::Network(format!("websocket handshake frame failed: {error}")));
            }
            None => return Err(CoreSessionError::Network("websocket closed during wire2 handshake".into())),
        }
    }
}

type FfiWs = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

fn text_auth_api_response_result(
    method: &str,
    response: ApiResponse,
) -> Result<Vec<u8>, CoreSessionError> {
    match response.result {
        Some(api_response::Result::Data(data)) if response.success => Ok(data),
        Some(api_response::Result::Error(error)) => Err(CoreSessionError::Api {
            code: error.code,
            message: error.message,
        }),
        Some(api_response::Result::Data(_)) => Err(CoreSessionError::Api {
            code: 500,
            message: format!("{method} returned data with success=false"),
        }),
        None => Err(CoreSessionError::Api {
            code: 500,
            message: format!("{method} failed without an API error payload"),
        }),
    }
}

/// Open a socket authenticated by the wire2 msg3 credential of `auth_json` (the retired JSON text auth is gone).
async fn text_auth_ws(
    url: &str,
    auth_json: String,
) -> Result<(FfiWs, SessionHandle), CoreSessionError> {
    let (mut ws, _) = connect_async(url)
        .await
        .map_err(|err| CoreSessionError::Network(format!("websocket connect failed: {err}")))?;
    let session = wire2_handshake(&mut ws, &auth_json).await?;
    Ok((ws, session))
}

pub(crate) struct TextAuthWsRpcTransport {
    pub(crate) url: String,
    pub(crate) auth_json: String,
    pub(crate) app_id: i64,
    pub(crate) pts_total_limit_override: Option<i32>,
}

#[async_trait::async_trait(?Send)]
impl SessionRpcTransport for TextAuthWsRpcTransport {
    async fn call(&self, method_id: i32, payload: Vec<u8>) -> Result<i64, CoreSessionError> {
        let request_id = now_secs();
        self.call_with_request_id(method_id, payload, request_id)
            .await?;
        Ok(request_id)
    }

    async fn call_with_response(
        &self,
        method_id: i32,
        payload: Vec<u8>,
    ) -> Result<Vec<u8>, CoreSessionError> {
        self.call_with_request_id(method_id, payload, now_secs())
            .await
    }
}

impl TextAuthWsRpcTransport {
    async fn call_with_request_id(
        &self,
        method_id: i32,
        payload: Vec<u8>,
        request_id: i64,
    ) -> Result<Vec<u8>, CoreSessionError> {
        let method = method_name(method_id);
        let (mut ws, session) = text_auth_ws(&self.url, self.auth_json.clone()).await?;
        let payload = maybe_apply_get_difference_pts_total_limit(
            method_id,
            payload,
            self.pts_total_limit_override,
        )?;
        let request = api_request(
            self.app_id,
            request_id,
            method,
            method_id_to_api_method(method_id)?,
            payload,
        );
        let wire_id = session.session.lock().next_request_id();
        let frames = session
            .seal_with(
                &uk::request_message(wire_id, &request, 20_000),
                uk::method_allows_compression(request.method_id),
            )
            .map_err(|err| CoreSessionError::Crypto(format!("wire2 seal failed: {err}")))?;
        for frame in frames {
            ws.send(WsMessage::Binary(frame))
                .await
                .map_err(|err| CoreSessionError::Network(format!("websocket send failed: {err}")))?;
        }

        let deadline = tokio::time::sleep(std::time::Duration::from_secs(20));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _ = &mut deadline => {
                    return Err(CoreSessionError::Network(format!("timeout waiting for {method} ApiResponse")));
                }
                frame = ws.next() => {
                    match frame {
                        Some(Ok(WsMessage::Binary(bytes))) => {
                            let (response, outbound) = open_api_response(&session, &bytes)?;
                            for frame in outbound {
                                ws.send(WsMessage::Binary(frame))
                                    .await
                                    .map_err(|err| CoreSessionError::Network(format!("websocket send failed: {err}")))?;
                            }
                            let Some(response) = response else {
                                continue;
                            };
                            return text_auth_api_response_result(method, response);
                        }
                        Some(Ok(WsMessage::Text(_))) => {
                            return Err(CoreSessionError::Network("WIRE_UNEXPECTED_FRAME: text frame on a wire2 channel".into()));
                        }
                        Some(Ok(WsMessage::Ping(bytes))) => ws
                            .send(WsMessage::Pong(bytes))
                            .await
                            .map_err(|err| CoreSessionError::Network(format!("websocket pong failed: {err}")))?,
                        Some(Ok(_)) => {}
                        Some(Err(error)) => {
                            return Err(CoreSessionError::Network(format!("websocket frame failed: {error}")));
                        }
                        None => {
                            return Err(CoreSessionError::Network(format!("websocket closed before {method} ApiResponse")));
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod text_auth_response_tests {
    use super::*;

    #[test]
    fn api_error_response_preserves_the_backend_status_code() {
        let response = ApiResponse {
            request_id: 1,
            method: "channels.reportSpam".to_string(),
            response_time: 1,
            success: false,
            app_id: 9,
            result: Some(api_response::Result::Error(
                im_protocol::protocol::ApiError {
                    code: 501,
                    message: "not implemented".to_string(),
                    details: String::new(),
                },
            )),
        };

        let error = text_auth_api_response_result("channels.reportSpam", response).unwrap_err();
        assert!(matches!(error, CoreSessionError::Api { code: 501, .. }));
    }

    #[test]
    fn init_connection_negative_method_id_is_supported_by_text_auth_transport() {
        let method_id = ApiMethodId::ApiInitconnection as i32;

        assert!(method_id < 0);
        assert_eq!(method_name(method_id), "initConnection");
        assert_eq!(
            method_id_to_api_method(method_id).expect("map initConnection method id") as i32,
            method_id
        );
    }
}

fn maybe_apply_get_difference_pts_total_limit(
    method_id: i32,
    payload: Vec<u8>,
    explicit_limit: Option<i32>,
) -> Result<Vec<u8>, CoreSessionError> {
    if method_id != ApiMethodId::ApiUpdatesGetdifference as i32 {
        return Ok(payload);
    }
    let limit = if let Some(limit) = explicit_limit {
        limit
    } else {
        let Ok(value) = std::env::var("MP_FFI_GET_DIFFERENCE_PTS_TOTAL_LIMIT") else {
            return Ok(payload);
        };
        value.parse::<i32>().map_err(|err| {
            CoreSessionError::InvalidInput(format!(
                "MP_FFI_GET_DIFFERENCE_PTS_TOTAL_LIMIT must be an integer: {err}"
            ))
        })?
    };
    if limit <= 0 {
        return Ok(payload);
    }
    let mut request = UpdatesGetDifferenceRequest::decode(payload.as_slice()).map_err(|err| {
        CoreSessionError::Serialization(format!(
            "decode UpdatesGetDifferenceRequest for FFI harness limit failed: {err}"
        ))
    })?;
    request.pts_total_limit = Some(limit);
    Ok(request.encode_to_vec())
}

pub(crate) fn parse_auth_json_token(
    access_token: &str,
) -> Result<Option<(&str, Option<i32>)>, crate::error::SdkError> {
    if let Some(auth_json) = access_token.strip_prefix(AUTH_JSON_TOKEN_PREFIX) {
        return Ok(Some((auth_json, None)));
    }

    let Some(rest) = access_token.strip_prefix(AUTH_JSON_PTS_TOTAL_LIMIT_TOKEN_PREFIX) else {
        return Ok(None);
    };
    let Some((limit, auth_json)) = rest.split_once(':') else {
        crate::error::set_last_error_detail(
            "AUTH_JSON_PTS_TOTAL_LIMIT token must use AUTH_JSON_PTS_TOTAL_LIMIT:<limit>:<json>"
                .to_string(),
        );
        return Err(crate::error::SdkError::InvalidInput);
    };
    let limit = limit.parse::<i32>().map_err(|err| {
        crate::error::set_last_error_detail(format!(
            "AUTH_JSON_PTS_TOTAL_LIMIT limit must be an integer: {err}"
        ));
        crate::error::SdkError::InvalidInput
    })?;
    if limit <= 0 {
        crate::error::set_last_error_detail(
            "AUTH_JSON_PTS_TOTAL_LIMIT limit must be positive".to_string(),
        );
        return Err(crate::error::SdkError::InvalidInput);
    }
    Ok(Some((auth_json, Some(limit))))
}

/// Storage layout for an FFI `storage_path` (a directory, D-SDK-FFI-01), or `None` when unset
/// or invalid. Invalid values are reported by [`prepare_ffi_storage_dir`] / core `initialize`.
pub(crate) fn ffi_storage_layout(
    storage_path: Option<&str>,
) -> Option<mp_sdk_core::storage_layout::StorageLayout> {
    mp_sdk_core::storage_layout::StorageLayout::parse(storage_path)
        .ok()
        .flatten()
}

/// Validates an FFI `storage_path` as a directory and creates it on native platforms.
///
/// A database file path fails with `ConfigurationError`; the last-error detail says
/// "storage_path must be a directory".
pub(crate) fn prepare_ffi_storage_dir(storage_path: Option<&str>) -> FfiResult<()> {
    let layout = mp_sdk_core::storage_layout::StorageLayout::parse(storage_path)
        .map_err(crate::error::SdkError::from)?;
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(layout) = layout.as_ref() {
        layout.prepare().map_err(crate::error::SdkError::from)?;
    }
    tracing::debug!(input = ?storage_path, output = ?layout, "prepare_ffi_storage_dir");
    Ok(())
}

/// Updates database location for an FFI `storage_path` directory `D`.
///
/// Native: `D/updates_storage.db` (`":memory:"` stays in memory). Wasm: `storage_path` is a
/// name prefix `P`, giving `P_updates`. Unset keeps the documented defaults
/// (`./updates_storage.db`, `mp_updates`).
#[cfg(not(target_arch = "wasm32"))]
fn ffi_updates_db_location(storage_path: Option<String>) -> String {
    ffi_storage_layout(storage_path.as_deref())
        .map(|layout| layout.updates_db_path())
        .unwrap_or_else(|| "./updates_storage.db".to_string())
}

/// Wasm variant of [`ffi_updates_db_location`]: `P_updates` for a name prefix `P`.
#[cfg(target_arch = "wasm32")]
fn ffi_updates_db_location(storage_path: Option<String>) -> String {
    storage_path
        .map(|path| path.trim().to_string())
        .filter(|path| !path.is_empty())
        .map(|prefix| mp_sdk_core::storage_layout::wasm_store_name(&prefix, "updates"))
        .unwrap_or_else(|| "mp_updates".to_string())
}

pub(crate) fn ffi_updates_storage_backend(
    preferred_storage_backend: Option<StorageBackendType>,
    storage_path: Option<String>,
) -> UpdatesStorageBackend {
    let backend = match preferred_storage_backend {
        Some(StorageBackendType::Memory) => UpdatesStorageBackend::Memory,
        Some(StorageBackendType::Sqlite) => {
            #[cfg(not(target_arch = "wasm32"))]
            {
                UpdatesStorageBackend::Rusqlite {
                    path: ffi_updates_db_location(storage_path.clone()),
                }
            }
            #[cfg(target_arch = "wasm32")]
            {
                UpdatesStorageBackend::SqliteWasm {
                    database_name: ffi_updates_db_location(storage_path.clone()),
                }
            }
        }
        Some(StorageBackendType::IndexedDb) => {
            #[cfg(target_arch = "wasm32")]
            {
                UpdatesStorageBackend::IndexedDb {
                    database_name: ffi_updates_db_location(storage_path.clone()),
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                UpdatesStorageBackend::Memory
            }
        }
        None => {
            #[cfg(not(target_arch = "wasm32"))]
            {
                UpdatesStorageBackend::Rusqlite {
                    path: ffi_updates_db_location(storage_path.clone()),
                }
            }
            #[cfg(target_arch = "wasm32")]
            {
                UpdatesStorageBackend::IndexedDb {
                    database_name: ffi_updates_db_location(storage_path.clone()),
                }
            }
        }
    };
    tracing::debug!(
        input = ?storage_path,
        output = ?backend,
        "ffi_updates_storage_backend resolved updates store"
    );
    backend
}

pub(crate) fn feed_compat_usage_stats_snapshot() -> (u64, u64, u64) {
    let send_calls = FEED_COMPAT_SEND_MEDIA_CALLS.load(Ordering::Relaxed);
    let forward_calls = FEED_COMPAT_FORWARD_CALLS.load(Ordering::Relaxed);
    (send_calls, forward_calls, send_calls + forward_calls)
}

fn normalize_report_mode(mode: Option<String>) -> Result<String, crate::error::SdkError> {
    let normalized = mode
        .unwrap_or_else(|| "delta".to_string())
        .trim()
        .to_lowercase();
    match normalized.as_str() {
        "absolute" | "delta" => Ok(normalized),
        _ => Err(crate::error::SdkError::InvalidInput),
    }
}

fn normalize_admin_base_url(url: String) -> Result<String, crate::error::SdkError> {
    let normalized = url.trim().trim_end_matches('/').to_string();
    if normalized.is_empty() {
        return Err(crate::error::SdkError::InvalidInput);
    }
    if !(normalized.starts_with("http://") || normalized.starts_with("https://")) {
        return Err(crate::error::SdkError::InvalidInput);
    }
    Ok(normalized)
}

fn admin_feed_compat_report_endpoint(base_url: &str) -> String {
    format!("{base_url}/api/v1/admin/metrics/feed-compat/report")
}

fn map_http_status_to_sdk_error(status: StatusCode) -> crate::error::SdkError {
    match status.as_u16() {
        400 => crate::error::SdkError::InvalidInput,
        401 => crate::error::SdkError::AuthenticationError,
        403 => crate::error::SdkError::PermissionDenied,
        404 => crate::error::SdkError::NotFound,
        409 => crate::error::SdkError::AlreadyExists,
        429 => crate::error::SdkError::RateLimitExceeded,
        500..=599 => crate::error::SdkError::ServiceUnavailable,
        _ => crate::error::SdkError::NetworkError,
    }
}

fn json_value_as_string(value: &JsonValue) -> Option<String> {
    match value {
        JsonValue::Null => None,
        JsonValue::Bool(inner) => Some(inner.to_string()),
        JsonValue::Number(inner) => Some(inner.to_string()),
        JsonValue::String(inner) => Some(inner.clone()),
        _ => Some(value.to_string()),
    }
}

pub(crate) async fn report_feed_compat_usage_to_admin_internal(
    admin_base_url: String,
    mode: Option<String>,
    auth_token: Option<String>,
    reset_local_after_report: bool,
) -> Result<HashMap<String, String>, crate::error::SdkError> {
    let mode = normalize_report_mode(mode)?;
    let base_url = normalize_admin_base_url(admin_base_url)?;
    let endpoint = admin_feed_compat_report_endpoint(&base_url);
    let (send_calls, forward_calls, total_calls) = feed_compat_usage_stats_snapshot();
    let auth_token = auth_token
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());

    let payload = serde_json::json!({
        "mode": mode,
        "feed_compat_send_calls": send_calls,
        "feed_compat_forward_calls": forward_calls
    });

    let client = reqwest::Client::new();
    let mut request = client.post(endpoint).json(&payload);
    if let Some(token) = auth_token {
        request = request.bearer_auth(token);
    }

    let response = request
        .send()
        .await
        .map_err(|_| crate::error::SdkError::NetworkError)?;
    let status = response.status();
    let body_text = response
        .text()
        .await
        .map_err(|_| crate::error::SdkError::NetworkError)?;

    if !status.is_success() {
        return Err(map_http_status_to_sdk_error(status));
    }

    let mut result = HashMap::new();
    result.insert("http_status".to_string(), status.as_u16().to_string());
    result.insert("reported_mode".to_string(), payload["mode"].to_string());
    result.insert("reported_send_calls".to_string(), send_calls.to_string());
    result.insert(
        "reported_forward_calls".to_string(),
        forward_calls.to_string(),
    );
    result.insert("reported_total_calls".to_string(), total_calls.to_string());

    if let Ok(parsed) = serde_json::from_str::<JsonValue>(&body_text) {
        let data = parsed.get("data").unwrap_or(&parsed);
        if let Some(performed) = data.get("performed").and_then(|value| value.as_bool()) {
            result.insert("performed".to_string(), performed.to_string());
            if reset_local_after_report && performed {
                FEED_COMPAT_SEND_MEDIA_CALLS.store(0, Ordering::Relaxed);
                FEED_COMPAT_FORWARD_CALLS.store(0, Ordering::Relaxed);
            }
        }
        if let Some(value) = data
            .get("feed_compat_send_calls")
            .and_then(json_value_as_string)
        {
            result.insert("backend_send_calls".to_string(), value);
        }
        if let Some(value) = data
            .get("feed_compat_forward_calls")
            .and_then(json_value_as_string)
        {
            result.insert("backend_forward_calls".to_string(), value);
        }
        if let Some(value) = data
            .get("feed_compat_total_calls")
            .and_then(json_value_as_string)
        {
            result.insert("backend_total_calls".to_string(), value);
        }
    }

    Ok(result)
}

/// Enhanced message structure for FFI
#[derive(Debug, Clone)]
pub struct Message {
    pub id: String,
    pub content: String,
    pub sender: String,
    pub recipient: String,
    pub timestamp: u64,
    pub message_type: Option<String>,
    pub metadata: Option<HashMap<String, String>>,
    pub is_encrypted: bool,
    pub reply_to_id: Option<String>,
    pub attachments: Option<Vec<String>>,
    pub expires_at: Option<u64>,
    pub is_read: bool,
    pub is_delivered: bool,
}

impl From<CoreMessage> for Message {
    fn from(msg: CoreMessage) -> Self {
        Self {
            id: msg.id.to_string(),
            content: msg.content,
            sender: msg.from_user.to_string(),
            recipient: msg.to_user.to_string(),
            timestamp: msg.timestamp.max(0) as u64,
            message_type: None,
            metadata: None,
            is_encrypted: false,
            reply_to_id: None,
            attachments: None,
            expires_at: None,
            is_read: false,
            is_delivered: true,
        }
    }
}

fn ffi_message_from_local_message(message: LocalMessage, current_user_id: i64) -> Message {
    let sender = if message.from_id > 0 {
        message.from_id
    } else if message.is_outgoing {
        current_user_id
    } else {
        message.peer_id
    };
    let recipient = if message.is_outgoing {
        message.peer_id
    } else {
        current_user_id
    };

    Message {
        id: message.message_id.to_string(),
        content: message.message_text.unwrap_or_default(),
        sender: sender.to_string(),
        recipient: recipient.to_string(),
        timestamp: if message.date <= 0 {
            0
        } else {
            message.date as u64
        },
        message_type: None,
        metadata: None,
        is_encrypted: message.is_e2e,
        reply_to_id: message.reply_to_msg_id.map(|value| value.to_string()),
        attachments: None,
        expires_at: None,
        is_read: false,
        is_delivered: !message.is_pending,
    }
}

impl From<Message> for CoreMessage {
    fn from(msg: Message) -> Self {
        Self {
            id: msg.id.parse::<i64>().unwrap_or_default(),
            content: msg.content,
            from_user: msg.sender.parse::<i64>().unwrap_or_default(),
            to_user: msg.recipient.parse::<i64>().unwrap_or_default(),
            timestamp: msg.timestamp as i64,
            message_type: msg
                .message_type
                .as_deref()
                .and_then(|value| value.parse::<i32>().ok())
                .unwrap_or_default(),
            is_read: msg.is_read,
        }
    }
}

const FFI_HISTORY_CURSOR_VERSION: &str = "v1";
const DEFAULT_MESSAGE_RETENTION_DAYS: u32 = 30;
const DEFAULT_MAX_MESSAGE_SIZE_BYTES: u32 = 1024 * 1024;
const DEFAULT_HISTORY_FETCH_LIMIT: usize = 1000;

#[derive(Debug, Clone, Default)]
struct MessageOverrideState {
    edited_content: Option<String>,
    deleted: bool,
    read: Option<bool>,
    reactions: HashSet<String>,
    metadata: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone)]
struct MessagingSettingsState {
    auto_reconnect: bool,
    message_retention_days: u32,
    max_message_size: u32,
}

impl Default for MessagingSettingsState {
    fn default() -> Self {
        Self {
            auto_reconnect: true,
            message_retention_days: DEFAULT_MESSAGE_RETENTION_DAYS,
            max_message_size: DEFAULT_MAX_MESSAGE_SIZE_BYTES,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct MessagingNetworkState {
    bytes_sent: u64,
    bytes_received: u64,
    requests_sent: u32,
    requests_received: u32,
    failed_requests: u32,
    total_response_time_ms: f64,
    response_samples: u32,
    last_activity_at: u64,
}

impl MessagingNetworkState {
    fn record(
        &mut self,
        bytes_sent: u64,
        bytes_received: u64,
        response_time_ms: f64,
        success: bool,
    ) {
        self.bytes_sent = self.bytes_sent.saturating_add(bytes_sent);
        self.bytes_received = self.bytes_received.saturating_add(bytes_received);
        self.requests_sent = self.requests_sent.saturating_add(1);
        if success {
            self.requests_received = self.requests_received.saturating_add(1);
        } else {
            self.failed_requests = self.failed_requests.saturating_add(1);
        }
        self.total_response_time_ms += response_time_ms.max(0.0);
        self.response_samples = self.response_samples.saturating_add(1);
        self.last_activity_at = now_millis();
    }

    fn snapshot(&self) -> NetworkStats {
        let average_response_time_ms = if self.response_samples == 0 {
            0.0
        } else {
            self.total_response_time_ms / self.response_samples as f64
        };

        NetworkStats {
            bytes_sent: self.bytes_sent,
            bytes_received: self.bytes_received,
            requests_sent: self.requests_sent,
            requests_received: self.requests_received,
            failed_requests: self.failed_requests,
            average_response_time_ms,
            last_activity_at: self.last_activity_at,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct MessagingLocalState {
    message_overrides: HashMap<String, MessageOverrideState>,
    local_messages: HashMap<String, Message>,
    conversation_participants: HashMap<String, HashSet<String>>,
    presence_by_user: HashMap<String, String>,
    typing_state: HashMap<String, bool>,
    settings: MessagingSettingsState,
    network: MessagingNetworkState,
    last_activity_at: u64,
}

#[derive(Debug, Clone, Default)]
pub struct HoleMetricsSnapshot {
    pub hole_open_total: u64,
    pub hole_hit_total: u64,
    pub hole_close_total: u64,
    pub history_fetch_total: u64,
}

impl From<mp_sdk_core::sdk_api::SdkHoleMetricsSnapshot> for HoleMetricsSnapshot {
    fn from(value: mp_sdk_core::sdk_api::SdkHoleMetricsSnapshot) -> Self {
        Self {
            hole_open_total: value.hole_open_total,
            hole_hit_total: value.hole_hit_total,
            hole_close_total: value.hole_close_total,
            history_fetch_total: value.history_fetch_total,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct E2eeMetricsSnapshot {
    pub e2ee_sync_batch_total: u64,
    pub e2ee_sync_rollback_total: u64,
    pub decrypt_failure_total: u64,
}

impl From<mp_sdk_core::sdk_api::SdkE2eeMetricsSnapshot> for E2eeMetricsSnapshot {
    fn from(value: mp_sdk_core::sdk_api::SdkE2eeMetricsSnapshot) -> Self {
        Self {
            e2ee_sync_batch_total: value.e2ee_sync_batch_total,
            e2ee_sync_rollback_total: value.e2ee_sync_rollback_total,
            decrypt_failure_total: value.decrypt_failure_total,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkDialogId {
    pub app_id: i64,
    pub peer_type: DialogPeerType,
    pub peer_id: i64,
    pub key: String,
}

impl From<mp_sdk_core::dialog_id::DialogId> for SdkDialogId {
    fn from(value: mp_sdk_core::dialog_id::DialogId) -> Self {
        let peer_type = match value.peer_type {
            mp_sdk_core::dialog_id::PeerType::User => DialogPeerType::User,
            mp_sdk_core::dialog_id::PeerType::Chat => DialogPeerType::Chat,
            mp_sdk_core::dialog_id::PeerType::Channel => DialogPeerType::Channel,
            mp_sdk_core::dialog_id::PeerType::SecretChat => DialogPeerType::SecretChat,
        };
        Self {
            app_id: value.app_id,
            peer_type,
            peer_id: value.peer_id,
            key: value.to_key(),
        }
    }
}

impl SdkDialogId {
    fn to_core(&self) -> FfiResult<mp_sdk_core::dialog_id::DialogId> {
        let expected_key = self.key.trim();
        if !expected_key.is_empty() {
            return expected_key
                .parse()
                .map_err(|_| crate::error::SdkError::InvalidInput);
        }
        let peer_type = match self.peer_type {
            DialogPeerType::User => mp_sdk_core::dialog_id::PeerType::User,
            DialogPeerType::Chat => mp_sdk_core::dialog_id::PeerType::Chat,
            DialogPeerType::Channel => mp_sdk_core::dialog_id::PeerType::Channel,
            DialogPeerType::SecretChat => mp_sdk_core::dialog_id::PeerType::SecretChat,
        };
        Ok(mp_sdk_core::dialog_id::DialogId::new(
            self.app_id,
            peer_type,
            self.peer_id,
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkDialogSummary {
    pub dialog_id: SdkDialogId,
    pub app_id: i64,
    pub peer_type: i32,
    pub peer_type_name: String,
    pub peer_id: i64,
    pub top_message: i64,
    pub read_inbox_max: i64,
    pub read_outbox_max: i64,
    pub unread_count: i32,
    pub unread_mentions: i32,
    pub unread_reactions: i32,
    pub pts: i32,
    pub folder_id: i32,
    pub ttl_period: Option<i32>,
    pub has_draft: bool,
    pub pinned_order: i32,
    pub is_pinned: bool,
    pub is_unread_mark: bool,
    pub notify_mute_until: Option<i64>,
    pub updated_at: i64,
}

impl From<mp_sdk_core::sdk_api::SdkDialogSummary> for SdkDialogSummary {
    fn from(value: mp_sdk_core::sdk_api::SdkDialogSummary) -> Self {
        let peer_type_name = value.dialog_id.peer_type.as_str().to_string();
        let dialog_id = SdkDialogId::from(value.dialog_id);
        Self {
            app_id: dialog_id.app_id,
            dialog_id,
            peer_type: value.peer_type,
            peer_type_name,
            peer_id: value.peer_id,
            top_message: value.top_message,
            read_inbox_max: value.read_inbox_max,
            read_outbox_max: value.read_outbox_max,
            unread_count: value.unread_count,
            unread_mentions: value.unread_mentions,
            unread_reactions: value.unread_reactions,
            pts: value.pts,
            folder_id: value.folder_id,
            ttl_period: value.ttl_period,
            has_draft: value.has_draft,
            pinned_order: value.pinned_order,
            is_pinned: value.is_pinned,
            is_unread_mark: value.is_unread_mark,
            notify_mute_until: value.notify_mute_until,
            updated_at: value.updated_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkDialogPage {
    pub dialogs: Vec<SdkDialogSummary>,
    pub folder_id: i32,
    pub limit: u32,
    pub offset: u32,
    pub next_offset: Option<u32>,
}

impl TryFrom<mp_sdk_core::sdk_api::SdkDialogPage> for SdkDialogPage {
    type Error = crate::error::SdkError;

    fn try_from(value: mp_sdk_core::sdk_api::SdkDialogPage) -> Result<Self, Self::Error> {
        Ok(Self {
            dialogs: value
                .dialogs
                .into_iter()
                .map(SdkDialogSummary::from)
                .collect(),
            folder_id: value.folder_id,
            limit: u32::try_from(value.limit).map_err(|_| crate::error::SdkError::InvalidInput)?,
            offset: u32::try_from(value.offset)
                .map_err(|_| crate::error::SdkError::InvalidInput)?,
            next_offset: value
                .next_offset
                .map(u32::try_from)
                .transpose()
                .map_err(|_| crate::error::SdkError::InvalidInput)?,
        })
    }
}

fn now_millis() -> u64 {
    chrono::Utc::now().timestamp_millis() as u64
}

fn decode_history_cursor_offset(cursor: Option<&str>) -> FfiResult<usize> {
    let Some(raw_cursor) = cursor else {
        return Ok(0);
    };

    let trimmed = raw_cursor.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }

    let mut parts = trimmed.split(':');
    let version = parts.next().unwrap_or_default();
    let offset_raw = parts.next().unwrap_or_default();
    if parts.next().is_some() || version != FFI_HISTORY_CURSOR_VERSION || offset_raw.is_empty() {
        return Err(crate::error::SdkError::InvalidInput);
    }

    offset_raw
        .parse::<usize>()
        .map_err(|_| crate::error::SdkError::InvalidInput)
}

pub(crate) fn parse_user_id(raw_user_id: &str) -> Option<i64> {
    raw_user_id
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|value| *value > 0)
}

pub(crate) fn resolve_protocol_ws_url(raw_url: &str) -> FfiResult<String> {
    let normalized = raw_url.trim().trim_end_matches('/').to_string();
    if normalized.is_empty() {
        return Err(crate::error::SdkError::InvalidInput);
    }
    if normalized.starts_with("ws://") || normalized.starts_with("wss://") {
        return Ok(normalized);
    }
    if let Some(rest) = normalized.strip_prefix("http://") {
        return Ok(format!("ws://{}", rest));
    }
    if let Some(rest) = normalized.strip_prefix("https://") {
        return Ok(format!("wss://{}", rest));
    }
    Err(crate::error::SdkError::InvalidInput)
}

fn sanitize_conversation_id(conversation_id: &str) -> Option<String> {
    let normalized = conversation_id.trim().to_string();
    (!normalized.is_empty()).then_some(normalized)
}

fn canonical_conversation_pair(lhs: &str, rhs: &str) -> String {
    let left = lhs.trim().to_string();
    let right = rhs.trim().to_string();
    if left <= right {
        format!("dm:{}:{}", left, right)
    } else {
        format!("dm:{}:{}", right, left)
    }
}

fn derive_conversation_id(message: &Message) -> String {
    canonical_conversation_pair(&message.sender, &message.recipient)
}

fn message_matches_conversation(message: &Message, conversation_id: &str) -> bool {
    if conversation_id.is_empty() {
        return true;
    }

    if conversation_id == message.sender || conversation_id == message.recipient {
        return true;
    }

    derive_conversation_id(message) == conversation_id
}

fn apply_override(message: &Message, state: &MessagingLocalState) -> Option<Message> {
    let Some(override_state) = state.message_overrides.get(&message.id) else {
        return Some(message.clone());
    };

    if override_state.deleted {
        return None;
    }

    let mut updated = message.clone();
    if let Some(content) = &override_state.edited_content {
        updated.content = content.clone();
    }
    if let Some(read) = override_state.read {
        updated.is_read = read;
    }
    if let Some(metadata) = &override_state.metadata {
        updated.metadata = Some(metadata.clone());
    }
    Some(updated)
}

fn merge_messages(
    mut messages: Vec<Message>,
    state: &MessagingLocalState,
    conversation_id: Option<&str>,
    limit: Option<usize>,
) -> Vec<Message> {
    for message in state.local_messages.values() {
        if messages.iter().any(|existing| existing.id == message.id) {
            continue;
        }
        messages.push(message.clone());
    }

    let mut merged: Vec<Message> = messages
        .into_iter()
        .filter_map(|message| apply_override(&message, state))
        .collect();

    if let Some(target_conversation_id) = conversation_id.and_then(sanitize_conversation_id) {
        merged.retain(|message| message_matches_conversation(message, &target_conversation_id));
    }

    merged.sort_by(|lhs, rhs| {
        rhs.timestamp
            .cmp(&lhs.timestamp)
            .then_with(|| rhs.id.cmp(&lhs.id))
    });

    if let Some(max_items) = limit {
        merged.truncate(max_items);
    }

    merged
}

fn message_to_json_value(message: &Message) -> JsonValue {
    serde_json::json!({
        "id": message.id,
        "content": message.content,
        "sender": message.sender,
        "recipient": message.recipient,
        "timestamp": message.timestamp,
        "message_type": message.message_type,
        "metadata": message.metadata,
        "is_encrypted": message.is_encrypted,
        "reply_to_id": message.reply_to_id,
        "attachments": message.attachments,
        "expires_at": message.expires_at,
        "is_read": message.is_read,
        "is_delivered": message.is_delivered,
    })
}

fn message_from_json_value(value: &JsonValue) -> Option<Message> {
    let object = value.as_object()?;
    let id = object.get("id")?.as_str()?.to_string();
    let content = object
        .get("content")
        .and_then(|inner| inner.as_str())
        .unwrap_or_default()
        .to_string();
    let sender = object
        .get("sender")
        .and_then(|inner| inner.as_str())
        .unwrap_or_default()
        .to_string();
    let recipient = object
        .get("recipient")
        .and_then(|inner| inner.as_str())
        .unwrap_or_default()
        .to_string();
    let timestamp = object
        .get("timestamp")
        .and_then(|inner| inner.as_u64())
        .unwrap_or_else(now_millis);
    let message_type = object
        .get("message_type")
        .and_then(|inner| inner.as_str())
        .map(str::to_string);
    let metadata = object.get("metadata").and_then(|inner| {
        let map = inner.as_object()?;
        let mut metadata = HashMap::new();
        for (key, value) in map {
            if let Some(as_text) = json_value_as_string(value) {
                metadata.insert(key.clone(), as_text);
            }
        }
        Some(metadata)
    });
    let reply_to_id = object
        .get("reply_to_id")
        .and_then(|inner| inner.as_str())
        .map(str::to_string);
    let attachments = object.get("attachments").and_then(|inner| {
        let values = inner.as_array()?;
        Some(
            values
                .iter()
                .filter_map(|entry| entry.as_str().map(str::to_string))
                .collect::<Vec<_>>(),
        )
    });
    let expires_at = object.get("expires_at").and_then(|inner| inner.as_u64());
    let is_encrypted = object
        .get("is_encrypted")
        .and_then(|inner| inner.as_bool())
        .unwrap_or(false);
    let is_read = object
        .get("is_read")
        .and_then(|inner| inner.as_bool())
        .unwrap_or(false);
    let is_delivered = object
        .get("is_delivered")
        .and_then(|inner| inner.as_bool())
        .unwrap_or(true);

    Some(Message {
        id,
        content,
        sender,
        recipient,
        timestamp,
        message_type,
        metadata,
        is_encrypted,
        reply_to_id,
        attachments,
        expires_at,
        is_read,
        is_delivered,
    })
}

async fn cache_messages_in_state(
    local_state: &Arc<tokio::sync::RwLock<MessagingLocalState>>,
    messages: &[Message],
) {
    if messages.is_empty() {
        return;
    }
    let mut state = local_state.write().await;
    for message in messages {
        state
            .local_messages
            .insert(message.id.clone(), message.clone());
    }
    state.last_activity_at = now_millis();
}

async fn record_network_state(
    local_state: &Arc<tokio::sync::RwLock<MessagingLocalState>>,
    bytes_sent: u64,
    bytes_received: u64,
    started_at: Instant,
    success: bool,
) {
    let elapsed_ms = started_at.elapsed().as_secs_f64() * 1000.0;
    let mut state = local_state.write().await;
    state
        .network
        .record(bytes_sent, bytes_received, elapsed_ms, success);
    state.last_activity_at = now_millis();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Connected,
    Disconnected,
    Connecting,
    Reconnecting,
    Error,
}

impl From<CoreConnectionState> for ConnectionState {
    fn from(state: CoreConnectionState) -> Self {
        match state {
            CoreConnectionState::Connected => ConnectionState::Connected,
            CoreConnectionState::Disconnected => ConnectionState::Disconnected,
            CoreConnectionState::Connecting => ConnectionState::Connecting,
            CoreConnectionState::Reconnecting => ConnectionState::Reconnecting,
            CoreConnectionState::Authenticated => ConnectionState::Connected,
            CoreConnectionState::Failed(_) => ConnectionState::Error,
        }
    }
}

impl From<ConnectionState> for CoreConnectionState {
    fn from(state: ConnectionState) -> Self {
        match state {
            ConnectionState::Connected => CoreConnectionState::Connected,
            ConnectionState::Disconnected => CoreConnectionState::Disconnected,
            ConnectionState::Connecting => CoreConnectionState::Connecting,
            ConnectionState::Reconnecting => CoreConnectionState::Reconnecting,
            ConnectionState::Error => CoreConnectionState::Failed("ffi-error".to_string()),
        }
    }
}

/// Enhanced message listener trait for FFI
pub trait MessageListener: Send + Sync {
    fn on_message(&self, message: Message);
    fn on_message_updated(&self, message: Message);
    fn on_message_deleted(&self, message_id: String);
    fn on_typing_indicator(&self, user_id: String, is_typing: bool);
    fn on_message_read_receipt(&self, message_id: String, user_id: String, read_at: u64);
    fn on_message_delivery_receipt(&self, message_id: String, delivered_at: u64);
}

/// Enhanced connection state listener trait for FFI
pub trait ConnectionStateListener: Send + Sync {
    fn on_state_change(&self, state: ConnectionState);
    fn on_connection_error(&self, error_message: String);
    fn on_reconnect_attempt(&self, attempt_number: u32, max_attempts: u32);
    fn on_network_quality_changed(&self, quality_score: f64);
}

fn map_channel_session_error(error: CoreSessionError) -> crate::error::SdkError {
    let detail = error.to_string();
    eprintln!("[mp-sdk-ffi] channel session error: {detail}");
    crate::error::set_last_error_detail(detail);
    match error {
        CoreSessionError::InvalidInput(_)
        | CoreSessionError::Validation(_)
        | CoreSessionError::Config(_)
        | CoreSessionError::Parse(_)
        | CoreSessionError::Serialization(_)
        | CoreSessionError::SerializationError(_) => crate::error::SdkError::InvalidInput,
        CoreSessionError::Network(_)
        | CoreSessionError::ConnectionError(_)
        | CoreSessionError::NotConnected(_) => crate::error::SdkError::NetworkError,
        CoreSessionError::Auth(_) => crate::error::SdkError::AuthenticationError,
        CoreSessionError::FileOperationError(_) | CoreSessionError::Io(_) => {
            crate::error::SdkError::FileOperationError
        }
        CoreSessionError::OperationCancelled => crate::error::SdkError::OperationCancelled,
        CoreSessionError::StorageError(_) => crate::error::SdkError::StorageError,
        CoreSessionError::DatabaseError(_) => crate::error::SdkError::DatabaseError,
        CoreSessionError::RpcTimeout => crate::error::SdkError::Timeout,
        CoreSessionError::MigrationError { .. } => crate::error::SdkError::DatabaseError,
        CoreSessionError::TenantIsolationViolation => crate::error::SdkError::AuthenticationError,
        CoreSessionError::FeatureNotAvailable(_) => crate::error::SdkError::FeatureNotSupported,
        CoreSessionError::QuotaExceeded { .. } => crate::error::SdkError::QuotaExceeded,
        CoreSessionError::InternalError(_) => crate::error::SdkError::Internal,
        CoreSessionError::Api { code: 501, .. } => crate::error::SdkError::ApiError501,
        CoreSessionError::Api { .. } => crate::error::SdkError::ApiError,
        CoreSessionError::Crypto(_)
        | CoreSessionError::MessageError(_)
        | CoreSessionError::Unknown(_) => crate::error::SdkError::Unknown,
    }
}

fn ffi_peer_to_core_saved_dialog_peer(peer: FfiPeerId) -> FfiResult<CorePeerId> {
    match peer.peer_type {
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            Ok(CorePeerId {
                peer_type: CorePeerType::Chat,
                id: peer.id,
                access_hash: 0,
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            Ok(CorePeerId {
                peer_type: CorePeerType::Channel,
                id: peer.id,
                access_hash: peer.access_hash,
            })
        }
    }
}

fn ffi_peer_to_core_dialog_filter_peer(peer: FfiPeerId) -> FfiResult<CorePeerId> {
    match peer.peer_type {
        FfiPeerType::User => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            Ok(CorePeerId {
                peer_type: CorePeerType::User,
                id: peer.id,
                access_hash: peer.access_hash,
            })
        }
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            Ok(CorePeerId {
                peer_type: CorePeerType::Chat,
                id: peer.id,
                access_hash: 0,
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            Ok(CorePeerId {
                peer_type: CorePeerType::Channel,
                id: peer.id,
                access_hash: peer.access_hash,
            })
        }
    }
}

fn send_feed_media_impl(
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
) -> FfiResult<String> {
    if channel_id <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    if channel_access_hash == 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    if feed_id.trim().is_empty() {
        return Err(crate::error::SdkError::InvalidInput);
    }
    if source_channel_id.is_some() ^ source_message_id.is_some() {
        return Err(crate::error::SdkError::InvalidInput);
    }
    if source_channel_id.is_some_and(|value| value <= 0) {
        return Err(crate::error::SdkError::InvalidInput);
    }
    if source_message_id.is_some_and(|value| value <= 0) {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let feed_content_kind = FeedContentKindValue::try_from(content_kind)
        .map_err(|_| crate::error::SdkError::InvalidInput)?;
    let session = ChannelSession::new(
        channel_id,
        0,
        channel_access_hash,
        format!("channel-{}", channel_id),
        false,
    );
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

    RUNTIME.block_on(async move {
        session
            .send_feed_media(options)
            .await
            .map(|request_id| request_id.to_string())
            .map_err(map_channel_session_error)
    })
}

pub(crate) fn send_feed_media_for_dart_c_abi(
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
) -> FfiResult<String> {
    send_feed_media_impl(
        channel_id,
        channel_access_hash,
        feed_id,
        content_kind,
        title,
        summary,
        caption,
        payload,
        source_channel_id,
        source_message_id,
    )
}

fn forward_messages_from_channel_impl(
    from_channel_id: i64,
    from_access_hash: i64,
    to_channel_id: i64,
    to_access_hash: i64,
    message_ids: Vec<i64>,
) -> FfiResult<String> {
    if from_channel_id <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    if from_access_hash == 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    if to_channel_id <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    if to_access_hash == 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    if message_ids.is_empty() {
        return Err(crate::error::SdkError::InvalidInput);
    }
    if message_ids.iter().any(|value| *value <= 0) {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = ChannelSession::new(
        to_channel_id,
        0,
        to_access_hash,
        format!("channel-{}", to_channel_id),
        false,
    );
    let options = ChannelForwardMessagesOptions {
        from_channel_id,
        from_access_hash,
        message_ids,
    };

    RUNTIME.block_on(async move {
        session
            .forward_messages_from_channel(options)
            .await
            .map(|request_id| request_id.to_string())
            .map_err(map_channel_session_error)
    })
}

fn send_message_to_peer_impl(peer: FfiPeerId, content: String) -> FfiResult<String> {
    if content.trim().is_empty() {
        return Err(crate::error::SdkError::InvalidInput);
    }
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .send_message(&content)
                    .await
                    .map(|request_id| request_id.to_string())
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .send_message(&content)
                    .await
                    .map(|request_id| request_id.to_string())
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn edit_peer_message_impl(peer: FfiPeerId, message_id: i64, new_content: String) -> FfiResult<()> {
    if message_id <= 0 || new_content.trim().is_empty() {
        return Err(crate::error::SdkError::InvalidInput);
    }
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .edit_message(message_id, &new_content)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .edit_message(message_id, &new_content)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn delete_peer_messages_impl(
    peer: FfiPeerId,
    message_ids: Vec<i64>,
    revoke: bool,
) -> FfiResult<()> {
    if message_ids.is_empty() || message_ids.iter().any(|value| *value <= 0) {
        return Err(crate::error::SdkError::InvalidInput);
    }
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .delete_messages(&message_ids, revoke)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .delete_messages(&message_ids)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn read_peer_history_impl(peer: FfiPeerId, max_id: i64) -> FfiResult<()> {
    if max_id <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .read_history(max_id)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .read_history(max_id)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn read_peer_message_contents_impl(peer: FfiPeerId, message_ids: Vec<i64>) -> FfiResult<()> {
    if message_ids.is_empty() || message_ids.iter().any(|value| *value <= 0) {
        return Err(crate::error::SdkError::InvalidInput);
    }
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .read_message_contents(&message_ids)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .read_message_contents(&message_ids)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn received_peer_messages_impl(peer: FfiPeerId, max_id: i64) -> FfiResult<()> {
    if max_id <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .received_messages(max_id)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .received_messages(max_id)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn set_peer_typing_impl(peer: FfiPeerId, is_typing: bool) -> FfiResult<()> {
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .set_typing(is_typing)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .set_typing(is_typing)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn get_peer_message_views_impl(
    peer: FfiPeerId,
    message_ids: Vec<i64>,
    increment: bool,
) -> FfiResult<Vec<i32>> {
    if message_ids.is_empty() || message_ids.iter().any(|value| *value <= 0) {
        return Err(crate::error::SdkError::InvalidInput);
    }
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_message_views(&message_ids, increment)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_message_views(&message_ids, increment)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn get_peer_message_views_summary_impl(
    peer: FfiPeerId,
    message_ids: Vec<i64>,
    increment: bool,
) -> FfiResult<String> {
    if message_ids.is_empty() || message_ids.iter().any(|value| *value <= 0) {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let summaries = match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_message_views_summary(&message_ids, increment)
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_message_views_summary(&message_ids, increment)
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::User => return Err(crate::error::SdkError::FeatureNotSupported),
    };
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_peer_replies_count_impl(
    peer: FfiPeerId,
    msg_id: i64,
    limit: i32,
    offset_id: i32,
) -> FfiResult<i32> {
    if msg_id <= 0 || limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_replies_count(msg_id, limit, offset_id)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_replies_count(msg_id, limit, offset_id)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn get_peer_replies_summary_impl(
    peer: FfiPeerId,
    msg_id: i64,
    limit: i32,
    offset_id: i32,
) -> FfiResult<String> {
    if msg_id <= 0 || limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let summaries = match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_replies_summary(msg_id, limit, offset_id)
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_replies_summary(msg_id, limit, offset_id)
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::User => return Err(crate::error::SdkError::FeatureNotSupported),
    };
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_peer_discussion_unread_count_impl(peer: FfiPeerId, msg_id: i64) -> FfiResult<i32> {
    if msg_id <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_discussion_unread_count(msg_id)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_discussion_unread_count(msg_id)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn get_peer_discussion_summary_impl(peer: FfiPeerId, msg_id: i64) -> FfiResult<String> {
    if msg_id <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let summary = match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_discussion_summary(msg_id)
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_discussion_summary(msg_id)
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::User => return Err(crate::error::SdkError::FeatureNotSupported),
    };
    serde_json::to_string(&summary).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_peer_unread_mentions_count_impl(
    peer: FfiPeerId,
    limit: i32,
    offset_id: i32,
    top_msg_id: Option<i32>,
) -> FfiResult<i32> {
    if limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_unread_mentions_count(limit, offset_id, top_msg_id)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_unread_mentions_count(limit, offset_id, top_msg_id)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn get_peer_unread_mentions_summary_impl(
    peer: FfiPeerId,
    limit: i32,
    offset_id: i32,
    top_msg_id: Option<i32>,
) -> FfiResult<String> {
    if limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let summaries = match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_unread_mentions_summary(limit, offset_id, top_msg_id)
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_unread_mentions_summary(limit, offset_id, top_msg_id)
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::User => return Err(crate::error::SdkError::FeatureNotSupported),
    };
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_peer_recent_locations_count_impl(peer: FfiPeerId, limit: i32, hash: i64) -> FfiResult<i32> {
    if limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_recent_locations_count(limit, hash)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_recent_locations_count(limit, hash)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn get_peer_recent_locations_summary_impl(
    peer: FfiPeerId,
    limit: i32,
    hash: i64,
) -> FfiResult<String> {
    if limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let summaries = match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_recent_locations_summary(limit, hash)
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_recent_locations_summary(limit, hash)
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::User => return Err(crate::error::SdkError::FeatureNotSupported),
    };
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_peer_settings_related_count_impl(peer: FfiPeerId) -> FfiResult<i32> {
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_peer_settings_related_count()
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_peer_settings_related_count()
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn get_peer_settings_summary_impl(peer: FfiPeerId) -> FfiResult<String> {
    let summary = match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_peer_settings_summary()
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_peer_settings_summary()
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::User => return Err(crate::error::SdkError::FeatureNotSupported),
    };
    serde_json::to_string(&summary).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_peer_dialogs_count_impl(peer: FfiPeerId) -> FfiResult<i32> {
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_peer_dialogs_count()
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_peer_dialogs_count()
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn get_peer_dialogs_summary_impl(peer: FfiPeerId) -> FfiResult<String> {
    let summaries = match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_peer_dialogs_summary()
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_peer_dialogs_summary()
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::User => return Err(crate::error::SdkError::FeatureNotSupported),
    };
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_dialog_filters_count_impl() -> FfiResult<i32> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_dialog_filters_count()
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_suggested_dialog_filters_count_impl() -> FfiResult<i32> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_suggested_dialog_filters_count()
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_dialog_filters_summary_impl() -> FfiResult<String> {
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_dialog_filters_summary()
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_suggested_dialog_filters_summary_impl() -> FfiResult<String> {
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_suggested_dialog_filters_summary()
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn remove_dialog_filter_impl(id: i32) -> FfiResult<bool> {
    if id <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_delete_dialog_filter(id)
            .await
            .map_err(map_channel_session_error)
    })
}

fn update_dialog_filters_order_impl(order: Vec<i32>) -> FfiResult<bool> {
    if order.is_empty() || order.iter().any(|id| *id <= 0) {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_update_dialog_filters_order_apply(order)
            .await
            .map_err(map_channel_session_error)
    })
}

fn toggle_dialog_filter_tags_impl(enabled: bool) -> FfiResult<bool> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_toggle_dialog_filter_tags_enabled(enabled)
            .await
            .map_err(map_channel_session_error)
    })
}

#[allow(clippy::too_many_arguments)]
fn upsert_dialog_filter_basic_impl(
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
) -> FfiResult<bool> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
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
            .map_err(map_channel_session_error)
    })
}

#[allow(clippy::too_many_arguments)]
fn upsert_dialog_filter_with_peers_impl(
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
    pinned_peers: Vec<FfiPeerId>,
    include_peers: Vec<FfiPeerId>,
    exclude_peers: Vec<FfiPeerId>,
) -> FfiResult<bool> {
    let mut core_pinned = Vec::with_capacity(pinned_peers.len());
    for peer in pinned_peers {
        core_pinned.push(ffi_peer_to_core_dialog_filter_peer(peer)?);
    }
    let mut core_include = Vec::with_capacity(include_peers.len());
    for peer in include_peers {
        core_include.push(ffi_peer_to_core_dialog_filter_peer(peer)?);
    }
    let mut core_exclude = Vec::with_capacity(exclude_peers.len());
    for peer in exclude_peers {
        core_exclude.push(ffi_peer_to_core_dialog_filter_peer(peer)?);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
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
            .map_err(map_channel_session_error)
    })
}

#[allow(clippy::too_many_arguments)]
fn upsert_dialog_filter_chatlist_impl(
    id: i32,
    title: String,
    emoticon: Option<String>,
    title_noanimate: bool,
    color: Option<i32>,
    has_my_invites: bool,
    pinned_peers: Vec<FfiPeerId>,
    include_peers: Vec<FfiPeerId>,
) -> FfiResult<bool> {
    let mut core_pinned = Vec::with_capacity(pinned_peers.len());
    for peer in pinned_peers {
        core_pinned.push(ffi_peer_to_core_dialog_filter_peer(peer)?);
    }
    let mut core_include = Vec::with_capacity(include_peers.len());
    for peer in include_peers {
        core_include.push(ffi_peer_to_core_dialog_filter_peer(peer)?);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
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
            .map_err(map_channel_session_error)
    })
}

fn get_peer_dialog_unread_marks_count_impl(peer: FfiPeerId) -> FfiResult<i32> {
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_dialog_unread_marks_count()
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_dialog_unread_marks_count()
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn get_dialog_unread_marks_count_impl() -> FfiResult<i32> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_dialog_unread_marks_count(None)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_dialog_unread_marks_summary_impl() -> FfiResult<String> {
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_dialog_unread_marks_summary(None)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_peer_dialog_unread_marks_summary_impl(peer: FfiPeerId) -> FfiResult<String> {
    let summaries = match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_dialog_unread_marks_summary()
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_dialog_unread_marks_summary()
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::User => return Err(crate::error::SdkError::FeatureNotSupported),
    };
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn mark_peer_dialog_unread_impl(peer: FfiPeerId, unread: bool) -> FfiResult<bool> {
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .mark_dialog_unread(unread)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .mark_dialog_unread(unread)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn get_chat_list_summary_impl(
    page: i32,
    page_size: i32,
    query: Option<String>,
) -> FfiResult<String> {
    if page <= 0 || page_size <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    if query
        .as_deref()
        .is_some_and(|value| value.trim().is_empty())
    {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    let summary = RUNTIME.block_on(async move {
        session
            .chat_get_list_summary(page, page_size, query)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summary).map_err(|_| crate::error::SdkError::SerializationError)
}

fn delete_chat_impl(chat_id: i64, hard_delete: Option<bool>) -> FfiResult<bool> {
    if chat_id <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .chat_delete_by_id(chat_id, hard_delete)
            .await
            .map_err(map_channel_session_error)
    })
}

fn update_chat_settings_impl(
    chat_id: i64,
    title: Option<String>,
    description: Option<String>,
    mute: Option<bool>,
    pinned: Option<bool>,
    archived: Option<bool>,
) -> FfiResult<bool> {
    if chat_id <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    if title
        .as_deref()
        .is_some_and(|value| value.trim().is_empty())
        || description
            .as_deref()
            .is_some_and(|value| value.trim().is_empty())
    {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .chat_update_settings_simple(chat_id, title, description, mute, pinned, archived)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_peer_saved_dialogs_count_impl(peer: FfiPeerId, limit: i32, hash: i64) -> FfiResult<i32> {
    if limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_saved_dialogs_count(limit, hash)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_saved_dialogs_count(limit, hash)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn get_peer_saved_dialogs_by_id_count_impl(peer: FfiPeerId) -> FfiResult<i32> {
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_saved_dialogs_by_id_count()
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_saved_dialogs_by_id_count()
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn get_peer_saved_dialogs_by_id_summary_impl(peer: FfiPeerId) -> FfiResult<String> {
    let summaries = match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_saved_dialogs_by_id_summary()
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_saved_dialogs_by_id_summary()
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::User => return Err(crate::error::SdkError::FeatureNotSupported),
    };
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_peer_saved_dialogs_summary_impl(
    peer: FfiPeerId,
    limit: i32,
    hash: i64,
) -> FfiResult<String> {
    if limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let summaries = match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .get_saved_dialogs_summary(limit, hash)
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .get_saved_dialogs_summary(limit, hash)
                    .await
                    .map_err(map_channel_session_error)
            })?
        }
        FfiPeerType::User => return Err(crate::error::SdkError::FeatureNotSupported),
    };
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_saved_dialogs_summary_impl(limit: i32, hash: i64) -> FfiResult<String> {
    if limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_saved_dialogs_summary(limit, hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_saved_dialogs_count_impl(limit: i32, hash: i64) -> FfiResult<i32> {
    if limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_saved_dialogs_count(limit, hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_pinned_saved_dialogs_count_impl() -> FfiResult<i32> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_pinned_saved_dialogs_count()
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_pinned_saved_dialogs_summary_impl() -> FfiResult<String> {
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_pinned_saved_dialogs_summary()
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn toggle_peer_saved_dialog_pin_impl(peer: FfiPeerId, pinned: bool) -> FfiResult<bool> {
    let core_peer = ffi_peer_to_core_saved_dialog_peer(peer)?;
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_toggle_saved_dialog_pin_for_peer_id(core_peer, pinned)
            .await
            .map_err(map_channel_session_error)
    })
}

fn reorder_pinned_saved_dialogs_impl(order: Vec<FfiPeerId>, force: bool) -> FfiResult<bool> {
    let mut core_order = Vec::with_capacity(order.len());
    for peer in order {
        core_order.push(ffi_peer_to_core_saved_dialog_peer(peer)?);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_reorder_pinned_saved_dialogs_for_peer_ids(core_order, force)
            .await
            .map_err(map_channel_session_error)
    })
}

fn search_sticker_sets_count_impl(
    query: String,
    exclude_featured: bool,
    hash: i64,
) -> FfiResult<i32> {
    let q = query.trim().to_string();
    if q.chars().count() > 256 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_search_sticker_sets_count(q, exclude_featured, hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn search_sticker_sets_summary_impl(
    query: String,
    exclude_featured: bool,
    hash: i64,
) -> FfiResult<String> {
    let q = query.trim().to_string();
    if q.chars().count() > 256 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let account = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        account
            .messages_search_sticker_sets_summary(q, exclude_featured, hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn clear_recent_stickers_impl(attached: bool) -> FfiResult<bool> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_clear_recent_stickers_by_attached(attached)
            .await
            .map_err(map_channel_session_error)
    })
}

fn clear_recent_reactions_impl() -> FfiResult<bool> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_clear_recent_reactions_now()
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_recent_stickers_count_impl(attached: bool, hash: i64) -> FfiResult<i32> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_recent_stickers_count(attached, hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_recent_stickers_summary_impl(attached: bool, hash: i64) -> FfiResult<String> {
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_recent_stickers_summary(attached, hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_all_stickers_count_impl(hash: i64) -> FfiResult<i32> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_all_stickers_count(hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_all_stickers_summary_impl(hash: i64) -> FfiResult<String> {
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_all_stickers_summary(hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_sticker_set_documents_count_impl(short_name: String, hash: i32) -> FfiResult<i32> {
    let normalized = short_name.trim().to_string();
    if normalized.is_empty() || normalized.chars().count() > 256 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_sticker_set_documents_count_by_short_name(normalized, hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_sticker_set_documents_summary_impl(short_name: String, hash: i32) -> FfiResult<String> {
    let normalized = short_name.trim().to_string();
    if normalized.is_empty() || normalized.chars().count() > 256 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_sticker_set_documents_summary_by_short_name(normalized, hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_saved_gifs_count_impl(hash: i64) -> FfiResult<i32> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_saved_gifs_count(hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_saved_gifs_summary_impl(hash: i64) -> FfiResult<String> {
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_saved_gifs_summary(hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_faved_stickers_count_impl(hash: i64) -> FfiResult<i32> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_faved_stickers_count(hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_faved_stickers_summary_impl(hash: i64) -> FfiResult<String> {
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_faved_stickers_summary(hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn save_recent_sticker_impl(
    attached: bool,
    document_id: i64,
    document_access_hash: i64,
    unsave: bool,
) -> FfiResult<bool> {
    if document_id <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_save_recent_sticker_by_document(
                attached,
                document_id,
                document_access_hash,
                unsave,
            )
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_attached_stickers_count_impl(document_id: i64, document_access_hash: i64) -> FfiResult<i32> {
    if document_id <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_attached_stickers_count_by_document(document_id, document_access_hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_attached_stickers_summary_impl(
    document_id: i64,
    document_access_hash: i64,
) -> FfiResult<String> {
    if document_id <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_attached_stickers_summary_by_document(document_id, document_access_hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_featured_stickers_count_impl(hash: i64) -> FfiResult<i32> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_featured_stickers_count(hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_featured_stickers_summary_impl(hash: i64) -> FfiResult<String> {
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_featured_stickers_summary(hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_old_featured_stickers_count_impl(offset: i32, limit: i32, hash: i64) -> FfiResult<i32> {
    if offset < 0 || limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_old_featured_stickers_count(offset, limit, hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_old_featured_stickers_summary_impl(offset: i32, limit: i32, hash: i64) -> FfiResult<String> {
    if offset < 0 || limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_old_featured_stickers_summary(offset, limit, hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_archived_stickers_count_impl(
    masks: bool,
    emojis: bool,
    offset_id: i64,
    limit: i32,
) -> FfiResult<i32> {
    if limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_archived_stickers_count(masks, emojis, offset_id, limit)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_archived_stickers_summary_impl(
    masks: bool,
    emojis: bool,
    offset_id: i64,
    limit: i32,
) -> FfiResult<String> {
    if limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_archived_stickers_summary(masks, emojis, offset_id, limit)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn read_featured_stickers_impl(sticker_set_ids: Vec<i64>) -> FfiResult<bool> {
    if sticker_set_ids.is_empty() {
        return Err(crate::error::SdkError::InvalidInput);
    }
    if sticker_set_ids.iter().any(|value| *value <= 0) {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_read_featured_stickers_by_ids(sticker_set_ids)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_mask_stickers_count_impl(hash: i64) -> FfiResult<i32> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_mask_stickers_count(hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_mask_stickers_summary_impl(hash: i64) -> FfiResult<String> {
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_mask_stickers_summary(hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_emoji_stickers_count_impl(hash: i64) -> FfiResult<i32> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_emoji_stickers_count(hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_emoji_stickers_summary_impl(hash: i64) -> FfiResult<String> {
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_emoji_stickers_summary(hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_featured_emoji_stickers_count_impl(hash: i64) -> FfiResult<i32> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_featured_emoji_stickers_count(hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_featured_emoji_stickers_summary_impl(hash: i64) -> FfiResult<String> {
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_featured_emoji_stickers_summary(hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_custom_emoji_documents_count_impl(document_ids: Vec<i64>) -> FfiResult<i32> {
    if document_ids.iter().any(|value| *value <= 0) {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_custom_emoji_documents_count(document_ids)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_custom_emoji_documents_summary_impl(document_ids: Vec<i64>) -> FfiResult<String> {
    if document_ids.iter().any(|value| *value <= 0) {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_custom_emoji_documents_summary(document_ids)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_emoji_groups_count_impl(hash: i32) -> FfiResult<i32> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_emoji_groups_count(hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_emoji_groups_summary_impl(hash: i32) -> FfiResult<String> {
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_emoji_groups_summary(hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_emoji_status_groups_count_impl(hash: i32) -> FfiResult<i32> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_emoji_status_groups_count(hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_emoji_status_groups_summary_impl(hash: i32) -> FfiResult<String> {
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_emoji_status_groups_summary(hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_top_reactions_count_impl(limit: i32, hash: i64) -> FfiResult<i32> {
    if limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_top_reactions_count(limit, hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_top_reactions_summary_impl(limit: i32, hash: i64) -> FfiResult<String> {
    if limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_top_reactions_summary(limit, hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_recent_reactions_count_impl(limit: i32, hash: i64) -> FfiResult<i32> {
    if limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_recent_reactions_count(limit, hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_recent_reactions_summary_impl(limit: i32, hash: i64) -> FfiResult<String> {
    if limit <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_recent_reactions_summary(limit, hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_default_tag_reactions_count_impl(hash: i64) -> FfiResult<i32> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_default_tag_reactions_count(hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_default_tag_reactions_summary_impl(hash: i64) -> FfiResult<String> {
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_default_tag_reactions_summary(hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn get_emoji_profile_photo_groups_count_impl(hash: i32) -> FfiResult<i32> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_get_emoji_profile_photo_groups_count(hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn get_emoji_profile_photo_groups_summary_impl(hash: i32) -> FfiResult<String> {
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_get_emoji_profile_photo_groups_summary(hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn search_custom_emoji_count_impl(emoticon: String, hash: i64) -> FfiResult<i32> {
    if emoticon.trim().is_empty() {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_search_custom_emoji_count(emoticon, hash)
            .await
            .map_err(map_channel_session_error)
    })
}

fn search_custom_emoji_summary_impl(emoticon: String, hash: i64) -> FfiResult<String> {
    if emoticon.trim().is_empty() {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    let summaries = RUNTIME.block_on(async move {
        session
            .messages_search_custom_emoji_summary(emoticon, hash)
            .await
            .map_err(map_channel_session_error)
    })?;
    serde_json::to_string(&summaries).map_err(|_| crate::error::SdkError::SerializationError)
}

fn clear_all_drafts_impl() -> FfiResult<bool> {
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_clear_all_drafts_now()
            .await
            .map_err(map_channel_session_error)
    })
}

fn upload_encrypted_file_impl(
    encrypted_chat_id: i32,
    encrypted_chat_access_hash: i64,
    backend_file_id: String,
    key_fingerprint: i32,
) -> FfiResult<String> {
    if encrypted_chat_id <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let normalized_backend_file_id = backend_file_id.trim().to_string();
    if normalized_backend_file_id.is_empty() {
        return Err(crate::error::SdkError::InvalidInput);
    }
    let session = AccountSession::new(0);
    RUNTIME.block_on(async move {
        session
            .messages_upload_encrypted_file_by_ids(
                encrypted_chat_id,
                encrypted_chat_access_hash,
                normalized_backend_file_id,
                key_fingerprint,
            )
            .await
            .map(|id| id.to_string())
            .map_err(map_channel_session_error)
    })
}

fn read_peer_mentions_impl(peer: FfiPeerId, top_msg_id: Option<i32>) -> FfiResult<i32> {
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .read_mentions(top_msg_id)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .read_mentions(top_msg_id)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

fn read_peer_discussion_impl(peer: FfiPeerId, msg_id: i64, read_max_id: i64) -> FfiResult<bool> {
    if msg_id <= 0 || read_max_id <= 0 {
        return Err(crate::error::SdkError::InvalidInput);
    }
    match peer.peer_type {
        FfiPeerType::Chat => {
            if peer.id <= 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = GroupSession::new(peer.id, 0, format!("chat-{}", peer.id), 1);
            RUNTIME.block_on(async move {
                session
                    .read_discussion(msg_id, read_max_id)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::Channel => {
            if peer.id <= 0 || peer.access_hash == 0 {
                return Err(crate::error::SdkError::InvalidInput);
            }
            let session = ChannelSession::new(
                peer.id,
                0,
                peer.access_hash,
                format!("channel-{}", peer.id),
                false,
            );
            RUNTIME.block_on(async move {
                session
                    .read_discussion(msg_id, read_max_id)
                    .await
                    .map_err(map_channel_session_error)
            })
        }
        FfiPeerType::User => Err(crate::error::SdkError::FeatureNotSupported),
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
struct FfiE2eeOneTimePreKeyInput {
    key_id: u32,
    public_key: Vec<u8>,
}

fn parse_e2ee_one_time_prekeys_json(
    prekeys_json: &str,
) -> FfiResult<Vec<im_protocol::protocol::E2eeOneTimePreKey>> {
    let parsed_prekeys = serde_json::from_str::<Vec<FfiE2eeOneTimePreKeyInput>>(prekeys_json)
        .map_err(|_| crate::error::SdkError::InvalidInput)?;
    let mut prekeys = Vec::with_capacity(parsed_prekeys.len());
    for value in parsed_prekeys {
        if value.public_key.len() != 32 {
            return Err(crate::error::SdkError::InvalidInput);
        }
        prekeys.push(im_protocol::protocol::E2eeOneTimePreKey {
            key_id: value.key_id,
            public_key: value.public_key,
        });
    }
    Ok(prekeys)
}

fn e2ee_upload_identity_key_impl(
    ed25519_public_key: Vec<u8>,
    x25519_public_key: Vec<u8>,
    registration_id: u32,
    force_replace: bool,
) -> FfiResult<String> {
    let session = AccountSession::new(0);
    let response = RUNTIME.block_on(async move {
        session
            .e2ee_upload_identity_key(im_protocol::protocol::E2eeUploadIdentityKeyRequest {
                identity_key: Some(im_protocol::protocol::E2eeIdentityKey {
                    ed25519_public_key,
                    x25519_public_key,
                    registration_id,
                }),
                force_replace,
            })
            .await
            .map_err(map_channel_session_error)
    })?;
    let payload = serde_json::json!({
        "success": response.success,
        "replaced_existing": response.replaced_existing,
    });
    serde_json::to_string(&payload).map_err(|_| crate::error::SdkError::SerializationError)
}

fn e2ee_check_identity_key_impl() -> FfiResult<String> {
    let session = AccountSession::new(0);
    let response = RUNTIME.block_on(async move {
        session
            .e2ee_check_identity_key()
            .await
            .map_err(map_channel_session_error)
    })?;
    let payload = serde_json::json!({
        "exists": response.exists,
        "registration_id": response.registration_id,
    });
    serde_json::to_string(&payload).map_err(|_| crate::error::SdkError::SerializationError)
}

fn e2ee_upload_signed_prekey_impl(
    device_id: String,
    key_id: u32,
    public_key: Vec<u8>,
    signature: Vec<u8>,
    timestamp: i64,
) -> FfiResult<String> {
    let session = AccountSession::new(0);
    let response = RUNTIME.block_on(async move {
        session
            .e2ee_upload_signed_prekey(im_protocol::protocol::E2eeUploadSignedPreKeyRequest {
                device_id,
                signed_prekey: Some(im_protocol::protocol::E2eeSignedPreKey {
                    key_id,
                    public_key,
                    signature,
                    timestamp,
                }),
            })
            .await
            .map_err(map_channel_session_error)
    })?;
    let payload = serde_json::json!({ "success": response.success });
    serde_json::to_string(&payload).map_err(|_| crate::error::SdkError::SerializationError)
}

fn e2ee_upload_one_time_prekeys_impl(device_id: String, prekeys_json: String) -> FfiResult<String> {
    let prekeys = parse_e2ee_one_time_prekeys_json(prekeys_json.as_str())?;

    let session = AccountSession::new(0);
    let response = RUNTIME.block_on(async move {
        session
            .e2ee_upload_one_time_prekeys(im_protocol::protocol::E2eeUploadOneTimePreKeysRequest {
                device_id,
                prekeys,
            })
            .await
            .map_err(map_channel_session_error)
    })?;
    let payload = serde_json::json!({
        "success": response.success,
        "total_remaining": response.total_remaining,
    });
    serde_json::to_string(&payload).map_err(|_| crate::error::SdkError::SerializationError)
}

fn e2ee_get_key_bundle_impl(user_id: i64, device_id: Option<String>) -> FfiResult<String> {
    let session = AccountSession::new(0);
    let response = RUNTIME.block_on(async move {
        session
            .e2ee_get_key_bundle(im_protocol::protocol::E2eeGetKeyBundleRequest {
                user_id,
                device_id: device_id.unwrap_or_default(),
            })
            .await
            .map_err(map_channel_session_error)
    })?;
    let bundles = response
        .bundles
        .into_iter()
        .map(|bundle| {
            serde_json::json!({
                "user_id": bundle.user_id,
                "device_id": bundle.device_id,
                "identity_key": bundle.identity_key.map(|inner| serde_json::json!({
                    "ed25519_public_key": inner.ed25519_public_key,
                    "x25519_public_key": inner.x25519_public_key,
                    "registration_id": inner.registration_id,
                })),
                "signed_prekey": bundle.signed_prekey.map(|inner| serde_json::json!({
                    "key_id": inner.key_id,
                    "public_key": inner.public_key,
                    "signature": inner.signature,
                    "timestamp": inner.timestamp,
                })),
                "one_time_prekey": bundle.one_time_prekey.map(|inner| serde_json::json!({
                    "key_id": inner.key_id,
                    "public_key": inner.public_key,
                })),
            })
        })
        .collect::<Vec<_>>();
    let payload = serde_json::json!({ "bundles": bundles });
    serde_json::to_string(&payload).map_err(|_| crate::error::SdkError::SerializationError)
}

fn e2ee_get_prekey_count_impl(device_id: String) -> FfiResult<String> {
    let session = AccountSession::new(0);
    let response = RUNTIME.block_on(async move {
        session
            .e2ee_get_prekey_count(device_id)
            .await
            .map_err(map_channel_session_error)
    })?;
    let payload = serde_json::json!({ "count": response.count });
    serde_json::to_string(&payload).map_err(|_| crate::error::SdkError::SerializationError)
}

fn e2ee_get_devices_impl(user_id: Option<i64>) -> FfiResult<String> {
    let session = AccountSession::new(0);
    let response = RUNTIME.block_on(async move {
        session
            .e2ee_get_devices(user_id)
            .await
            .map_err(map_channel_session_error)
    })?;
    let devices = response
        .devices
        .into_iter()
        .map(|device| {
            serde_json::json!({
                "device_id": device.device_id,
                "last_active": device.last_active,
                "has_signed_prekey": device.has_signed_prekey,
                "one_time_prekey_count": device.one_time_prekey_count,
            })
        })
        .collect::<Vec<_>>();
    let payload = serde_json::json!({ "devices": devices });
    serde_json::to_string(&payload).map_err(|_| crate::error::SdkError::SerializationError)
}

fn map_slow_mode(seconds: i32) -> FfiResult<SlowMode> {
    match seconds {
        0 | 10 | 30 | 60 | 300 | 900 | 3600 => Ok(SlowMode::from_seconds(seconds)),
        _ => Err(crate::error::SdkError::InvalidInput),
    }
}

fn join_channel_peer_impl(peer: FfiPeerId) -> FfiResult<()> {
    let (channel_id, channel_access_hash) = peer.require_channel()?;
    let mut session = ChannelSession::new(
        channel_id,
        0,
        channel_access_hash,
        format!("channel-{}", channel_id),
        true,
    );
    RUNTIME.block_on(async move { session.join().await.map_err(map_channel_session_error) })
}

fn leave_channel_peer_impl(peer: FfiPeerId) -> FfiResult<()> {
    let (channel_id, channel_access_hash) = peer.require_channel()?;
    let mut session = ChannelSession::new(
        channel_id,
        0,
        channel_access_hash,
        format!("channel-{}", channel_id),
        true,
    );
    RUNTIME.block_on(async move { session.leave().await.map_err(map_channel_session_error) })
}

fn toggle_channel_join_request_impl(peer: FfiPeerId, enabled: bool) -> FfiResult<()> {
    let (channel_id, channel_access_hash) = peer.require_channel()?;
    let session = ChannelSession::new(
        channel_id,
        0,
        channel_access_hash,
        format!("channel-{}", channel_id),
        true,
    );
    RUNTIME.block_on(async move {
        session
            .toggle_join_request(enabled)
            .await
            .map_err(map_channel_session_error)
    })
}

fn set_channel_slow_mode_impl(peer: FfiPeerId, seconds: i32) -> FfiResult<()> {
    let (channel_id, channel_access_hash) = peer.require_channel()?;
    let mode = map_slow_mode(seconds)?;
    let mut session = ChannelSession::new(
        channel_id,
        0,
        channel_access_hash,
        format!("channel-{}", channel_id),
        true,
    );
    RUNTIME.block_on(async move {
        session
            .set_slowmode(mode)
            .await
            .map_err(map_channel_session_error)
    })
}

fn toggle_channel_forum_impl(peer: FfiPeerId, enabled: bool) -> FfiResult<()> {
    let (channel_id, channel_access_hash) = peer.require_channel()?;
    let mut session = ChannelSession::new(
        channel_id,
        0,
        channel_access_hash,
        format!("channel-{}", channel_id),
        true,
    );
    RUNTIME.block_on(async move {
        session
            .toggle_forum(enabled)
            .await
            .map_err(map_channel_session_error)
    })
}

fn decode_raw_request<T: ProstMessage + Default>(
    _method: &str,
    request_bytes: &[u8],
) -> FfiResult<T> {
    T::decode(request_bytes).map_err(|_| crate::error::SdkError::SerializationError)
}

fn encode_raw_response<T: ProstMessage>(_method: &str, response: &T) -> FfiResult<Vec<u8>> {
    Ok(response.encode_to_vec())
}
