//! Foundation for platform SDK instances.

use std::{
    collections::HashMap,
    path::{Component, Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, OnceLock, Weak},
};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use mp_contract::{HttpMethod, MethodSpec, Surface};
use mp_kernel::{
    host_key::derive_sign_key,
    host_signature::{sign, HostSignatureRequest},
};
use serde::Serialize;
use subtle::ConstantTimeEq;
use url::Url;
use zeroize::{Zeroize, Zeroizing};

#[cfg(feature = "updates")]
use crate::app_session::HostUserTokenProvider;
#[cfg(feature = "updates")]
use crate::credential_store::{CredentialVault, SecureCredentialStore};
use crate::{
    device_session::{DeviceSessionProvider, DeviceSigner},
    platform_http::{parse_origin, PlatformOrigin},
    ModuleSet, SdkError, SdkResult,
};

#[cfg(not(target_arch = "wasm32"))]
use {
    crate::{
        config::LoggingConfig,
        logging::{LogSettings, NativeLog, SdkLogSink},
        runtime::RuntimeHolder,
    },
    tokio::runtime::Handle,
};

static INSTANCES: LazyLock<Mutex<HashMap<PathBuf, Weak<MpSdk>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
const FOUNDATION_SHUTDOWN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Host configuration consumed when building the SDK.
pub struct MpConfig {
    /// Public host key ID.
    pub host_key: String,
    /// Host secret issued with the key ID.
    pub host_secret: Zeroizing<String>,
    /// Base URL of the platform.
    pub base_url: String,
    /// Private SDK storage root or browser database name.
    pub storage_root: PathBuf,
}

/// Account authority configured by the trusted host.
#[cfg(feature = "updates")]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum HostIdentity {
    /// The host owns its account session and revokes it on its server.
    #[default]
    Mapped,
    /// The platform owns the device's signed-in account.
    Native,
}

/// Platform SDK instance.
pub struct MpSdk {
    host_key: String,
    modules: ModuleSet,
    locale: Option<String>,
    #[cfg(all(feature = "store", feature = "updates"))]
    pub(crate) store_limit_bytes: u64,
    dist: PlatformOrigin,
    auth: Option<PlatformOrigin>,
    #[cfg(all(feature = "request", feature = "updates"))]
    pub(crate) developer_http: crate::trusted_request::DeveloperClient,
    storage_root: PathBuf,
    sign_key: Zeroizing<[u8; 32]>,
    device: Option<DeviceSessionProvider>,
    #[cfg(feature = "updates")]
    pub(crate) identity: HostIdentity,
    #[cfg(feature = "updates")]
    pub(crate) host_user_token_provider: Option<Arc<dyn HostUserTokenProvider>>,
    #[cfg(feature = "updates")]
    pub(crate) credential_vault: Option<CredentialVault>,
    #[cfg(feature = "updates")]
    pub(crate) consent_ui: Option<Arc<dyn crate::developer_auth::ConsentUi>>,
    #[cfg(all(feature = "im", feature = "updates"))]
    pub(crate) app_im: Option<Arc<crate::im::app_runtime::AppImConfig>>,
    #[cfg(feature = "updates")]
    pub(crate) virtual_file_prefix: crate::bridge::virtual_path::VirtualFilePrefix,
    #[cfg(all(feature = "file", feature = "updates", not(target_arch = "wasm32")))]
    pub(crate) path_resolver: Option<Arc<dyn crate::app_session::VirtualPathResolver>>,
    #[cfg(all(feature = "media", feature = "updates", not(target_arch = "wasm32")))]
    pub(crate) media_processor: Option<Arc<dyn crate::file::PlatformMediaProcessor>>,
    #[cfg(all(feature = "media", feature = "updates", not(target_arch = "wasm32")))]
    pub(crate) media_composition_processor:
        Option<Arc<dyn crate::file::PlatformMediaCompositionProcessor>>,
    #[cfg(feature = "updates")]
    pub(crate) tickets: crate::mini_updates::launch::TicketBook,
    #[cfg(feature = "updates")]
    pub(crate) launch_cache: Option<Arc<crate::mini_updates::launch_cache::LaunchCache>>,
    #[cfg(feature = "updates")]
    pub(crate) launch_gate: tokio::sync::Mutex<()>,
    #[cfg(feature = "updates")]
    pub(crate) bindings: crate::app_session::ApplicationBindings,
    #[cfg(all(feature = "file", feature = "updates", not(target_arch = "wasm32")))]
    pub(crate) open_uploads: crate::open_files::OpenUploadRegistry,
    #[cfg(all(feature = "file", feature = "updates", target_arch = "wasm32"))]
    pub(crate) open_uploads: send_wrapper::SendWrapper<crate::open_files::OpenUploadRegistry>,
    pub(crate) readiness: tokio::sync::watch::Sender<crate::readiness::ReadinessVector>,
    closing: tokio_util::sync::CancellationToken,
    shutdown_result: OnceLock<tokio::sync::watch::Receiver<Option<SdkResult<()>>>>,
    #[cfg(not(target_arch = "wasm32"))]
    runtime: RuntimeHolder,
    #[cfg(not(target_arch = "wasm32"))]
    native_log: Option<NativeLog>,
}

impl MpSdk {
    /// Return the capability modules enabled by the host for this foundation.
    pub fn modules(&self) -> ModuleSet {
        self.modules
    }

    /// Returns the language preference explicitly configured by the host.
    #[cfg(feature = "updates")]
    pub(crate) fn configured_locale(&self) -> Option<&str> {
        self.locale.as_deref()
    }

    /// Closes this foundation. An injected host runtime stays available to its owner.
    pub async fn shutdown(self: &Arc<Self>) -> SdkResult<()> {
        #[cfg(not(target_arch = "wasm32"))]
        let _caller = self.runtime.shutdown_caller();
        crate::time::timeout(FOUNDATION_SHUTDOWN_TIMEOUT, async {
            #[cfg(all(feature = "file", feature = "updates"))]
            let mut shutdown = self
                .shutdown_result
                .get_or_init(|| self.start_upload_shutdown())
                .clone();
            #[cfg(not(all(feature = "file", feature = "updates")))]
            let mut shutdown = {
                #[cfg(feature = "updates")]
                let _credential_turn = match &self.credential_vault {
                    Some(vault) => Some(vault.lock_for_shutdown().await),
                    None => None,
                };
                self.shutdown_result
                    .get_or_init(|| self.start_shutdown())
                    .clone()
            };
            let result = shutdown.wait_for(Option::is_some).await.map_err(|_| {
                SdkError::Internal("platform foundation shutdown worker stopped".into())
            })?;
            result.clone().expect("shutdown returned a result")
        })
        .await
        .map_err(|_| crate::SdkError::timeout())?
    }

