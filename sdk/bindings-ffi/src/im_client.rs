//! Native host entry point for an authenticated Wire2 IM session.

use crate::error::{FfiResult, SdkError};
use crate::messaging::{map_channel_session_error, resolve_protocol_ws_url};
use crate::runtime::InstanceRuntime;
use im_protocol::client::ClientConfig;
use im_protocol::wire2::{channel::now_us, control::MESSAGE_ENVELOPE_V2};
use mp_sdk_core::errors::{Result as ProtocolResult, SdkError as ProtocolError};
use mp_sdk_core::group_channel_session::{ProtocolClientRpcTransport, SessionRpcTransport};
use mp_sdk_core::im::credentials::{ImCredentialProvider, ImDeviceSigner};
use mp_sdk_core::im::outbox::{AppOutboxStatus, NativeImOutbox};
#[cfg(feature = "host")]
use mp_sdk_core::im::session::AppImSession;
use mp_sdk_core::im_protocol_adapter::ProtocolClientRuntime;
use mp_sdk_core::platform_adapter::TransportType;
use mp_sdk_core::transport_manager::TransportConfig;
use mp_sdk_core::updates::{UpdatesConfig, UpdatesStorageBackend, UpdatesStorageFactory};
use mp_sdk_core::wire2_config::Wire2Settings;
use mp_sdk_core::{PushTokenProvider, SdkApi};
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;
use zeroize::Zeroizing;

pub use mp_sdk_core::im::ImEncryption;

#[cfg(feature = "host")]
mod history;
#[cfg(feature = "host")]
pub use history::{ImHistoryMessage, ImHistoryPage, ImHistoryQuery};

/// Failure to open an explicitly configured platform IM session.
#[derive(Debug, thiserror::Error)]
pub enum PlatformImOpenError {
    /// The requested encryption mode is unavailable in this SDK.
    #[error("application IM encryption mode is unavailable ({code})")]
    EncryptionUnavailable { code: i32 },
    /// The PLAIN session could not be opened.
    #[error(transparent)]
    OpenFailed { reason: SdkError },
    /// Auth rejected the platform credential request.
    #[error("platform IM credentials rejected (code {})", failure.code)]
    PlatformRejected { failure: PlatformRequestFailure },
}

/// The platform request's error record at the native boundary.
pub struct PlatformRequestFailure {
    /// Numeric catalog code.
    pub code: i32,
    /// Localization key supplied by the platform or the catalog.
    pub error_key: String,
    /// Server message for display.
    pub display_message: String,
    /// Identifier used to correlate the failed request with server logs.
    pub request_id: Option<String>,
    /// Catalog retryable flag, separate from replay safety.
    pub retryable: bool,
    /// Structured platform details serialized as JSON.
    pub details_json: Option<String>,
    /// Catalog recovery behavior, R0 through R4.
    pub retry_class: String,
}

impl std::fmt::Debug for PlatformRequestFailure {
    /// Reports error classification without printing response contents.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PlatformRequestFailure")
            .field("code", &self.code)
            .field("retry_class", &self.retry_class)
            .finish_non_exhaustive()
    }
}

impl From<mp_sdk_core::SdkError> for PlatformImOpenError {
    /// Preserves the platform response while retaining the legacy class for local errors.
    fn from(error: mp_sdk_core::SdkError) -> Self {
        match error {
            mp_sdk_core::SdkError::Platform(error) => Self::PlatformRejected {
                failure: PlatformRequestFailure {
                    code: error.code,
                    error_key: error.error_key,
                    display_message: error.message,
                    request_id: error.request_id,
                    retryable: error.retryable,
                    details_json: error.details.as_ref().map(serde_json::Value::to_string),
                    retry_class: error.retry_class.as_str().into(),
                },
            },
            error => Self::OpenFailed {
                reason: error.into(),
            },
        }
    }
}

/// Notification provider and environment used by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImPushTokenProvider {
    Apns,
    ApnsSandbox,
    Fcm,
    Harmony,
}

