//! Platform OAuth credential exchange for the Wire2 client.

use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use super::adapter::{FileProtocolRuntime, ProtocolClientRuntime, ReaderTask};
use super::transport::manager::TransportConfig;
use crate::config::FileTransferConnectionConfig;
use crate::errors::{Result, SdkError};
use crate::platform_adapter::TransportType;
use crate::platform_error::{read_envelope, EnvelopeError};
use crate::platform_http::{SDK_VERSION, SDK_VERSION_HEADER};
use im_protocol::{
    client::{ClientConfig, WireClientConfig},
    time::Instant,
    wire2::{
        control::{BASIC_GROUP_DIALOGS_V1, MESSAGE_ENVELOPE_V2},
        keys::{x25519_public, PinnedServerKey},
    },
};
use mp_contract::{MethodSpec, OauthImCredentials, OauthImCredentialsResponse};
use mp_kernel::{
    ids::{OpaqueToken, TokenPrefix},
    im_device_proof::signing_input,
};
use tokio::sync::watch;
use url::Url;
use zeroize::Zeroizing;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const RENEWAL_LEAD_SECONDS: u64 = 120;
const MAX_CREDENTIAL_LIFETIME_SECONDS: u64 = 900;

/// Signs a fresh proof with the platform device key held by the host.
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
pub trait ImDeviceSigner: Send + Sync {
    /// Signs the canonical proof without exporting the device private key.
    async fn sign(&self, input: &[u8]) -> Result<[u8; 64]>;
}

/// Coordinates credential exchange with the platform Auth endpoint.
#[derive(Clone)]
pub struct ImCredentialProvider {
    endpoint: Url,
    expected_gateway: Option<Url>,
    #[cfg(not(target_arch = "wasm32"))]
    http: reqwest::Client,
}

/// Server-issued credentials paired with the device's proven Noise key.
pub struct ImCredentials {
    /// Public WSS endpoint announced by Auth.
    pub endpoint: Url,
    /// Protocol application selected by the platform session.
    pub app_id: i64,
    /// Protocol account selected by the platform session.
    pub user_id: i64,
    /// Platform-derived protocol device ID.
    pub device_id: i64,
    /// Optional certificate for the platform device where P2P is enabled.
    pub device_certificate: Option<String>,
    lifetime: Duration,
    requested_at: Instant,
    server_key: PinnedServerKey,
    noise_private_key: Zeroizing<[u8; 32]>,
    protocol_token: Zeroizing<String>,
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) type CredentialExchange = Pin<Box<dyn Future<Output = Result<ImCredentials>> + Send>>;
#[cfg(target_arch = "wasm32")]
pub(crate) type CredentialExchange = Pin<Box<dyn Future<Output = Result<ImCredentials>>>>;

impl ImCredentialProvider {
    /// Opens a platform-authorized Wire2 session and starts automatic renewal.
    ///
    /// The host supplies the gateway App reference, bound device session and enrolled device
    /// signer. The WSS endpoint, fixed server key and protocol scope come from Auth. The returned
    /// runtime owns its reader and renewal task, which stop when the host disconnects.
    pub async fn connect(
        &self,
        app_ref: &str,
        device_session: String,
        access_token: Option<String>,
        noise_private_key: [u8; 32],
        signer: impl ImDeviceSigner + 'static,
    ) -> Result<(ProtocolClientRuntime, watch::Receiver<Option<i64>>)> {
        let exchange = self.fixed_exchange(device_session, access_token, noise_private_key, signer);
        self.connect_with_exchange(app_ref, exchange, None, None, None)
            .await
    }

    /// Registers this platform device as a relay-only call endpoint.
    #[cfg(feature = "p2p")]
    pub async fn register_wire2_relay_call_endpoint(
        &self,
        device_session: &str,
        access_token: Option<&str>,
        noise_private_key: &[u8; 32],
        signer: &impl ImDeviceSigner,
        runtime: &ProtocolClientRuntime,
    ) -> Result<crate::p2p::Wire2RelayCallEndpoint> {
        let (directory, certificate) = self
            .certified_call_directory(
                device_session,
                access_token,
                noise_private_key,
                signer,
                runtime,
            )
            .await?;
        let endpoint_id = uuid::Uuid::now_v7().to_string();
        let signature = signer.sign(endpoint_id.as_bytes()).await?;
        directory
            .register_relay_endpoint(endpoint_id, certificate, signature)
            .await
    }