    /// Drains the file queues before closing the runtime, even if a caller stops waiting.
    #[cfg(all(feature = "file", feature = "updates"))]
    fn start_upload_shutdown(
        self: &Arc<Self>,
    ) -> tokio::sync::watch::Receiver<Option<SdkResult<()>>> {
        #[cfg(not(target_arch = "wasm32"))]
        let started = std::time::Instant::now();
        let (finished, receiver) = tokio::sync::watch::channel(None);
        self.mark_stopping();
        let sdk = Arc::clone(self);
        let task = async move {
            let uploads = sdk.open_uploads.close().await;
            let scopes = {
                let _credential_turn = match &sdk.credential_vault {
                    Some(vault) => Some(vault.lock_for_shutdown().await),
                    None => None,
                };
                sdk.close_bound_scopes()
            };
            sdk.stop_runtime(
                uploads.and(scopes),
                finished,
                #[cfg(not(target_arch = "wasm32"))]
                started,
            );
        };
        #[cfg(not(target_arch = "wasm32"))]
        self.runtime().spawn(task);
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(task);
        receiver
    }

    /// Closes request admission and wakes the SDK readiness observers.
    fn mark_stopping(&self) {
        use crate::readiness::FoundationState;
        self.closing.cancel();
        self.readiness.send_if_modified(|state| {
            if state.foundation == FoundationState::Stopping {
                return false;
            }
            state.foundation = FoundationState::Stopping;
            true
        });
    }

    /// Cancels this instance's work and starts teardown independently of the caller.
    #[cfg(not(all(feature = "file", feature = "updates")))]
    fn start_shutdown(self: &Arc<Self>) -> tokio::sync::watch::Receiver<Option<SdkResult<()>>> {
        #[cfg(not(target_arch = "wasm32"))]
        let started = std::time::Instant::now();
        let (finished, receiver) = tokio::sync::watch::channel(None);
        self.mark_stopping();
        self.stop_runtime(
            self.close_bound_scopes(),
            finished,
            #[cfg(not(target_arch = "wasm32"))]
            started,
        );
        receiver
    }

    /// Closes the application's bindings and tickets once pending writes have settled.
    fn close_bound_scopes(&self) -> SdkResult<()> {
        #[cfg(feature = "updates")]
        return self.bindings.close().and(self.tickets.close_book());
        #[cfg(not(feature = "updates"))]
        Ok(())
    }

    /// Publishes closure after a bounded external stop, or leaves the physical stop to
    /// callers currently awaiting the result on the owned executor.
    fn stop_runtime(
        self: &Arc<Self>,
        scopes: SdkResult<()>,
        finished: tokio::sync::watch::Sender<Option<SdkResult<()>>>,
        #[cfg(not(target_arch = "wasm32"))] started: std::time::Instant,
    ) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.runtime.borrowed_id().is_none() && !self.runtime.defer_shutdown_to_callers() {
            let sdk = Arc::clone(self);
            let worker_result = finished.clone();
            let worker_scopes = scopes.clone();
            let spawned = std::thread::Builder::new()
                .name("mp-sdk-shutdown".into())
                .spawn(move || {
                    if let Some(runtime) = sdk.runtime.take_owned() {
                        let remaining =
                            FOUNDATION_SHUTDOWN_TIMEOUT.saturating_sub(started.elapsed());
                        runtime.shutdown_timeout(remaining);
                    }
                    worker_result.send_replace(Some(sdk.finish_shutdown(worker_scopes)));
                });
            if let Err(error) = spawned {
                if let Some(runtime) = self.runtime.take_owned() {
                    runtime.shutdown_background();
                }
                finished.send_replace(Some(self.finish_shutdown(Err(SdkError::Internal(
                    format!("start platform SDK shutdown worker: {error}"),
                )))));
            }
            return;
        }

