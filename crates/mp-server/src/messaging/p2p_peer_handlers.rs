//! P2P peer registry RPC handlers.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    ApiMethodId, P2pDevicePeer, P2pEndpointInfo, P2pPeerGetEndpointRequest,
    P2pPeerGetEndpointResponse, P2pPeerListRequest, P2pPeerListResponse, P2pPeerRegisterRequest,
    P2pPeerRegisterResponse, P2pPeerUnregisterRequest, P2pPeerUnregisterResponse,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use im_protocol::wire2::control::error_code;
use prost::Message;
use tracing::debug;

use crate::messaging::gateway::method_registry::{MethodMeta, MethodRegistry};
use crate::p2p::peer::{P2pPeerError, P2pPeerRecord, P2pPeerService, P2pPeerStore};
use crate::p2p::peer_certificate::{self, PeerRegistrationAuthority};

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn block_on_peer<F, T, E>(future: F) -> ProtocolResult<T>
where
    F: Future<Output = Result<T, E>> + Send,
    T: Send,
    E: Into<ProtocolError>,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| ProtocolError::InternalError(format!("runtime build failed: {}", e)))?;

        runtime.block_on(future).map_err(Into::into)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(ProtocolError::InternalError(
                "p2p peer runtime bridge thread panicked".to_string(),
            )),
        }
    } else {
        run()
    }
}

impl From<P2pPeerError> for ProtocolError {
    /// Preserves the peer registry's client errors and storage diagnostics.
    fn from(error: P2pPeerError) -> Self {
        match error {
            P2pPeerError::InvalidPeer(message) => Self::RpcError {
                code: error_code::VALIDATION_FAILED,
                message,
            },
            P2pPeerError::Storage(message) => Self::InternalError(message),
        }
    }
}

fn decode_request<T>(params: &[u8]) -> ProtocolResult<T>
where
    T: Message + Default,
{
    T::decode(params).map_err(|e| ProtocolError::DecodingError(e.to_string()))
}

/// Resolves a peer method to the app bound by the authenticated connection.
fn context_app_id(context: &RpcContext, requested_app_id: i64) -> ProtocolResult<i64> {
    let app_id = context
        .app_id()
        .filter(|value| *value > 0)
        .ok_or_else(peer_certificate::denied)?;
    if requested_app_id > 0 && requested_app_id != app_id {
        return Err(peer_certificate::denied());
    }
    Ok(app_id)
}

fn authorize_peer_device(
    context: &RpcContext,
    account_id: i64,
    device_id: Option<i64>,
) -> ProtocolResult<()> {
    if context.user_id() != Some(account_id) {
        return Err(ProtocolError::RpcError {
            code: 403,
            message: "peer account does not match authenticated context".to_string(),
        });
    }
    if let Some(device_id) = device_id {
        if context.device_id() != device_id {
            return Err(ProtocolError::RpcError {
                code: 403,
                message: "peer device does not match authenticated context".to_string(),
            });
        }
    }
    Ok(())
}

fn proto_to_record(peer: P2pDevicePeer, app_id: i64) -> ProtocolResult<P2pPeerRecord> {
    let endpoint = peer.endpoint.ok_or_else(|| ProtocolError::RpcError {
        code: 400,
        message: "peer endpoint is required".to_string(),
    })?;
    let updated_at = now_ms();
    Ok(P2pPeerRecord {
        app_id,
        account_id: peer.account_id,
        device_id: peer.device_id,
        endpoint_id: endpoint.endpoint_id,
        endpoint_ticket: endpoint.endpoint_ticket,
        relay_url: endpoint.relay_url,
        direct_addrs: endpoint.direct_addrs,
        device_name: peer.device_name,
        platform: peer.platform,
        updated_at,
        expires_at: updated_at + 1,
        web_relay_only: endpoint.web_relay_only,
    })
}

