//! Shared lifecycle for IM services and their cluster registration.

use std::{
    collections::BTreeMap,
    future::Future,
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Once,
    },
    time::Duration,
};

use tokio::{
    sync::{watch, Mutex},
    task::JoinHandle,
    time::MissedTickBehavior,
};

use im_protocol::error::{ProtocolError, ProtocolResult};

use crate::cluster::ClusterRuntime;

/// Serializes IM startup and shutdown and owns each cycle's periodic workers.
#[derive(Default)]
pub struct ProtocolLifecycle {
    running: AtomicBool,
    tasks: Mutex<Vec<PeriodicTask>>,
}

impl ProtocolLifecycle {
    /// Reports whether a cycle owns the service, including while shutdown is draining.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    /// Starts one set of workers and publishes the running state after setup completes.
    pub async fn start(
        &self,
        setup: impl AsyncFnOnce() -> ProtocolResult<Vec<PeriodicTask>>,
    ) -> ProtocolResult<()> {
        let mut tasks = self.tasks.lock().await;
        if self.is_running() {
            return Err(ProtocolError::InternalError(
                "Server is already running".into(),
            ));
        }
        *tasks = setup().await?;
        self.running.store(true, Ordering::Release);
        Ok(())
    }

    /// Checks whether a named periodic worker belongs to the current cycle.
    pub async fn has_periodic_task(&self, name: &str) -> bool {
        self.tasks.lock().await.iter().any(|task| task.name == name)
    }

    /// Stops periodic work and then finishes host cleanup before releasing the cycle.
    /// Shutdown callbacks must tolerate a retry after their previous waiter was cancelled.
    pub async fn stop<T>(
        &self,
        request_stop: impl FnOnce() -> T,
        finish_stop: impl AsyncFnOnce(T) -> ProtocolResult<()>,
    ) -> ProtocolResult<()> {
        let mut tasks = self.tasks.lock().await;
        if !self.is_running() {
            return Ok(());
        }
        let host = request_stop();
        for task in &*tasks {
            task.request_stop();
        }
        for task in &*tasks {
            task.shutdown().await;
        }
        tasks.clear();
        finish_stop(host).await?;
        self.running.store(false, Ordering::Release);
        Ok(())
    }
}

/// Owns named gateway workers whose stop signal is supplied by their host.
#[derive(Default)]
pub struct BackgroundWorkers {
    workers: parking_lot::Mutex<BTreeMap<&'static str, Arc<WorkerJoin>>>,
}

type WorkerJoin = Mutex<Option<JoinHandle<()>>>;

impl BackgroundWorkers {
    /// Starts one worker for a name until its owner rejoins it.
    pub fn spawn(
        &self,
        name: &'static str,
        worker: impl Future<Output = ()> + Send + 'static,
    ) -> bool {
        let mut workers = self.workers.lock();
        let std::collections::btree_map::Entry::Vacant(entry) = workers.entry(name) else {
            return false;
        };
        entry.insert(Arc::new(Mutex::new(Some(tokio::spawn(worker)))));
        true
    }

    /// Reports whether the start cycle still owns this worker.
    pub fn contains(&self, name: &'static str) -> bool {
        self.workers.lock().contains_key(name)
    }

    /// Joins the registered workers after their host requests shutdown.
    ///
    /// Cancelling the wait leaves each unfinished worker registered for another drain.
    pub async fn drain(&self) {
        let workers: Vec<_> = self
            .workers
            .lock()
            .iter()
            .map(|(&name, worker)| (name, Arc::clone(worker)))
            .collect();
        for (name, worker) in workers {
            join_worker(name, &worker).await;
            let mut registered = self.workers.lock();
            if registered
                .get(name)
                .is_some_and(|current| Arc::ptr_eq(current, &worker))
            {
                registered.remove(name);
            }
        }
    }
}

/// Keeps the join handle owned until the wait finishes, including across cancellation.
pub(crate) async fn join_worker(name: &'static str, worker: &WorkerJoin) {
    let mut worker = worker.lock().await;
    if let Some(handle) = worker.as_mut() {
        if let Err(error) = handle.await {
            tracing::warn!(task = name, %error, "IM worker exited unexpectedly");
        }
        *worker = None;
    }
}

