use std::sync::Arc;

use im_protocol::protocol::{
    ApiMethodId, P2pMailboxAckDeleteRequest, P2pMailboxAckDeleteResponse,
    P2pMailboxClearExpiredRequest, P2pMailboxClearExpiredResponse,
    P2pMailboxItem as ProtoP2pMailboxItem, P2pMailboxPullRequest, P2pMailboxPullResponse,
    P2pMailboxPutBatchRequest, P2pMailboxPutBatchResponse, P2pPayloadTypeValue,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::{wire2::control::error_code, ProtocolError};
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

/// Creates the tenant and app metadata supplied by the platform gateway.
fn platform_context(account_id: i64, device_id: i64, method_id: i32) -> RpcContext {
    RpcContext::builder()
        .connection_id("platform-mailbox-fixture".into())
        .tenant_id(Some("00000000-0000-4000-8000-000000000001".into()))
        .app_id(Some(600))
        .user_id(Some(account_id))
        .device_id(device_id)
        .session_id(1)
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

/// Only the call lifecycle may put a server-generated terminal notice into the mailbox.
#[test]
fn p2p_mailbox_refuses_client_supplied_terminal_state() {
    let registry = registry();
    let method = ApiMethodId::ApiP2pMailboxputbatch as i32;
    let request = P2pMailboxPutBatchRequest {
        items: vec![ProtoP2pMailboxItem {
            payload_type: P2pPayloadTypeValue::P2pPayloadCallState as i32,
            ..mailbox_item("fake-terminal", 2001)
        }],
    }
    .encode_to_vec();
    for context in [
        context(10, 1001, method),
        platform_context(10, 1001, method),
    ] {
        assert!(matches!(
            registry.handle_request(&context, method, &request),
            Err(ProtocolError::RpcError {
                code: error_code::PERMISSION_DENIED,
                ..
            })
        ));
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
                include_call_state: false,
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
            include_call_state: false,
        }
        .encode_to_vec(),
    );
    assert!(matches!(
        unauthorized_pull,
        Err(ProtocolError::RpcError {
            code: error_code::PERMISSION_DENIED,
            ..
        })
    ));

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

/// Enforces the platform app and makes the sender match the authenticated device.
#[test]
fn p2p_mailbox_platform_rpc_rejects_foreign_app_and_sender() {
    let registry = registry();
    let put = ApiMethodId::ApiP2pMailboxputbatch as i32;
    let pull = ApiMethodId::ApiP2pMailboxpull as i32;
    let mut item = mailbox_item("platform-item", 2001);
    item.app_id = 601;
    let encode = |item| P2pMailboxPutBatchRequest { items: vec![item] }.encode_to_vec();
    let assert_denied = |outcome| {
        assert!(matches!(
            outcome,
            Err(ProtocolError::RpcError {
                code: error_code::PERMISSION_DENIED,
                ..
            })
        ));
    };
    assert_denied(registry.handle_request(
        &platform_context(10, 1001, put),
        put,
        &encode(item.clone()),
    ));
    item.app_id = 600;
    assert_denied(registry.handle_request(
        &platform_context(10, 1002, put),
        put,
        &encode(item.clone()),
    ));
    item.app_id = 0;
    item.size_bytes = 0;
    let response = registry
        .handle_request(&platform_context(10, 1001, put), put, &encode(item))
        .unwrap();
    assert!(
        P2pMailboxPutBatchResponse::decode(response.as_slice())
            .unwrap()
            .success
    );
    let query = |app_id| {
        P2pMailboxPullRequest {
            app_id,
            account_id: 20,
            device_id: 2001,
            cursor: String::new(),
            limit: 10,
            include_call_state: false,
        }
        .encode_to_vec()
    };
    assert_denied(registry.handle_request(&platform_context(20, 2001, pull), pull, &query(601)));
    let response = registry
        .handle_request(&platform_context(20, 2001, pull), pull, &query(0))
        .unwrap();
    let items = P2pMailboxPullResponse::decode(response.as_slice())
        .unwrap()
        .items;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].app_id, 600);
    assert_eq!(
        items[0].size_bytes as usize,
        items[0].encrypted_payload.len()
    );
}

/// A platform client cannot erase a live entry by advancing the cleanup cutoff.
#[test]
fn p2p_mailbox_platform_cleanup_preserves_live_items() {
    let registry = registry();
    let put = ApiMethodId::ApiP2pMailboxputbatch as i32;
    let clear = ApiMethodId::ApiP2pMailboxclearexpired as i32;
    let live = mailbox_item("live", 2001);
    let mut expired = mailbox_item("expired", 2001);
    expired.created_at -= 120_000;
    expired.expires_at -= 120_000;
    let cutoff = live.expires_at + 1;
    registry
        .handle_request(
            &platform_context(10, 1001, put),
            put,
            &P2pMailboxPutBatchRequest {
                items: vec![live, expired],
            }
            .encode_to_vec(),
        )
        .expect("seed live and expired items");
    let response = registry
        .handle_request(
            &platform_context(10, 1001, clear),
            clear,
            &P2pMailboxClearExpiredRequest {
                app_id: 600,
                before_time: cutoff,
                limit: 100,
            }
            .encode_to_vec(),
        )
        .expect("run app-scoped cleanup");
    let response = P2pMailboxClearExpiredResponse::decode(response.as_slice()).unwrap();
    assert_eq!(response.deleted_count, 1);
}

/// Checks the pull limits and the at-least-once boundary through the mailbox RPC.
#[test]
fn p2p_mailbox_rpc_applies_limits_and_redelivers_unacknowledged_items() {
    let registry = registry();
    let put = ApiMethodId::ApiP2pMailboxputbatch as i32;
    let pull = ApiMethodId::ApiP2pMailboxpull as i32;
    let ack = ApiMethodId::ApiP2pMailboxackdelete as i32;
    let items = (0..501)
        .map(|number| mailbox_item(&format!("{number:03}"), 2001))
        .collect();
    registry
        .handle_request(
            &platform_context(10, 1001, put),
            put,
            &P2pMailboxPutBatchRequest { items }.encode_to_vec(),
        )
        .unwrap();
    let fetch = |limit| {
        let response = registry
            .handle_request(
                &platform_context(20, 2001, pull),
                pull,
                &P2pMailboxPullRequest {
                    app_id: 600,
                    account_id: 20,
                    device_id: 2001,
                    cursor: String::new(),
                    limit,
                    include_call_state: false,
                }
                .encode_to_vec(),
            )
            .unwrap();
        P2pMailboxPullResponse::decode(response.as_slice())
            .unwrap()
            .items
    };
    assert_eq!(fetch(0).len(), 100);
    let first = fetch(1000);
    assert_eq!(first.len(), 500);
    let item_ids = first[..2]
        .iter()
        .map(|item| item.item_id.clone())
        .collect::<Vec<_>>();
    let response = registry
        .handle_request(
            &platform_context(20, 2001, ack),
            ack,
            &P2pMailboxAckDeleteRequest {
                app_id: 600,
                account_id: 20,
                device_id: 2001,
                item_ids: item_ids.clone(),
            }
            .encode_to_vec(),
        )
        .unwrap();
    let acked = P2pMailboxAckDeleteResponse::decode(response.as_slice()).unwrap();
    assert_eq!(acked.deleted_item_ids, item_ids);
    let next = fetch(1000);
    assert_eq!(next.len(), 499);
    assert!(next.iter().all(|item| !item_ids.contains(&item.item_id)));
    assert!(next.iter().any(|item| item.item_id == first[2].item_id));
}
