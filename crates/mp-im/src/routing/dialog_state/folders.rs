//! Validated folder edits and their compatibility updates.

use std::collections::{HashMap, HashSet};

use im_protocol::protocol::{
    folder_peer, input_folder_peer, uk_update, uk_updates, FolderPeer, FolderPeerCtor,
    FoldersEditPeerFoldersRequest, FoldersEditPeerFoldersResponse, UkUpdate, UkUpdates,
    UpdateFolderPeersCtor, UpdatesCtor,
};
use im_protocol::{ProtocolError, ProtocolResult};
use prost::Message;

use super::{resolve_scoped_dialog_peer, DialogData, DialogPeerKey};

/// A validated change to one dialog's folder.
#[derive(Debug, Clone, Copy)]
pub struct FolderEdit {
    pub key: DialogPeerKey,
    pub folder_id: i32,
}

/// Decodes the complete request before a host can authorize or persist any edit.
pub fn parse_folder_edits(
    params: &[u8],
    caller_id: i64,
    app_id: i64,
    wire_app_id: Option<i64>,
) -> ProtocolResult<(Vec<FolderEdit>, Vec<FolderPeer>)> {
    let request = FoldersEditPeerFoldersRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    if request.folder_peers.is_empty() {
        return Err(invalid_folder_edit("folder_peers must not be empty"));
    }
    let mut edits = Vec::with_capacity(request.folder_peers.len());
    let mut peers = Vec::with_capacity(request.folder_peers.len());
    for input in request.folder_peers {
        let Some(input_folder_peer::Kind::InputFolderPeer(input)) = input.kind else {
            return Err(invalid_folder_edit("input folder peer is required"));
        };
        if input.folder_id < 0 {
            return Err(invalid_folder_edit("folder_id must be non-negative"));
        }
        let peer = input
            .peer
            .as_ref()
            .ok_or_else(|| invalid_folder_edit("input folder peer is missing peer"))?;
        let (key, peer) = resolve_scoped_dialog_peer(peer, caller_id, app_id, wire_app_id)?;
        edits.push(FolderEdit {
            key,
            folder_id: input.folder_id,
        });
        peers.push(FolderPeer {
            kind: Some(folder_peer::Kind::FolderPeer(FolderPeerCtor {
                peer: Some(peer),
                folder_id: input.folder_id,
            })),
        });
    }
    Ok((edits, peers))
}

/// Creates the compatibility error for malformed folder edit input.
fn invalid_folder_edit(message: &'static str) -> ProtocolError {
    ProtocolError::RpcError {
        code: 400,
        message: message.into(),
    }
}

/// Returns the last requested assignment for each distinct peer.
pub fn final_folder_edits(edits: &[FolderEdit]) -> impl Iterator<Item = FolderEdit> + '_ {
    let mut seen = HashSet::new();
    edits
        .iter()
        .rev()
        .copied()
        .filter(move |edit| seen.insert(edit.key))
}

/// Projects committed snapshots back in the original request order.
pub fn ordered_folder_snapshots(
    edits: &[FolderEdit],
    snapshots: &HashMap<DialogPeerKey, DialogData>,
) -> Vec<DialogData> {
    edits
        .iter()
        .filter_map(|edit| snapshots.get(&edit.key).cloned())
        .collect()
}

/// Builds the legacy update in request order, including repeated selectors.
pub fn folder_peers_update(folder_peers: Vec<FolderPeer>, pts: i32) -> UkUpdate {
    UkUpdate {
        kind: Some(uk_update::Kind::UpdateFolderPeers(UpdateFolderPeersCtor {
            pts,
            pts_count: i32::try_from(folder_peers.len()).unwrap_or(i32::MAX),
            folder_peers,
        })),
    }
}

/// Encodes the same folder update sent to the account stream.
pub fn folder_edit_response(update: UkUpdate, date: i32, seq: i32) -> Vec<u8> {
    FoldersEditPeerFoldersResponse {
        result: Some(UkUpdates {
            kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
                updates: vec![update],
                users: vec![],
                chats: vec![],
                date,
                seq,
            })),
        }),
    }
    .encode_to_vec()
}