        finished.send_replace(Some(self.finish_shutdown(scopes)));
    }

    /// Releases the instance's root and publishes its final readiness.
    fn finish_shutdown(&self, scopes: SdkResult<()>) -> SdkResult<()> {
        let registry = INSTANCES
            .lock()
            .map_err(|_| SdkError::Internal("SDK instance registry unavailable".into()))
            .map(|mut instances| {
                if instances
                    .get(&self.storage_root)
                    .is_some_and(|entry| std::ptr::eq(entry.as_ptr(), self))
                {
                    instances.remove(&self.storage_root);
                }
            });
        self.readiness
            .send_replace(crate::readiness::ReadinessVector {
                foundation: crate::readiness::FoundationState::Stopped,
                ..Default::default()
            });
        let result = scopes.and(registry);
        self.log_lifecycle(
            tracing::Level::INFO,
            "published SDK foundation shutdown result",
            Some(result.is_ok()),
        );
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(log) = &self.native_log {
            log.close();
        }
        result
    }

    /// Publishes lifecycle events to the instance queue even outside its executor.
    fn log_lifecycle(&self, level: tracing::Level, message: &'static str, success: Option<bool>) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(log) = &self.native_log {
            log.lifecycle(level, module_path!(), message, success);
            return;
        }
        let _ = level;
        tracing::debug!(success, "{message}");
    }

    /// Shares the instance dispatch with the native binding's executor.
    #[cfg(not(target_arch = "wasm32"))]
    #[doc(hidden)]
    pub fn native_log_dispatch(&self) -> Option<tracing::Dispatch> {
        self.native_log.as_ref().map(NativeLog::dispatch)
    }

    /// Scopes an application operation to the SDK dispatch while its future is polled.
    #[cfg(all(feature = "updates", not(target_arch = "wasm32")))]
    pub(crate) async fn trace_app<F: std::future::Future>(
        &self,
        app_id: &str,
        future: F,
    ) -> F::Output {
        use tracing::{instrument::WithSubscriber, Instrument};
        let Some(logger) = &self.native_log else {
            return future.await;
        };
        let dispatch = logger.dispatch();
        let span = tracing::dispatcher::with_default(&dispatch, || {
            tracing::trace_span!("sdk_application", app_id = app_id)
        });
        future.instrument(span).with_subscriber(dispatch).await
    }

    /// Rejects operations on a foundation after shutdown has begun.
    pub(crate) fn ensure_open(&self) -> SdkResult<()> {
        if self.closing.is_cancelled() {
            return Err(crate::SdkError::not_initialized());
        }
        Ok(())
    }

    /// Signals to trusted Auth operations that this SDK instance is closing.
    #[cfg(feature = "updates")]
    pub(crate) fn closing(&self) -> &tokio_util::sync::CancellationToken {
        &self.closing
    }

    /// The SDK's device provider configured by the host.
    pub fn device_sessions(&self) -> SdkResult<&DeviceSessionProvider> {
        self.ensure_open()?;
        self.device.as_ref().ok_or_else(|| {
            SdkError::ConfigurationError("platform device signing port is not configured".into())
        })
    }

    /// Platform origin to which the instance is bound.
    pub fn base_url(&self) -> &Url {
        self.dist.url()
    }

    /// Borrow the configured Auth origin, falling back to the platform origin.
    pub fn auth_issuer(&self) -> &Url {
        self.auth().url()
    }

    /// Returns the host identity used to namespace durable Open file tasks.
    #[cfg(all(feature = "file", feature = "updates"))]
    pub(crate) fn open_file_host_key(&self) -> &str {
        &self.host_key
    }

    /// Choose the configured Auth client without accepting a URL from an application.
    pub(crate) fn auth(&self) -> &PlatformOrigin {
        self.auth.as_ref().unwrap_or(&self.dist)
    }

    /// Resolved native storage root or the browser database name.
    pub fn storage_root(&self) -> &Path {
        &self.storage_root
    }

    /// Opens the scope for one application's durable distribution events.
    #[cfg(feature = "updates")]
    pub fn event_queue(
        &self,
        app_id: &str,
    ) -> SdkResult<crate::mini_updates::events::AppEventQueue> {
        let namespace = crate::AppNamespace::new(app_id)?;
        Ok(crate::mini_updates::events::AppEventQueue::new(
            self.storage_root(),
            self.base_url().as_str(),
            &self.host_key,
            self.device_sessions()?.metadata(),
            namespace,
            #[cfg(not(target_arch = "wasm32"))]
            self.runtime().clone(),
        ))
    }

    /// The native executor for work owned by this SDK instance.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn runtime(&self) -> &Handle {
        self.runtime.handle()
    }
}

#[derive(Serialize)]
struct SignedPost<'a, T> {
    request_id: &'a str,
    #[serde(flatten)]
    request: &'a T,
}

impl MpSdk {
    /// Send one cataloged host-signed POST to its configured service origin.
    pub(crate) async fn post_host<M: MethodSpec>(&self, request: &M::Req) -> SdkResult<M::Resp> {
        self.post_host_with::<M>(request, &[]).await
    }

