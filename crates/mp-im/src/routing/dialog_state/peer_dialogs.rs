//! Legacy peer selection and projection shared by compatible IM hosts.

use im_protocol::protocol::{
    dialog, input_dialog_peer, Dialog, DialogCtor, InputDialogPeer, Peer, PeerNotifySettings,
};
use im_protocol::{ProtocolError, ProtocolResult};

use crate::routing::resolve_input_peer_with_default;

/// Resolves an explicit selector before the host checks membership and loads messages.
pub fn legacy_peer_dialog_selector(
    selector: &InputDialogPeer,
    caller_id: i64,
    app_id: i64,
) -> ProtocolResult<Option<Peer>> {
    let bad_request = |message: &str| ProtocolError::RpcError {
        code: 400,
        message: message.into(),
    };
    match selector.kind.as_ref() {
        Some(input_dialog_peer::Kind::InputDialogPeer(selector)) => {
            let input = selector
                .peer
                .as_ref()
                .ok_or_else(|| bad_request("input dialog peer is missing peer"))?;
            resolve_input_peer_with_default(input, caller_id, Some(app_id))
                .map(|(peer, _)| Some(peer))
        }
        Some(input_dialog_peer::Kind::InputDialogPeerFolder(folder)) if folder.folder_id >= 0 => {
            Ok(None)
        }
        Some(input_dialog_peer::Kind::InputDialogPeerFolder(_)) => {
            Err(bad_request("folder_id must be non-negative"))
        }
        None => Err(bad_request("invalid input dialog peer")),
    }
}

/// Builds the legacy projection of a peer with an optional authorized top position.
pub fn legacy_peer_dialog(
    peer: Peer,
    app_id: i64,
    top: Option<i32>,
    notify_settings: PeerNotifySettings,
) -> Dialog {
    Dialog {
        kind: Some(dialog::Kind::Dialog(DialogCtor {
            app_id: Some(app_id),
            peer: Some(peer),
            top_message: top.filter(|id| *id > 0).unwrap_or_default(),
            notify_settings: Some(notify_settings),
            ..Default::default()
        })),
    }
}
