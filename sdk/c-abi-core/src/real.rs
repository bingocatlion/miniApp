//! Adapts the platform SDK to the shared native host C ABI.

use std::{
    cell::Cell,
    collections::HashMap,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use mp_sdk_core::{
    app_session::{AppSession, BindOptions},
    bridge::{compiled_bridge_modules, qualified_bridge_event},
    device_session::DeviceSigner,
    mini_updates::launch::LaunchOptions,
    runtime::RuntimeHolder,
    HostIdentity, MpConfig, MpSdk, MpSdkBuilder, SdkError, SdkErrorRecord, SdkResult,
};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::{
    callbacks::{Completion, EventSink},
    error::FfiError,
    kernel::{BridgeCall, SdkKernel},
    ports::HostPorts,
    threading::mark_current_thread_as_blocking_pool,
};

mod credential_store;
#[cfg(feature = "im")]
mod im;
mod mapped_host;
mod native_account;
#[cfg(feature = "p2p-iroh")]
mod p2p;

#[derive(Deserialize)]
struct Config {
    host_key: String,
    host_secret: String,
    base_url: String,
    auth_issuer: Option<String>,
    storage_root: PathBuf,
    device_id: String,
    device_public_key_b64: String,
    platform: Option<String>,
    virtual_file_prefix: Option<String>,
    locale: Option<String>,
    #[serde(default)]
    native_account: bool,
    #[serde(default)]
    mapped_host_token_port: bool,
    #[serde(default)]
    secure_credential_store_port: bool,
    #[cfg(feature = "im")]
    im: Option<im::WireConfig>,
    #[cfg(not(feature = "im"))]
    im: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BindAuthority {
    launch_ticket: String,
    host_user_token: Option<String>,
}

/// Initializes the real platform SDK without executing any host callbacks on the caller thread.
pub(crate) fn create(
    config: &str,
    ports: Arc<dyn HostPorts>,
) -> Result<Arc<dyn SdkKernel>, FfiError> {
    let config: Config = serde_json::from_str(config)
        .map_err(|_| FfiError::invalid_with_reason("invalid_config"))?;
    let public_key = URL_SAFE_NO_PAD
        .decode(config.device_public_key_b64)
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(|| FfiError::invalid_params(&["device_public_key_b64"]))?;
    let stopped = CancellationToken::new();
    let signer = Arc::new(PortSigner {
        public_key,
        ports: ports.clone(),
        stopped: stopped.clone(),
    });
    let runtime = RuntimeHolder::new(None).map_err(sdk_error)?;
    let mut builder = MpSdkBuilder::new(MpConfig {
        host_key: config.host_key,
        host_secret: Zeroizing::new(config.host_secret),
        base_url: config.base_url,
        storage_root: config.storage_root,
    })
    .device(
        &config.device_id,
        config.platform.as_deref().unwrap_or("harmony"),
        signer,
    )
    .runtime(runtime.handle().clone());
    if config.native_account {
        builder = builder.identity(HostIdentity::Native).consent_ui(Arc::new(
            native_account::PortConsent::new(ports.clone(), stopped.clone()),
        ));
    }
    if config.mapped_host_token_port {
        builder = builder.host_user_token_provider(Arc::new(mapped_host::PortHostTokenProvider {
            ports: ports.clone(),
            stopped: stopped.clone(),
            runtime: runtime.handle().clone(),
        }));
    }
    if config.secure_credential_store_port {
        builder = builder
            .secure_credential_store(Arc::new(credential_store::PortCredentialStore::new(ports)));
    }
    if let Some(issuer) = config.auth_issuer {
        builder = builder.auth_issuer(issuer);
    }
    if let Some(prefix) = config.virtual_file_prefix {
        builder = builder.virtual_file_prefix(prefix);
    }
    #[cfg(feature = "im")]
    if let Some(config) = config.im {
        builder = config.apply(builder)?;
    }
    #[cfg(not(feature = "im"))]
    if config.im.is_some() {
        return Err(FfiError::surface_disabled("im_not_compiled"));
    }
    Ok(Arc::new(RealKernel {
        state: Arc::new(State {
            sdk: builder.build_foundation().map_err(sdk_error)?,
            tickets: Mutex::new(HashMap::new()),
            app_sessions: Mutex::new(HashMap::new()),
            subscriptions: Mutex::new(HashMap::new()),
            locale: config.locale.unwrap_or_else(|| "zh-CN".into()),
            stopped,
        }),
        runtime,
        #[cfg(feature = "im")]
        im_worker: std::sync::OnceLock::new(),
    }))
}

struct PortSigner {
    public_key: [u8; 32],
    ports: Arc<dyn HostPorts>,
    stopped: CancellationToken,
}

#[async_trait::async_trait]
impl DeviceSigner for PortSigner {
    /// Returns the enrolled public key without entering the foreign runtime.
    fn public_key(&self) -> [u8; 32] {
        self.public_key
    }

    /// Calls the non-exportable signing key on a marked blocking worker.
    async fn sign(&self, message: &[u8]) -> SdkResult<[u8; 64]> {
        #[derive(Deserialize)]
        struct Signature {
            signature_b64: String,
        }

        let body = json!({"message_b64": URL_SAFE_NO_PAD.encode(message)}).to_string();
        let ports = self.ports.clone();
        let stopped = self.stopped.clone();
        tokio::task::spawn_blocking(move || {
            mark_current_thread_as_blocking_pool();
            if stopped.is_cancelled() {
                return Err(mp_sdk_core::SdkError::not_initialized());
            }
            let response = ports.call("device.sign", &body).map_err(|error| {
                mp_sdk_core::SdkError::api_failure(error.code, "device signing port failed".into())
            })?;
            let signature = response
                .and_then(|value| serde_json::from_str::<Signature>(&value).ok())
                .and_then(|value| URL_SAFE_NO_PAD.decode(value.signature_b64).ok())
                .and_then(|bytes| <[u8; 64]>::try_from(bytes).ok());
            signature
                .ok_or_else(|| SdkError::AuthenticationError("invalid device signature".into()))
        })
        .await
        .map_err(|_| SdkError::Internal("device signer worker stopped".into()))?
    }
}

struct RealKernel {
    state: Arc<State>,
    runtime: RuntimeHolder,
    #[cfg(feature = "im")]
    im_worker: std::sync::OnceLock<tokio_util::task::LocalPoolHandle>,
}

struct State {
    sdk: Arc<MpSdk>,
    tickets: Mutex<HashMap<String, Zeroizing<String>>>,
    app_sessions: Mutex<HashMap<String, BoundApp>>,
    subscriptions: Mutex<HashMap<u64, Arc<Subscription>>>,
    locale: String,
    stopped: CancellationToken,
}

struct BoundApp {
    app: AppSession,
    ticket_digest: [u8; 32],
    #[cfg(feature = "im")]
    im: Option<Arc<mp_sdk_core::im::session::AppImSession>>,
    #[cfg(feature = "p2p-iroh")]
    p2p: p2p::Resources,
}

impl State {
    /// Fences new subscriptions and synchronous port operations while closing the host.
    fn stop(&self) {
        self.stopped.cancel();
        self.app_sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clear();
        let entries =
            std::mem::take(&mut *self.subscriptions.lock().unwrap_or_else(|e| e.into_inner()));
        for (id, subscription) in entries {
            subscription.stop(id);
        }
    }

    /// Removes invalid app handles even if an unbind or logout reports a cleanup failure.
    fn prune_app_sessions(&self) {
        self.app_sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|_, bound| bound.app.user_ref().is_ok());
    }

    /// Reuses the same local ID for an already-bound launch and account epoch.
    fn retain_app_session(
        &self,
        app: AppSession,
        ticket_digest: [u8; 32],
    ) -> Result<String, FfiError> {
        let mut sessions = self
            .app_sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if self.stopped.is_cancelled() {
            return Err(FfiError::not_initialized());
        }
        app.user_ref().map_err(sdk_error)?;
        sessions.retain(|_, bound| bound.app.user_ref().is_ok());
        if let Some((id, _)) = sessions.iter().find(|(_, bound)| {
            bound.ticket_digest == ticket_digest
                && bound.app.namespace() == app.namespace()
                && bound.app.epoch() == app.epoch()
        }) {
            return Ok(id.clone());
        }
        let id = NEXT_APP_SESSION.fetch_add(1, Ordering::Relaxed).to_string();
        sessions.insert(
            id.clone(),
            BoundApp {
                app,
                ticket_digest,
                #[cfg(feature = "im")]
                im: None,
                #[cfg(feature = "p2p-iroh")]
                p2p: p2p::Resources::default(),
            },
        );
        Ok(id)
    }
}

impl Drop for RealKernel {
    /// Prevents stream callbacks from outliving the opaque C handle.
    fn drop(&mut self) {
        self.state.stop();
    }
}

static NEXT_SUBSCRIPTION: AtomicU64 = AtomicU64::new(1);
static NEXT_APP_SESSION: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static DELIVERING: Cell<u64> = const { Cell::new(0) };
}