    /// Send a host-signed request with the method's additional device proof headers.
    pub(crate) async fn post_host_with<M: MethodSpec>(
        &self,
        request: &M::Req,
        device_proof: &[(&'static str, &str)],
    ) -> SdkResult<M::Resp> {
        self.send_host::<M>(request, device_proof)
            .await?
            .decode::<M>()
    }

    /// Issues a signed request and preserves the reply's transport metadata for callers.
    pub(crate) async fn send_host<M: MethodSpec>(
        &self,
        request: &M::Req,
        device_proof: &[(&'static str, &str)],
    ) -> SdkResult<crate::platform_http::PlatformReply> {
        self.ensure_open()?;
        let (origin, prefix) = match (M::METHOD, M::SURFACE, M::PATH_PARAMS.is_empty()) {
            (HttpMethod::Post, Surface::Dist, true) => {
                (&self.dist, const { Surface::Dist.prefix() })
            }
            (HttpMethod::Post, Surface::Oauth, true) => {
                (self.auth(), const { Surface::Oauth.prefix() })
            }
            _ => return Err(SdkError::Internal("unsupported host-signed method".into())),
        };
        let mut endpoint = origin.url().clone();
        endpoint.set_path(&format!("{prefix}{}", M::PATH));
        let timestamp = crate::time::utc_now().timestamp().to_string();
        let request_id = uuid::Uuid::now_v7().to_string();
        // The signed body distinguishes legitimate same-second operations in the replay cache.
        let body = Zeroizing::new(
            serde_json::to_vec(&SignedPost {
                request_id: &request_id,
                request,
            })
            .map_err(|_| SdkError::SerializationError(M::ID.into()))?,
        );
        let signature = Zeroizing::new(
            sign(
                &self.sign_key,
                &HostSignatureRequest {
                    method: "POST",
                    path: endpoint.path(),
                    query: "",
                    timestamp: &timestamp,
                    body: &body,
                },
            )
            .map_err(|_| SdkError::Internal("could not sign platform request".into()))?,
        );
        let mut headers = vec![
            ("content-type", "application/json"),
            ("x-host-key", self.host_key.as_str()),
            ("x-host-ts", timestamp.as_str()),
            ("x-host-sign", signature.as_str()),
            ("x-request-id", request_id.as_str()),
        ];
        headers.extend_from_slice(device_proof);
        tracing::debug!(
            method = M::ID,
            request_id,
            "sending signed platform request"
        );
        #[cfg(not(target_arch = "wasm32"))]
        let post = origin.post(endpoint, &headers, body, self.runtime());
        #[cfg(target_arch = "wasm32")]
        let post = origin.post(endpoint, &headers, body);
        tokio::select! {
            biased;
            _ = self.closing.cancelled() => Err(crate::SdkError::operation_cancelled()),
            reply = post => reply,
        }
    }
}

/// Computes the serialized size including the signed request ID's fixed UUID representation.
#[cfg(feature = "updates")]
pub(crate) fn signed_post_size(request: &impl Serialize) -> SdkResult<usize> {
    serde_json::to_vec(&SignedPost {
        request_id: "00000000-0000-0000-0000-000000000000",
        request,
    })
    .map(|body| body.len())
    .map_err(|_| SdkError::SerializationError("signed distribution request".into()))
}

impl crate::platform_http::PlatformReply {
    /// Applies the catalog envelope without discarding HTTP metadata before callers inspect it.
    pub(crate) fn decode<M: MethodSpec>(&self) -> SdkResult<M::Resp> {
        use crate::platform_error::{read_envelope, EnvelopeError};

        let status = self.status;
        let success = (200..300).contains(&status);
        let unexpected_status =
            || SdkError::NetworkError(format!("platform method {} returned HTTP {status}", M::ID));
        let invalid_response = || SdkError::SerializationError(M::ID.into());
        let oauth_fallback = M::SURFACE == Surface::Oauth && (400..600).contains(&status);
        match read_envelope(&self.body, oauth_fallback) {
            Err(EnvelopeError::Rejected(error)) => {
                tracing::debug!(
                    method = M::ID,
                    status,
                    code = error.code,
                    "platform request rejected"
                );
                Err(error.into())
            }
            Ok(Some(data)) if success => {
                tracing::debug!(method = M::ID, status, "received platform response");
                serde_json::from_str(data.get()).map_err(|_| invalid_response())
            }
            _ if success => Err(invalid_response()),
            _ => Err(unexpected_status()),
        }
    }
}

/// Assembles the platform SDK without opening an application session.
pub struct MpSdkBuilder {
    config: MpConfig,
    modules: ModuleSet,
    locale: Option<String>,
    #[cfg(all(feature = "store", feature = "updates"))]
    store_limit_bytes: u64,
    #[cfg(all(feature = "store", feature = "updates", not(target_arch = "wasm32")))]
    store_backend: crate::app_store::AppStoreBackend,
    auth_issuer: Option<String>,
    device: Option<DeviceConfig>,
    #[cfg(feature = "updates")]
    identity: HostIdentity,
    #[cfg(feature = "updates")]
    host_user_token_provider: Option<Arc<dyn HostUserTokenProvider>>,
    #[cfg(feature = "updates")]
    credential_store: Option<Arc<dyn SecureCredentialStore>>,
    #[cfg(feature = "updates")]
    consent_ui: Option<Arc<dyn crate::developer_auth::ConsentUi>>,
    #[cfg(feature = "updates")]
    virtual_file_prefix: String,
    #[cfg(all(feature = "file", feature = "updates", not(target_arch = "wasm32")))]
    path_resolver: Option<Arc<dyn crate::app_session::VirtualPathResolver>>,
    #[cfg(all(feature = "media", feature = "updates", not(target_arch = "wasm32")))]
    media_processor: Option<Arc<dyn crate::file::PlatformMediaProcessor>>,
    #[cfg(all(feature = "media", feature = "updates", not(target_arch = "wasm32")))]
    media_composition_processor: Option<Arc<dyn crate::file::PlatformMediaCompositionProcessor>>,
    #[cfg(all(feature = "im", feature = "updates"))]
    app_im: Option<Arc<crate::im::app_runtime::AppImConfig>>,
    #[cfg(not(target_arch = "wasm32"))]
    runtime: Option<Handle>,
    #[cfg(not(target_arch = "wasm32"))]
    logging: LoggingConfig,
    #[cfg(not(target_arch = "wasm32"))]
    log_sink: Option<Arc<dyn SdkLogSink>>,
}

struct DeviceConfig {
    device: String,
    platform: String,
    signer: Arc<dyn DeviceSigner>,
}

impl MpSdkBuilder {
    /// Selects the modules enabled in this instance.
    pub fn modules(mut self, modules: ModuleSet) -> Self {
        self.modules = modules;
        self
    }

    /// Create a builder from the host configuration.
    pub fn new(config: MpConfig) -> Self {
        Self {
            config,
            modules: ModuleSet::compiled(),
            locale: None,
            #[cfg(all(feature = "store", feature = "updates"))]
            store_limit_bytes: crate::app_store::quota::DEFAULT_STORE_LIMIT_BYTES,
            #[cfg(all(feature = "store", feature = "updates", not(target_arch = "wasm32")))]
            store_backend: Default::default(),
            auth_issuer: None,
            device: None,
            #[cfg(feature = "updates")]
            identity: HostIdentity::default(),
            #[cfg(feature = "updates")]
            host_user_token_provider: None,
            #[cfg(feature = "updates")]
            credential_store: None,
            #[cfg(feature = "updates")]
            consent_ui: None,
            #[cfg(feature = "updates")]
            virtual_file_prefix: "difile://".into(),
            #[cfg(all(feature = "file", feature = "updates", not(target_arch = "wasm32")))]
            path_resolver: None,
            #[cfg(all(feature = "media", feature = "updates", not(target_arch = "wasm32")))]
            media_processor: None,
            #[cfg(all(feature = "media", feature = "updates", not(target_arch = "wasm32")))]
            media_composition_processor: None,
            #[cfg(all(feature = "im", feature = "updates"))]
            app_im: None,
            #[cfg(not(target_arch = "wasm32"))]
            runtime: None,
            #[cfg(not(target_arch = "wasm32"))]
            logging: LoggingConfig::default(),
            #[cfg(not(target_arch = "wasm32"))]
            log_sink: None,
        }
    }

    /// Supply the stable device ID, platform label and enrolled signing port.
    pub fn device(mut self, device: &str, platform: &str, signer: Arc<dyn DeviceSigner>) -> Self {
        self.device = Some(DeviceConfig {
            device: device.to_owned(),
            platform: platform.to_owned(),
            signer,
        });
        self
    }

    /// Configure the trusted origin of the platform Auth service.
    pub fn auth_issuer(mut self, issuer: impl Into<String>) -> Self {
        self.auth_issuer = Some(issuer.into());
        self
    }

    /// Selects the language tag for platform HTTP requests and default launch plans.
    pub fn locale(mut self, locale: impl Into<String>) -> Self {
        self.locale = Some(locale.into());
        self
    }

    /// Sets the local application Store limit in bytes, including logical keys and live values.
    #[cfg(all(feature = "store", feature = "updates"))]
    pub fn store_limit_bytes(mut self, limit_bytes: u64) -> Self {
        self.store_limit_bytes = limit_bytes;
        self
    }

    /// Chooses the native local application Store backend before opening any database.
    #[cfg(all(feature = "store", feature = "updates", not(target_arch = "wasm32")))]
    pub fn store_backend(mut self, backend: crate::app_store::AppStoreBackend) -> Self {
        self.store_backend = backend;
        self
    }

    /// Selects the account mode registered for this host.
    #[cfg(feature = "updates")]
    pub fn identity(mut self, identity: HostIdentity) -> Self {
        self.identity = identity;
        self
    }

    /// Configures the trusted host's mapped account credential port.
    #[cfg(feature = "updates")]
    pub fn host_user_token_provider(mut self, provider: Arc<dyn HostUserTokenProvider>) -> Self {
        self.host_user_token_provider = Some(provider);
        self
    }

    /// Uses the host's protected credential store for rotating app refresh grants.
    #[cfg(feature = "updates")]
    pub fn secure_credential_store(mut self, store: Arc<dyn SecureCredentialStore>) -> Self {
        self.credential_store = Some(store);
        self
    }

    /// Supplies the trusted host's consent UI for developer authorization.
    #[cfg(feature = "updates")]
    pub fn consent_ui(mut self, ui: Arc<dyn crate::developer_auth::ConsentUi>) -> Self {
        self.consent_ui = Some(ui);
        self
    }

    /// Uses the same custom virtual-file scheme as the host's Dimina configuration.
    #[cfg(feature = "updates")]
    pub fn virtual_file_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.virtual_file_prefix = prefix.into();
        self
    }

    /// Supplies the trusted native resolver for this host's application sandboxes.
    #[cfg(all(feature = "file", feature = "updates", not(target_arch = "wasm32")))]
    pub fn path_resolver(
        mut self,
        resolver: Arc<dyn crate::app_session::VirtualPathResolver>,
    ) -> Self {
        self.path_resolver = Some(resolver);
        self
    }

    /// Installs the existing native processor for application video tasks.
    #[cfg(all(feature = "media", feature = "updates", not(target_arch = "wasm32")))]
    pub fn media_processor(
        mut self,
        processor: Arc<dyn crate::file::PlatformMediaProcessor>,
    ) -> Self {
        self.media_processor = Some(processor);
        self
    }

    /// Installs the trusted native renderer for app-session video composition.
    #[cfg(all(feature = "media", feature = "updates", not(target_arch = "wasm32")))]
    pub fn media_composition_processor(
        mut self,
        processor: Arc<dyn crate::file::PlatformMediaCompositionProcessor>,
    ) -> Self {
        self.media_composition_processor = Some(processor);
        self
    }

    /// Configures the host's Wire2 app reference and persistent, independent Noise device key.
    #[cfg(all(feature = "im", feature = "updates"))]
    pub fn im_wire2(mut self, app_ref: &str, noise_key: [u8; 32]) -> Self {
        self.app_im = Some(Arc::new(crate::im::app_runtime::AppImConfig::new(
            app_ref, noise_key,
        )));
        self
    }

    /// Configures Wire2 with the WSS endpoint expected from platform Auth.
    #[cfg(all(feature = "im", feature = "updates"))]
    pub fn im_wire2_with_expected_gateway(
        mut self,
        app_ref: &str,
        noise_key: [u8; 32],
        endpoint: Url,
    ) -> SdkResult<Self> {
        let config = crate::im::app_runtime::AppImConfig::new(app_ref, noise_key)
            .with_expected_gateway(endpoint)?;
        self.app_im = Some(Arc::new(config));
        Ok(self)
    }

    /// Use a host executor in place of an SDK-owned native runtime.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn runtime(mut self, runtime: Handle) -> Self {
        self.runtime = Some(runtime);
        self
    }

    /// Configures the native SDK log level and optional file output.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn logging(mut self, config: LoggingConfig) -> Self {
        self.logging = config;
        self
    }

    /// Delivers sanitized SDK logs to a trusted native host callback.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn log_sink(mut self, sink: Arc<dyn SdkLogSink>) -> Self {
        self.log_sink = Some(sink);
        self
    }

