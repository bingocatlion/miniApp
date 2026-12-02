//! Compatibility message deletion with host-provided persistence and Updates.

use std::collections::{HashMap, HashSet};

use im_protocol::protocol::{
    messages_affected_messages, MessagesAffectedMessages, MessagesAffectedMessagesCtor,
    MessagesDeleteMessagesRequest, MessagesDeleteMessagesResponse,
};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;
use uuid::Uuid;

use super::{route_deletions, DeletedMessage, MessageDeletionPeer};
use crate::routing::{dialog_state::DialogData, ensure_positive_ids};

/// Legacy request age limit for revoke operations in seconds.
pub const REVOKE_TIME_LIMIT_SECS: u64 = 120;

/// Authenticated application and actor coordinates for one delete request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeletionScope {
    pub app_id: i64,
    pub caller_id: i64,
}

/// A native record projected into the fields needed to authorize and route deletion.
pub struct DeletionCandidate {
    pub storage_id: Uuid,
    pub app_id: i64,
    pub protocol_id: i32,
    pub peer: Option<MessageDeletionPeer>,
}

/// Access to application-scoped messages, dialog snapshots, and Updates.
pub trait DeleteMessagesHost {
    /// Loads indexed records for the requested IDs in the application.
    fn candidates(
        &self,
        scope: DeletionScope,
        ids: &[i32],
    ) -> ProtocolResult<Vec<DeletionCandidate>>;
    /// Checks the actor's current membership in the specified application's chat.
    fn is_chat_member(&self, scope: DeletionScope, chat_id: i64) -> ProtocolResult<bool>;
    /// Loads the chat recipients in the same application for a revoke operation.
    fn chat_members(&self, scope: DeletionScope, chat_id: i64) -> ProtocolResult<Vec<i64>>;
    /// Reads dialog snapshots that need recomputation after deletion.
    fn affected_dialogs(
        &self,
        scope: DeletionScope,
        ids: &[i32],
    ) -> ProtocolResult<Vec<DialogData>>;
    /// Deletes already authorized native IDs and returns the IDs actually deleted.
    fn delete_selected(&self, scope: DeletionScope, ids: &[Uuid]) -> ProtocolResult<Vec<Uuid>>;
    /// Refreshes dialog snapshots and returns the ones that changed.
    fn refresh_dialogs(
        &self,
        scope: DeletionScope,
        dialogs: Vec<DialogData>,
    ) -> ProtocolResult<Vec<DialogData>>;
    /// Records one account's visible deletion list and returns its compatibility PTS.
    fn record_deletion(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        ids: &[i32],
        count: i32,
    ) -> i32;
    /// Records a recomputed dialog snapshot for the same recipient.
    fn record_dialog(&self, app_id: i64, user_id: i64, device_id: i64, dialog: &DialogData);
    /// Records the original accepted revoke request for audit.
    fn audit_revoke(&self, scope: DeletionScope, ids: &[i32]);
}

