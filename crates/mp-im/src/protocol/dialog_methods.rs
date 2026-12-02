//! Compatibility dialog filter and saved-dialog pin routes.

use std::time::Duration;

use im_protocol::protocol::{
    input_dialog_peer, peer, ApiMethodId, InputDialogPeer, MessagesGetDialogFiltersRequest,
    MessagesGetPinnedSavedDialogsRequest, MessagesGetSuggestedDialogFiltersRequest,
    MessagesReorderPinnedSavedDialogsRequest, MessagesToggleDialogFilterTagsRequest,
    MessagesToggleSavedDialogPinRequest, MessagesUpdateDialogFilterRequest,
    MessagesUpdateDialogFiltersOrderRequest,
};
use im_protocol::{server::rpc::RpcHandler, ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::{user_state_mutation_pending, user_state_query_pending};
use crate::routing::resolve_input_peer_with_default;
use crate::routing::MethodMeta;

/// Returns the five compatibility filter entries in their original order.
pub fn filter_entries() -> [(MethodMeta, Box<dyn RpcHandler>); 5] {
    [
        MessagesGetDialogFiltersHandler::entry(),
        MessagesGetSuggestedDialogFiltersHandler::entry(),
        MessagesUpdateDialogFilterHandler::entry(),
        MessagesUpdateDialogFiltersOrderHandler::entry(),
        MessagesToggleDialogFilterTagsHandler::entry(),
    ]
}

/// Returns the three compatibility saved-dialog pin entries in their original order.
pub fn saved_pin_entries() -> [(MethodMeta, Box<dyn RpcHandler>); 3] {
    [
        MessagesGetPinnedSavedDialogsHandler::entry(),
        dialog_entry(
            "messages.toggleSavedDialogPin",
            true,
            Box::new(MessagesToggleSavedDialogPinHandler::new()),
        ),
        dialog_entry(
            "messages.reorderPinnedSavedDialogs",
            true,
            Box::new(MessagesReorderPinnedSavedDialogsHandler::new()),
        ),
    ]
}

/// Projects the original authenticated route metadata.
fn dialog_entry(
    name: &'static str,
    mutating: bool,
    handler: Box<dyn RpcHandler>,
) -> (MethodMeta, Box<dyn RpcHandler>) {
    (
        MethodMeta {
            method_id: handler.method_id(),
            name: name.into(),
            mutating,
            requires_auth: true,
            revoke_time_limit: None,
        },
        handler,
    )
}

/// Returns the legacy identity error after decoding a dialog request.
fn require_user_id(context: &RpcContext) -> ProtocolResult<i64> {
    context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))
}

macro_rules! unavailable_dialog_method {
    ($handler:ident, $request:ident, $id:ident, $name:literal, $mutating:literal, $unavailable:ident) => {
        #[doc = concat!("Compatibility handler for ", $name, ".")]
        #[derive(Default)]
        pub struct $handler;

        impl $handler {
            /// Creates the compatibility handler.
            pub fn new() -> Self {
                Self
            }

            /// Returns the registered metadata and the handler.
            fn entry() -> (MethodMeta, Box<dyn RpcHandler>) {
                dialog_entry($name, $mutating, Box::new(Self))
            }
        }

        impl RpcHandler for $handler {
            /// Decodes the payload and checks the caller before rejecting unavailable state.
            fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
                $request::decode(params)
                    .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
                require_user_id(context)?;
                Err($unavailable($name))
            }

            /// Returns the existing wire method ID.
            fn method_id(&self) -> i32 {
                ApiMethodId::$id as i32
            }

            /// Returns the existing request deadline.
            fn timeout(&self) -> Duration {
                Duration::from_secs(10)
            }
        }
    };
}