impl From<ImPushTokenProvider> for PushTokenProvider {
    /// Convert the exported channel to the core registration provider.
    fn from(provider: ImPushTokenProvider) -> Self {
        match provider {
            ImPushTokenProvider::Apns => Self::Apns,
            ImPushTokenProvider::ApnsSandbox => Self::ApnsSandbox,
            ImPushTokenProvider::Fcm => Self::Fcm,
            ImPushTokenProvider::Harmony => Self::Harmony,
        }
    }
}

/// The outcome of a queued native host submission.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ImSendState {
    /// The message has been committed locally.
    Queued,
    /// The gateway committed the message and the receipt has been stored.
    Sent,
    /// The gateway permanently rejected the message.
    Rejected,
}

/// A persisted native host receipt with complete Wire2 positions.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImSendStatus {
    /// Current delivery state.
    pub state: ImSendState,
    /// Canonical sequence returned by a successful send.
    pub conv_seq: Option<i64>,
    /// Wire2 deduplication key from the stored receipt.
    pub random_id: Option<i64>,
    /// PTS returned by a successful send.
    pub pts: Option<i64>,
    /// Server timestamp in milliseconds returned by a successful send.
    pub sent_at_ms: Option<i64>,
    /// Server error code for a rejected entry.
    pub rejection_code: Option<i32>,
}

/// Records which authority owns the account session for this native host.
enum HostImAuthorization {
    Wire2,
    Platform,
}

struct HostImSession {
    authorization: HostImAuthorization,
    runtime: ProtocolClientRuntime,
    api: SdkApi,
    authority: Vec<String>,
}

/// Platform-keystore signer for a bound IM device.
pub trait PlatformImDeviceSigner: Send + Sync {
    /// Returns the 64-byte Ed25519 signature for the canonical proof.
    fn sign_im_device_proof(&self, input: Vec<u8>) -> FfiResult<Vec<u8>>;
}

struct HostDeviceSigner(Arc<dyn PlatformImDeviceSigner>);

#[async_trait::async_trait]
impl ImDeviceSigner for HostDeviceSigner {
    /// Calls the platform keystore on a blocking worker so the Wire2 reader can keep running.
    async fn sign(&self, input: &[u8]) -> mp_sdk_core::errors::Result<[u8; 64]> {
        use mp_sdk_core::errors::SdkError as CoreError;

        let signer = self.0.clone();
        let input = input.to_vec();
        let signature = tokio::task::spawn_blocking(move || signer.sign_im_device_proof(input))
            .await
            .map_err(|_| CoreError::InternalError("IM device signer task failed".into()))?
            .map_err(|_| CoreError::Auth("host IM device signer refused the proof".into()))?;
        signature
            .try_into()
            .map_err(|_| CoreError::Auth("invalid host IM device signature length".into()))
    }
}

/// A host-owned IM session for one app and authenticated device.
pub struct ImClient {
    backend: ImBackend,
    runtime: InstanceRuntime,
}

enum ImBackend {
    Standalone(Arc<Mutex<HostImState>>),
    #[cfg(feature = "host")]
    Bound(Arc<AppImSession>),
}

#[derive(Default)]
struct HostImState {
    session: Option<HostImSession>,
    outbox: Option<(String, Arc<NativeImOutbox>)>,
}

impl ImClient {
    /// Allocates a native handle before the connection is opened.
    pub(crate) fn new_instance() -> FfiResult<Self> {
        Ok(Self {
            backend: ImBackend::Standalone(Arc::new(Mutex::new(HostImState::default()))),
            runtime: InstanceRuntime::try_new()?,
        })
    }

    /// Uses the channel and outbox owned by the admitted application.
    #[cfg(feature = "host")]
    pub(crate) fn bound(session: Arc<AppImSession>, runtime: InstanceRuntime) -> Self {
        Self {
            backend: ImBackend::Bound(session),
            runtime,
        }
    }