#[cfg(test)]
mod background_worker_tests {
    use super::BackgroundWorkers;
    use std::{future::ready, sync::Arc, time::Duration};
    use tokio::{sync::Notify, time::timeout};

    /// An abandoned waiter keeps the original worker registered until it has completed.
    #[tokio::test(start_paused = true)]
    async fn should_keep_a_draining_worker_registered_until_it_finishes() {
        let workers = BackgroundWorkers::default();
        let processing = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        assert!(workers.spawn("expiry", {
            let (processing, release) = (processing.clone(), release.clone());
            async move {
                processing.notify_one();
                release.notified().await;
            }
        }));
        processing.notified().await;
        assert!(workers.spawn("moderation", ready(())));
        assert!(!workers.spawn("expiry", ready(())));
        assert!(timeout(Duration::from_millis(1), workers.drain())
            .await
            .is_err());
        assert!(workers.contains("expiry"));
        assert!(!workers.spawn("expiry", ready(())));
        release.notify_one();
        timeout(Duration::from_millis(1), workers.drain())
            .await
            .unwrap();
        assert!(!workers.contains("expiry"));
        assert!(!workers.contains("moderation"));
        assert!(workers.spawn("expiry", ready(())));
        workers.drain().await;
        assert!(!workers.contains("expiry"));
    }
}

/// Owns a periodic gateway task for one start cycle.
#[derive(Debug)]
pub struct PeriodicTask {
    name: &'static str,
    stop: watch::Sender<()>,
    worker: WorkerJoin,
}

impl PeriodicTask {
    /// Starts a task that awaits each tick before taking more work.
    pub fn spawn<F: Future<Output = ()> + Send>(
        name: &'static str,
        interval: Duration,
        mut tick: impl FnMut() -> F + Send + 'static,
    ) -> Self {
        Self::spawn_with_stop(
            name,
            interval,
            Duration::ZERO,
            MissedTickBehavior::Burst,
            move |_| tick(),
        )
    }

    /// Starts after the given delay and lets the active batch check for shutdown between items.
    pub(crate) fn spawn_with_stop<F: Future<Output = ()> + Send>(
        name: &'static str,
        interval: Duration,
        delay: Duration,
        missed_ticks: MissedTickBehavior,
        mut tick: impl FnMut(watch::Receiver<()>) -> F + Send + 'static,
    ) -> Self {
        let (stop, mut stopped) = watch::channel(());
        let worker = tokio::spawn(async move {
            let mut interval =
                tokio::time::interval_at(tokio::time::Instant::now() + delay, interval);
            interval.set_missed_tick_behavior(missed_ticks);
            tracing::debug!(task = name, "Periodic IM worker started");
            loop {
                tokio::select! {
                    biased;
                    _ = stopped.changed() => break,
                    _ = interval.tick() => tick(stopped.clone()).await,
                }
            }
            tracing::debug!(task = name, "Periodic IM worker stopped");
        });
        Self {
            name,
            stop,
            worker: Mutex::new(Some(worker)),
        }
    }

    /// Runs synchronous storage work on the blocking pool and joins it before shutdown.
    pub(crate) fn spawn_blocking_with_stop(
        name: &'static str,
        interval: Duration,
        delay: Duration,
        tick: impl Fn(watch::Receiver<()>) + Send + Sync + 'static,
    ) -> Self {
        let tick = Arc::new(tick);
        Self::spawn_with_stop(
            name,
            interval,
            delay,
            MissedTickBehavior::Burst,
            move |stop| {
                let tick = Arc::clone(&tick);
                async move {
                    if let Err(error) = tokio::task::spawn_blocking(move || tick(stop)).await {
                        tracing::warn!(task = name, %error, "Periodic IM blocking batch failed");
                    }
                }
            },
        )
    }

    /// Provides the stop-only sender for callers using a legacy startup API.
    pub(crate) fn stop_signal(&self) -> watch::Sender<()> {
        self.stop.clone()
    }

    /// Signals the worker to stop taking ticks.
    pub fn request_stop(&self) {
        self.stop.send_replace(());
    }

    /// Stops the worker and waits for the current tick to finish.
    pub async fn shutdown(&self) {
        self.request_stop();
        join_worker(self.name, &self.worker).await;
    }
}

