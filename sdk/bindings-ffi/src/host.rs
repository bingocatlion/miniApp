//! UniFFI host entry point for platform application sessions.

use std::sync::Arc;

use mp_sdk_core::{
    app_session::{
        AppSession as CoreAppSession, BindOptions as CoreBindOptions, HostUserTokenProvider,
    },
    app_store::AppStoreBackend,
    bridge::{qualified_bridge_event, qualified_bridge_subscription, BridgeError},
    config::LoggingConfig as CoreLoggingConfig,
    device_session::DeviceSigner,
    logging::SdkLogSink as CoreLogSink,
    native_account::NativeLoginProof as CoreLoginProof,
    ModuleSet, MpConfig as CoreConfig, MpSdk as CoreSdk, MpSdkBuilder as CoreBuilder,
    SdkError as CoreError,
};
use zeroize::Zeroizing;

use crate::{error::FfiResult, runtime::InstanceRuntime, LogLevel, SdkError, StorageBackendType};

mod auth;
mod consent;
mod credential_store;
mod files;
mod media;
mod request;
mod store;
mod track;
mod virtual_files;
pub use auth::{AuthClient, AuthPrompt, Authorization, AuthorizeResult, UserInfo};
use consent::NativeConsentUi;
pub use consent::{
    ConsentCallback, ConsentDecision, ConsentPrompt, ConsentScope, PlatformConsentUi,
};
use credential_store::KeyedRefreshStore;
use credential_store::NativeCredentialStore;
pub use credential_store::{PlatformSecureCredentialStore, SecureStorage};
pub use files::{AppFileClient, OpenFileQueue};
pub use media::{
    AppVideoTask, CompressImageOptions, CompressVideoOptions, CompressedImage, MediaClient,
    MediaImageFormat, TranscodeVideoOptions, VideoAudioCodec, VideoCodec, VideoContainer,
    VideoQuality,
};
pub use mp_sdk_core::readiness::{
    AccountState as ReadinessAccount, ConnectionState as ReadinessConnection,
    FoundationState as ReadinessFoundation, ImState as ReadinessIm, P2pState as ReadinessP2p,
    ReadinessVector, StoreState as ReadinessStore,
};
pub use request::{
    RequestClient, TrustedRequestHeader, TrustedRequestMethod, TrustedRequestOptions,
    TrustedRequestResponse,
};
pub use store::StoreClient;
pub use track::{LaunchTrackEvent, LaunchTrackEventKind, TrackClient, TrackFlushResult};
use virtual_files::NativeVirtualPathResolver;
pub use virtual_files::VirtualPathResolver;

/// Native platform log level and optional output file within the SDK storage root.
pub struct LoggingConfig {
    /// Least severe log level delivered by the instance.
    pub level: LogLevel,
    /// Enables a private append-only file in addition to the callback.
    pub enable_file_logging: bool,
    /// Optional file name. The default is sdk.log.
    pub log_file_path: Option<String>,
    /// Emits newline-delimited JSON records in the file.
    pub enable_json_format: bool,
}

/// Native host callback for one redacted SDK event.
pub trait SdkLogSink: Send + Sync {
    /// Receives an event on the asynchronous log delivery worker.
    fn log(&self, level: LogLevel, target: String, message: String);
}

struct NativeLogSink(Arc<dyn SdkLogSink>);

impl CoreLogSink for NativeLogSink {
    /// Converts the core's tracing level and transfers the already sanitized event.
    fn log(&self, level: tracing::Level, target: &str, message: &str) {
        let level = match level {
            tracing::Level::TRACE => LogLevel::Trace,
            tracing::Level::DEBUG => LogLevel::Debug,
            tracing::Level::INFO => LogLevel::Info,
            tracing::Level::WARN => LogLevel::Warn,
            tracing::Level::ERROR => LogLevel::Error,
        };
        self.0.log(level, target.into(), message.into());
    }
}

/// Failure to invoke or attach a host bridge operation.
#[derive(Debug, thiserror::Error)]
pub enum BridgeCallError {
    /// The bridge rejected the request with a canonical v1 failure body.
    #[error("host bridge rejected the request")]
    Rejected { failure_json: String },
    /// The native executor failed before the bridge operation completed.
    #[error(transparent)]
    Runtime { reason: SdkError },
}

impl BridgeCallError {
    /// Projects a core rejection into the same wire body used by the Web and C ABI bridges.
    fn rejected(error: BridgeError, event: &'static str) -> Self {
        Self::Rejected {
            failure_json: error.to_failure_body(event).to_string(),
        }
    }
}

/// Typed failure of a native launch check, before any container starts.
#[derive(Debug, thiserror::Error)]
pub enum LaunchCheckError {
    /// A platform error, including 9001 when no offline decision is usable.
    #[error("platform launch check failed with code {code}")]
    Platform { code: i32 },
    /// A local SDK or native executor failure.
    #[error(transparent)]
    Sdk { reason: SdkError },
}

