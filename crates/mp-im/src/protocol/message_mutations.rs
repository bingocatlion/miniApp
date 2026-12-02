//! Shared compatibility message mutation routes.

use std::time::Duration;

use im_protocol::protocol::{
    uk_updates, ApiMethodId, MessagesUpdatePinnedMessageRequest,
    MessagesUpdatePinnedMessageResponse, UkUpdates, UpdatesCtor,
};
use im_protocol::{server::rpc::RpcHandler, ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use crate::routing::{message_deletion::rpc::REVOKE_TIME_LIMIT_SECS, MethodMeta};

/// Fields recorded by the host for a validated compatibility pin request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PinAudit {
    pub caller_id: i64,
    pub message_id: i32,
    pub unpin: bool,
    pub silent: bool,
}

/// Assembles the four compatibility mutation routes in their established order.
pub fn message_mutation_entries(
    delete: Box<dyn RpcHandler>,
    pin: Box<dyn RpcHandler>,
) -> [(MethodMeta, Box<dyn RpcHandler>); 4] {
    [
        (
            ApiMethodId::ApiMessagesDeletemessages,
            "messages.deleteMessages",
            Some(REVOKE_TIME_LIMIT_SECS),
            delete,
        ),
        (
            ApiMethodId::ApiMessagesEditmessage,
            "messages.editMessage",
            None,
            Box::new(MessagesEditMessageNotImplementedHandler),
        ),
        (
            ApiMethodId::ApiMessagesUpdatepinnedmessage,
            "messages.updatePinnedMessage",
            None,
            pin,
        ),
        (
            ApiMethodId::ApiMessagesSendreaction,
            "messages.sendReaction",
            None,
            Box::new(MessagesSendReactionNotImplementedHandler),
        ),
    ]
    .map(|(id, name, revoke_time_limit, handler)| {
        (
            MethodMeta {
                method_id: id as i32,
                name: name.into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit,
            },
            handler,
        )
    })
}

/// Validates the compatibility request, audits it and encodes the legacy response.
pub fn update_pinned_message(
    context: &RpcContext,
    params: &[u8],
    audit: impl FnOnce(PinAudit),
    clock: impl FnOnce() -> i64,
) -> ProtocolResult<Vec<u8>> {
    let caller_id = context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))?;
    let request = MessagesUpdatePinnedMessageRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    if request.id <= 0 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "message id must be positive".into(),
        });
    }
    if request.peer.is_none() {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "peer is required".into(),
        });
    }
    let unpin = request.unpin.unwrap_or(false);
    let silent = request.silent.unwrap_or(false);
    tracing::debug!(
        caller_id,
        msg_id = request.id,
        unpin,
        silent,
        "handling messages.updatePinnedMessage"
    );
    audit(PinAudit {
        caller_id,
        message_id: request.id,
        unpin,
        silent,
    });
    Ok(MessagesUpdatePinnedMessageResponse {
        result: Some(empty_updates_at(clock())),
    }
    .encode_to_vec())
}

/// Builds the empty compatibility Updates response with the supplied server timestamp.
pub fn empty_updates_at(timestamp: i64) -> UkUpdates {
    UkUpdates {
        kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
            date: timestamp as i32,
            ..Default::default()
        })),
    }
}

/// Rejects edits before decoding until a scoped synchronization transaction is available.
pub struct MessagesEditMessageNotImplementedHandler;

impl RpcHandler for MessagesEditMessageNotImplementedHandler {
    /// Preserves the fixed compatibility response.
    fn handle(&self, _: &RpcContext, _: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::RpcError {
            code: 501,
            message: "messages.editMessage not implemented".into(),
        })
    }

    /// Returns the original wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesEditmessage as i32
    }

    /// Preserves the fixed compatibility deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Rejects a reaction write before decoding until a scoped aggregate transaction is available.
pub struct MessagesSendReactionNotImplementedHandler;

impl RpcHandler for MessagesSendReactionNotImplementedHandler {
    /// Preserves the fixed compatibility response.
    fn handle(&self, _: &RpcContext, _: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::RpcError {
            code: 501,
            message: "messages.sendReaction not implemented".into(),
        })
    }

    /// Returns the original wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSendreaction as i32
    }

    /// Preserves the fixed compatibility deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[cfg(test)]
mod tests;
