//! Shared protocol rules and persisted key format for manual dialog unread marks.

use std::collections::BTreeSet;

use im_protocol::protocol::{
    dialog_peer, input_dialog_peer, peer, uk_update, DialogPeer, DialogPeerCtor,
    DialogPeerFolderCtor, InputDialogPeer, InputPeer, MessagesGetDialogUnreadMarksRequest,
    MessagesGetDialogUnreadMarksResponse, MessagesMarkDialogUnreadRequest,
    MessagesMarkDialogUnreadResponse, Peer, PeerChannelCtor, PeerChatCtor, PeerUserCtor, UkUpdate,
    UpdateDialogUnreadMarkCtor,
};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::resolve_input_peer_with_default;

#[cfg(feature = "postgres")]
pub mod postgres;

/// Privacy rule key used by older deployments for the default application.
pub const DIALOG_UNREAD_MARKS_KEY: &str = "__dialog_unread_marks";

/// Stable identity of a conversation or folder within one application's account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DialogUnreadMarkKey {
    User(i64),
    Chat(i64),
    Channel(i64),
    Folder(i32),
}

/// Effective storage coordinates of one account's manual unread marks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DialogUnreadScope {
    pub app_id: i64,
    pub user_id: i64,
}

/// Host operations for manual unread marks scoped to the authenticated application.
pub trait DialogUnreadMarkHost {
    /// Returns the compatibility application when the connection supplies no positive ID.
    fn default_app_id(&self) -> i64;

    /// Checks the account's current access to a peer in the storage application.
    fn authorize_peer(&self, scope: DialogUnreadScope, peer: &Peer) -> ProtocolResult<()>;

    /// Loads persisted keys, including any legacy fallback provided by the store.
    fn list_marks(&self, scope: DialogUnreadScope) -> ProtocolResult<Vec<String>>;

    /// Sets one persisted key and completes before the account update is published.
    fn set_mark(&self, scope: DialogUnreadScope, variant: &str, unread: bool)
        -> ProtocolResult<()>;
}

/// Applies one manual unread change and publishes it after storage succeeds.
pub fn mark_dialog_unread(
    host: &impl DialogUnreadMarkHost,
    context: &RpcContext,
    params: &[u8],
    publish: impl FnOnce(DialogUnreadScope, UkUpdate),
) -> ProtocolResult<Vec<u8>> {
    let request = MessagesMarkDialogUnreadRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    let (scope, wire_app_id) = unread_scope(host, context)?;
    let input = request
        .peer
        .as_ref()
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "peer is required".into(),
        })?;
    if let Some(parent) = request.parent_peer.as_ref() {
        let parent = resolve_mark_peer(parent, scope.user_id, scope.app_id)?;
        host.authorize_peer(scope, &parent)?;
    }
    let key = resolve_dialog_unread_mark_key(input, scope.user_id, scope.app_id, |peer| {
        host.authorize_peer(scope, peer)
    })?;
    let unread = request.unread.unwrap_or(true);
    tracing::debug!(
        app_id = scope.app_id,
        caller_id = scope.user_id,
        ?key,
        unread,
        "setting dialog unread mark"
    );
    host.set_mark(scope, &dialog_unread_mark_rule_variant(key), unread)?;
    publish(scope, unread_mark_update(key, unread, wire_app_id));
    Ok(mark_dialog_unread_response(true))
}

/// Returns visible persisted marks, optionally restricted to a parent peer.
pub fn get_dialog_unread_marks(
    host: &impl DialogUnreadMarkHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let request = MessagesGetDialogUnreadMarksRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    let (scope, wire_app_id) = unread_scope(host, context)?;
    let parent = request
        .parent_peer
        .as_ref()
        .map(|input| {
            let peer = resolve_mark_peer(input, scope.user_id, scope.app_id)?;
            host.authorize_peer(scope, &peer)?;
            Ok::<_, ProtocolError>(peer)
        })
        .transpose()?;
    let keys: BTreeSet<_> = host
        .list_marks(scope)?
        .iter()
        .filter_map(|value| parse_dialog_unread_mark_rule_variant(value))
        .collect();
    let mut result = Vec::new();
    for key in keys {
        let candidate = dialog_unread_mark_key_to_peer(key, Some(scope.app_id));
        if parent.is_some() && candidate != parent {
            continue;
        }
        if let Some(peer) = candidate {
            match host.authorize_peer(scope, &peer) {
                Ok(()) => {}
                Err(ProtocolError::RpcError {
                    code: 403 | 404, ..
                }) => continue,
                Err(error) => return Err(error),
            }
        }
        result.push(dialog_unread_mark_key_to_dialog_peer(key, wire_app_id));
    }
    tracing::debug!(
        app_id = scope.app_id,
        caller_id = scope.user_id,
        marks = result.len(),
        "loaded dialog unread marks"
    );
    Ok(get_dialog_unread_marks_response(result))
}

