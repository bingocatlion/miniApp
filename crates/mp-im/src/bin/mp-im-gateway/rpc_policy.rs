//! Unary RPC methods exposed by the independent IM process.

use im_protocol::{protocol::ApiMethodId, server::rpc::RpcServer};
use mp_im::routing::{
    rate_limiter::RateLimiter,
    rpc_audit::{GatewayAuditLogger, TracingAuditSink},
    rpc_descriptor::{AuthPolicy, ImplementationStatus, MethodDescriptor},
    rpc_registry::{GatewayDispatchHandler, MethodRegistry},
    MethodMeta,
};
use std::{io, sync::Arc};

use ApiMethodId::*;

const OWNER: &str = "standalone_im";
const METHODS: &[MethodDescriptor] = &[
    method(ApiAccountRegisterdevice, "account.registerDevice", true),
    method(ApiAccountUnregisterdevice, "account.unregisterDevice", true),
    method(ApiMessagesSend, "messages.send", true),
    method(ApiMessagesGetInbox, "messages.getInbox", false),
    method(ApiMessagesAckInbox, "messages.ackInbox", true),
    method(ApiMessagesGetdialogs, "messages.getDialogs", false),
    method(ApiMessagesGetpeerdialogs, "messages.getPeerDialogs", false),
    method(ApiMessagesGethistory, "messages.getHistory", false),
    method(ApiMessagesReadhistory, "messages.readHistory", true),
    method(ApiUpdatesGetstate, "updates.getState", false),
    method(ApiUpdatesGetdifference, "updates.getDifference", false),
    method(ApiP2pPeerregister, "p2p.peerRegister", true),
    method(ApiP2pPeerlist, "p2p.peerList", false),
    method(ApiP2pPeergetendpoint, "p2p.peerGetEndpoint", false),
    method(ApiP2pPeerunregister, "p2p.peerUnregister", true),
    method(ApiP2pMailboxputbatch, "p2p.mailboxPutBatch", true),
    method(ApiP2pMailboxgetstate, "p2p.mailboxGetState", false),
    method(ApiP2pMailboxpull, "p2p.mailboxPull", false),
    method(ApiP2pMailboxackdelete, "p2p.mailboxAckDelete", true),
    method(ApiP2pMailboxclearexpired, "p2p.mailboxClearExpired", true),
    method(ApiP2pCallrequest, "p2p.callRequest", true),
    method(ApiP2pCallaccept, "p2p.callAccept", true),
    method(ApiP2pCallreject, "p2p.callReject", true),
    method(ApiP2pCallhangup, "p2p.callHangup", true),
    method(ApiP2pCallsendsignal, "p2p.callSendSignal", true),
    method(ApiP2pCallgetstate, "p2p.callGetState", false),
    method(ApiP2pCallgeticeservers, "p2p.callGetIceServers", false),
];

/// Declares an authenticated business method in the independent gateway catalog.
const fn method(id: ApiMethodId, wire_name: &'static str, mutating: bool) -> MethodDescriptor {
    MethodDescriptor {
        method_id: id as i32,
        wire_name,
        owner: OWNER,
        auth_policy: AuthPolicy::Authenticated,
        mutating,
        status: ImplementationStatus::Implemented,
    }
}

/// Installs the shared admission policy after business registration and before WSS listens.
pub(super) fn install(rpc: &mut RpcServer, limiter: Arc<RateLimiter>) -> io::Result<()> {
    let mut audit = GatewayAuditLogger::new();
    audit.add_sink(Arc::new(TracingAuditSink));
    let mut registry = MethodRegistry::new(limiter, Arc::new(audit), METHODS);
    let mut methods = Vec::with_capacity(METHODS.len());
    for handler in rpc.take_unary_handlers() {
        let method_id = handler.method_id();
        let descriptor = METHODS
            .iter()
            .find(|descriptor| descriptor.method_id == method_id)
            .ok_or_else(|| {
                io::Error::other(format!("missing IM RPC descriptor for {method_id}"))
            })?;
        methods.push((method_id, handler.timeout()));
        registry.register_catalogued(
            OWNER,
            MethodMeta {
                method_id,
                name: descriptor.wire_name.to_owned(),
                mutating: descriptor.mutating,
                requires_auth: descriptor.requires_auth(),
                revoke_time_limit: None,
            },
            handler,
        );
    }
    registry.validate_manifest_factory_coverage();
    let registry = Arc::new(registry);
    tracing::debug!(
        methods = methods.len(),
        "Installed independent IM RPC policy"
    );
    for (id, timeout) in methods {
        rpc.register_handler(Box::new(GatewayDispatchHandler::new(
            id,
            registry.clone(),
            timeout,
        )));
    }
    Ok(())
}
