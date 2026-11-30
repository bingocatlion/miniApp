use super::*;
use im_protocol::protocol::InitConnectionResponse;
use std::sync::atomic::{AtomicBool, Ordering};

const INNER_METHOD: i32 = ApiMethodId::ApiMessagesGetdhconfig as i32;

struct Dispatcher(Arc<AtomicBool>);

impl NestedQueryDispatcher for Dispatcher {
    fn supports_async_dispatch(&self, method_id: i32) -> bool {
        method_id == INNER_METHOD
    }

    fn dispatch<'a>(
        &'a self,
        context: &'a RpcContext,
        method_id: i32,
        params: &'a [u8],
        _cancellation: RpcCancellationToken,
    ) -> RpcHandlerFuture<'a> {
        Box::pin(async move {
            assert_eq!(method_id, INNER_METHOD);
            assert_eq!(context.app_id(), Some(17));
            assert_eq!(context.user_id(), Some(25));
            assert_eq!(context.device_id(), 32);
            assert_eq!(context.request_id(), 41);
            self.0.store(true, Ordering::SeqCst);
            Ok(params.to_vec())
        })
    }
}

struct ProfileWriter {
    dispatched: Arc<AtomicBool>,
    written: AtomicBool,
}

#[async_trait::async_trait]
impl InitConnectionProfileWriter for ProfileWriter {
    async fn write(
        &self,
        context: &RpcContext,
        request: &InitConnectionRequest,
        cancellation: RpcCancellationToken,
    ) -> ProtocolResult<()> {
        assert!(self.dispatched.load(Ordering::SeqCst));
        assert_eq!(context.app_id(), Some(17));
        assert_eq!(context.device_id(), 32);
        assert_eq!(request.device_model, "portable-device");
        assert!(!cancellation.is_cancelled());
        self.written.store(true, Ordering::SeqCst);
        Ok(())
    }
}

/// A non-platform host can use the complete typed handler with its own adapters.
#[tokio::test]
async fn shared_handler_dispatches_then_writes_profile_with_original_context() {
    let dispatched = Arc::new(AtomicBool::new(false));
    let dispatcher = Arc::new(Dispatcher(Arc::clone(&dispatched)));
    let writer = Arc::new(ProfileWriter {
        dispatched,
        written: AtomicBool::new(false),
    });
    let (handler, binding) = InitConnectionHandler::new_deferred(
        writer.clone(),
        production_nested_method_policies(),
        NESTED_QUERY_DEADLINE,
    );
    InitConnectionHandler::bind_registry(&binding, &dispatcher);
    let context = RpcContext::builder()
        .connection_id("test-init".to_string())
        .session_id(1)
        .tenant_id(Some(Uuid::from_u128(1).to_string()))
        .auth_session_id(Some("test-session".to_string()))
        .app_id(Some(17))
        .user_id(Some(25))
        .device_id(32)
        .request_id(41)
        .method_id(ApiMethodId::ApiInitconnection as i32)
        .build();
    let request = InitConnectionRequest {
        device_model: "portable-device".to_string(),
        query: ApiRequest {
            request_id: 99,
            method_id: INNER_METHOD,
            method: "messages.getDhConfig".to_string(),
            app_id: 999,
            params: vec![1, 2, 3],
            ..Default::default()
        }
        .encode_to_vec(),
        ..Default::default()
    };
    let response = handler
        .handle_async(
            &context,
            &request.encode_to_vec(),
            RpcCancellationToken::default(),
        )
        .await
        .expect("host-neutral initConnection response");

    assert!(handler.supports_async_dispatch());
    assert!(writer.written.load(Ordering::SeqCst));
    assert_eq!(
        InitConnectionResponse::decode(response.as_slice())
            .unwrap()
            .result,
        [1, 2, 3]
    );
}
