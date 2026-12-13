//! HTTP upgrade and socket lifecycle for Wire2 gateways.

use actix::{Actor, StreamHandler};
use actix_web::{web, Error, HttpRequest, HttpResponse};
use actix_web_actors::ws;
use async_trait::async_trait;
use im_protocol::{
    transport::Connection,
    wire2::frame::{HEADER_LEN, MAX_RECORD_BODY},
    ProtocolError, ProtocolResult,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{future::Future, sync::Arc, time::Duration};
use tokio::{runtime::Handle, sync::mpsc};
use tokio_util::task::TaskTracker;

pub mod actor;
pub mod gateway;
pub mod keyset;
mod metadata;
#[cfg(feature = "postgres")]
pub mod platform_revocation;
pub mod registry;
pub mod runtime;

pub use metadata::{ConnectionMetadata, AUTHENTICATED_FALLBACK_DEVICE_ID, CLIENT_SESSION_ID};
pub use tokio_util::task::task_tracker::TaskTrackerToken as SocketLifetime;

/// Upgrades HTTP to WebSocket with a host-supplied Wire2 connection actor.
pub fn upgrade<A>(
    request: &HttpRequest,
    payload: web::Payload,
    actor: impl FnOnce(Option<String>) -> A,
) -> Result<HttpResponse, Error>
where
    A: Actor<Context = ws::WebsocketContext<A>>
        + StreamHandler<Result<ws::Message, ws::ProtocolError>>,
{
    let peer_addr = request
        .connection_info()
        .realip_remote_addr()
        .map(str::to_owned);
    tracing::debug!(
        has_peer_addr = peer_addr.is_some(),
        "starting Wire2 WebSocket upgrade"
    );
    // Each binary message contains one Wire2 frame, including its fixed header.
    ws::WsResponseBuilder::new(actor(peer_addr), request, payload)
        .frame_size(HEADER_LEN + MAX_RECORD_BODY)
        .start()
}

/// Keeps socket cleanup on the gateway executor after the HTTP workers stop.
pub struct SocketCleanup {
    runtime: Handle,
    lifetimes: TaskTracker,
}

impl SocketCleanup {
    /// Captures the gateway's runtime, which must outlive the HTTP listener.
    pub fn new(runtime: Handle) -> Self {
        Self {
            runtime,
            lifetimes: TaskTracker::new(),
        }
    }

    /// Registers the socket until its detached cleanup has finished.
    pub fn track(&self) -> SocketLifetime {
        self.lifetimes.token()
    }

    /// Runs detached socket work on the gateway runtime and releases its shutdown token afterward.
    pub fn finish(
        &self,
        lifetime: Option<SocketLifetime>,
        work: impl Future<Output = ()> + Send + 'static,
    ) {
        self.runtime.spawn(async move {
            let _lifetime = lifetime;
            work.await;
        });
    }

    /// Waits for started sockets and their cleanup after the listener has stopped.
    pub async fn drain(&self, timeout: Duration) -> bool {
        self.lifetimes.close();
        tokio::time::timeout(timeout, self.lifetimes.wait())
            .await
            .is_ok()
    }
}

/// Queues protocol frames for the writer of a single WebSocket.
pub struct WsOutboundConnection {
    connection_id: String,
    remote_addr: Option<String>,
    tx: mpsc::UnboundedSender<Vec<u8>>,
    connected: Arc<AtomicBool>,
}

impl WsOutboundConnection {
    /// Creates an outbound protocol connection backed by the socket writer queue.
    pub fn new(
        connection_id: String,
        remote_addr: Option<String>,
        tx: mpsc::UnboundedSender<Vec<u8>>,
    ) -> Self {
        Self {
            connection_id,
            remote_addr,
            tx,
            connected: Arc::new(AtomicBool::new(true)),
        }
    }
}

#[async_trait]
impl Connection for WsOutboundConnection {
    /// Copies a protocol frame into the socket writer queue.
    async fn send(&mut self, data: &[u8]) -> ProtocolResult<()> {
        if !self.connected.load(Ordering::SeqCst) {
            return Err(ProtocolError::InternalError(
                "Connection is closed".to_string(),
            ));
        }
        self.tx
            .send(data.to_vec())
            .map_err(|e| ProtocolError::InternalError(format!("Failed to send data: {}", e)))?;
        Ok(())
    }

    /// Inbound data is read by the WebSocket actor.
    async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "Receive not supported on outbound connection".to_string(),
        ))
    }

    /// Prevents the protocol server from queuing more frames via this connection.
    async fn close(&mut self) -> ProtocolResult<()> {
        self.connected.store(false, Ordering::SeqCst);
        Ok(())
    }

    /// Reports whether this connection still accepts outbound frames.
    fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    /// Identifies the same socket in the protocol server registry.
    fn connection_id(&self) -> String {
        self.connection_id.clone()
    }

    /// Returns the peer address attached by the HTTP listener.
    fn remote_addr(&self) -> Option<String> {
        self.remote_addr.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::{http::StatusCode, test as web_test, App};
    use base64::{engine::general_purpose::STANDARD, Engine as _};

    struct TestSocket;

    impl Actor for TestSocket {
        type Context = ws::WebsocketContext<Self>;
    }

    impl StreamHandler<Result<ws::Message, ws::ProtocolError>> for TestSocket {
        /// Keeps the actor idle so the test can observe the upgrade alone.
        fn handle(&mut self, _: Result<ws::Message, ws::ProtocolError>, _: &mut Self::Context) {}
    }

    /// The shared HTTP entry point supplies the peer IP and preserves handshake errors.
    #[test]
    fn should_upgrade_websocket_with_the_request_peer_address() {
        actix::System::new().block_on(async {
            let listener = web_test::init_service(App::new().route(
                "/ws/integrated",
                web::get().to(|request: HttpRequest, payload: web::Payload| async move {
                    upgrade(&request, payload, |peer| {
                        assert_eq!(peer.as_deref(), Some("127.0.0.1"));
                        TestSocket
                    })
                }),
            ))
            .await;
            let request = web_test::TestRequest::get()
                .uri("/ws/integrated")
                .peer_addr("127.0.0.1:43210".parse().unwrap())
                .insert_header(("Connection", "Upgrade"))
                .insert_header(("Upgrade", "websocket"))
                .insert_header(("Sec-WebSocket-Version", "13"))
                .insert_header(("Sec-WebSocket-Key", STANDARD.encode(b"the sample nonce")))
                .to_request();
            let response = web_test::call_service(&listener, request).await;
            assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
            assert_eq!(
                response.headers().get("sec-websocket-accept").unwrap(),
                "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
            );

            let request = web_test::TestRequest::get()
                .uri("/ws/integrated")
                .peer_addr("127.0.0.1:43210".parse().unwrap())
                .to_request();
            assert_eq!(
                web_test::call_service(&listener, request).await.status(),
                StatusCode::BAD_REQUEST
            );
        });
    }

    /// Socket cleanup remains tracked when the worker that scheduled it exits.
    #[tokio::test]
    async fn should_wait_for_socket_cleanup_after_the_http_worker_exits() {
        let cleanup = std::sync::Arc::new(SocketCleanup::new(Handle::current()));
        let (release, released) = tokio::sync::oneshot::channel();
        let worker_cleanup = cleanup.clone();
        std::thread::spawn(move || {
            actix::System::new().block_on(async move {
                let lifetime = worker_cleanup.track();
                worker_cleanup.finish(Some(lifetime), async move {
                    released.await.unwrap();
                });
            });
        })
        .join()
        .unwrap();

        assert!(!cleanup.drain(Duration::ZERO).await);
        release.send(()).unwrap();
        assert!(cleanup.drain(Duration::from_secs(1)).await);
    }
}