/// Preserves native authentication decisions that the host UI can act on.
#[derive(Debug, thiserror::Error)]
pub enum NativeAccountError {
    /// The platform rejected the authentication request with a catalog code.
    #[error("platform native account request failed with code {code}")]
    Platform { code: i32 },
    /// SDK configuration, transport or runtime failure.
    #[error(transparent)]
    Sdk {
        #[from]
        reason: SdkError,
    },
}

impl From<CoreError> for NativeAccountError {
    /// Keeps rejection codes without retaining potentially sensitive response text.
    fn from(error: CoreError) -> Self {
        match error {
            mp_sdk_core::SdkError {
                diagnostic: mp_sdk_core::SdkErrorKind::Api { code, .. },
                ..
            } => Self::Platform { code },
            mp_sdk_core::SdkError {
                diagnostic: mp_sdk_core::SdkErrorKind::Platform,
                record: failure,
                ..
            } => Self::Platform { code: failure.code },
            other => Self::Sdk {
                reason: other.into(),
            },
        }
    }
}

/// Exactly one credential for an existing native account.
#[derive(zeroize::Zeroize)]
pub enum NativeLoginProof {
    /// Account password.
    Password { password: String },
    /// Verification code issued for sign-in.
    Otp { otp: String },
}

pub use mp_sdk_core::app_session::HostTokenRefreshReason;
#[cfg(feature = "im")]
pub use mp_sdk_core::im::session::AppImMessage as ImMessageEvent;
pub use mp_sdk_core::mini_updates::launch::LaunchPlan;
pub use mp_sdk_core::native_account::{NativeLoginIdKind, NativeOtpPurpose};
pub use mp_sdk_core::SdkModule;

/// Host configuration accepted by the native SDK.
#[derive(Clone)]
pub struct MpConfig {
    pub host_key: String,
    pub host_secret: String,
    pub base_url: String,
    pub auth_issuer: Option<String>,
    pub storage_root: String,
    pub device_id: String,
    pub platform: String,
    pub device_public_key: Vec<u8>,
    pub virtual_file_prefix: Option<String>,
    #[cfg(feature = "im")]
    pub im: Option<MpWire2Config>,
}

/// Optional Wire2 configuration for the application's IM and P2P channels.
#[cfg(feature = "im")]
#[derive(Clone)]
pub struct MpWire2Config {
    pub app_ref: String,
    pub noise_private_key: Vec<u8>,
}

/// Authority used to admit an application container.
pub struct BindOptions {
    pub launch_ticket: String,
    pub host_user_token: Option<String>,
}

/// Platform-keystore port for the enrolled Ed25519 device key.
pub trait PlatformDeviceSigner: Send + Sync {
    /// Signs the exact SDK challenge and returns the raw 64-byte signature.
    fn sign_device(&self, input: Vec<u8>) -> FfiResult<Vec<u8>>;
}

/// Cached credentials and refresh notifications for a mapped native host.
pub trait PlatformHostUserTokenProvider: Send + Sync {
    /// Reads the current account's in-memory token from the SDK worker.
    fn current_token(&self) -> Option<String>;

    /// Schedules a refresh on the host's own executor and returns immediately.
    fn request_refresh(&self, reason: HostTokenRefreshReason);
}

struct NativeHostUserTokenProvider(Arc<dyn PlatformHostUserTokenProvider>);

impl HostUserTokenProvider for NativeHostUserTokenProvider {
    /// Reads the foreign host's cache after launch admission.
    fn current_token(&self) -> Option<String> {
        self.0.current_token()
    }

    /// Sends the rejection notice without blocking on host sign-in.
    fn request_refresh(&self, reason: HostTokenRefreshReason) {
        self.0.request_refresh(reason);
    }
}

struct NativeDeviceSigner {
    key: [u8; 32],
    callback: Arc<dyn PlatformDeviceSigner>,
}

#[async_trait::async_trait]
impl DeviceSigner for NativeDeviceSigner {
    /// Supplies the public key registered for the device.
    fn public_key(&self) -> [u8; 32] {
        self.key
    }

    /// Invokes the foreign keystore callback on a blocking worker.
    async fn sign(&self, input: &[u8]) -> mp_sdk_core::SdkResult<[u8; 64]> {
        let callback = self.callback.clone();
        let proof = input.to_vec();
        let signature = tokio::task::spawn_blocking(move || callback.sign_device(proof))
            .await
            .map_err(|_| CoreError::Internal("native device signer stopped".into()))?
            .map_err(|_| {
                CoreError::AuthenticationError("native device signer rejected proof".into())
            })?;
        signature.try_into().map_err(|_| {
            CoreError::AuthenticationError("invalid native device signature length".into())
        })
    }
}