fn record_to_endpoint(record: &P2pPeerRecord) -> P2pEndpointInfo {
    P2pEndpointInfo {
        endpoint_id: record.endpoint_id.clone(),
        endpoint_ticket: record.endpoint_ticket.clone(),
        relay_url: record.relay_url.clone(),
        direct_addrs: record.direct_addrs.clone(),
        updated_at: record.updated_at,
        web_relay_only: record.web_relay_only,
    }
}

/// Marks whether a discovered record belongs to the caller.
fn record_to_peer(record: P2pPeerRecord, requester_account: i64) -> P2pDevicePeer {
    P2pDevicePeer {
        app_id: record.app_id,
        account_id: record.account_id,
        device_id: record.device_id,
        endpoint: Some(record_to_endpoint(&record)),
        device_name: record.device_name,
        platform: record.platform,
        same_user: record.account_id == requester_account,
    }
}

/// RPC handler for the `p2p.peer.*` API group.
pub struct P2pPeerMethodHandler<S>
where
    S: P2pPeerStore,
{
    method_id: i32,
    service: Arc<P2pPeerService<S>>,
    registration_authority: Option<Arc<dyn PeerRegistrationAuthority>>,
}

impl<S> P2pPeerMethodHandler<S>
where
    S: P2pPeerStore,
{
    /// Binds the existing registry and the authority required by registrations.
    pub fn new(
        method_id: i32,
        service: Arc<P2pPeerService<S>>,
        registration_authority: Option<Arc<dyn PeerRegistrationAuthority>>,
    ) -> Self {
        Self {
            method_id,
            service,
            registration_authority,
        }
    }

    /// Resolves the configured policy and certificate authority for peer requests.
    fn authority(&self) -> ProtocolResult<&dyn PeerRegistrationAuthority> {
        self.registration_authority
            .as_deref()
            .ok_or_else(|| peer_certificate::unavailable("peer runtime"))
    }

    /// Validates connection scope and both certificate proofs before persisting a peer.
    fn handle_register(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = decode_request::<P2pPeerRegisterRequest>(params)?;
        let peer = request.peer.ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".to_string(),
        })?;
        let app_id = context_app_id(context, peer.app_id)?;
        authorize_peer_device(context, peer.account_id, Some(peer.device_id))
            .map_err(|_| peer_certificate::denied())?;
        let signature: &[u8; 64] = request
            .endpoint_sig
            .as_slice()
            .try_into()
            .map_err(|_| peer_certificate::denied())?;
        if request.device_cert.is_empty() {
            return Err(peer_certificate::denied());
        }
        let authority = self.authority()?;

        let record = proto_to_record(peer, app_id)?;
        let registered = block_on_peer(async {
            authority
                .authorize(context, &record, &request.device_cert, signature)
                .await?;
            self.service
                .register_certified_peer(record, request.ttl_seconds.max(0), request.device_cert)
                .await
                .map_err(ProtocolError::from)
        })?;
        debug!(
            app_id = registered.app_id,
            account_id = registered.account_id,
            device_id = registered.device_id,
            request_id = context.request_id(),
            "p2p peer register"
        );
        Ok(P2pPeerRegisterResponse {
            success: true,
            endpoint: Some(record_to_endpoint(&registered)),
        }
        .encode_to_vec())
    }

    fn handle_list(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = decode_request::<P2pPeerListRequest>(params)?;
        let app_id = context_app_id(context, request.app_id)?;
        let requester = authenticated_account_id(context)?;
        if request.account_id < 0 {
            return Err(ProtocolError::RpcError {
                code: error_code::VALIDATION_FAILED,
                message: "account filter must be nonnegative".into(),
            });
        }
        let authority = self.authority()?;
        let peers = block_on_peer(async {
            authority.authorize_discovery(context, app_id).await?;
            self.service
                .list_online_peers(app_id, request.account_id, now_ms())
                .await
                .map_err(ProtocolError::from)
        })?;
        Ok(P2pPeerListResponse {
            peers: peers
                .into_iter()
                .map(|peer| record_to_peer(peer, requester))
                .collect(),
        }
        .encode_to_vec())
    }

    fn handle_get_endpoint(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = decode_request::<P2pPeerGetEndpointRequest>(params)?;
        let app_id = context_app_id(context, request.app_id)?;
        let requester = authenticated_account_id(context)?;
        if request.account_id <= 0 {
            return Err(ProtocolError::RpcError {
                code: error_code::VALIDATION_FAILED,
                message: "account_id must be positive".into(),
            });
        }
        let authority = self.authority()?;
        let peer = block_on_peer(async {
            authority.authorize_discovery(context, app_id).await?;
            self.service
                .get_online_peer(app_id, request.account_id, request.device_id, now_ms())
                .await
                .map_err(ProtocolError::from)
        })?;
        let Some(peer) = peer else {
            return Ok(P2pPeerGetEndpointResponse {
                endpoint: None,
                online: false,
                last_seen_at: 0,
                same_user: false,
            }
            .encode_to_vec());
        };
        Ok(P2pPeerGetEndpointResponse {
            endpoint: Some(record_to_endpoint(&peer)),
            online: true,
            last_seen_at: peer.updated_at,
            same_user: peer.account_id == requester,
        }
        .encode_to_vec())
    }

    fn handle_unregister(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = decode_request::<P2pPeerUnregisterRequest>(params)?;
        let app_id = context_app_id(context, request.app_id)?;
        authorize_peer_device(context, request.account_id, Some(request.device_id))?;
        let removed = block_on_peer(self.service.unregister_peer(
            app_id,
            request.account_id,
            request.device_id,
            &request.endpoint_id,
        ))?;
        Ok(P2pPeerUnregisterResponse { success: removed }.encode_to_vec())
    }
}

