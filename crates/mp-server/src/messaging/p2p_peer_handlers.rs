//! Registers the IM peer methods in the server gateway.

use std::sync::Arc;

use mp_im::p2p::{
    peer::{P2pPeerService, P2pPeerStore},
    peer_certificate::PeerRegistrationAuthority,
    rpc::p2p_peer_handlers as rpc,
};

use crate::messaging::gateway::method_registry::MethodRegistry;

pub use rpc::P2pPeerMethodHandler;

/// Registers peer RPCs with the server's platform proof authority.
pub fn register_p2p_peer_handlers<S: P2pPeerStore>(
    registry: &mut MethodRegistry,
    service: Arc<P2pPeerService<S>>,
    registration_authority: Option<Arc<dyn PeerRegistrationAuthority>>,
) {
    rpc::register_p2p_peer_handlers(
        |meta, handler| registry.register(meta, handler),
        service,
        registration_authority,
    );
}
