//! Browser bindings for the platform host SDK.

use std::{
    cell::RefCell,
    future::Future,
    rc::{Rc, Weak},
    sync::Arc,
};

use js_sys::{Function, Reflect, Uint8Array};
use mp_sdk_core::{
    app_session::{AppSession, BindOptions, HostTokenRefreshReason, HostUserTokenProvider},
    developer_auth::{ConsentDecision, ConsentPrompt, ConsentUi},
    device_session::DeviceSigner,
    native_account::{NativeLoginIdKind, NativeLoginProof, NativeOtpPurpose},
    MpConfig, MpSdk as CoreSdk, MpSdkBuilder, SdkError,
};
use send_wrapper::SendWrapper;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use wasm_bindgen::{prelude::*, JsCast};
use zeroize::{Zeroize, Zeroizing};

use crate::device_signer::{sign_device, SignatureError};

#[cfg(feature = "im")]
mod im;
#[cfg(feature = "im")]
pub use im::WasmAppImClient;

#[wasm_bindgen(typescript_custom_section)]
const HOST_TYPES: &str = r#"
export interface HostConfiguration {
    hostKey: string;
    hostSecret: string;
    baseUrl: string;
    authIssuer?: string;
    storageRoot: string;
    deviceId: string;
    nativeAccount?: boolean;
    virtualFilePrefix?: string;
    im?: { wireAppRef: string; noisePrivateKey: Uint8Array | number[] };
}
export interface HostDevicePorts {
    devicePublicKey: Uint8Array;
    signDevice(input: Uint8Array): Uint8Array | Promise<Uint8Array>;
    showConsent?(prompt: HostConsentPrompt, signal: AbortSignal): HostConsentDecision | Promise<HostConsentDecision>;
    hostUserTokenProvider?: HostUserTokenProvider;
}
export interface HostUserTokenProvider {
    /** Reads the current mapped host token from memory. */
    currentToken(): string | null;
    /** Schedules a host refresh after Auth rejects the device session. */
    requestRefresh(reason: 'rejected'): void | Promise<void>;
}
export type NativeOtpPurpose = 'register' | 'login';
export type NativeLoginIdKind = 'email' | 'phone';
export type NativeLoginProof = { password: string; otp?: never } | { otp: string; password?: never };
export interface HostConsentPrompt {
    app: { name: string; icon?: string };
    scopes: { scope: string; title: string; description: string }[];
}
export type HostConsentDecision = { decision: 'deny' } | { decision: 'approve'; granted_scopes: string[] };
export interface HostLaunchPlan {
    allowed: boolean;
    app_id?: string;
    reason: string | null;
    action: string | null;
    ticket: string | null;
    manifest_url: string | null;
    entry_path: string | null;
    from_cache?: boolean;
    version_code?: number;
}
export interface HostReadiness {
    foundation: 'cold' | 'ready' | 'stopping' | 'stopped';
    account: 'unbound' | 'binding' | 'authenticated' | 'reauth_required' | 'revoked';
    connection: 'offline' | 'connecting' | 'online' | 'degraded';
    im: 'disabled' | 'syncing' | 'caught_up' | 'recovering';
    p2p: 'disabled' | 'stopped' | 'discovering' | 'running';
    store: 'disabled' | 'ready' | 'migrating' | 'failed';
    capabilities: string[];
    contract_release_id: string | null;
}
"#;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostConfig {
    host_key: String,
    host_secret: String,
    base_url: String,
    auth_issuer: Option<String>,
    storage_root: String,
    device_id: String,
    #[serde(default)]
    native_account: bool,
    virtual_file_prefix: Option<String>,
    im: Option<ImConfig>,
}

