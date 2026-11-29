//! Shared lifecycle for IM services and their cluster registration.

use std::{
    future::Future,
    io,
    sync::{Arc, Once},
};

use crate::cluster::ClusterRuntime;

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