/// Builds or reuses the native platform foundation.
pub struct MpSdkBuilder {
    foundation: tokio::sync::Mutex<HostFoundation>,
    auth_issuer: Option<String>,
    identity: mp_sdk_core::HostIdentity,
    device_id: String,
    platform: String,
    signer: Arc<NativeDeviceSigner>,
    host_token_provider: Option<Arc<NativeHostUserTokenProvider>>,
    virtual_file_prefix: Option<String>,
    #[cfg(feature = "im")]
    im: Option<(String, Zeroizing<[u8; 32]>)>,
    runtime: InstanceRuntime,
}

enum HostFoundation {
    Configured {
        config: CoreConfig,
        modules: ModuleSet,
        locale: Option<String>,
        store_limit_bytes: Option<u64>,
        store_backend: AppStoreBackend,
        logging: CoreLoggingConfig,
        log_sink: Option<Arc<NativeLogSink>>,
        consent_ui: Option<Arc<NativeConsentUi>>,
        credential_store: Option<Arc<NativeCredentialStore>>,
        path_resolver: Option<Arc<NativeVirtualPathResolver>>,
        media_processor: Option<Arc<crate::file::PlatformMediaProcessorAdapter>>,
        composition_processor: Option<Arc<crate::file::PlatformMediaCompositionProcessorAdapter>>,
    },
    Ready(Arc<MpSdk>),
}

impl MpSdkBuilder {
    /// Validates port key lengths and retains device credentials in zeroizing storage.
    pub fn new(config: MpConfig, signer: Arc<dyn PlatformDeviceSigner>) -> FfiResult<Self> {
        let host_secret = Zeroizing::new(config.host_secret);
        #[cfg(feature = "im")]
        let im = config
            .im
            .map(|im| {
                let bytes = Zeroizing::new(im.noise_private_key);
                let key = bytes
                    .as_slice()
                    .try_into()
                    .map_err(|_| SdkError::configuration_error())?;
                Ok::<_, SdkError>((im.app_ref, Zeroizing::new(key)))
            })
            .transpose()?;
        let key = config
            .device_public_key
            .try_into()
            .map_err(|_| SdkError::configuration_error())?;
        Ok(Self {
            foundation: tokio::sync::Mutex::new(HostFoundation::Configured {
                config: CoreConfig {
                    host_key: config.host_key,
                    host_secret,
                    base_url: config.base_url,
                    storage_root: config.storage_root.into(),
                },
                modules: ModuleSet::compiled(),
                locale: None,
                store_limit_bytes: None,
                store_backend: AppStoreBackend::default(),
                logging: CoreLoggingConfig::default(),
                log_sink: None,
                consent_ui: None,
                credential_store: None,
                path_resolver: None,
                media_processor: None,
                composition_processor: None,
            }),
            auth_issuer: config.auth_issuer,
            identity: mp_sdk_core::HostIdentity::Mapped,
            device_id: config.device_id,
            platform: config.platform,
            signer: Arc::new(NativeDeviceSigner {
                key,
                callback: signer,
            }),
            host_token_provider: None,
            virtual_file_prefix: config.virtual_file_prefix,
            #[cfg(feature = "im")]
            im,
            runtime: InstanceRuntime::default(),
        })
    }

    /// Builds a mapped host that obtains missing credentials from its live account cache.
    pub fn for_mapped_account(
        config: MpConfig,
        signer: Arc<dyn PlatformDeviceSigner>,
        provider: Arc<dyn PlatformHostUserTokenProvider>,
    ) -> FfiResult<Self> {
        let mut builder = Self::new(config, signer)?;
        builder.host_token_provider = Some(Arc::new(NativeHostUserTokenProvider(provider)));
        Ok(builder)
    }

    /// Builds a host whose account session is issued and revoked by the platform.
    pub fn for_native_account(
        config: MpConfig,
        signer: Arc<dyn PlatformDeviceSigner>,
    ) -> FfiResult<Self> {
        let mut builder = Self::new(config, signer)?;
        builder.identity = mp_sdk_core::HostIdentity::Native;
        Ok(builder)
    }

    /// Selects the modules enabled by this instance before it is built.
    pub fn set_modules(&self, modules: Vec<SdkModule>) -> FfiResult<()> {
        let mut foundation = self
            .foundation
            .try_lock()
            .map_err(|_| SdkError::already_exists())?;
        let HostFoundation::Configured {
            modules: selected, ..
        } = &mut *foundation
        else {
            return Err(SdkError::already_exists());
        };
        *selected = modules
            .into_iter()
            .fold(ModuleSet::empty(), ModuleSet::with);
        Ok(())
    }

    /// Selects the locale used by this instance before its first successful build.
    pub fn set_locale(&self, locale: String) -> FfiResult<()> {
        let mut foundation = self
            .foundation
            .try_lock()
            .map_err(|_| SdkError::already_exists())?;
        let HostFoundation::Configured { locale: slot, .. } = &mut *foundation else {
            return Err(SdkError::already_exists());
        };
        *slot = Some(locale);
        Ok(())
    }

