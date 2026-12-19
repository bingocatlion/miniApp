//! Shared Rust intake for mini-program host bridge calls.

mod auth;
mod envelope;
mod events;
#[cfg(all(feature = "media", not(target_arch = "wasm32")))]
mod media;
mod subscription;
mod update_events;
pub(crate) mod virtual_path;

pub use auth::AuthBridgeEvent;
pub use events::BRIDGE_EVENTS;
#[cfg(all(feature = "media", not(target_arch = "wasm32")))]
pub use media::MediaTaskEvent;
#[cfg(feature = "im")]
pub use subscription::ImConnectionEvent;
pub use subscription::{BridgeEvent, BridgeSubscription};
pub(crate) use subscription::{BridgeStream, BridgeWatches};

use std::sync::Arc;

#[cfg(feature = "request")]
pub(crate) mod request;

use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::{
    mini_updates::launch::{ticket_mismatch, LaunchPolicy},
    readiness::AccountState,
    AppNamespace, ModuleSet, MpSdk, SdkError, SdkModule,
};

/// Protocol version returned by a successful handshake.
pub const BRIDGE_VERSION: u64 = 1;
/// Oldest supported JavaScript shell version.
pub const MIN_BRIDGE_VERSION: u64 = 1;

/// Version 1 event metadata from the shared host bridge fixtures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BridgeEventSpec {
    /// Qualified wire event name.
    pub name: &'static str,
    /// Owning extension module.
    pub module: &'static str,
    /// Compile-time feature for the owning module.
    pub module_feature: Option<&'static str>,
    /// Additional compile-time feature required by the event.
    pub event_feature: Option<&'static str>,
    /// The module's approved capability plus any event-specific requirement.
    pub capabilities: &'static [&'static str],
    /// Whether the Rust bridge currently has a handler.
    pub implemented: bool,
    /// Whether this extension belongs only in native hosts.
    pub native_only: bool,
    /// Whether this event uses the extension stream callback.
    pub stream: bool,
}

/// Returns a trusted qualified name for safe inclusion in bridge errors.
pub fn qualified_bridge_event(event: &str) -> &'static str {
    BRIDGE_EVENTS
        .iter()
        .find(|entry| entry.name == event)
        .map(|entry| entry.name)
        .unwrap_or("MPBridge.unknown")
}

/// Returns the trusted name used in subscription failures.
pub fn qualified_bridge_subscription(module: &str) -> &'static str {
    event_spec(module, None).map_or("MPBridge.unknown", |entry| entry.name)
}

/// Finds a qualified one-shot call or the module's single stream entry.
fn event_spec(module: &str, event: Option<&str>) -> Option<&'static BridgeEventSpec> {
    BRIDGE_EVENTS.iter().find(|entry| {
        entry.module == module
            && match event {
                Some(name) => !entry.stream && entry.name == name,
                None => entry.stream,
            }
    })
}

/// Selects the event source for a module after its feature and capability gates pass.
fn subscription_stream(module: &str) -> Result<BridgeStream, Rejection> {
    match module {
        "MPAuth" => Ok(BridgeStream::Auth),
        "MPFile" => Ok(BridgeStream::File),
        "MPMedia" => Ok(BridgeStream::Media),
        "MPP2P" => Ok(BridgeStream::P2p),
        "MPUpdate" => Ok(BridgeStream::Update),
        #[cfg(feature = "im")]
        "MPIM" => Ok(BridgeStream::Im),
        _ => Err(Rejection::SurfaceDisabled("not_implemented")),
    }
}

/// Determines whether the event's Cargo feature is included in this artifact.
fn feature_compiled(feature: &str) -> bool {
    match feature {
        "animation" => cfg!(feature = "animation"),
        "im-group" => cfg!(feature = "im-group"),
        name => SdkModule::named(name).is_some_and(SdkModule::is_compiled),
    }
}