struct Subscription {
    sink: Mutex<Option<EventSink>>,
    cancelled: CancellationToken,
    cancel_stream: Box<dyn Fn() + Send + Sync>,
}

impl Subscription {
    /// Stops further delivery and drains any foreign callback already in progress.
    fn stop(&self, id: u64) {
        self.cancelled.cancel();
        (self.cancel_stream)();
        if DELIVERING.with(Cell::get) != id {
            self.sink.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
    }

    /// Invokes a live callback while holding its unsubscribe gate.
    fn deliver(&self, id: u64, json: &str) {
        let sink = self.sink.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(sink) = sink.as_ref().filter(|_| !self.cancelled.is_cancelled()) {
            DELIVERING.with(|current| current.set(id));
            sink.emit(id, json);
            DELIVERING.with(|current| current.set(0));
        }
    }
}

impl SdkKernel for RealKernel {
    /// Dispatches the typed bridge handler and preserves its wire error and request ID.
    fn bridge_invoke(&self, call: BridgeCall, done: Completion) {
        let state = self.state.clone();
        self.runtime.handle().spawn(async move {
            let qualified = qualified_bridge_event(&call.event);
            if state.stopped.is_cancelled() {
                let error = FfiError::not_initialized();
                done.reject(error.code, &error.to_bridge_fail_json(qualified, None));
                return;
            }
            match state
                .sdk
                .bridge_invoke_async(
                    &call.module,
                    &call.event,
                    &call.data_json,
                    call.platform_app_id.as_deref(),
                )
                .await
            {
                Ok(response) => done.resolve(&response.to_string()),
                Err(error) => done.reject(
                    error.error_code(),
                    &error.to_failure_body(qualified).to_string(),
                ),
            }
        });
    }