    /// Sets the application Store limit before the first successful build.
    pub fn set_store_limit_bytes(&self, limit_bytes: u64) -> FfiResult<()> {
        let mut foundation = self
            .foundation
            .try_lock()
            .map_err(|_| SdkError::already_exists())?;
        let HostFoundation::Configured {
            store_limit_bytes, ..
        } = &mut *foundation
        else {
            return Err(SdkError::already_exists());
        };
        *store_limit_bytes = Some(limit_bytes);
        Ok(())
    }

    /// Chooses persistent SQLite or instance-local memory for the native app Store.
    pub fn set_storage_backend(&self, backend: StorageBackendType) -> FfiResult<()> {
        let mut foundation = self
            .foundation
            .try_lock()
            .map_err(|_| SdkError::already_exists())?;
        let HostFoundation::Configured { store_backend, .. } = &mut *foundation else {
            return Err(SdkError::already_exists());
        };
        *store_backend = match backend {
            StorageBackendType::Memory => AppStoreBackend::Memory,
            StorageBackendType::Sqlite => AppStoreBackend::Sqlite,
            StorageBackendType::IndexedDb => {
                return Err(CoreError::api_failure(
                    9012,
                    "IndexedDB requires a browser Store".into(),
                )
                .into());
            }
        };
        Ok(())
    }

    /// Sets instance-wide log filtering and file output before build.
    pub fn set_logging(&self, config: LoggingConfig) -> FfiResult<()> {
        let mut foundation = self
            .foundation
            .try_lock()
            .map_err(|_| SdkError::already_exists())?;
        let HostFoundation::Configured { logging, .. } = &mut *foundation else {
            return Err(SdkError::already_exists());
        };
        let level = match config.level {
            LogLevel::Trace => "trace",
            LogLevel::Debug => "debug",
            LogLevel::Info => "info",
            LogLevel::Warn => "warn",
            LogLevel::Error => "error",
        };
        *logging = CoreLoggingConfig {
            level: level.into(),
            enable_file_logging: config.enable_file_logging,
            log_file_path: config.log_file_path,
            enable_json_format: config.enable_json_format,
        };
        Ok(())
    }

    /// Installs the host log sink before the first successful build.
    pub fn set_log_sink(&self, sink: Arc<dyn SdkLogSink>) -> FfiResult<()> {
        let mut foundation = self
            .foundation
            .try_lock()
            .map_err(|_| SdkError::already_exists())?;
        let HostFoundation::Configured { log_sink, .. } = &mut *foundation else {
            return Err(SdkError::already_exists());
        };
        if log_sink
            .as_ref()
            .is_none_or(|slot| !Arc::ptr_eq(&slot.0, &sink))
        {
            *log_sink = Some(Arc::new(NativeLogSink(sink)));
        }
        Ok(())
    }

    /// Installs the trusted host's UI before initialization starts.
    pub fn set_consent_ui(&self, ui: Arc<dyn PlatformConsentUi>) -> FfiResult<()> {
        let mut foundation = self
            .foundation
            .try_lock()
            .map_err(|_| SdkError::already_exists())?;
        let HostFoundation::Configured { consent_ui, .. } = &mut *foundation else {
            return Err(SdkError::already_exists());
        };
        *consent_ui = Some(Arc::new(NativeConsentUi(ui)));
        Ok(())
    }

    /// Installs the host's durable credential backend before initialization starts.
    pub fn set_secure_credential_store(
        &self,
        store: Arc<dyn PlatformSecureCredentialStore>,
    ) -> FfiResult<()> {
        let mut foundation = self
            .foundation
            .try_lock()
            .map_err(|_| SdkError::already_exists())?;
        let HostFoundation::Configured {
            credential_store, ..
        } = &mut *foundation
        else {
            return Err(SdkError::already_exists());
        };
        *credential_store = Some(Arc::new(NativeCredentialStore::new(store)));
        Ok(())
    }

    /// Installs a keyed protected store using the same vault as the compatibility setter.
    pub fn set_secure_storage(&self, storage: Arc<dyn SecureStorage>) -> FfiResult<()> {
        self.set_secure_credential_store(Arc::new(KeyedRefreshStore(storage)))
    }

