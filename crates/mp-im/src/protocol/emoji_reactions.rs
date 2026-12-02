//! Compatibility routes for emoji, reactions, drafts and peer settings.

use std::time::Duration;

use im_protocol::protocol::{
    ApiMethodId, MessagesClearAllDraftsRequest, MessagesClearRecentReactionsRequest,
    MessagesGetCustomEmojiDocumentsRequest, MessagesGetDefaultTagReactionsRequest,
    MessagesGetEmojiGroupsRequest, MessagesGetEmojiProfilePhotoGroupsRequest,
    MessagesGetEmojiStatusGroupsRequest, MessagesGetPeerSettingsRequest,
    MessagesGetRecentReactionsRequest, MessagesGetTopReactionsRequest,
    MessagesSearchCustomEmojiRequest,
};
use im_protocol::{server::rpc::RpcHandler, ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::{user_state_mutation_pending, user_state_query_pending};
use crate::routing::MethodMeta;

/// Returns the established emoji and peer settings query routes.
pub fn emoji_peer_settings_entries() -> [(MethodMeta, Box<dyn RpcHandler>); 6] {
    [
        registered(
            "messages.getCustomEmojiDocuments",
            false,
            MessagesGetCustomEmojiDocumentsHandler::new(),
        ),
        registered(
            "messages.getEmojiGroups",
            false,
            MessagesGetEmojiGroupsHandler::new(),
        ),
        registered(
            "messages.getEmojiStatusGroups",
            false,
            MessagesGetEmojiStatusGroupsHandler::new(),
        ),
        registered(
            "messages.getEmojiProfilePhotoGroups",
            false,
            MessagesGetEmojiProfilePhotoGroupsHandler::new(),
        ),
        registered(
            "messages.searchCustomEmoji",
            false,
            MessagesSearchCustomEmojiHandler::new(),
        ),
        registered(
            "messages.getPeerSettings",
            false,
            MessagesGetPeerSettingsHandler::new(),
        ),
    ]
}

/// Returns the established reaction and draft routes.
pub fn reaction_draft_entries() -> [(MethodMeta, Box<dyn RpcHandler>); 5] {
    [
        registered(
            "messages.getTopReactions",
            false,
            MessagesGetTopReactionsHandler::new(),
        ),
        registered(
            "messages.getRecentReactions",
            false,
            MessagesGetRecentReactionsHandler::new(),
        ),
        registered(
            "messages.getDefaultTagReactions",
            false,
            MessagesGetDefaultTagReactionsHandler::new(),
        ),
        registered(
            "messages.clearAllDrafts",
            true,
            MessagesClearAllDraftsHandler::new(),
        ),
        registered(
            "messages.clearRecentReactions",
            true,
            MessagesClearRecentReactionsHandler::new(),
        ),
    ]
}

/// Binds a compatibility handler to its authenticated route.
fn registered(
    name: &str,
    mutating: bool,
    handler: impl RpcHandler + 'static,
) -> (MethodMeta, Box<dyn RpcHandler>) {
    let metadata = MethodMeta {
        method_id: handler.method_id(),
        name: name.into(),
        mutating,
        requires_auth: true,
        revoke_time_limit: None,
    };
    (metadata, Box::new(handler))
}

/// Encodes the result when the corresponding media catalog is unavailable.
fn media_catalog_pending(method: &'static str) -> ProtocolError {
    ProtocolError::RpcError {
        code: 501,
        message: format!("{method} media catalog is not implemented"),
    }
}

#[derive(Default)]
pub struct MessagesGetCustomEmojiDocumentsHandler;

impl MessagesGetCustomEmojiDocumentsHandler {
    /// Creates a new `MessagesGetCustomEmojiDocumentsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesGetCustomEmojiDocumentsHandler {
    /// Validates the request before returning the existing unavailable response.
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = MessagesGetCustomEmojiDocumentsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if req.document_id.iter().any(|value| *value <= 0) {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "document_id must contain positive values".to_string(),
            });
        }
        Err(media_catalog_pending("messages.getCustomEmojiDocuments"))
    }

    /// Returns the original wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetcustomemojidocuments as i32
    }

    /// Preserves the compatibility route deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[derive(Default)]
pub struct MessagesGetEmojiGroupsHandler;

impl MessagesGetEmojiGroupsHandler {
    /// Creates a new `MessagesGetEmojiGroupsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesGetEmojiGroupsHandler {
    /// Validates the request before returning the existing unavailable response.
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesGetEmojiGroupsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(media_catalog_pending("messages.getEmojiGroups"))
    }

    /// Returns the original wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetemojigroups as i32
    }

    /// Preserves the compatibility route deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[derive(Default)]
pub struct MessagesGetEmojiStatusGroupsHandler;