    /// Publishes a signed X25519 key using fresh Auth credentials for the current Wire2 device.
    #[cfg(feature = "p2p")]
    pub async fn publish_wire2_call_device_key(
        &self,
        device_session: &str,
        access_token: Option<&str>,
        noise_private_key: &[u8; 32],
        signer: &impl ImDeviceSigner,
        runtime: &ProtocolClientRuntime,
        publication: crate::p2p::Wire2CallKeyPublication,
    ) -> Result<bool> {
        let (directory, certificate) = self
            .certified_call_directory(
                device_session,
                access_token,
                noise_private_key,
                signer,
                runtime,
            )
            .await?;
        directory.publish_device_key(publication, certificate).await
    }

    /// Fetches a certificate without letting an Auth exchange switch the original Wire2 connection.
    #[cfg(feature = "p2p")]
    async fn certified_call_directory(
        &self,
        device_session: &str,
        access_token: Option<&str>,
        noise_private_key: &[u8; 32],
        signer: &impl ImDeviceSigner,
        runtime: &ProtocolClientRuntime,
    ) -> Result<(crate::p2p::Wire2CallDirectory, String)> {
        use super::{
            group::AccountSession,
            session_rpc::{ProtocolClientRpcTransport, SessionRpcTransport},
        };

        let account = ProtocolClientRpcTransport::from_runtime(runtime)
            .envelope_sync_scope()
            .and_then(|scope| scope.account_user_id())
            .ok_or_else(|| {
                SdkError::Auth("relay registration requires the current IM device".into())
            })?;
        let directory = AccountSession::from_runtime(account, runtime).wire2_call_directory()?;
        let receipt = self
            .exchange(
                device_session,
                access_token,
                noise_private_key,
                |proof| async move { signer.sign(&proof).await },
            )
            .await?;
        if Url::parse(&runtime.server_url().await).as_ref().ok() != Some(&receipt.endpoint) {
            return Err(SdkError::Auth(
                "relay registration credential gateway changed".into(),
            ));
        }
        receipt.require_connected_identity(runtime)?;
        let certificate = receipt
            .device_certificate
            .filter(|wire| !wire.is_empty())
            .ok_or_else(|| SdkError::Api {
                code: 9012,
                message: "P2P device certificate unavailable".into(),
            })?;
        directory.require_link()?;
        Ok((directory, certificate))
    }

    /// Opens a file-only Wire2 channel for the host account on the same gateway and device.
    /// The caller owns this short-lived channel and disconnects it after the transfer.
    pub async fn connect_file(
        &self,
        app_ref: &str,
        device_session: &str,
        noise_private_key: &[u8; 32],
        signer: &impl ImDeviceSigner,
        normal: &ProtocolClientRuntime,
    ) -> Result<FileProtocolRuntime> {
        if app_ref.trim().is_empty() {
            return Err(SdkError::Config(
                "platform Wire2 App reference is required".into(),
            ));
        }
        let initial = self
            .exchange(
                device_session,
                None,
                noise_private_key,
                |proof| async move { signer.sign(&proof).await },
            )
            .await?;
        if Url::parse(&normal.server_url().await).as_ref().ok() != Some(&initial.endpoint) {
            return Err(SdkError::Auth("file credential gateway changed".into()));
        }
        initial.require_connected_identity(normal)?;
        let authenticated =
            normal.client().authenticated_session().await.map_err(|_| {
                SdkError::Auth("file connection has no authenticated device".into())
            })?;
        let runtime = FileProtocolRuntime::connect(
            TransportConfig {
                server_url: initial.endpoint.to_string(),
                preferred_transport: Some(TransportType::WebSocket),
                enable_fallback: false,
                ..Default::default()
            },
            ClientConfig {
                wire: Some(initial.wire_client_config(app_ref)),
                ..Default::default()
            },
            FileTransferConnectionConfig::default(),
        )
        .await?;
        let started = async {
            runtime.set_app_id(initial.app_id)?;
            runtime
                .restore_pre_authenticated_session(
                    authenticated.device_id,
                    authenticated.session_id,
                )
                .await?;
            initial.require_connected_identity(normal)
        }
        .await;
        if let Err(error) = started {
            let _ = runtime.disconnect().await;
            return Err(error);
        }
        tracing::debug!(
            app_id = initial.app_id,
            "platform file runtime authenticated"
        );
        Ok(runtime)
    }