#[derive(Deserialize, Zeroize)]
#[serde(untagged, deny_unknown_fields)]
enum BrowserLoginProof {
    Password { password: String },
    Otp { otp: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImConfig {
    wire_app_ref: String,
    noise_private_key: Vec<u8>,
}

struct HostDeviceSigner {
    public_key: [u8; 32],
    callback: SendWrapper<Function>,
}

struct BrowserConsentUi(SendWrapper<Function>);

struct BrowserHostTokenProvider {
    receiver: SendWrapper<JsValue>,
    current_token: SendWrapper<Function>,
    request_refresh: SendWrapper<Function>,
}

impl BrowserHostTokenProvider {
    /// Resolves the optional trusted host port and checks both callbacks before opening the SDK.
    fn from_ports(ports: &JsValue) -> Result<Option<Self>, JsValue> {
        let receiver = Reflect::get(ports, &"hostUserTokenProvider".into())
            .map_err(|_| failure(1001, "invalid hostUserTokenProvider port"))?;
        if receiver.is_undefined() {
            return Ok(None);
        }
        let method = |name: &str| {
            Reflect::get(&receiver, &name.into())
                .ok()
                .and_then(|value| value.dyn_into::<Function>().ok())
                .map(SendWrapper::new)
                .ok_or_else(|| failure(1001, "hostUserTokenProvider requires both callbacks"))
        };
        Ok(Some(Self {
            current_token: method("currentToken")?,
            request_refresh: method("requestRefresh")?,
            receiver: SendWrapper::new(receiver),
        }))
    }
}

impl HostUserTokenProvider for BrowserHostTokenProvider {
    /// Reads the callback synchronously and treats an invalid result as a missing credential.
    fn current_token(&self) -> Option<String> {
        self.current_token.call0(&self.receiver).ok()?.as_string()
    }

    /// Dispatches the rejection notification and consumes a failed asynchronous callback.
    fn request_refresh(&self, reason: HostTokenRefreshReason) {
        let reason = match reason {
            HostTokenRefreshReason::Rejected => "rejected",
        };
        match self
            .request_refresh
            .call1(&self.receiver, &JsValue::from_str(reason))
        {
            Ok(result) if !result.is_undefined() => {
                let promise = js_sys::Promise::resolve(&result);
                wasm_bindgen_futures::spawn_local(async move {
                    if wasm_bindgen_futures::JsFuture::from(promise).await.is_err() {
                        tracing::debug!("browser host token refresh callback rejected");
                    }
                });
            }
            Err(_) => tracing::debug!("browser host token refresh callback threw"),
            Ok(_) => {}
        }
    }
}

struct AbortConsent(Option<web_sys::AbortController>);

impl Drop for AbortConsent {
    /// Closes the browser prompt when the binding or ticket ends during user interaction.
    fn drop(&mut self) {
        if let Some(controller) = &self.0 {
            controller.abort();
        }
    }
}

#[async_trait::async_trait(?Send)]
impl ConsentUi for BrowserConsentUi {
    /// Calls only the trusted host's UI with the issuer display data and a cancellation signal.
    async fn decide(&self, prompt: ConsentPrompt) -> mp_sdk_core::SdkResult<ConsentDecision> {
        let error = || SdkError::Internal("browser consent UI failed".into());
        let payload = prompt
            .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
            .map_err(|_| error())?;
        let controller = web_sys::AbortController::new().map_err(|_| error())?;
        let signal = controller.signal();
        let mut abort = AbortConsent(Some(controller));
        let response = self
            .0
            .call2(&JsValue::UNDEFINED, &payload, signal.as_ref())
            .map_err(|_| error())?;
        let response = wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&response))
            .await
            .map_err(|_| error())?;
        abort.0.take();
        serde_wasm_bindgen::from_value(response).map_err(|_| error())
    }
}

#[async_trait::async_trait(?Send)]
impl DeviceSigner for HostDeviceSigner {
    /// Returns the key the browser enrolled with the platform.
    fn public_key(&self) -> [u8; 32] {
        self.public_key
    }

    /// Delegates signing to the browser's device key.
    async fn sign(&self, input: &[u8]) -> mp_sdk_core::SdkResult<[u8; 64]> {
        sign_device(&self.callback, input)
            .await
            .map_err(|error| match error {
                SignatureError::Rejected => {
                    SdkError::NetworkError("browser device signer rejected the request".into())
                }
                SignatureError::Malformed => SdkError::AuthenticationError(
                    "browser device signer must return a 64-byte Uint8Array".into(),
                ),
            })
    }
}

struct HostState {
    sdk: RefCell<Option<Arc<CoreSdk>>>,
    closed: watch::Sender<()>,
}

