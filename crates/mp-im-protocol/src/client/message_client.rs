//! MessageClient - 统一的客户端消息处理库
//!
//! wire2 client (ADR-0019): Noise_XK_25519_ChaChaPoly_SHA256 handshake against a pinned server static key,
//! AEAD RECORD frames, REQUEST/RESPONSE/ERROR/PUSH/PING handling, push acks, reconnect with a fresh handshake.
//! The Uk envelope (`ApiRequest`/`ApiResponse`/`UkUpdates`) and method ids are unchanged (see `wire2::uk`).

use crate::client::{
    ClientStorage, ConnectionState, ConnectionStateHandler, RpcClient, UpdateProcessor,
};
use crate::error::{ProtocolError, ProtocolResult};
use crate::lock::{Mutex, RwLock};
use crate::protocol::{ApiInvokeModeValue, ApiMethodId, MessagesMsgsAckRequest, UkUpdates};
use crate::time::Duration;
use crate::transport::connection::Connection;
use crate::wire2::auth::{authenticate_request_message, WIRE_AUTHENTICATE_METHOD_ID};
use crate::wire2::channel::{client_handshake, reject_text_control, send_frames};
use crate::wire2::control::{
    session_state, wakeup_reason, AuthenticateResponse, ClientAuth, ClientOffer, Compression,
    ServerAccept, SessionState, MESSAGE_ENVELOPE_V2,
};
use crate::wire2::keys::{x25519_public, PinnedServerKey};
use crate::wire2::noise::RekeyPolicy;
use crate::wire2::session::ClientHandshakeConfig;
use crate::wire2::{
    device_id_for_static_key, uk, Fields, SessionHandle, TransportKind, WireMessage, WireReason,
};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{oneshot, Mutex as AsyncMutex, Notify};
use zeroize::Zeroizing;

fn default_client_device_model() -> String {
    if cfg!(target_arch = "wasm32") {
        "Owl Web SDK".to_string()
    } else {
        format!("Owl SDK {}", std::env::consts::ARCH)
    }
}

fn default_client_system_version() -> String {
    if cfg!(target_arch = "wasm32") {
        "wasm32".to_string()
    } else {
        std::env::consts::OS.to_string()
    }
}

fn default_client_app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

fn default_client_system_lang_code() -> String {
    std::env::var("LANG")
        .ok()
        .and_then(|value| value.split('.').next().map(str::to_string))
        .map(|value| value.replace('_', "-"))
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "en-US".to_string())
}

// 跨平台sleep函数
#[cfg(not(target_arch = "wasm32"))]
async fn sleep(duration: Duration) {
    tokio::time::sleep(duration).await;
}

#[cfg(target_arch = "wasm32")]
async fn sleep(duration: Duration) {
    gloo_timers::future::sleep(duration).await;
}

/// The client's logical session id at the Uk dispatch layer (one session per wire2 connection).
pub const CLIENT_SESSION_ID: i64 = 1;

/// wire2 connection parameters of a client.
#[derive(Clone)]
pub struct WireClientConfig {
    /// Pinned server static key (signed key-set or trusted SDK configuration).
    pub server_key: PinnedServerKey,
    /// Application ref for the prologue.
    pub app_ref: String,
    /// Client build string (≤ 128 bytes).
    pub client_build: String,
    /// Bearer named in the prologue.
    pub transport: TransportKind,
    /// Device Noise static private key; `None` generates one per client instance (reused on reconnect).
    pub static_private_key: Option<[u8; 32]>,
    /// Implemented capabilities to offer.
    pub capabilities: Vec<String>,
    /// Contract release the SDK was built against.
    pub contract_release_id: String,
    /// Initial PUSH credit (1..1024).
    pub push_window: u32,
    /// Optional access token sent in the forward-secret msg3 (`ClientAuth`).
    pub access_token: Option<String>,
    /// Optional device ref claimed in msg3.
    pub device_ref: String,
    /// Rekey policy.
    pub rekey: RekeyPolicy,
}

/// Single-use Wire2 recovery state bound to the previous verified identity and key pair.
pub struct WireResumeState {
    token: Zeroizing<Vec<u8>>,
    push_seq: u64,
    identity: (i64, String, String),
    app_ref: String,
    server_key: PinnedServerKey,
    device_key: [u8; 32],
}

impl std::fmt::Debug for WireClientConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireClientConfig")
            .field("server_key_id", &hex::encode(self.server_key.key_id))
            .field("app_ref", &self.app_ref)
            .field("transport", &self.transport)
            .field("has_static_key", &self.static_private_key.is_some())
            .field("has_access_token", &self.access_token.is_some())
            .finish_non_exhaustive()
    }
}

/// Environment variable with the hex X25519 public key a development client pins.
pub const SERVER_PUBKEY_ENV: &str = "MP_WIRE2_SERVER_PUBKEY";
/// Environment variable with the app ref used in the prologue.
pub const APP_REF_ENV: &str = "MP_WIRE2_APP_REF";

impl WireClientConfig {
    /// Defaults for a pinned server key.
    pub fn new(server_key: PinnedServerKey, app_ref: impl Into<String>) -> Self {
        Self {
            server_key,
            app_ref: app_ref.into(),
            client_build: format!(
                "im-protocol/{} ({})",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS
            ),
            transport: TransportKind::Wss,
            static_private_key: None,
            capabilities: vec!["im.core".to_string(), "push.resume".to_string()],
            contract_release_id: String::new(),
            push_window: crate::wire2::session::defaults::PUSH_WINDOW,
            access_token: None,
            device_ref: String::new(),
            rekey: RekeyPolicy::default(),
        }
    }

    /// Development configuration from [`SERVER_PUBKEY_ENV`] / [`APP_REF_ENV`]; `None` when unset or invalid.
    pub fn from_env() -> Option<Self> {
        let raw = std::env::var(SERVER_PUBKEY_ENV).ok()?;
        let public: [u8; 32] = hex::decode(raw.trim()).ok()?.try_into().ok()?;
        let app_ref = std::env::var(APP_REF_ENV).unwrap_or_else(|_| "app_default".to_string());
        Some(Self::new(PinnedServerKey::from_public(public), app_ref))
    }

    /// Builds the Noise XK handshake configuration (prologue fields + `ClientOffer`) and the msg3 `ClientAuth`
    /// for one connection attempt with the given device static private key.
    pub fn handshake_config(
        &self,
        static_private: [u8; 32],
    ) -> (ClientHandshakeConfig, ClientAuth) {
        let offer = ClientOffer {
            contract_release_id: self.contract_release_id.clone(),
            sdk_version: env!("CARGO_PKG_VERSION").to_string(),
            capabilities: self.capabilities.clone(),
            max_message_bytes: crate::wire2::message::MessageLimits::AUTHENTICATED.max_message
                as u32,
            push_window: self.push_window,
            compression: if crate::wire2::compress::zstd_available() {
                vec![Compression::Zstd as i32]
            } else {
                Vec::new()
            },
            platform: std::env::consts::OS.to_string(),
        };
        let config = ClientHandshakeConfig {
            server_key: self.server_key,
            app_ref: self.app_ref.clone(),
            client_build: self.client_build.clone(),
            transport: self.transport,
            client_static_private: static_private,
            offer,
            rekey: self.rekey,
        };
        let auth = ClientAuth {
            access_token: self.access_token.clone().unwrap_or_default(),
            device_ref: self.device_ref.clone(),
            ..Default::default()
        };
        tracing::debug!(app_ref = %config.app_ref, push_window = self.push_window, "wire2 handshake config built");
        (config, auth)
    }
}

/// MessageClient配置
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// Ping interval without outbound traffic (wire2: 25 s)
    pub ping_interval: Duration,

    /// Pong timeout (wire2: 10 s; a single miss does not close)
    pub pong_timeout: Duration,

    /// 最大重连尝试次数（默认10次）
    pub reconnect_max_attempts: usize,

    /// Reconnect backoff base (wire2: 0.5 s)
    pub reconnect_backoff_base: Duration,

    /// Reconnect backoff ceiling (wire2: 30 s)
    pub reconnect_backoff_max: Duration,

    /// RPC请求默认超时时间（默认30秒）
    pub rpc_default_timeout: Duration,

    /// Device model reported during initConnection.
    pub device_model: String,

    /// Operating system or runtime version reported by the client.
    pub system_version: String,

    /// Application version reported by the client.
    pub app_version: String,

    /// System language code reported by the client.
    pub system_lang_code: String,

    /// Language pack identifier reported by the client.
    pub lang_pack: String,

    /// UI language code reported by the client.
    pub lang_code: String,

    /// wire2 parameters; `None` reads [`WireClientConfig::from_env`] at `start()`.
    pub wire: Option<WireClientConfig>,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            ping_interval: Duration::from_millis(u64::from(
                crate::wire2::session::defaults::PING_INTERVAL_MS,
            )),
            pong_timeout: Duration::from_millis(u64::from(
                crate::wire2::session::defaults::PONG_TIMEOUT_MS,
            )),
            reconnect_max_attempts: 10,
            reconnect_backoff_base: Duration::from_millis(500),
            reconnect_backoff_max: Duration::from_secs(30),
            rpc_default_timeout: Duration::from_secs(30),
            device_model: default_client_device_model(),
            system_version: default_client_system_version(),
            app_version: default_client_app_version(),
            system_lang_code: default_client_system_lang_code(),
            lang_pack: "default".to_string(),
            lang_code: "en".to_string(),
            wire: None,
        }
    }
}

/// MessageClient内部状态
#[derive(Debug)]
struct ClientState {
    connection_state: ConnectionState,
    transport_closed: bool,
    device_id: Option<i64>,
    session_id: Option<i64>,
    last_ping_time: Option<crate::time::Instant>,
    last_pong_time: Option<crate::time::Instant>,
    reconnect_attempts: usize,
}

impl Default for ClientState {
    fn default() -> Self {
        Self {
            connection_state: ConnectionState::Disconnected,
            transport_closed: false,
            device_id: None,
            session_id: None,
            last_ping_time: None,
            last_pong_time: None,
            reconnect_attempts: 0,
        }
    }
}

/// Identity of an established and authenticated channel (no key material: sibling connections run their own
/// handshake with the same device static key).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedSession {
    /// Device id bound by the control plane (or derived from the device static key).
    pub device_id: i64,
    /// Uk session id.
    pub session_id: i64,
}

/// MessageClient - 统一的客户端消息处理库
///
/// - wire2 Noise XK handshake and AEAD records
/// - 连接管理和自动重连 (fresh handshake on every connection)
/// - RPC请求/响应处理
/// - 服务器推送的Update处理 (PUSH + PUSH_ACK, L1 `messages.msgsAck`)
/// - 心跳机制 (PING/PONG)
///
/// # 类型参数
/// * `C` - 实现Connection trait的连接类型（一条消息一帧）
/// * `S` - 实现ClientStorage trait的存储类型
/// * `SM` - 实现StateManager trait的状态管理器类型
pub struct MessageClient<C, S, SM>
where
    C: Connection,
    S: ClientStorage,
    SM: crate::client::StateManager,
{
    connection: Arc<AsyncMutex<C>>,
    storage: Arc<S>,
    rpc_client: Arc<RpcClient>,
    update_processor: Arc<RwLock<UpdateProcessor<SM>>>,
    state: Arc<RwLock<ClientState>>,
    config: ClientConfig,
    state_handler: Arc<RwLock<Option<Box<dyn ConnectionStateHandler>>>>,
    session: Arc<Mutex<Option<SessionHandle>>>,
    server_accept: Arc<Mutex<Option<ServerAccept>>>,
    static_private: [u8; 32],
    wire_requests: Arc<Mutex<HashMap<u64, PendingWireRequest>>>,
    wire_access_token: Mutex<Option<Zeroizing<String>>>,
    wire_auth: Mutex<Option<PendingWireAuth>>,
    wire_auth_call: AsyncMutex<()>,
    /// Open server-stream calls by wire request id.
    streams: Arc<
        Mutex<
            HashMap<
                u64,
                tokio::sync::mpsc::UnboundedSender<ProtocolResult<crate::protocol::ApiResponse>>,
            >,
        >,
    >,
    /// Single-use resume token from the last SESSION AUTHENTICATED/RESUMED.
    resume_token: Arc<Mutex<Option<Vec<u8>>>>,
    /// Highest push_seq of the previous connection (msg3 `last_acked_push_seq` on resume).
    resume_point: Arc<Mutex<u64>>,
    /// Last SESSION (state, body) seen on the current connection.
    last_session: Arc<Mutex<Option<(u8, crate::wire2::control::SessionState)>>>,
    /// Cache identity bound to this client, independent of the bearer during reconnection.
    envelope_cache: Mutex<EnvelopeCacheAuthorization>,
    wakeup_handler: Arc<RwLock<Option<Box<dyn WakeupHandler>>>>,
    sync_wakeup: Notify,
    envelope_push_handler: RwLock<Option<Box<dyn EnvelopePushHandler>>>,
}