    /// Opens a channel using the same credential source for the handshake and renewals.
    pub(crate) async fn connect_with_exchange(
        &self,
        app_ref: &str,
        exchange: impl Fn() -> CredentialExchange + Send + Sync + 'static,
        lifetime: Option<ReaderTask>,
        readiness: Option<watch::Sender<()>>,
        previous: Option<&ProtocolClientRuntime>,
    ) -> Result<(ProtocolClientRuntime, watch::Receiver<Option<i64>>)> {
        if app_ref.trim().is_empty() {
            return Err(SdkError::Config(
                "platform Wire2 App reference is required".into(),
            ));
        }
        let initial = exchange().await?;
        let app_id = initial.app_id;
        let runtime = ProtocolClientRuntime::connect_with_readiness(
            TransportConfig {
                server_url: initial.endpoint.to_string(),
                preferred_transport: Some(TransportType::WebSocket),
                enable_fallback: false,
                ..Default::default()
            },
            ClientConfig {
                wire: Some(initial.wire_client_config(app_ref)),
                ..Default::default()
            },
            readiness,
        )
        .await?;
        let started = async {
            runtime.set_app_id(app_id)?;
            let client = runtime.client();
            if let Some(resume) = previous.and_then(ProtocolClientRuntime::take_wire_resume) {
                client.offer_wire_resume(
                    resume,
                    &format!("acct_{}", initial.user_id),
                    &im_protocol::wire2::auth::device_ref(initial.device_id),
                );
            }
            client
                .start()
                .await
                .map_err(|error| SdkError::ConnectionError(error.to_string()))?;
            if !client
                .session_handle()
                .is_some_and(|session| session.has_capability(MESSAGE_ENVELOPE_V2))
            {
                return Err(SdkError::Auth(
                    "gateway did not negotiate IM envelope v2".into(),
                ));
            }
            Self::start_exchange_renewal(&runtime, initial, exchange, lifetime)
        }
        .await;
        match started {
            Ok(renewals) => {
                tracing::debug!(app_id, "platform IM runtime authenticated");
                Ok((runtime, renewals))
            }
            Err(error) => {
                if runtime.disconnect().await.is_err() {
                    tracing::debug!(app_id, "failed platform IM connection already closing");
                }
                Err(error)
            }
        }
    }

    /// Starts the authenticated runtime reader and its credential renewal task.
    ///
    /// Call this once after the first authenticated handshake, before starting a reader.
    /// The receiver publishes the confirmed Wire2 expiry in UTC microseconds on each renewal.
    /// The task retains the original platform authorization for this channel and stops on disconnect.
    pub fn start_renewal(
        &self,
        runtime: &ProtocolClientRuntime,
        initial: ImCredentials,
        device_session: String,
        access_token: Option<String>,
        signer: impl ImDeviceSigner + 'static,
    ) -> Result<watch::Receiver<Option<i64>>> {
        let exchange = self.fixed_exchange(
            device_session,
            access_token,
            *initial.noise_private_key,
            signer,
        );
        Self::start_exchange_renewal(runtime, initial, exchange, None)
    }