/// Applies a legacy delete or revoke and replies with the caller's account position.
pub fn delete_messages(
    host: &impl DeleteMessagesHost,
    context: &RpcContext,
    params: &[u8],
    now: i64,
) -> ProtocolResult<Vec<u8>> {
    let caller_id = context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))?;
    let request = MessagesDeleteMessagesRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    let revoke = request.revoke.unwrap_or(false);
    let ids = &request.id;
    ensure_positive_ids(ids)?;
    if revoke
        && context.timestamp() > 0
        && now.saturating_sub(context.timestamp()) > REVOKE_TIME_LIMIT_SECS as i64
    {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "MESSAGE_REVOKE_TIME_EXPIRED".into(),
        });
    }
    let app_id = context
        .app_id()
        .filter(|id| *id > 0)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "APP_ID_REQUIRED".into(),
        })?;
    let scope = DeletionScope { app_id, caller_id };
    tracing::debug!(
        app_id,
        caller_id,
        requested_count = ids.len(),
        revoke,
        "handling messages.deleteMessages"
    );

    let selected = host.candidates(scope, ids)?;
    authorize_candidates(host, scope, ids, &selected)?;
    let (deleted, changed_dialogs, members) = if selected.is_empty() {
        (HashSet::new(), Vec::new(), HashMap::new())
    } else {
        let affected = host.affected_dialogs(scope, ids)?;
        let members = if revoke {
            let chats: HashSet<_> = selected
                .iter()
                .filter_map(|candidate| match candidate.peer {
                    Some(MessageDeletionPeer::Chat(id)) => Some(id),
                    _ => None,
                })
                .collect();
            chats
                .into_iter()
                .map(|id| Ok((id, host.chat_members(scope, id)?)))
                .collect::<ProtocolResult<HashMap<_, _>>>()?
        } else {
            HashMap::new()
        };
        let storage_ids: Vec<_> = selected
            .iter()
            .map(|candidate| candidate.storage_id)
            .collect();
        let deleted: HashSet<_> = host
            .delete_selected(scope, &storage_ids)?
            .into_iter()
            .collect();
        let changed = if deleted.is_empty() {
            Vec::new()
        } else {
            host.refresh_dialogs(scope, affected)?
        };
        (deleted, changed, members)
    };

    let committed = selected
        .iter()
        .filter(|candidate| deleted.contains(&candidate.storage_id))
        .filter_map(|candidate| {
            candidate.peer.map(|peer| DeletedMessage {
                id: candidate.protocol_id,
                peer,
            })
        });
    let mut receipt = (0, 0);
    for (user_id, changes) in route_deletions(ids, committed, caller_id, revoke, &members) {
        let device_id = if user_id == caller_id {
            context.device_id()
        } else {
            0
        };
        let count = i32::try_from(changes.ids.len()).unwrap_or(i32::MAX);
        let position = host.record_deletion(app_id, user_id, device_id, &changes.ids, count);
        if user_id == caller_id {
            receipt = (position, count);
        }
        for dialog in &changed_dialogs {
            if dialog.app_id == app_id
                && changes.includes_dialog(&dialog.peer_type, dialog.peer_id)
                && dialog.owner_user_id.is_none_or(|owner| owner == user_id)
            {
                host.record_dialog(app_id, user_id, device_id, dialog);
            }
        }
    }

    tracing::info!(
        app_id,
        caller_id,
        requested_count = ids.len(),
        deleted_count = deleted.len(),
        revoke,
        "messages.deleteMessages removed selected messages"
    );
    if revoke {
        host.audit_revoke(scope, ids);
    }
    Ok(affected_messages_response(receipt.0, receipt.1))
}

/// Checks all selected records before the handler may compute snapshots or delete.
fn authorize_candidates(
    host: &impl DeleteMessagesHost,
    scope: DeletionScope,
    ids: &[i32],
    candidates: &[DeletionCandidate],
) -> ProtocolResult<()> {
    let requested: HashSet<_> = ids.iter().copied().collect();
    for record in candidates {
        let allowed = if record.app_id == scope.app_id && requested.contains(&record.protocol_id) {
            match record.peer {
                Some(MessageDeletionPeer::Private { sender, recipient }) => {
                    sender == Some(scope.caller_id) || recipient == Some(scope.caller_id)
                }
                Some(MessageDeletionPeer::Chat(chat_id)) => host.is_chat_member(scope, chat_id)?,
                None => false,
            }
        } else {
            false
        };
        if !allowed {
            return Err(ProtocolError::RpcError {
                code: 403,
                message: "caller is not allowed to delete messages in this dialog".into(),
            });
        }
    }
    Ok(())
}

/// Encodes the legacy deletion receipt with the caller's position and actual delta.
pub fn affected_messages_response(pts: i32, pts_count: i32) -> Vec<u8> {
    MessagesDeleteMessagesResponse {
        result: Some(MessagesAffectedMessages {
            kind: Some(messages_affected_messages::Kind::MessagesAffectedMessages(
                MessagesAffectedMessagesCtor {
                    pts: i64::from(pts),
                    pts_count,
                },
            )),
        }),
    }
    .encode_to_vec()
}

#[cfg(test)]
mod tests;