struct PendingWireRequest {
    api_request_id: i64,
    method_id: i32,
}

struct PendingWireAuth {
    request_id: u64,
    account_ref: String,
    device_ref: String,
    expiry: Option<i64>,
    reply: oneshot::Sender<ProtocolResult<i64>>,
}

/// Cancels only this attempt on timeout, send failure, or caller cancellation.
struct WireAuthGuard<'a> {
    pending: &'a Mutex<Option<PendingWireAuth>>,
    request_id: u64,
}

impl Drop for WireAuthGuard<'_> {
    /// Makes the next request free to authenticate even if this future is dropped.
    fn drop(&mut self) {
        let mut pending = self.pending.lock();
        if pending
            .as_ref()
            .is_some_and(|request| request.request_id == self.request_id)
        {
            pending.take();
        }
    }
}

/// Remembers a verified scope until the client closes or the server terminates authorization.
#[derive(Default)]
struct EnvelopeCacheAuthorization {
    identity: Option<(i64, String, String)>,
    closed: bool,
}

impl<C, S, SM> MessageClient<C, S, SM>
where
    C: Connection + 'static,
    S: ClientStorage + Clone + 'static,
    SM: crate::client::StateManager + 'static,
{
    /// 创建新的MessageClient实例
    ///
    /// # 示例
    /// ```no_run
    /// use mp_im_protocol::client::{MessageClient, ClientConfig, InMemoryClientStorage, InMemoryStateManager};
    /// use mp_im_protocol::transport::Connection;
    /// use std::sync::Arc;
    ///
    /// # async fn example<C: Connection + 'static>(connection: C) {
    /// let storage = Arc::new(InMemoryClientStorage::new());
    /// let state_manager = Arc::new(InMemoryStateManager::new());
    /// let client = MessageClient::new(connection, storage, state_manager, ClientConfig::default());
    /// # }
    /// ```
    pub fn new(
        connection: C,
        storage: Arc<S>,
        state_manager: Arc<SM>,
        mut config: ClientConfig,
    ) -> Self {
        let wire_access_token = config
            .wire
            .as_mut()
            .and_then(|wire| wire.access_token.take())
            .map(Zeroizing::new);
        let static_private = config
            .wire
            .as_ref()
            .and_then(|w| w.static_private_key)
            .unwrap_or_else(random_static_key);
        Self {
            connection: Arc::new(AsyncMutex::new(connection)),
            storage,
            rpc_client: Arc::new(RpcClient::new(config.rpc_default_timeout)),
            update_processor: Arc::new(RwLock::new(UpdateProcessor::new(state_manager))),
            state: Arc::new(RwLock::new(ClientState::default())),
            config,
            state_handler: Arc::new(RwLock::new(None)),
            session: Arc::new(Mutex::new(None)),
            server_accept: Arc::new(Mutex::new(None)),
            static_private,
            wire_requests: Arc::new(Mutex::new(HashMap::new())),
            wire_access_token: Mutex::new(wire_access_token),
            wire_auth: Mutex::new(None),
            wire_auth_call: AsyncMutex::new(()),
            streams: Arc::new(Mutex::new(HashMap::new())),
            resume_token: Arc::new(Mutex::new(None)),
            resume_point: Arc::new(Mutex::new(0)),
            last_session: Arc::new(Mutex::new(None)),
            envelope_cache: Mutex::new(EnvelopeCacheAuthorization::default()),
            wakeup_handler: Arc::new(RwLock::new(None)),
            sync_wakeup: Notify::new(),
            envelope_push_handler: RwLock::new(None),
        }
    }

    /// 获取当前设备ID (`None` before the handshake / external binding)
    pub fn get_device_id(&self) -> Option<i64> {
        self.state.read().device_id
    }

    /// Device Noise static public key (the device identity proven in msg3).
    pub fn static_public_key(&self) -> [u8; 32] {
        x25519_public(&self.static_private)
    }

    /// Server parameters of the current connection.
    pub fn server_accept(&self) -> Option<ServerAccept> {
        self.server_accept.lock().clone()
    }

    /// Session handle of the current connection.
    pub fn session_handle(&self) -> Option<SessionHandle> {
        self.session.lock().clone()
    }

    /// Returns the server-confirmed account and device references without exposing resume credentials.
    pub fn authenticated_account_device_refs(&self) -> Option<(String, String)> {
        if self.get_connection_state() != ConnectionState::Authenticated {
            return None;
        }
        let state = self.last_session.lock();
        let (status, body) = state.as_ref()?;
        if !matches!(
            *status,
            session_state::AUTHENTICATED | session_state::RESUMED
        ) || body.account_ref.is_empty()
            || body.device_ref.is_empty()
        {
            return None;
        }
        Some((body.account_ref.clone(), body.device_ref.clone()))
    }

    /// Returns the verified app, account and device permitted to read cached v2 data.
    pub fn envelope_cache_identity(&self) -> Option<(i64, String, String)> {
        let current_app = self.app_id().ok()?;
        self.envelope_cache
            .lock()
            .identity
            .as_ref()
            .filter(|(app_id, _, _)| *app_id == current_app)
            .cloned()
    }

    /// Removes the cache grant until a fresh handshake authorizes the client.
    pub fn close_envelope_cache(&self) {
        let mut cache = self.envelope_cache.lock();
        cache.identity = None;
        cache.closed = true;
    }

    /// Retires this client's session when its owner permanently closes the transport.
    /// The proven device ID remains available for diagnostics and a new client can reuse its key.
    pub fn retire_transport(&self) {
        self.retire_transport_inner(false, false);
    }

    /// Retires a failed bearer and transfers any still-authorized envelope resume state.
    pub fn retire_transport_for_reconnect(&self) -> Option<WireResumeState> {
        self.retire_transport_inner(true, false)
    }

    /// Stops an application-owned bearer while its owner enforces local cache authorization.
    pub fn retire_application_transport(&self, recover: bool) -> Option<WireResumeState> {
        self.retire_transport_inner(recover, true)
    }

    /// Atomically detaches the bearer, records its resume point, and settles cache authorization.
    fn retire_transport_inner(
        &self,
        recover: bool,
        keep_local_cache: bool,
    ) -> Option<WireResumeState> {
        let (old_state, resume) = {
            let mut state = self.state.write();
            if state.transport_closed {
                if !keep_local_cache {
                    self.close_envelope_cache();
                }
                return None;
            }
            state.transport_closed = true;
            state.session_id = None;
            self.detach_wire_session();
            let token = self.resume_token.lock().take().map(Zeroizing::new);
            let resume = if recover {
                token
                    .zip(self.envelope_cache_identity())
                    .zip(self.config.wire.as_ref())
                    .map(|((token, identity), wire)| WireResumeState {
                        token,
                        push_seq: *self.resume_point.lock(),
                        identity,
                        app_ref: wire.app_ref.clone(),
                        server_key: wire.server_key,
                        device_key: self.static_public_key(),
                    })
            } else {
                None
            };
            self.server_accept.lock().take();
            self.last_session.lock().take();
            self.wire_auth.lock().take();
            if keep_local_cache {
                self.envelope_cache.lock().closed = true;
            } else {
                self.close_envelope_cache();
            }
            let previous =
                std::mem::replace(&mut state.connection_state, ConnectionState::Disconnected);
            (previous, resume)
        };
        self.close_streams("transport closed");
        tracing::debug!("Wire2 session retired on transport close");
        self.notify_connection_state(old_state, ConnectionState::Disconnected);
        resume
    }

    /// Offers a resume proof to a new, unstarted client only for the same verified binding.
    pub fn offer_wire_resume(&self, resume: WireResumeState, account_ref: &str, device_ref: &str) {
        let state = self.state.read();
        if state.transport_closed || state.connection_state != ConnectionState::Disconnected {
            return;
        }
        if self.app_id().ok() != Some(resume.identity.0)
            || resume.identity.1 != account_ref
            || resume.identity.2 != device_ref
            || self.static_public_key() != resume.device_key
            || !self.config.wire.as_ref().is_some_and(|wire| {
                wire.app_ref == resume.app_ref && wire.server_key == resume.server_key
            })
        {
            return;
        }
        let mut token = self.resume_token.lock();
        *self.resume_point.lock() = resume.push_seq;
        *token = Some(resume.token.to_vec());
    }

    /// Returns the identity of the current authenticated channel.
    pub async fn authenticated_session(&self) -> ProtocolResult<AuthenticatedSession> {
        let state = self.state.read();
        if state.connection_state != ConnectionState::Authenticated {
            return Err(ProtocolError::InternalError(
                "Wire2 channel is not authenticated".into(),
            ));
        }
        let device_id = state.device_id.ok_or_else(|| {
            ProtocolError::InternalError("No authenticated device ID".to_string())
        })?;
        let session_id = state
            .session_id
            .ok_or_else(|| ProtocolError::InternalError("No session ID".to_string()))?;
        Ok(AuthenticatedSession {
            device_id,
            session_id,
        })
    }

    /// Bind the identity established by an external control-plane authentication (e.g. the gateway's token
    /// auth) to this client. Performs the wire2 handshake first when the channel is not established yet.
    pub async fn restore_pre_authenticated_session(
        &self,
        device_id: i64,
        session_id: i64,
    ) -> ProtocolResult<()> {
        if device_id <= 0 {
            return Err(ProtocolError::InternalError(
                "device_id must be positive".to_string(),
            ));
        }
        if session_id <= 0 {
            return Err(ProtocolError::InternalError(
                "session_id must be positive".to_string(),
            ));
        }
        if self.session_handle().is_none() {
            self.start().await?;
        }
        if let Some(handle) = self.session_handle() {
            handle.set_authenticated(true);
        }
        {
            let mut state = self.state.write();
            Self::require_open_transport(&state)?;
            state.device_id = Some(device_id);
            state.session_id = Some(session_id);
            state.reconnect_attempts = 0;
        }
        self.update_connection_state(ConnectionState::Authenticated);
        Ok(())
    }

    /// Current single-use resume token (from the last SESSION AUTHENTICATED/RESUMED), if any.
    pub fn resume_token(&self) -> Option<Vec<u8>> {
        self.resume_token.lock().clone()
    }

    /// Returns the authorization lifetime confirmed on resume, measured from the server's msg2 clock.
    pub fn resumed_session_lifetime(&self) -> Option<Duration> {
        let expiry = self
            .last_session
            .lock()
            .as_ref()
            .filter(|(state, _)| *state == session_state::RESUMED)
            .map(|(_, body)| body.session_expires_at_us)?;
        let server_time = self.server_accept.lock().as_ref()?.server_time_us;
        Some(Duration::from_micros(
            expiry.saturating_sub(server_time).max(0) as u64,
        ))
    }

    /// Register the WAKEUP observer (replaces a previous one).
    pub fn register_wakeup_handler(&self, handler: Box<dyn WakeupHandler>) {
        *self.wakeup_handler.write() = Some(handler);
    }

    /// Waits for a durable sync hint. Multiple unread hints share one permit.
    pub async fn wait_for_sync_wakeup(&self) {
        self.sync_wakeup.notified().await;
    }

    /// Installs the optional account-envelope receiver for this main runtime.
    pub fn register_envelope_push_handler(&self, handler: Box<dyn EnvelopePushHandler>) {
        *self.envelope_push_handler.write() = Some(handler);
    }

    /// Offers a decoded PUSH to the negotiated account receiver before legacy dispatch.
    fn offer_envelope_push(&self, updates: &UkUpdates) -> bool {
        let registered = self.envelope_push_handler.read();
        let Some(handler) = registered.as_ref() else {
            return false;
        };
        if !self
            .session_handle()
            .is_some_and(|handle| handle.has_capability(MESSAGE_ENVELOPE_V2))
        {
            return false;
        }
        let Some((account_ref, device_ref)) = self.authenticated_account_device_refs() else {
            return false;
        };
        let Ok(app_id) = self.app_id() else {
            return false;
        };
        handler.on_envelope_push(updates, app_id, account_ref, device_ref)
    }

    /// Send a server-stream request (e.g. `host.SubscribeInvocation`); items arrive on the returned receiver in
    /// order until END_STREAM.
    pub async fn send_stream_request(
        &self,
        api_request: crate::protocol::ApiRequest,
    ) -> ProtocolResult<StreamResponses> {
        let handle = self.require_ready("send stream request")?;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut conn = self.connection.lock().await;
        let frames = {
            let mut session = handle.session.lock();
            let wire_id = session.next_request_id();
            // no deadline: server-stream methods are ended by the server (wire2-spec §8)
            let message = uk::request_message(wire_id, &api_request, 0);
            let frames = session.seal_with(
                &message,
                uk::method_allows_compression(api_request.method_id),
            )?;
            self.streams.lock().insert(wire_id, tx);
            tracing::debug!(
                wire_request_id = wire_id,
                method_id = api_request.method_id,
                "wire2 stream REQUEST sent"
            );
            frames
        };
        send_frames(&mut *conn, frames).await?;
        Ok(rx)
    }

    /// 获取当前连接状态
    pub fn get_connection_state(&self) -> ConnectionState {
        self.state.read().connection_state.clone()
    }

    /// 注册连接状态变化处理器
    pub fn register_connection_state_handler(&mut self, handler: Box<dyn ConnectionStateHandler>) {
        *self.state_handler.write() = Some(handler);
    }

    /// 获取配置的引用
    pub fn config(&self) -> &ClientConfig {
        &self.config
    }

    /// 获取存储的引用
    pub fn storage(&self) -> &Arc<S> {
        &self.storage
    }

    /// 获取RPC客户端的引用
    pub fn rpc_client(&self) -> &Arc<RpcClient> {
        &self.rpc_client
    }

    /// Set default app_id propagated to outbound ApiRequest.
    pub fn set_app_id(&self, app_id: i64) -> ProtocolResult<()> {
        self.rpc_client.set_default_app_id(app_id)?;
        let mut cache = self.envelope_cache.lock();
        if cache
            .identity
            .as_ref()
            .is_some_and(|(previous, _, _)| *previous != app_id)
        {
            cache.identity = None;
            cache.closed = true;
        }
        Ok(())
    }

    /// Get current default app_id propagated to outbound ApiRequest.
    pub fn app_id(&self) -> ProtocolResult<i64> {
        self.rpc_client.default_app_id()
    }

    /// Set default invoke mode propagated to outbound ApiRequest.
    pub fn set_invoke_mode(&self, mode: ApiInvokeModeValue) -> ProtocolResult<()> {
        self.rpc_client.set_default_invoke_mode(mode)
    }

    /// Get current default invoke mode propagated to outbound ApiRequest.
    pub fn invoke_mode(&self) -> ProtocolResult<ApiInvokeModeValue> {
        self.rpc_client.default_invoke_mode()
    }

    /// Set default invoke layer propagated to outbound ApiRequest.
    pub fn set_invoke_layer(&self, layer: i32) -> ProtocolResult<()> {
        self.rpc_client.set_default_invoke_layer(layer)
    }

    /// Get current default invoke layer propagated to outbound ApiRequest.
    pub fn invoke_layer(&self) -> ProtocolResult<i32> {
        self.rpc_client.default_invoke_layer()
    }

    /// 获取Update处理器的引用
    pub fn update_processor(&self) -> &Arc<RwLock<UpdateProcessor<SM>>> {
        &self.update_processor
    }

    fn update_connection_state(&self, new_state: ConnectionState) {
        let old_state = {
            let mut state = self.state.write();
            if state.transport_closed {
                return;
            }
            std::mem::replace(&mut state.connection_state, new_state.clone())
        };
        self.notify_connection_state(old_state, new_state);
    }

    /// Publishes the completed state transition without holding the client state lock.
    fn notify_connection_state(&self, old_state: ConnectionState, new_state: ConnectionState) {
        if let Some(handler) = self.state_handler.read().as_ref() {
            handler.on_state_change(old_state, new_state);
        }
    }

    /// Rejects handshake and identity binding once the transport owner has closed this client.
    fn require_open_transport(state: &ClientState) -> ProtocolResult<()> {
        if state.transport_closed {
            return Err(ProtocolError::InternalError(
                "Wire2 transport is closed".into(),
            ));
        }
        Ok(())
    }

    async fn initialize_platform(&self) -> ProtocolResult<()> {
        crate::platform::initialize_platform().await?;
        tracing::debug!("MessageClient platform initialized");
        Ok(())
    }

    fn require_ready(&self, what: &str) -> ProtocolResult<SessionHandle> {
        let state = self.get_connection_state();
        if !matches!(
            state,
            ConnectionState::Authenticated | ConnectionState::Connected
        ) {
            return Err(ProtocolError::InternalError(format!(
                "Cannot {} in state: {:?}",
                what, state
            )));
        }
        self.session_handle().ok_or_else(|| {
            ProtocolError::InternalError(format!("Cannot {}: no wire2 session", what))
        })
    }

    /// Seal and send one message while holding the connection lock (keeps nonce order = send order).
    async fn send_message(
        &self,
        handle: &SessionHandle,
        message: &WireMessage,
        compress: bool,
    ) -> ProtocolResult<()> {
        let mut conn = self.connection.lock().await;
        let frames = handle.seal_with(message, compress)?;
        send_frames(&mut *conn, frames).await
    }

    /// Reauthenticates the current account on its existing Noise channel.
    ///
    /// The existing receive loop must be active. Returns the confirmed session expiry in UTC
    /// microseconds. Rejection leaves the active credential and channel in place.
    pub async fn reauthenticate(&self, access_token: &str) -> ProtocolResult<i64> {
        if access_token.is_empty() {
            return Err(ProtocolError::InternalError(
                "missing Wire2 access token".into(),
            ));
        }
        let _call = self.wire_auth_call.try_lock().map_err(|_| {
            ProtocolError::InternalError("Wire2 reauthentication is in progress".into())
        })?;
        let deadline_ms = self
            .config
            .rpc_default_timeout
            .as_millis()
            .clamp(1, u32::MAX as u128) as u32;
        let (guard, receiver) = {
            let mut conn = self.connection.lock().await;
            let (account_ref, device_ref) =
                self.authenticated_account_device_refs().ok_or_else(|| {
                    ProtocolError::InternalError("Wire2 account authentication is required".into())
                })?;
            let handle = self.require_ready("reauthenticate")?;
            let (reply, receiver) = oneshot::channel();
            let (guard, frames) = {
                let mut pending = self.wire_auth.lock();
                let mut session = handle.session.lock();
                let request_id = session.next_request_id();
                let message = authenticate_request_message(
                    request_id,
                    access_token,
                    &device_ref,
                    deadline_ms,
                );
                let frames = session.seal(&message)?;
                *pending = Some(PendingWireAuth {
                    request_id,
                    account_ref,
                    device_ref,
                    expiry: None,
                    reply,
                });
                (
                    WireAuthGuard {
                        pending: &self.wire_auth,
                        request_id,
                    },
                    frames,
                )
            };
            send_frames(&mut *conn, frames).await?;
            tracing::debug!(
                request_id = guard.request_id,
                "requesting Wire2 reauthentication"
            );
            (guard, receiver)
        };
        let expiry = tokio::select! {
            reply = receiver => reply.map_err(|_| ProtocolError::InternalError("Wire2 channel changed during reauthentication".into()))??,
            () = sleep(self.config.rpc_default_timeout) => return Err(ProtocolError::RpcTimeout),
        };
        *self.wire_access_token.lock() = Some(Zeroizing::new(access_token.to_owned()));
        tracing::debug!(
            request_id = guard.request_id,
            "Wire2 reauthentication confirmed"
        );
        Ok(expiry)
    }

    /// 发送RPC请求 (wire2 REQUEST carrying the Uk `ApiRequest`)
    ///
    /// # 示例
    /// ```no_run
    /// # use mp_im_protocol::client::{MessageClient, ClientConfig, InMemoryClientStorage, InMemoryStateManager};
    /// # use mp_im_protocol::transport::Connection;
    /// # async fn example<C: Connection + 'static>(client: MessageClient<C, InMemoryClientStorage, InMemoryStateManager>) {
    /// match client.send_request(100, vec![1, 2, 3, 4], None).await {
    ///     Ok(request_id) => println!("Request sent with ID: {}", request_id),
    ///     Err(e) => eprintln!("Failed to send request: {}", e),
    /// }
    /// # }
    /// ```
    pub async fn send_request(
        &self,
        method_id: i32,
        params: Vec<u8>,
        callback: Option<Box<dyn crate::client::ResponseCallback>>,
    ) -> ProtocolResult<i64> {
        let handle = self.require_ready("send request")?;
        let api_request = self
            .rpc_client
            .create_request(method_id, params, callback)?;
        self.send_wire_request(&handle, &api_request).await?;
        Ok(api_request.request_id)
    }

    /// Send a fully constructed ApiRequest while preserving caller-provided invoke metadata.
    pub async fn send_api_request(
        &self,
        api_request: crate::protocol::ApiRequest,
        callback: Option<Box<dyn crate::client::ResponseCallback>>,
    ) -> ProtocolResult<i64> {
        let handle = self.require_ready("send request")?;
        let timeout_secs = if api_request.timeout > 0 {
            api_request.timeout as u64
        } else {
            self.config.rpc_default_timeout.as_secs()
        };
        let now_ms = crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        self.rpc_client.register_pending_request(
            api_request.request_id,
            Duration::from_secs(timeout_secs.max(1)),
            callback,
            now_ms,
        )?;
        self.send_wire_request(&handle, &api_request).await?;
        Ok(api_request.request_id)
    }

    async fn send_wire_request(
        &self,
        handle: &SessionHandle,
        api_request: &crate::protocol::ApiRequest,
    ) -> ProtocolResult<()> {
        let deadline_ms = if api_request.timeout > 0 {
            (api_request.timeout as u32).saturating_mul(1000)
        } else {
            self.config
                .rpc_default_timeout
                .as_millis()
                .min(u128::from(u32::MAX)) as u32
        };
        let mut conn = self.connection.lock().await;
        let (wire_id, frames) = {
            let mut session = handle.session.lock();
            let wire_id = session.next_request_id();
            let message = uk::request_message(wire_id, api_request, deadline_ms);
            let frames = session.seal_with(
                &message,
                uk::method_allows_compression(api_request.method_id),
            )?;
            (wire_id, frames)
        };
        self.wire_requests.lock().insert(
            wire_id,
            PendingWireRequest {
                api_request_id: api_request.request_id,
                method_id: api_request.method_id,
            },
        );
        tracing::debug!(
            wire_request_id = wire_id,
            method_id = api_request.method_id,
            "wire2 REQUEST sent"
        );
        send_frames(&mut *conn, frames).await
    }

    /// Process one inbound bearer message (a wire2 frame; JSON text is a protocol violation, `WIRE_UNEXPECTED_FRAME`).
    pub async fn process_incoming_message(&self, message_bytes: &[u8]) -> ProtocolResult<()> {
        let messages = self.open_inbound_frame(message_bytes).await?;
        self.handle_messages(messages).await
    }

    /// Open one inbound frame read by the caller from the bearer (e.g. a dedicated file-transfer runtime):
    /// authenticates/decrypts it with this client's session, sends the session's automatic replies (PONG, …) and
    /// returns the application messages without dispatching them. JSON text fails with `WIRE_UNEXPECTED_FRAME`.
    pub async fn open_inbound_frame(&self, bytes: &[u8]) -> ProtocolResult<Vec<WireMessage>> {
        let mut conn = self.connection.lock().await;
        self.open_frame_locked(&mut *conn, bytes).await
    }

    /// Dispatch messages returned by [`Self::open_inbound_frame`] (responses complete RPC callbacks, pushes reach
    /// update handlers, SESSION/GOAWAY update the connection state).
    pub async fn handle_inbound_messages(&self, messages: Vec<WireMessage>) -> ProtocolResult<()> {
        self.handle_messages(messages).await
    }

    async fn open_frame_locked(
        &self,
        conn: &mut C,
        bytes: &[u8],
    ) -> ProtocolResult<Vec<WireMessage>> {
        // wire2-spec §2: JSON text is never protocol input on a wire2 channel
        reject_text_control(bytes)?;
        let handle = self.session_handle().ok_or_else(|| {
            ProtocolError::InternalError("frame received before the wire2 handshake".to_string())
        })?;
        let opened = handle.open(bytes)?;
        send_frames(conn, opened.outbound).await?;
        Ok(opened.messages)
    }

    async fn handle_messages(&self, messages: Vec<WireMessage>) -> ProtocolResult<()> {
        for message in messages {
            match message.fields {
                Fields::Response {
                    request_id,
                    method_id: WIRE_AUTHENTICATE_METHOD_ID,
                } => {
                    self.handle_wire_auth_response(request_id, &message);
                }
                Fields::Error {
                    request_id,
                    method_id: WIRE_AUTHENTICATE_METHOD_ID,
                } => {
                    let mut pending = self.wire_auth.lock();
                    if pending
                        .as_ref()
                        .is_some_and(|auth| auth.request_id == request_id)
                    {
                        let status = uk::decode_status(&message).unwrap_or_default();
                        let auth = pending.take().expect("matched authentication request");
                        let _ = auth.reply.send(Err(ProtocolError::RpcError {
                            code: status.code,
                            message: status.safe_message,
                        }));
                    }
                }
                Fields::Response { request_id, .. }
                    if self.streams.lock().contains_key(&request_id) =>
                {
                    let response = uk::decode_response(&message)?;
                    let mut streams = self.streams.lock();
                    if response.result.is_some() {
                        if let Some(tx) = streams.get(&request_id) {
                            let _ = tx.send(Ok(response));
                        }
                    }
                    if message.end_stream {
                        streams.remove(&request_id);
                    }
                }
                Fields::Error { request_id, .. }
                    if self.streams.lock().contains_key(&request_id) =>
                {
                    let status = uk::decode_status(&message).unwrap_or_default();
                    if let Some(tx) = self.streams.lock().remove(&request_id) {
                        let _ = tx.send(Err(ProtocolError::RpcError {
                            code: status.code,
                            message: status.safe_message,
                        }));
                    }
                }
                Fields::Response { request_id, .. } => {
                    let request = self.wire_requests.lock().remove(&request_id);
                    let response = uk::decode_response(&message)?;
                    if request.is_some_and(|pending| {
                        response.success
                            && response.request_id == pending.api_request_id
                            && (pending.method_id == ApiMethodId::ApiAuthLogout as i32
                                || pending.method_id == ApiMethodId::ApiUkAuthLogout as i32)
                    }) {
                        self.close_envelope_cache();
                    }
                    self.rpc_client.handle_response(&response)?;
                }
                Fields::Error { request_id, .. } => {
                    let status = uk::decode_status(&message).unwrap_or_default();
                    match self.wire_requests.lock().remove(&request_id) {
                        Some(pending) => {
                            self.rpc_client.handle_response(&uk::response_from_status(
                                pending.api_request_id,
                                &status,
                            ))?;
                        }
                        None => tracing::warn!(
                            code = status.code,
                            "connection-level wire2 ERROR: {}",
                            status.safe_message
                        ),
                    }
                }
                Fields::Push { .. } => {
                    let updates = uk::decode_push(&message)?;
                    if self.offer_envelope_push(&updates) {
                        // Account PTS has a durable cursor. Wire2 still sends its transport PUSH_ACK.
                        continue;
                    }
                    self.update_processor.write().process_update_list(updates)?;
                    if let Some(msg_id) = uk::push_msg_id(&message) {
                        self.ack_server_update_message(msg_id).await;
                    }
                }
                Fields::Pong { .. } => {
                    self.state.write().last_pong_time = Some(crate::time::Instant::now());
                    tracing::debug!("Received PONG, connection health updated");
                }
                Fields::Session { state } => self.handle_session_state(state, &message),
                Fields::Goaway {
                    code,
                    reconnect_after_ms,
                    ..
                } => {
                    let reason = WireReason::from_code(code);
                    if !reason.is_some_and(Self::retryable_bearer_error) {
                        self.close_envelope_cache();
                    }
                    let label = reason.map(|r| r.name()).unwrap_or("UNKNOWN");
                    self.detach_wire_session();
                    self.update_connection_state(ConnectionState::Error(format!("GOAWAY {label}")));
                    self.wire_auth.lock().take();
                    return Err(ProtocolError::Wire(crate::wire2::WireError::new(
                        reason.unwrap_or(WireReason::ServerDraining),
                        format!("server GOAWAY, reconnect after {reconnect_after_ms} ms"),
                    )));
                }
                Fields::Wakeup { reason } => {
                    use prost::Message as _;
                    let hint = crate::wire2::control::WakeupHint::decode(message.body.as_slice())
                        .unwrap_or_default();
                    tracing::info!(reason, stream_ref = %hint.stream_ref, "WAKEUP received; sync layer should GetDifference");
                    if matches!(
                        reason,
                        wakeup_reason::STREAM_ADVANCED
                            | wakeup_reason::PUSH_OVERFLOW
                            | wakeup_reason::RESYNC_REQUIRED
                    ) {
                        self.sync_wakeup.notify_one();
                    }
                    if let Some(handler) = self.wakeup_handler.read().as_ref() {
                        handler.on_wakeup(reason, &hint);
                    }
                }
                other => tracing::debug!("Ignoring {:?}", other.kind()),
            }
        }
        Ok(())
    }

    /// Records only the response for the pending typed control RPC.
    fn handle_wire_auth_response(&self, request_id: u64, message: &WireMessage) {
        use prost::Message as _;

        let mut pending = self.wire_auth.lock();
        let Some(auth) = pending
            .as_mut()
            .filter(|auth| auth.request_id == request_id)
        else {
            return;
        };
        match AuthenticateResponse::decode(message.body.as_slice()) {
            Ok(response)
                if response.account_ref == auth.account_ref
                    && response.session_expires_at_us > 0 =>
            {
                auth.expiry = Some(response.session_expires_at_us);
            }
            _ => {
                let auth = pending.take().expect("matched authentication request");
                let _ = auth.reply.send(Err(ProtocolError::InternalError(
                    "invalid Wire2 authentication response".into(),
                )));
            }
        }
    }

    fn handle_session_state(&self, state: u8, message: &WireMessage) {
        let body = crate::wire2::auth::decode_session_state(message).map(|(_, body)| body);
        let mut current = self.state.write();
        if current.transport_closed {
            return;
        }
        let completed_auth = body
            .as_ref()
            .and_then(|body| self.confirm_wire_auth(state, body));
        if state == session_state::REVOKED {
            self.close_envelope_cache();
        } else if state != session_state::RESUME_REJECTED {
            self.record_envelope_cache_identity(state, body.as_ref());
        }
        if let Some(body) = body {
            if state == session_state::RESUMED {
                *self.resume_point.lock() = body.replay_from_push_seq.saturating_sub(1);
            }
            if matches!(state, session_state::AUTHENTICATED | session_state::RESUMED)
                && !body.resume_token.is_empty()
            {
                *self.resume_token.lock() = Some(body.resume_token.clone());
            }
            *self.last_session.lock() = Some((state, body));
        }
        if state == session_state::REVOKED {
            current.device_id = None;
            current.session_id = None;
        }
        drop(current);
        match state {
            session_state::AUTHENTICATED | session_state::RESUMED => {
                if let Some(h) = self.session_handle() {
                    h.set_authenticated(true);
                }
                self.update_connection_state(ConnectionState::Authenticated);
            }
            session_state::REVOKED => {
                self.wire_auth.lock().take();
                let reason = uk::decode_status(message)
                    .map(|s| s.safe_message)
                    .unwrap_or_default();
                tracing::warn!("Session revoked by server: {}", reason);
                self.update_connection_state(ConnectionState::Error(format!(
                    "Re-authentication required: {reason}"
                )));
            }
            other => tracing::debug!(state = other, "SESSION state"),
        }
        if let Some((auth, expiry)) = completed_auth {
            let _ = auth.reply.send(Ok(expiry));
        }
    }

    /// Correlates the typed response with the updated account, device and expiry in SESSION.
    fn confirm_wire_auth(&self, state: u8, body: &SessionState) -> Option<(PendingWireAuth, i64)> {
        if state != session_state::AUTHENTICATED {
            return None;
        }
        let mut pending = self.wire_auth.lock();
        let auth = pending.as_ref()?;
        let expiry = auth.expiry?;
        if body.account_ref == auth.account_ref
            && body.device_ref == auth.device_ref
            && body.session_expires_at_us == expiry
        {
            Some((pending.take()?, expiry))
        } else {
            None
        }
    }

    /// Updates cache authorization before publishing a new session state to callers.
    fn record_envelope_cache_identity(
        &self,
        state: u8,
        body: Option<&crate::wire2::control::SessionState>,
    ) {
        let identity = body
            .filter(|body| {
                matches!(state, session_state::AUTHENTICATED | session_state::RESUMED)
                    && !body.account_ref.is_empty()
                    && !body.device_ref.is_empty()
                    && self
                        .session_handle()
                        .is_some_and(|session| session.has_capability(MESSAGE_ENVELOPE_V2))
            })
            .and_then(|body| {
                Some((
                    self.app_id().ok()?,
                    body.account_ref.clone(),
                    body.device_ref.clone(),
                ))
            });
        let mut cache = self.envelope_cache.lock();
        if !cache.closed {
            cache.identity = identity;
        }
    }

    /// Recognizes server reasons that permit trying another bearer with the same authorization.
    fn retryable_bearer_error(reason: WireReason) -> bool {
        matches!(
            reason,
            WireReason::HsTimeout
                | WireReason::HsRateLimited
                | WireReason::RecNonceExhausted
                | WireReason::SlowConsumer
                | WireReason::ServerDraining
                | WireReason::IdleTimeout
        )
    }

    /// Drops network session state and retains authorization only for reconnectable bearer loss.
    fn bearer_failed(&self, error: &ProtocolError) {
        if matches!(error, ProtocolError::Wire(error) if !Self::retryable_bearer_error(error.reason))
        {
            self.close_envelope_cache();
        }
        self.detach_wire_session();
        self.wire_auth.lock().take();
        self.close_streams("connection error");
        self.update_connection_state(ConnectionState::Error(format!("Connection error: {error}")));
    }

    /// Captures the receive position before discarding the old Noise channel.
    fn detach_wire_session(&self) {
        let previous = self.session.lock().take();
        if let Some(handle) = previous {
            let push_seq = handle.session.lock().highest_push_seq();
            let mut resume_point = self.resume_point.lock();
            *resume_point = (*resume_point).max(push_seq);
        }
    }

    async fn ack_server_update_message(&self, msg_id: i64) {
        if msg_id <= 0 || msg_id & 3 != 0 {
            return;
        }
        use prost::Message as ProstMessage;
        let result = self
            .send_request(
                ApiMethodId::ApiMessagesMsgsack as i32,
                MessagesMsgsAckRequest {
                    msg_ids: vec![msg_id],
                }
                .encode_to_vec(),
                None,
            )
            .await;
        if let Err(error) = result {
            tracing::warn!(
                target: "im_protocol.client.message_client",
                msg_id,
                error = %error,
                "failed to send messages.msgsAck for server update"
            );
        }
    }

    /// 发送Ping消息 (wire2 PING; the server echoes ping_id and sent_at_us)
    pub async fn send_ping(&self) -> ProtocolResult<()> {
        let handle = self.require_ready("send ping")?;
        let now = crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .unwrap_or_default();
        let ping = WireMessage::new(
            Fields::Ping {
                ping_id: now.as_millis() as u64,
                sent_at_us: now.as_micros() as i64,
            },
            Vec::new(),
        );
        self.send_message(&handle, &ping, false).await?;
        self.state.write().last_ping_time = Some(crate::time::Instant::now());
        Ok(())
    }

    /// 检查Pong超时
    pub fn is_pong_timeout(&self) -> bool {
        let state = self.state.read();
        let last_ping = match state.last_ping_time {
            Some(time) => time,
            None => return false,
        };
        if let Some(last_pong) = state.last_pong_time {
            if last_pong >= last_ping {
                return false;
            }
        }
        last_ping.elapsed() > self.config.pong_timeout
    }

    /// 启动心跳定时器
    pub async fn heartbeat_loop(&self) -> ProtocolResult<()> {
        loop {
            sleep(self.config.ping_interval).await;
            let state = self.get_connection_state();
            if !matches!(
                state,
                ConnectionState::Authenticated | ConnectionState::Connected
            ) {
                continue;
            }
            if let Err(e) = self.send_ping().await {
                tracing::error!("Failed to send ping: {}", e);
                continue;
            }
            sleep(self.config.pong_timeout).await;
            if self.is_pong_timeout() {
                tracing::warn!("Pong timeout detected, connection may be unhealthy");
                self.update_connection_state(ConnectionState::Error("Pong timeout".to_string()));
                return Err(ProtocolError::InternalError(
                    "Pong timeout, connection unhealthy".to_string(),
                ));
            }
        }
    }

    /// 消息接收循环 (opens RECORDs, answers PINGs, sends cumulative PUSH_ACKs, dispatches messages)
    pub async fn receive_loop(&self) -> ProtocolResult<()> {
        const RECEIVE_IDLE_SLEEP: Duration = Duration::from_millis(5);
        loop {
            let step = {
                let mut conn = self.connection.lock().await;
                match conn.try_receive().await {
                    Ok(Some(bytes)) => match self.open_frame_locked(&mut *conn, &bytes).await {
                        Ok(messages) => Ok(Some(messages)),
                        Err(e) => Err(e),
                    },
                    Ok(None) => Ok(None),
                    Err(e) => Err(e),
                }
            };
            let messages = match step {
                Ok(m) => m,
                Err(e) => {
                    self.bearer_failed(&e);
                    return Err(e);
                }
            };
            if let Some(messages) = messages {
                if let Err(e) = self.handle_messages(messages).await {
                    if matches!(e, ProtocolError::Wire(_)) {
                        return Err(e);
                    }
                    tracing::error!("Failed to process incoming message: {}", e);
                }
            } else {
                sleep(RECEIVE_IDLE_SLEEP).await;
            }
            if let Err(error) = self.flush_push_ack().await {
                self.bearer_failed(&error);
                return Err(error);
            }
        }
    }

    async fn flush_push_ack(&self) -> ProtocolResult<()> {
        let Some(handle) = self.session_handle() else {
            return Ok(());
        };
        let ack = handle
            .session
            .lock()
            .push_ack_due(crate::time::Instant::now());
        if let Some(ack) = ack {
            self.send_message(&handle, &ack, false).await?;
        }
        Ok(())
    }

    fn calculate_backoff_duration(&self, attempt: usize) -> Duration {
        let base_millis = self.config.reconnect_backoff_base.as_millis() as u64;
        let max_millis = self.config.reconnect_backoff_max.as_millis() as u64;
        let backoff_millis = base_millis.saturating_mul(2u64.saturating_pow(attempt as u32));
        Duration::from_millis(std::cmp::min(backoff_millis, max_millis))
    }

    /// 尝试重连: backoff, then a full wire2 handshake on the (re-established) bearer. Sessions are never
    /// resumed from stored key material.
    pub async fn reconnect(&mut self) -> ProtocolResult<()> {
        let attempt = self.state.read().reconnect_attempts;
        if attempt >= self.config.reconnect_max_attempts {
            let error_msg = format!(
                "Max reconnection attempts ({}) reached",
                self.config.reconnect_max_attempts
            );
            self.update_connection_state(ConnectionState::Error(error_msg.clone()));
            return Err(ProtocolError::InternalError(error_msg));
        }
        self.update_connection_state(ConnectionState::Reconnecting);
        let backoff = self.calculate_backoff_duration(attempt);
        tracing::info!(
            "Reconnection attempt {} of {}, waiting {:?}",
            attempt + 1,
            self.config.reconnect_max_attempts,
            backoff
        );
        sleep(backoff).await;
        self.state.write().reconnect_attempts += 1;
        self.detach_wire_session();
        self.close_streams("connection replaced");
        self.wire_requests.lock().clear();
        self.start().await?;
        self.state.write().reconnect_attempts = 0;
        Ok(())
    }

    /// 启动MessageClient: wire2 Noise XK handshake against the server key pinned in `ClientConfig.wire` (never
    /// read from the environment).
    ///
    /// msg3 carries the credentials: the access token of `WireClientConfig.access_token` and, after a previous
    /// SESSION AUTHENTICATED/RESUMED, the single-use resume token plus the resume point. With credentials the
    /// call waits for the server's terminal SESSION (AUTHENTICATED/RESUMED → `Authenticated`; PENDING_AUTH →
    /// error with the server's reason). Without credentials the channel is secure and the state `Authenticated`
    /// means "device key proven"; user authorization then follows via `wire.Authenticate` or the control plane.
    pub async fn start(&self) -> ProtocolResult<()> {
        self.initialize_platform().await?;
        {
            let state = self.state.read();
            Self::require_open_transport(&state)?;
            self.envelope_cache.lock().closed = false;
        }
        self.update_connection_state(ConnectionState::Connecting);
        self.wire_auth.lock().take();
        let Some(mut wire) = self.config.wire.clone() else {
            let msg =
                "wire2 server key not configured (set ClientConfig.wire from the signed key-set)"
                    .to_string();
            self.update_connection_state(ConnectionState::Error(msg.clone()));
            return Err(ProtocolError::HandshakeFailed(msg));
        };
        wire.access_token = self
            .wire_access_token
            .lock()
            .as_ref()
            .map(|token| token.to_string());
        self.update_connection_state(ConnectionState::Authenticating);
        let (config, mut auth) = wire.handshake_config(self.static_private);
        if let Some(token) = self.resume_token.lock().take() {
            auth.resume_token = token;
            auth.last_acked_push_seq = std::mem::take(&mut *self.resume_point.lock());
        }
        let has_credentials = !auth.access_token.is_empty() || !auth.resume_token.is_empty();
        *self.last_session.lock() = None;
        let result = {
            let mut conn = self.connection.lock().await;
            client_handshake(&mut *conn, config, auth).await
        };
        let (endpoint, accept) = match result {
            Ok(ok) => ok,
            Err(e) => {
                if matches!(&e, ProtocolError::Wire(error) if !Self::retryable_bearer_error(error.reason))
                {
                    self.close_envelope_cache();
                }
                self.update_connection_state(ConnectionState::Error(format!(
                    "Handshake failed: {e}"
                )));
                return Err(e);
            }
        };
        let handle = endpoint.session().ok_or_else(|| {
            ProtocolError::HandshakeFailed("handshake finished without a session".to_string())
        })?;
        let device_id = device_id_for_static_key(&self.static_public_key());
        {
            let mut state = self.state.write();
            Self::require_open_transport(&state)?;
            *self.session.lock() = Some(handle);
            *self.server_accept.lock() = Some(accept);
            state.device_id.get_or_insert(device_id);
            state.session_id = Some(CLIENT_SESSION_ID);
        }
        self.update_connection_state(ConnectionState::Connected);
        if has_credentials {
            self.await_terminal_session().await?;
        } else {
            self.envelope_cache.lock().identity = None;
            self.update_connection_state(ConnectionState::Authenticated);
        }
        Self::require_open_transport(&self.state.read())?;
        tracing::info!(device_id, has_credentials, "wire2 channel established");
        Ok(())
    }

    /// Read records until the server's terminal SESSION after msg3 credentials (bounded by the RPC timeout).
    async fn await_terminal_session(&self) -> ProtocolResult<()> {
        let deadline = crate::time::Instant::now() + self.config.rpc_default_timeout;
        loop {
            let terminal = self
                .last_session
                .lock()
                .as_ref()
                .map(|(state, body)| (*state, body.clone()));
            match terminal {
                Some((session_state::AUTHENTICATED | session_state::RESUMED, _)) => return Ok(()),
                Some((session_state::PENDING_AUTH, body)) => {
                    let reason = body
                        .reason
                        .map(|r| r.safe_message)
                        .unwrap_or_else(|| "PENDING_AUTH".to_string());
                    let msg = format!("authentication rejected: {reason}");
                    self.update_connection_state(ConnectionState::Error(msg.clone()));
                    return Err(ProtocolError::HandshakeFailed(msg));
                }
                _ => {}
            }
            if crate::time::Instant::now() >= deadline {
                let msg = "no SESSION after msg3 credentials".to_string();
                self.update_connection_state(ConnectionState::Error(msg.clone()));
                return Err(ProtocolError::HandshakeFailed(msg));
            }
            let bytes = self.connection.lock().await.try_receive().await?;
            match bytes {
                Some(bytes) => self.process_incoming_message(&bytes).await?,
                None => sleep(Duration::from_millis(5)).await,
            }
        }
    }

    /// End every open server-stream call with an error (connection lost / replaced).
    fn close_streams(&self, why: &str) {
        for (_, tx) in self.streams.lock().drain() {
            let _ = tx.send(Err(ProtocolError::InternalError(format!(
                "stream aborted: {why}"
            ))));
        }
    }
}