    /// Initializes without contacting the platform and preserves core instance reuse.
    pub async fn build(&self) -> FfiResult<Arc<MpSdk>> {
        let mut foundation = self.foundation.lock().await;
        let (
            config,
            modules,
            locale,
            store_limit_bytes,
            store_backend,
            logging,
            log_sink,
            consent_ui,
            credentials,
            path_resolver,
            media_processor,
            composition_processor,
        ) = match &*foundation {
            HostFoundation::Configured {
                config,
                modules,
                locale,
                store_limit_bytes,
                store_backend,
                logging,
                log_sink,
                consent_ui,
                credential_store,
                path_resolver,
                media_processor,
                composition_processor,
            } => (
                config,
                modules,
                locale,
                store_limit_bytes,
                store_backend,
                logging,
                log_sink,
                consent_ui,
                credential_store,
                path_resolver,
                media_processor,
                composition_processor,
            ),
            HostFoundation::Ready(sdk) => {
                if sdk.core.readiness().foundation != mp_sdk_core::readiness::FoundationState::Ready
                {
                    return Err(SdkError::already_exists());
                }
                return Ok(sdk.clone());
            }
        };
        let mut builder = CoreBuilder::new(CoreConfig {
            host_key: config.host_key.clone(),
            host_secret: config.host_secret.clone(),
            base_url: config.base_url.clone(),
            storage_root: config.storage_root.clone(),
        })
        .device(&self.device_id, &self.platform, self.signer.clone())
        .identity(self.identity)
        .modules(*modules)
        .store_backend(*store_backend)
        .logging(logging.clone());
        if let Some(sink) = log_sink {
            builder = builder.log_sink(sink.clone());
        }
        if let Some(locale) = locale {
            builder = builder.locale(locale);
        }
        if let Some(limit_bytes) = store_limit_bytes {
            builder = builder.store_limit_bytes(*limit_bytes);
        }
        if let Some(issuer) = &self.auth_issuer {
            builder = builder.auth_issuer(issuer);
        }
        if let Some(provider) = &self.host_token_provider {
            builder = builder.host_user_token_provider(provider.clone());
        }
        if let Some(ui) = consent_ui {
            builder = builder.consent_ui(ui.clone());
        }
        if let Some(credentials) = credentials {
            builder = builder.secure_credential_store(credentials.clone());
        }
        if let Some(resolver) = path_resolver {
            builder = builder.path_resolver(resolver.clone());
        }
        if let Some(processor) = media_processor {
            builder = builder.media_processor(processor.clone());
        }
        if let Some(processor) = composition_processor {
            builder = builder.media_composition_processor(processor.clone());
        }
        if let Some(prefix) = &self.virtual_file_prefix {
            builder = builder.virtual_file_prefix(prefix);
        }
        #[cfg(feature = "im")]
        if let Some((app_ref, key)) = &self.im {
            builder = builder.im_wire2(app_ref, **key);
        }
        let core = self.runtime.run_local(move || builder.build()).await??;
        self.runtime
            .install_log_dispatch(core.native_log_dispatch());
        let sdk = Arc::new(MpSdk {
            core,
            runtime: self.runtime.clone(),
        });
        *foundation = HostFoundation::Ready(sdk.clone());
        Ok(sdk)
    }
}

/// Owns one native platform host instance.
pub struct MpSdk {
    core: Arc<CoreSdk>,
    runtime: InstanceRuntime,
}

/// An admitted native application on the current host.
pub struct AppSession {
    core: CoreAppSession,
    runtime: InstanceRuntime,
}

impl MpSdk {
    /// Gets the launch plan after authenticating the host's device.
    pub async fn prepare_launch(&self, app_id: String) -> FfiResult<LaunchPlan> {
        Ok(self.dispatch_launch(app_id).await??)
    }

    /// Gets the same launch plan while preserving platform failure codes.
    pub async fn prepare_launch_with_details(
        &self,
        app_id: String,
    ) -> Result<LaunchPlan, LaunchCheckError> {
        self.dispatch_launch(app_id)
            .await
            .map_err(|reason| LaunchCheckError::Sdk { reason })?
            .map_err(|error| match error {
                mp_sdk_core::SdkError {
                    diagnostic: mp_sdk_core::SdkErrorKind::Api { code, .. },
                    ..
                } => LaunchCheckError::Platform { code },
                mp_sdk_core::SdkError {
                    diagnostic: mp_sdk_core::SdkErrorKind::Platform,
                    record: failure,
                    ..
                } => LaunchCheckError::Platform { code: failure.code },
                error => LaunchCheckError::Sdk {
                    reason: error.into(),
                },
            })
    }

    /// Runs the same device enrollment and policy check for both binding surfaces.
    async fn dispatch_launch(&self, app_id: String) -> FfiResult<Result<LaunchPlan, CoreError>> {
        let core = self.core.clone();
        self.runtime
            .run_local(move || async move { core.prepare_launch(&app_id).await })
            .await
    }

    /// Checks this host's ticket and application before opening the container.
    pub fn verify_launch_ticket(&self, ticket: String, app_id: String) -> FfiResult<()> {
        Ok(self.core.verify_launch_ticket(&ticket, &app_id)?)
    }

    /// Invalidates a closed application container's launch ticket.
    pub fn close_launch_ticket(&self, ticket: String, app_id: String) -> FfiResult<()> {
        Ok(self.core.close_launch_ticket(&ticket, &app_id)?)
    }