    /// Returns standalone state for operations that own an independent IM session.
    fn standalone_state(&self) -> FfiResult<&Arc<Mutex<HostImState>>> {
        match &self.backend {
            ImBackend::Standalone(state) => Ok(state),
            #[cfg(feature = "host")]
            ImBackend::Bound(_) => Err(SdkError::FeatureNotSupported),
        }
    }

    /// Returns the executor used by this handle.
    pub(crate) fn executor(&self) -> &tokio::runtime::Handle {
        self.runtime.executor()
    }

    /// Keeps the executor alive through a native completion callback.
    #[cfg(feature = "legacy-client")]
    pub(crate) fn runtime(&self) -> &InstanceRuntime {
        &self.runtime
    }

    /// Opens this authenticated host's persistent queue.
    pub async fn configure_outbox(&self, storage_root: String) -> FfiResult<()> {
        let mut state = self.standalone_state()?.lock().await;
        if let Some((root, _)) = &state.outbox {
            return if root == &storage_root {
                Ok(())
            } else {
                Err(SdkError::AlreadyExists)
            };
        }
        let session = state.session.as_ref().ok_or(SdkError::NotInitialized)?;
        let authority: Vec<_> = session.authority.iter().map(String::as_str).collect();
        let outbox = NativeImOutbox::attach(
            &session.runtime,
            self.executor().clone(),
            storage_root.clone().into(),
            &authority,
        )
        .await?;
        state.outbox = Some((storage_root, outbox));
        Ok(())
    }

    /// Persists a native host's PLAIN text submission.
    pub async fn send(
        &self,
        conversation: String,
        client_message_id: String,
        text: String,
    ) -> FfiResult<()> {
        let id = Uuid::parse_str(&client_message_id).map_err(|_| SdkError::InvalidInput)?;
        let result = match &self.backend {
            ImBackend::Standalone(state) => {
                let state = state.lock().await;
                let (_, outbox) = state.outbox.as_ref().ok_or(SdkError::NotInitialized)?;
                outbox.queue_text(&conversation, id, text).await
            }
            #[cfg(feature = "host")]
            ImBackend::Bound(session) => session.queue_text(&conversation, id, text).await,
        };
        result.map_err(|error| {
            if matches!(error, mp_sdk_core::SdkError::Api { code: 409, .. }) {
                crate::error::set_last_error_detail(error.to_string());
                SdkError::AlreadyExists
            } else {
                error.into()
            }
        })
    }

    /// Reads the current status of a queued host submission.
    pub async fn send_status(&self, client_message_id: String) -> FfiResult<Option<ImSendStatus>> {
        let id = Uuid::parse_str(&client_message_id).map_err(|_| SdkError::InvalidInput)?;
        let status = match &self.backend {
            ImBackend::Standalone(state) => {
                let state = state.lock().await;
                let (_, outbox) = state.outbox.as_ref().ok_or(SdkError::NotInitialized)?;
                outbox.status(id).await?
            }
            #[cfg(feature = "host")]
            ImBackend::Bound(session) => session.outbox_status(id).await?,
        };
        status.map(ImSendStatus::from_core).transpose()
    }

    /// Returns the Wire2 account only while the admitted application remains valid.
    #[cfg(feature = "host")]
    pub fn user_id(&self) -> FfiResult<i64> {
        let ImBackend::Bound(session) = &self.backend else {
            return Err(SdkError::FeatureNotSupported);
        };
        Ok(session.user_id()?)
    }

    /// Reads a verified history page for the current bound account, including cached pages offline.
    #[cfg(feature = "host")]
    pub async fn history(
        &self,
        conversation: String,
        query: ImHistoryQuery,
    ) -> FfiResult<ImHistoryPage> {
        let ImBackend::Bound(session) = &self.backend else {
            return Err(SdkError::FeatureNotSupported);
        };
        let request = query.into_request(session.private_conversation(&conversation)?)?;
        let session = session.clone();
        let page = self
            .runtime
            .run_local(move || async move { session.history(request).await })
            .await??;
        self.runtime.run_blocking(move || page.try_into()).await?
    }