impl BridgeEventSpec {
    /// Checks all artifact-specific gates for the event.
    fn compiled(self) -> bool {
        !(self.native_only && cfg!(target_arch = "wasm32"))
            && self.module_feature.is_none_or(feature_compiled)
            && self.event_feature.is_none_or(feature_compiled)
    }

    /// Checks the trusted host's immutable selection independently of ticket grants.
    fn enabled(self, modules: ModuleSet) -> bool {
        self.module_feature
            .and_then(SdkModule::named)
            .is_none_or(|module| modules.contains(module))
    }

    /// Identifies the module-level handshake entry.
    fn handshake(self) -> bool {
        self.name.ends_with(".__hello")
    }

    /// Rejects a compiled route whose operation has no registered handler.
    fn require_handler(self, request_id: Option<Uuid>) -> Result<(), BridgeError> {
        self.implemented.then_some(()).ok_or_else(|| {
            BridgeError::new(Rejection::SurfaceDisabled("not_implemented"), request_id)
        })
    }
}

/// Lists the extension modules supported by this host build.
pub fn compiled_bridge_modules() -> Vec<&'static str> {
    bridge_modules(ModuleSet::compiled())
}

/// Lists the configured extension modules for this SDK instance.
fn bridge_modules(modules: ModuleSet) -> Vec<&'static str> {
    BRIDGE_EVENTS
        .iter()
        .filter(|entry| entry.handshake() && entry.compiled() && entry.enabled(modules))
        .map(|entry| entry.module)
        .collect()
}