impl HostState {
    /// Clones a live instance before invoking Rust operations or JavaScript callbacks.
    fn sdk(&self) -> Result<Arc<CoreSdk>, JsValue> {
        self.sdk.borrow().as_ref().cloned().ok_or_else(stopped)
    }

    /// Stops in-flight work when this handle shuts down.
    async fn run<T, Fut>(&self, operation: impl FnOnce(Arc<CoreSdk>) -> Fut) -> Result<T, JsValue>
    where
        Fut: Future<Output = Result<T, JsValue>>,
    {
        let mut closed = self.closed.subscribe();
        let sdk = self.sdk()?;
        tokio::select! {
            biased;
            _ = closed.changed() => Err(stopped()),
            result = operation(sdk) => result,
        }
    }

    /// Releases the host handle and wakes its subscriptions.
    fn close(&self) {
        if self.sdk.borrow_mut().take().is_some() {
            self.closed.send_replace(());
        }
    }
}

/// One platform host instance.
#[wasm_bindgen]
pub struct MpSdk {
    state: Rc<HostState>,
}

#[wasm_bindgen]
impl MpSdk {
    /// Builds a browser host from configuration and device ports.
    pub async fn create(
        #[wasm_bindgen(unchecked_param_type = "HostConfiguration")] config: JsValue,
        #[wasm_bindgen(unchecked_param_type = "HostDevicePorts")] ports: JsValue,
    ) -> Result<MpSdk, JsValue> {
        let input: HostConfig = serde_wasm_bindgen::from_value(config)
            .map_err(|_| failure(1001, "invalid host configuration"))?;
        let config = MpConfig {
            host_key: input.host_key,
            host_secret: input.host_secret.into(),
            base_url: input.base_url,
            storage_root: input.storage_root.into(),
        };
        let public_key = Reflect::get(&ports, &"devicePublicKey".into())
            .ok()
            .and_then(|value| value.dyn_into::<Uint8Array>().ok())
            .filter(|key| key.length() == 32)
            .ok_or_else(|| failure(1001, "devicePublicKey must be a 32-byte Uint8Array"))?;
        let callback = Reflect::get(&ports, &"signDevice".into())
            .ok()
            .and_then(|value| value.dyn_into::<Function>().ok())
            .ok_or_else(|| failure(1001, "signDevice must be a function"))?;
        let mut key = [0; 32];
        public_key.copy_to(&mut key);
        let signer = Arc::new(HostDeviceSigner {
            public_key: key,
            callback: SendWrapper::new(callback),
        });
        let mut builder = MpSdkBuilder::new(config).device(&input.device_id, "web", signer);
        let consent = Reflect::get(&ports, &"showConsent".into())
            .map_err(|_| failure(1001, "invalid showConsent port"))?;
        if !consent.is_undefined() {
            let callback = consent
                .dyn_into::<Function>()
                .map_err(|_| failure(1001, "showConsent must be a function"))?;
            builder = builder.consent_ui(Arc::new(BrowserConsentUi(SendWrapper::new(callback))));
        }
        if let Some(provider) = BrowserHostTokenProvider::from_ports(&ports)? {
            builder = builder.host_user_token_provider(Arc::new(provider));
        }
        if input.native_account {
            builder = builder.identity(mp_sdk_core::HostIdentity::Native);
        }
        if let Some(issuer) = input.auth_issuer {
            builder = builder.auth_issuer(issuer);
        }
        if let Some(prefix) = input.virtual_file_prefix {
            builder = builder.virtual_file_prefix(prefix);
        }
        if let Some(im) = input.im {
            builder = configure_im(builder, im)?;
        }
        let sdk = builder.build().await.map_err(sdk_failure)?;
        Ok(Self {
            state: Rc::new(HostState {
                sdk: RefCell::new(Some(sdk)),
                closed: watch::Sender::new(()),
            }),
        })
    }

    /// Performs the device registration and launch check for a mini-program.
    #[wasm_bindgen(js_name = prepareLaunch, unchecked_return_type = "HostLaunchPlan")]
    pub async fn prepare_launch(&self, app_id: String) -> Result<JsValue, JsValue> {
        self.state
            .run(|sdk| async move {
                let plan = sdk.prepare_launch(&app_id).await.map_err(sdk_failure)?;
                object(&plan)
            })
            .await
    }

