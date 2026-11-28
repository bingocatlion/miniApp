//! Native runtime ownership shared by the SDK foundation and host bindings.

use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};
use tokio::runtime::{Handle, Runtime};

use crate::{SdkError, SdkResult};

/// Executor owned by one SDK instance or borrowed from its host.
#[derive(Debug)]
pub enum RuntimeHolder {
    /// Contains a dedicated native runtime.
    Owned(OwnedRuntime),
    /// Uses an executor whose shutdown is managed by the host.
    Borrowed(Handle),
}

/// Shutdown state for a native runtime. The handle remains valid after shutdown begins.
#[derive(Debug)]
pub struct OwnedRuntime {
    handle: Handle,
    runtime: Mutex<Option<Runtime>>,
}

impl RuntimeHolder {
    /// Borrows the supplied executor or creates a native runtime with up to four workers.
    pub fn new(borrowed: Option<Handle>) -> SdkResult<Self> {
        if let Some(handle) = borrowed {
            return Ok(Self::Borrowed(handle));
        }
        static NEXT_RUNTIME: AtomicU64 = AtomicU64::new(1);

        let workers = std::thread::available_parallelism().map_or(1, |count| count.get().min(4));
        let number = NEXT_RUNTIME.fetch_add(1, Ordering::Relaxed);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(workers)
            .thread_name(format!("mp-sdk-{number}"))
            .enable_all()
            .build()
            .map_err(|_| SdkError::Internal("could not create SDK runtime".into()))?;
        Ok(Self::Owned(OwnedRuntime {
            handle: runtime.handle().clone(),
            runtime: Mutex::new(Some(runtime)),
        }))
    }

    /// Returns the executor used by this instance.
    pub fn handle(&self) -> &Handle {
        match self {
            Self::Owned(owned) => &owned.handle,
            Self::Borrowed(handle) => handle,
        }
    }

    /// Identifies an injected executor across repeated build requests.
    pub(crate) fn borrowed_id(&self) -> Option<tokio::runtime::Id> {
        match self {
            Self::Owned(_) => None,
            Self::Borrowed(handle) => Some(handle.id()),
        }
    }

    /// Transfers an owned runtime to whichever close operation wins.
    pub(crate) fn take_owned(&self) -> Option<Runtime> {
        match self {
            Self::Owned(owned) => owned.take_runtime(),
            Self::Borrowed(_) => None,
        }
    }
}

impl OwnedRuntime {
    /// Takes responsibility for shutting down the executor once.
    fn take_runtime(&self) -> Option<Runtime> {
        self.runtime
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
    }
}

impl Drop for OwnedRuntime {
    /// Lets native callers drop the owner from inside a Tokio task.
    fn drop(&mut self) {
        if let Some(runtime) = self.take_runtime() {
            runtime.shutdown_background();
        }
    }
}
