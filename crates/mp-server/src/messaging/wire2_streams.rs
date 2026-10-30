//! wire2 server-stream handlers of the backend (wire2-spec §6.3, §8: one RESPONSE per item, END_STREAM last).
//!
//! The catalog's only server-stream method is `host.SubscribeInvocation` (`0x00400003`). Host connectors are not
//! wired to this edge yet, so its handler is a placeholder that ends the stream immediately (END_STREAM, no
//! items) — clients see a well-formed, empty subscription instead of `METHOD_NOT_SUPPORTED`. Model-call streaming
//! registers here through the same `StreamRpcHandler` contract once the catalog assigns its method id.

use im_protocol::error::ProtocolResult;
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::{RpcItemStream, RpcServer, StreamRpcHandler};
use std::sync::Arc;

/// `host.SubscribeInvocation` (methods.json, agentbase-native, `streaming: server-stream`).
pub const HOST_SUBSCRIBE_INVOCATION_METHOD_ID: i32 = 0x0040_0003;

/// Placeholder for `host.SubscribeInvocation`: no connector invocations are routed to this edge yet.
pub struct HostSubscribeInvocationPlaceholder;

impl StreamRpcHandler for HostSubscribeInvocationPlaceholder {
    fn method_id(&self) -> i32 {
        HOST_SUBSCRIBE_INVOCATION_METHOD_ID
    }

    fn open(&self, context: &RpcContext, _params: &[u8]) -> ProtocolResult<RpcItemStream> {
        tracing::info!(
            device_id = context.device_id(),
            "host.SubscribeInvocation opened; no host connector is wired to this edge (empty stream)"
        );
        Ok(Box::pin(futures_util::stream::empty()))
    }
}

/// Register every backend stream handler.
pub fn register_stream_handlers(rpc_server: &mut RpcServer) {
    rpc_server.register_stream_handler(Arc::new(HostSubscribeInvocationPlaceholder));
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    #[tokio::test]
    async fn placeholder_stream_is_registered_and_ends_without_items() {
        let mut rpc = RpcServer::new();
        register_stream_handlers(&mut rpc);
        assert!(rpc.has_stream_handler(HOST_SUBSCRIBE_INVOCATION_METHOD_ID));
        let ctx = RpcContext::builder()
            .connection_id("c".into())
            .session_id(1)
            .request_id(5)
            .method_id(0x0040_0003)
            .device_id(1)
            .user_id(Some(2))
            .app_id(Some(1))
            .build();
        let stream = HostSubscribeInvocationPlaceholder.open(&ctx, &[]).unwrap();
        assert_eq!(stream.collect::<Vec<_>>().await.len(), 0);
    }
}
