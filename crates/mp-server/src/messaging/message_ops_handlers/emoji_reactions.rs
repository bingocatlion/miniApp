//! Emoji, reaction, draft and peer-settings handlers.
//!
//! Split out of `message_ops_handlers.rs` (Phase 2 refactor, no behavior change).

use super::*;

#[derive(Default)]
pub struct MessagesGetCustomEmojiDocumentsHandler;

impl MessagesGetCustomEmojiDocumentsHandler {
    /// Creates a new `MessagesGetCustomEmojiDocumentsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesGetCustomEmojiDocumentsHandler {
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

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetcustomemojidocuments as i32
    }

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
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesGetEmojiGroupsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(media_catalog_pending("messages.getEmojiGroups"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetemojigroups as i32
    }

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
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesGetEmojiStatusGroupsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(media_catalog_pending("messages.getEmojiStatusGroups"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetemojistatusgroups as i32
    }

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
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesGetEmojiProfilePhotoGroupsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(media_catalog_pending("messages.getEmojiProfilePhotoGroups"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetemojiprofilephotogroups as i32
    }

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

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSearchcustomemoji as i32
    }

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
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = MessagesGetPeerSettingsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_query_pending("messages.getPeerSettings"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetpeersettings as i32
    }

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

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGettopreactions as i32
    }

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

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetrecentreactions as i32
    }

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
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesGetDefaultTagReactionsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(media_catalog_pending("messages.getDefaultTagReactions"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetdefaulttagreactions as i32
    }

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
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesClearAllDraftsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("messages.clearAllDrafts"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesClearalldrafts as i32
    }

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
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _req = MessagesClearRecentReactionsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("messages.clearRecentReactions"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesClearrecentreactions as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}
