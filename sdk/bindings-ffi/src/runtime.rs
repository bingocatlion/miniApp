//! Executor ownership for legacy binding instances.

use mp_sdk_core::runtime::RuntimeHolder;
use std::sync::{Arc, OnceLock};

/// Shares one lazily created runtime among a binding instance and its child handles.
#[derive(Clone, Debug, Default)]
pub(crate) struct InstanceRuntime(Arc<OnceLock<RuntimeHolder>>);

impl InstanceRuntime {
    /// Starts the runtime at the first operation, including for infallible constructors.
    pub(crate) fn executor(&self) -> &tokio::runtime::Handle {
        self.0
            .get_or_init(|| {
                RuntimeHolder::new(None).expect("failed to create SDK instance runtime")
            })
            .handle()
    }
}