    /// Verifies a ticket against this host and canonical application.
    #[wasm_bindgen(js_name = verifyLaunchTicket)]
    pub fn verify_launch_ticket(&self, ticket: &str, app_id: &str) -> Result<(), JsValue> {
        self.state
            .sdk()?
            .verify_launch_ticket(ticket, app_id)
            .map_err(sdk_failure)
    }

    /// Invalidates one launch when the host destroys its container.
    #[wasm_bindgen(js_name = closeLaunchTicket)]
    pub fn close_launch_ticket(&self, ticket: &str, app_id: &str) -> Result<(), JsValue> {
        self.state
            .sdk()?
            .close_launch_ticket(ticket, app_id)
            .map_err(sdk_failure)
    }

    /// Admits one ticket to the current device account.
    #[wasm_bindgen(js_name = bindApp)]
    pub async fn bind_app(
        &self,
        app_id: String,
        ticket: String,
        host_user_token: Option<String>,
    ) -> Result<WasmAppSession, JsValue> {
        let session = self
            .state
            .run(|sdk| async move {
                sdk.bind_app(
                    &app_id,
                    BindOptions {
                        launch_ticket: &ticket,
                        host_user_token: host_user_token.as_deref(),
                    },
                )
                .await
                .map_err(sdk_failure)
            })
            .await?;
        Ok(WasmAppSession {
            session,
            host: Rc::downgrade(&self.state),
        })
    }

    /// Detaches the app account. An IM build clears its browser outbox if keep_data is false.
    #[wasm_bindgen(js_name = unbindApp)]
    pub async fn unbind_app(&self, app_id: String, keep_data: bool) -> Result<(), JsValue> {
        self.state
            .run(|sdk| async move {
                sdk.unbind_app(&app_id, keep_data)
                    .await
                    .map_err(sdk_failure)
            })
            .await
    }

    /// Exchanges the host's refreshed token for the current device account.
    #[wasm_bindgen(js_name = updateHostUserToken)]
    pub async fn update_host_user_token(&self, token: String) -> Result<(), JsValue> {
        self.state
            .run(|sdk| async move { sdk.update_host_user_token(token).await.map_err(sdk_failure) })
            .await
    }

    /// Requests a native account verification code and returns its lifetime in seconds.
    #[wasm_bindgen(js_name = requestNativeOtp)]
    pub async fn request_native_otp(
        &self,
        login_id: String,
        #[wasm_bindgen(unchecked_param_type = "NativeOtpPurpose")] purpose: JsValue,
    ) -> Result<f64, JsValue> {
        let purpose = match purpose.as_string().as_deref() {
            Some("register") => NativeOtpPurpose::Register,
            Some("login") => NativeOtpPurpose::Login,
            _ => return Err(failure(1001, "invalid native OTP purpose")),
        };
        self.state
            .run(|sdk| async move {
                sdk.native_account()
                    .map_err(sdk_failure)?
                    .request_code(&login_id, purpose)
                    .await
                    .map(|ttl| ttl.as_secs_f64())
                    .map_err(sdk_failure)
            })
            .await
    }

    /// Registers an account, returning its public platform user reference.
    #[wasm_bindgen(js_name = registerNativeAccount)]
    pub async fn register_native_account(
        &self,
        login_id: String,
        #[wasm_bindgen(unchecked_param_type = "NativeLoginIdKind")] kind: JsValue,
        password: String,
        otp: String,
    ) -> Result<String, JsValue> {
        let password = Zeroizing::new(password);
        let otp = Zeroizing::new(otp);
        let kind = match kind.as_string().as_deref() {
            Some("email") => NativeLoginIdKind::Email,
            Some("phone") => NativeLoginIdKind::Phone,
            _ => return Err(failure(1001, "invalid native login identifier kind")),
        };
        self.state
            .run(|sdk| async move {
                sdk.native_account()
                    .map_err(sdk_failure)?
                    .register(&login_id, kind, &password, &otp)
                    .await
                    .map_err(sdk_failure)
            })
            .await
    }