/// Uses the authenticated caller rather than the requested target for discovery labels.
fn authenticated_account_id(context: &RpcContext) -> ProtocolResult<i64> {
    context
        .user_id()
        .filter(|account| *account > 0)
        .ok_or_else(peer_certificate::denied)
}

impl<S> RpcHandler for P2pPeerMethodHandler<S>
where
    S: P2pPeerStore,
{
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        match self.method_id {
            x if x == ApiMethodId::ApiP2pPeerregister as i32 => {
                self.handle_register(context, params)
            }
            x if x == ApiMethodId::ApiP2pPeerlist as i32 => self.handle_list(context, params),
            x if x == ApiMethodId::ApiP2pPeergetendpoint as i32 => {
                self.handle_get_endpoint(context, params)
            }
            x if x == ApiMethodId::ApiP2pPeerunregister as i32 => {
                self.handle_unregister(context, params)
            }
            other => Err(ProtocolError::InvalidConstructorId(other)),
        }
    }

    fn method_id(&self) -> i32 {
        self.method_id
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Register P2P peer handlers into the gateway registry.
pub fn register_p2p_peer_handlers<S>(
    registry: &mut MethodRegistry,
    service: Arc<P2pPeerService<S>>,
    registration_authority: Option<Arc<dyn PeerRegistrationAuthority>>,
) where
    S: P2pPeerStore,
{
    let methods = [
        (
            ApiMethodId::ApiP2pPeerregister as i32,
            "p2p.peerRegister",
            true,
        ),
        (ApiMethodId::ApiP2pPeerlist as i32, "p2p.peerList", false),
        (
            ApiMethodId::ApiP2pPeergetendpoint as i32,
            "p2p.peerGetEndpoint",
            false,
        ),
        (
            ApiMethodId::ApiP2pPeerunregister as i32,
            "p2p.peerUnregister",
            true,
        ),
    ];

    for (method_id, name, mutating) in methods {
        registry.register(
            MethodMeta {
                method_id,
                name: name.to_string(),
                mutating,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(P2pPeerMethodHandler::new(
                method_id,
                Arc::clone(&service),
                registration_authority.clone(),
            )),
        );
    }
}