/// Resolves storage scope while retaining omission of the optional wire application.
fn unread_scope(
    host: &impl DialogUnreadMarkHost,
    context: &RpcContext,
) -> ProtocolResult<(DialogUnreadScope, Option<i64>)> {
    let user_id = context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))?;
    let wire_app_id = context.app_id().filter(|app_id| *app_id > 0);
    let app_id = wire_app_id.unwrap_or_else(|| host.default_app_id());
    Ok((DialogUnreadScope { app_id, user_id }, wire_app_id))
}

/// Resolves a request peer in the effective application and rejects invalid IDs.
pub fn resolve_mark_peer(input: &InputPeer, user_id: i64, app_id: i64) -> ProtocolResult<Peer> {
    let (peer, _) = resolve_input_peer_with_default(input, user_id, Some(app_id))?;
    mark_key_for_peer(&peer)?;
    Ok(peer)
}

/// Validates a dialog selector and authorizes its resolved peer through the host.
pub fn resolve_dialog_unread_mark_key(
    input: &InputDialogPeer,
    user_id: i64,
    app_id: i64,
    authorize: impl FnOnce(&Peer) -> ProtocolResult<()>,
) -> ProtocolResult<DialogUnreadMarkKey> {
    match input.kind.as_ref() {
        Some(input_dialog_peer::Kind::InputDialogPeer(inner)) => {
            let input_peer = inner.peer.as_ref().ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "input dialog peer is missing peer".into(),
            })?;
            let resolved = resolve_mark_peer(input_peer, user_id, app_id)?;
            authorize(&resolved)?;
            mark_key_for_peer(&resolved)
        }
        Some(input_dialog_peer::Kind::InputDialogPeerFolder(folder)) if folder.folder_id >= 0 => {
            Ok(DialogUnreadMarkKey::Folder(folder.folder_id))
        }
        Some(input_dialog_peer::Kind::InputDialogPeerFolder(_)) => Err(ProtocolError::RpcError {
            code: 400,
            message: "folder_id must be non-negative".into(),
        }),
        None => Err(ProtocolError::RpcError {
            code: 400,
            message: "invalid input dialog peer".into(),
        }),
    }
}

/// Selects the stable key for a validated protocol peer.
fn mark_key_for_peer(value: &Peer) -> ProtocolResult<DialogUnreadMarkKey> {
    let message = match value.kind.as_ref() {
        Some(peer::Kind::PeerUser(peer)) if peer.user_id > 0 => {
            return Ok(DialogUnreadMarkKey::User(peer.user_id))
        }
        Some(peer::Kind::PeerChat(peer)) if peer.chat_id > 0 => {
            return Ok(DialogUnreadMarkKey::Chat(peer.chat_id))
        }
        Some(peer::Kind::PeerChannel(peer)) if peer.channel_id > 0 => {
            return Ok(DialogUnreadMarkKey::Channel(peer.channel_id))
        }
        Some(peer::Kind::PeerUser(_)) => "invalid user id",
        Some(peer::Kind::PeerChat(_)) => "invalid chat id",
        Some(peer::Kind::PeerChannel(_)) => "invalid channel id",
        _ => "invalid peer",
    };
    Err(ProtocolError::RpcError {
        code: 400,
        message: message.into(),
    })
}

/// Applies native mark values and clear tombstones over older default-app marks.
pub fn merge_legacy_marks(
    legacy: impl IntoIterator<Item = String>,
    current: impl IntoIterator<Item = (String, bool)>,
) -> BTreeSet<String> {
    let mut marks: BTreeSet<_> = legacy.into_iter().collect();
    for (mark, unread) in current {
        if unread {
            marks.insert(mark);
        } else {
            marks.remove(&mark);
        }
    }
    marks
}