    /// Opens the real SDK bridge stream and returns an opaque callback id.
    fn bridge_subscribe(
        &self,
        module: &str,
        ticket: &str,
        sink: EventSink,
    ) -> Result<u64, FfiError> {
        let mut entries = self
            .state
            .subscriptions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.state.stopped.is_cancelled() {
            return Err(FfiError::not_initialized());
        }
        let mut stream = self
            .state
            .sdk
            .bridge_subscribe(module, ticket, None)
            .map_err(|error| FfiError::new(error.error_code(), "bridge subscription rejected"))?;
        let id = NEXT_SUBSCRIPTION.fetch_add(1, Ordering::Relaxed);
        let subscription = Arc::new(Subscription {
            sink: Mutex::new(Some(sink)),
            cancelled: CancellationToken::new(),
            cancel_stream: Box::new(stream.cancellation()),
        });
        entries.insert(id, subscription.clone());
        let state = self.state.clone();
        self.runtime.handle().spawn(async move {
            loop {
                let event = tokio::select! {
                    biased;
                    () = subscription.cancelled.cancelled() => break,
                    event = stream.next() => event,
                };
                let Some(event) = event else { break };
                let Ok(body) = serde_json::to_string(&event) else {
                    break;
                };
                subscription.deliver(id, &body);
            }
            state
                .subscriptions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
        });
        Ok(id)
    }

