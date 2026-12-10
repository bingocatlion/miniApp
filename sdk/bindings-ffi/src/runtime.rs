//! Executor ownership for legacy binding instances.

use futures::future::{BoxFuture, LocalBoxFuture};
use mp_sdk_core::runtime::RuntimeHolder;
use std::any::Any;
use std::future::Future;
use std::sync::{Arc, OnceLock};
use tokio::task::JoinHandle;
use tokio_util::task::{AbortOnDropHandle, LocalPoolHandle};
use tracing::instrument::WithSubscriber;

use crate::error::{FfiResult, SdkError};

/// Shares one lazily created runtime among a binding instance and its child handles.
#[derive(Clone, Debug, Default)]
pub(crate) struct InstanceRuntime(Arc<InstanceExecutors>);

#[derive(Debug, Default)]
struct InstanceExecutors {
    runtime: OnceLock<RuntimeHolder>,
    local: OnceLock<LocalPoolHandle>,
    logs: OnceLock<tracing::Dispatch>,
}

/// Keeps each worker's Tokio task independent of the binding's result type.
type WorkerOutput = Box<dyn Any + Send>;

/// A factory remains sendable while its future is created on the pinned worker.
type LocalFutureFactory = Box<dyn FnOnce() -> LocalBoxFuture<'static, WorkerOutput> + Send>;

impl InstanceRuntime {
    /// Starts an owned instance runtime and reports a startup failure to the caller.
    #[cfg(feature = "im")]
    pub(crate) fn try_new() -> FfiResult<Self> {
        let runtime = RuntimeHolder::new(None)?;
        Ok(Self(Arc::new(InstanceExecutors {
            runtime: OnceLock::from(runtime),
            local: OnceLock::new(),
            logs: OnceLock::new(),
        })))
    }

    /// Starts the runtime at the first operation, including for infallible constructors.
    pub(crate) fn executor(&self) -> &tokio::runtime::Handle {
        self.0
            .runtime
            .get_or_init(|| {
                RuntimeHolder::with_log_dispatch(None, self.0.logs.get().cloned())
                    .expect("failed to create SDK instance runtime")
            })
            .handle()
    }

