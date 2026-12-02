//! Compatibility RPC fallbacks assembled from host metadata.

use std::time::Duration;

use im_protocol::protocol::ApiMethodId;
use im_protocol::{server::rpc::RpcHandler, ProtocolError, ProtocolResult, RpcContext};

use crate::routing::{
    rpc_descriptor::{ImplementationStatus, MethodDescriptor},
    MethodMeta,
};

mod messages;
mod misc;

/// Returns the historical fixed response for a catalogued unsupported method.
pub struct UnavailableRpcHandler {
    method_id: i32,
    method_name: &'static str,
}

impl UnavailableRpcHandler {
    /// Uses the fixed protocol method ID and historical response label.
    pub fn new(method_id: i32, method_name: &'static str) -> Self {
        Self {
            method_id,
            method_name,
        }
    }
}

impl RpcHandler for UnavailableRpcHandler {
    /// Produces the fixed 501 before decoding the request body.
    fn handle(&self, _: &RpcContext, _: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::RpcError {
            code: 501,
            message: format!("{} not implemented", self.method_name),
        })
    }

    /// Reports the protocol method ID for the host registration check.
    fn method_id(&self) -> i32 {
        self.method_id
    }

    /// Preserves the compatibility request deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Registers message fallbacks and optional envelope handlers through the host.
pub fn register_messages(
    describe: impl Fn(i32) -> Option<MethodDescriptor>,
    mut register: impl FnMut(MethodMeta, Box<dyn RpcHandler>),
    envelope: [Option<Box<dyn RpcHandler>>; 3],
) {
    let [mut send, mut get_inbox, mut ack_inbox] = envelope;
    for &(method, name) in messages::METHODS {
        let id = method as i32;
        let descriptor = describe(id).expect("Messages stub method must have a gateway descriptor");
        let handler = match method {
            ApiMethodId::ApiMessagesSend => send.take(),
            ApiMethodId::ApiMessagesGetInbox => get_inbox.take(),
            ApiMethodId::ApiMessagesAckInbox => ack_inbox.take(),
            _ => None,
        }
        .unwrap_or_else(|| Box::new(UnavailableRpcHandler::new(id, name)));
        register(method_meta(id, descriptor), handler);
    }
}

/// Registers unsupported miscellaneous methods through the host.
pub fn register_misc(
    describe: impl Fn(i32) -> Option<MethodDescriptor>,
    mut register: impl FnMut(MethodMeta, Box<dyn RpcHandler>),
    skipped: &[i32],
) {
    for &(method, name) in misc::METHODS {
        let id = method as i32;
        if skipped.contains(&id) {
            continue;
        }
        let descriptor = describe(id)
            .unwrap_or_else(|| panic!("missing manifest descriptor for misc method {id}"));
        if descriptor.status == ImplementationStatus::Unsupported {
            register(
                method_meta(id, descriptor),
                Box::new(UnavailableRpcHandler::new(id, name)),
            );
        }
    }
}

/// Retains the method name and policy supplied by the host's descriptor.
fn method_meta(method_id: i32, descriptor: MethodDescriptor) -> MethodMeta {
    MethodMeta {
        method_id,
        name: descriptor.wire_name.into(),
        mutating: descriptor.mutating,
        requires_auth: descriptor.requires_auth(),
        revoke_time_limit: None,
    }
}

#[cfg(test)]
mod tests;