/// Treats a stop signal or the loss of the task owner as a request to stop taking work.
pub(crate) fn stop_requested(stop: Option<&watch::Receiver<()>>) -> bool {
    stop.is_some_and(|stop| stop.has_changed().unwrap_or(true))
}

#[cfg(test)]
mod periodic_task_tests {
    use std::{
        future::ready,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        time::Duration,
    };

    use tokio::sync::Notify;

    use super::PeriodicTask;

    /// A cancelled stop waiter leaves the worker available to drain on retry.
    #[tokio::test(start_paused = true)]
    async fn should_stop_after_in_flight_tick_even_when_waiter_is_cancelled() {
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let ticks = Arc::new(AtomicUsize::new(0));
        let task = PeriodicTask::spawn("updates", Duration::from_secs(1), {
            let (started, release, ticks) = (started.clone(), release.clone(), ticks.clone());
            move || {
                let (started, release, ticks) = (started.clone(), release.clone(), ticks.clone());
                async move {
                    ticks.fetch_add(1, Ordering::Relaxed);
                    started.notify_one();
                    release.notified().await;
                }
            }
        });
        tokio::time::timeout(Duration::from_secs(1), started.notified())
            .await
            .expect("initial poll starts without waiting a full interval");

        for _ in 0..2 {
            tokio::select! {
                biased;
                () = task.shutdown() => panic!("shutdown returned before the batch completed"),
                () = ready(()) => {}
            }
        }
        tokio::time::advance(Duration::from_secs(3)).await;
        release.notify_one();
        tokio::time::timeout(Duration::from_secs(1), task.shutdown())
            .await
            .expect("shutdown finishes when the active batch is released");
        assert_eq!(ticks.load(Ordering::Relaxed), 1, "no further batch starts");
    }
}

/// The cluster registration owned by a running IM gateway.
pub struct Runtime {
    cluster: Option<Arc<OwnedCluster>>,
}

impl Runtime {
    /// Returns the shared cluster handle for routing and readiness.
    pub fn cluster(&self) -> Option<&Arc<ClusterRuntime>> {
        self.cluster.as_ref().map(|owner| &owner.runtime)
    }

    /// Moves synchronous cluster deregistration off the protocol executor.
    async fn stop_cluster(&self) -> io::Result<()> {
        if let Some(cluster) = self.cluster.clone() {
            tokio::task::spawn_blocking(move || cluster.stop())
                .await
                .map_err(|_| io::Error::other("IM cluster shutdown failed"))?;
        }
        Ok(())
    }
}

impl Drop for Runtime {
    /// Releases a registration even if the gateway's startup or shutdown future is cancelled.
    fn drop(&mut self) {
        let Some(cluster) = self.cluster.take() else {
            return;
        };
        if cluster.stopped.is_completed() {
            return;
        }
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn_blocking(move || cluster.stop());
        } else {
            cluster.stop();
        }
    }
}

struct OwnedCluster {
    runtime: Arc<ClusterRuntime>,
    stopped: Once,
}

impl OwnedCluster {
    /// Deregisters this instance once, including when callers wait concurrently.
    fn stop(&self) {
        self.stopped.call_once(|| self.runtime.stop());
    }
}

/// Starts cluster registration before the supplied gateway services and rolls it back on failure.
pub async fn start<T>(
    cluster: Option<impl FnOnce() -> ClusterRuntime + Send + 'static>,
    start_services: impl AsyncFnOnce(Option<Arc<ClusterRuntime>>) -> io::Result<T>,
) -> io::Result<(Runtime, T)> {
    let runtime = match cluster {
        Some(build) => tokio::task::spawn_blocking(move || Runtime {
            cluster: Some(Arc::new(OwnedCluster {
                runtime: Arc::new(build()),
                stopped: Once::new(),
            })),
        })
        .await
        .map_err(|_| io::Error::other("IM cluster startup failed"))?,
        None => Runtime { cluster: None },
    };
    match start_services(runtime.cluster().cloned()).await {
        Ok(services) => Ok((runtime, services)),
        Err(error) => {
            if let Err(stop_error) = runtime.stop_cluster().await {
                tracing::warn!(%stop_error, "IM startup rollback failed");
            }
            Err(error)
        }
    }
}