    /// Disconnects the native socket and retains local access.
    pub async fn disconnect(&self) -> FfiResult<()> {
        #[cfg(feature = "host")]
        if let ImBackend::Bound(session) = &self.backend {
            let session = session.clone();
            return Ok(self
                .runtime
                .run_local_to_completion(move || async move { session.disconnect().await })
                .await??);
        }
        let mut state = self.standalone_state()?.lock().await;
        let Some(session) = state.session.take() else {
            return Ok(());
        };
        self.runtime
            .run_to_completion(async move { session.runtime.disconnect().await })
            .await?
            .map_err(map_channel_session_error)
    }

    /// Opens IM from platform authorization using the host's enrolled device signer.
    ///
    /// The SDK exchanges the authorization, connects to Auth's WSS endpoint and renews its
    /// Wire2 session for the lifetime of this handle.
    pub async fn from_platform(
        auth_origin: String,
        wire_app_ref: String,
        device_session: String,
        app_access_token: Option<String>,
        noise_private_key: Vec<u8>,
        device_signer: Arc<dyn PlatformImDeviceSigner>,
    ) -> FfiResult<Self> {
        let device_session = Zeroizing::new(device_session);
        let app_access_token = app_access_token.map(Zeroizing::new);
        let noise_private_key = Zeroizing::new(noise_private_key);
        Self::dispatch_platform_open(
            auth_origin,
            wire_app_ref,
            device_session,
            app_access_token,
            noise_private_key,
            device_signer,
        )
        .await?
        .map_err(map_channel_session_error)
    }

    /// Starts credential exchange and completes once on the new instance's executor.
    #[cfg(feature = "legacy-client")]
    pub(crate) fn start_platform_open(
        auth_origin: String,
        wire_app_ref: String,
        device_session: Zeroizing<String>,
        app_access_token: Option<Zeroizing<String>>,
        noise_key: Zeroizing<[u8; 32]>,
        device_signer: Arc<dyn PlatformImDeviceSigner>,
        finish: impl FnOnce(FfiResult<Self>) + Send + 'static,
    ) -> FfiResult<()> {
        let client = Self::new_instance()?;
        let owner = client.runtime.clone();
        let executor = client.executor().clone();
        let open = executor.spawn(client.open_platform(
            auth_origin,
            wire_app_ref,
            device_session,
            app_access_token,
            noise_key,
            device_signer,
        ));
        executor.spawn(async move {
            let _owner = owner;
            let result = open.await.unwrap_or_else(|error| {
                tracing::error!(%error, "platform IM constructor worker failed");
                Err(ProtocolError::InternalError(
                    "platform IM constructor worker failed".into(),
                ))
            });
            finish(result.map_err(map_channel_session_error));
        });
        Ok(())
    }

    /// Validates the private key before launching any work on the native runtime.
    fn platform_noise_key(key: &[u8]) -> FfiResult<Zeroizing<[u8; 32]>> {
        <[u8; 32]>::try_from(key)
            .map(Zeroizing::new)
            .map_err(|_| SdkError::InvalidInput)
    }

    /// Runs platform credential exchange without flattening the runtime's error return.
    async fn dispatch_platform_open(
        auth_origin: String,
        wire_app_ref: String,
        device_session: Zeroizing<String>,
        app_access_token: Option<Zeroizing<String>>,
        noise_private_key: Zeroizing<Vec<u8>>,
        device_signer: Arc<dyn PlatformImDeviceSigner>,
    ) -> FfiResult<ProtocolResult<Self>> {
        let noise_key = Self::platform_noise_key(&noise_private_key)?;
        let client = Self::new_instance()?;
        let runtime = client.runtime.clone();
        runtime
            .run(client.open_platform(
                auth_origin,
                wire_app_ref,
                device_session,
                app_access_token,
                noise_key,
                device_signer,
            ))
            .await
    }

