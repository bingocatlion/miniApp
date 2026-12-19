//! The kernel seam behind the C ABI.
//!
//! The `extern "C"` layer only validates arguments and moves data; all behaviour lives behind
//! [`SdkKernel`]. Fixture builds select the mock kernel and the real host feature selects
//! `mp_sdk_core::MpSdk`. A host can install its own factory before the first creation.

use crate::callbacks::{Completion, EventSink};
use crate::error::FfiError;
use crate::ports::HostPorts;
use std::sync::{Arc, OnceLock};

/// One bridge call as received from the platform shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeCall {
    /// Module name, e.g. `MPAuth`.
    pub module: String,
    /// Wire event name `<Module>.<event>`, e.g. `MPAuth.__hello`.
    pub event: String,
    /// Raw `data` JSON including the `__mp` envelope.
    pub data_json: String,
    /// appId known to the platform shell (Harmony: `app.appConfig.appId`), cross-checked (R28).
    pub platform_app_id: Option<String>,
}

/// Behaviour behind the C ABI; mirrors the `MpSdk` facade (`mp-sdk-core.md` §5–§7).
///
/// Async operations receive a [`Completion`] that MUST be fired exactly once (dropping it fires
/// 1000). Implementations must not block the calling thread.
pub trait SdkKernel: Send + Sync {
    /// Routes one bridge call; the completion carries the result or the bridge fail body.
    fn bridge_invoke(&self, call: BridgeCall, done: Completion);
    /// Registers an event sink for `module` under `ticket`; returns a non-zero subscription id.
    fn bridge_subscribe(
        &self,
        module: &str,
        ticket: &str,
        sink: EventSink,
    ) -> Result<u64, FfiError>;
    /// Cancels a subscription; idempotent, callable from any thread. After it returns no further
    /// events are delivered for `sub_id`.
    fn unsubscribe(&self, sub_id: u64);
    /// Launch preparation; resolves with `LaunchPlan` JSON.
    fn prepare_launch(&self, app_id: &str, done: Completion);
    /// Checks that `ticket` is live and bound to `app_id` (1302 otherwise).
    fn verify_launch_ticket(&self, ticket: &str, app_id: &str) -> Result<(), FfiError>;
    /// Revokes the exact container ticket and its application work.
    fn close_launch_ticket(&self, _ticket: &str, _app_id: &str) -> Result<(), FfiError> {
        Err(FfiError::surface_disabled("host_app_sessions_unavailable"))
    }
    /// Binds a host account to an admitted launch and returns an opaque session ID.
    fn bind_app(&self, _app_id: String, _options_json: String, done: Completion) {
        done.reject_err(&FfiError::surface_disabled("host_app_sessions_unavailable"));
    }
    /// Runs a native account request from the trusted host, outside the mini-program bridge.
    fn native_account_invoke(&self, _request_json: String, done: Completion) {
        done.reject_err(&FfiError::surface_disabled("native_accounts_unavailable"));
    }
    /// Replaces the bound mapped host's device credential.
    fn update_host_user_token(&self, _token: String, done: Completion) {
        done.reject_err(&FfiError::surface_disabled("mapped_host_token_unavailable"));
    }
    /// Reads a bound launch's current public account and readiness.
    fn app_session_json(&self, _session_id: &str) -> Result<String, FfiError> {
        Err(FfiError::surface_disabled("host_app_sessions_unavailable"))
    }
    /// Runs one typed application IM operation on the bound host session.
    fn app_im_invoke(&self, _session_id: String, _request_json: String, done: Completion) {
        done.reject_err(&FfiError::surface_disabled("im_not_compiled"));
    }
    /// Receives committed messages for the exact bound application session.
    fn app_im_subscribe(&self, _session_id: &str, _sink: EventSink) -> Result<u64, FfiError> {
        Err(FfiError::surface_disabled("im_not_compiled"))
    }
    /// Runs one typed P2P operation for the bound host session.
    fn app_p2p_invoke(&self, _session_id: String, _request_json: String, done: Completion) {
        done.reject_err(&FfiError::surface_disabled("p2p_not_compiled"));
    }
    /// Watches the online device directory of the admitted app.
    fn app_p2p_subscribe(&self, _session_id: &str, _sink: EventSink) -> Result<u64, FfiError> {
        Err(FfiError::surface_disabled("p2p_not_compiled"))
    }
    /// Ends all bindings for this canonical application.
    fn unbind_app(&self, _app_id: String, _keep_data: bool, done: Completion) {
        done.reject_err(&FfiError::surface_disabled("host_app_sessions_unavailable"));
    }
    /// Ends the trusted host account's application bindings.
    fn on_host_logout(&self, done: Completion) {
        done.reject_err(&FfiError::surface_disabled("host_app_sessions_unavailable"));
    }
    /// Current launch ticket of `app_id`, if any (used by the Harmony `onEvent` registration).
    fn ticket_of(&self, app_id: &str) -> Option<String>;
    /// Readiness vector JSON (`mp-sdk-core.md` §6).
    fn readiness_json(&self) -> String;
    /// Stops the instance; idempotent; resolves with `{}`.
    fn shutdown(&self, done: Completion);
}

/// Builds a kernel from `config_json` and the host Ports.
pub type KernelFactory =
    fn(config_json: &str, ports: Arc<dyn HostPorts>) -> Result<Arc<dyn SdkKernel>, FfiError>;

static INSTALLED: OnceLock<KernelFactory> = OnceLock::new();

/// Installs the process-wide kernel factory. Output: `false` if one was already installed.
pub fn install_kernel_factory(factory: KernelFactory) -> bool {
    INSTALLED.set(factory).is_ok()
}

/// The factory used by `mp_sdk_ffi_create`: the installed one, else [`default_factory`].
pub fn kernel_factory() -> KernelFactory {
    INSTALLED.get().copied().unwrap_or_else(default_factory)
}

/// Returns the selected feature's default factory. Mock fixtures retain their configuration
/// when Cargo combines features. Real hosts select `real-kernel` with default features disabled.
pub fn default_factory() -> KernelFactory {
    #[cfg(feature = "mock-kernel")]
    {
        crate::mock::MockKernel::factory
    }
    #[cfg(all(feature = "real-kernel", not(feature = "mock-kernel")))]
    {
        crate::real::create
    }
    #[cfg(not(any(feature = "mock-kernel", feature = "real-kernel")))]
    {
        |_config, _ports| Err(FfiError::not_initialized())
    }
}