    /// Retains the host-provided credentials for callers who manage the platform account externally.
    fn fixed_exchange(
        &self,
        device_session: String,
        access_token: Option<String>,
        noise_private_key: [u8; 32],
        signer: impl ImDeviceSigner + 'static,
    ) -> impl Fn() -> CredentialExchange + Send + Sync + 'static {
        let provider = self.clone();
        let inputs = Arc::new((
            Zeroizing::new(device_session),
            access_token.map(Zeroizing::new),
            Zeroizing::new(noise_private_key),
            signer,
        ));
        move || {
            let provider = provider.clone();
            let inputs = inputs.clone();
            Box::pin(async move {
                let (device, access, noise_key, signer) = &*inputs;
                provider
                    .exchange(
                        device,
                        access.as_ref().map(|token| token.as_str()),
                        noise_key,
                        |proof| async move { signer.sign(&proof).await },
                    )
                    .await
            })
        }
    }

    /// Starts one reader and hands each refresh to its original credential source.
    fn start_exchange_renewal(
        runtime: &ProtocolClientRuntime,
        mut initial: ImCredentials,
        exchange: impl Fn() -> CredentialExchange + Send + Sync + 'static,
        lifetime: Option<ReaderTask>,
    ) -> Result<watch::Receiver<Option<i64>>> {
        initial.require_connected_identity(runtime)?;
        let first_delay = if let Some(lifetime) = runtime.client().resumed_session_lifetime() {
            // Request start precedes msg2, so this also budgets for the handshake time.
            initial.lifetime = initial.lifetime.min(lifetime);
            initial
                .remaining()
                .saturating_sub(Duration::from_secs(RENEWAL_LEAD_SECONDS))
        } else {
            initial.renewal_delay()
        };
        let connection = runtime.clone();
        let (confirmed, observer) = watch::channel(None);
        runtime.start_receive_loop_with(
            Box::pin(async move {
                drive_renewal(&connection, initial, first_delay, exchange, confirmed).await;
            }),
            lifetime,
        )?;
        Ok(observer)
    }

    /// Creates a provider for the trusted platform Auth origin.
    pub fn new(origin: &str) -> Result<Self> {
        let mut endpoint =
            crate::platform_http::parse_origin(origin).map_err(|_| invalid_origin())?;
        endpoint.set_path(OauthImCredentials::PATH);
        #[cfg(not(target_arch = "wasm32"))]
        let http = {
            let builder = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(REQUEST_TIMEOUT);
            // Loopback HTTP is for local development. Keep its credentials off HTTP proxies.
            let builder = if endpoint.scheme() == "http" {
                builder.no_proxy()
            } else {
                builder
            };
            builder
                .build()
                .map_err(|_| SdkError::Config("could not initialize platform Auth HTTP".into()))?
        };
        Ok(Self {
            endpoint,
            expected_gateway: None,
            #[cfg(not(target_arch = "wasm32"))]
            http,
        })
    }

    /// Checks that Auth announces this WSS endpoint before opening or renewing a Wire2 session.
    pub fn with_expected_gateway(mut self, endpoint: Url) -> Result<Self> {
        validate_expected_gateway(&endpoint)?;
        self.expected_gateway = Some(endpoint);
        Ok(self)
    }

    /// Exchanges a bound device session, optionally paired with a mini-app access token.
    ///
    /// `sign` delegates the Ed25519 proof to the host's enrolled device key. The Noise
    /// private key is used locally to derive the separate X25519 public key.
    pub async fn exchange<F>(
        &self,
        device_session: &str,
        access_token: Option<&str>,
        noise_private_key: &[u8; 32],
        sign: impl FnOnce(Vec<u8>) -> F,
    ) -> Result<ImCredentials>
    where
        F: Future<Output = Result<[u8; 64]>>,
    {
        let digest = OpaqueToken::presented_hash(TokenPrefix::DeviceSession, device_session)
            .ok_or_else(|| SdkError::Auth("invalid platform device session".into()))?;
        let authorization = if let Some(token) = access_token {
            OpaqueToken::presented_hash(TokenPrefix::AccessToken, token)
                .ok_or_else(|| SdkError::Auth("invalid mini-app access token".into()))?;
            Zeroizing::new(format!("Bearer {token}"))
        } else {
            Zeroizing::new(format!("Device {device_session}"))
        };
        let noise_public_key = x25519_public(noise_private_key);
        let proof = sign(signing_input(&digest, &noise_public_key)).await?;
        let noise_public_key = hex::encode(noise_public_key);
        let proof = hex::encode(proof);
        let mut headers = vec![
            ("authorization", authorization.as_str()),
            ("content-type", "application/json"),
            (SDK_VERSION_HEADER, SDK_VERSION),
            ("x-wire2-device-key", noise_public_key.as_str()),
            ("x-wire2-device-proof", proof.as_str()),
        ];
        if access_token.is_some() {
            headers.push(("x-device-session", device_session));
        }
        tracing::debug!(
            user_access = access_token.is_some(),
            "exchanging platform IM credentials"
        );
        let requested_at = Instant::now();
        let (status, bytes) = self.post(&headers).await?;
        let body = Zeroizing::new(bytes);
        let response = match read_envelope(&body, (400..600).contains(&status)) {
            Err(EnvelopeError::Rejected(error)) => return Err(error.into()),
            _ if status != 200 => return Err(exchange_http_error(status)),
            Ok(Some(data)) => {
                serde_json::from_str(data.get()).map_err(|_| invalid_credentials())?
            }
            Ok(None) => return Err(invalid_credentials()),
            Err(EnvelopeError::Invalid) => {
                return Err(SdkError::Serialization(
                    "invalid platform IM credential response".into(),
                ));
            }
        };
        let credentials = ImCredentials::from_response(response, noise_private_key, requested_at)?;
        if self
            .expected_gateway
            .as_ref()
            .is_some_and(|endpoint| endpoint != &credentials.endpoint)
        {
            return Err(SdkError::Config(
                "platform IM credentials point to a different gateway".into(),
            ));
        }
        tracing::debug!(
            app_id = credentials.app_id,
            "received platform IM credentials"
        );
        Ok(credentials)
    }

    /// Posts a credential exchange without forwarding credentials through redirects.
    #[cfg(not(target_arch = "wasm32"))]
    async fn post(&self, headers: &[(&str, &str)]) -> Result<(u16, Vec<u8>)> {
        let mut request = self.http.post(self.endpoint.clone()).body("{}");
        for &(name, value) in headers {
            let mut value = reqwest::header::HeaderValue::from_str(value)
                .map_err(|_| SdkError::Auth("invalid credential request header".into()))?;
            value.set_sensitive(matches!(
                name,
                "authorization" | "x-device-session" | "x-wire2-device-proof"
            ));
            request = request.header(name, value);
        }
        let response = request
            .send()
            .await
            .map_err(|_| exchange_transport_error())?;
        let status = response.status().as_u16();
        let bytes = response
            .bytes()
            .await
            .map_err(|_| exchange_transport_error())?;
        Ok((status, bytes.to_vec()))
    }

    /// Sends the same explicitly scoped request from a browser host.
    #[cfg(target_arch = "wasm32")]
    async fn post(&self, headers: &[(&str, &str)]) -> Result<(u16, Vec<u8>)> {
        use wasm_bindgen::{JsCast, JsValue};
        use wasm_bindgen_futures::JsFuture;
        use web_sys::{
            Request, RequestCredentials, RequestInit, RequestMode, RequestRedirect, Response,
        };

        let options = RequestInit::new();
        options.set_method("POST");
        options.set_body(&JsValue::from_str("{}"));
        options.set_mode(RequestMode::Cors);
        options.set_redirect(RequestRedirect::Error);
        options.set_credentials(RequestCredentials::Omit);
        let request = Request::new_with_str_and_init(self.endpoint.as_str(), &options)
            .map_err(|_| exchange_transport_error())?;
        for &(name, value) in headers {
            request
                .headers()
                .set(name, value)
                .map_err(|_| exchange_transport_error())?;
        }
        let window = web_sys::window().ok_or_else(exchange_transport_error)?;
        crate::time::timeout(REQUEST_TIMEOUT, async {
            let response = JsFuture::from(window.fetch_with_request(&request))
                .await
                .map_err(|_| exchange_transport_error())?
                .dyn_into::<Response>()
                .map_err(|_| exchange_transport_error())?;
            let bytes = JsFuture::from(
                response
                    .array_buffer()
                    .map_err(|_| exchange_transport_error())?,
            )
            .await
            .map_err(|_| exchange_transport_error())?;
            Ok((response.status(), js_sys::Uint8Array::new(&bytes).to_vec()))
        })
        .await?
    }
}