    /// Binds the approved launch to a device account.
    pub async fn bind_app(
        &self,
        app_id: String,
        options: BindOptions,
    ) -> FfiResult<Arc<AppSession>> {
        Ok(self.dispatch_bind(app_id, options).await??)
    }

    /// Binds a native account and preserves 9011 so trusted hosts can prompt for sign-in.
    pub async fn bind_native_app(
        &self,
        app_id: String,
        launch_ticket: String,
    ) -> Result<Arc<AppSession>, NativeAccountError> {
        self.core.native_account()?;
        Ok(self
            .dispatch_bind(
                app_id,
                BindOptions {
                    launch_ticket,
                    host_user_token: None,
                },
            )
            .await??)
    }

    /// Dispatches both bindings on this SDK's executor before choosing the foreign error type.
    async fn dispatch_bind(
        &self,
        app_id: String,
        options: BindOptions,
    ) -> FfiResult<Result<Arc<AppSession>, CoreError>> {
        let core = self.core.clone();
        let core = self
            .runtime
            .run_local(move || async move {
                let ticket = Zeroizing::new(options.launch_ticket);
                let host_token = options.host_user_token.map(Zeroizing::new);
                core.bind_app(
                    &app_id,
                    CoreBindOptions {
                        launch_ticket: &ticket,
                        host_user_token: host_token.as_ref().map(|token| token.as_str()),
                    },
                )
                .await
            })
            .await?;
        Ok(core.map(|core| {
            Arc::new(AppSession {
                core,
                runtime: self.runtime.clone(),
            })
        }))
    }

    /// Ends an application binding and optionally clears its local data.
    pub async fn unbind_app(&self, app_id: String, keep_data: bool) -> FfiResult<()> {
        let core = self.core.clone();
        Ok(self
            .runtime
            .run_local(move || async move { core.unbind_app(&app_id, keep_data).await })
            .await??)
    }

    /// Exchanges the host's refreshed token on this instance's executor.
    pub async fn update_host_user_token(&self, token: String) -> FfiResult<()> {
        let core = self.core.clone();
        Ok(self
            .runtime
            .run_local(move || async move { core.update_host_user_token(token).await })
            .await??)
    }

    /// Requests a scoped verification code and returns its lifetime in seconds.
    pub async fn request_native_otp(
        &self,
        login_id: String,
        purpose: NativeOtpPurpose,
    ) -> Result<u64, NativeAccountError> {
        let core = self.core.clone();
        Ok(self
            .runtime
            .run_local(move || async move {
                core.native_account()?
                    .request_code(&login_id, purpose)
                    .await
                    .map(|ttl| ttl.as_secs())
            })
            .await??)
    }

    /// Registers a platform account and binds its session to this device.
    pub async fn register_native_account(
        &self,
        login_id: String,
        kind: NativeLoginIdKind,
        password: String,
        otp: String,
    ) -> Result<String, NativeAccountError> {
        let core = self.core.clone();
        let password = Zeroizing::new(password);
        let otp = Zeroizing::new(otp);
        Ok(self
            .runtime
            .run_local(move || async move {
                core.native_account()?
                    .register(&login_id, kind, &password, &otp)
                    .await
            })
            .await??)
    }

    /// Signs in with one proof and caches the resulting bound device session.
    pub async fn login_native_account(
        &self,
        login_id: String,
        proof: NativeLoginProof,
    ) -> Result<String, NativeAccountError> {
        let core = self.core.clone();
        let secret = Zeroizing::new(proof);
        Ok(self
            .runtime
            .run_local(move || async move {
                let proof = match &*secret {
                    NativeLoginProof::Password { password } => CoreLoginProof::Password(password),
                    NativeLoginProof::Otp { otp } => CoreLoginProof::Otp(otp),
                };
                core.native_account()?.login(&login_id, proof).await
            })
            .await??)
    }

    /// Revokes the current host account and its bound applications.
    pub async fn on_host_logout(&self) -> FfiResult<()> {
        let core = self.core.clone();
        Ok(self
            .runtime
            .run_local(move || async move { core.on_host_logout().await })
            .await??)
    }

    /// Reads a snapshot of the foundation, account and transport axes for this SDK.
    pub fn readiness(&self) -> ReadinessVector {
        self.core.readiness()
    }

    /// Serializes readiness together with the bridge modules enabled by this foundation.
    pub fn readiness_json(&self) -> FfiResult<String> {
        #[derive(serde::Serialize)]
        struct HostReadiness {
            #[serde(flatten)]
            vector: ReadinessVector,
            modules: Vec<&'static str>,
        }

        serde_json::to_string(&HostReadiness {
            vector: self.readiness(),
            modules: self.core.enabled_bridge_modules(),
        })
        .map_err(|_| SdkError::serialization_error())
    }

