//! Scoped compatibility lookup for `messages.getMessages`.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use im_protocol::protocol::{
    input_message, peer, InputMessage, MessagesGetMessagesRequest, MessagesGetMessagesResponse,
    Peer, UkMessage,
};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::messages_page;

const MAX_MESSAGE_IDS: usize = 200;

/// Authenticated application and account used to look up protocol message IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageLookupScope {
    pub app_id: i64,
    pub user_id: i64,
}

/// Persisted identifiers needed to check one row before projecting its payload.
pub struct LookupIdentity {
    pub protocol_id: i32,
    pub app_id: i64,
    pub sender_id: i64,
}

/// Reads native rows and scoped memberships for the shared compatibility lookup.
pub trait MessageLookupHost {
    /// Native storage row accessed only through the host adapter.
    type Row;

    /// Reads a recent window for the scoped account, including legacy rows.
    fn recent_account(
        &self,
        scope: MessageLookupScope,
        limit: u32,
    ) -> ProtocolResult<Vec<Self::Row>>;

    /// Reads one scoped incoming stream in repository order.
    fn recent_target(
        &self,
        app_id: i64,
        kind: &str,
        id: i64,
        limit: u32,
    ) -> ProtocolResult<Vec<Self::Row>>;

    /// Reads the application index for unresolved protocol IDs.
    fn indexed(&self, app_id: i64, ids: &[i32]) -> ProtocolResult<Vec<Self::Row>>;

    /// Lists the account's current active group memberships.
    fn chat_ids(&self, scope: MessageLookupScope) -> ProtocolResult<Vec<i64>>;

    /// Lists active visible channels for this account, including owned channels.
    fn channel_ids(&self, scope: MessageLookupScope) -> ProtocolResult<Vec<i64>>;

    /// Reads the row's protocol ID, application, and sender without decoding its payload.
    fn identity(&self, row: &Self::Row) -> LookupIdentity;

    /// Resolves the stored target using the selected application for legacy rows.
    fn target(&self, row: &Self::Row, app_id: i64) -> Option<Peer>;

    /// Projects one already-authorized row into the wire format.
    fn project(&self, row: &Self::Row, target: Peer, app_id: i64) -> Option<UkMessage>;
}

/// Executes the ordered compatibility lookup with native storage supplied by a host.
pub fn lookup_messages(
    host: &impl MessageLookupHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let lookup = Lookup {
        host,
        chats: OnceCell::new(),
        channels: OnceCell::new(),
    };
    get_messages(
        context,
        params,
        |scope, ids| lookup.recent(scope, ids),
        |scope, ids| lookup.indexed(scope, ids),
    )
}

/// One request's storage adapter and shared membership snapshots.
struct Lookup<'a, H> {
    host: &'a H,
    chats: OnceCell<ProtocolResult<Vec<i64>>>,
    channels: OnceCell<ProtocolResult<Vec<i64>>>,
}

impl<H: MessageLookupHost> Lookup<'_, H> {
    /// Loads the account's chat IDs at most once across both lookup passes.
    fn chat_ids(&self, scope: MessageLookupScope) -> ProtocolResult<&[i64]> {
        self.chats
            .get_or_init(|| self.host.chat_ids(scope))
            .as_deref()
            .map_err(Clone::clone)
    }

    /// Loads the account's channel IDs at most once across both lookup passes.
    fn channel_ids(&self, scope: MessageLookupScope) -> ProtocolResult<&[i64]> {
        self.channels
            .get_or_init(|| self.host.channel_ids(scope))
            .as_deref()
            .map_err(Clone::clone)
    }

    /// Searches the account window, private inbox, chats and channels in that order.
    fn recent(
        &self,
        scope: MessageLookupScope,
        ids: &[i32],
    ) -> ProtocolResult<HashMap<i32, UkMessage>> {
        let requested: HashSet<_> = ids.iter().copied().collect();
        let mut found = HashMap::new();
        let account = self.host.recent_account(scope, 500)?;
        if self.collect(scope, &requested, &mut found, account)? {
            return Ok(found);
        }
        let inbox = self
            .host
            .recent_target(scope.app_id, "user", scope.user_id, 500)?;
        if self.collect(scope, &requested, &mut found, inbox)? {
            return Ok(found);
        }
        for &chat in self.chat_ids(scope)? {
            let rows = self.host.recent_target(scope.app_id, "chat", chat, 300)?;
            if self.collect(scope, &requested, &mut found, rows)? {
                return Ok(found);
            }
        }
        for &channel in self.channel_ids(scope)? {
            let rows = self
                .host
                .recent_target(scope.app_id, "channel", channel, 300)?;
            if self.collect(scope, &requested, &mut found, rows)? {
                break;
            }
        }
        Ok(found)
    }

    /// Looks up unresolved IDs using the same scope and membership criteria as recent reads.
    fn indexed(
        &self,
        scope: MessageLookupScope,
        ids: &[i32],
    ) -> ProtocolResult<HashMap<i32, UkMessage>> {
        let requested = ids.iter().copied().collect();
        let rows = self.host.indexed(scope.app_id, ids)?;
        let mut found = HashMap::new();
        self.collect(scope, &requested, &mut found, rows)?;
        Ok(found)
    }

    /// Keeps the first authorized and projectable row per requested protocol ID.
    fn collect(
        &self,
        scope: MessageLookupScope,
        requested: &HashSet<i32>,
        found: &mut HashMap<i32, UkMessage>,
        rows: Vec<H::Row>,
    ) -> ProtocolResult<bool> {
        for row in rows {
            let LookupIdentity {
                protocol_id,
                app_id,
                sender_id,
            } = self.host.identity(&row);
            if !requested.contains(&protocol_id) || found.contains_key(&protocol_id) {
                continue;
            }
            let Some(target) = self.host.target(&row, scope.app_id) else {
                continue;
            };
            if scope.can_read(
                app_id,
                sender_id,
                &target,
                |id| Ok(self.chat_ids(scope)?.contains(&id)),
                |id| Ok(self.channel_ids(scope)?.contains(&id)),
            )? {
                if let Some(message) = self.host.project(&row, target, scope.app_id) {
                    found.insert(protocol_id, message);
                }
            }
        }
        Ok(found.len() == requested.len())
    }
}