impl ImCredentials {
    /// Applies refreshed credentials to an already authenticated Wire2 connection.
    ///
    /// The runtime must already be receiving messages. Returns the confirmed session expiry
    /// in UTC microseconds.
    pub async fn reauthenticate(&self, runtime: &ProtocolClientRuntime) -> Result<i64> {
        self.require_connected_identity(runtime)?;
        tracing::debug!(app_id = self.app_id, "refreshing the platform IM session");
        runtime
            .client()
            .reauthenticate(&self.protocol_token)
            .await
            .map_err(|error| match error {
                im_protocol::ProtocolError::RpcError { code, message } => {
                    crate::SdkError::api_failure(code, message)
                }
                other => SdkError::ConnectionError(other.to_string()),
            })
    }

    /// Ensures the credential belongs to the App, account, device and Noise key of this channel.
    fn require_connected_identity(&self, runtime: &ProtocolClientRuntime) -> Result<()> {
        let client = runtime.client();
        let identity = (
            format!("acct_{}", self.user_id),
            im_protocol::wire2::auth::device_ref(self.device_id),
        );
        if client.app_id().ok() != Some(self.app_id)
            || client.authenticated_account_device_refs().as_ref() != Some(&identity)
            || client.static_public_key() != x25519_public(&self.noise_private_key)
        {
            return Err(SdkError::Auth(
                "refreshed IM credential differs from the connected identity".into(),
            ));
        }
        Ok(())
    }

