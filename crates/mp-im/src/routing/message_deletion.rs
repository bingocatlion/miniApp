//! Account routing for committed compatibility message deletions.

use std::collections::{BTreeMap, HashMap, HashSet};

pub mod rpc;

/// The conversation coordinates carried by a deleted record.
#[derive(Clone, Copy)]
pub enum MessageDeletionPeer {
    Private {
        sender: Option<i64>,
        recipient: Option<i64>,
    },
    Chat(i64),
}

/// A committed deletion and its previously authorized conversation.
pub struct DeletedMessage {
    pub id: i32,
    pub peer: MessageDeletionPeer,
}

/// The legacy dialog coordinates visible to a recipient of this batch.
#[derive(Default)]
pub struct AccountDeletions {
    pub ids: Vec<i32>,
    private_peers: HashSet<i64>,
    chats: HashSet<i64>,
}

impl AccountDeletions {
    /// A dialog update must describe a conversation whose deletion this account receives.
    pub fn includes_dialog(&self, peer_type: &str, peer_id: i64) -> bool {
        (peer_type.eq_ignore_ascii_case("user") && self.private_peers.contains(&peer_id))
            || (peer_type.eq_ignore_ascii_case("chat") && self.chats.contains(&peer_id))
    }
}

/// Projects only committed IDs, in request order, onto the caller and authorized recipients.
pub fn route_deletions(
    requested: &[i32],
    committed: impl IntoIterator<Item = DeletedMessage>,
    caller: i64,
    revoke: bool,
    members: &HashMap<i64, Vec<i64>>,
) -> BTreeMap<i64, AccountDeletions> {
    let mut peers_by_id = HashMap::<_, Vec<_>>::new();
    for message in committed {
        peers_by_id
            .entry(message.id)
            .or_default()
            .push(message.peer);
    }
    let mut accounts = BTreeMap::<_, AccountDeletions>::new();
    for id in requested {
        let Some(peers) = peers_by_id.remove(id) else {
            continue;
        };
        for peer in peers {
            let actor = accounts.entry(caller).or_default();
            match peer {
                MessageDeletionPeer::Private { sender, recipient } => {
                    for other in [sender, recipient]
                        .into_iter()
                        .flatten()
                        .filter(|user| *user > 0 && *user != caller)
                    {
                        actor.private_peers.insert(other);
                    }
                    append_id(actor, *id);
                    if revoke {
                        for other in [sender, recipient]
                            .into_iter()
                            .flatten()
                            .filter(|user| *user > 0 && *user != caller)
                        {
                            let account = accounts.entry(other).or_default();
                            account.private_peers.insert(caller);
                            append_id(account, *id);
                        }
                    }
                }
                MessageDeletionPeer::Chat(chat_id) => {
                    actor.chats.insert(chat_id);
                    append_id(actor, *id);
                    if revoke {
                        for member in members
                            .get(&chat_id)
                            .into_iter()
                            .flatten()
                            .copied()
                            .filter(|user| *user > 0 && *user != caller)
                        {
                            let account = accounts.entry(member).or_default();
                            account.chats.insert(chat_id);
                            append_id(account, *id);
                        }
                    }
                }
            }
        }
    }
    accounts
}

/// Collapses overlapping records for the same protocol coordinate within one account.
fn append_id(account: &mut AccountDeletions, id: i32) {
    if account.ids.last() != Some(&id) {
        account.ids.push(id);
    }
}