    /// Signs in using exactly one proof and retains the bound session in the SDK.
    #[wasm_bindgen(js_name = loginNativeAccount)]
    pub async fn login_native_account(
        &self,
        login_id: String,
        #[wasm_bindgen(unchecked_param_type = "NativeLoginProof")] proof: JsValue,
    ) -> Result<String, JsValue> {
        let secret = Zeroizing::new(
            serde_wasm_bindgen::from_value(proof)
                .map_err(|_| failure(1001, "invalid native login proof"))?,
        );
        self.state
            .run(|sdk| async move {
                let proof = match &*secret {
                    BrowserLoginProof::Password { password } => {
                        NativeLoginProof::Password(password)
                    }
                    BrowserLoginProof::Otp { otp } => NativeLoginProof::Otp(otp),
                };
                sdk.native_account()
                    .map_err(sdk_failure)?
                    .login(&login_id, proof)
                    .await
                    .map_err(sdk_failure)
            })
            .await
    }

    /// Clears the host account and all bound app credentials on this device.
    #[wasm_bindgen(js_name = onHostLogout)]
    pub async fn on_host_logout(&self) -> Result<(), JsValue> {
        self.state
            .run(|sdk| async move { sdk.on_host_logout().await.map_err(sdk_failure) })
            .await
    }

    /// Routes one JSON bridge call with its trusted container app ID if available.
    #[wasm_bindgen(js_name = bridgeInvoke)]
    pub async fn bridge_invoke(
        &self,
        module: &str,
        event: &str,
        data_json: &str,
        platform_app_id: Option<String>,
    ) -> Result<String, JsValue> {
        self.state
            .run(|sdk| async move {
                sdk.bridge_invoke_async(module, event, data_json, platform_app_id.as_deref())
                    .await
                    .map(|value| value.to_string())
                    .map_err(|error| {
                        bridge_failure(error, mp_sdk_core::bridge::qualified_bridge_event(event))
                    })
            })
            .await
    }

    /// Applies one host callback to all readiness watches under the exact same ticket.
    #[wasm_bindgen(js_name = bridgeSubscribe)]
    pub fn bridge_subscribe(
        &self,
        module: &str,
        ticket: &str,
        #[wasm_bindgen(unchecked_param_type = "(eventJson: string) => void")] callback: Function,
        platform_app_id: Option<String>,
    ) -> Result<WasmSubscription, JsValue> {
        let mut source = self
            .state
            .sdk()?
            .bridge_subscribe(module, ticket, platform_app_id.as_deref())
            .map_err(|error| {
                bridge_failure(
                    error,
                    mp_sdk_core::bridge::qualified_bridge_subscription(module),
                )
            })?;
        let cancel = Box::new(source.cancellation());
        let mut closed = self.state.closed.subscribe();
        wasm_bindgen_futures::spawn_local(async move {
            loop {
                let event = tokio::select! {
                    biased;
                    _ = closed.changed() => break,
                    event = source.next() => event,
                };
                let Some(event) = event else { break };
                let Ok(message) = serde_json::to_string(&event) else {
                    break;
                };
                if callback
                    .call1(&JsValue::UNDEFINED, &message.into())
                    .is_err()
                {
                    tracing::debug!("browser bridge callback failed");
                    break;
                }
            }
        });
        Ok(WasmSubscription { cancel })
    }

    /// Lists the compiled Web modules for registration before a mini-program starts.
    #[wasm_bindgen(js_name = compiledBridgeModules, unchecked_return_type = "string[]")]
    pub fn compiled_bridge_modules(&self) -> Result<JsValue, JsValue> {
        let _sdk = self.state.sdk()?;
        object(&mp_sdk_core::bridge::compiled_bridge_modules())
    }

    /// Returns the host foundation's current readiness.
    #[wasm_bindgen(unchecked_return_type = "HostReadiness")]
    pub fn readiness(&self) -> Result<JsValue, JsValue> {
        object(&self.state.sdk()?.readiness())
    }

    /// Closes this browser handle and stops its callbacks.
    pub async fn shutdown(&self) {
        self.state.close();
    }
}

impl Drop for MpSdk {
    /// Stops event delivery when the host frees its SDK handle.
    fn drop(&mut self) {
        self.state.close();
    }
}

/// A specific browser application's admitted launch ticket.
#[wasm_bindgen]
pub struct WasmAppSession {
    session: AppSession,
    host: Weak<HostState>,
}