    /// Dispatches one JSON event for the exact approved container.
    pub async fn bridge_invoke(
        &self,
        module: String,
        event: String,
        data_json: String,
        platform_app_id: Option<String>,
    ) -> FfiResult<String> {
        let qualified = qualified_bridge_event(&event);
        self.dispatch_bridge(module, event, data_json, platform_app_id)
            .await?
            .map_err(|error| bridge_failure(error, qualified))
    }

    /// Sends authorized bridge events to an off-thread native callback.
    pub fn bridge_subscribe(
        &self,
        module: String,
        ticket: String,
        listener: Arc<dyn EventListener>,
        platform_app_id: Option<String>,
    ) -> FfiResult<Arc<Subscription>> {
        self.attach_bridge_listener(&module, &ticket, listener, platform_app_id.as_deref())
            .map_err(|error| bridge_failure(error, qualified_bridge_subscription(&module)))
    }

    /// Calls the bridge and retains its protocol rejection.
    pub async fn bridge_invoke_with_details(
        &self,
        module: String,
        event: String,
        data_json: String,
        platform_app_id: Option<String>,
    ) -> Result<String, BridgeCallError> {
        let qualified = qualified_bridge_event(&event);
        self.dispatch_bridge(module, event, data_json, platform_app_id)
            .await
            .map_err(|reason| BridgeCallError::Runtime { reason })?
            .map_err(|error| BridgeCallError::rejected(error, qualified))
    }

    /// Attaches a bridge listener and retains any admission rejection.
    pub fn bridge_subscribe_with_details(
        &self,
        module: String,
        ticket: String,
        listener: Arc<dyn EventListener>,
        platform_app_id: Option<String>,
    ) -> Result<Arc<Subscription>, BridgeCallError> {
        self.attach_bridge_listener(&module, &ticket, listener, platform_app_id.as_deref())
            .map_err(|error| {
                BridgeCallError::rejected(error, qualified_bridge_subscription(&module))
            })
    }

    /// Runs the same bridge router for both native invocation entry points.
    async fn dispatch_bridge(
        &self,
        module: String,
        event: String,
        data_json: String,
        platform_app_id: Option<String>,
    ) -> FfiResult<Result<String, BridgeError>> {
        let core = self.core.clone();
        self.runtime
            .run_local(move || async move {
                core.bridge_invoke_async(&module, &event, &data_json, platform_app_id.as_deref())
                    .await
                    .map(|reply| reply.to_string())
            })
            .await
    }

    /// Attaches the same cancellable native event delivery for both subscription entry points.
    fn attach_bridge_listener(
        &self,
        module: &str,
        ticket: &str,
        listener: Arc<dyn EventListener>,
        platform_app_id: Option<&str>,
    ) -> Result<Arc<Subscription>, BridgeError> {
        let mut stream = self
            .core
            .bridge_subscribe(module, ticket, platform_app_id)?;
        let cancel = Box::new(stream.cancellation());
        self.core.runtime().spawn(async move {
            while let Some(event) = stream.next().await {
                let Ok(json) = serde_json::to_string(&event) else {
                    break;
                };
                let listener = listener.clone();
                if tokio::task::spawn_blocking(move || listener.on_event(json))
                    .await
                    .is_err()
                {
                    tracing::debug!("native host bridge callback failed");
                    break;
                }
            }
        });
        Ok(Arc::new(Subscription { cancel }))
    }

    /// Stops the platform SDK instance and releases its active work.
    pub async fn shutdown(&self) -> FfiResult<()> {
        let core = self.core.clone();
        Ok(self
            .runtime
            .run_local(move || async move { core.shutdown().await })
            .await??)
    }
}

impl AppSession {
    /// Reads the current readiness axes and capabilities approved for this launch ticket.
    pub fn readiness(&self) -> FfiResult<ReadinessVector> {
        Ok(self.core.readiness()?)
    }

    /// Opens developer OAuth for the current bound application and launch ticket.
    pub fn auth(&self) -> Result<Arc<AuthClient>, NativeAccountError> {
        self.core.user_ref()?;
        Ok(Arc::new(AuthClient::new(
            self.core.clone(),
            self.runtime.clone(),
        )))
    }

    /// Opens the local Store allowed by the application's current launch ticket.
    pub fn store(&self) -> FfiResult<Arc<StoreClient>> {
        Ok(Arc::new(StoreClient::new(
            self.core.store()?,
            self.runtime.clone(),
        )))
    }