/// Enforces build and ticket capabilities after the caller's authority is verified.
fn authorize_event(
    module: &str,
    event: Option<&str>,
    modules: ModuleSet,
    policy: &LaunchPolicy,
    request_id: Option<Uuid>,
) -> Result<&'static BridgeEventSpec, BridgeError> {
    let rejected = |reason| BridgeError::new(reason, request_id);
    let entry = event_spec(module, event).ok_or_else(|| rejected(Rejection::UnknownEvent))?;
    if !entry.compiled() {
        return Err(rejected(Rejection::SurfaceDisabled("not_compiled")));
    }
    if !entry.enabled(modules) {
        return Err(rejected(Rejection::SurfaceDisabled("disabled_by_host")));
    }
    if let Some(&capability) = entry.capabilities.iter().find(|required| {
        !policy
            .capabilities
            .iter()
            .any(|approved| approved == **required)
    }) {
        return Err(rejected(Rejection::CapabilityNotDeclared(capability)));
    }
    tracing::debug!(event = entry.name, "host bridge event authorized");
    Ok(entry)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Rejection {
    TooLarge,
    InvalidJson,
    InvalidField(&'static str),
    ParameterCase,
    TicketMismatch,
    BridgeTooOld,
    AccountNotBound,
    NotInitialized,
    CapabilityNotDeclared(&'static str),
    InvalidVirtualPath,
    #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
    FileNotFound,
    #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
    MediaLimitExceeded,
    #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
    MediaUnsupported,
    #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
    MediaTaskNotFound,
    #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
    VideoTaskLimitExceeded,
    SurfaceDisabled(&'static str),
    UnknownEvent,
    RequestDomain,
    RequestNetwork,
    RequestTimeout,
    RequestCancelled,
    ConsentCancelled,
    AuthInvalidScope,
    AuthConsentRequired,
    Unavailable,
}

/// Failure at the host bridge intake. Diagnostics carry no raw envelope values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BridgeError {
    rejection: Rejection,
    request_id: Option<Uuid>,
}

impl BridgeError {
    /// Associates a local failure with a validated correlation ID, when available.
    fn new(rejection: Rejection, request_id: Option<Uuid>) -> Self {
        Self {
            rejection,
            request_id,
        }
    }

    /// Records the same redacted security event as an existing ticket lookup.
    fn rejected_ticket(request_id: Option<Uuid>) -> Self {
        ticket_mismatch();
        Self::new(Rejection::TicketMismatch, request_id)
    }

    /// Preserves local authority errors without returning internal SDK messages.
    fn from_sdk(error: SdkError, request_id: Option<Uuid>) -> Self {
        Self::from_sdk_code(error.error_code(), request_id)
    }

    /// Maps known SDK codes without publishing their original diagnostics.
    fn from_sdk_code(code: i32, request_id: Option<Uuid>) -> Self {
        let rejection = match code {
            1302 => Rejection::TicketMismatch,
            3416 => Rejection::RequestDomain,
            9001 => Rejection::RequestNetwork,
            9002 => Rejection::RequestTimeout,
            9003 => Rejection::RequestCancelled,
            9010 => Rejection::NotInitialized,
            9011 => Rejection::AccountNotBound,
            _ => Rejection::Unavailable,
        };
        Self::new(rejection, request_id)
    }

    /// Stable bridge and platform error code.
    pub fn error_code(&self) -> i32 {
        match self.rejection {
            Rejection::TooLarge
            | Rejection::InvalidJson
            | Rejection::InvalidField(_)
            | Rejection::ParameterCase => 1001,
            Rejection::TicketMismatch => 1302,
            Rejection::CapabilityNotDeclared(_) => 3004,
            Rejection::InvalidVirtualPath => 1103,
            #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
            Rejection::FileNotFound => 1600,
            #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
            Rejection::MediaLimitExceeded | Rejection::VideoTaskLimitExceeded => 1304,
            #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
            Rejection::MediaUnsupported => 9016,
            #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
            Rejection::MediaTaskNotFound => 1002,
            Rejection::BridgeTooOld => 9014,
            Rejection::AccountNotBound => 9011,
            Rejection::NotInitialized => 9010,
            Rejection::SurfaceDisabled(_) => 9012,
            Rejection::UnknownEvent => 9013,
            Rejection::RequestDomain => 3416,
            Rejection::RequestNetwork => 9001,
            Rejection::RequestTimeout => 9002,
            Rejection::RequestCancelled | Rejection::ConsentCancelled => 9003,
            Rejection::AuthInvalidScope => 3412,
            Rejection::AuthConsentRequired => 3413,
            Rejection::Unavailable => 1000,
        }
    }

    /// Formats the dimina fail body using a qualified event from the host's trusted catalog.
    pub fn to_failure_body(&self, qualified_event: &'static str) -> Value {
        let (key, phrase, details) = match self.rejection {
            Rejection::TooLarge => (
                "error.params.invalid",
                "payload too large",
                json!({"reason":"payload_too_large"}),
            ),
            Rejection::InvalidJson => (
                "error.params.invalid",
                "invalid json",
                json!({"reason":"invalid_json"}),
            ),
            Rejection::InvalidField(field) => (
                "error.params.invalid",
                "invalid params",
                json!({"fields":[field]}),
            ),
            Rejection::ParameterCase => (
                "error.params.invalid",
                "invalid parameter case",
                json!({"reason":"parameter_case"}),
            ),
            Rejection::TicketMismatch => (
                "error.tenant.access_denied",
                "ticket mismatch",
                json!({"reason":"ticket_mismatch"}),
            ),
            Rejection::BridgeTooOld => ("sdk.bridge_too_old", "bridge too old", Value::Null),
            Rejection::AccountNotBound => {
                ("sdk.account_not_bound", "account not bound", Value::Null)
            }
            Rejection::NotInitialized => {
                ("sdk.not_initialized", "sdk not initialized", Value::Null)
            }
            Rejection::CapabilityNotDeclared(capability) => (
                "error.miniapp.capability",
                "capability not declared",
                json!({"capability":capability}),
            ),
            Rejection::InvalidVirtualPath => (
                "error.permission.denied",
                "invalid virtual path",
                json!({"reason":"invalid_virtual_path"}),
            ),
            #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
            Rejection::FileNotFound => ("error.file.not_found", "file not found", Value::Null),
            #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
            Rejection::MediaLimitExceeded => (
                "error.tenant.quota_exceeded",
                "image exceeds processing limits",
                Value::Null,
            ),
            #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
            Rejection::MediaUnsupported => (
                "sdk.media_unsupported",
                "media format unsupported",
                Value::Null,
            ),
            #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
            Rejection::MediaTaskNotFound => (
                "error.resource.not_found",
                "video task not found",
                Value::Null,
            ),
            #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
            Rejection::VideoTaskLimitExceeded => (
                "error.tenant.quota_exceeded",
                "video task limit reached",
                Value::Null,
            ),
            Rejection::SurfaceDisabled(reason) => (
                "sdk.surface_disabled",
                "surface disabled",
                json!({"reason":reason}),
            ),
            Rejection::UnknownEvent => (
                "sdk.bridge_event_unknown",
                "unknown bridge event",
                Value::Null,
            ),
            Rejection::RequestDomain => ("error.oauth.domain", "domain not allowed", Value::Null),
            Rejection::RequestNetwork => (
                "sdk.network_unreachable",
                "network unreachable",
                Value::Null,
            ),
            Rejection::RequestTimeout => ("sdk.timeout", "request timed out", Value::Null),
            Rejection::RequestCancelled => ("sdk.cancelled", "request cancelled", Value::Null),
            Rejection::ConsentCancelled => ("sdk.cancelled", "cancel", Value::Null),
            Rejection::AuthInvalidScope => {
                ("error.oauth.invalid_scope", "invalid scope", Value::Null)
            }
            Rejection::AuthConsentRequired => (
                "error.oauth.consent_required",
                "consent required",
                Value::Null,
            ),
            Rejection::Unavailable => ("error.general", "bridge unavailable", Value::Null),
        };
        let err_msg = match self.rejection {
            Rejection::CapabilityNotDeclared(capability) => {
                format!("{qualified_event}:fail {phrase}: {capability}")
            }
            _ => format!("{qualified_event}:fail {phrase}"),
        };
        json!({
            "errCode": self.error_code(),
            "errMsg": err_msg,
            "code": self.error_code(),
            "error_key": key,
            "request_id": self.request_id,
            "retryable": matches!(self.rejection, Rejection::RequestNetwork | Rejection::RequestTimeout),
            "details": details,
        })
    }
}

/// Validated inputs for a host bridge handler.
pub struct AuthorizedBridgeCall {
    ticket: [u8; 32],
    /// Version of the calling JavaScript shell.
    pub version: u64,
    /// UUIDv7 supplied with the request.
    pub request_id: Uuid,
    /// Policy of the exact authorized launch ticket.
    pub policy: LaunchPolicy,
    /// Event arguments with the reserved envelope removed.
    pub parameters: Map<String, Value>,
}

impl MpSdk {
    /// Lists the bridge modules enabled by this foundation's configuration.
    pub fn enabled_bridge_modules(&self) -> Vec<&'static str> {
        bridge_modules(self.modules())
    }

    /// Runs a bridge operation that may need asynchronous SDK I/O.
    pub async fn bridge_invoke_async(
        self: &Arc<Self>,
        module: &str,
        event: &str,
        data_json: &str,
        platform_app_id: Option<&str>,
    ) -> Result<Value, BridgeError> {
        let operation = self.dispatch_bridge_async(module, event, data_json, platform_app_id);
        #[cfg(not(target_arch = "wasm32"))]
        let operation = self.trace_app(platform_app_id.unwrap_or_default(), operation);
        operation.await
    }

    /// Routes the asynchronous operation with the same admission policy as the synchronous bridge.
    async fn dispatch_bridge_async(
        self: &Arc<Self>,
        module: &str,
        event: &str,
        data_json: &str,
        platform_app_id: Option<&str>,
    ) -> Result<Value, BridgeError> {
        match event {
            "MPAuth.authorize" => {
                let (call, _) = self.bridge_handler(module, event, data_json, platform_app_id)?;
                return auth::authorize(self, call).await;
            }
            "MPUpdate.track" => {
                let (call, _) = self.bridge_handler(module, event, data_json, platform_app_id)?;
                return update_events::track(self, call).await;
            }
            "MPUpdate.flush" => {
                let (call, _) = self.bridge_handler(module, event, data_json, platform_app_id)?;
                return update_events::flush(self, call).await;
            }
            #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
            "MPMedia.compressImage" => {
                let (call, _) = self.bridge_handler(module, event, data_json, platform_app_id)?;
                return media::compress_image(self, call).await;
            }
            #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
            "MPMedia.compressVideo" | "MPMedia.transcode" | "MPMedia.compose" => {
                let (call, _) = self.bridge_handler(module, event, data_json, platform_app_id)?;
                return media::submit_video(self, call, event).await;
            }
            _ => {}
        }
        #[cfg(feature = "request")]
        if event == "MPRequest.request" {
            let (call, _) = self.bridge_handler(module, event, data_json, platform_app_id)?;
            return request::invoke(self, call).await;
        }
        self.bridge_invoke(module, event, data_json, platform_app_id)
    }

    /// Admits a bridge operation using the same policy for synchronous and asynchronous events.
    fn bridge_handler(
        &self,
        module: &str,
        event: &str,
        data_json: &str,
        platform_app_id: Option<&str>,
    ) -> Result<(AuthorizedBridgeCall, &'static BridgeEventSpec), BridgeError> {
        let call = self.authorize_bridge_call(data_json, platform_app_id)?;
        let request_id = Some(call.request_id);
        let entry = authorize_event(
            module,
            Some(event),
            self.modules(),
            &call.policy,
            request_id,
        )?;
        self.check_bridge_account(entry, request_id)?;
        self.virtual_file_prefix
            .check(entry.name, &call.parameters, &call.policy.namespace)
            .map_err(|reason| BridgeError::new(reason, request_id))?;
        entry.require_handler(request_id)?;
        Ok((call, entry))
    }

    /// Allows only the recovery module while the host needs a new device session.
    fn check_bridge_account(
        &self,
        entry: &BridgeEventSpec,
        request_id: Option<Uuid>,
    ) -> Result<(), BridgeError> {
        if entry.module != "MPAuth"
            && self.readiness.borrow().account == AccountState::ReauthRequired
        {
            tracing::debug!(event = entry.name, "host bridge requires reauthentication");
            return Err(BridgeError::new(Rejection::AccountNotBound, request_id));
        }
        Ok(())
    }

    /// Dispatches a qualified host bridge call after verifying launch authority.
    pub fn bridge_invoke(
        self: &Arc<Self>,
        module: &str,
        event: &str,
        data_json: &str,
        platform_app_id: Option<&str>,
    ) -> Result<Value, BridgeError> {
        let (call, entry) = self.bridge_handler(module, event, data_json, platform_app_id)?;
        let request_id = Some(call.request_id);
        let error = |reason| BridgeError::new(reason, request_id);
        if entry.handshake() {
            let device = self
                .device_sessions()
                .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
            return Ok(json!({
                "bridge_version": BRIDGE_VERSION,
                "min_bridge_version": MIN_BRIDGE_VERSION,
                "sdk_version": env!("CARGO_PKG_VERSION"),
                "contract_release_id": mp_contract::CONTRACT_RELEASE_ID,
                "modules": self.enabled_bridge_modules(),
                "capabilities": call.policy.capabilities,
                "platform": device.metadata().platform,
                "errMsg": format!("{}:ok", entry.name),
            }));
        }
        match entry.name {
            #[cfg(feature = "request")]
            "MPRequest.abort" => request::abort(self, call),
            #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
            "MPMedia.getTask" | "MPMedia.cancelTask" => {
                media::video_task(self, call, entry.name == "MPMedia.cancelTask")
            }
            "MPAuth.watch" => {
                let watches = self
                    .tickets
                    .authorization_watches(&call.ticket, call.policy.namespace.app_id())
                    .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
                let (initial, _) = auth::snapshot(self, &call.policy.namespace, &call.ticket)
                    .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
                Ok(json!({"sub": watches.watch(subscription::BridgeSnapshot::Auth(initial))}))
            }
            "MPUpdate.getLaunchInfo" => {
                let info = self
                    .tickets
                    .launch_info(&call.ticket, call.policy.namespace.app_id())
                    .map_err(|cause| BridgeError::from_sdk(cause, request_id))?
                    .ok_or_else(|| error(Rejection::SurfaceDisabled("launch_info_unavailable")))?;
                serde_json::to_value(info).map_err(|_| error(Rejection::Unavailable))
            }
            "MPUpdate.watch" | "MPIM.watch" => {
                let stream = subscription_stream(entry.module).map_err(error)?;
                if entry.module == "MPIM" && call.parameters.contains_key("session_id") {
                    return Err(error(Rejection::SurfaceDisabled("not_implemented")));
                }
                let (session, watches) = self
                    .bound_bridge_container(&call.policy.namespace, call.ticket, stream)
                    .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
                let initial = session
                    .readiness()
                    .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
                Ok(json!({"sub": watches.watch(subscription::BridgeSnapshot::Readiness(initial))}))
            }
            "MPFile.watch" | "MPMedia.watch" | "MPP2P.watch" => {
                let stream = subscription_stream(entry.module).map_err(error)?;
                if matches!(stream, BridgeStream::File | BridgeStream::Media)
                    && call
                        .parameters
                        .get("task_id")
                        .and_then(Value::as_str)
                        .is_none_or(|task_id| task_id.trim().is_empty())
                {
                    return Err(error(Rejection::InvalidField("task_id")));
                }
                let (_session, watches) = self
                    .bound_bridge_container(&call.policy.namespace, call.ticket, stream)
                    .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
                let initial = subscription::BridgeSnapshot::Waiting;
                #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
                let initial = if let (BridgeStream::Media, Some(task_id)) =
                    (stream, media::task_id(&call.parameters))
                {
                    self.video_tasks(&_session)
                        .and_then(|tasks| tasks.find(task_id))
                        .map_err(|cause| BridgeError::from_sdk(cause, request_id))?
                        .map_or(initial, subscription::BridgeSnapshot::MediaTask)
                } else {
                    initial
                };
                Ok(json!({"sub": watches.watch(initial)}))
            }
            "MPAuth.unwatch" | "MPFile.unwatch" | "MPMedia.unwatch" | "MPP2P.unwatch"
            | "MPUpdate.unwatch" | "MPIM.unwatch" => {
                let stream = subscription_stream(entry.module).map_err(error)?;
                let sub = call
                    .parameters
                    .get("sub")
                    .and_then(Value::as_str)
                    .filter(|sub| !sub.is_empty())
                    .ok_or_else(|| error(Rejection::InvalidField("sub")))?;
                let watches = if matches!(stream, BridgeStream::Auth) {
                    self.tickets
                        .authorization_watches(&call.ticket, call.policy.namespace.app_id())
                } else {
                    self.bound_bridge_container(&call.policy.namespace, call.ticket, stream)
                        .map(|(_, watches)| watches)
                }
                .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
                watches.unwatch(sub);
                Ok(json!({}))
            }
            _ => Err(error(Rejection::SurfaceDisabled("not_implemented"))),
        }
    }

    /// Attaches a module callback to the exact watch-authorized container.
    pub fn bridge_subscribe(
        self: &Arc<Self>,
        module: &str,
        ticket: &str,
        platform_app_id: Option<&str>,
    ) -> Result<BridgeSubscription, BridgeError> {
        let ticket = OpaqueToken::presented_hash(TokenPrefix::LaunchTicket, ticket)
            .ok_or_else(|| BridgeError::rejected_ticket(None))?;
        let policy = self
            .tickets
            .policy_for_digest(&ticket)
            .map_err(|cause| BridgeError::from_sdk(cause, None))?;
        verify_container(&policy.namespace, platform_app_id, None)?;
        let entry = authorize_event(module, None, self.modules(), &policy, None)?;
        self.check_bridge_account(entry, None)?;
        entry.require_handler(None)?;
        let stream =
            subscription_stream(module).map_err(|reason| BridgeError::new(reason, None))?;
        let failure = |cause| BridgeError::from_sdk(cause, None);
        let (watches, mut source) = if matches!(stream, BridgeStream::Auth) {
            let watches = self
                .tickets
                .authorization_watches(&ticket, policy.namespace.app_id())
                .map_err(failure)?;
            (
                watches,
                subscription::BridgeSource::Auth(
                    auth::AuthSource::new(self, policy.namespace, ticket).map_err(failure)?,
                ),
            )
        } else {
            let (session, watches) = self
                .bound_bridge_container(&policy.namespace, ticket, stream)
                .map_err(failure)?;
            let source = match stream {
                #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
                BridgeStream::Media => subscription::BridgeSource::Media {
                    lifetime: session.lifetime(self).map_err(failure)?,
                    changes: self.video_tasks(&session).map_err(failure)?.subscribe(),
                },
                #[cfg(not(all(feature = "media", not(target_arch = "wasm32"))))]
                BridgeStream::Media => {
                    subscription::BridgeSource::Lifetime(session.lifetime(self).map_err(failure)?)
                }
                BridgeStream::File | BridgeStream::P2p => {
                    subscription::BridgeSource::Lifetime(session.lifetime(self).map_err(failure)?)
                }
                _ => subscription::BridgeSource::Readiness(Box::new(
                    session.subscribe_readiness().map_err(failure)?,
                )),
            };
            (watches, source)
        };
        let initial = source
            .current()
            .map_err(|cause| BridgeError::from_sdk(cause, None))?;
        watches
            .attach(source, initial)
            .map_err(|reason| BridgeError::new(reason, None))
    }

    /// Checks the request envelope, launch ticket and optional trusted container app ID.
    pub fn authorize_bridge_call(
        &self,
        data_json: &str,
        platform_app_id: Option<&str>,
    ) -> Result<AuthorizedBridgeCall, BridgeError> {
        let envelope = envelope::parse(data_json)?;
        let request_id = Some(envelope.request_id);
        let ticket = OpaqueToken::presented_hash(TokenPrefix::LaunchTicket, &envelope.ticket)
            .ok_or_else(|| BridgeError::rejected_ticket(request_id))?;
        let policy = self
            .tickets
            .with_digest(
                &ticket,
                &envelope.app_id,
                crate::time::utc_now(),
                Clone::clone,
            )
            .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
        verify_container(&policy.namespace, platform_app_id, request_id)?;
        tracing::debug!("authorized host bridge request");
        Ok(AuthorizedBridgeCall {
            ticket,
            policy,
            version: envelope.version,
            request_id: envelope.request_id,
            parameters: envelope.parameters,
        })
    }
}

/// Cross-checks the trusted container identifier when the host can supply it.
fn verify_container(
    namespace: &AppNamespace,
    platform_app_id: Option<&str>,
    request_id: Option<Uuid>,
) -> Result<(), BridgeError> {
    if platform_app_id.is_some_and(|app_id| app_id != namespace.app_id()) {
        return Err(BridgeError::rejected_ticket(request_id));
    }
    Ok(())
}