    /// Initialize the SDK foundation and reuse an identical live instance.
    pub async fn build(self) -> SdkResult<Arc<MpSdk>> {
        self.build_foundation()
    }

    /// Initializes local configuration and the runtime without making network or host-port calls.
    /// Synchronous bindings use this before dispatching SDK operations on the runtime.
    pub fn build_foundation(self) -> SdkResult<Arc<MpSdk>> {
        self.modules.validate()?;
        #[cfg(not(target_arch = "wasm32"))]
        let log_settings = LogSettings::new(&self.logging)?;
        if let Some(locale) = self.locale.as_deref() {
            validate_locale(locale)?;
        }
        #[cfg(all(feature = "im", feature = "updates"))]
        let app_im = self
            .app_im
            .filter(|_| self.modules.contains(crate::SdkModule::Im));
        let MpConfig {
            host_key,
            mut host_secret,
            base_url,
            storage_root,
        } = self.config;
        let base_url = parse_origin(&base_url)?;
        let issuer = self.auth_issuer.as_deref().map(parse_origin).transpose()?;
        #[cfg(feature = "updates")]
        if self.identity == HostIdentity::Native && self.host_user_token_provider.is_some() {
            return Err(SdkError::ConfigurationError(
                "native account does not accept a mapped host token provider".into(),
            ));
        }
        #[cfg(feature = "updates")]
        let virtual_file_prefix =
            crate::bridge::virtual_path::VirtualFilePrefix::new(&self.virtual_file_prefix)?;
        #[cfg(all(feature = "im", feature = "updates"))]
        if let Some(im) = &app_im {
            im.validate()?;
        }
        validate_host_credentials(&host_key, &host_secret)?;
        let storage_root = normalize_storage_root(&storage_root)?;
        let sign_key = derive_and_clear_host_secret(&host_key, &mut host_secret);
        drop(host_secret);
        let device = self
            .device
            .map(|device| {
                let metadata = DeviceSessionProvider::registration(
                    &device.device,
                    &device.platform,
                    device.signer.as_ref(),
                )?;
                Ok::<_, SdkError>((metadata, device.signer))
            })
            .transpose()?;
        #[cfg(feature = "updates")]
        let launch_cache = device.as_ref().map(|(meta, _)| {
            Arc::new(crate::mini_updates::launch_cache::LaunchCache::new(
                &storage_root,
                base_url.as_str(),
                &host_key,
                meta,
                &sign_key,
            ))
        });

        let mut instances = INSTANCES
            .lock()
            .map_err(|_| SdkError::Internal("SDK instance registry unavailable".into()))?;
        if let Some(instance) = instances.get(&storage_root).and_then(Weak::upgrade) {
            if instance.closing.is_cancelled() {
                return Err(crate::SdkError::already_initialized());
            }
            #[cfg(not(target_arch = "wasm32"))]
            let same_runtime =
                self.runtime.as_ref().map(Handle::id) == instance.runtime.borrowed_id();
            #[cfg(target_arch = "wasm32")]
            let same_runtime = true;
            #[cfg(not(target_arch = "wasm32"))]
            let same_log = match &instance.native_log {
                Some(log) => log.matches(&log_settings, self.log_sink.as_ref()),
                None => !log_settings.enabled(self.log_sink.as_ref()),
            };
            #[cfg(target_arch = "wasm32")]
            let same_log = true;
            #[cfg(all(feature = "im", feature = "updates"))]
            let same_im = app_im.as_deref() == instance.app_im.as_deref();
            #[cfg(not(all(feature = "im", feature = "updates")))]
            let same_im = true;
            #[cfg(feature = "updates")]
            let same_prefix = virtual_file_prefix == instance.virtual_file_prefix;
            #[cfg(not(feature = "updates"))]
            let same_prefix = true;
            #[cfg(all(feature = "file", feature = "updates", not(target_arch = "wasm32")))]
            let same_path_resolver = match (&self.path_resolver, &instance.path_resolver) {
                (None, None) => true,
                (Some(configured), Some(previous)) => Arc::ptr_eq(configured, previous),
                _ => false,
            };
            #[cfg(not(all(feature = "file", feature = "updates", not(target_arch = "wasm32"))))]
            let same_path_resolver = true;
            #[cfg(all(feature = "media", feature = "updates", not(target_arch = "wasm32")))]
            let same_media_processor = match (&self.media_processor, &instance.media_processor) {
                (None, None) => true,
                (Some(configured), Some(previous)) => Arc::ptr_eq(configured, previous),
                _ => false,
            };
            #[cfg(not(all(feature = "media", feature = "updates", not(target_arch = "wasm32"))))]
            let same_media_processor = true;
            #[cfg(all(feature = "media", feature = "updates", not(target_arch = "wasm32")))]
            let same_composition_processor = match (
                &self.media_composition_processor,
                &instance.media_composition_processor,
            ) {
                (None, None) => true,
                (Some(configured), Some(previous)) => Arc::ptr_eq(configured, previous),
                _ => false,
            };
            #[cfg(not(all(feature = "media", feature = "updates", not(target_arch = "wasm32"))))]
            let same_composition_processor = true;
            #[cfg(feature = "updates")]
            let same_provider = match (
                &self.host_user_token_provider,
                &instance.host_user_token_provider,
            ) {
                (None, None) => true,
                (Some(configured), Some(previous)) => Arc::ptr_eq(configured, previous),
                _ => false,
            };
            #[cfg(not(feature = "updates"))]
            let same_provider = true;
            #[cfg(feature = "updates")]
            let same_identity = self.identity == instance.identity
                && match (&self.consent_ui, &instance.consent_ui) {
                    (None, None) => true,
                    (Some(configured), Some(previous)) => Arc::ptr_eq(configured, previous),
                    _ => false,
                };
            #[cfg(not(feature = "updates"))]
            let same_identity = true;
            #[cfg(feature = "updates")]
            let same_storage = match (&self.credential_store, &instance.credential_vault) {
                (None, None) => true,
                (Some(store), Some(vault)) => vault.uses(store),
                _ => false,
            };
            #[cfg(not(feature = "updates"))]
            let same_storage = true;
            #[cfg(all(feature = "store", feature = "updates"))]
            let same_store_limit = self.store_limit_bytes == instance.store_limit_bytes;
            #[cfg(not(all(feature = "store", feature = "updates")))]
            let same_store_limit = true;
            #[cfg(all(feature = "store", feature = "updates", not(target_arch = "wasm32")))]
            let same_store_backend = self.store_backend == instance.bindings.store_backend();
            #[cfg(not(all(feature = "store", feature = "updates", not(target_arch = "wasm32"))))]
            let same_store_backend = true;
            if same_runtime
                && same_log
                && same_im
                && same_prefix
                && same_path_resolver
                && same_media_processor
                && same_composition_processor
                && same_provider
                && same_identity
                && same_storage
                && same_store_limit
                && same_store_backend
                && self.modules == instance.modules
                && self.locale == instance.locale
                && host_key == instance.host_key
                && &base_url == instance.base_url()
                && issuer.as_ref().unwrap_or(&base_url) == instance.auth_issuer()
                && device.as_ref().map(|(metadata, _)| metadata)
                    == instance
                        .device
                        .as_ref()
                        .map(DeviceSessionProvider::metadata)
                && bool::from(sign_key.as_slice().ct_eq(instance.sign_key.as_slice()))
            {
                instance.log_lifecycle(
                    tracing::Level::DEBUG,
                    "reused platform SDK foundation",
                    None,
                );
                return Ok(instance);
            }
            return Err(crate::SdkError::already_initialized());
        }
        instances.retain(|_, instance| instance.strong_count() != 0);
        #[cfg(feature = "updates")]
        let credential_vault = self.credential_store.map(|store| {
            CredentialVault::new(
                store,
                &host_key,
                &base_url,
                issuer.as_ref().unwrap_or(&base_url),
                &storage_root,
                device.as_ref().map(|(metadata, _)| metadata),
            )
        });
        let auth = issuer
            .filter(|issuer| issuer != &base_url)
            .map(|url| PlatformOrigin::new(url, self.locale.as_deref()))
            .transpose()?;
        let dist = PlatformOrigin::new(base_url, self.locale.as_deref())?;
        #[cfg(all(feature = "request", feature = "updates"))]
        let developer_http = crate::trusted_request::DeveloperClient::new()?;
        #[cfg(not(target_arch = "wasm32"))]
        let native_log = NativeLog::start(log_settings, self.log_sink, &storage_root)?;
        #[cfg(not(target_arch = "wasm32"))]
        let runtime = RuntimeHolder::with_log_dispatch(
            self.runtime,
            native_log.as_ref().map(NativeLog::dispatch),
        )?;
        let instance = Arc::new_cyclic(|weak| MpSdk {
            host_key,
            modules: self.modules,
            locale: self.locale,
            #[cfg(all(feature = "store", feature = "updates"))]
            store_limit_bytes: self.store_limit_bytes,
            dist,
            auth,
            #[cfg(all(feature = "request", feature = "updates"))]
            developer_http,
            storage_root: storage_root.clone(),
            sign_key,
            device: device.map(|(metadata, signer)| {
                DeviceSessionProvider::configured(weak.clone(), metadata, signer)
            }),
            #[cfg(feature = "updates")]
            identity: self.identity,
            #[cfg(feature = "updates")]
            host_user_token_provider: self.host_user_token_provider,
            #[cfg(feature = "updates")]
            credential_vault,
            #[cfg(feature = "updates")]
            consent_ui: self.consent_ui,
            #[cfg(all(feature = "im", feature = "updates"))]
            app_im,
            #[cfg(feature = "updates")]
            virtual_file_prefix,
            #[cfg(all(feature = "file", feature = "updates", not(target_arch = "wasm32")))]
            path_resolver: self.path_resolver,
            #[cfg(all(feature = "media", feature = "updates", not(target_arch = "wasm32")))]
            media_processor: self.media_processor,
            #[cfg(all(feature = "media", feature = "updates", not(target_arch = "wasm32")))]
            media_composition_processor: self.media_composition_processor,
            #[cfg(feature = "updates")]
            tickets: Default::default(),
            #[cfg(feature = "updates")]
            launch_cache,
            #[cfg(feature = "updates")]
            launch_gate: Default::default(),
            #[cfg(all(feature = "store", feature = "updates", not(target_arch = "wasm32")))]
            bindings: crate::app_session::ApplicationBindings::with_store_backend(
                self.store_backend,
            ),
            #[cfg(all(
                feature = "updates",
                any(not(feature = "store"), target_arch = "wasm32")
            ))]
            bindings: Default::default(),
            #[cfg(all(feature = "file", feature = "updates", not(target_arch = "wasm32")))]
            open_uploads: Default::default(),
            #[cfg(all(feature = "file", feature = "updates", target_arch = "wasm32"))]
            open_uploads: send_wrapper::SendWrapper::new(Default::default()),
            readiness: tokio::sync::watch::channel(crate::readiness::ReadinessVector::default()).0,
            closing: Default::default(),
            shutdown_result: OnceLock::new(),
            #[cfg(not(target_arch = "wasm32"))]
            runtime,
            #[cfg(not(target_arch = "wasm32"))]
            native_log,
        });
        instances.insert(storage_root, Arc::downgrade(&instance));
        instance.log_lifecycle(
            tracing::Level::INFO,
            "initialized platform SDK foundation",
            None,
        );
        Ok(instance)
    }
}