    /// Exchanges platform credentials on the runtime that owns the Wire2 connection.
    async fn open_platform(
        self,
        auth_origin: String,
        wire_app_ref: String,
        mut device_session: Zeroizing<String>,
        mut app_access_token: Option<Zeroizing<String>>,
        noise_key: Zeroizing<[u8; 32]>,
        device_signer: Arc<dyn PlatformImDeviceSigner>,
    ) -> ProtocolResult<Self> {
        let provider = ImCredentialProvider::new(&auth_origin)?;
        let authority = reqwest::Url::parse(&auth_origin)
            .map_err(|_| ProtocolError::invalid_input("invalid IM authorization origin"))?
            .origin()
            .ascii_serialization();
        let (runtime, _renewals) = provider
            .connect(
                &wire_app_ref,
                std::mem::take(&mut *device_session),
                app_access_token
                    .as_mut()
                    .map(|token| std::mem::take(&mut **token)),
                *noise_key,
                HostDeviceSigner(device_signer),
            )
            .await?;
        let api = match runtime.app_id() {
            Ok(app_id) => create_memory_im_api(&runtime, app_id).await,
            Err(error) => Err(error),
        };
        match api {
            Ok(api) => Ok(self.connected(
                runtime,
                api,
                vec!["platform".into(), authority, wire_app_ref],
                HostImAuthorization::Platform,
            )),
            Err(error) => {
                if runtime.disconnect().await.is_err() {
                    tracing::debug!("native platform IM transport already closing");
                }
                Err(error)
            }
        }
    }

    /// Opens a platform IM session using an explicit encryption mode.
    pub async fn from_platform_with_encryption(
        auth_origin: String,
        wire_app_ref: String,
        device_session: String,
        app_access_token: Option<String>,
        noise_private_key: Vec<u8>,
        device_signer: Arc<dyn PlatformImDeviceSigner>,
        encryption: ImEncryption,
    ) -> Result<Self, PlatformImOpenError> {
        let device_session = Zeroizing::new(device_session);
        let app_access_token = app_access_token.map(Zeroizing::new);
        let noise_private_key = Zeroizing::new(noise_private_key);
        encryption.check_supported().map_err(|error| {
            PlatformImOpenError::EncryptionUnavailable {
                code: error.error_code(),
            }
        })?;
        Self::dispatch_platform_open(
            auth_origin,
            wire_app_ref,
            device_session,
            app_access_token,
            noise_private_key,
            device_signer,
        )
        .await
        .map_err(|reason| PlatformImOpenError::OpenFailed { reason })?
        .map_err(|error| match error {
            ProtocolError::Platform(error) => mp_sdk_core::SdkError::from(error).into(),
            other => PlatformImOpenError::OpenFailed {
                reason: map_channel_session_error(other),
            },
        })
    }

    /// Open a Wire2 session with the host's device key and server trust settings.
    pub async fn create(
        app_id: i64,
        server_url: String,
        credentials_json: String,
    ) -> FfiResult<Self> {
        let credentials_json = Zeroizing::new(credentials_json);
        Self::new_instance()?
            .open_wire2_on_runtime(app_id, server_url, credentials_json)
            .await
    }