    /// Validates the public routing parameters and retains the one proven device key.
    fn from_response(
        dto: OauthImCredentialsResponse,
        noise_private_key: &[u8; 32],
        requested_at: Instant,
    ) -> Result<Self> {
        let protocol_token = Zeroizing::new(dto.protocol_token);
        let lifetime = u64::try_from(dto.expires_in).map_err(|_| invalid_credentials())?;
        let endpoint = Url::parse(&dto.endpoint).map_err(|_| invalid_credentials())?;
        let mut server_key = [0_u8; 32];
        hex::decode_to_slice(dto.server_static_key, &mut server_key)
            .map_err(|_| invalid_credentials())?;
        if !is_endpoint(&endpoint)
            || endpoint.scheme() != "wss"
            || dto.wire_major != "2"
            || server_key == [0; 32]
            || !(1..=MAX_CREDENTIAL_LIFETIME_SECONDS).contains(&lifetime)
            || protocol_token.trim().is_empty()
        {
            return Err(invalid_credentials());
        }
        let id = |value: &str| {
            value
                .parse::<i64>()
                .ok()
                .filter(|id| *id > 0)
                .ok_or_else(invalid_credentials)
        };
        Ok(Self {
            endpoint,
            app_id: id(&dto.im_app_id)?,
            user_id: id(&dto.im_user_id)?,
            device_id: id(&dto.im_device_id)?,
            device_certificate: dto.device_certificate,
            lifetime: Duration::from_secs(lifetime),
            requested_at,
            server_key: PinnedServerKey::from_public(server_key),
            noise_private_key: Zeroizing::new(*noise_private_key),
            protocol_token,
        })
    }

    /// Returns the delay from request start before renewal should begin.
    pub fn refresh_after(&self) -> Duration {
        self.lifetime
            .saturating_sub(Duration::from_secs(RENEWAL_LEAD_SECONDS))
    }

    /// Schedules a short-lived credential halfway through its lifetime to avoid immediate loops.
    fn renewal_delay(&self) -> Duration {
        let normal = self.refresh_after();
        let offset = if normal.is_zero() {
            self.lifetime / 2
        } else {
            normal
        };
        offset.saturating_sub(self.requested_at.elapsed())
    }

    /// Returns the conservative time left on the currently authenticated credential.
    fn remaining(&self) -> Duration {
        self.lifetime.saturating_sub(self.requested_at.elapsed())
    }

    /// Builds the Wire2 client configuration using the key covered by the proof.
    pub fn wire_client_config(&self, app_ref: &str) -> WireClientConfig {
        let mut config = WireClientConfig::new(self.server_key, app_ref);
        config.static_private_key = Some(*self.noise_private_key);
        config.access_token = Some(self.protocol_token.to_string());
        config
            .capabilities
            .extend([MESSAGE_ENVELOPE_V2.into(), BASIC_GROUP_DIALOGS_V1.into()]);
        config
    }
}