#[wasm_bindgen]
impl WasmAppSession {
    /// Returns readiness for the admitted application.
    #[wasm_bindgen(unchecked_return_type = "HostReadiness")]
    pub fn readiness(&self) -> Result<JsValue, JsValue> {
        let _sdk = self.host.upgrade().ok_or_else(stopped)?.sdk()?;
        object(&self.session.readiness().map_err(sdk_failure)?)
    }

    /// Opens or resumes this application's authenticated IM connection.
    #[cfg(feature = "im")]
    #[wasm_bindgen(js_name = connectIm)]
    pub async fn connect_im(&self) -> Result<(), JsValue> {
        self.im().await.map(|_| ())
    }

    /// Registers a system notification token under this application's bound IM device.
    #[cfg(feature = "im")]
    #[wasm_bindgen(js_name = registerPushToken)]
    pub async fn register_push_token(
        &self,
        provider: crate::ImPushTokenProvider,
        token: String,
    ) -> Result<(), JsValue> {
        let host = self.host.upgrade().ok_or_else(stopped)?;
        host.run(|_sdk| async {
            let im = self.session.im().await.map_err(sdk_failure)?;
            im.register_push_token(provider.into(), token)
                .await
                .map_err(sdk_failure)
        })
        .await
    }
}

/// Cancellation handle retained by the browser's module callback.
#[wasm_bindgen]
pub struct WasmSubscription {
    cancel: Box<dyn Fn()>,
}

#[wasm_bindgen]
impl WasmSubscription {
    /// Stops the callback and releases the container's watches. Repeated calls are safe.
    pub fn cancel(&self) {
        (self.cancel)();
    }
}

impl Drop for WasmSubscription {
    /// Frees watchers when the browser releases the callback handle.
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Configures application IM from the host's independent Noise device key.
#[cfg(feature = "im")]
fn configure_im(builder: MpSdkBuilder, im: ImConfig) -> Result<MpSdkBuilder, JsValue> {
    let key: [u8; 32] = im
        .noise_private_key
        .try_into()
        .map_err(|_| failure(1001, "noisePrivateKey must be 32 bytes"))?;
    Ok(builder.im_wire2(&im.wire_app_ref, key))
}

/// Rejects IM settings in an artifact built without IM.
#[cfg(not(feature = "im"))]
fn configure_im(_builder: MpSdkBuilder, im: ImConfig) -> Result<MpSdkBuilder, JsValue> {
    drop((im.wire_app_ref, im.noise_private_key));
    Err(failure(9012, "IM is disabled"))
}

/// Serializes plain objects with the same field names as the Rust JSON bridge.
fn object(value: &impl Serialize) -> Result<JsValue, JsValue> {
    value
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|_| failure(1000, "could not serialize host response"))
}

/// Maps state errors without emitting raw configuration or host credentials.
fn failure(code: i32, message: &str) -> JsValue {
    let local = mp_sdk_core::LocalErrorInfo::for_code(code);
    serde_wasm_bindgen::to_value(&HostError {
        code,
        message,
        error_key: local.map(|info| info.error_key),
        retryable: local.map(|info| info.retryable),
        retry_class: local.map(|info| info.retry_class.as_str()),
    })
    .unwrap_or(JsValue::NULL)
}

#[derive(Serialize)]
struct HostError<'a> {
    code: i32,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_key: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retryable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_class: Option<&'static str>,
}

/// Preserves core platform error codes at the JS boundary.
fn sdk_failure(error: SdkError) -> JsValue {
    if matches!(error, SdkError::Parse(_) | SdkError::SerializationError(_)) {
        return failure(1000, "platform host operation failed");
    }
    match error.local_error() {
        Some(info) => failure(info.code, info.message("en-US")),
        None => failure(error.error_code(), "platform host operation failed"),
    }
}

/// Reports that a host handle has already been closed.
fn stopped() -> JsValue {
    failure(9010, "platform host is closed")
}

/// Serializes the bridge's stable, redacted failure envelope.
fn bridge_failure(error: mp_sdk_core::bridge::BridgeError, event: &'static str) -> JsValue {
    object(&error.to_failure_body(event)).unwrap_or_else(|error| error)
}
