use std::sync::Arc;

use im_protocol::protocol::{
    ApiMethodId, P2pDevicePeer, P2pEndpointInfo, P2pPeerGetEndpointRequest,
    P2pPeerGetEndpointResponse, P2pPeerListRequest, P2pPeerListResponse, P2pPeerRegisterRequest,
    P2pPeerRegisterResponse, P2pPeerUnregisterRequest, P2pPeerUnregisterResponse,
};
use im_protocol::rpc_context::RpcContext;
use mp_server::messaging::gateway::audit::GatewayAuditLogger;
use mp_server::messaging::gateway::method_registry::MethodRegistry;
use mp_server::messaging::gateway::rate_limiter::{RateLimitConfig, RateLimiter};
use mp_server::messaging::p2p_peer_handlers::register_p2p_peer_handlers;
use mp_server::p2p::peer::{MemoryP2pPeerStore, P2pPeerService};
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
    register_p2p_peer_handlers(
        &mut registry,
        Arc::new(P2pPeerService::new(MemoryP2pPeerStore::default())),
    );
    registry
}

fn peer(account_id: i64, device_id: i64, endpoint_id: &str) -> P2pDevicePeer {
    P2pDevicePeer {
        app_id: 600,
        account_id,
        device_id,
        endpoint: Some(P2pEndpointInfo {
            endpoint_id: endpoint_id.to_string(),
            endpoint_ticket: format!("ticket-{endpoint_id}"),
            relay_url: "https://relay.example".to_string(),
            direct_addrs: vec!["127.0.0.1:12345".to_string()],
            updated_at: 10_000,
            web_relay_only: false,
        }),
        device_name: format!("device-{device_id}"),
        platform: "ios".to_string(),
    }
}

#[test]
fn p2p_peer_rpc_register_list_get_and_unregister_are_auth_scoped() {
    let registry = registry();
    let register_method = ApiMethodId::ApiP2pPeerregister as i32;
    let list_method = ApiMethodId::ApiP2pPeerlist as i32;
    let get_method = ApiMethodId::ApiP2pPeergetendpoint as i32;
    let unregister_method = ApiMethodId::ApiP2pPeerunregister as i32;

    let register_raw = registry
        .handle_request(
            &context(20, 2001, register_method),
            register_method,
            &P2pPeerRegisterRequest {
                peer: Some(peer(20, 2001, "endpoint-a")),
                ttl_seconds: 60,
                ..Default::default()
            }
            .encode_to_vec(),
        )
        .expect("register should succeed");
    let register_response = P2pPeerRegisterResponse::decode(register_raw.as_slice()).unwrap();
    assert!(register_response.success);
    assert_eq!(
        register_response.endpoint.unwrap().endpoint_id,
        "endpoint-a"
    );

    let list_raw = registry
        .handle_request(
            &context(20, 2001, list_method),
            list_method,
            &P2pPeerListRequest {
                app_id: 600,
                account_id: 20,
                online_only: true,
            }
            .encode_to_vec(),
        )
        .expect("list should succeed");
    let list_response = P2pPeerListResponse::decode(list_raw.as_slice()).unwrap();
    assert_eq!(list_response.peers.len(), 1);
    assert_eq!(list_response.peers[0].device_id, 2001);

    let get_raw = registry
        .handle_request(
            &context(20, 2001, get_method),
            get_method,
            &P2pPeerGetEndpointRequest {
                app_id: 600,
                account_id: 20,
                device_id: 2001,
            }
            .encode_to_vec(),
        )
        .expect("get endpoint should succeed");
    let get_response = P2pPeerGetEndpointResponse::decode(get_raw.as_slice()).unwrap();
    assert!(get_response.online);
    assert_eq!(get_response.endpoint.unwrap().endpoint_id, "endpoint-a");

    let unauthorized_get = registry.handle_request(
        &context(21, 2001, get_method),
        get_method,
        &P2pPeerGetEndpointRequest {
            app_id: 600,
            account_id: 20,
            device_id: 2001,
        }
        .encode_to_vec(),
    );
    assert!(unauthorized_get.is_err());

    let stale_unregister_raw = registry
        .handle_request(
            &context(20, 2001, unregister_method),
            unregister_method,
            &P2pPeerUnregisterRequest {
                app_id: 600,
                account_id: 20,
                device_id: 2001,
                endpoint_id: "stale-endpoint".to_string(),
            }
            .encode_to_vec(),
        )
        .expect("stale unregister should be idempotent");
    let stale_unregister =
        P2pPeerUnregisterResponse::decode(stale_unregister_raw.as_slice()).unwrap();
    assert!(!stale_unregister.success);

    let unregister_raw = registry
        .handle_request(
            &context(20, 2001, unregister_method),
            unregister_method,
            &P2pPeerUnregisterRequest {
                app_id: 600,
                account_id: 20,
                device_id: 2001,
                endpoint_id: "endpoint-a".to_string(),
            }
            .encode_to_vec(),
        )
        .expect("unregister should succeed");
    let unregister_response = P2pPeerUnregisterResponse::decode(unregister_raw.as_slice()).unwrap();
    assert!(unregister_response.success);
}
