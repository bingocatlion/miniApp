//! Registers the IM mailbox methods in the server gateway.

use std::sync::Arc;

use mp_im::p2p::{
    mailbox::{P2pMailboxService, P2pMailboxStore},
    rpc::p2p_mailbox_handlers as rpc,
};

use crate::messaging::gateway::method_registry::MethodRegistry;

pub use rpc::P2pMailboxMethodHandler;

/// Registers mailbox RPCs with the server's default application resolver.
pub fn register_p2p_mailbox_handlers<S: P2pMailboxStore>(
    registry: &mut MethodRegistry,
    service: Arc<P2pMailboxService<S>>,
) {
    rpc::register_p2p_mailbox_handlers(
        |meta, handler| registry.register(meta, handler),
        crate::config::get_default_app_id,
        service,
    );
}
