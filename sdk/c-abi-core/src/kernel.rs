//! The kernel seam behind the C ABI.
//!
//! The `extern "C"` layer only validates arguments and moves data; all behaviour lives behind
//! [`SdkKernel`]. Until the real `MpSdk` facade lands (f6 group 4) the default factory builds the
//! mock kernel (feature `mock-kernel`). Swapping in the real kernel means implementing
//! [`SdkKernel`] over `mp_sdk_core::MpSdk` and either changing [`default_factory`] or calling
//! [`install_kernel_factory`] before the first `mp_sdk_ffi_create`.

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

/// Compile-time default: the mock kernel with feature `mock-kernel`, otherwise a factory that
/// refuses with 9010 (no kernel linked).
pub fn default_factory() -> KernelFactory {
    #[cfg(feature = "mock-kernel")]
    {
        crate::mock::MockKernel::factory
    }
    #[cfg(not(feature = "mock-kernel"))]
    {
        |_config, _ports| Err(FfiError::not_initialized())
    }
}
