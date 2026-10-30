use std::sync::Arc;

use im_protocol::protocol::{
    ApiMethodId, P2pMailboxAckDeleteRequest, P2pMailboxAckDeleteResponse,
    P2pMailboxItem as ProtoP2pMailboxItem, P2pMailboxPullRequest, P2pMailboxPullResponse,
    P2pMailboxPutBatchRequest, P2pMailboxPutBatchResponse,
};
use im_protocol::rpc_context::RpcContext;
use mp_server::messaging::gateway::audit::GatewayAuditLogger;
use mp_server::messaging::gateway::method_registry::MethodRegistry;
use mp_server::messaging::gateway::rate_limiter::{RateLimitConfig, RateLimiter};
use mp_server::messaging::p2p_mailbox_handlers::register_p2p_mailbox_handlers;
use mp_server::p2p::mailbox::{MemoryP2pMailboxStore, P2pMailboxService};
use prost::Message;

fn context(account_id: i64, device_id: i64, method_id: i32) -> RpcContext {
    RpcContext::builder()
        .connection_id("test-conn".to_string())
        .session_id(1)
        .device_id(device_id)
        .user_id(Some(account_id))
        .app_id(Some(600))
        .request_id(1)
        .method_id(method_id)
        .build()
}

fn registry() -> MethodRegistry {
    let mut registry = MethodRegistry::new(
        Arc::new(RateLimiter::new(RateLimitConfig::default())),
        Arc::new(GatewayAuditLogger::new()),
    );
    register_p2p_mailbox_handlers(
        &mut registry,
        Arc::new(P2pMailboxService::new(MemoryP2pMailboxStore::default())),
    );
    registry
}

fn mailbox_item(item_id: &str, target_device_id: i64) -> ProtoP2pMailboxItem {
    let now = chrono::Utc::now().timestamp_millis();
    ProtoP2pMailboxItem {
        item_id: item_id.to_string(),
        app_id: 600,
        sender_account_id: 10,
        sender_device_id: 1001,
        target_account_id: 20,
        target_device_id,
        payload_type: 1,
        encrypted_payload: b"ciphertext".to_vec(),
        encrypted_file_refs: vec![],
        created_at: now,
        expires_at: now + 60_000,
        size_bytes: 10,
        route: 3,
        delivery_state: 0,
        trace_id: format!("trace-{item_id}"),
    }
}

#[test]
fn p2p_mailbox_rpc_put_pull_and_ack_are_scoped_to_authenticated_device() {
    let registry = registry();
    let put = P2pMailboxPutBatchRequest {
        items: vec![mailbox_item("a", 2001), mailbox_item("b", 2002)],
    };
    let put_raw = registry
        .handle_request(
            &context(20, 2001, ApiMethodId::ApiP2pMailboxputbatch as i32),
            ApiMethodId::ApiP2pMailboxputbatch as i32,
            &put.encode_to_vec(),
        )
        .expect("put should succeed");
    let put_response = P2pMailboxPutBatchResponse::decode(put_raw.as_slice()).unwrap();
    assert!(put_response.success);
    assert_eq!(put_response.accepted_item_ids, vec!["a", "b"]);

    let pull_raw = registry
        .handle_request(
            &context(20, 2001, ApiMethodId::ApiP2pMailboxpull as i32),
            ApiMethodId::ApiP2pMailboxpull as i32,
            &P2pMailboxPullRequest {
                app_id: 600,
                account_id: 20,
                device_id: 2001,
                cursor: String::new(),
                limit: 100,
            }
            .encode_to_vec(),
        )
        .expect("pull should succeed");
    let pull_response = P2pMailboxPullResponse::decode(pull_raw.as_slice()).unwrap();
    assert_eq!(
        pull_response
            .items
            .iter()
            .map(|item| item.item_id.as_str())
            .collect::<Vec<_>>(),
        vec!["a"]
    );

    let unauthorized_pull = registry.handle_request(
        &context(20, 2002, ApiMethodId::ApiP2pMailboxpull as i32),
        ApiMethodId::ApiP2pMailboxpull as i32,
        &P2pMailboxPullRequest {
            app_id: 600,
            account_id: 20,
            device_id: 2001,
            cursor: String::new(),
            limit: 100,
        }
        .encode_to_vec(),
    );
    assert!(unauthorized_pull.is_err());

    let ack_raw = registry
        .handle_request(
            &context(20, 2001, ApiMethodId::ApiP2pMailboxackdelete as i32),
            ApiMethodId::ApiP2pMailboxackdelete as i32,
            &P2pMailboxAckDeleteRequest {
                app_id: 600,
                account_id: 20,
                device_id: 2001,
                item_ids: vec!["a".to_string(), "missing".to_string()],
            }
            .encode_to_vec(),
        )
        .expect("ack should succeed");
    let ack_response = P2pMailboxAckDeleteResponse::decode(ack_raw.as_slice()).unwrap();
    assert_eq!(ack_response.deleted_item_ids, vec!["a"]);
    assert_eq!(ack_response.missing_item_ids, vec!["missing"]);

    let second_ack_raw = registry
        .handle_request(
            &context(20, 2001, ApiMethodId::ApiP2pMailboxackdelete as i32),
            ApiMethodId::ApiP2pMailboxackdelete as i32,
            &P2pMailboxAckDeleteRequest {
                app_id: 600,
                account_id: 20,
                device_id: 2001,
                item_ids: vec!["a".to_string()],
            }
            .encode_to_vec(),
        )
        .expect("second ack should stay idempotent");
    let second_ack = P2pMailboxAckDeleteResponse::decode(second_ack_raw.as_slice()).unwrap();
    assert!(second_ack.deleted_item_ids.is_empty());
    assert_eq!(second_ack.missing_item_ids, vec!["a"]);
}
