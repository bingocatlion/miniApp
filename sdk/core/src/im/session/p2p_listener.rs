//! Lifetime of a certified Iroh listener belonging to a bound application.

use std::{sync::Arc, time::Duration};

use im_protocol::protocol::P2pEndpointInfo;
use tokio::{runtime::Handle, sync::oneshot, time::Instant};
use tokio_util::sync::{CancellationToken, DropGuard};

use super::ImLease;
use crate::{
    p2p::{
        IrohNativeP2pTransport, P2pCertificateIdentity, P2pLocalIdentity, P2pPeerId, P2pTransport,
    },
    SdkError, SdkResult,
};

pub(super) const P2P_REGISTRATION_SECONDS: i64 = 120;
const REUSE_FOR: Duration = Duration::from_secs(90);

/// Owns a listener until its application closes or the online registration expires.
pub(super) struct P2pListener {
    pub(super) handle: P2pListenerHandle,
    started: Instant,
    _stop: DropGuard,
}

/// A handle that can move data without owning the listener's lifetime.
#[derive(Clone)]
pub(crate) struct P2pListenerHandle {
    pub(crate) peer: P2pPeerId,
    pub(crate) transport: Arc<IrohNativeP2pTransport>,
    stopped: CancellationToken,
}

impl P2pListener {
    /// Starts Iroh on the SDK executor and arms cleanup before the registration request.
    pub(super) async fn start(
        runtime: &Handle,
        lease: ImLease,
        identity: P2pCertificateIdentity,
        mut peer: P2pPeerId,
    ) -> SdkResult<(Self, P2pEndpointInfo)> {
        let stop = CancellationToken::new();
        let guard = stop.clone().drop_guard();
        let stopped = CancellationToken::new();
        let worker_stopped = stopped.clone();
        let transport = Arc::new(IrohNativeP2pTransport::with_certificate_identity(identity));
        let worker = transport.clone();
        let (bound, ready) = oneshot::channel();
        let local = P2pLocalIdentity::new(peer.clone());
        runtime.spawn(async move {
            let _signal = worker_stopped.clone().drop_guard();
            let result = tokio::select! {
                result = worker.start(&local) => result.map_err(SdkError::from).and_then(|()| {
                    Ok(P2pEndpointInfo {
                        endpoint_id: worker.endpoint_id().ok_or_else(listener_closed)?,
                        endpoint_ticket: worker.endpoint_addr().ok_or_else(listener_closed)?,
                        ..Default::default()
                    })
                }),
                () = lease.ended() => Err(listener_closed()),
                () = stop.cancelled() => Err(listener_closed()),
            };
            let listening = result.is_ok();
            if bound.send(result).is_ok() && listening {
                tokio::select! {
                    () = lease.ended() => {},
                    () = stop.cancelled() => {},
                    () = tokio::time::sleep(Duration::from_secs(P2P_REGISTRATION_SECONDS as u64)) => {},
                }
            }
            worker_stopped.cancel();
            if worker.stop().await.is_err() {
                tracing::debug!("application P2P listener already closing");
            }
        });
        let endpoint = ready.await.map_err(|_| listener_closed())??;
        peer.endpoint_id.clone_from(&endpoint.endpoint_id);
        Ok((
            Self {
                handle: P2pListenerHandle {
                    peer,
                    transport,
                    stopped,
                },
                started: Instant::now(),
                _stop: guard,
            },
            endpoint,
        ))
    }

    /// Reuses the endpoint while its original registration covers another operation.
    pub(super) fn reusable(&self) -> bool {
        self.started.elapsed() < REUSE_FOR && self.handle.check_running().is_ok()
    }
}

impl P2pListenerHandle {
    /// Rejects a late registration acknowledgement after the listener has closed.
    pub(crate) fn check_running(&self) -> SdkResult<()> {
        if self.stopped.is_cancelled() {
            return Err(listener_closed());
        }
        Ok(())
    }
}

/// Reports a listener that closed while binding its endpoint.
fn listener_closed() -> SdkError {
    SdkError::NetworkError("application P2P listener closed".into())
}