/// Renews while the reader is active and keeps transient retries inside the current lifetime.
async fn drive_renewal<F>(
    runtime: &ProtocolClientRuntime,
    mut current: ImCredentials,
    mut delay: Duration,
    exchange: impl Fn() -> F,
    confirmed: watch::Sender<Option<i64>>,
) where
    F: Future<Output = Result<ImCredentials>>,
{
    const INITIAL_RETRY: Duration = Duration::from_secs(1);
    const MAX_RETRY: Duration = Duration::from_secs(15);
    let mut retry = INITIAL_RETRY;
    loop {
        crate::time::sleep(delay).await;
        let remaining = current.remaining();
        if remaining.is_zero() {
            tracing::debug!(
                app_id = current.app_id,
                "platform IM renewal reached expiry"
            );
            return;
        }
        let attempt = crate::time::timeout(remaining, async {
            let next = exchange().await?;
            let expires_at = next.reauthenticate(runtime).await?;
            Ok::<_, SdkError>((next, expires_at))
        })
        .await;
        match attempt {
            Ok(Ok((next, expires_at))) => {
                current = next;
                delay = current.renewal_delay();
                retry = INITIAL_RETRY;
                confirmed.send_replace(Some(expires_at));
            }
            Ok(Err(error)) if is_transient(&error) && retry < current.remaining() => {
                delay = retry;
                retry = (retry * 2).min(MAX_RETRY);
                tracing::debug!(
                    app_id = current.app_id,
                    ?delay,
                    "retrying platform IM renewal"
                );
            }
            _ => {
                tracing::debug!(app_id = current.app_id, "platform IM renewal stopped");
                return;
            }
        }
    }
}

/// Limits attempts to transport failures, service unavailability, and rate limiting.
fn is_transient(error: &SdkError) -> bool {
    use im_protocol::wire2::control::error_code;
    const AUTH_UNAVAILABLE: i32 = 1003;
    const AUTH_RATE_LIMITED: i32 = 1005;
    matches!(
        error,
        crate::SdkError {
            diagnostic: crate::SdkErrorKind::NetworkError(_),
            ..
        } | crate::SdkError {
            diagnostic: crate::SdkErrorKind::Network(_),
            ..
        } | crate::SdkError {
            diagnostic: crate::SdkErrorKind::ConnectionError(_),
            ..
        }
    ) || matches!(error, crate::SdkError { diagnostic: crate::SdkErrorKind::Platform, record: failure, .. } if matches!(failure.code, AUTH_UNAVAILABLE | AUTH_RATE_LIMITED))
        || matches!(
            error,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::Api {
                    code: AUTH_UNAVAILABLE
                        | AUTH_RATE_LIMITED
                        | error_code::UNAVAILABLE
                        | error_code::RATE_LIMITED,
                    ..
                },
                ..
            }
        )
}

/// Requires a secure WSS destination without credentials, query parameters or fragments.
pub(super) fn validate_expected_gateway(endpoint: &Url) -> Result<()> {
    if endpoint.scheme() != "wss" || !is_endpoint(endpoint) {
        return Err(SdkError::Config(
            "expected IM gateway must be a WSS endpoint".into(),
        ));
    }
    Ok(())
}

/// Rejects credentials and URL components that are outside the endpoint contract.
fn is_endpoint(url: &Url) -> bool {
    url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

/// Identifies bad Auth configuration without including the supplied URL.
fn invalid_origin() -> SdkError {
    SdkError::Config("platform IM credentials require an HTTPS Auth origin or loopback HTTP".into())
}

/// Identifies an invalid successful receipt without including any field values.
fn invalid_credentials() -> SdkError {
    SdkError::Serialization("invalid platform IM credential fields".into())
}

/// Reports only the public status for errors outside the platform envelope.
fn exchange_http_error(status: u16) -> SdkError {
    SdkError::Network(format!(
        "platform IM credential exchange returned HTTP {status}"
    ))
}

/// Reports a failed exchange without including URL, headers or response content.
fn exchange_transport_error() -> SdkError {
    SdkError::Network("platform IM credential exchange failed".into())
}