/// Encodes the same key format used by the compatibility data.
pub fn dialog_unread_mark_rule_variant(key: DialogUnreadMarkKey) -> String {
    match key {
        DialogUnreadMarkKey::User(user_id) => format!("peer:user:{}", user_id),
        DialogUnreadMarkKey::Chat(chat_id) => format!("peer:chat:{}", chat_id),
        DialogUnreadMarkKey::Channel(channel_id) => format!("peer:channel:{}", channel_id),
        DialogUnreadMarkKey::Folder(folder_id) => format!("folder:{}", folder_id),
    }
}

/// Ignores malformed or unsupported historical mark keys.
pub fn parse_dialog_unread_mark_rule_variant(variant: &str) -> Option<DialogUnreadMarkKey> {
    let mut parts = variant.split(':');
    match parts.next()? {
        "peer" => {
            let peer_kind = parts.next()?;
            let raw_id = parts.next()?;
            if parts.next().is_some() {
                return None;
            }
            let id = raw_id.parse::<i64>().ok()?;
            if id <= 0 {
                return None;
            }
            match peer_kind {
                "user" => Some(DialogUnreadMarkKey::User(id)),
                "chat" => Some(DialogUnreadMarkKey::Chat(id)),
                "channel" => Some(DialogUnreadMarkKey::Channel(id)),
                _ => None,
            }
        }
        "folder" => {
            let raw_id = parts.next()?;
            if parts.next().is_some() {
                return None;
            }
            let id = raw_id.parse::<i32>().ok()?;
            if id < 0 {
                return None;
            }
            Some(DialogUnreadMarkKey::Folder(id))
        }
        _ => None,
    }
}

/// Builds an application-scoped peer for authorization or serialization.
pub fn dialog_unread_mark_key_to_peer(
    key: DialogUnreadMarkKey,
    default_app_id: Option<i64>,
) -> Option<Peer> {
    match key {
        DialogUnreadMarkKey::User(user_id) => Some(Peer {
            kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                user_id,
                app_id: default_app_id,
            })),
        }),
        DialogUnreadMarkKey::Chat(chat_id) => Some(Peer {
            kind: Some(peer::Kind::PeerChat(PeerChatCtor {
                chat_id,
                app_id: default_app_id,
            })),
        }),
        DialogUnreadMarkKey::Channel(channel_id) => Some(Peer {
            kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                channel_id,
                app_id: default_app_id,
            })),
        }),
        DialogUnreadMarkKey::Folder(_) => None,
    }
}

/// Preserves the peer and folder layouts of compatibility responses.
pub fn dialog_unread_mark_key_to_dialog_peer(
    key: DialogUnreadMarkKey,
    default_app_id: Option<i64>,
) -> DialogPeer {
    match key {
        DialogUnreadMarkKey::Folder(folder_id) => DialogPeer {
            kind: Some(dialog_peer::Kind::DialogPeerFolder(DialogPeerFolderCtor {
                folder_id,
            })),
        },
        _ => DialogPeer {
            kind: Some(dialog_peer::Kind::DialogPeer(DialogPeerCtor {
                peer: dialog_unread_mark_key_to_peer(key, default_app_id),
            })),
        },
    }
}

/// Preserves the legacy marking update for the originating account.
pub fn unread_mark_update(
    mark: DialogUnreadMarkKey,
    unread: bool,
    wire_app_id: Option<i64>,
) -> UkUpdate {
    UkUpdate {
        kind: Some(uk_update::Kind::UpdateDialogUnreadMark(
            UpdateDialogUnreadMarkCtor {
                unread: Some(unread),
                peer: Some(dialog_unread_mark_key_to_dialog_peer(mark, wire_app_id)),
                saved_peer_id: None,
            },
        )),
    }
}

/// Encodes the unread mark list response.
pub fn get_dialog_unread_marks_response(result: Vec<DialogPeer>) -> Vec<u8> {
    MessagesGetDialogUnreadMarksResponse { result }.encode_to_vec()
}

/// Encodes the unread mutation acknowledgement.
pub fn mark_dialog_unread_response(result: bool) -> Vec<u8> {
    MessagesMarkDialogUnreadResponse { result }.encode_to_vec()
}

#[cfg(test)]
mod tests;