unavailable_dialog_method!(
    MessagesGetDialogFiltersHandler,
    MessagesGetDialogFiltersRequest,
    ApiMessagesGetdialogfilters,
    "messages.getDialogFilters",
    false,
    user_state_query_pending
);
unavailable_dialog_method!(
    MessagesGetSuggestedDialogFiltersHandler,
    MessagesGetSuggestedDialogFiltersRequest,
    ApiMessagesGetsuggesteddialogfilters,
    "messages.getSuggestedDialogFilters",
    false,
    user_state_query_pending
);
unavailable_dialog_method!(
    MessagesUpdateDialogFilterHandler,
    MessagesUpdateDialogFilterRequest,
    ApiMessagesUpdatedialogfilter,
    "messages.updateDialogFilter",
    true,
    user_state_mutation_pending
);
unavailable_dialog_method!(
    MessagesUpdateDialogFiltersOrderHandler,
    MessagesUpdateDialogFiltersOrderRequest,
    ApiMessagesUpdatedialogfiltersorder,
    "messages.updateDialogFiltersOrder",
    true,
    user_state_mutation_pending
);
unavailable_dialog_method!(
    MessagesToggleDialogFilterTagsHandler,
    MessagesToggleDialogFilterTagsRequest,
    ApiMessagesToggledialogfiltertags,
    "messages.toggleDialogFilterTags",
    true,
    user_state_mutation_pending
);
unavailable_dialog_method!(
    MessagesGetPinnedSavedDialogsHandler,
    MessagesGetPinnedSavedDialogsRequest,
    ApiMessagesGetpinnedsaveddialogs,
    "messages.getPinnedSavedDialogs",
    false,
    user_state_query_pending
);

/// Validates the saved dialog pin target before reporting unavailable state.
#[derive(Default)]
pub struct MessagesToggleSavedDialogPinHandler;

impl MessagesToggleSavedDialogPinHandler {
    /// Creates the storage-independent compatibility handler.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesToggleSavedDialogPinHandler {
    /// Requires a group or channel target for a single saved pin.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = MessagesToggleSavedDialogPinRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let caller_id = require_user_id(context)?;
        let peer = request
            .peer
            .as_ref()
            .ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "peer is required".into(),
            })?;
        if !is_saved_pin_peer(peer, caller_id, context.app_id())? {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "folder peer is not supported for saved dialog pin".into(),
            });
        }
        Err(user_state_mutation_pending("messages.toggleSavedDialogPin"))
    }

    /// Returns the existing wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesTogglesaveddialogpin as i32
    }

    /// Returns the existing request deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Validates a compatibility saved-dialog reorder without writing pin state.
#[derive(Default)]
pub struct MessagesReorderPinnedSavedDialogsHandler;

impl MessagesReorderPinnedSavedDialogsHandler {
    /// Creates the storage-independent compatibility handler.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesReorderPinnedSavedDialogsHandler {
    /// Checks all supplied selectors using the original validation order.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = MessagesReorderPinnedSavedDialogsRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let caller_id = require_user_id(context)?;
        for peer in &request.order {
            is_saved_pin_peer(peer, caller_id, context.app_id())?;
        }
        Err(user_state_mutation_pending(
            "messages.reorderPinnedSavedDialogs",
        ))
    }

    /// Returns the existing wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesReorderpinnedsaveddialogs as i32
    }

    /// Returns the existing request deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Validates the selector and reports whether it identifies a saved-pin target.
fn is_saved_pin_peer(
    input: &InputDialogPeer,
    caller_id: i64,
    app_id: Option<i64>,
) -> ProtocolResult<bool> {
    match input.kind.as_ref() {
        Some(input_dialog_peer::Kind::InputDialogPeer(inner)) => {
            let input_peer = inner.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "input dialog peer is missing peer".into(),
            })?;
            let (peer, _) = resolve_input_peer_with_default(input_peer, caller_id, app_id)?;
            Ok(matches!(
                peer.kind,
                Some(peer::Kind::PeerChat(_) | peer::Kind::PeerChannel(_))
            ))
        }
        Some(input_dialog_peer::Kind::InputDialogPeerFolder(folder)) => {
            if folder.folder_id < 0 {
                return Err(ProtocolError::RpcError {
                    code: 400,
                    message: "folder_id must be non-negative".into(),
                });
            }
            Ok(false)
        }
        None => Err(ProtocolError::RpcError {
            code: 400,
            message: "invalid input dialog peer".into(),
        }),
    }
}

#[cfg(test)]
mod tests;