    /// Cancels delivery before releasing the caller's callback context.
    fn unsubscribe(&self, sub_id: u64) {
        let subscription = self
            .state
            .subscriptions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&sub_id);
        if let Some(subscription) = subscription {
            subscription.stop(sub_id);
        }
    }

    /// Obtains a real distribution decision and retains the current canonical ticket for the host.
    fn prepare_launch(&self, app_id: &str, done: Completion) {
        let state = self.state.clone();
        let selector = app_id.to_owned();
        self.runtime.handle().spawn(async move {
            if state.stopped.is_cancelled() {
                done.reject_err(&FfiError::not_initialized());
                return;
            }
            match state
                .sdk
                .prepare_launch_with(
                    &selector,
                    LaunchOptions {
                        locale: &state.locale,
                        ..Default::default()
                    },
                )
                .await
            {
                Ok(plan) => {
                    if let (Some(app_id), Some(ticket)) = (&plan.app_id, &plan.ticket) {
                        let mut tickets = state.tickets.lock().unwrap_or_else(|e| e.into_inner());
                        tickets.retain(|app, ticket| {
                            state.sdk.verify_launch_ticket(ticket, app).is_ok()
                        });
                        if state.sdk.verify_launch_ticket(ticket, app_id).is_ok() {
                            tickets.insert(app_id.clone(), Zeroizing::new(ticket.clone()));
                        }
                    }
                    match serde_json::to_string(&plan) {
                        Ok(json) => done.resolve(&json),
                        Err(_) => done.reject_err(&FfiError::general("serialize_launch_plan")),
                    }
                }
                Err(error) => done.reject_err(&sdk_error(error)),
            }
        });
    }

    /// Cross-checks the ticket using the platform SDK instead of trusting the C caller.
    fn verify_launch_ticket(&self, ticket: &str, app_id: &str) -> Result<(), FfiError> {
        self.state
            .sdk
            .verify_launch_ticket(ticket, app_id)
            .map_err(sdk_error)
    }