impl MessagesGetEmojiStatusGroupsHandler {
    /// Creates a new `MessagesGetEmojiStatusGroupsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesGetEmojiStatusGroupsHandler {
    /// Validates the request before returning the existing unavailable response.
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesGetEmojiStatusGroupsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(media_catalog_pending("messages.getEmojiStatusGroups"))
    }

    /// Returns the original wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetemojistatusgroups as i32
    }

    /// Preserves the compatibility route deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[derive(Default)]
pub struct MessagesGetEmojiProfilePhotoGroupsHandler;

impl MessagesGetEmojiProfilePhotoGroupsHandler {
    /// Creates a new `MessagesGetEmojiProfilePhotoGroupsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesGetEmojiProfilePhotoGroupsHandler {
    /// Validates the request before returning the existing unavailable response.
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesGetEmojiProfilePhotoGroupsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(media_catalog_pending("messages.getEmojiProfilePhotoGroups"))
    }

    /// Returns the original wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetemojiprofilephotogroups as i32
    }

    /// Preserves the compatibility route deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[derive(Default)]
pub struct MessagesSearchCustomEmojiHandler;

impl MessagesSearchCustomEmojiHandler {
    /// Creates a new `MessagesSearchCustomEmojiHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesSearchCustomEmojiHandler {
    /// Validates the request before returning the existing unavailable response.
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = MessagesSearchCustomEmojiRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if req.emoticon.trim().is_empty() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "emoticon must not be empty".to_string(),
            });
        }
        Err(media_catalog_pending("messages.searchCustomEmoji"))
    }

    /// Returns the original wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSearchcustomemoji as i32
    }

    /// Preserves the compatibility route deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

impl MessagesGetPeerSettingsHandler {
    /// Creates a new `MessagesGetPeerSettingsHandler`.
    pub fn new() -> Self {
        Self
    }
}

#[derive(Default)]
pub struct MessagesGetPeerSettingsHandler;

impl RpcHandler for MessagesGetPeerSettingsHandler {
    /// Validates the request before returning the existing unavailable response.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        context
            .user_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))?;
        let _req = MessagesGetPeerSettingsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_query_pending("messages.getPeerSettings"))
    }

    /// Returns the original wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetpeersettings as i32
    }

    /// Preserves the compatibility route deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[derive(Default)]
pub struct MessagesGetTopReactionsHandler;

impl MessagesGetTopReactionsHandler {
    /// Creates a new `MessagesGetTopReactionsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesGetTopReactionsHandler {
    /// Validates the request before returning the existing unavailable response.
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = MessagesGetTopReactionsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if req.limit <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "limit must be positive".to_string(),
            });
        }
        Err(media_catalog_pending("messages.getTopReactions"))
    }

    /// Returns the original wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGettopreactions as i32
    }

    /// Preserves the compatibility route deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[derive(Default)]
pub struct MessagesGetRecentReactionsHandler;

impl MessagesGetRecentReactionsHandler {
    /// Creates a new `MessagesGetRecentReactionsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesGetRecentReactionsHandler {
    /// Validates the request before returning the existing unavailable response.
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = MessagesGetRecentReactionsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if req.limit <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "limit must be positive".to_string(),
            });
        }
        Err(media_catalog_pending("messages.getRecentReactions"))
    }

    /// Returns the original wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetrecentreactions as i32
    }

    /// Preserves the compatibility route deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[derive(Default)]
pub struct MessagesGetDefaultTagReactionsHandler;

impl MessagesGetDefaultTagReactionsHandler {
    /// Creates a new `MessagesGetDefaultTagReactionsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesGetDefaultTagReactionsHandler {
    /// Validates the request before returning the existing unavailable response.
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesGetDefaultTagReactionsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(media_catalog_pending("messages.getDefaultTagReactions"))
    }

    /// Returns the original wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetdefaulttagreactions as i32
    }

    /// Preserves the compatibility route deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[derive(Default)]
pub struct MessagesClearAllDraftsHandler;

impl MessagesClearAllDraftsHandler {
    /// Creates a new `MessagesClearAllDraftsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesClearAllDraftsHandler {
    /// Validates the request before returning the existing unavailable response.
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesClearAllDraftsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("messages.clearAllDrafts"))
    }

    /// Returns the original wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesClearalldrafts as i32
    }

    /// Preserves the compatibility route deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[derive(Default)]
pub struct MessagesClearRecentReactionsHandler;

impl MessagesClearRecentReactionsHandler {
    /// Creates a new `MessagesClearRecentReactionsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesClearRecentReactionsHandler {
    /// Validates the request before returning the existing unavailable response.
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesClearRecentReactionsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("messages.clearRecentReactions"))
    }

    /// Returns the original wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesClearrecentreactions as i32
    }

    /// Preserves the compatibility route deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

#[cfg(test)]
mod tests;