/// Receiver of a server-stream call: one `Ok(ApiResponse)` per stream item, an `Err` for a wire ERROR; the
/// channel closes after END_STREAM.
pub type StreamResponses =
    tokio::sync::mpsc::UnboundedReceiver<ProtocolResult<crate::protocol::ApiResponse>>;

/// Observer of WAKEUP messages (wire2-spec §17): content-free hints telling the sync layer to call
/// `im.GetDifference` / `runtime.ListRunEvents`.
pub trait WakeupHandler: Send + Sync {
    /// Called once per WAKEUP with its reason (`control::wakeup_reason`) and decoded hint (default when absent).
    fn on_wakeup(&self, reason: u16, hint: &crate::wire2::control::WakeupHint);
}

/// An optional negotiated receiver for typed account PTS updates.
pub trait EnvelopePushHandler: Send + Sync {
    /// Returns true when the handler claimed the packet for account synchronization.
    fn on_envelope_push(
        &self,
        updates: &UkUpdates,
        app_id: i64,
        account_ref: String,
        device_ref: String,
    ) -> bool;
}

/// Fresh X25519 device static private key from the OS RNG.
pub fn random_static_key() -> [u8; 32] {
    use rand::RngCore;
    let mut key = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut key);
    key
}
#[cfg(test)]
mod tests {
    //! MessageClient over a real wire2 server endpoint (in-memory bearer). Replaces the retired ECDH/AES-IGE
    //! tests (session-key persistence/restoration, AES round trips): every connection now runs a full Noise XK
    //! handshake and no key material is stored.
    use super::*;
    use crate::client::{
        InMemoryClientStorage, InMemoryStateManager, ResponseCallback, UpdateHandler,
    };
    use crate::protocol::{api_response, ApiError, ApiResponse, UkUpdates};
    use crate::wire2::control::Status;
    use crate::wire2::keys::ServerKeySet;
    use crate::wire2::session::DefaultAcceptPolicy;
    use crate::wire2::{ServerEndpoint, ServerEvent, WireMessage};
    use prost::Message as _;
    use tokio::sync::mpsc;