    /// Connects using copied Wire2 credentials on the allocated instance's executor.
    pub(crate) async fn open_wire2_on_runtime(
        self,
        app_id: i64,
        server_url: String,
        credentials_json: Zeroizing<String>,
    ) -> FfiResult<Self> {
        if app_id <= 0 {
            return Err(SdkError::InvalidInput);
        }
        let url = resolve_protocol_ws_url(&server_url)?;
        let credentials =
            serde_json::from_str(&credentials_json).map_err(|_| SdkError::InvalidInput)?;
        let settings =
            Wire2Settings::from_auth_json(&credentials).map_err(map_channel_session_error)?;
        if settings.access_token.is_none() {
            return Err(SdkError::AuthenticationError);
        }
        let mut wire = settings
            .wire_client_config(now_us())
            .map_err(map_channel_session_error)?;
        wire.capabilities.push(MESSAGE_ENVELOPE_V2.into());
        let executor = self.runtime.clone();
        let result = executor
            .run(async move {
                let runtime = ProtocolClientRuntime::connect_with_client_config(
                    TransportConfig {
                        server_url: url.clone(),
                        preferred_transport: Some(TransportType::WebSocket),
                        ..Default::default()
                    },
                    ClientConfig {
                        wire: Some(wire),
                        ..Default::default()
                    },
                )
                .await?;
                runtime.set_app_id(app_id)?;
                let started = runtime.client().start().await;
                let transport = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
                if started.is_err() || transport.envelope_sync_scope().is_none() {
                    if runtime.disconnect().await.is_err() {
                        tracing::debug!(app_id, "failed IM connection already closing");
                    }
                    return Err(ProtocolError::auth(
                        "native IM authorization was unavailable",
                    ));
                }
                let api = match create_memory_im_api(&runtime, app_id).await {
                    Ok(api) => api,
                    Err(error) => {
                        if runtime.disconnect().await.is_err() {
                            tracing::debug!(app_id, "native IM transport already closing");
                        }
                        return Err(error);
                    }
                };
                runtime.start_receive_loop();
                tracing::debug!(app_id, "native IM session connected");
                Ok(self.connected(
                    runtime,
                    api,
                    vec!["wire2".into(), url],
                    HostImAuthorization::Wire2,
                ))
            })
            .await?;
        result.map_err(map_channel_session_error)
    }

    /// Creates a host handle scoped to the authority that established its connection.
    fn connected(
        mut self,
        runtime: ProtocolClientRuntime,
        api: SdkApi,
        authority: Vec<String>,
        authorization: HostImAuthorization,
    ) -> Self {
        let state = match &mut self.backend {
            ImBackend::Standalone(state) => state,
            #[cfg(feature = "host")]
            ImBackend::Bound(_) => unreachable!("only standalone clients own their connections"),
        };
        Arc::get_mut(state)
            .expect("unpublished native IM session")
            .get_mut()
            .session = Some(HostImSession {
            authorization,
            runtime,
            api,
            authority,
        });
        self
    }

    /// Register or replace the notification token for this host device.
    pub async fn register_push_token(
        &self,
        provider: ImPushTokenProvider,
        token: String,
    ) -> FfiResult<()> {
        #[cfg(feature = "host")]
        if let ImBackend::Bound(session) = &self.backend {
            let session = session.clone();
            return Ok(self
                .runtime
                .run_local_to_completion(move || async move {
                    session.register_push_token(provider.into(), token).await
                })
                .await??);
        }
        let state = self.standalone_state()?.clone();
        let result = self
            .runtime
            .run_local_to_completion(move || async move {
                let state = state.lock().await;
                let session = state.session.as_ref().ok_or(SdkError::NotInitialized)?;
                Ok::<_, SdkError>(
                    session
                        .api
                        .register_host_push_token(provider.into(), token)
                        .await,
                )
            })
            .await??;
        result.map_err(map_channel_session_error)
    }

    /// Detach only this account's device relations before invalidating the session.
    pub async fn on_host_logout(&self) -> FfiResult<()> {
        let state = self.standalone_state()?.clone();
        let result = self
            .runtime
            .run_local_to_completion(move || async move {
                let mut state = state.lock().await;
                if let Some(current) = state.session.as_ref() {
                    match current.authorization {
                        HostImAuthorization::Wire2 => current.api.logout_host_account().await,
                        HostImAuthorization::Platform => {
                            current.api.unregister_current_device_push_tokens().await
                        }
                    }?;
                }
                state.outbox.take();
                if let Some(current) = state.session.take() {
                    current.runtime.disconnect().await?;
                }
                Ok(())
            })
            .await?;
        result.map_err(map_channel_session_error)
    }
}

impl Drop for ImClient {
    /// Release the transport when a host drops the handle without logging out.
    fn drop(&mut self) {
        let Ok(state) = self.standalone_state().cloned() else {
            return;
        };
        let owner = self.runtime.clone();
        self.executor().spawn(async move {
            let _owner = owner;
            let session = state.lock().await.session.take();
            if let Some(session) = session {
                match tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    session.runtime.disconnect(),
                )
                .await
                {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        tracing::debug!(%error, "native IM transport already closing")
                    }
                    Err(_) => tracing::warn!("native IM disconnect deadline expired"),
                }
            }
        });
    }
}

