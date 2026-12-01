//! Routes the shared read RPCs between legacy and negotiated message layouts.

use std::time::Duration;

use im_protocol::protocol::{
    input_dialog_peer, input_peer, ApiMethodId, MessagesGetPeerDialogsRequest,
};
use im_protocol::server::rpc::RpcHandler;
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::history::selects_canonical_history;
use super::read_history::selects_canonical_read_receipt;

/// Dispatches a compatibility RPC to either of the supplied read handlers.
pub struct EnvelopeReadRouter {
    legacy: Box<dyn RpcHandler>,
    envelope: Box<dyn RpcHandler>,
}

impl EnvelopeReadRouter {
    /// Wraps the two implementations of the same RPC method.
    pub fn new(legacy: Box<dyn RpcHandler>, envelope: Box<dyn RpcHandler>) -> Self {
        Self { legacy, envelope }
    }
}

impl RpcHandler for EnvelopeReadRouter {
    /// Routes the request using the connection's negotiated capabilities and the request selectors.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let method_id = self.method_id();
        let selected_envelope =
            context.message_envelope_v2() && selects_envelope(method_id, params)?;
        tracing::debug!(
            method_id,
            selected_envelope,
            "selected IM compatibility read handler"
        );
        if selected_envelope {
            self.envelope.handle(context, params)
        } else {
            self.legacy.handle(context, params)
        }
    }

    /// Uses the original registered compatibility method number.
    fn method_id(&self) -> i32 {
        self.legacy.method_id()
    }

    /// Uses the original registered compatibility deadline.
    fn timeout(&self) -> Duration {
        self.legacy.timeout()
    }
}

/// Recognizes canonical read selectors while preserving the legacy group and channel paths.
fn selects_envelope(method_id: i32, params: &[u8]) -> ProtocolResult<bool> {
    /// Decodes the method's request and preserves the RPC decoder's error contract.
    fn decode<M: Message + Default>(params: &[u8]) -> ProtocolResult<M> {
        M::decode(params).map_err(|error| ProtocolError::DecodingError(error.to_string()))
    }

    match ApiMethodId::try_from(method_id) {
        Ok(ApiMethodId::ApiMessagesGetdialogs) => Ok(true),
        Ok(ApiMethodId::ApiMessagesGethistory) => Ok(selects_canonical_history(&decode(params)?)),
        Ok(ApiMethodId::ApiMessagesReadhistory) => {
            Ok(selects_canonical_read_receipt(&decode(params)?))
        }
        Ok(ApiMethodId::ApiMessagesGetpeerdialogs) => {
            let request: MessagesGetPeerDialogsRequest = decode(params)?;
            Ok(request.session_ref.is_some()
                || !request.peers.iter().any(|peer| {
                    let Some(input_dialog_peer::Kind::InputDialogPeer(dialog)) = &peer.kind else {
                        return false;
                    };
                    matches!(
                        dialog.peer.as_ref().and_then(|input| input.kind.as_ref()),
                        Some(
                            input_peer::Kind::InputPeerChat(_)
                                | input_peer::Kind::InputPeerExtendedChat(_)
                                | input_peer::Kind::InputPeerChannel(_)
                                | input_peer::Kind::InputPeerExtendedChannel(_)
                                | input_peer::Kind::InputPeerChannelFromMessage(_)
                        )
                    )
                }))
        }
        _ => Ok(false),
    }
}
