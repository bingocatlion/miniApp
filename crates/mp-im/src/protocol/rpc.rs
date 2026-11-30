//! Wire2 RPC dispatch shared by IM gateways.

#[cfg(all(feature = "postgres", feature = "websocket"))]
use crate::envelope::{
    activity::{record_connection_activity, ConnectionActivity},
    rpc::PgPool,
};
use async_trait::async_trait;
use im_protocol::protocol::{ApiMethodId, ApiRequest, ApiResponse};
use im_protocol::server::session_auth::AuthenticatedIdentity;
use im_protocol::server::stream_rpc::{stream_end_response, stream_item_response};
use im_protocol::server::{ConnectionContext, ConnectionRole, MessageServer, ServerStorage};
use im_protocol::wire2::control::MESSAGE_ENVELOPE_V2;
use im_protocol::wire2::{uk, Fields, SessionHandle, WireMessage};
use im_protocol::{ProtocolError, ProtocolResult};
use tokio::sync::{mpsc, RwLock};
use tracing::{debug, info, warn};

/// Observes the online registry after request admission and initial sync.
#[async_trait]
pub trait Wire2RpcObserver: Sync {
    /// Mirrors the role selected by the online registry.
    async fn role_selected(&self, _previous: Option<ConnectionRole>, _context: &ConnectionContext) {
    }

    /// Observes a successful getState reply after it has entered the writer queue.
    async fn sync_response_enqueued(&self, _context: &ConnectionContext) {}
}

impl Wire2RpcObserver for () {}

/// Dispatches sealed Wire2 requests against an IM message server and its handler registry.
pub struct Wire2RpcDispatcher<'a, S: ServerStorage> {
    server: &'a RwLock<MessageServer<S>>,
    connection_id: &'a str,
    outbound: &'a mpsc::UnboundedSender<Vec<u8>>,
    #[cfg(all(feature = "postgres", feature = "websocket"))]
    envelope_activity: Option<&'a PgPool>,
}

impl<'a, S: ServerStorage> Wire2RpcDispatcher<'a, S> {
    /// Uses the message server that owns this connection's online registry.
    pub fn new(
        server: &'a RwLock<MessageServer<S>>,
        connection_id: &'a str,
        outbound: &'a mpsc::UnboundedSender<Vec<u8>>,
    ) -> Self {
        Self {
            server,
            connection_id,
            outbound,
            #[cfg(all(feature = "postgres", feature = "websocket"))]
            envelope_activity: None,
        }
    }

    /// Enables shared v2 lifecycle writes for this dispatch path.
    #[cfg(all(feature = "postgres", feature = "websocket"))]
    pub(crate) fn with_envelope_activity(mut self, pool: Option<&'a PgPool>) -> Self {
        self.envelope_activity = pool;
        self
    }

    /// Mirrors role selection before recording the first main-connection activity.
    async fn observe_role_selection(
        &self,
        previous: Option<ConnectionRole>,
        context: &ConnectionContext,
        observer: &impl Wire2RpcObserver,
    ) {
        observer.role_selected(previous, context).await;
        #[cfg(all(feature = "postgres", feature = "websocket"))]
        if previous == Some(ConnectionRole::Pending) && context.role == ConnectionRole::Normal {
            if let Some(pool) = self.envelope_activity {
                record_connection_activity(pool, context, ConnectionActivity::SelectedMain).await;
            }
        }
    }

    /// Admits a request and queues its unary or server-stream response in nonce order.
    pub async fn dispatch(
        &self,
        message: WireMessage,
        session: &SessionHandle,
        identity: Option<&AuthenticatedIdentity>,
        runtime_ids: (i64, i64),
        observer: &impl Wire2RpcObserver,
    ) {
        let connection_id = self.connection_id;
        let Fields::Request {
            request_id: wire_request_id,
            method_id,
            ..
        } = message.fields
        else {
            debug!(
                "wire2 message ignored: connection_id={} kind={}",
                connection_id,
                message.kind().name()
            );
            return;
        };
        let api_request = match uk::decode_request(&message) {
            Ok((_, request)) => request,
            Err(error) => {
                let reply = im_protocol::wire2::session::request_error(
                    wire_request_id,
                    method_id,
                    error.reason,
                    0,
                );
                if let Err(e) = seal_and_enqueue(session, self.outbound, &reply, false).await {
                    warn!(
                        "wire2 ERROR not sent: connection_id={} {}",
                        connection_id, e
                    );
                }
                return;
            }
        };
        let (device_id, session_id) = runtime_ids;
        info!(
            "ws wire2 request: connection_id={} method_id={} device_id={} session_id={}",
            connection_id, api_request.method_id, device_id, session_id
        );
        let (streaming, previous_role) = {
            let server = self.server.read().await;
            // The wire2 link lock serializes RPC admissions on this connection.
            let previous_role = if session.has_capability(MESSAGE_ENVELOPE_V2) {
                server.online_registry().connection_role(connection_id)
            } else {
                None
            };
            (
                server
                    .rpc_server()
                    .has_stream_handler(api_request.method_id),
                previous_role,
            )
        };
        if streaming {
            self.serve_stream(
                wire_request_id,
                api_request,
                runtime_ids,
                session,
                observer,
                previous_role,
            )
            .await;
            return;
        }
        let logout_request_id = (api_request.method_id == ApiMethodId::ApiAuthLogout as i32
            || api_request.method_id == ApiMethodId::ApiUkAuthLogout as i32)
            .then_some(api_request.request_id);
        let response = {
            let server = self.server.read().await;
            server
                .dispatch_identified_request(
                    connection_id,
                    device_id,
                    session_id,
                    identity.filter(|identity| identity.platform_binding.is_some()),
                    api_request.clone(),
                )
                .await
        };
        let protocol_context = {
            let server = self.server.read().await;
            server
                .online_registry()
                .get_connection_context(connection_id)
        };
        if let Some(context) = &protocol_context {
            self.observe_role_selection(previous_role, context, observer)
                .await;
        }
        let reply = uk::response_message(wire_request_id, api_request.method_id, &response);
        if let Err(error) = seal_and_enqueue(
            session,
            self.outbound,
            &reply,
            uk::method_allows_compression(api_request.method_id),
        )
        .await
        {
            warn!(
                "wire2 RESPONSE not sent: connection_id={} {}",
                connection_id, error
            );
            return;
        }
        if let Some(context) = protocol_context
            .filter(|context| context.device_id == device_id && context.session_id == session_id)
        {
            context.record_enqueued_inbox_response(&api_request, &response);
            if response.success && api_request.method_id == ApiMethodId::ApiUpdatesGetstate as i32 {
                #[cfg(all(feature = "postgres", feature = "websocket"))]
                if let Some(pool) = self.envelope_activity {
                    record_connection_activity(
                        pool,
                        &context,
                        ConnectionActivity::SyncResponseEnqueued,
                    )
                    .await;
                }
                observer.sync_response_enqueued(&context).await;
            }
        }
        if logout_request_id
            .is_some_and(|request_id| is_successful_logout_api_response(&response, request_id))
        {
            // close after the response frames already queued (empty frame = sentinel)
            let _ = self.outbound.send(Vec::new());
        }
    }

