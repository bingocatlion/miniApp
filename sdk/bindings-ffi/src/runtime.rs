//! Executor ownership for legacy binding instances.

use mp_sdk_core::runtime::RuntimeHolder;
use std::future::Future;
use std::sync::{Arc, OnceLock};
use tokio::task::JoinHandle;
use tokio_util::task::{AbortOnDropHandle, LocalPoolHandle};

use crate::error::{FfiResult, SdkError};

/// Shares one lazily created runtime among a binding instance and its child handles.
#[derive(Clone, Debug, Default)]
pub(crate) struct InstanceRuntime(Arc<InstanceExecutors>);

#[derive(Debug, Default)]
struct InstanceExecutors {
    runtime: OnceLock<RuntimeHolder>,
    local: OnceLock<LocalPoolHandle>,
}

impl InstanceRuntime {
    /// Starts the runtime at the first operation, including for infallible constructors.
    pub(crate) fn executor(&self) -> &tokio::runtime::Handle {
        self.0
            .runtime
            .get_or_init(|| {
                RuntimeHolder::new(None).expect("failed to create SDK instance runtime")
            })
            .handle()
    }

    /// Runs an operation on the owning SDK and cancels it if its caller is dropped.
    pub(crate) async fn run<F>(&self, future: F) -> FfiResult<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        Self::wait(self.executor().spawn(future)).await
    }

    /// Polls a local protocol future on the instance's dedicated async worker.
    pub(crate) async fn run_local<F, Fut>(&self, spawn: F) -> FfiResult<Fut::Output>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future + 'static,
        Fut::Output: Send + 'static,
    {
        let local = self.0.local.get_or_init(|| LocalPoolHandle::new(1));
        Self::wait(local.spawn_pinned(spawn)).await
    }

    /// Offloads finite synchronous work while the foreign future waits asynchronously.
    pub(crate) async fn run_blocking<F, T>(&self, work: F) -> FfiResult<T>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        Self::wait(self.executor().spawn_blocking(work)).await
    }

    /// Waits for a worker and aborts it when the awaiting future is dropped.
    async fn wait<T>(worker: JoinHandle<T>) -> FfiResult<T> {
        AbortOnDropHandle::new(worker).await.map_err(|error| {
            if error.is_cancelled() {
                return SdkError::OperationCancelled;
            }
            tracing::error!(%error, "SDK binding task failed");
            SdkError::Internal
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::Notify;

    struct NotifyOnDrop(Arc<Notify>);

    impl Drop for NotifyOnDrop {
        /// Reports when the worker has stopped.
        fn drop(&mut self) {
            self.0.notify_one();
        }
    }

    /// Cancelling the outer future stops its worker while keeping the instance usable.
    #[tokio::test]
    async fn should_cancel_sdk_job_when_foreign_future_is_dropped() {
        let runtime = InstanceRuntime::default();
        let started = Arc::new(Notify::new());
        let released = Arc::new(Notify::new());
        let worker_started = started.clone();
        let worker_released = released.clone();
        let mut operation = Box::pin(runtime.run(async move {
            let _done = NotifyOnDrop(worker_released);
            worker_started.notify_one();
            std::future::pending::<()>().await;
        }));
        tokio::select! {
            _ = started.notified() => {},
            result = &mut operation => panic!("worker unexpectedly exited: {result:?}"),
        }
        drop(operation);
        tokio::time::timeout(std::time::Duration::from_secs(3), released.notified())
            .await
            .expect("dropping the foreign future stops its worker");
        assert_eq!(runtime.run(async { 42 }).await.unwrap(), 42);
    }
}
