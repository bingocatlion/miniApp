use std::sync::Arc;

use async_trait::async_trait;
use im_protocol::protocol::{
    ApiMethodId, P2pDevicePeer, P2pEndpointInfo, P2pPeerGetEndpointRequest,
    P2pPeerGetEndpointResponse, P2pPeerListRequest, P2pPeerListResponse, P2pPeerRegisterRequest,
    P2pPeerRegisterResponse, P2pPeerUnregisterRequest, P2pPeerUnregisterResponse,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::{wire2::control::error_code, ProtocolError, ProtocolResult};
use mp_server::messaging::gateway::audit::GatewayAuditLogger;
use mp_server::messaging::gateway::method_registry::MethodRegistry;
use mp_server::messaging::gateway::rate_limiter::{RateLimitConfig, RateLimiter};
use mp_server::messaging::p2p_peer_handlers::register_p2p_peer_handlers;
use mp_server::p2p::peer::{MemoryP2pPeerStore, P2pPeerRecord, P2pPeerService};
use mp_server::p2p::peer_certificate::PeerRegistrationAuthority;
use prost::Message;

struct FixtureAuthority;

#[async_trait]
impl PeerRegistrationAuthority for FixtureAuthority {
    /// Supplies authorization for the isolated memory store's successful registration case.
    async fn authorize(
        &self,
        _context: &RpcContext,
        _peer: &P2pPeerRecord,
        _certificate: &str,
        _signature: &[u8; 64],
    ) -> ProtocolResult<()> {
        Ok(())
    }

    /// Allows peer discovery in the isolated memory fixture.
    async fn authorize_discovery(&self, _context: &RpcContext, _app_id: i64) -> ProtocolResult<()> {
        Ok(())
    }
}

fn context(account_id: i64, device_id: i64, method_id: i32) -> RpcContext {
    context_in_app(600, account_id, device_id, method_id)
}

/// Builds a request context rooted in one authenticated app.
fn context_in_app(app_id: i64, account_id: i64, device_id: i64, method_id: i32) -> RpcContext {
    RpcContext::builder()
        .connection_id("test-conn".to_string())
        .session_id(1)
        .device_id(device_id)
        .user_id(Some(account_id))
        .app_id(Some(app_id))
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
        Some(Arc::new(FixtureAuthority)),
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
        same_user: false,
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
                device_cert: "fixture-certificate".into(),
                endpoint_sig: vec![0x05; 64],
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
    assert!(list_response.peers[0].same_user);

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
    assert!(get_response.same_user);
    assert_eq!(get_response.endpoint.unwrap().endpoint_id, "endpoint-a");

    let other_account_get = registry
        .handle_request(
            &context(21, 2101, get_method),
            get_method,
            &P2pPeerGetEndpointRequest {
                app_id: 600,
                account_id: 20,
                device_id: 2001,
            }
            .encode_to_vec(),
        )
        .unwrap();
    let other_account_get =
        P2pPeerGetEndpointResponse::decode(other_account_get.as_slice()).unwrap();
    assert!(other_account_get.online);
    assert!(!other_account_get.same_user);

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

/// Requires both proofs before a registration can change peer discovery.
#[test]
fn p2p_peer_registration_requires_a_certificate_before_writing() {
    let registry = registry();
    let register_method = ApiMethodId::ApiP2pPeerregister as i32;
    let list_method = ApiMethodId::ApiP2pPeerlist as i32;
    let result = registry.handle_request(
        &context(30, 3001, register_method),
        register_method,
        &P2pPeerRegisterRequest {
            peer: Some(peer(30, 3001, "uncertified-endpoint")),
            ttl_seconds: 60,
            ..Default::default()
        }
        .encode_to_vec(),
    );
    assert!(matches!(
        result,
        Err(ProtocolError::RpcError {
            code: error_code::PERMISSION_DENIED,
            ..
        })
    ));
    let response = registry
        .handle_request(
            &context(30, 3001, list_method),
            list_method,
            &P2pPeerListRequest {
                app_id: 600,
                account_id: 30,
                online_only: true,
            }
            .encode_to_vec(),
        )
        .unwrap();
    assert!(P2pPeerListResponse::decode(response.as_slice())
        .unwrap()
        .peers
        .is_empty());
}

/// Refuses discovery and removal in an app different from the gateway context.
#[test]
fn p2p_peer_discovery_rejects_a_different_authenticated_app() {
    let registry = registry();
    let list = ApiMethodId::ApiP2pPeerlist as i32;
    let endpoint = ApiMethodId::ApiP2pPeergetendpoint as i32;
    let unregister = ApiMethodId::ApiP2pPeerunregister as i32;
    for (method, request) in [
        (
            list,
            P2pPeerListRequest {
                app_id: 601,
                account_id: 30,
                online_only: true,
            }
            .encode_to_vec(),
        ),
        (
            endpoint,
            P2pPeerGetEndpointRequest {
                app_id: 601,
                account_id: 30,
                device_id: 3001,
            }
            .encode_to_vec(),
        ),
        (
            unregister,
            P2pPeerUnregisterRequest {
                app_id: 601,
                account_id: 30,
                device_id: 3001,
                endpoint_id: "foreign-app".into(),
            }
            .encode_to_vec(),
        ),
    ] {
        let response = registry.handle_request(&context(30, 3001, method), method, &request);
        assert!(matches!(
            response,
            Err(ProtocolError::RpcError {
                code: error_code::PERMISSION_DENIED,
                ..
            })
        ));
    }
}

/// Lists online peers across accounts in the current app and resolves another account's endpoint.
#[test]
fn p2p_peer_discovery_lists_the_current_app_while_hiding_other_apps() {
    let registry = registry();
    let register = ApiMethodId::ApiP2pPeerregister as i32;
    let list = ApiMethodId::ApiP2pPeerlist as i32;
    let endpoint = ApiMethodId::ApiP2pPeergetendpoint as i32;
    let invalid_ttl = registry.handle_request(
        &context(30, 3001, register),
        register,
        &P2pPeerRegisterRequest {
            peer: Some(peer(30, 3001, "expired-registration")),
            ttl_seconds: 0,
            device_cert: "fixture-certificate".into(),
            endpoint_sig: vec![0x05; 64],
        }
        .encode_to_vec(),
    );
    assert!(matches!(
        invalid_ttl,
        Err(ProtocolError::RpcError {
            code: error_code::VALIDATION_FAILED,
            ..
        })
    ));
    for (app, account, device, name) in [
        (600, 30, 3001, "own-device"),
        (600, 40, 4001, "same-app-device"),
        (601, 30, 3002, "other-app-device"),
    ] {
        let mut device_peer = peer(account, device, name);
        device_peer.app_id = app;
        let response = registry
            .handle_request(
                &context_in_app(app, account, device, register),
                register,
                &P2pPeerRegisterRequest {
                    peer: Some(device_peer),
                    ttl_seconds: 60,
                    device_cert: "fixture-certificate".into(),
                    endpoint_sig: vec![0x05; 64],
                }
                .encode_to_vec(),
            )
            .unwrap();
        assert!(
            P2pPeerRegisterResponse::decode(response.as_slice())
                .unwrap()
                .success
        );
    }
    let response = registry
        .handle_request(
            &context(30, 3001, list),
            list,
            &P2pPeerListRequest {
                app_id: 0,
                account_id: 0,
                online_only: true,
            }
            .encode_to_vec(),
        )
        .unwrap();
    let peers = P2pPeerListResponse::decode(response.as_slice())
        .unwrap()
        .peers;
    assert_eq!(
        peers.iter().map(|peer| peer.account_id).collect::<Vec<_>>(),
        [30, 40]
    );
    assert!(peers[0].same_user);
    assert!(!peers[1].same_user);
    let response = registry
        .handle_request(
            &context(30, 3001, endpoint),
            endpoint,
            &P2pPeerGetEndpointRequest {
                app_id: 600,
                account_id: 40,
                device_id: 4001,
            }
            .encode_to_vec(),
        )
        .unwrap();
    let found = P2pPeerGetEndpointResponse::decode(response.as_slice()).unwrap();
    assert!(found.online);
    assert!(!found.same_user);
    assert_eq!(found.endpoint.unwrap().endpoint_id, "same-app-device");
}