    /// Starts a server stream while leaving the connection free to receive CANCEL and other requests.
    async fn serve_stream(
        &self,
        wire_request_id: u64,
        api_request: ApiRequest,
        (device_id, session_id): (i64, i64),
        session: &SessionHandle,
        observer: &impl Wire2RpcObserver,
        previous_role: Option<ConnectionRole>,
    ) {
        use futures_util::StreamExt;
        let (opened, context) = {
            let server = self.server.read().await;
            let opened = server.open_connection_stream(
                self.connection_id,
                device_id,
                session_id,
                None,
                &api_request,
            );
            let context = server
                .online_registry()
                .get_connection_context(self.connection_id);
            (opened, context)
        };
        if let Some(context) = &context {
            self.observe_role_selection(previous_role, context, observer)
                .await;
        }
        let (mut stream, app_id) = match opened {
            Ok(opened) => opened,
            Err(refused) => {
                let reply = uk::response_message(wire_request_id, api_request.method_id, &refused);
                if let Err(e) = seal_and_enqueue(session, self.outbound, &reply, false).await {
                    warn!(
                        "wire2 stream refusal not sent: connection_id={} {}",
                        self.connection_id, e
                    );
                }
                return;
            }
        };
        if let Err(error) = session.session.lock().begin_stream(wire_request_id) {
            warn!(
                "wire2 stream not started: connection_id={} {}",
                self.connection_id, error
            );
            return;
        }
        info!(
            "wire2 stream opened: connection_id={} method_id={}",
            self.connection_id, api_request.method_id
        );
        let session = session.clone();
        let tx = self.outbound.clone();
        let connection_id = self.connection_id.to_string();
        tokio::spawn(async move {
            let compress = uk::method_allows_compression(api_request.method_id);
            let mut failure = None;
            let mut items = 0usize;
            while let Some(item) = stream.next().await {
                match item {
                    Ok(data) => {
                        let response = stream_item_response(&api_request, app_id, data);
                        let reply =
                            uk::response_message(wire_request_id, api_request.method_id, &response);
                        if let Err(e) = seal_and_enqueue(&session, &tx, &reply, compress).await {
                            debug!(
                                "wire2 stream ended by transport: connection_id={} {}",
                                connection_id, e
                            );
                            return;
                        }
                        items += 1;
                    }
                    Err(e) => {
                        failure = Some((e.error_code(), e.to_string()));
                        break;
                    }
                }
            }
            let end = stream_end_response(&api_request, app_id, failure);
            let mut reply = uk::response_message(wire_request_id, api_request.method_id, &end);
            reply.end_stream = true;
            if let Err(e) = seal_and_enqueue(&session, &tx, &reply, false).await {
                debug!(
                    "wire2 END_STREAM not sent: connection_id={} {}",
                    connection_id, e
                );
            }
            debug!(
                "wire2 stream closed: connection_id={} items={}",
                connection_id, items
            );
        });
    }
}

/// Whether a logout request succeeded (the socket is closed after the response is written).
fn is_successful_logout_api_response(response: &ApiResponse, request_id: i64) -> bool {
    response.request_id == request_id && response.success
}

/// Seal one message with the connection session and enqueue its frames (under the session send lock so that
/// frame order on the socket equals nonce order).
async fn seal_and_enqueue(
    session: &SessionHandle,
    tx: &mpsc::UnboundedSender<Vec<u8>>,
    message: &WireMessage,
    allow_compression: bool,
) -> ProtocolResult<()> {
    let _order = session.send_lock.lock().await;
    for frame in session.seal_with(message, allow_compression)? {
        tx.send(frame).map_err(|_| {
            ProtocolError::InternalError("websocket outbound channel closed".to_string())
        })?;
    }
    Ok(())
}

#[cfg(all(test, feature = "websocket"))]
mod tests;
