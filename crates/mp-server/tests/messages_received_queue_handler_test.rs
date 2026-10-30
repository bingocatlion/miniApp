use std::sync::Arc;

use im_protocol::protocol::{
    ApiMethodId, MessagesReceivedQueueRequest, MessagesReceivedQueueResponse,
};
use im_protocol::rpc_context::RpcContext;
use mp_server::messaging::gateway::audit::GatewayAuditLogger;
use mp_server::messaging::gateway::method_registry::MethodRegistry;
use mp_server::messaging::gateway::rate_limiter::{RateLimitConfig, RateLimiter};
use mp_server::messaging::messages_received_queue_handler::register_messages_received_queue_handler;
use mp_server::messaging::messages_stub_handlers::register_messages_unsupported_handlers;
use mp_server::messaging::update_state::UpdateStateManager;
use mp_server::updates::manager::UpdatesManager;
use mp_server::updates::types::UpdatePartitionKey;
use prost::Message;

fn context(user_id: i64, device_id: i64) -> RpcContext {
    RpcContext::builder()
        .connection_id("test-conn".to_string())
        .session_id(1)
        .device_id(device_id)
        .user_id(Some(user_id))
        .app_id(Some(600))
        .request_id(1)
        .method_id(ApiMethodId::ApiMessagesReceivedqueue as i32)
        .build()
}

fn registry(updates_manager: Arc<UpdatesManager>) -> MethodRegistry {
    let mut registry = MethodRegistry::new(
        Arc::new(RateLimiter::new(RateLimitConfig::default())),
        Arc::new(GatewayAuditLogger::new()),
    );
    register_messages_received_queue_handler(&mut registry, updates_manager);
    register_messages_unsupported_handlers(&mut registry);
    registry
}

#[test]
fn messages_received_queue_confirms_qts_in_updates_manager() {
    let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
        UpdateStateManager::new(),
    )));
    let registry = registry(Arc::clone(&updates_manager));

    let raw = registry
        .handle_request(
            &context(42, 1001),
            ApiMethodId::ApiMessagesReceivedqueue as i32,
            &MessagesReceivedQueueRequest { max_qts: 15 }.encode_to_vec(),
        )
        .expect("received queue should succeed");
    let response = MessagesReceivedQueueResponse::decode(raw.as_slice()).unwrap();
    assert!(response.result.is_empty());

    assert_eq!(
        updates_manager.current_confirmed_qts_for_app_device(600, 42, 1001),
        15
    );
    assert_eq!(
        updates_manager.current_confirmed_qts_for_app_user(600, 42),
        0,
        "receivedQueue must confirm the device QTS partition, not the user partition"
    );
    let tasks = updates_manager.pending_cleanup_tasks(10);
    assert_eq!(tasks.len(), 1);
    assert_eq!(
        tasks[0].partition,
        UpdatePartitionKey::Device {
            app_id: 600,
            user_id: 42,
            device_id: 1001,
        }
    );
    assert!(tasks[0].parameters.contains("\"confirmed_qts\":15"));
}

#[test]
fn messages_received_queue_rejects_negative_qts() {
    let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
        UpdateStateManager::new(),
    )));
    let registry = registry(Arc::clone(&updates_manager));

    let result = registry.handle_request(
        &context(42, 1001),
        ApiMethodId::ApiMessagesReceivedqueue as i32,
        &MessagesReceivedQueueRequest { max_qts: -1 }.encode_to_vec(),
    );

    assert!(result.is_err());
    assert_eq!(
        updates_manager.current_confirmed_qts_for_app_device(600, 42, 1001),
        0
    );
    assert_eq!(
        updates_manager.current_confirmed_qts_for_app_user(600, 42),
        0
    );
    assert!(updates_manager.pending_cleanup_tasks(10).is_empty());
}