impl ImSendStatus {
    /// Projects a committed result or a status that has no server key yet.
    fn from_core(status: AppOutboxStatus) -> FfiResult<Self> {
        let mut result = Self {
            state: ImSendState::Queued,
            conv_seq: None,
            random_id: None,
            pts: None,
            sent_at_ms: None,
            rejection_code: None,
        };
        match status {
            AppOutboxStatus::Queued => {}
            AppOutboxStatus::Rejected { code } => {
                result.state = ImSendState::Rejected;
                result.rejection_code = Some(code);
            }
            AppOutboxStatus::Sent(receipt) => {
                let key = receipt.key.ok_or(SdkError::StorageError)?;
                result.state = ImSendState::Sent;
                result.conv_seq = Some(key.conv_seq);
                result.random_id = Some(key.random_id);
                result.pts = Some(receipt.pts);
                result.sent_at_ms = Some(receipt.date_ms);
            }
        }
        Ok(result)
    }
}

/// Builds the legacy host API and its v2 account sync manager on the same transport.
async fn create_memory_im_api(
    runtime: &ProtocolClientRuntime,
    app_id: i64,
) -> mp_sdk_core::errors::Result<SdkApi> {
    let storage = tokio::task::spawn_blocking(move || {
        UpdatesStorageFactory::create(&UpdatesStorageBackend::Memory, app_id)
    })
    .await
    .map_err(|_| ProtocolError::InternalError("native IM storage worker failed".into()))??;
    let transport = Arc::new(ProtocolClientRpcTransport::from_runtime(runtime));
    let current_user_id = transport
        .envelope_sync_scope()
        .and_then(|scope| scope.account_user_id());
    let config = UpdatesConfig {
        current_user_id,
        ..Default::default()
    };
    Ok(SdkApi::with_updates_runtime(storage, transport, &config).with_app_id(app_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct UnexpectedSigner;

    impl PlatformImDeviceSigner for UnexpectedSigner {
        /// The reserved mode must fail before any host proof is requested.
        fn sign_im_device_proof(&self, _input: Vec<u8>) -> FfiResult<Vec<u8>> {
            panic!("the SDK requested a signature for an unsupported encryption mode")
        }
    }

    struct FixtureSigner;

    impl PlatformImDeviceSigner for FixtureSigner {
        /// Supplies a correctly sized proof to the rejection-only Auth fixture.
        fn sign_im_device_proof(&self, _: Vec<u8>) -> FfiResult<Vec<u8>> {
            Ok(vec![7; 64])
        }
    }

    /// Retains catalog recovery fields from a real HTTP rejection at the native IM entry point.
    #[tokio::test]
    async fn should_expose_native_im_credential_rejection_details() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            time::Duration,
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let auth_origin = format!("http://{}", listener.local_addr().unwrap());
        let peer = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = BufReader::new(&mut socket);
            let mut line = String::new();
            request.read_line(&mut line).unwrap();
            assert_eq!(line, "POST /oauth2/im:credentials HTTP/1.1\r\n");
            loop {
                line.clear();
                assert_ne!(request.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
            }
            let body = r#"{"error":"slow_down","error_description":"wait before retrying",
                "request_id":"native-im-fixture","details":{"quota":"credential_exchange"}}"#;
            write!(socket, "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });

        let error = ImClient::from_platform_with_encryption(
            auth_origin,
            "app_test".into(),
            format!("mpdv_{}", "A".repeat(43)),
            None,
            vec![9; 32],
            Arc::new(FixtureSigner),
            ImEncryption::Plain,
        )
        .await
        .err()
        .unwrap();
        peer.join().unwrap();
        let mut encoded = Vec::new();
        <PlatformImOpenError as uniffi::Lower<crate::UniFfiTag>>::write(error, &mut encoded);
        let decoded = <PlatformImOpenError as uniffi::Lift<crate::UniFfiTag>>::try_read(
            &mut encoded.as_slice(),
        )
        .unwrap();
        let PlatformImOpenError::PlatformRejected { failure } = decoded else {
            panic!("IM credential rejection lost its platform error record: {decoded}");
        };
        assert_eq!(failure.code, 1005);
        assert_eq!(failure.error_key, "error.rate_limited");
        assert_eq!(failure.display_message, "wait before retrying");
        assert_eq!(failure.request_id.as_deref(), Some("native-im-fixture"));
        assert_eq!(
            failure.details_json.as_deref(),
            Some(r#"{"quota":"credential_exchange"}"#)
        );
        assert_eq!(failure.retry_class, "R2");
        assert!(failure.retryable);
    }

    /// Rejects the reserved mode before inspecting host credentials.
    #[tokio::test]
    async fn should_reject_native_platform_e2ee_before_requesting_a_signature() {
        assert!(matches!(
            ImClient::from_platform_with_encryption(
                "https://auth.example.test".into(),
                "app_test".into(),
                "mpdv_test".into(),
                None,
                Vec::new(),
                Arc::new(UnexpectedSigner),
                ImEncryption::E2ee,
            )
            .await,
            Err(PlatformImOpenError::EncryptionUnavailable { code: 9012 }),
        ));
    }

    /// A native host must supply a positive app before any connection is opened.
    #[tokio::test]
    async fn should_reject_invalid_native_im_app_before_connecting() {
        assert!(matches!(
            ImClient::create(0, "ws://127.0.0.1:1/ws".into(), "{}".into()).await,
            Err(crate::error::SdkError::InvalidInput),
        ));
    }

    /// Native handles use independent executors and dropping one keeps the other available.
    #[tokio::test]
    async fn should_isolate_native_im_instance_executors() {
        let first = ImClient::new_instance().unwrap();
        let second = ImClient::new_instance().unwrap();
        assert_ne!(first.executor().id(), second.executor().id());
        let (started, ready) = tokio::sync::oneshot::channel();
        let worker = first.executor().spawn(async {
            started.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        ready.await.unwrap();
        drop(first);
        assert!(worker.await.unwrap_err().is_cancelled());
        assert_eq!(second.executor().spawn(async { 42 }).await.unwrap(), 42);
    }

    /// A foreign task receives the normal state error when the host is disconnected.
    #[tokio::test]
    async fn should_access_native_im_session_from_a_foreign_executor() {
        let client = ImClient::new_instance().unwrap();
        assert!(matches!(
            client
                .register_push_token(ImPushTokenProvider::Fcm, "fixture-token".into())
                .await,
            Err(SdkError::NotInitialized)
        ));
        client.on_host_logout().await.unwrap();
    }

    /// The platform factory reports origin validation failures before requesting a signature.
    #[tokio::test]
    async fn should_return_platform_open_errors_to_foreign_callers() {
        let result = ImClient::from_platform(
            "invalid-origin".into(),
            "app_test".into(),
            "mpdv_test".into(),
            None,
            vec![0; 32],
            Arc::new(UnexpectedSigner),
        )
        .await;
        assert!(matches!(result, Err(SdkError::InvalidInput)));
        assert!(crate::error::last_error_detail()
            .unwrap()
            .contains("require an HTTPS Auth origin"));
        crate::error::clear_last_error_detail();
    }

    /// The compatibility completion callback receives the platform validation failure.
    #[cfg(feature = "legacy-client")]
    #[tokio::test]
    async fn should_return_platform_open_errors_to_legacy_callback() {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        ImClient::start_platform_open(
            "invalid-origin".into(),
            "app_test".into(),
            Zeroizing::new("mpdv_test".into()),
            None,
            Zeroizing::new([0; 32]),
            Arc::new(UnexpectedSigner),
            move |result| {
                let _ = sender.send(result);
            },
        )
        .unwrap();
        let callback = tokio::time::timeout(std::time::Duration::from_secs(3), receiver)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(callback, Err(SdkError::InvalidInput)));
    }
}
