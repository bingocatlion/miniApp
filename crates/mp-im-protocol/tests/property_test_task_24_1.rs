//! Property Test for Task 24.1: Message Encryption Round-Trip (Server Side, wire2)
//!
//! **Feature: message-client-server, Property 3: Message Encryption Round-Trip**
//! **Validates: Requirements 3.4**
//!
//! For any ApiRequest sealed by a client wire2 session, the server session opens exactly that request, the
//! server dispatches it, and the sealed RESPONSE opens at the client to the handler's result. The plaintext
//! never appears in the records. Replaces the retired AES-IGE round trip through `handle_rpc_request`.

#[cfg(feature = "server")]
mod support;

#[cfg(feature = "server")]
mod tests {
    use super::support;
    use mp_im_protocol::error::ProtocolResult;
    use mp_im_protocol::protocol::ApiRequest;
    use mp_im_protocol::rpc_context::RpcContext;
    use mp_im_protocol::server::rpc::RpcHandler;
    use mp_im_protocol::server::{
        DeviceContext, InMemoryServerStorage, MessageServer, ServerConfig, WIRE2_SESSION_ID,
    };
    use mp_im_protocol::wire2::{uk, Fields};
    use proptest::prelude::*;
    use std::sync::Arc;
    use std::time::Duration;

    struct NoopSink;
    impl mp_im_protocol::server::SecureSink for NoopSink {}
    #[async_trait::async_trait]
    impl mp_im_protocol::transport::connection::Connection for NoopSink {
        async fn send(&mut self, _data: &[u8]) -> ProtocolResult<()> {
            Ok(())
        }
        async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
            Ok(vec![])
        }
        async fn close(&mut self) -> ProtocolResult<()> {
            Ok(())
        }
        fn is_connected(&self) -> bool {
            true
        }
        fn connection_id(&self) -> String {
            "conn-24-1".to_string()
        }
        fn remote_addr(&self) -> Option<String> {
            None
        }
    }

    const METHOD: i32 = 0x0a0b_0c0d;

    struct EchoHandler;
    impl RpcHandler for EchoHandler {
        fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
            Ok(params.to_vec())
        }
        fn method_id(&self) -> i32 {
            METHOD
        }
        fn timeout(&self) -> Duration {
            Duration::from_secs(10)
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn prop_message_encryption_round_trip_server(
            request_id in 1i64..1_000_000i64,
            params in prop::collection::vec(any::<u8>(), 16..200),
            device_key in prop::array::uniform32(any::<u8>()),
        ) {
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                let (client, server_session, device_id) = support::session_pair(device_key);
                let mut server = MessageServer::new(Arc::new(InMemoryServerStorage::new()), ServerConfig::default());
                server.rpc_server_mut().register_handler(Box::new(EchoHandler));
                server.online_registry().register_device(DeviceContext::new(device_id, NoopSink));
                server.online_registry().update_user_id(device_id, 7).unwrap();

                let request = ApiRequest { request_id, method: "echo".into(), method_id: METHOD, params: params.clone(), timeout: 10, ..Default::default() };
                let wire_id = client.session.lock().next_request_id();
                let frames = client.seal(&uk::request_message(wire_id, &request, 10_000)).unwrap();
                prop_assert!(!frames.concat().windows(params.len()).any(|w| w == params.as_slice()), "request plaintext must not appear on the wire");

                let mut opened = Vec::new();
                for f in &frames { opened.extend(server_session.open(f).unwrap().messages); }
                prop_assert_eq!(opened.len(), 1);
                let (got_wire_id, got) = uk::decode_request(&opened[0]).unwrap();
                prop_assert_eq!(got_wire_id, wire_id);
                prop_assert_eq!(&got, &request);

                let response = server.dispatch_api_request(got, device_id, WIRE2_SESSION_ID, "conn-24-1".into()).await.unwrap();
                let back = server_session.seal(&uk::response_message(wire_id, METHOD, &response)).unwrap();
                let mut answers = Vec::new();
                for f in &back { answers.extend(client.open(f).unwrap().messages); }
                let is_response = matches!(answers[0].fields, Fields::Response { request_id, .. } if request_id == wire_id);
                prop_assert!(is_response);
                let decoded = uk::decode_response(&answers[0]).unwrap();
                prop_assert_eq!(decoded.request_id, request_id);
                prop_assert!(decoded.success);
                prop_assert_eq!(decoded.result, Some(mp_im_protocol::protocol::api_response::Result::Data(params)));
                Ok(())
            })?;
        }
    }
}
