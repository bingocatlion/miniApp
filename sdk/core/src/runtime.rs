//! Native runtime ownership shared by the SDK foundation and host bindings.

use std::cell::RefCell;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};
use tokio::runtime::{Handle, Runtime};

use crate::{SdkError, SdkResult};

thread_local! {
    static SDK_LOG_DISPATCH: RefCell<Option<tracing::dispatcher::DefaultGuard>> = const { RefCell::new(None) };
}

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
    state: Mutex<OwnedRuntimeState>,
}

#[derive(Debug)]
struct OwnedRuntimeState {
    runtime: Option<Runtime>,
    shutdown_callers: usize,
    shutdown_requested: bool,
}

/// Keeps the caller's own executor alive until its shutdown future returns or is dropped.
pub(crate) struct ShutdownCaller<'a>(&'a OwnedRuntime);

impl RuntimeHolder {
    /// Borrows the supplied executor or creates a native runtime with up to four workers.
    pub fn new(borrowed: Option<Handle>) -> SdkResult<Self> {
        Self::with_log_dispatch(borrowed, None)
    }

    /// Installs the SDK dispatch only on workers owned by this instance.
    #[doc(hidden)]
    pub fn with_log_dispatch(
        borrowed: Option<Handle>,
        dispatch: Option<tracing::Dispatch>,
    ) -> SdkResult<Self> {
        if let Some(handle) = borrowed {
            return Ok(Self::Borrowed(handle));
        }
        static NEXT_RUNTIME: AtomicU64 = AtomicU64::new(1);

        let workers = std::thread::available_parallelism().map_or(1, |count| count.get().min(4));
        let number = NEXT_RUNTIME.fetch_add(1, Ordering::Relaxed);
        let mut builder = tokio::runtime::Builder::new_multi_thread();
        builder
            .worker_threads(workers)
            .thread_name(format!("mp-sdk-{number}"))
            .enable_all();
        if let Some(dispatch) = dispatch {
            builder.on_thread_start(move || {
                SDK_LOG_DISPATCH.with(|slot| {
                    *slot.borrow_mut() = Some(tracing::dispatcher::set_default(&dispatch))
                });
            });
            builder.on_thread_stop(|| {
                SDK_LOG_DISPATCH.with(|slot| slot.borrow_mut().take());
            });
        }
        let runtime = builder
            .build()
            .map_err(|_| SdkError::Internal("could not create SDK runtime".into()))?;
        Ok(Self::Owned(OwnedRuntime {
            handle: runtime.handle().clone(),
            state: Mutex::new(OwnedRuntimeState {
                runtime: Some(runtime),
                shutdown_callers: 0,
                shutdown_requested: false,
            }),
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

    /// Registers a shutdown caller that needs to return on this owned runtime.
    pub(crate) fn shutdown_caller(&self) -> Option<ShutdownCaller<'_>> {
        let Self::Owned(owned) = self else {
            return None;
        };
        if Handle::try_current().ok().map(|handle| handle.id()) != Some(owned.handle.id()) {
            return None;
        }
        let mut state = owned
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        // The stop is committed once there are no registered callers left.
        if state.shutdown_requested && state.shutdown_callers == 0 {
            return None;
        }
        state.shutdown_callers += 1;
        Some(ShutdownCaller(owned))
    }

    /// Commits to stopping the owned runtime, with registered callers taking responsibility
    /// for the stop when they still need the executor to observe their result.
    pub(crate) fn defer_shutdown_to_callers(&self) -> bool {
        let Self::Owned(owned) = self else {
            return false;
        };
        let mut state = owned
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.shutdown_requested = true;
        state.shutdown_callers != 0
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
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .runtime
            .take()
    }
}

impl Drop for ShutdownCaller<'_> {
    /// The last waiting caller stops the runtime after observing or abandoning its result.
    fn drop(&mut self) {
        let runtime = {
            let mut state = self
                .0
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            state.shutdown_callers -= 1;
            if state.shutdown_requested && state.shutdown_callers == 0 {
                state.runtime.take()
            } else {
                None
            }
        };
        if let Some(runtime) = runtime {
            runtime.shutdown_background();
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Arc, time::Duration};
    use tokio::sync::oneshot;

    /// Cancelling one waiter leaves the owned executor available to the remaining waiter.
    #[tokio::test]
    async fn keeps_the_runtime_alive_until_the_last_shutdown_caller_leaves() {
        tokio::time::timeout(Duration::from_secs(5), async {
            let owner = Arc::new(RuntimeHolder::new(None).unwrap());
            let (first_entered, first_ready) = oneshot::channel();
            let first_owner = owner.clone();
            let first = owner.handle().spawn(async move {
                let _caller = first_owner.shutdown_caller().unwrap();
                first_entered.send(()).unwrap();
                std::future::pending::<()>().await;
            });
            let (second_entered, second_ready) = oneshot::channel();
            let (release, returned) = oneshot::channel();
            let second_owner = owner.clone();
            let second = owner.handle().spawn(async move {
                let _caller = second_owner.shutdown_caller().unwrap();
                second_entered.send(()).unwrap();
                returned.await.unwrap();
            });

            let (first_registered, second_registered) = tokio::join!(first_ready, second_ready);
            first_registered.unwrap();
            second_registered.unwrap();
            assert!(owner.defer_shutdown_to_callers());

            first.abort();
            assert!(first.await.unwrap_err().is_cancelled());
            assert_eq!(owner.handle().spawn(async { 42 }).await.unwrap(), 42);

            release.send(()).unwrap();
            second.await.unwrap();
            assert!(owner
                .handle()
                .spawn(async {})
                .await
                .unwrap_err()
                .is_cancelled());
        })
        .await
        .unwrap();
    }
}

/// Intentional test-only violation for the SDK static CI acceptance check.
#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(dead_code)]
fn gate_acceptance_negative_probe(runtime: &Runtime) {
    runtime.block_on(async {});
}