/// Resolve the nearest existing directory without creating or enumerating files.
#[cfg(not(target_arch = "wasm32"))]
fn normalize_storage_root(input: &Path) -> SdkResult<PathBuf> {
    if input.as_os_str().is_empty() || input.components().any(|part| part == Component::ParentDir) {
        return Err(SdkError::ConfigurationError(
            "invalid SDK storage root".into(),
        ));
    }
    let absolute = std::path::absolute(input)
        .map_err(|_| SdkError::ConfigurationError("invalid SDK storage root".into()))?;
    let mut existing = absolute.as_path();
    let mut missing = Vec::new();
    loop {
        match std::fs::canonicalize(existing) {
            Ok(path) if path.is_dir() => {
                return Ok(missing
                    .into_iter()
                    .rev()
                    .fold(path, |root, part| root.join(part)));
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && std::fs::symlink_metadata(existing)
                        .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound) =>
            {
                match (existing.file_name(), existing.parent()) {
                    (Some(name), Some(parent)) => {
                        missing.push(name);
                        existing = parent;
                    }
                    _ => break,
                }
            }
            _ => break,
        }
    }
    Err(SdkError::ConfigurationError(
        "invalid SDK storage root".into(),
    ))
}

/// Browser storage is scoped by a single database name.
#[cfg(target_arch = "wasm32")]
fn normalize_storage_root(input: &Path) -> SdkResult<PathBuf> {
    match (input.components().next(), input.components().count()) {
        (Some(Component::Normal(name)), 1) if input.as_os_str() == name => Ok(input.to_owned()),
        _ => Err(SdkError::ConfigurationError(
            "invalid SDK database name".into(),
        )),
    }
}