    /// Receives committed private messages for the same launch across Wire2 reconnects.
    #[cfg(feature = "im")]
    pub fn subscribe_im_messages(
        &self,
        listener: Arc<dyn ImMessageListener>,
    ) -> FfiResult<Arc<Subscription>> {
        use mp_sdk_core::im::session::AppImMessageEvent;
        use tokio_util::sync::CancellationToken;

        let mut messages = self.core.subscribe_im_messages()?;
        let cancel = CancellationToken::new();
        let stopped = cancel.clone();
        let app = self.core.clone();
        self.runtime.executor().spawn(async move {
            loop {
                let event = tokio::select! {
                    biased;
                    () = stopped.cancelled() => break,
                    event = messages.next() => event,
                };
                let Some(event) = event else { break };
                let (stopped, app, listener) = (stopped.clone(), app.clone(), listener.clone());
                if tokio::task::spawn_blocking(move || {
                    if stopped.is_cancelled() || app.user_ref().is_err() {
                        return;
                    }
                    match event {
                        AppImMessageEvent::Message(message) => listener.on_message(message),
                        AppImMessageEvent::HistoryRequired { skipped } => {
                            listener.on_history_required(skipped);
                        }
                    }
                })
                .await
                .is_err()
                {
                    tracing::debug!("native IM message callback failed");
                    break;
                }
            }
        });
        Ok(Arc::new(Subscription {
            cancel: Box::new(move || cancel.cancel()),
        }))
    }

    /// Opens the PLAIN Wire2 channel and its persistent outbox for this launch.
    #[cfg(feature = "im")]
    pub async fn im(&self) -> FfiResult<Arc<crate::ImClient>> {
        Ok(self.dispatch_im().await??)
    }

    /// Opens the bound channel while preserving structured platform rejections.
    #[cfg(feature = "im")]
    pub async fn im_with_details(
        &self,
    ) -> Result<Arc<crate::ImClient>, crate::PlatformImOpenError> {
        self.dispatch_im()
            .await
            .map_err(|reason| crate::PlatformImOpenError::OpenFailed { reason })?
            .map_err(Into::into)
    }

    /// Runs the bound opening on the instance executor and retains the core rejection.
    #[cfg(feature = "im")]
    async fn dispatch_im(&self) -> FfiResult<Result<Arc<crate::ImClient>, CoreError>> {
        let app = self.core.clone();
        Ok(self
            .runtime
            .run_local(move || async move { app.im().await })
            .await?
            .map(|session| Arc::new(crate::ImClient::bound(session, self.runtime.clone()))))
    }

    /// Opens IM interactively, asking for its scope only when the issuer requires consent.
    #[cfg(feature = "im")]
    pub async fn im_with_consent(&self) -> Result<Arc<crate::ImClient>, NativeAccountError> {
        let app = self.core.clone();
        let session = self
            .runtime
            .run_local(move || async move { app.im_with_consent().await })
            .await??;
        Ok(Arc::new(crate::ImClient::bound(
            session,
            self.runtime.clone(),
        )))
    }

    /// Registers a system notification token under this application's bound IM device.
    #[cfg(feature = "im")]
    pub async fn register_push_token(
        &self,
        provider: crate::ImPushTokenProvider,
        token: String,
    ) -> FfiResult<()> {
        let app = self.core.clone();
        Ok(self
            .runtime
            .run_local_to_completion(move || async move {
                app.im()
                    .await?
                    .register_push_token(provider.into(), token)
                    .await
            })
            .await??)
    }

    /// Opens the approved application's P2P client.
    #[cfg(feature = "p2p")]
    pub fn p2p(&self) -> FfiResult<Arc<crate::app_p2p::P2pClient>> {
        Ok(Arc::new(crate::app_p2p::P2pClient::new(
            self.core.p2p()?,
            self.runtime.clone(),
        )))
    }

    /// Returns the canonical application ID.
    pub fn app_id(&self) -> String {
        self.core.namespace().app_id().to_owned()
    }

    /// Reads the account reference while the application remains bound.
    pub fn user_ref(&self) -> FfiResult<String> {
        Ok(self.core.user_ref()?)
    }
}

/// Native callback for an authorized platform bridge subscription.
pub trait EventListener: Send + Sync {
    /// Receives one JSON event on an SDK worker.
    fn on_event(&self, event_json: String);
}

/// Listener for committed private messages on the SDK's callback worker.
#[cfg(feature = "im")]
pub trait ImMessageListener: Send + Sync {
    /// Receives the committed message and its canonical history position.
    fn on_message(&self, message: ImMessageEvent);

    /// Requests a local history refresh when this listener falls behind.
    fn on_history_required(&self, skipped: u64);
}

/// Releases the host subscription when cancelled or dropped.
pub struct Subscription {
    cancel: Box<dyn Fn() + Send + Sync>,
}

impl Subscription {
    /// Ends this subscription from any thread.
    pub fn cancel(&self) {
        (self.cancel)();
    }
}

impl Drop for Subscription {
    /// Cancels pending delivery when the foreign owner releases the subscription.
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Converts the bridge rejection for callers of the legacy native methods.
fn bridge_failure(error: BridgeError, event: &'static str) -> SdkError {
    mp_sdk_core::SdkError::api_failure(error.error_code(), error.to_failure_body(event).to_string())
        .into()
}
