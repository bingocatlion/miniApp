//! Registers the IM call methods in the server gateway.

use std::sync::Arc;

use mp_im::p2p::{
    call::{P2pCallService, P2pCallStateStore},
    mailbox::P2pMailboxStore,
    peer_certificate::P2pCallCertificateAuthority,
    rpc::p2p_call_handlers as rpc,
};

use crate::messaging::gateway::method_registry::MethodRegistry;

pub use rpc::P2pCallMethodHandler;

/// Registers call RPCs for a standalone service without a platform certificate authority.
pub fn register_p2p_call_handlers<S: P2pMailboxStore, C: P2pCallStateStore>(
    registry: &mut MethodRegistry,
    service: Arc<P2pCallService<S, C>>,
) {
    register_p2p_call_handlers_with_authority(registry, service, None);
}

/// Registers call RPCs with the configured platform authority and default application.
pub fn register_p2p_call_handlers_with_authority<S: P2pMailboxStore, C: P2pCallStateStore>(
    registry: &mut MethodRegistry,
    service: Arc<P2pCallService<S, C>>,
    certificate_authority: Option<Arc<dyn P2pCallCertificateAuthority>>,
) {
    rpc::register_p2p_call_handlers_with_authority(
        |meta, handler| registry.register(meta, handler),
        crate::config::get_default_app_id,
        service,
        certificate_authority,
    );
}