    /// Runs an operation on the owning SDK and cancels it if its caller is dropped.
    pub(crate) async fn run<F>(&self, future: F) -> FfiResult<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let future: BoxFuture<'static, WorkerOutput> = Box::pin(Self::erase_output(future));
        Self::restore_output(Self::wait(self.executor().spawn(future)).await?)
    }

    /// Polls a local protocol future on the instance's dedicated async worker.
    pub(crate) async fn run_local<F, Fut>(&self, spawn: F) -> FfiResult<Fut::Output>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future + 'static,
        Fut::Output: Send + 'static,
    {
        let worker = self.spawn_local(Box::new(move || Box::pin(Self::erase_output(spawn()))));
        Self::restore_output(Self::wait(worker).await?)
    }

    /// Shares the foundation's dispatch after a successful host build.
    #[cfg(feature = "host")]
    pub(crate) fn install_log_dispatch(&self, dispatch: Option<tracing::Dispatch>) {
        if let Some(dispatch) = dispatch {
            let _ = self.0.logs.set(dispatch);
        }
    }

    /// Finishes a pinned protocol command after accepting its durable state change.
    #[cfg(any(feature = "im", test))]
    pub(crate) async fn run_local_to_completion<F, Fut>(&self, spawn: F) -> FfiResult<Fut::Output>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future + 'static,
        Fut::Output: Send + 'static,
    {
        let owner = self.clone();
        let worker = self.spawn_local(Box::new(move || {
            Box::pin(async move {
                let _owner = owner;
                Self::erase_output(spawn()).await
            })
        }));
        Self::restore_output(worker.await.map_err(Self::worker_error)?)
    }

    /// Shares the instance trace scope with cancellable and durable pinned operations.
    fn spawn_local(&self, spawn: LocalFutureFactory) -> JoinHandle<WorkerOutput> {
        let local = self.0.local.get_or_init(|| LocalPoolHandle::new(1));
        let logs = self.0.logs.get().cloned();
        local.spawn_pinned(move || async move {
            if let Some(dispatch) = logs {
                tracing::dispatcher::with_default(&dispatch, spawn)
                    .with_subscriber(dispatch)
                    .await
            } else {
                spawn().await
            }
        })
    }

    /// Offloads finite synchronous work while the foreign future waits asynchronously.
    pub(crate) async fn run_blocking<F, T>(&self, work: F) -> FfiResult<T>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        let work: Box<dyn FnOnce() -> WorkerOutput + Send> = Box::new(move || Box::new(work()));
        Self::restore_output(Self::wait(self.executor().spawn_blocking(work)).await?)
    }

    /// Keeps an accepted command alive so all of its durable state updates can finish.
    pub(crate) async fn run_to_completion<F>(&self, future: F) -> FfiResult<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let owner = self.clone();
        let future: BoxFuture<'static, WorkerOutput> = Box::pin(async move {
            let _owner = owner;
            Self::erase_output(future).await
        });
        Self::restore_output(
            self.executor()
                .spawn(future)
                .await
                .map_err(Self::worker_error)?,
        )
    }

    /// Boxes the result on the worker so the binding can restore its original type.
    async fn erase_output<T: Send + 'static>(future: impl Future<Output = T>) -> WorkerOutput {
        Box::new(future.await)
    }

    /// Restores the type selected when the binding submitted the task.
    fn restore_output<T: Send + 'static>(output: WorkerOutput) -> FfiResult<T> {
        output.downcast::<T>().map(|value| *value).map_err(|_| {
            tracing::error!("SDK binding worker returned an unexpected type");
            SdkError::internal()
        })
    }

    /// Waits for a worker and aborts it when the awaiting future is dropped.
    async fn wait(worker: JoinHandle<WorkerOutput>) -> FfiResult<WorkerOutput> {
        AbortOnDropHandle::new(worker)
            .await
            .map_err(Self::worker_error)
    }

    /// Maps worker termination to the binding error returned to the caller.
    fn worker_error(error: tokio::task::JoinError) -> SdkError {
        if error.is_cancelled() {
            return SdkError::operation_cancelled();
        }
        tracing::error!(%error, "SDK binding task failed");
        SdkError::internal()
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

    /// Concurrent worker paths return their own typed values and preserve inner domain errors.
    #[tokio::test]
    async fn should_return_the_original_output_from_each_worker_path() {
        let runtime = InstanceRuntime::default();
        let (regular, local, blocking, durable, durable_local) = tokio::join!(
            runtime.run(async { String::from("regular") }),
            runtime.run_local(|| async {
                let value = std::rc::Rc::new(7u64);
                tokio::task::yield_now().await;
                *value
            }),
            runtime.run_blocking(|| vec![1u8, 2, 3]),
            runtime.run_to_completion(async { Err::<(), _>("command error") }),
            runtime.run_local_to_completion(|| async { Some(false) }),
        );
        assert_eq!(regular.unwrap(), "regular");
        assert_eq!(local.unwrap(), 7);
        assert_eq!(blocking.unwrap(), [1, 2, 3]);
        assert_eq!(durable.unwrap(), Err("command error"));
        assert_eq!(durable_local.unwrap(), Some(false));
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

    /// An accepted command finishes its updates after the caller stops awaiting the result.
    #[tokio::test]
    async fn should_finish_accepted_command_after_the_foreign_future_is_dropped() {
        let runtime = InstanceRuntime::default();
        let (started, ready) = tokio::sync::oneshot::channel();
        let (release, proceed) = tokio::sync::oneshot::channel();
        let (finished, result) = tokio::sync::oneshot::channel();
        let mut command = Box::pin(runtime.run_to_completion(async move {
            started.send(()).unwrap();
            proceed.await.unwrap();
            finished.send(()).unwrap();
        }));
        tokio::select! {
            ready = ready => ready.unwrap(),
            outcome = &mut command => panic!("command unexpectedly exited: {outcome:?}"),
        }
        drop(command);
        drop(runtime);
        release.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), result)
            .await
            .expect("accepted command completes")
            .expect("command retains the runtime");
    }

    /// A durable protocol command can keep thread-local data across its awaits.
    #[tokio::test]
    async fn should_finish_pinned_command_after_the_foreign_future_is_dropped() {
        let runtime = InstanceRuntime::default();
        let (started, ready) = tokio::sync::oneshot::channel();
        let (release, proceed) = tokio::sync::oneshot::channel();
        let (finished, result) = tokio::sync::oneshot::channel();
        let mut command = Box::pin(runtime.run_local_to_completion(move || async move {
            let data = std::rc::Rc::new(42);
            started.send(()).unwrap();
            proceed.await.unwrap();
            finished.send(*data).unwrap();
        }));
        tokio::select! {
            ready = ready => ready.unwrap(),
            outcome = &mut command => panic!("command unexpectedly exited: {outcome:?}"),
        }
        drop(command);
        drop(runtime);
        release.send(()).unwrap();
        let data = tokio::time::timeout(std::time::Duration::from_secs(3), result)
            .await
            .expect("accepted protocol command completes")
            .unwrap();
        assert_eq!(data, 42);
    }
}