/// Validate the issued wire strings without retaining decoded secret bytes.
fn validate_host_credentials(host_key: &str, host_secret: &str) -> SdkResult<()> {
    let valid_id = host_key.strip_prefix("hk_").is_some_and(|id| {
        id.len() == 24 && id.bytes().all(|b| matches!(b, b'A'..=b'Z' | b'2'..=b'7'))
    });
    let mut decoded = Zeroizing::new([0; 32]);
    if !valid_id
        || host_secret.len() != 43
        || URL_SAFE_NO_PAD.decode_slice(host_secret, decoded.as_mut_slice()) != Ok(32)
    {
        return Err(SdkError::ConfigurationError(
            "invalid host credentials".into(),
        ));
    }
    Ok(())
}

/// Checks the shape of a single language tag before using it in request metadata.
fn validate_locale(locale: &str) -> SdkResult<()> {
    let mut subtags = locale.split('-');
    let language = subtags.next().unwrap_or_default();
    let valid = locale.len() <= 128
        && (1..=8).contains(&language.len())
        && language.bytes().all(|byte| byte.is_ascii_alphabetic())
        && subtags.all(|tag| {
            (1..=8).contains(&tag.len()) && tag.bytes().all(|byte| byte.is_ascii_alphanumeric())
        });
    if !valid {
        return Err(SdkError::config("invalid host locale"));
    }
    Ok(())
}