impl MessageLookupScope {
    /// Checks the resolved target against current visibility in the connected application.
    pub fn can_read(
        self,
        message_app_id: i64,
        sender_id: i64,
        target: &Peer,
        chat_visible: impl FnOnce(i64) -> ProtocolResult<bool>,
        channel_visible: impl FnOnce(i64) -> ProtocolResult<bool>,
    ) -> ProtocolResult<bool> {
        if message_app_id != self.app_id {
            return Ok(false);
        }
        match target.kind.as_ref() {
            Some(peer::Kind::PeerUser(user)) if user.app_id == Some(self.app_id) => {
                Ok(sender_id == self.user_id || user.user_id == self.user_id)
            }
            Some(peer::Kind::PeerChat(chat)) if chat.app_id == Some(self.app_id) => {
                chat_visible(chat.chat_id)
            }
            Some(peer::Kind::PeerChannel(channel)) if channel.app_id == Some(self.app_id) => {
                channel_visible(channel.channel_id)
            }
            _ => Ok(false),
        }
    }
}

/// Retrieves authorized compatibility messages in request order.
///
/// The recent and indexed adapters each return only messages visible to the scoped account.
/// An indexed lookup fills incomplete recent results without replacing a selected row.
pub fn get_messages(
    context: &RpcContext,
    params: &[u8],
    recent: impl FnOnce(MessageLookupScope, &[i32]) -> ProtocolResult<HashMap<i32, UkMessage>>,
    indexed: impl FnOnce(MessageLookupScope, &[i32]) -> ProtocolResult<HashMap<i32, UkMessage>>,
) -> ProtocolResult<Vec<u8>> {
    let user_id = context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))?;
    let app_id = context
        .app_id()
        .filter(|app_id| *app_id > 0)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "app_id is required".into(),
        })?;
    let request = MessagesGetMessagesRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    let ids = requested_ids(&request.id)?;
    if ids.is_empty() {
        return Ok(lookup_response(Vec::new()));
    }

    let scope = MessageLookupScope { app_id, user_id };
    let mut found = recent(scope, &ids)?;
    let missing = ids
        .iter()
        .copied()
        .filter(|id| !found.contains_key(id))
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        let mut indexed = indexed(scope, &missing)?;
        for id in missing {
            if let Some(message) = indexed.remove(&id) {
                found.insert(id, message);
            }
        }
    }
    let messages: Vec<_> = ids.iter().filter_map(|id| found.remove(id)).collect();
    tracing::debug!(
        app_id,
        requested = ids.len(),
        returned = messages.len(),
        "messages.getMessages lookup"
    );
    Ok(lookup_response(messages))
}

/// Validates batch size and deduplicates the supported selectors in request order.
fn requested_ids(input: &[InputMessage]) -> ProtocolResult<Vec<i32>> {
    if input.len() > MAX_MESSAGE_IDS {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: format!("message id batch size cannot exceed {MAX_MESSAGE_IDS}"),
        });
    }
    let mut ids = Vec::with_capacity(input.len());
    let mut seen = HashSet::with_capacity(input.len());
    for item in input {
        let id = match item.kind.as_ref() {
            Some(input_message::Kind::InputMessageId(value)) => value.id,
            Some(input_message::Kind::InputMessageReplyTo(value)) => value.id,
            Some(input_message::Kind::InputMessageCallbackQuery(value)) => value.id,
            Some(input_message::Kind::InputMessagePinned(_)) | None => continue,
        };
        if id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "message id must be positive".into(),
            });
        }
        if seen.insert(id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// Encodes an ordered list of authorized legacy messages.
fn lookup_response(messages: Vec<UkMessage>) -> Vec<u8> {
    MessagesGetMessagesResponse {
        result: Some(messages_page(messages, Vec::new())),
    }
    .encode_to_vec()
}

#[cfg(test)]
mod tests;