    /// Retires only the indicated launch, even when another launch uses the same app ID.
    fn close_launch_ticket(&self, ticket: &str, app_id: &str) -> Result<(), FfiError> {
        let state = &self.state;
        if state.stopped.is_cancelled() {
            return Err(FfiError::not_initialized());
        }
        state
            .sdk
            .close_launch_ticket(ticket, app_id)
            .map_err(sdk_error)?;
        let digest: [u8; 32] = Sha256::digest(ticket.as_bytes()).into();
        state
            .app_sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|_, bound| {
                bound.ticket_digest != digest || bound.app.namespace().app_id() != app_id
            });
        let mut tickets = state
            .tickets
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if tickets
            .get(app_id)
            .is_some_and(|current| current.as_str() == ticket)
        {
            tickets.remove(app_id);
        }
        Ok(())
    }

    /// Delegates the account challenge and binding to the SDK runtime.
    fn bind_app(&self, app_id: String, options_json: String, done: Completion) {
        let state = self.state.clone();
        let options_json = Zeroizing::new(options_json);
        self.runtime.handle().spawn(async move {
            let authority: BindAuthority = match serde_json::from_str(&options_json) {
                Ok(authority) => authority,
                Err(_) => return done.reject_err(&FfiError::invalid_with_reason("invalid_bind_options")),
            };
            drop(options_json);
            let ticket = Zeroizing::new(authority.launch_ticket);
            let host_user = authority.host_user_token.map(Zeroizing::new);
            let binding = state.sdk.bind_app(
                &app_id,
                BindOptions {
                    launch_ticket: &ticket,
                    host_user_token: host_user.as_ref().map(|token| token.as_str()),
                },
            );
            let app = tokio::select! {
                biased;
                () = state.stopped.cancelled() => return done.reject_err(&FfiError::not_initialized()),
                result = binding => result,
            };
            let result = app.map_err(sdk_error).and_then(|app| {
                state.retain_app_session(app, Sha256::digest(ticket.as_bytes()).into())
            });
            match result {
                Ok(session_id) => done.resolve(&json!({ "session_id": session_id }).to_string()),
                Err(error) => done.reject_err(&error),
            }
        });
    }

    /// Runs the native account provider on this SDK's runtime.
    fn native_account_invoke(&self, request_json: String, done: Completion) {
        native_account::invoke(self, request_json, done);
    }

    /// Reuses the core's same-account validation and removes revoked handle mappings.
    fn update_host_user_token(&self, token: String, done: Completion) {
        let state = self.state.clone();
        let mut token = Zeroizing::new(token);
        self.runtime.handle().spawn(async move {
            let update = async {
                state.sdk.update_host_user_token(std::mem::take(&mut *token)).await
            };
            let result = tokio::select! {
                biased;
                () = state.stopped.cancelled() => return done.reject_err(&FfiError::not_initialized()),
                result = update => result,
            };
            state.prune_app_sessions();
            match result {
                Ok(()) => done.resolve("{}"),
                Err(error) => done.reject_err(&sdk_error(error)),
            }
        });
    }

    /// Observes the account and readiness after rechecking the bound ticket and epoch.
    fn app_session_json(&self, session_id: &str) -> Result<String, FfiError> {
        let app = self
            .state
            .app_sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(session_id)
            .map(|bound| bound.app.clone())
            .ok_or_else(FfiError::not_initialized)?;
        let readiness = app.readiness().map_err(sdk_error)?;
        let user_ref = app.user_ref().map_err(sdk_error)?;
        Ok(json!({
            "app_id": app.namespace().app_id(),
            "user_ref": user_ref,
            "readiness": readiness,
        })
        .to_string())
    }

    #[cfg(feature = "im")]
    fn app_im_invoke(&self, session_id: String, request_json: String, done: Completion) {
        self.invoke_im(session_id, request_json, done);
    }

    #[cfg(feature = "im")]
    fn app_im_subscribe(&self, session_id: &str, sink: EventSink) -> Result<u64, FfiError> {
        self.subscribe_im(session_id, sink)
    }

    #[cfg(feature = "p2p-iroh")]
    fn app_p2p_invoke(&self, session_id: String, request_json: String, done: Completion) {
        self.invoke_p2p(session_id, request_json, done);
    }

    #[cfg(feature = "p2p-iroh")]
    fn app_p2p_subscribe(&self, session_id: &str, sink: EventSink) -> Result<u64, FfiError> {
        self.subscribe_p2p(session_id, sink)
    }

    /// Revokes all launch handles of the canonical app while respecting the storage policy.
    fn unbind_app(&self, app_id: String, keep_data: bool, done: Completion) {
        let state = self.state.clone();
        self.runtime.handle().spawn(async move {
            if state.stopped.is_cancelled() {
                return done.reject_err(&FfiError::not_initialized());
            }
            let result = state.sdk.unbind_app(&app_id, keep_data).await;
            state.prune_app_sessions();
            match result {
                Ok(()) => done.resolve("{}"),
                Err(error) => done.reject_err(&sdk_error(error)),
            }
        });
    }

    /// Revokes account work and its launch tickets through the existing logout path.
    fn on_host_logout(&self, done: Completion) {
        let state = self.state.clone();
        let logout = move || async move {
            if state.stopped.is_cancelled() {
                return done.reject_err(&FfiError::not_initialized());
            }
            let result = state.sdk.on_host_logout().await;
            state.prune_app_sessions();
            let mut tickets = state
                .tickets
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            tickets.retain(|app_id, ticket| state.sdk.verify_launch_ticket(ticket, app_id).is_ok());
            drop(tickets);
            match result {
                Ok(()) => done.resolve("{}"),
                Err(error) => done.reject_err(&sdk_error(error)),
            }
        };
        #[cfg(feature = "im")]
        self.protocol_worker().spawn_pinned(logout);
        #[cfg(not(feature = "im"))]
        self.runtime.handle().spawn(logout());
    }

    /// Returns only a live ticket for the exact app currently requested by the host.
    fn ticket_of(&self, app_id: &str) -> Option<String> {
        let tickets = self.state.tickets.lock().unwrap_or_else(|e| e.into_inner());
        let ticket = tickets.get(app_id)?;
        self.verify_launch_ticket(ticket, app_id).ok()?;
        Some(ticket.to_string())
    }

    /// Projects core readiness with the module catalog expected by the ArkTS extension registry.
    fn readiness_json(&self) -> String {
        let mut readiness = json!(self.state.sdk.readiness());
        readiness["modules"] = json!(compiled_bridge_modules());
        readiness.to_string()
    }

    /// Closes the real platform foundation while preserving the executor for idempotent shutdown.
    fn shutdown(&self, done: Completion) {
        let state = self.state.clone();
        self.runtime.handle().spawn(async move {
            state.stop();
            state
                .tickets
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            match state.sdk.shutdown().await {
                Ok(()) => done.resolve("{}"),
                Err(error) => done.reject_err(&sdk_error(error)),
            }
        });
    }
}