/// Quiesces the gateway services and then deregisters the cluster node.
pub async fn stop(
    runtime: &Runtime,
    stop_services: impl Future<Output = io::Result<()>>,
) -> io::Result<()> {
    let service_result = stop_services.await;
    let cluster_result = runtime.stop_cluster().await;
    service_result.and(cluster_result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::ready;

    /// An isolated in-memory node for lifecycle tests.
    fn local_cluster() -> ClusterRuntime {
        ClusterRuntime::start_configured(
            814,
            "http://127.0.0.1:814".into(),
            2,
            30,
            3,
            #[cfg(feature = "redis-cache")]
            || Err(mp_infra::cache::CachePolicyError::InvalidPrefix),
        )
    }

    /// A failed gateway startup must release the registration before returning its error.
    #[tokio::test]
    async fn unregisters_the_cluster_when_service_start_fails() {
        let mut registry = None;
        let result = start(Some(local_cluster), async |cluster| {
            let cluster = cluster.expect("cluster supplied to the gateway");
            assert!(cluster.registry.get_node(814).is_some());
            registry = Some(cluster.registry.clone());
            Err::<(), _>(io::Error::other("fixture service startup failed"))
        })
        .await;
        assert!(
            matches!(result, Err(error) if error.to_string() == "fixture service startup failed")
        );
        assert!(registry.unwrap().get_node(814).is_none());
    }

    /// Dropping the start future while the adapter is opening must release the registration.
    #[tokio::test]
    async fn unregisters_the_cluster_when_start_is_cancelled() {
        use std::{future::pending, time::Duration};
        let (started, registered) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(start(Some(local_cluster), async move |cluster| {
            let cluster = cluster.expect("cluster supplied to the gateway");
            started.send(cluster.registry.clone()).unwrap();
            pending::<io::Result<()>>().await
        }));
        let registry = registered.await.unwrap();
        assert!(registry.get_node(814).is_some());
        task.abort();
        assert!(task.await.is_err());
        tokio::time::timeout(Duration::from_secs(1), async {
            while registry.get_node(814).is_some() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("cancelled startup unregisters the node");
    }

    /// A repeated stop cannot deregister a replacement using the same node ID.
    #[tokio::test]
    async fn repeated_stop_leaves_a_replacement_node_registered() {
        let (runtime, registry) = start(Some(local_cluster), async |cluster| {
            Ok(cluster.unwrap().registry.clone())
        })
        .await
        .unwrap();
        let mut replacement = registry.get_node(814).unwrap();
        replacement.address = "http://127.0.0.1:815".into();

        let (first, concurrent) =
            tokio::join!(stop(&runtime, ready(Ok(()))), stop(&runtime, ready(Ok(()))));
        first.unwrap();
        concurrent.unwrap();
        assert!(registry.get_node(814).is_none());

        registry.register_node(replacement);
        stop(&runtime, ready(Ok(()))).await.unwrap();
        drop(runtime);
        assert_eq!(
            registry.get_node(814).unwrap().address,
            "http://127.0.0.1:815"
        );
    }

    /// Single-node embeddings can start and stop without selecting a cluster backend.
    #[tokio::test]
    async fn runs_without_cluster_registration() {
        let (runtime, service) = start(None::<fn() -> ClusterRuntime>, async |cluster| {
            assert!(cluster.is_none());
            Ok("local IM service")
        })
        .await
        .unwrap();
        assert_eq!(service, "local IM service");
        assert!(runtime.cluster().is_none());
        stop(&runtime, ready(Ok(()))).await.unwrap();
    }

    /// Service shutdown runs before the node disappears, and errors still release registration.
    #[tokio::test]
    async fn unregisters_the_cluster_even_when_service_stop_fails() {
        let (runtime, registry) = start(Some(local_cluster), async |cluster| {
            Ok(cluster.unwrap().registry.clone())
        })
        .await
        .unwrap();
        let error = stop(&runtime, async {
            assert!(registry.get_node(814).is_some());
            Err(io::Error::other("fixture service shutdown failed"))
        })
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "fixture service shutdown failed");
        assert!(
            registry.get_node(814).is_none(),
            "shutdown released the node"
        );
    }
}
