#![cfg(feature = "server")]

use im_protocol::protocol::{
    input_peer, peer, InputPeer, InputPeerExtendedChannelCtor, Peer, PeerChannelCtor,
};
use mp_im::routing::{history::LegacyHistoryWindow, resolve_input_peer_with_default};

/// Repository bounds and in-memory selection apply the same exclusive IDs and skip.
#[test]
fn should_page_ordered_history_after_filtering_exclusive_bounds() {
    let window = LegacyHistoryWindow::new(15, 8, 12, 1);
    assert_eq!(window.before_id, Some(12));
    assert_eq!(window.after_id, 8);
    assert_eq!(window.skip, 1);
    let messages = window
        .select(vec![15, 13, 12, 11, 10, 9, 8, 7], |id| *id)
        .take(2)
        .collect::<Vec<_>>();
    assert_eq!(messages, [10, 9]);

    let unbounded = LegacyHistoryWindow::new(0, -8, -2, -1);
    assert_eq!(unbounded.before_id, None);
    assert_eq!(unbounded.skip, 0);
    assert_eq!(
        unbounded
            .select(vec![1, 0, -9], |id| *id)
            .collect::<Vec<_>>(),
        [1, 0, -9]
    );
}

/// The shared resolver preserves full-width channel IDs and the authenticated app fallback.
#[test]
fn should_resolve_extended_history_peer_with_the_active_application() {
    let id = (1_i64 << 53) + 17;
    let input = InputPeer {
        kind: Some(input_peer::Kind::InputPeerExtendedChannel(
            InputPeerExtendedChannelCtor {
                channel_id: id.to_string(),
                access_hash: 0,
            },
        )),
    };
    let (resolved, is_channel) = resolve_input_peer_with_default(&input, 4, Some(7)).unwrap();
    assert!(is_channel);
    assert_eq!(
        resolved,
        Peer {
            kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
                channel_id: id,
                app_id: Some(7),
            }))
        }
    );
}