/// Maps native-specific reasons and carries service rejections to the completion callback.
fn sdk_error(error: SdkError) -> FfiError {
    let record = match error {
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::ConfigurationError(_),
            ..
        }
        | mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(_),
            ..
        } => SdkErrorRecord {
            message: "invalid config".into(),
            details: Some(json!({"reason": "invalid_config"})),
            ..SdkErrorRecord::from_code(1001)
        },
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 1302, .. },
            ..
        } => SdkErrorRecord {
            message: "ticket mismatch".into(),
            details: Some(json!({"reason": "ticket_mismatch"})),
            ..SdkErrorRecord::from_code(1302)
        },
        error => error.into(),
    };
    record.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real kernel returns the issuer's failure record to the C ABI consumer.
    #[test]
    fn preserves_platform_rejection_in_the_c_abi_response() {
        let error = SdkError::from(Box::new(mp_sdk_core::PlatformError {
            code: 3902,
            error_key: "fixture.approval_pending".into(),
            message: "Approval has been submitted".into(),
            request_id: Some("fixture-c-abi-request".into()),
            details: Some(serde_json::json!({"approval_id":"fixture-approval"})),
            retryable: false,
            retry_class: mp_sdk_core::RetryClass::R4,
        }));
        let error = sdk_error(error);
        let response: serde_json::Value = serde_json::from_str(&error.to_json()).unwrap();
        assert_eq!(response["code"], 3902);
        assert_eq!(response["error_key"], "fixture.approval_pending");
        assert_eq!(response["message"], "Approval has been submitted");
        assert_eq!(response["request_id"], "fixture-c-abi-request");
        assert_eq!(response["details"]["approval_id"], "fixture-approval");
        assert_eq!(response["retryable"], false);
        assert_eq!(response["retry_class"], "R4");

        let bridge: serde_json::Value = serde_json::from_str(
            &error.to_bridge_fail_json("MPIM.connect", Some("bridge-request-id")),
        )
        .unwrap();
        assert_eq!(bridge["request_id"], "bridge-request-id");
        assert_eq!(bridge["error_key"], "fixture.approval_pending");
        assert_eq!(bridge["details"], response["details"]);
        assert_eq!(
            bridge["errMsg"],
            "MPIM.connect:fail platform SDK operation failed"
        );
    }
}
