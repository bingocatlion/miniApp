//! Server-stream RPC handlers (wire2-spec §6.3: one RESPONSE per item, the last one with END_STREAM).
//!
//! A [`StreamRpcHandler`] turns one `ApiRequest` into a stream of response payloads. The transport adapter calls
//! [`crate::server::RpcServer::open_stream`] (same invoke-metadata and authentication checks as unary handlers),
//! marks the wire request as streaming (`EstablishedSession::begin_stream`) and seals every item as a RESPONSE
//! carrying an `ApiResponse` (data), followed by a terminal RESPONSE with END_STREAM whose `ApiResponse` has no
//! result. A failing item ends the stream with an END_STREAM `ApiResponse` carrying the error.
//!
//! The catalog's only server-stream method today is `host.SubscribeInvocation` (`0x00400003`); model-call
//! streaming plugs in here once the catalog assigns its method (see wire-notes, P2-WIRE).

use crate::error::ProtocolResult;
use crate::protocol::{api_response, ApiError, ApiRequest, ApiResponse};
use crate::rpc_context::RpcContext;
use futures::Stream;
use std::pin::Pin;

/// Stream of encoded response payloads.
pub type RpcItemStream = Pin<Box<dyn Stream<Item = ProtocolResult<Vec<u8>>> + Send>>;

/// Handler of one server-stream method.
pub trait StreamRpcHandler: Send + Sync {
    /// Method id (Uk `ApiMethodId` number or agentbase-native id as i32).
    fn method_id(&self) -> i32;

    /// Open the stream for `params`; errors before the first item become a unary error response.
    fn open(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<RpcItemStream>;
}

/// `ApiResponse` carrying one stream item.
pub fn stream_item_response(request: &ApiRequest, app_id: i64, data: Vec<u8>) -> ApiResponse {
    ApiResponse {
        request_id: request.request_id,
        method: request.method.clone(),
        response_time: now_secs(),
        success: true,
        app_id,
        result: Some(api_response::Result::Data(data)),
    }
}

/// Terminal `ApiResponse` of a stream (sent with END_STREAM): no result on success, the error otherwise.
pub fn stream_end_response(
    request: &ApiRequest,
    app_id: i64,
    error: Option<(i32, String)>,
) -> ApiResponse {
    ApiResponse {
        request_id: request.request_id,
        method: request.method.clone(),
        response_time: now_secs(),
        success: error.is_none(),
        app_id,
        result: error.map(|(code, message)| {
            api_response::Result::Error(ApiError {
                code,
                message,
                details: String::new(),
            })
        }),
    }
}

/// Error `ApiResponse` used when a stream cannot be opened.
pub fn stream_refused_response(
    request: &ApiRequest,
    app_id: i64,
    code: i32,
    message: String,
) -> ApiResponse {
    stream_end_response(request, app_id, Some((code, message)))
}

fn now_secs() -> i64 {
    crate::time::SystemTime::now()
        .duration_since(crate::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::rpc::RpcServer;
    use futures::StreamExt;

    /// TEST-ONLY model-call style stream: echoes each params byte as one chunk.
    struct ChunkEcho;

    impl StreamRpcHandler for ChunkEcho {
        fn method_id(&self) -> i32 {
            0x0040_0003
        }
        fn open(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<RpcItemStream> {
            if params.is_empty() {
                return Err(crate::error::ProtocolError::RpcError {
                    code: 400,
                    message: "EMPTY_PROMPT".into(),
                });
            }
            let chunks: Vec<ProtocolResult<Vec<u8>>> =
                params.iter().map(|b| Ok(vec![*b])).collect();
            Ok(Box::pin(futures::stream::iter(chunks)))
        }
    }

    fn request(params: Vec<u8>) -> ApiRequest {
        ApiRequest {
            request_id: 5,
            method: "host.SubscribeInvocation".into(),
            method_id: 0x0040_0003,
            params,
            ..Default::default()
        }
    }

    fn authenticated() -> RpcContext {
        RpcContext::builder()
            .connection_id("c".into())
            .session_id(1)
            .request_id(5)
            .method_id(0x0040_0003)
            .user_id(Some(9))
            .device_id(3)
            .app_id(Some(1))
            .build()
    }

    #[tokio::test]
    async fn registered_stream_handler_yields_items_in_order() {
        let mut server = RpcServer::new();
        server.register_stream_handler(std::sync::Arc::new(ChunkEcho));
        assert!(server.has_stream_handler(0x0040_0003));
        assert!(
            !server.has_handler(0x0040_0003),
            "stream handlers are not unary handlers"
        );
        let stream = server
            .open_stream(&request(vec![1, 2, 3]), &authenticated())
            .ok()
            .expect("opens");
        let items: Vec<Vec<u8>> = stream.map(|r| r.unwrap()).collect().await;
        assert_eq!(items, vec![vec![1], vec![2], vec![3]]);
    }

    #[tokio::test]
    async fn open_stream_applies_authentication_and_handler_errors() {
        let mut server = RpcServer::new();
        server.register_stream_handler(std::sync::Arc::new(ChunkEcho));
        let anonymous = RpcContext::builder()
            .connection_id("c".into())
            .session_id(1)
            .request_id(5)
            .method_id(0x0040_0003)
            .device_id(3)
            .build();
        let denied = server
            .open_stream(&request(vec![1]), &anonymous)
            .err()
            .expect("needs auth");
        assert!(
            matches!(denied.result, Some(api_response::Result::Error(ref e)) if e.code == 401),
            "{denied:?}"
        );
        let failed = server
            .open_stream(&request(vec![]), &authenticated())
            .err()
            .expect("handler error");
        assert!(
            matches!(failed.result, Some(api_response::Result::Error(ref e)) if e.code == 400 && e.message.contains("EMPTY_PROMPT"))
        );
        let mut unknown = request(vec![1]);
        unknown.method_id = 0x0040_0004;
        let missing = server
            .open_stream(&unknown, &authenticated())
            .err()
            .expect("unknown method");
        assert!(
            matches!(missing.result, Some(api_response::Result::Error(ref e)) if e.code == 404),
            "{missing:?}"
        );
    }

    #[test]
    fn item_and_end_responses_carry_the_request_identity() {
        let req = request(vec![]);
        let item = stream_item_response(&req, 1, vec![7]);
        assert_eq!((item.request_id, item.success, item.app_id), (5, true, 1));
        assert_eq!(item.result, Some(api_response::Result::Data(vec![7])));
        let end = stream_end_response(&req, 1, None);
        assert!(
            end.success && end.result.is_none(),
            "a clean END_STREAM is a pure terminator"
        );
        let failed = stream_end_response(&req, 1, Some((503, "UPSTREAM".into())));
        assert!(!failed.success);
        assert!(matches!(failed.result, Some(api_response::Result::Error(ref e)) if e.code == 503));
        assert_eq!(failed.method, "host.SubscribeInvocation");
    }
}