    const SERVER_KEY: [u8; 32] = [0x41; 32];
    const CLIENT_KEY: [u8; 32] = [0x42; 32];

    /// In-memory bearer: one frame per message.
    struct Pipe {
        tx: mpsc::UnboundedSender<Vec<u8>>,
        rx: mpsc::UnboundedReceiver<Vec<u8>>,
    }

    #[async_trait::async_trait]
    impl Connection for Pipe {
        async fn send(&mut self, data: &[u8]) -> ProtocolResult<()> {
            self.tx
                .send(data.to_vec())
                .map_err(|_| ProtocolError::InternalError("pipe closed".into()))
        }
        async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
            self.rx
                .recv()
                .await
                .ok_or_else(|| ProtocolError::InternalError("pipe closed".into()))
        }
        async fn try_receive(&mut self) -> ProtocolResult<Option<Vec<u8>>> {
            match self.rx.try_recv() {
                Ok(v) => Ok(Some(v)),
                Err(mpsc::error::TryRecvError::Empty) => Ok(None),
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    Err(ProtocolError::InternalError("pipe closed".into()))
                }
            }
        }
        async fn close(&mut self) -> ProtocolResult<()> {
            Ok(())
        }
        fn is_connected(&self) -> bool {
            true
        }
        fn connection_id(&self) -> String {
            "pipe".into()
        }
        fn remote_addr(&self) -> Option<String> {
            None
        }
    }

    /// Test server: answers handshakes with SERVER_KEY, echoes REQUEST params as RESPONSE data (or an ERROR for
    /// method 999), records every inbound message, and sends injected messages / raw frames.
    struct TestServer {
        observed: mpsc::UnboundedReceiver<WireMessage>,
        inject: mpsc::UnboundedSender<WireMessage>,
        raw: mpsc::UnboundedSender<Vec<u8>>,
        static_keys: mpsc::UnboundedReceiver<[u8; 32]>,
        auths: mpsc::UnboundedReceiver<ClientAuth>,
    }

    type Client = MessageClient<Pipe, InMemoryClientStorage, InMemoryStateManager>;

    fn wire_config() -> WireClientConfig {
        let mut w = WireClientConfig::new(
            PinnedServerKey::from_public(x25519_public(&SERVER_KEY)),
            "app_test",
        );
        w.static_private_key = Some(CLIENT_KEY);
        w
    }

    fn client_with(config: ClientConfig) -> (Client, TestServer) {
        client_with_capabilities(config, Vec::new())
    }

    /// Runs the in-memory Wire2 peer with the supplied handshake policy across reconnects.
    fn client_with_capabilities(
        config: ClientConfig,
        capabilities: Vec<String>,
    ) -> (Client, TestServer) {
        let (c2s_tx, mut c2s_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let (s2c_tx, s2c_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let (obs_tx, observed) = mpsc::unbounded_channel();
        let (inject, mut inject_rx) = mpsc::unbounded_channel::<WireMessage>();
        let (raw, mut raw_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let (key_tx, static_keys) = mpsc::unbounded_channel();
        let (auth_tx, auths) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let keys = Arc::new(ServerKeySet::single_active(
                SERVER_KEY,
                crate::wire2::channel::now_us() - 1,
            ));
            let policy = Arc::new(DefaultAcceptPolicy {
                capabilities,
                ..Default::default()
            });
            let mut endpoint = ServerEndpoint::new(
                keys.clone(),
                policy.clone(),
                TransportKind::Wss,
                RekeyPolicy::default(),
            );
            let mut pending: Vec<WireMessage> = Vec::new();
            loop {
                tokio::select! {
                    frame = c2s_rx.recv() => {
                        let Some(frame) = frame else { break };
                        // a reconnect starts a new handshake on the same bearer: fresh endpoint per HS_INIT
                        if frame.get(3) == Some(&0x01) && endpoint.is_established() {
                            endpoint = ServerEndpoint::new(keys.clone(), policy.clone(), TransportKind::Wss, RekeyPolicy::default());
                        }
                        let (event, out) = match endpoint.on_frame(&frame, crate::wire2::channel::now_us()) {
                            Ok(step) => step,
                            Err(f) => {
                                if let Some(r) = f.reject_frame { let _ = s2c_tx.send(r); }
                                endpoint = ServerEndpoint::new(keys.clone(), policy.clone(), TransportKind::Wss, RekeyPolicy::default());
                                continue;
                            }
                        };
                        for f in out { let _ = s2c_tx.send(f); }
                        match event {
                            ServerEvent::Established { client_static, session, auth, .. } => {
                                let _ = key_tx.send(client_static);
                                let _ = auth_tx.send(auth.clone());
                                for reply in test_session_replies(&auth, &session) {
                                    for f in session.seal(&reply).unwrap() { let _ = s2c_tx.send(f); }
                                }
                                for msg in pending.drain(..) {
                                    let msg: WireMessage = msg;
                                    let frames = if msg.kind() == crate::wire2::MessageKind::Push {
                                        session.session.lock().seal_bytes(&msg.encode_unchecked_fields().unwrap()).unwrap()
                                    } else {
                                        session.seal(&msg).unwrap()
                                    };
                                    for f in frames { let _ = s2c_tx.send(f); }
                                }
                            }
                            ServerEvent::Messages(ms) => {
                                let handle = endpoint.session().unwrap();
                                for m in ms {
                                    if let Fields::Request { request_id, method_id, .. } = m.fields {
                                        if method_id == crate::wire2::auth::WIRE_AUTHENTICATE_METHOD_ID {
                                            let _ = obs_tx.send(m);
                                            continue;
                                        }
                                        let (_, req) = uk::decode_request(&m).unwrap();
                                        if method_id == STREAM_METHOD {
                                            handle.session.lock().begin_stream(request_id).unwrap();
                                            for (i, end) in [(1u8, false), (2, false), (3, false), (0, true)] {
                                                let result = (!end).then(|| api_response::Result::Data(vec![i]));
                                                let resp = ApiResponse { request_id: req.request_id, success: true, result, ..Default::default() };
                                                let mut item = uk::response_message(request_id, req.method_id, &resp);
                                                item.end_stream = end;
                                                for f in handle.seal(&item).unwrap() { let _ = s2c_tx.send(f); }
                                            }
                                            let _ = obs_tx.send(m);
                                            continue;
                                        }
                                        let reply = if method_id == 999 {
                                            crate::wire2::session::request_error(request_id, method_id, WireReason::ReqMethodUnknown, 0)
                                        } else {
                                            let resp = ApiResponse { request_id: req.request_id, success: true, result: Some(api_response::Result::Data(req.params.clone())), ..Default::default() };
                                            uk::response_message(request_id, req.method_id, &resp)
                                        };
                                        for f in handle.seal(&reply).unwrap() { let _ = s2c_tx.send(f); }
                                    }
                                    let _ = obs_tx.send(m);
                                }
                            }
                            ServerEvent::Offered { .. } => {}
                        }
                    }
                    msg = inject_rx.recv() => {
                        let Some(msg) = msg else { break };
                        if !endpoint.is_established() {
                            pending.push(msg);
                        } else if let Some(handle) = endpoint.session() {
                            let frames = if msg.kind() == crate::wire2::MessageKind::Push {
                                handle.session.lock().seal_bytes(&msg.encode_unchecked_fields().unwrap()).unwrap()
                            } else {
                                handle.seal(&msg).unwrap()
                            };
                            for f in frames { let _ = s2c_tx.send(f); }
                        }
                    }
                    frame = raw_rx.recv() => {
                        let Some(frame) = frame else { break };
                        let _ = s2c_tx.send(frame);
                    }
                }
            }
        });
        let client = MessageClient::new(
            Pipe {
                tx: c2s_tx,
                rx: s2c_rx,
            },
            Arc::new(InMemoryClientStorage::new()),
            Arc::new(InMemoryStateManager::new()),
            config,
        );
        (
            client,
            TestServer {
                observed,
                inject,
                raw,
                static_keys,
                auths,
            },
        )
    }

    /// Server-stream test method (host.SubscribeInvocation): 3 items then END_STREAM.
    const STREAM_METHOD: u32 = 0x0040_0003;
    const VALID_TOKEN: &str = "TEST-ONLY-valid-token";
    const RESUME_1: [u8; 32] = [0x51; 32];
    const RESUME_2: [u8; 32] = [0x52; 32];

    /// The active reader must apply the new SESSION before reporting a refreshed credential.
    #[tokio::test]
    async fn should_refresh_authenticated_wire2_without_replacing_session() {
        use crate::wire2::{
            auth::{authenticate_response_message, decode_authenticate_request, session_message},
            control::{AuthenticateResponse, SessionState},
        };

        let mut wire = wire_config();
        wire.access_token = Some(VALID_TOKEN.to_owned());
        let (client, mut peer) = client_with(ClientConfig {
            wire: Some(wire),
            ..ClientConfig::default()
        });
        let client = Arc::new(client);
        client.start().await.unwrap();
        let reader = tokio::spawn({
            let client = client.clone();
            async move { client.receive_loop().await }
        });
        let refresh = client.reauthenticate("valid-refresh-token");
        tokio::pin!(refresh);
        let message = tokio::select! {
            message = peer.observed.recv() => message.unwrap(),
            _ = &mut refresh => panic!("reauthentication completed without a Wire2 response"),
        };
        let (request_id, request) = decode_authenticate_request(&message).unwrap();
        assert!(request.access_token == "valid-refresh-token");
        assert_eq!(request.device_ref, "dev_test");
        assert!(matches!(
            client.reauthenticate("concurrent-refresh").await,
            Err(ProtocolError::InternalError(message)) if message == "Wire2 reauthentication is in progress"
        ));
        let renewed_expiry = 1_000_000;
        peer.inject
            .send(authenticate_response_message(
                request_id,
                &AuthenticateResponse {
                    account_ref: "acct_test".into(),
                    session_expires_at_us: renewed_expiry,
                },
            ))
            .unwrap();
        tokio::select! {
            _ = &mut refresh => panic!("reauthentication completed before SESSION"),
            _ = tokio::time::sleep(Duration::from_millis(25)) => {}
        }
        peer.inject
            .send(session_message(
                session_state::AUTHENTICATED,
                &SessionState {
                    account_ref: "acct_test".into(),
                    device_ref: "dev_test".into(),
                    session_expires_at_us: renewed_expiry,
                    resume_token: RESUME_2.to_vec(),
                    ..Default::default()
                },
            ))
            .unwrap();
        let expires = tokio::time::timeout(Duration::from_secs(3), &mut refresh)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(expires, renewed_expiry);
        assert_eq!(
            client.get_connection_state(),
            ConnectionState::Authenticated
        );
        assert!(client.resume_token.lock().as_deref() == Some(RESUME_2.as_slice()));
        assert!(client
            .wire_access_token
            .lock()
            .as_ref()
            .is_some_and(|token| token.as_str() == "valid-refresh-token"));
        assert!(peer.auths.try_recv().is_ok());
        assert!(peer.auths.try_recv().is_err());
        reader.abort();
    }

    /// SESSION replies of the test server to a msg3 `ClientAuth` (credential verification is the server
    /// adapter's job; this fixture accepts [`VALID_TOKEN`] and [`RESUME_1`]). Channels without credentials are
    /// authorized as before (device-key-only test server).
    fn test_session_replies(auth: &ClientAuth, session: &SessionHandle) -> Vec<WireMessage> {
        use crate::wire2::auth::{credentials_rejected, pending_auth_message, session_message};
        use crate::wire2::control::SessionState;
        let mut out = Vec::new();
        if !auth.resume_token.is_empty() {
            if auth.resume_token == RESUME_1 {
                session.set_authenticated(true);
                let body = SessionState {
                    account_ref: "acct_test".into(),
                    device_ref: "dev_test".into(),
                    resume_token: RESUME_2.to_vec(),
                    resume_ttl_ms: 300_000,
                    replay_from_push_seq: auth.last_acked_push_seq + 1,
                    ..Default::default()
                };
                out.push(session_message(session_state::RESUMED, &body));
                return out;
            }
            let reason = Some(Status {
                code: crate::wire2::control::error_code::AUTH_REQUIRED,
                safe_message: "RESUME_TOKEN_UNKNOWN".into(),
                ..Default::default()
            });
            out.push(session_message(
                session_state::RESUME_REJECTED,
                &SessionState {
                    reason,
                    ..Default::default()
                },
            ));
        }
        if auth.access_token == VALID_TOKEN {
            session.set_authenticated(true);
            let body = SessionState {
                account_ref: "acct_test".into(),
                device_ref: "dev_test".into(),
                resume_token: RESUME_1.to_vec(),
                resume_ttl_ms: 300_000,
                ..Default::default()
            };
            out.push(session_message(session_state::AUTHENTICATED, &body));
        } else if !auth.access_token.is_empty() {
            out.push(pending_auth_message(
                "dev_test",
                Some(credentials_rejected()),
            ));
        } else if auth.resume_token.is_empty() {
            session.set_authenticated(true);
        }
        out
    }

    fn wired() -> (Client, TestServer) {
        client_with(ClientConfig {
            wire: Some(wire_config()),
            ..ClientConfig::default()
        })
    }

    /// Pump inbound frames through the client until `cond` holds (bounded).
    async fn pump_until(client: &Client, mut cond: impl FnMut() -> bool) {
        for _ in 0..400 {
            if cond() {
                return;
            }
            let bytes = client.connection.lock().await.try_receive().await.unwrap();
            match bytes {
                Some(b) => {
                    let _ = client.process_incoming_message(&b).await;
                }
                None => tokio::time::sleep(Duration::from_millis(5)).await,
            }
        }
        panic!("condition not reached");
    }

    struct Flag(Arc<Mutex<Option<Result<Vec<u8>, (i32, String)>>>>);
    impl ResponseCallback for Flag {
        fn on_success(&self, response: &ApiResponse) {
            if let Some(api_response::Result::Data(d)) = &response.result {
                *self.0.lock() = Some(Ok(d.clone()));
            }
        }
        fn on_error(&self, error: &ApiError) {
            *self.0.lock() = Some(Err((error.code, error.message.clone())));
        }
        fn on_timeout(&self) {}
    }

    #[test]
    fn new_client_is_disconnected_without_identity() {
        let storage = Arc::new(InMemoryClientStorage::new());
        let (tx, _rx1) = mpsc::unbounded_channel();
        let (_tx2, rx) = mpsc::unbounded_channel();
        let client: Client = MessageClient::new(
            Pipe { tx, rx },
            Arc::clone(&storage),
            Arc::new(InMemoryStateManager::new()),
            ClientConfig::default(),
        );
        assert_eq!(client.get_device_id(), None);
        assert_eq!(client.get_connection_state(), ConnectionState::Disconnected);
        assert!(Arc::ptr_eq(client.storage(), &storage));
        assert_eq!(client.rpc_client().pending_count().unwrap(), 0);
        assert!(client.session_handle().is_none());
    }

    #[test]
    fn default_config_uses_wire2_keepalive_and_backoff() {
        let config = ClientConfig::default();
        assert_eq!(config.ping_interval, Duration::from_secs(25));
        assert_eq!(config.pong_timeout, Duration::from_secs(10));
        assert_eq!(config.reconnect_max_attempts, 10);
        assert_eq!(config.reconnect_backoff_base, Duration::from_millis(500));
        assert_eq!(config.reconnect_backoff_max, Duration::from_secs(30));
        assert_eq!(config.rpc_default_timeout, Duration::from_secs(30));
        assert!(config.wire.is_none());
    }

    #[tokio::test]
    async fn backoff_doubles_up_to_the_ceiling() {
        let (client, _s) = wired();
        assert_eq!(
            client.calculate_backoff_duration(0),
            Duration::from_millis(500)
        );
        assert_eq!(client.calculate_backoff_duration(3), Duration::from_secs(4));
        assert_eq!(
            client.calculate_backoff_duration(30),
            Duration::from_secs(30)
        );
    }

    #[tokio::test]
    async fn start_without_a_pinned_server_key_fails_closed() {
        std::env::remove_var(SERVER_PUBKEY_ENV);
        let (mut client, _s) = client_with(ClientConfig::default());
        let seen = Arc::new(Mutex::new(Vec::new()));
        struct Rec(Arc<Mutex<Vec<(ConnectionState, ConnectionState)>>>);
        impl ConnectionStateHandler for Rec {
            fn on_state_change(&self, old: ConnectionState, new: ConnectionState) {
                self.0.lock().push((old, new));
            }
        }
        client.register_connection_state_handler(Box::new(Rec(Arc::clone(&seen))));
        let err = client.start().await.unwrap_err();
        assert!(matches!(err, ProtocolError::HandshakeFailed(_)), "{err}");
        let calls = seen.lock().clone();
        assert_eq!(
            calls[0],
            (ConnectionState::Disconnected, ConnectionState::Connecting)
        );
        assert!(matches!(
            client.get_connection_state(),
            ConnectionState::Error(_)
        ));
        assert!(
            client.send_request(1, vec![], None).await.is_err(),
            "no plaintext fallback"
        );
    }

    #[tokio::test]
    async fn start_runs_noise_xk_and_binds_the_device_key() {
        let (client, mut server) = wired();
        client.start().await.unwrap();
        assert_eq!(
            client.get_connection_state(),
            ConnectionState::Authenticated
        );
        assert_eq!(
            server.static_keys.recv().await.unwrap(),
            x25519_public(&CLIENT_KEY),
            "server learns the device static key in msg3"
        );
        assert_eq!(
            client.get_device_id(),
            Some(device_id_for_static_key(&x25519_public(&CLIENT_KEY)))
        );
        let accept = client.server_accept().unwrap();
        assert_eq!(accept.ping_interval_ms, 25_000);
        let session = client.authenticated_session().await.unwrap();
        assert_eq!(
            session,
            AuthenticatedSession {
                device_id: client.get_device_id().unwrap(),
                session_id: CLIENT_SESSION_ID
            }
        );
    }

    /// A SESSION delivered by a reader already in flight cannot reopen a retired transport.
    #[tokio::test]
    async fn should_ignore_buffered_session_when_transport_has_closed() {
        let mut wire = wire_config();
        wire.access_token = Some(VALID_TOKEN.into());
        let (client, _server) = client_with(ClientConfig {
            wire: Some(wire),
            ..ClientConfig::default()
        });
        client.start().await.unwrap();
        assert!(client.resume_token().is_some());
        client.retire_transport();

        let delayed = crate::wire2::auth::session_message(
            session_state::AUTHENTICATED,
            &SessionState {
                account_ref: "acct_test".into(),
                device_ref: "dev_test".into(),
                resume_token: RESUME_2.to_vec(),
                ..Default::default()
            },
        );
        client.handle_session_state(session_state::AUTHENTICATED, &delayed);

        assert_eq!(client.get_connection_state(), ConnectionState::Disconnected);
        assert_eq!(client.resume_token(), None);
        assert!(client.authenticated_account_device_refs().is_none());
        assert!(client.start().await.is_err());
        assert_eq!(client.get_connection_state(), ConnectionState::Disconnected);
    }

    #[tokio::test]
    async fn wrong_pinned_key_is_rejected_with_hs_unknown_key_id() {
        let mut w = wire_config();
        w.server_key = PinnedServerKey::from_public(x25519_public(&[0x77; 32]));
        let (client, _s) = client_with(ClientConfig {
            wire: Some(w),
            ..ClientConfig::default()
        });
        match client.start().await {
            Err(ProtocolError::Wire(e)) => assert_eq!(e.reason, WireReason::HsUnknownKeyId),
            other => panic!("expected HS_UNKNOWN_KEY_ID, got {other:?}"),
        }
        assert!(matches!(
            client.get_connection_state(),
            ConnectionState::Error(_)
        ));
    }

    #[tokio::test]
    async fn request_travels_in_an_aead_record_and_the_response_completes_the_callback() {
        let (client, mut server) = wired();
        client.start().await.unwrap();
        let got = Arc::new(Mutex::new(None));
        let api_id = client
            .send_request(
                ApiMethodId::ApiMessagesSendmessage as i32,
                vec![1, 2, 3],
                Some(Box::new(Flag(Arc::clone(&got)))),
            )
            .await
            .unwrap();
        let seen = server.observed.recv().await.unwrap();
        assert_eq!(
            seen.fields,
            Fields::Request {
                request_id: 1,
                method_id: 0x545c_d15a,
                deadline_ms: 30_000
            }
        );
        let (_, req) = uk::decode_request(&seen).unwrap();
        assert_eq!(req.request_id, api_id);
        pump_until(&client, || got.lock().is_some()).await;
        assert_eq!(got.lock().clone(), Some(Ok(vec![1, 2, 3])));
        assert_eq!(client.rpc_client().pending_count().unwrap(), 0);
    }

    #[tokio::test]
    async fn wire_error_completes_the_pending_callback_with_the_catalog_code() {
        let (client, _server) = wired();
        client.start().await.unwrap();
        let got = Arc::new(Mutex::new(None));
        client
            .send_request(999, vec![], Some(Box::new(Flag(Arc::clone(&got)))))
            .await
            .unwrap();
        pump_until(&client, || got.lock().is_some()).await;
        assert_eq!(
            got.lock().clone(),
            Some(Err((
                crate::wire2::control::error_code::METHOD_NOT_SUPPORTED,
                "REQ_METHOD_UNKNOWN".to_string()
            )))
        );
    }

    #[tokio::test]
    async fn push_reaches_update_handlers_and_l1_msg_id_is_acked_by_msgs_ack() {
        struct Count(Arc<Mutex<usize>>);
        impl UpdateHandler for Count {
            fn handle(&self, _u: &UkUpdates) -> ProtocolResult<()> {
                *self.0.lock() += 1;
                Ok(())
            }
        }
        let (client, mut server) = wired();
        client.start().await.unwrap();
        let count = Arc::new(Mutex::new(0));
        client
            .update_processor()
            .write()
            .register_handler(Box::new(Count(Arc::clone(&count))));
        let updates = UkUpdates {
            kind: Some(crate::protocol::uk_updates::Kind::Updates(
                Default::default(),
            )),
        };
        let mut push = uk::push_message(&updates);
        push.ext.push(crate::wire2::message::Ext {
            ext_type: uk::EXT_UK_MSG_ID,
            value: 4096i64.to_be_bytes().to_vec(),
        });
        server.inject.send(push).unwrap();
        pump_until(&client, || *count.lock() == 1).await;
        let ack = server.observed.recv().await.unwrap();
        let (_, req) = uk::decode_request(&ack).unwrap();
        assert_eq!(req.method_id, ApiMethodId::ApiMessagesMsgsack as i32);
        assert_eq!(
            MessagesMsgsAckRequest::decode(req.params.as_slice())
                .unwrap()
                .msg_ids,
            vec![4096]
        );
    }

    #[tokio::test]
    async fn receive_loop_sends_a_cumulative_push_ack() {
        let (client, mut server) = wired();
        client.start().await.unwrap();
        let client = Arc::new(client);
        let looping = Arc::clone(&client);
        let task = tokio::spawn(async move { looping.receive_loop().await });
        let updates = UkUpdates {
            kind: Some(crate::protocol::uk_updates::Kind::Updates(
                Default::default(),
            )),
        };
        server.inject.send(uk::push_message(&updates)).unwrap();
        // PUSH_ACK is consumed by the server session (transport-level); observe the client's ack cursor
        let deadline = crate::time::Instant::now() + Duration::from_secs(3);
        loop {
            if client
                .session_handle()
                .map(|h| h.session.lock().acked_push_seq_sent())
                == Some(1)
            {
                break;
            }
            assert!(
                crate::time::Instant::now() < deadline,
                "cumulative PUSH_ACK not sent within 3 s"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            server.observed.try_recv().is_err(),
            "PUSH_ACK is not an RPC"
        );
        task.abort();
    }

    #[tokio::test]
    async fn json_control_text_is_a_protocol_violation() {
        // wire2-spec §2: only binary wire2 frames are protocol input (replaces `gateway_json_control_text_is_ignored`,
        // which encoded the retired JSON text auth/control channel next to wire2).
        let (client, _server) = wired();
        client.start().await.unwrap();
        let err = client
            .process_incoming_message(br#"{"type":"protocol_error","message":"x"}"#)
            .await
            .unwrap_err();
        assert!(
            matches!(err, ProtocolError::Wire(ref e) if e.reason == WireReason::WireUnexpectedFrame),
            "{err}"
        );
        assert!(client.open_inbound_frame(b"[1]").await.is_err());
    }

    #[tokio::test]
    async fn start_never_reads_the_server_key_from_the_environment() {
        std::env::set_var(SERVER_PUBKEY_ENV, hex::encode(x25519_public(&SERVER_KEY)));
        let (client, _s) = client_with(ClientConfig::default());
        let err = client.start().await.unwrap_err();
        std::env::remove_var(SERVER_PUBKEY_ENV);
        assert!(
            matches!(err, ProtocolError::HandshakeFailed(_)),
            "ClientConfig.wire is the only key source: {err}"
        );
    }

    fn wired_with_token(token: &str) -> (Client, TestServer) {
        let mut w = wire_config();
        w.access_token = Some(token.to_string());
        client_with(ClientConfig {
            wire: Some(w),
            ..ClientConfig::default()
        })
    }

    /// Retains authorization through a fresh bearer, replaces its scope and honors revocation.
    #[tokio::test]
    async fn retains_envelope_cache_identity_until_the_scope_changes_or_is_revoked() {
        use crate::wire2::{auth::session_message, control::SessionState};

        let mut wire = wire_config();
        wire.access_token = Some(VALID_TOKEN.into());
        wire.capabilities.push(MESSAGE_ENVELOPE_V2.into());
        let (mut client, server) = client_with_capabilities(
            ClientConfig {
                wire: Some(wire),
                ..Default::default()
            },
            vec![MESSAGE_ENVELOPE_V2.into()],
        );
        client.set_app_id(91).unwrap();
        assert!(client.envelope_cache_identity().is_none());
        client.start().await.unwrap();
        let original = Some((91, "acct_test".into(), "dev_test".into()));
        assert_eq!(client.envelope_cache_identity(), original);

        client.bearer_failed(&ProtocolError::InternalError("fixture bearer loss".into()));
        assert!(client.authenticated_account_device_refs().is_none());
        assert_eq!(client.envelope_cache_identity(), original);
        client.reconnect().await.unwrap();
        assert_eq!(client.envelope_cache_identity(), original);

        let replacement = SessionState {
            account_ref: "acct_replaced".into(),
            device_ref: "dev_replaced".into(),
            ..Default::default()
        };
        server
            .inject
            .send(session_message(session_state::AUTHENTICATED, &replacement))
            .unwrap();
        pump_until(&client, || {
            client.envelope_cache_identity()
                == Some((91, "acct_replaced".into(), "dev_replaced".into()))
        })
        .await;
        server
            .inject
            .send(session_message(
                session_state::REVOKED,
                &SessionState::default(),
            ))
            .unwrap();
        pump_until(&client, || {
            matches!(client.get_connection_state(), ConnectionState::Error(_))
        })
        .await;
        assert!(client.envelope_cache_identity().is_none());
    }

    #[tokio::test]
    async fn access_token_travels_in_msg3_and_start_waits_for_session_authenticated() {
        let (client, mut server) = wired_with_token(VALID_TOKEN);
        tokio::time::timeout(Duration::from_secs(3), client.start())
            .await
            .expect("start completes")
            .unwrap();
        let auth = server.auths.recv().await.unwrap();
        assert_eq!(
            auth.access_token, VALID_TOKEN,
            "the token is only sent inside the forward-secret msg3"
        );
        assert!(auth.resume_token.is_empty());
        assert_eq!(
            client.get_connection_state(),
            ConnectionState::Authenticated
        );
        assert_eq!(
            client.resume_token(),
            Some(RESUME_1.to_vec()),
            "SESSION(AUTHENTICATED) hands out a resume token"
        );
        assert!(client
            .session_handle()
            .unwrap()
            .session
            .lock()
            .is_authenticated());
    }

    #[tokio::test]
    async fn rejected_access_token_fails_start_with_the_session_reason() {
        let (client, _server) = wired_with_token("TEST-ONLY-expired");
        let err = tokio::time::timeout(Duration::from_secs(3), client.start())
            .await
            .expect("start completes")
            .unwrap_err();
        assert!(err.to_string().contains("CREDENTIALS_REJECTED"), "{err}");
        assert!(matches!(
            client.get_connection_state(),
            ConnectionState::Error(_)
        ));
        assert!(client.resume_token().is_none());
    }

    #[tokio::test]
    async fn reconnect_presents_the_resume_token_and_accepts_session_resumed() {
        let (mut client, mut server) = wired_with_token(VALID_TOKEN);
        client.start().await.unwrap();
        server.auths.recv().await.unwrap();
        let updates = UkUpdates {
            kind: Some(crate::protocol::uk_updates::Kind::Updates(
                Default::default(),
            )),
        };
        server.inject.send(uk::push_message(&updates)).unwrap();
        server.inject.send(uk::push_message(&updates)).unwrap();
        pump_until(&client, || {
            client
                .session_handle()
                .map(|h| h.session.lock().highest_push_seq())
                == Some(2)
        })
        .await;
        client.reconnect().await.unwrap();
        let auth = server.auths.recv().await.unwrap();
        assert_eq!(
            auth.resume_token,
            RESUME_1.to_vec(),
            "msg3 carries the single-use resume token"
        );
        assert_eq!(auth.last_acked_push_seq, 2, "and the resume point");
        assert_eq!(
            client.get_connection_state(),
            ConnectionState::Authenticated
        );
        assert_eq!(
            client.resume_token(),
            Some(RESUME_2.to_vec()),
            "the token rotates on every resume"
        );
    }

    /// A replacement with a different account must authenticate without the previous token.
    #[tokio::test]
    async fn should_keep_transferred_resume_state_within_the_verified_account() {
        let mut wire = wire_config();
        wire.access_token = Some(VALID_TOKEN.into());
        wire.capabilities.push(MESSAGE_ENVELOPE_V2.into());
        let config = ClientConfig {
            wire: Some(wire),
            ..Default::default()
        };
        let make_client =
            || client_with_capabilities(config.clone(), vec![MESSAGE_ENVELOPE_V2.into()]);
        let (first, first_peer) = make_client();
        first.set_app_id(42).unwrap();
        first.start().await.unwrap();
        let resume = first.retire_transport_for_reconnect().unwrap();
        assert!(first.envelope_cache_identity().is_none());
        assert!(first.resume_token().is_none());

        let (replacement, mut peer) = make_client();
        replacement.set_app_id(42).unwrap();
        replacement.offer_wire_resume(resume, "acct_other", "dev_test");
        replacement.start().await.unwrap();
        let auth = peer.auths.recv().await.unwrap();
        assert!(auth.resume_token.is_empty());
        assert!(auth.access_token == VALID_TOKEN);
        drop(first_peer);
    }

    /// An application suspend preserves its verified cache only until final retirement.
    #[tokio::test]
    async fn should_retire_application_bearer_without_revoking_its_local_cache() {
        let mut wire = wire_config();
        wire.access_token = Some(VALID_TOKEN.into());
        wire.capabilities.push(MESSAGE_ENVELOPE_V2.into());
        let (client, _peer) = client_with_capabilities(
            ClientConfig {
                wire: Some(wire),
                ..Default::default()
            },
            vec![MESSAGE_ENVELOPE_V2.into()],
        );
        client.set_app_id(42).unwrap();
        client.start().await.unwrap();
        let identity = client.envelope_cache_identity().unwrap();
        assert!(client.retire_application_transport(false).is_none());
        assert_eq!(client.envelope_cache_identity(), Some(identity));
        assert!(client.authenticated_account_device_refs().is_none());
        assert!(client.resume_token().is_none());

        client.retire_transport();
        assert!(client.envelope_cache_identity().is_none());
    }

    /// An orderly server drain preserves acknowledged PUSH progress in the next msg3.
    #[tokio::test]
    async fn should_preserve_acknowledged_push_progress_when_the_server_drains() {
        use crate::wire2::session::{defaults::PUSH_ACK_EVERY, goaway};

        let (mut client, mut server) = wired_with_token(VALID_TOKEN);
        client.start().await.unwrap();
        server.auths.recv().await.unwrap();
        let updates = UkUpdates {
            kind: Some(crate::protocol::uk_updates::Kind::Updates(
                Default::default(),
            )),
        };
        for _ in 0..PUSH_ACK_EVERY {
            server.inject.send(uk::push_message(&updates)).unwrap();
        }
        let channel = client.session_handle().unwrap();
        pump_until(&client, || {
            channel.session.lock().highest_push_seq() == PUSH_ACK_EVERY
        })
        .await;
        client.flush_push_ack().await.unwrap();
        assert_eq!(channel.session.lock().acked_push_seq_sent(), PUSH_ACK_EVERY);

        server
            .inject
            .send(goaway(WireReason::ServerDraining, 1, 0))
            .unwrap();
        let result = tokio::time::timeout(Duration::from_secs(3), client.receive_loop())
            .await
            .unwrap();
        assert!(
            matches!(result, Err(ProtocolError::Wire(error)) if error.reason == WireReason::ServerDraining)
        );
        assert!(client.session_handle().is_none());
        client.reconnect().await.unwrap();

        let resumed = server.auths.recv().await.unwrap();
        assert_eq!(resumed.resume_token, RESUME_1);
        assert_eq!(resumed.last_acked_push_seq, PUSH_ACK_EVERY);
        assert_eq!(client.resume_token(), Some(RESUME_2.to_vec()));
    }

    /// Keeps each observer event while coalescing only persistent-sync reasons for account catch-up.
    #[tokio::test]
    async fn wakeup_reaches_the_registered_handler_with_its_hint() {
        use futures::FutureExt;

        struct Rec(Arc<Mutex<Vec<(u16, crate::wire2::control::WakeupHint)>>>);
        impl WakeupHandler for Rec {
            fn on_wakeup(&self, reason: u16, hint: &crate::wire2::control::WakeupHint) {
                self.0.lock().push((reason, hint.clone()));
            }
        }
        let (client, server) = wired();
        client.start().await.unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        client.register_wakeup_handler(Box::new(Rec(Arc::clone(&seen))));
        let hint = crate::wire2::control::WakeupHint {
            stream_ref: "ustr_test".into(),
            stream_epoch: 3,
            head_pts: 1 << 40,
        };
        let wakeup = WireMessage::new(
            Fields::Wakeup {
                reason: crate::wire2::control::wakeup_reason::STREAM_ADVANCED,
            },
            hint.encode_to_vec(),
        );
        server.inject.send(wakeup).unwrap();
        server
            .inject
            .send(WireMessage::new(
                Fields::Wakeup {
                    reason: crate::wire2::control::wakeup_reason::PUSH_OVERFLOW,
                },
                Vec::new(),
            ))
            .unwrap();
        pump_until(&client, || seen.lock().len() == 2).await;
        {
            let seen = seen.lock();
            assert_eq!(seen[0], (1, hint));
            assert_eq!(seen[1].0, 2);
            assert_eq!(
                seen[1].1,
                crate::wire2::control::WakeupHint::default(),
                "a WAKEUP without body yields an empty hint"
            );
        }
        assert_eq!(client.wait_for_sync_wakeup().now_or_never(), Some(()));
        assert_eq!(client.wait_for_sync_wakeup().now_or_never(), None);

        server
            .inject
            .send(WireMessage::new(
                Fields::Wakeup {
                    reason: wakeup_reason::RUN_EVENT_AVAILABLE,
                },
                Vec::new(),
            ))
            .unwrap();
        pump_until(&client, || seen.lock().len() == 3).await;
        assert_eq!(seen.lock()[2].0, wakeup_reason::RUN_EVENT_AVAILABLE);
        assert_eq!(client.wait_for_sync_wakeup().now_or_never(), None);

        server
            .inject
            .send(WireMessage::new(
                Fields::Wakeup {
                    reason: wakeup_reason::RESYNC_REQUIRED,
                },
                Vec::new(),
            ))
            .unwrap();
        pump_until(&client, || seen.lock().len() == 4).await;
        assert_eq!(client.wait_for_sync_wakeup().now_or_never(), Some(()));
    }

    #[tokio::test]
    async fn server_stream_items_arrive_in_order_until_end_stream() {
        let (client, _server) = wired();
        client.start().await.unwrap();
        let request = crate::protocol::ApiRequest {
            request_id: 77,
            method_id: STREAM_METHOD as i32,
            ..Default::default()
        };
        let mut items = client.send_stream_request(request).await.unwrap();
        let mut got = Vec::new();
        let collect = async {
            loop {
                tokio::select! {
                    item = items.recv() => match item {
                        Some(r) => got.push(r.unwrap()),
                        None => break,
                    },
                    _ = tokio::time::sleep(Duration::from_millis(5)) => {
                        let next = client.connection.lock().await.try_receive().await.unwrap();
                        if let Some(b) = next {
                            client.process_incoming_message(&b).await.unwrap();
                        }
                    }
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(3), collect)
            .await
            .expect("stream ends with END_STREAM");
        let data: Vec<Vec<u8>> = got
            .iter()
            .map(|r| match &r.result {
                Some(api_response::Result::Data(d)) => d.clone(),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(
            data,
            vec![vec![1], vec![2], vec![3]],
            "END_STREAM without data is a pure terminator"
        );
        assert_eq!(
            client.rpc_client().pending_count().unwrap(),
            0,
            "stream calls never wait in the unary table"
        );
    }

    #[tokio::test]
    async fn tampered_record_is_fatal_and_ends_the_receive_loop() {
        let (client, server) = wired();
        client.start().await.unwrap();
        let mut forged = crate::wire2::frame::encode_frame(
            crate::wire2::frame::FrameType::Record,
            &[],
            &[0u8; 40],
        )
        .unwrap();
        forged[20] ^= 1;
        server.raw.send(forged).unwrap();
        let err = tokio::time::timeout(Duration::from_secs(3), client.receive_loop())
            .await
            .unwrap()
            .unwrap_err();
        assert!(
            matches!(err, ProtocolError::Wire(ref e) if e.reason == WireReason::RecDecryptFailed),
            "{err}"
        );
        assert!(client.session_handle().is_none());
        assert!(matches!(
            client.get_connection_state(),
            ConnectionState::Error(_)
        ));
    }

    #[tokio::test]
    async fn legacy_mcav_frames_from_the_server_are_rejected() {
        let (client, server) = wired();
        client.start().await.unwrap();
        server
            .raw
            .send(hex::decode("4d4341560001000000000004000000040000000100000000").unwrap())
            .unwrap();
        let err = tokio::time::timeout(Duration::from_secs(3), client.receive_loop())
            .await
            .unwrap()
            .unwrap_err();
        assert!(
            matches!(err, ProtocolError::Wire(ref e) if e.reason == WireReason::WireLegacyMcav),
            "{err}"
        );
    }

    #[tokio::test]
    async fn ping_is_echoed_and_marks_the_connection_healthy() {
        let (client, mut server) = wired();
        client.start().await.unwrap();
        client.send_ping().await.unwrap();
        assert!(
            server.observed.try_recv().is_err(),
            "PING is answered by the server session, not surfaced"
        );
        pump_until(&client, || client.state.read().last_pong_time.is_some()).await;
        assert!(!client.is_pong_timeout());
    }

    #[tokio::test]
    async fn restore_pre_authenticated_session_binds_identity_without_key_material() {
        let (client, _server) = wired();
        client
            .restore_pre_authenticated_session(52005, 62005)
            .await
            .unwrap();
        assert_eq!(client.get_device_id(), Some(52005));
        assert_eq!(
            client.authenticated_session().await.unwrap(),
            AuthenticatedSession {
                device_id: 52005,
                session_id: 62005
            }
        );
        assert!(client
            .session_handle()
            .unwrap()
            .session
            .lock()
            .is_authenticated());
        assert!(
            client.storage().get_session_key(1).await.unwrap().is_none(),
            "no traffic key is persisted"
        );
        assert!(client
            .restore_pre_authenticated_session(0, 1)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn reconnect_performs_a_fresh_handshake_with_new_keys() {
        let (mut client, mut server) = wired();
        client.start().await.unwrap();
        let first = client
            .session_handle()
            .unwrap()
            .session
            .lock()
            .handshake_hash()
            .to_vec();
        server.static_keys.recv().await.unwrap();
        client.reconnect().await.unwrap();
        server.static_keys.recv().await.unwrap();
        let second = client
            .session_handle()
            .unwrap()
            .session
            .lock()
            .handshake_hash()
            .to_vec();
        assert_ne!(
            first, second,
            "every connection derives new keys (no resumption from stored keys)"
        );
        assert_eq!(
            client.get_connection_state(),
            ConnectionState::Authenticated
        );
    }

    #[tokio::test]
    async fn goaway_clears_the_session_and_surfaces_the_reason() {
        let (client, server) = wired();
        client.start().await.unwrap();
        server
            .inject
            .send(crate::wire2::session::goaway(
                WireReason::ServerDraining,
                2_000,
                0,
            ))
            .unwrap();
        let err = tokio::time::timeout(Duration::from_secs(3), client.receive_loop())
            .await
            .unwrap()
            .unwrap_err();
        assert!(
            matches!(err, ProtocolError::Wire(ref e) if e.reason == WireReason::ServerDraining),
            "{err}"
        );
        assert!(client.session_handle().is_none());
    }

    #[tokio::test]
    async fn session_revoked_clears_identity() {
        let (client, server) = wired();
        client.start().await.unwrap();
        let body = crate::wire2::control::SessionState {
            reason: Some(Status::for_reason(WireReason::SessionRevoked)),
            ..Default::default()
        };
        server
            .inject
            .send(WireMessage::new(
                Fields::Session {
                    state: session_state::REVOKED,
                },
                body.encode_to_vec(),
            ))
            .unwrap();
        pump_until(&client, || {
            matches!(client.get_connection_state(), ConnectionState::Error(_))
        })
        .await;
        assert_eq!(client.get_device_id(), None);
    }
}