/// Convert the issued credential into the key used for request signing.
fn derive_and_clear_host_secret(
    host_key: &str,
    host_secret: &mut Zeroizing<String>,
) -> Zeroizing<[u8; 32]> {
    let sign_key = derive_sign_key(host_key, host_secret);
    host_secret.zeroize();
    sign_key
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Constructs a platform reply without making a network request.
    fn reply(status: u16, body: &[u8]) -> crate::platform_http::PlatformReply {
        crate::platform_http::PlatformReply {
            status,
            body: Zeroizing::new(body.to_vec()),
            #[cfg(all(feature = "file", feature = "updates", not(target_arch = "wasm32")))]
            location: None,
            #[cfg(feature = "updates")]
            retry_after: None,
        }
    }

    /// OAuth errors without a numeric code still classify as platform errors.
    #[test]
    fn decodes_oauth_error_without_platform_code() {
        let error = reply(400, br#"{"error":"invalid_grant"}"#)
            .decode::<mp_contract::OauthDeviceSession>()
            .unwrap_err();
        assert_eq!(error.error_code(), 3411);
    }

    /// SC-07: every nonzero code and validation-range member survives actual envelope decoding.
    #[test]
    fn maps_every_server_error_code_from_the_contract() {
        use crate::RetryClass;
        use serde_json::{json, Value};

        let catalog: Value =
            serde_json::from_str(include_str!("../../../docs/contracts/error-codes.json")).unwrap();
        let codes = catalog["codes"].as_array().unwrap();
        let ranges = catalog["ranges"].as_array().unwrap();
        let exact = codes.iter().map(|entry| {
            let code = entry["code"].as_i64().unwrap();
            (code..=code, entry)
        });
        let ranged = ranges.iter().map(|entry| {
            (
                entry["from"].as_i64().unwrap()..=entry["to"].as_i64().unwrap(),
                entry,
            )
        });
        let mut seen = std::collections::HashSet::new();
        for (range, entry) in exact.chain(ranged) {
            for code in range.filter(|code| *code != 0) {
                assert!(seen.insert(code));
                let body = json!({"code": code, "data": {"not_the_success_dto": true}});
                let status = u16::try_from(entry["http"].as_u64().unwrap()).unwrap();
                let error = reply(status, body.to_string().as_bytes())
                    .decode::<mp_contract::OauthDeviceSession>()
                    .unwrap_err();
                let failure = error.as_platform_error().unwrap();
                let expected_class = catalog["retry_classes"][code.to_string()]
                    .as_str()
                    .unwrap_or("R0");
                let expected_class: RetryClass =
                    serde_json::from_value(json!(expected_class)).unwrap();
                assert_eq!(i64::from(error.error_code()), code);
                assert_eq!(
                    failure.error_key,
                    entry["i18n_key"].as_str().unwrap(),
                    "{code}"
                );
                assert_eq!(failure.retry_class, expected_class, "{code}");
                assert_eq!(
                    error.is_retryable(),
                    entry["retryable"].as_bool().unwrap(),
                    "{code}"
                );
            }
        }
        assert_eq!(seen.len() + 1, crate::codes::CODES.len());
    }

    /// Explicit codes and server-supplied metadata take precedence over RFC and dictionary defaults.
    #[test]
    fn preserves_platform_error_metadata_without_logging_response_text() {
        let body = br#"{"code":3402,"error":"invalid_grant","error_key":"issuer.revoked",
            "message":"fixture issuer text","error_description":"unused fallback",
            "request_id":"fixture-request","details":{"reason":"fixture detail"}}"#;
        let error = reply(401, body)
            .decode::<mp_contract::OauthDeviceSession>()
            .unwrap_err();
        let failure = error.as_platform_error().unwrap();
        assert_eq!(failure.code, 3402);
        assert_eq!(failure.error_key, "issuer.revoked");
        assert_eq!(failure.message, "fixture issuer text");
        assert_eq!(failure.request_id.as_deref(), Some("fixture-request"));
        assert_eq!(
            failure.details.as_ref().unwrap()["reason"],
            "fixture detail"
        );
        assert!(!format!("{error} {error:?}").contains("fixture"));
    }

    /// RFC inference is scoped to OAuth error HTTP statuses and never overrides an explicit code.
    #[test]
    fn restricts_oauth_fallback_to_rfc_error_responses() {
        let body = br#"{"error":"invalid_grant"}"#;
        let dist = reply(400, body).decode::<mp_contract::DistManifestTokenRotate>();
        assert!(matches!(
            dist,
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::NetworkError(_),
                ..
            })
        ));
        let success = reply(200, body).decode::<mp_contract::OauthDeviceSession>();
        assert!(matches!(
            success,
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::SerializationError(_),
                ..
            })
        ));
        for invalid in [
            br#"{"error":"invalid_grant","code":0}"#.as_slice(),
            br#"{"error":"invalid_grant","code":null}"#,
            br#"{"error":"invalid_grant","code":"3411"}"#,
            br#"{"error":"unknown_oauth_error"}"#,
        ] {
            let result = reply(400, invalid).decode::<mp_contract::OauthDeviceSession>();
            assert!(matches!(
                result,
                Err(crate::SdkError {
                    diagnostic: crate::SdkErrorKind::NetworkError(_),
                    ..
                })
            ));
        }
    }

    /// The SDK retains the fixture's signing key and wipes the original credential buffer.
    #[test]
    fn should_clear_the_original_host_secret_buffer_after_hkdf() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../docs/contracts/fixtures/host-key-kdf.json"
        ))
        .unwrap();
        let raw_host_key: Vec<u8> =
            serde_json::from_value(fixture["host_key_bytes"].clone()).unwrap();
        let host_key = format!("hk_{}", data_encoding::BASE32_NOPAD.encode(&raw_host_key));
        let secret: Vec<u8> =
            serde_json::from_value(fixture["secret_random_bytes"].clone()).unwrap();
        let expected: [u8; 32] = serde_json::from_value(fixture["sign_key_bytes"].clone()).unwrap();
        let mut input = Zeroizing::new(URL_SAFE_NO_PAD.encode(secret));
        let original_len = input.len();
        let original_buffer = input.as_ptr();

        let derived = derive_and_clear_host_secret(&host_key, &mut input);

        assert_eq!(*derived, expected);
        assert_eq!(input.as_ptr(), original_buffer);
        assert!(input.capacity() >= original_len);
        // SAFETY: The original bytes were initialized, the allocation is still live and
        // unchanged, and reading the backing Vec does not rely on the String's new length.
        let snapshot = unsafe {
            let buffer = input.as_mut_vec();
            std::slice::from_raw_parts(buffer.as_ptr(), original_len)
        };
        assert!(snapshot.iter().all(|byte| *byte == 0));
        assert!(input.is_empty());
    }
}
